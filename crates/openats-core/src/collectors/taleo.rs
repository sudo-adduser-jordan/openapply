use std::collections::HashSet;
use std::sync::OnceLock;

use async_trait::async_trait;
use chrono::{DateTime, NaiveDate, NaiveDateTime, Utc};
use regex::Regex;
use reqwest::Method;
use serde_json::Value;

use crate::collectors::helpers::{html_unescape, parse_iso_datetime, strip_html, truncate_chars};
use crate::collectors::{Collector, CollectorContext};
use crate::error::{AppError, Result};
use crate::http::{header_map, HttpClient, RequestOptions};
use crate::models::{AtsType, EmploymentType, Job};

#[allow(dead_code)]
const DETAIL_CONCURRENCY: usize = 8;

const EMPLOYMENT_TYPE_PATTERNS: &[(&str, EmploymentType)] = &[
    ("intern", EmploymentType::Intern),
    ("internship", EmploymentType::Intern),
    ("trainee", EmploymentType::Intern),
    ("contract", EmploymentType::Contract),
    ("contractor", EmploymentType::Contract),
    ("fixed-term", EmploymentType::Contract),
    ("fixed term", EmploymentType::Contract),
    ("freelance", EmploymentType::Contract),
    ("temporary", EmploymentType::Temporary),
    ("casual", EmploymentType::Temporary),
    ("seasonal", EmploymentType::Temporary),
    ("part-time", EmploymentType::PartTime),
    ("part time", EmploymentType::PartTime),
    ("parttime", EmploymentType::PartTime),
    ("full-time", EmploymentType::FullTime),
    ("full time", EmploymentType::FullTime),
    ("fulltime", EmploymentType::FullTime),
    ("permanent", EmploymentType::FullTime),
];

fn job_link_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r#"(?is)<a[^>]+href="([^"]*viewRequisition[^"]*\brid=(\d+)[^"]*)"[^>]*class="(?:[^"]*\s)?viewJobLink(?:\s[^"]*)?"[^>]*>(.*?)</a>"#,
        )
        .unwrap()
    })
}

fn jsonld_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"(?is)<script[^>]+type=["']application/ld\+json["'][^>]*>([\s\S]+?)</script>"#)
            .unwrap()
    })
}

fn truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().map(|v| v != 0.0).unwrap_or(false),
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(a)) => !a.is_empty(),
        Some(Value::Object(o)) => !o.is_empty(),
    }
}

fn py_string(value: &Value) -> String {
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
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

fn missing(value: &Option<String>) -> bool {
    value.as_deref().map(|s| s.is_empty()).unwrap_or(true)
}

fn strip_trailing_fraction(input: &str) -> String {
    if let Some(dot_index) = input.rfind('.') {
        let tail = &input[dot_index + 1..];
        if !tail.is_empty() && tail.chars().all(|c| c.is_ascii_digit()) {
            return input[..dot_index].to_string();
        }
    }
    input.to_string()
}

fn parse_taleo_datetime(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(parsed) = parse_iso_datetime(Some(trimmed)) {
        return Some(parsed);
    }
    let cleaned = trimmed.replace('Z', "+00:00");
    if let Ok(dt) = DateTime::parse_from_rfc3339(&cleaned) {
        return Some(
            dt.with_timezone(&Utc)
                .to_rfc3339_opts(chrono::SecondsFormat::Secs, false),
        );
    }
    let without_fraction = strip_trailing_fraction(&cleaned);
    for fmt in ["%Y-%m-%dT%H:%M:%S", "%Y-%m-%d %H:%M:%S"] {
        if let Ok(dt) = NaiveDateTime::parse_from_str(&without_fraction, fmt) {
            return Some(
                dt.and_utc()
                    .to_rfc3339_opts(chrono::SecondsFormat::Secs, false),
            );
        }
    }
    if let Ok(date) = NaiveDate::parse_from_str(&without_fraction, "%Y-%m-%d") {
        return Some(format!("{}T00:00:00Z", date.format("%Y-%m-%d")));
    }
    None
}

fn location_from_jsonld(value: Option<&Value>) -> Option<String> {
    let value = value?;
    let candidates: Vec<&Value> = match value {
        Value::Array(items) => items.iter().collect(),
        _ => vec![value],
    };
    for candidate in candidates {
        let Some(candidate_obj) = candidate.as_object() else {
            continue;
        };
        let Some(address) = candidate_obj.get("address").and_then(Value::as_object) else {
            continue;
        };
        let mut parts = Vec::new();
        for key in ["addressLocality", "addressRegion", "addressCountry"] {
            if let Some(field) = address.get(key) {
                if truthy(Some(field)) {
                    let text = py_string(field);
                    let trimmed = text.trim();
                    if !trimmed.is_empty() {
                        parts.push(trimmed.to_string());
                    }
                }
            }
        }
        let joined = parts.join(", ");
        if !joined.is_empty() {
            return Some(joined);
        }
    }
    None
}

fn find_job_posting(html_text: &str) -> Option<Value> {
    for captures in jsonld_re().captures_iter(html_text) {
        let body = captures.get(1).map(|m| m.as_str()).unwrap_or("").trim();
        let Ok(data) = serde_json::from_str::<Value>(body) else {
            continue;
        };
        match data {
            Value::Object(map) => {
                if map.get("@type").and_then(Value::as_str) == Some("JobPosting") {
                    return Some(Value::Object(map));
                }
            }
            Value::Array(items) => {
                for item in items {
                    let is_posting = match &item {
                        Value::Object(map) => {
                            map.get("@type").and_then(Value::as_str) == Some("JobPosting")
                        }
                        _ => false,
                    };
                    if is_posting {
                        return Some(item);
                    }
                }
            }
            _ => {}
        }
    }
    None
}

fn apply_jsonld_to_job(job: &mut Job, html_text: &str) {
    let Some(posting_value) = find_job_posting(html_text) else {
        return;
    };
    let Some(posting) = posting_value.as_object() else {
        return;
    };

    if missing(&job.description) {
        if let Some(Value::String(desc)) = posting.get("description") {
            if !desc.trim().is_empty() {
                let stripped = strip_html(desc);
                job.description = if stripped.is_empty() {
                    None
                } else {
                    Some(truncate_chars(&stripped, 25_000))
                };
            }
        }
    }

    if let Some(Value::String(emp)) = posting.get("employmentType") {
        if missing(&job.employment_type) {
            let norm = emp.trim().to_lowercase();
            for (needle, mapped) in EMPLOYMENT_TYPE_PATTERNS.iter().copied() {
                if norm.contains(needle) {
                    job.employment_type = Some(mapped.as_str().to_string());
                    break;
                }
            }
        }
    }

    if missing(&job.posted_at) {
        if let Some(Value::String(date_raw)) = posting.get("datePosted") {
            if !date_raw.trim().is_empty() {
                if let Some(parsed) = parse_taleo_datetime(date_raw) {
                    job.posted_at = Some(parsed);
                }
            }
        }
    }

    if missing(&job.location) {
        if let Some(location) = location_from_jsonld(posting.get("jobLocation")) {
            job.location = Some(location);
        }
    }

    if let Some(Value::Object(org)) = posting.get("hiringOrganization") {
        if let Some(Value::String(name)) = org.get("name") {
            let trimmed = name.trim();
            if !trimmed.is_empty() {
                job.company = trimmed.to_string();
            }
        }
    }
}

fn company_from_url(url: &str) -> String {
    static ORG_RE: OnceLock<Regex> = OnceLock::new();
    let re = ORG_RE.get_or_init(|| Regex::new(r"[?&]org=([^&#]+)").unwrap());
    if let Some(captures) = re.captures(url) {
        if let Some(matched) = captures.get(1) {
            return matched.as_str().to_string();
        }
    }
    url::Url::parse(url)
        .ok()
        .and_then(|parsed| {
            parsed
                .host_str()
                .map(|host| host.split('.').next().unwrap_or("").to_string())
        })
        .unwrap_or_default()
}

fn validate_url(slug: &str) -> Result<String> {
    if !(slug.starts_with("http://") || slug.starts_with("https://")) {
        return Err(AppError::collector(format!(
            "Taleo slug must be a full URL (https://{{phN}}.tbe.taleo.net/{{phNN}}/ats/careers/v2/searchResults?org=X&cws=N), got '{}'",
            slug
        )));
    }
    if !slug.contains("tbe.taleo.net") {
        return Err(AppError::collector(format!(
            "Taleo URL must contain `tbe.taleo.net`, got '{}'",
            slug
        )));
    }
    Ok(slug.trim_end_matches('/').to_string())
}

fn taleo_page_url(base_url: &str, row_from: usize) -> String {
    let Ok(mut parsed) = url::Url::parse(base_url) else {
        return base_url.to_string();
    };
    {
        let mut pairs: Vec<(String, String)> = parsed
            .query_pairs()
            .filter(|(key, _)| key != "rowFrom" && key != "next")
            .map(|(key, value)| (key.into_owned(), value.into_owned()))
            .collect();
        if row_from > 0 {
            pairs.push(("rowFrom".to_string(), row_from.to_string()));
        }
        let mut serializer = url::form_urlencoded::Serializer::new(String::new());
        for (key, value) in pairs {
            serializer.append_pair(&key, &value);
        }
        parsed.set_query(Some(&serializer.finish()));
    }
    parsed.to_string()
}

fn parse_listing(html_text: &str, base_url: &str) -> Vec<Job> {
    let company = company_from_url(base_url);
    let mut seen: HashSet<String> = HashSet::new();
    let mut jobs = Vec::new();
    for captures in job_link_re().captures_iter(html_text) {
        let rid = captures
            .get(2)
            .map(|m| m.as_str())
            .unwrap_or("")
            .to_string();
        if !seen.insert(rid.clone()) {
            continue;
        }
        let href_raw = captures.get(1).map(|m| m.as_str()).unwrap_or("");
        let href = html_unescape(href_raw);
        let title = strip_html(captures.get(3).map(|m| m.as_str()).unwrap_or(""));
        if title.is_empty() {
            continue;
        }
        let mut job = Job::new(href, title, company.clone(), AtsType::Taleo, Some(rid));
        job.location = None;
        job.posted_at = None;
        jobs.push(job);
    }
    jobs
}

async fn enrich_detail(client: &HttpClient, job: &mut Job) {
    let url = job.url.clone();
    let response = match client
        .request(
            Method::GET,
            &url,
            RequestOptions {
                headers: header_map(&[
                    ("User-Agent", "Mozilla/5.0"),
                    ("Accept", "text/html,application/xhtml+xml"),
                ]),
                max_retries: 1,
                allow_not_found: true,
                ..Default::default()
            },
        )
        .await
    {
        Ok(response) => response,
        Err(_) => return,
    };
    if response.status().as_u16() != 200 {
        return;
    }
    let html = match response.text().await {
        Ok(html) => html,
        Err(_) => return,
    };
    apply_jsonld_to_job(job, &html);
}

async fn enrich_all(client: &HttpClient, jobs: &mut [Job]) {
    for job in jobs.iter_mut() {
        enrich_detail(client, job).await;
    }
}

#[derive(Debug, Clone, Copy)]
pub struct TaleoCollector;

#[async_trait]
impl Collector for TaleoCollector {
    fn ats(&self) -> AtsType {
        AtsType::Taleo
    }

    async fn fetch(&self, ctx: &CollectorContext) -> Result<Vec<Job>> {
        let base_url = validate_url(&ctx.company.slug)?;
        let headers = header_map(&[
            ("User-Agent", "Mozilla/5.0"),
            ("Accept", "text/html,application/xhtml+xml"),
        ]);
        let mut all_jobs: Vec<Job> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        let max_pages = 2_000usize;
        let mut completed = false;
        for page in 0..max_pages {
            let url = taleo_page_url(&base_url, page * 10);
            let response = ctx
                .client
                .request(
                    Method::GET,
                    &url,
                    RequestOptions {
                        headers: headers.clone(),
                        max_retries: 3,
                        retry_base_delay: 1.5,
                        ..Default::default()
                    },
                )
                .await
                .map_err(|err| match err {
                    AppError::Status(code) => {
                        AppError::collector(format!("{} returned {code}", ctx.company.slug))
                    }
                    other => other,
                })?;
            let html_text = response.text().await?;
            let page_jobs = parse_listing(&html_text, &url);
            if page_jobs.is_empty() {
                completed = true;
                break;
            }
            let mut added = 0usize;
            for job in page_jobs {
                if let Some(id) = job.ats_id.clone() {
                    if seen.insert(id) {
                        all_jobs.push(job);
                        added += 1;
                    }
                }
            }
            if added == 0 {
                completed = true;
                break;
            }
        }
        if !completed && !all_jobs.is_empty() {
            return Err(AppError::collector(format!(
                "Taleo ({}) still returned new jobs after {} pages",
                ctx.company.slug, max_pages
            )));
        }
        if ctx.include_descriptions && !all_jobs.is_empty() {
            enrich_all(&ctx.client, &mut all_jobs).await;
        }
        Ok(all_jobs)
    }

    async fn get_description(&self, ctx: &CollectorContext, job: &Job) -> Result<Option<String>> {
        if job
            .description
            .as_deref()
            .map(|description| !description.is_empty())
            .unwrap_or(false)
        {
            return Ok(job.description.clone());
        }
        let mut copy = job.clone();
        enrich_detail(&ctx.client, &mut copy).await;
        Ok(copy.description)
    }
}

pub fn create() -> Box<dyn Collector> {
    Box::new(TaleoCollector)
}
