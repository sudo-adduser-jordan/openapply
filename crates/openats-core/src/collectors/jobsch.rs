use async_trait::async_trait;
use chrono::{Duration as ChronoDuration, NaiveDateTime, Utc};
use futures_util::future::{join_all, BoxFuture};
use regex::Regex;
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::sync::OnceLock;

use crate::collectors::helpers::{html_unescape, parse_iso_datetime, strip_html, truncate_chars};
use crate::collectors::{Collector, CollectorContext};
use crate::error::{AppError, Result};
use crate::http::{header_map, HttpClient, RequestOptions};
use crate::models::{AtsType, Job};

const API_URL: &str = "https://www.jobs.ch/api/v1/public/search";
const PER_PAGE: i64 = 20;
const MAX_RETRIES: u32 = 4;
const RETRY_BASE_DELAY: f64 = 1.5;
const DETAIL_CONCURRENCY: usize = 4;
const MAX_USABLE_OFFSET: i64 = 2000;
const DEFAULT_MAX_PAGES: usize = 100;
const MAX_DATE_WINDOWS: usize = 1_000;

const QUERY_SEEDS: &[&str] = &[
    "developer",
    "manager",
    "engineer",
    "sales",
    "marketing",
    "finance",
    "designer",
    "analyst",
    "consultant",
    "support",
    "operations",
    "hr",
    "lead",
    "senior",
    "junior",
    "intern",
    "specialist",
    "executive",
    "entwickler",
    "verkauf",
    "ingenieur",
    "buchhaltung",
    "leiter",
    "projektleiter",
    "kundenberater",
    "fachkraft",
    "assistent",
    "praktikant",
    "développeur",
    "responsable",
    "vente",
    "ingénieur",
    "comptable",
    "stagiaire",
    "assistant",
    "directeur",
    "sviluppatore",
    "vendita",
    "ingegnere",
    "responsabile",
];

struct Patterns {
    meta_tag: Regex,
    attr: Regex,
    description_block: Regex,
}

fn patterns() -> &'static Patterns {
    static PATTERNS: OnceLock<Patterns> = OnceLock::new();
    PATTERNS.get_or_init(|| Patterns {
        meta_tag: Regex::new(r"(?is)<meta\b([^>]*)>").unwrap(),
        attr: Regex::new(r#"(?is)([a-zA-Z_:][-a-zA-Z0-9_:.]*)\s*=\s*(?:"([^"]*)"|'([^']*)')"#)
            .unwrap(),
        description_block: Regex::new(
            r#"(?is)<(?:div|section|article)[^>]+class=["'][^"']*(?:job-description|vacancy-description|description|jobad)[^"']*["'][^>]*>(?P<body>.*?)</(?:div|section|article)>"#,
        )
        .unwrap(),
    })
}

#[derive(Debug, Clone, Copy, Default)]
pub struct JobsChCollector;

pub fn create() -> Box<dyn Collector> {
    Box::new(JobsChCollector)
}

fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().map(|v| v != 0.0).unwrap_or(false),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

fn py_str(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => {
            if *b {
                "True".to_string()
            } else {
                "False".to_string()
            }
        }
        _ => String::new(),
    }
}

fn py_int(value: Option<&Value>) -> i64 {
    match value {
        Some(Value::Number(n)) => n
            .as_i64()
            .or_else(|| n.as_f64().map(|v| v as i64))
            .unwrap_or(0),
        Some(Value::String(s)) => s.trim().parse::<i64>().unwrap_or(0),
        Some(Value::Bool(b)) => {
            if *b {
                1
            } else {
                0
            }
        }
        _ => 0,
    }
}

fn is_blocked(err: &AppError) -> bool {
    matches!(err, AppError::Status(403))
}

fn detail_url(item: &Map<String, Value>, job_id: &str) -> String {
    if let Some(links) = item.get("_links").and_then(Value::as_object) {
        for key in ["detail_en", "detail_de", "detail_fr", "detail_it"] {
            if let Some(entry) = links.get(key).and_then(Value::as_object) {
                if let Some(href) = entry.get("href").and_then(Value::as_str) {
                    if !href.is_empty() {
                        return href.to_string();
                    }
                }
            }
        }
    }
    format!("https://www.jobs.ch/en/vacancies/detail/{job_id}/")
}

fn parse_item(item: &Map<String, Value>) -> Option<Job> {
    let ats_id = match item.get("job_id") {
        Some(v) if truthy(v) => py_str(v),
        _ => String::new(),
    };
    let title = item
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let company = item
        .get("company_name")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    if ats_id.is_empty() || title.is_empty() {
        return None;
    }

    let url = detail_url(item, &ats_id);

    let place = item
        .get("place")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let location = match &place {
        Some(place) => format!("{place}, Switzerland"),
        None => "Switzerland".to_string(),
    };

    let grades_value = item
        .get("employment_grades")
        .filter(|v| truthy(v))
        .cloned()
        .unwrap_or_else(|| Value::Array(Vec::new()));
    let grades_arr = grades_value.as_array();
    let is_full_time = grades_arr
        .map(|arr| arr.len() == 1 && arr[0].as_f64().map(|v| v == 100.0).unwrap_or(false))
        .unwrap_or(false);
    let is_part_time = !is_full_time
        && grades_arr
            .map(|arr| {
                !arr.is_empty()
                    && arr
                        .iter()
                        .all(|g| g.as_f64().map(|v| v < 100.0).unwrap_or(false))
            })
            .unwrap_or(false);
    let employment_type = if is_full_time {
        Some("FULL_TIME".to_string())
    } else if is_part_time {
        Some("PART_TIME".to_string())
    } else {
        None
    };

    let date_value = item
        .get("publication_date")
        .filter(|v| truthy(v))
        .or_else(|| item.get("initial_publication_date").filter(|v| truthy(v)));
    let posted_at = parse_iso_datetime(date_value.and_then(Value::as_str));

    let mut raw = Map::new();
    if truthy(&grades_value) {
        raw.insert("employment_grades".to_string(), grades_value.clone());
    }
    if let Some(skills) = item.get("language_skills").and_then(Value::as_array) {
        let languages: Vec<Value> = skills
            .iter()
            .filter_map(|entry| entry.as_object())
            .filter_map(|entry| entry.get("language").filter(|v| truthy(v)).cloned())
            .collect();
        if !languages.is_empty() {
            raw.insert("languages".to_string(), Value::Array(languages));
        }
    }
    if let Some(company_id) = item.get("company_id").filter(|v| truthy(v)) {
        raw.insert("company_id".to_string(), Value::String(py_str(company_id)));
    }
    if let Some(segmentation) = item.get("company_segmentation").filter(|v| truthy(v)) {
        raw.insert("company_segmentation".to_string(), segmentation.clone());
    }

    let mut job = Job::new(
        url,
        title,
        if company.is_empty() {
            "Unknown".to_string()
        } else {
            company
        },
        AtsType::Jobsch,
        Some(ats_id),
    );
    job.location = Some(location);
    job.employment_type = employment_type;
    job.posted_at = posted_at;
    job.raw = if raw.is_empty() {
        None
    } else {
        Some(Value::Object(raw))
    };
    Some(job)
}

fn extract_meta_description(text: &str) -> Option<String> {
    let pats = patterns();
    for tag in pats.meta_tag.captures_iter(text) {
        let attrs_raw = tag.get(1).map(|m| m.as_str()).unwrap_or("");
        let mut attrs: HashMap<String, String> = HashMap::new();
        for cap in pats.attr.captures_iter(attrs_raw) {
            let name = cap
                .get(1)
                .map(|m| m.as_str().to_lowercase())
                .unwrap_or_default();
            let value = cap
                .get(2)
                .or_else(|| cap.get(3))
                .map(|m| m.as_str())
                .unwrap_or("");
            attrs.insert(name, html_unescape(value));
        }
        let kind = attrs
            .get("name")
            .filter(|v| !v.is_empty())
            .or_else(|| attrs.get("property"))
            .cloned()
            .unwrap_or_default()
            .to_lowercase();
        if kind != "description" && kind != "og:description" {
            continue;
        }
        let content = attrs.get("content").map(String::as_str).unwrap_or("");
        let cleaned = strip_html(content);
        if !cleaned.is_empty() {
            return Some(cleaned);
        }
    }
    None
}

fn extract_description(text: &str) -> Option<String> {
    let pats = patterns();
    if let Some(caps) = pats.description_block.captures(text) {
        let cleaned = strip_html(caps.name("body").map(|m| m.as_str()).unwrap_or(""));
        if !cleaned.is_empty() {
            return Some(cleaned);
        }
    }
    extract_meta_description(text)
}

async fn fetch_page(
    client: &HttpClient,
    start: i64,
    query: Option<&str>,
    dates: Option<(&str, &str)>,
) -> Result<Value> {
    let mut params = vec![
        ("start".to_string(), start.to_string()),
        ("rows".to_string(), PER_PAGE.to_string()),
    ];
    if let Some(query) = query {
        if !query.is_empty() {
            params.push(("query".to_string(), query.to_string()));
        }
    }
    if let Some((from, to)) = dates {
        params.push(("publication-date-from".to_string(), from.to_string()));
        params.push(("publication-date-to".to_string(), to.to_string()));
    }
    let result = client
        .request(
            reqwest::Method::GET,
            API_URL,
            RequestOptions {
                headers: header_map(&[
                    ("User-Agent", "Mozilla/5.0"),
                    ("Accept", "application/json"),
                ]),
                params,
                max_retries: MAX_RETRIES,
                retry_base_delay: RETRY_BASE_DELAY,
                retryable_statuses: vec![429],
                ..Default::default()
            },
        )
        .await;
    match result {
        Ok(response) => response.json::<Value>().await.map_err(|e| {
            AppError::Collector(format!("jobs.ch returned non-JSON at start={start}: {e}"))
        }),
        Err(AppError::Status(422)) => Ok(json!({"documents": [], "total_hits": 0})),
        Err(err) => Err(err),
    }
}

fn absorb_documents(docs: Option<&Value>, seen: &mut HashSet<String>, jobs: &mut Vec<Job>) {
    let Some(items) = docs.and_then(Value::as_array) else {
        return;
    };
    for item in items {
        let Some(obj) = item.as_object() else {
            continue;
        };
        let Some(job) = parse_item(obj) else {
            continue;
        };
        let Some(ats_id) = job.ats_id.clone() else {
            continue;
        };
        if seen.contains(&ats_id) {
            continue;
        }
        seen.insert(ats_id);
        jobs.push(job);
    }
}

async fn run_fetch(client: &HttpClient, query: Option<&str>, max_pages: usize) -> Result<Vec<Job>> {
    let mut seen: HashSet<String> = HashSet::new();
    let mut jobs: Vec<Job> = Vec::new();

    let first = fetch_page(client, 0, query, None).await?;
    let total = py_int(first.get("total_hits"));
    absorb_documents(first.get("documents"), &mut seen, &mut jobs);

    if total <= PER_PAGE {
        return Ok(jobs);
    }

    let usable = total.min(MAX_USABLE_OFFSET);
    let page_count = (((usable + PER_PAGE - 1) / PER_PAGE) as usize).min(max_pages);
    if page_count > 1 {
        let offsets: Vec<i64> = (1..page_count as i64).map(|i| PER_PAGE * i).collect();
        let futures = offsets
            .iter()
            .map(|offset| fetch_page(client, *offset, query, None));
        let results = join_all(futures).await;
        for result in results {
            let payload = result?;
            absorb_documents(payload.get("documents"), &mut seen, &mut jobs);
        }
    }
    Ok(jobs)
}

fn format_date(value: NaiveDateTime) -> String {
    value.format("%Y-%m-%d %H:%M:%S").to_string()
}

fn walk_dates<'a>(
    client: &'a HttpClient,
    start: NaiveDateTime,
    end: NaiveDateTime,
    windows: Arc<AtomicUsize>,
) -> BoxFuture<'a, Result<Vec<Job>>> {
    Box::pin(async move {
        if windows.fetch_add(1, Ordering::SeqCst) >= MAX_DATE_WINDOWS {
            return Err(AppError::Collector(
                "jobs.ch publication-date walk exceeded window guard".to_string(),
            ));
        }
        let from = format_date(start);
        let to = format_date(end);
        let first = fetch_page(client, 0, None, Some((&from, &to))).await?;
        let total = py_int(first.get("total_hits"));
        if total > MAX_USABLE_OFFSET {
            let middle = start + (end - start) / 2;
            if start < middle && middle < end {
                let left = walk_dates(client, start, middle, windows.clone());
                let right = walk_dates(client, middle, end, windows);
                let (left, right) = futures_util::future::join(left, right).await;
                let mut jobs = left?;
                jobs.extend(right?);
                return Ok(jobs);
            }
        }
        let mut seen = HashSet::new();
        let mut jobs = Vec::new();
        absorb_documents(first.get("documents"), &mut seen, &mut jobs);
        if total > PER_PAGE {
            let usable = total.min(MAX_USABLE_OFFSET);
            let page_count = (((usable + PER_PAGE - 1) / PER_PAGE) as usize).min(DEFAULT_MAX_PAGES);
            let offsets: Vec<i64> = (1..page_count as i64)
                .map(|index| PER_PAGE * index)
                .collect();
            for chunk in offsets.chunks(4) {
                let results = join_all(
                    chunk
                        .iter()
                        .map(|offset| fetch_page(client, *offset, None, Some((&from, &to)))),
                )
                .await;
                for result in results {
                    let payload = result?;
                    absorb_documents(payload.get("documents"), &mut seen, &mut jobs);
                }
            }
        }
        Ok(jobs)
    })
}

fn api_description(item: &Map<String, Value>) -> Option<String> {
    if let Some(template_text) = item.get("template_text").and_then(Value::as_str) {
        let body = strip_html(template_text);
        if !body.trim().is_empty() {
            let mut parts = vec![body.trim().to_string()];
            if let Some(lead) = item.get("template_lead_text").and_then(Value::as_str) {
                let lead = strip_html(lead);
                if !lead.trim().is_empty() {
                    parts.insert(0, lead.trim().to_string());
                }
            }
            if let Some(contact) = item.get("template_contact_address").and_then(Value::as_str) {
                let contact = strip_html(contact);
                if !contact.trim().is_empty() {
                    parts.push(contact.trim().to_string());
                }
            }
            return Some(truncate_chars(&parts.join("\n\n"), 25_000));
        }
    }
    if let Some(template) = item.get("template").and_then(Value::as_str) {
        let text = strip_html(template);
        if !text.trim().is_empty() {
            return Some(truncate_chars(text.trim(), 25_000));
        }
    }
    None
}

async fn fetch_detail_description(client: &HttpClient, job_id: &str, url: &str) -> Option<String> {
    let api_url = format!("https://www.jobs.ch/api/v1/public/search/job/{job_id}");
    if let Ok(response) = client
        .request(
            reqwest::Method::GET,
            &api_url,
            RequestOptions {
                headers: header_map(&[
                    ("User-Agent", "Mozilla/5.0"),
                    ("Accept", "application/json"),
                ]),
                max_retries: 1,
                ..Default::default()
            },
        )
        .await
    {
        if response.status() == reqwest::StatusCode::OK {
            if let Ok(item) = response.json::<Value>().await {
                if let Some(object) = item.as_object() {
                    let matches_id = match object.get("job_id") {
                        Some(Value::String(value)) => value == job_id,
                        Some(Value::Number(value)) => value.to_string() == job_id,
                        _ => false,
                    };
                    if matches_id {
                        if let Some(description) = api_description(object) {
                            return Some(description);
                        }
                    }
                }
            }
        }
    }
    fetch_detail_description_html(client, url).await
}

async fn fetch_detail_description_html(client: &HttpClient, url: &str) -> Option<String> {
    let response = client
        .request(
            reqwest::Method::GET,
            url,
            RequestOptions {
                headers: header_map(&[("User-Agent", "Mozilla/5.0"), ("Accept", "text/html,*/*")]),
                max_retries: 1,
                ..Default::default()
            },
        )
        .await
        .ok()?;
    if response.status() != reqwest::StatusCode::OK {
        return None;
    }
    let text = response.text().await.ok()?;
    let description = extract_description(&text)?;
    let truncated = truncate_chars(&description, 25_000);
    if truncated.is_empty() {
        None
    } else {
        Some(truncated)
    }
}

#[async_trait]
impl Collector for JobsChCollector {
    fn ats(&self) -> AtsType {
        AtsType::Jobsch
    }

    async fn fetch(&self, ctx: &CollectorContext) -> Result<Vec<Job>> {
        let mut seen: HashSet<String> = HashSet::new();
        let mut all_jobs: Vec<Job> = Vec::new();

        let first_slice = match run_fetch(&ctx.client, None, DEFAULT_MAX_PAGES).await {
            Ok(slice) => slice,
            Err(err) if is_blocked(&err) => {
                return Err(AppError::Collector(
                    "jobs.ch returned 403 (likely datacenter IP block) and no PROXY env var is set. Set PROXY=http://host:port:user:pass to a residential proxy (Evomi or similar) to enable the fallback path.".to_string(),
                ));
            }
            Err(err) => return Err(err),
        };
        for job in first_slice {
            let Some(ats_id) = job.ats_id.clone() else {
                continue;
            };
            if seen.contains(&ats_id) {
                continue;
            }
            seen.insert(ats_id);
            all_jobs.push(job);
        }

        for seed in QUERY_SEEDS {
            let slice = match run_fetch(&ctx.client, Some(seed), DEFAULT_MAX_PAGES).await {
                Ok(slice) => slice,
                Err(err) if is_blocked(&err) => continue,
                Err(err) => return Err(err),
            };
            for job in slice {
                let Some(ats_id) = job.ats_id.clone() else {
                    continue;
                };
                if seen.contains(&ats_id) {
                    continue;
                }
                seen.insert(ats_id);
                all_jobs.push(job);
            }
        }

        let latest = Utc::now().naive_utc() + ChronoDuration::days(2);
        let windows = Arc::new(AtomicUsize::new(0));
        let start = chrono::NaiveDate::from_ymd_opt(2000, 1, 1)
            .unwrap()
            .and_hms_opt(0, 0, 0)
            .unwrap();
        match walk_dates(&ctx.client, start, latest, windows).await {
            Ok(dated) => {
                for job in dated {
                    let Some(ats_id) = job.ats_id.clone() else {
                        continue;
                    };
                    if seen.insert(ats_id) {
                        all_jobs.push(job);
                    }
                }
            }
            Err(err) => return Err(err),
        }

        if ctx.include_descriptions && !all_jobs.is_empty() {
            let targets: Vec<(String, String)> = all_jobs
                .iter()
                .filter_map(|job| job.ats_id.clone().map(|id| (id, job.url.clone())))
                .collect();
            let mut descriptions: Vec<Option<String>> = Vec::with_capacity(targets.len());
            for chunk in targets.chunks(DETAIL_CONCURRENCY) {
                let futures = chunk
                    .iter()
                    .map(|(id, url)| fetch_detail_description(&ctx.client, id, url));
                descriptions.extend(join_all(futures).await);
            }
            for (job, description) in all_jobs.iter_mut().zip(descriptions) {
                if job.description.is_none() {
                    if let Some(description) = description {
                        job.description = Some(description);
                    }
                }
            }
        }

        Ok(all_jobs)
    }

    async fn get_description(&self, ctx: &CollectorContext, job: &Job) -> Result<Option<String>> {
        if let Some(description) = &job.description {
            if !description.is_empty() {
                return Ok(Some(description.clone()));
            }
        }
        Ok(
            fetch_detail_description(&ctx.client, job.ats_id.as_deref().unwrap_or(""), &job.url)
                .await,
        )
    }
}
