use std::collections::HashSet;
use std::sync::OnceLock;

use async_trait::async_trait;
use futures_util::stream::{self, StreamExt};
use regex::Regex;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use reqwest::Method;
use serde_json::{json, Map, Value};

use crate::collectors::helpers::{parse_iso_datetime, strip_html, truncate_chars};
use crate::collectors::{Collector, CollectorContext};
use crate::error::{AppError, Result};
use crate::http::{header_map, RequestOptions};
use crate::models::{AtsType, EmploymentType, Job};

const PAGE_SIZE: usize = 100;
const MAX_CONCURRENCY: usize = 8;
const MAX_RETRIES: u32 = 3;
const RETRY_BASE_DELAY: f64 = 1.5;

#[derive(Debug, Clone, Copy)]
pub struct PhenomCollector;

#[async_trait]
impl Collector for PhenomCollector {
    fn ats(&self) -> AtsType {
        AtsType::Phenom
    }

    async fn fetch(&self, ctx: &CollectorContext) -> Result<Vec<Job>> {
        let config = resolve_config(ctx)?;
        let csrf = init_session(ctx, &config).await?;
        let first = search(ctx, &config, csrf.as_deref(), 0).await?;
        let jobs_first = extract_jobs(&first);
        let total = extract_total(&first);

        let mut seen: HashSet<String> = HashSet::new();
        let mut all_jobs = Vec::new();
        absorb_items(&jobs_first, &config, &mut seen, &mut all_jobs);

        let Some(total) = total else {
            return Ok(all_jobs);
        };
        if total == 0 || total <= jobs_first.len() {
            return Ok(all_jobs);
        }

        let mut offsets = Vec::new();
        let mut offset = jobs_first.len();
        while offset < total {
            offsets.push(offset);
            offset += PAGE_SIZE;
        }

        let client = ctx.client.clone();
        let results: Vec<Result<Vec<Value>>> = stream::iter(offsets)
            .map(|offset| {
                let client = client.clone();
                let config = config.clone();
                let csrf = csrf.clone();
                async move {
                    let payload = search_inner(&client, &config, csrf.as_deref(), offset).await?;
                    Ok(extract_jobs(&payload))
                }
            })
            .buffer_unordered(MAX_CONCURRENCY)
            .collect()
            .await;

        for result in results {
            let items = result?;
            absorb_items(&items, &config, &mut seen, &mut all_jobs);
        }
        Ok(all_jobs)
    }
}

pub fn create() -> Box<dyn Collector> {
    Box::new(PhenomCollector)
}

#[derive(Debug, Clone)]
struct PhenomConfig {
    base_url: String,
    locale: String,
    country: String,
    company_name: String,
}

fn resolve_config(ctx: &CollectorContext) -> Result<PhenomConfig> {
    let slug = if !ctx.company.slug.trim().is_empty() {
        ctx.company.slug.trim().to_string()
    } else {
        ctx.company
            .url
            .clone()
            .unwrap_or_default()
            .trim()
            .to_string()
    };
    if !slug.starts_with("http://") && !slug.starts_with("https://") {
        return Err(AppError::collector(format!(
            "Phenom slug must be a full URL (e.g. https://jobs.bell.ca), got {slug:?}"
        )));
    }
    let base_url = slug.trim_end_matches('/').to_string();
    let company_name = url::Url::parse(&base_url)
        .ok()
        .and_then(|url| url.host_str().map(|host| host.to_string()))
        .unwrap_or_else(|| base_url.clone());
    Ok(PhenomConfig {
        base_url,
        locale: "en_us".to_string(),
        country: "us".to_string(),
        company_name,
    })
}

impl PhenomConfig {
    fn search_results_url(&self) -> String {
        let lang = self.locale.split('_').next().unwrap_or(&self.locale);
        format!("{}/{}/{}/search-results", self.base_url, self.country, lang)
    }
}

fn csrf_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#""csrfToken"\s*:\s*"([^"]+)""#).unwrap())
}

fn base_headers() -> HeaderMap {
    header_map(&[
        ("User-Agent", "Mozilla/5.0"),
        ("Accept", "text/html,application/xhtml+xml,*/*;q=0.8"),
        ("Accept-Language", "en-US,en;q=0.9"),
    ])
}

async fn init_session(ctx: &CollectorContext, config: &PhenomConfig) -> Result<Option<String>> {
    let search_url = config.search_results_url();
    let response = ctx
        .client
        .request(
            Method::GET,
            &search_url,
            RequestOptions {
                headers: base_headers(),
                max_retries: 1,
                retryable_statuses: Vec::new(),
                ..Default::default()
            },
        )
        .await
        .map_err(|err| match err {
            AppError::CompanyNotFound(_) => AppError::not_found(format!(
                "Phenom careers site not found: {}",
                config.base_url
            )),
            other => AppError::collector(format!(
                "Phenom session init failed for {}: {other}",
                config.base_url
            )),
        })?;

    for value in response.headers().get_all("set-cookie") {
        if let Ok(raw) = value.to_str() {
            let first = raw.split(';').next().unwrap_or("");
            if let Some((name, val)) = first.split_once('=') {
                if name.trim().to_lowercase().contains("csrf") {
                    return Ok(Some(val.trim().to_string()));
                }
            }
        }
    }

    let text = response.text().await.map_err(|err| {
        AppError::collector(format!(
            "Phenom session init failed for {}: {err}",
            config.base_url
        ))
    })?;
    if let Some(caps) = csrf_regex().captures(&text) {
        return Ok(Some(caps[1].to_string()));
    }
    Ok(None)
}

async fn search(
    ctx: &CollectorContext,
    config: &PhenomConfig,
    csrf: Option<&str>,
    start: usize,
) -> Result<Value> {
    search_inner(&ctx.client, config, csrf, start).await
}

async fn search_inner(
    client: &crate::http::HttpClient,
    config: &PhenomConfig,
    csrf: Option<&str>,
    start: usize,
) -> Result<Value> {
    let payload = json!({
        "lang": config.locale,
        "deviceType": "desktop",
        "country": config.country,
        "pageName": "search-results",
        "ddoKey": "refineSearch",
        "sortBy": "",
        "subsearch": "",
        "from": start,
        "jobs": true,
        "counts": true,
        "all_fields": [
            "category",
            "jobFamilies",
            "country",
            "state",
            "city",
            "experienceLevel",
        ],
        "size": PAGE_SIZE,
        "clearAll": false,
        "jdsource": "facets",
        "isSliderEnable": false,
        "pageId": "page20",
        "siteType": "external",
        "keywords": "",
        "global": true,
        "selected_fields": {},
        "locationData": {},
    });

    let referer = config.search_results_url();
    let mut headers = header_map(&[
        ("Content-Type", "application/json"),
        ("Accept", "*/*"),
        ("Origin", config.base_url.as_str()),
        ("Referer", referer.as_str()),
        ("User-Agent", "Mozilla/5.0"),
    ]);
    if let Some(token) = csrf {
        if let Ok(value) = HeaderValue::from_str(token) {
            headers.insert(HeaderName::from_static("x-csrf-token"), value);
        }
    }

    let url = format!("{}/widgets", config.base_url);
    let response = client
        .request(
            Method::POST,
            &url,
            RequestOptions {
                headers,
                json: Some(payload),
                max_retries: MAX_RETRIES,
                retry_base_delay: RETRY_BASE_DELAY,
                ..Default::default()
            },
        )
        .await
        .map_err(|err| {
            AppError::collector(format!(
                "Phenom POST /widgets failed for {} at start={start}: {err}",
                config.base_url
            ))
        })?;
    response.json::<Value>().await.map_err(|err| {
        AppError::collector(format!(
            "Phenom returned malformed JSON for {}: {err}",
            config.base_url
        ))
    })
}

fn extract_jobs(payload: &Value) -> Vec<Value> {
    if let Some(rs) = payload.get("refineSearch").and_then(Value::as_object) {
        if let Some(data) = rs.get("data").and_then(Value::as_object) {
            if let Some(items) = data.get("jobs").and_then(Value::as_array) {
                return items.clone();
            }
        }
        if let Some(items) = rs.get("jobs").and_then(Value::as_array) {
            return items.clone();
        }
        if let Some(items) = rs.get("hits").and_then(Value::as_array) {
            return items.clone();
        }
    }
    if let Some(items) = payload.get("jobs").and_then(Value::as_array) {
        return items.clone();
    }
    Vec::new()
}

fn integer_value(value: &Value) -> Option<i64> {
    match value {
        Value::Number(number) => number
            .as_i64()
            .or_else(|| number.as_u64().map(|v| v as i64)),
        _ => None,
    }
}

fn extract_total(payload: &Value) -> Option<usize> {
    let rs = payload.get("refineSearch")?.as_object()?;
    let paths: [&[&str]; 3] = [&["totalHits"], &["data", "totalHits"], &["hitsCount"]];
    for path in paths {
        let mut current: Option<&Value> = None;
        for (index, key) in path.iter().enumerate() {
            current = if index == 0 {
                rs.get(*key)
            } else {
                current
                    .and_then(Value::as_object)
                    .and_then(|map| map.get(*key))
            };
            if current.is_none() {
                break;
            }
        }
        if let Some(value) = current {
            if let Some(total) = integer_value(value) {
                if total >= 0 {
                    return Some(total as usize);
                }
            }
        }
    }
    None
}

fn python_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().map(|v| v != 0.0).unwrap_or(false),
        Value::String(s) => !s.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(map) => !map.is_empty(),
    }
}

fn scalar_string(value: &Value) -> Option<String> {
    match value {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(if *b {
            "True".to_string()
        } else {
            "False".to_string()
        }),
        _ => None,
    }
}

fn first_truthy_string(object: &Map<String, Value>, keys: &[&str]) -> Option<String> {
    for key in keys {
        if let Some(value) = object.get(*key) {
            if python_truthy(value) {
                if let Some(string) = scalar_string(value) {
                    return Some(string);
                }
            }
        }
    }
    None
}

fn first_truthy_value<'a>(object: &'a Map<String, Value>, keys: &[&str]) -> Option<&'a Value> {
    for key in keys {
        if let Some(value) = object.get(*key) {
            if python_truthy(value) {
                return Some(value);
            }
        }
    }
    None
}

fn absorb_items(
    items: &[Value],
    config: &PhenomConfig,
    seen: &mut HashSet<String>,
    all_jobs: &mut Vec<Job>,
) {
    for item in items {
        let Some(object) = item.as_object() else {
            continue;
        };
        let Some(job) = parse_job(object, config) else {
            continue;
        };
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

fn format_location(item: &Map<String, Value>) -> Option<String> {
    let mut parts = Vec::new();
    for key in ["city", "state", "country"] {
        if let Some(value) = item.get(key).and_then(Value::as_str) {
            let trimmed = value.trim();
            if !trimmed.is_empty() {
                parts.push(trimmed.to_string());
            }
        }
    }
    if !parts.is_empty() {
        return Some(parts.join(", "));
    }
    let direct = first_truthy_value(item, &["location", "cityState", "cityStateCountry"])?;
    let text = direct.as_str()?.trim();
    if text.is_empty() {
        None
    } else {
        Some(text.to_string())
    }
}

fn clean_description(value: Option<&Value>) -> Option<String> {
    let raw = value?.as_str()?;
    let cleaned = strip_html(raw);
    if cleaned.is_empty() {
        None
    } else {
        Some(truncate_chars(&cleaned, 25_000))
    }
}

fn map_employment_type(job_type: &str) -> Option<String> {
    let patterns: [(&str, EmploymentType); 20] = [
        ("intern", EmploymentType::Intern),
        ("internship", EmploymentType::Intern),
        ("trainee", EmploymentType::Intern),
        ("co-op", EmploymentType::Intern),
        ("contract", EmploymentType::Contract),
        ("contractor", EmploymentType::Contract),
        ("freelance", EmploymentType::Contract),
        ("fixed-term", EmploymentType::Contract),
        ("fixed term", EmploymentType::Contract),
        ("temporary", EmploymentType::Temporary),
        ("seasonal", EmploymentType::Temporary),
        ("casual", EmploymentType::Temporary),
        ("part time", EmploymentType::PartTime),
        ("part-time", EmploymentType::PartTime),
        ("parttime", EmploymentType::PartTime),
        ("full time", EmploymentType::FullTime),
        ("full-time", EmploymentType::FullTime),
        ("fulltime", EmploymentType::FullTime),
        ("regular", EmploymentType::FullTime),
        ("permanent", EmploymentType::FullTime),
    ];
    let norm = job_type.trim().to_lowercase();
    for (needle, mapped) in patterns {
        if norm.contains(needle) {
            return Some(mapped.as_str().to_string());
        }
    }
    None
}

fn parse_job(item: &Map<String, Value>, config: &PhenomConfig) -> Option<Job> {
    let ats_id = first_truthy_string(item, &["jobId", "id"]).unwrap_or_default();
    if ats_id.is_empty() {
        return None;
    }
    let title =
        first_truthy_string(item, &["title", "jobTitle"]).unwrap_or_else(|| "Untitled".to_string());
    let url = match first_truthy_value(item, &["jobUrl", "url"]) {
        Some(Value::String(raw)) => {
            if raw.starts_with("http://") || raw.starts_with("https://") {
                raw.clone()
            } else if raw.starts_with('/') {
                format!("{}{}", config.base_url, raw)
            } else {
                format!("{}/{}", config.base_url, raw)
            }
        }
        _ => format!("{}/job/{}", config.base_url, ats_id),
    };

    let mut raw = Map::new();
    for key in [
        "category",
        "subCategory",
        "businessUnit",
        "jobType",
        "jobFamily",
        "remoteType",
        "jobSeqNo",
        "internalCategoryName",
    ] {
        if let Some(value) = item.get(key) {
            if python_truthy(value) {
                raw.insert(key.to_string(), value.clone());
            }
        }
    }

    let mut is_remote: Option<bool> = None;
    for key in ["remoteType", "jobType", "locationType"] {
        if let Some(source) = item.get(key).and_then(Value::as_str) {
            let norm = source.trim().to_lowercase();
            if norm.is_empty() {
                continue;
            }
            if norm.contains("remote") || norm.contains("wfh") || norm.contains("work from home") {
                is_remote = Some(true);
                break;
            }
            if matches!(
                norm.as_str(),
                "onsite" | "on-site" | "in-office" | "in office" | "office"
            ) {
                is_remote = Some(false);
            }
        }
    }

    let employment_type = item
        .get("jobType")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .and_then(map_employment_type);

    let department = first_truthy_string(item, &["department", "category"]);
    let requisition_id = first_truthy_string(item, &["jobSeqNo"]);
    let description = clean_description(first_truthy_value(
        item,
        &["description", "descriptionTeaser"],
    ));
    let posted_at = first_truthy_value(item, &["postedDate", "dateCreated", "createdAt"])
        .and_then(Value::as_str)
        .and_then(|value| parse_iso_datetime(Some(value)));

    let location = format_location(item);

    let mut job = Job::new(
        url,
        title,
        config.company_name.clone(),
        AtsType::Phenom,
        Some(ats_id),
    );
    job.location = location;
    job.is_remote = is_remote;
    job.department = department;
    job.employment_type = employment_type;
    job.requisition_id = requisition_id.filter(|value| !value.is_empty());
    job.description = description;
    job.posted_at = posted_at;
    job.raw = if raw.is_empty() {
        None
    } else {
        Some(Value::Object(raw))
    };
    Some(job)
}
