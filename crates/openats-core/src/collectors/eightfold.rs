use std::collections::HashSet;
use std::time::Duration;

use async_trait::async_trait;
use futures_util::stream::{self, StreamExt};
use reqwest::Method;
use serde_json::{json, Map, Value};

use crate::collectors::browser;
use crate::collectors::helpers::{
    html_unescape, parse_iso_datetime, strip_html, truncate_chars, value_to_string,
};
use crate::collectors::{Collector, CollectorContext};
use crate::error::{AppError, Result};
use crate::http::{header_map, HttpClient, RequestOptions};
use crate::models::{AtsType, Job};

const PAGE_SIZE: usize = 10;
const MAX_CONCURRENCY_HTTPX: usize = 12;
const DETAIL_CONCURRENCY: usize = 8;
const MAX_RETRIES: u32 = 3;
const RETRY_BASE_DELAY: f64 = 1.5;

#[derive(Debug, Clone, Copy)]
pub struct EightfoldCollector;

#[async_trait]
impl Collector for EightfoldCollector {
    fn ats(&self) -> AtsType {
        AtsType::Eightfold
    }

    async fn fetch(&self, ctx: &CollectorContext) -> Result<Vec<Job>> {
        let config = resolve_config(ctx);
        match fetch_via_httpx(ctx, &config).await {
            Ok(jobs) => Ok(jobs),
            Err(SearchError::SmartApplyRequired) => {
                match fetch_via_smartapply(ctx, &config).await {
                    Ok(jobs) => Ok(jobs),
                    Err(err) => Err(err.into_app_error(&config.company_name)),
                }
            }
            Err(SearchError::WafBlocked { .. }) => fetch_via_fallback(ctx, &config).await,
            Err(err) => Err(err.into_app_error(&config.company_name)),
        }
    }

    async fn get_description(&self, ctx: &CollectorContext, job: &Job) -> Result<Option<String>> {
        if job
            .description
            .as_deref()
            .is_some_and(|description| !description.is_empty())
        {
            return Ok(job.description.clone());
        }
        let config = resolve_config(ctx);
        let Some(position_id) = position_id_from_url(&job.url) else {
            return Ok(None);
        };
        Ok(
            fetch_detail_description(&ctx.client, &config.base_url, &config.domain, &position_id)
                .await,
        )
    }
}

pub fn create() -> Box<dyn Collector> {
    Box::new(EightfoldCollector)
}

#[derive(Debug, Clone)]
struct EightfoldConfig {
    base_url: String,
    domain: String,
    company_name: String,
    job_url_host: String,
    timeout: Duration,
}

fn title_case(text: &str) -> String {
    text.split_whitespace()
        .map(|word| {
            let mut chars = word.chars();
            match chars.next() {
                Some(first) => {
                    let mut out = String::new();
                    out.extend(first.to_uppercase());
                    out.push_str(&chars.as_str().to_lowercase());
                    out
                }
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn resolve_config(ctx: &CollectorContext) -> EightfoldConfig {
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
    let (base_url, domain) = if slug.starts_with("http://") || slug.starts_with("https://") {
        let base_url = slug.trim_end_matches('/').to_string();
        let host = url::Url::parse(&base_url)
            .ok()
            .and_then(|url| url.host_str().map(|h| h.to_string()))
            .unwrap_or_else(|| slug.clone());
        let domain = {
            let parts: Vec<&str> = host.split('.').filter(|p| !p.is_empty()).collect();
            if parts.len() >= 2 {
                format!("{}.{}", parts[parts.len() - 2], parts[parts.len() - 1])
            } else {
                host.clone()
            }
        };
        (base_url, domain)
    } else {
        let clean = slug.trim_end_matches('/');
        (
            format!("https://{clean}.eightfold.ai"),
            format!("{clean}.com"),
        )
    };
    let name = ctx.company.name.trim();
    let company_name = if !name.is_empty() {
        name.to_string()
    } else {
        title_case(&slug.replace('-', " "))
    };
    EightfoldConfig {
        job_url_host: base_url.clone(),
        base_url,
        domain,
        company_name,
        timeout: ctx.timeout,
    }
}

enum SearchError {
    WafBlocked { start: usize },
    SmartApplyRequired,
    Other(AppError),
}

impl SearchError {
    fn into_app_error(self, company_name: &str) -> AppError {
        match self {
            SearchError::WafBlocked { start } => AppError::collector(format!(
                "Eightfold ({company_name}) blocked by WAF at start={start}"
            )),
            SearchError::SmartApplyRequired => AppError::collector(format!(
                "Eightfold ({company_name}) requires SmartApply API"
            )),
            SearchError::Other(err) => err,
        }
    }
}

type SearchResult<T> = std::result::Result<T, SearchError>;

fn retry_after_seconds(response: &reqwest::Response) -> Option<f64> {
    response
        .headers()
        .get("Retry-After")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| {
            if !value.is_empty() && value.chars().all(|c| c.is_ascii_digit()) {
                value.parse::<f64>().ok()
            } else {
                None
            }
        })
}

fn is_pcsx_unavailable(body: &str) -> bool {
    let Ok(payload) = serde_json::from_str::<Value>(body) else {
        return false;
    };
    let message = payload
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_lowercase();
    message.contains("pcsx is not enabled") || message.contains("not authorized for pcsx")
}

fn page_count(data: &Value) -> usize {
    let Some(value) = data.get("count") else {
        return 0;
    };
    let count = match value {
        Value::Number(number) => number
            .as_i64()
            .or_else(|| number.as_u64().map(|v| v as i64))
            .or_else(|| number.as_f64().map(|v| v as i64)),
        Value::String(text) => text.trim().parse::<i64>().ok(),
        _ => None,
    };
    count.unwrap_or(0).max(0) as usize
}

fn page_positions(data: &Value) -> Vec<Value> {
    data.get("positions")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

async fn fetch_page_httpx(
    client: HttpClient,
    config: EightfoldConfig,
    start: usize,
) -> SearchResult<Value> {
    let url = format!("{}/api/pcsx/search", config.base_url);
    let start_text = start.to_string();
    let params = vec![
        ("domain".to_string(), config.domain.clone()),
        ("query".to_string(), String::new()),
        ("location".to_string(), String::new()),
        ("start".to_string(), start_text),
        ("sort_by".to_string(), "timestamp".to_string()),
    ];
    let headers = header_map(&[
        ("User-Agent", "Mozilla/5.0"),
        ("Accept", "application/json, text/plain, */*"),
    ]);

    for attempt in 1..=MAX_RETRIES {
        let response = client
            .inner()
            .get(&url)
            .query(&params)
            .headers(headers.clone())
            .timeout(config.timeout)
            .send()
            .await;
        let response = match response {
            Ok(response) => response,
            Err(exc) => {
                if attempt == MAX_RETRIES {
                    return Err(SearchError::Other(AppError::collector(format!(
                        "Eightfold ({}) fetch failed at start={start}: {exc}",
                        config.company_name
                    ))));
                }
                tokio::time::sleep(Duration::from_secs_f64(RETRY_BASE_DELAY * attempt as f64))
                    .await;
                continue;
            }
        };
        let status = response.status().as_u16();
        if status == 200 {
            let payload = response.json::<Value>().await.map_err(|exc| {
                SearchError::Other(AppError::collector(format!(
                    "Eightfold ({}) returned malformed JSON at start={start}: {exc}",
                    config.company_name
                )))
            })?;
            let data = payload
                .get("data")
                .and_then(Value::as_object)
                .map(|map| Value::Object(map.clone()))
                .unwrap_or_else(|| json!({}));
            return Ok(data);
        }
        if status == 403 {
            let body = response.text().await.unwrap_or_default();
            if is_pcsx_unavailable(&body) {
                return Err(SearchError::SmartApplyRequired);
            }
            return Err(SearchError::WafBlocked { start });
        }
        if status == 429 {
            if attempt == MAX_RETRIES {
                return Err(SearchError::Other(AppError::collector(format!(
                    "Eightfold ({}) rate-limited (429) at start={start} after {MAX_RETRIES} retries",
                    config.company_name
                ))));
            }
            let delay = retry_after_seconds(&response)
                .unwrap_or(RETRY_BASE_DELAY * 2f64.powi(attempt as i32));
            tokio::time::sleep(Duration::from_secs_f64(delay)).await;
            continue;
        }
        if (500..600).contains(&status) {
            if attempt == MAX_RETRIES {
                return Err(SearchError::Other(AppError::collector(format!(
                    "Eightfold ({}) returned {status} at start={start} after {MAX_RETRIES} retries",
                    config.company_name
                ))));
            }
            tokio::time::sleep(Duration::from_secs_f64(RETRY_BASE_DELAY * attempt as f64)).await;
            continue;
        }
        return Err(SearchError::Other(AppError::collector(format!(
            "Eightfold ({}) returned {status} at start={start}",
            config.company_name
        ))));
    }
    Err(SearchError::Other(AppError::collector(format!(
        "Eightfold ({}) exhausted retries at start={start}",
        config.company_name
    ))))
}

async fn fetch_page_smartapply(
    client: HttpClient,
    config: EightfoldConfig,
    start: usize,
) -> SearchResult<(Vec<Value>, usize)> {
    let url = format!("{}/api/apply/v2/jobs", config.base_url);
    let start_text = start.to_string();
    let params = vec![
        ("domain".to_string(), config.domain.clone()),
        ("query".to_string(), String::new()),
        ("location".to_string(), String::new()),
        ("start".to_string(), start_text),
        ("sort_by".to_string(), "timestamp".to_string()),
    ];
    let headers = header_map(&[
        ("User-Agent", "Mozilla/5.0"),
        ("Accept", "application/json, text/plain, */*"),
    ]);

    for attempt in 1..=MAX_RETRIES {
        let response = client
            .inner()
            .get(&url)
            .query(&params)
            .headers(headers.clone())
            .timeout(config.timeout)
            .send()
            .await;
        let response = match response {
            Ok(response) => response,
            Err(exc) => {
                if attempt == MAX_RETRIES {
                    return Err(SearchError::Other(AppError::collector(format!(
                        "Eightfold ({}) SmartApply fetch failed at start={start}: {exc}",
                        config.company_name
                    ))));
                }
                tokio::time::sleep(Duration::from_secs_f64(RETRY_BASE_DELAY * attempt as f64))
                    .await;
                continue;
            }
        };
        let status = response.status().as_u16();
        if status == 200 {
            let payload = response.json::<Value>().await.map_err(|exc| {
                SearchError::Other(AppError::collector(format!(
                    "Eightfold ({}) SmartApply returned malformed JSON at start={start}: {exc}",
                    config.company_name
                )))
            })?;
            let positions = payload
                .get("positions")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let count = payload
                .get("count")
                .and_then(integer_value)
                .unwrap_or(0)
                .max(0) as usize;
            return Ok((positions, count));
        }
        if matches!(status, 429 | 500 | 502 | 503 | 504) {
            if attempt == MAX_RETRIES {
                return Err(SearchError::Other(AppError::collector(format!(
                    "Eightfold ({}) SmartApply returned {status} at start={start} after {MAX_RETRIES} retries",
                    config.company_name
                ))));
            }
            let delay = retry_after_seconds(&response)
                .unwrap_or(RETRY_BASE_DELAY * 2f64.powi(attempt as i32));
            tokio::time::sleep(Duration::from_secs_f64(delay)).await;
            continue;
        }
        return Err(SearchError::Other(AppError::collector(format!(
            "Eightfold ({}) SmartApply returned {status} at start={start}",
            config.company_name
        ))));
    }
    Err(SearchError::Other(AppError::collector(format!(
        "Eightfold ({}) SmartApply exhausted retries at start={start}",
        config.company_name
    ))))
}

async fn fetch_via_httpx(
    ctx: &CollectorContext,
    config: &EightfoldConfig,
) -> SearchResult<Vec<Job>> {
    let first = fetch_page_httpx(ctx.client.clone(), config.clone(), 0).await?;
    let mut seen: HashSet<String> = HashSet::new();
    let mut all_jobs = Vec::new();
    collect_positions(&page_positions(&first), config, &mut seen, &mut all_jobs);
    let count = page_count(&first);
    if count <= PAGE_SIZE {
        return Ok(all_jobs);
    }
    let offsets: Vec<usize> = (PAGE_SIZE..count).step_by(PAGE_SIZE).collect();
    let results: Vec<SearchResult<Value>> = stream::iter(offsets)
        .map(|offset| {
            let client = ctx.client.clone();
            let config = config.clone();
            async move { fetch_page_httpx(client, config, offset).await }
        })
        .buffer_unordered(MAX_CONCURRENCY_HTTPX)
        .collect()
        .await;
    for result in results {
        let page = result?;
        collect_positions(&page_positions(&page), config, &mut seen, &mut all_jobs);
    }
    if ctx.include_descriptions && !all_jobs.is_empty() {
        enrich_jobs(ctx, config, &mut all_jobs).await;
    }
    Ok(all_jobs)
}

async fn fetch_via_smartapply(
    ctx: &CollectorContext,
    config: &EightfoldConfig,
) -> SearchResult<Vec<Job>> {
    let (first_positions, count) =
        fetch_page_smartapply(ctx.client.clone(), config.clone(), 0).await?;
    let mut seen: HashSet<String> = HashSet::new();
    let mut all_jobs = Vec::new();
    collect_positions(&first_positions, config, &mut seen, &mut all_jobs);
    if count <= PAGE_SIZE {
        return Ok(all_jobs);
    }
    let offsets: Vec<usize> = (PAGE_SIZE..count).step_by(PAGE_SIZE).collect();
    let results: Vec<SearchResult<(Vec<Value>, usize)>> = stream::iter(offsets)
        .map(|offset| {
            let client = ctx.client.clone();
            let config = config.clone();
            async move { fetch_page_smartapply(client, config, offset).await }
        })
        .buffer_unordered(MAX_CONCURRENCY_HTTPX)
        .collect()
        .await;
    for result in results {
        let (positions, _count) = result?;
        collect_positions(&positions, config, &mut seen, &mut all_jobs);
    }
    Ok(all_jobs)
}

async fn fetch_via_fallback(ctx: &CollectorContext, config: &EightfoldConfig) -> Result<Vec<Job>> {
    if browser::browser_is_enabled() {
        match fetch_via_browser(ctx, config).await {
            Ok(jobs) => return Ok(jobs),
            Err(error) => {
                openapply_logging::error_fields(
                    "collector_warning",
                    json!({
                        "collector": "eightfold",
                        "company": config.company_name,
                        "reason": "browser_fallback_failed",
                        "message": error.to_string(),
                    }),
                );
            }
        }
    }
    let first = fetch_page_fallback(ctx, config, 0).await?;
    let mut seen: HashSet<String> = HashSet::new();
    let mut all_jobs = Vec::new();
    collect_positions(&page_positions(&first), config, &mut seen, &mut all_jobs);
    let count = page_count(&first);
    if count <= PAGE_SIZE {
        return Ok(all_jobs);
    }
    let mut offset = PAGE_SIZE;
    while offset < count {
        let page = fetch_page_fallback(ctx, config, offset).await?;
        collect_positions(&page_positions(&page), config, &mut seen, &mut all_jobs);
        offset += PAGE_SIZE;
    }
    Ok(all_jobs)
}

fn fallback_url(config: &EightfoldConfig, start: usize) -> String {
    let pairs = [
        ("domain", config.domain.clone()),
        ("query", String::new()),
        ("location", String::new()),
        ("start", start.to_string()),
        ("sort_by", "timestamp".to_string()),
    ];
    format!(
        "{}/api/pcsx/search?{}",
        config.base_url,
        crate::collectors::helpers::url_encode_query(&pairs)
    )
}

async fn fetch_via_browser(ctx: &CollectorContext, config: &EightfoldConfig) -> Result<Vec<Job>> {
    let page = ctx.browser.open_page("Eightfold").await?;
    let result = async {
        page.navigate(&config.base_url, config.timeout).await?;
        let payload = page
            .fetch_json(&fallback_url(config, 0), config.timeout)
            .await?;
        let data = payload
            .get("data")
            .and_then(Value::as_object)
            .map(|map| Value::Object(map.clone()))
            .unwrap_or_else(|| json!({}));
        let mut seen: HashSet<String> = HashSet::new();
        let mut all_jobs = Vec::new();
        collect_positions(&page_positions(&data), config, &mut seen, &mut all_jobs);
        let count = page_count(&data);
        let mut start = PAGE_SIZE;
        while start < count {
            let payload = page
                .fetch_json(&fallback_url(config, start), config.timeout)
                .await?;
            let data = payload
                .get("data")
                .and_then(Value::as_object)
                .map(|map| Value::Object(map.clone()))
                .unwrap_or_else(|| json!({}));
            collect_positions(&page_positions(&data), config, &mut seen, &mut all_jobs);
            start += PAGE_SIZE;
        }
        Ok::<Vec<Job>, AppError>(all_jobs)
    }
    .await;
    page.close().await;
    result
}

async fn fetch_page_fallback(
    ctx: &CollectorContext,
    config: &EightfoldConfig,
    start: usize,
) -> Result<Value> {
    let url = format!("{}/api/pcsx/search", config.base_url);
    let params = vec![
        ("domain".to_string(), config.domain.clone()),
        ("query".to_string(), String::new()),
        ("location".to_string(), String::new()),
        ("start".to_string(), start.to_string()),
        ("sort_by".to_string(), "timestamp".to_string()),
    ];
    let response = ctx
        .client
        .request(
            Method::GET,
            &url,
            RequestOptions {
                headers: header_map(&[
                    ("User-Agent", "Mozilla/5.0"),
                    ("Accept", "application/json, text/plain, */*"),
                ]),
                params,
                max_retries: 1,
                retryable_statuses: Vec::new(),
                allow_not_found: false,
                ..Default::default()
            },
        )
        .await
        .map_err(|err| {
            AppError::collector(format!(
                "Eightfold ({}) httpcloak failed at start={start}: {err}",
                config.company_name
            ))
        })?;
    let payload = response.json::<Value>().await.map_err(|err| {
        AppError::collector(format!(
            "Eightfold ({}) httpcloak returned malformed JSON at start={start}: {err}",
            config.company_name
        ))
    })?;
    let data = payload
        .get("data")
        .and_then(Value::as_object)
        .map(|map| Value::Object(map.clone()))
        .unwrap_or_else(|| json!({}));
    Ok(data)
}

fn collect_positions(
    positions: &[Value],
    config: &EightfoldConfig,
    seen: &mut HashSet<String>,
    all_jobs: &mut Vec<Job>,
) {
    for item in positions {
        let Some(object) = item.as_object() else {
            continue;
        };
        let job = parse_job(object, config);
        let key = job.ats_id.clone().unwrap_or_default();
        if seen.contains(&key) {
            continue;
        }
        if job.ats_id.is_none() {
            continue;
        }
        seen.insert(key);
        all_jobs.push(job);
    }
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

fn integer_value(value: &Value) -> Option<i64> {
    match value {
        Value::Number(number) => number
            .as_i64()
            .or_else(|| number.as_u64().map(|v| v as i64)),
        Value::String(text) => text.trim().parse::<i64>().ok(),
        _ => None,
    }
}

fn parse_job(item: &Map<String, Value>, config: &EightfoldConfig) -> Job {
    let ats_id = first_truthy_string(
        item,
        &[
            "displayJobId",
            "display_job_id",
            "id",
            "atsJobId",
            "ats_job_id",
        ],
    )
    .unwrap_or_default();

    let position = first_truthy_string(
        item,
        &[
            "canonicalPositionUrl",
            "canonical_position_url",
            "positionUrl",
            "position_url",
        ],
    )
    .unwrap_or_default();
    let url = if position.starts_with('/') {
        format!("{}{}", config.job_url_host, position)
    } else if !position.is_empty() {
        position
    } else {
        format!("{}/careers/job/{}", config.job_url_host, ats_id)
    };

    let requisition_id = first_truthy_string(
        item,
        &["atsJobId", "ats_job_id", "displayJobId", "display_job_id"],
    )
    .filter(|value| value != &ats_id);

    let mut raw = Map::new();
    for key in [
        "workLocationOption",
        "work_location_option",
        "locationFlexibility",
        "location_flexibility",
        "category",
        "team",
        "businessUnit",
        "business_unit",
        "skills",
        "yearsOfExperience",
        "employmentType",
    ] {
        if let Some(value) = item.get(key) {
            if python_truthy(value) {
                raw.insert(key.to_string(), value.clone());
            }
        }
    }

    let title = first_truthy_string(item, &["name", "posting_name", "title"])
        .unwrap_or_else(|| "Untitled".to_string());
    let description = {
        let cleaned = strip_html(
            item.get("job_description")
                .and_then(Value::as_str)
                .unwrap_or(""),
        );
        if cleaned.is_empty() {
            None
        } else {
            Some(cleaned)
        }
    };
    let posted_at = parse_ts(first_truthy_value(
        item,
        &["postedTs", "creationTs", "t_create", "t_update"],
    ));
    let department = item
        .get("department")
        .and_then(|value| value_to_string(Some(value)));

    let mut job = Job::new(
        url,
        title,
        config.company_name.clone(),
        AtsType::Eightfold,
        Some(ats_id),
    );
    job.location = format_location(item);
    job.is_remote = extract_remote(item);
    job.department = department;
    job.requisition_id = requisition_id;
    job.description = description;
    job.posted_at = posted_at;
    job.raw = if raw.is_empty() {
        None
    } else {
        Some(Value::Object(raw))
    };
    job
}

fn parse_ts(value: Option<&Value>) -> Option<String> {
    match value? {
        Value::String(text) => parse_iso_datetime(Some(text.as_str())),
        Value::Number(number) => {
            let num = number.as_f64()?;
            let seconds = if num > 1e10 { num / 1000.0 } else { num };
            let whole = seconds.floor() as i64;
            let nanos = ((seconds - seconds.floor()) * 1_000_000_000.0).max(0.0) as u32;
            chrono::DateTime::<chrono::Utc>::from_timestamp(whole, nanos)
                .map(|dt| dt.to_rfc3339_opts(chrono::SecondsFormat::Secs, false))
        }
        _ => None,
    }
}

fn format_location(item: &Map<String, Value>) -> Option<String> {
    for key in ["standardizedLocations", "locations"] {
        let Some(locations) = item.get(key).and_then(Value::as_array) else {
            continue;
        };
        if locations.is_empty() {
            continue;
        }
        let first = &locations[0];
        if let Some(text) = first.as_str() {
            let trimmed = text.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
            continue;
        }
        if let Some(map) = first.as_object() {
            return first_truthy_string(map, &["city", "country", "name"]);
        }
    }
    let primary = first_truthy_value(item, &["primaryLocation", "primary_location"])?;
    if let Some(map) = primary.as_object() {
        return first_truthy_string(map, &["city", "country"]);
    }
    if let Some(text) = primary.as_str() {
        return Some(text.to_string());
    }
    None
}

fn extract_remote(item: &Map<String, Value>) -> Option<bool> {
    let mut result = None;
    for key in [
        "workLocationOption",
        "work_location_option",
        "locationFlexibility",
        "location_flexibility",
    ] {
        let Some(value) = item.get(key).and_then(Value::as_str) else {
            continue;
        };
        let norm = value.trim().to_lowercase();
        if norm.is_empty() {
            continue;
        }
        if norm.contains("remote") || norm.contains("work from home") || norm.contains("wfh") {
            return Some(true);
        }
        if matches!(
            norm.as_str(),
            "onsite" | "on-site" | "in office" | "in-office" | "office"
        ) {
            result = Some(false);
        }
    }
    result
}

fn position_id_from_url(url: &str) -> Option<String> {
    if url.trim().is_empty() {
        return None;
    }
    let trimmed = url.trim_end_matches('/');
    let tail = trimmed.rsplit('/').next()?;
    if !tail.is_empty() && tail.chars().all(|c| c.is_ascii_digit()) {
        Some(tail.to_string())
    } else {
        None
    }
}

async fn fetch_detail_description(
    client: &HttpClient,
    base_url: &str,
    domain: &str,
    position_id: &str,
) -> Option<String> {
    let url = format!("{base_url}/api/pcsx/position_details");
    let response = client
        .request(
            Method::GET,
            &url,
            RequestOptions {
                headers: header_map(&[
                    ("User-Agent", "Mozilla/5.0"),
                    ("Accept", "application/json"),
                ]),
                params: vec![
                    ("position_id".to_string(), position_id.to_string()),
                    ("domain".to_string(), domain.to_string()),
                    ("hl".to_string(), "en".to_string()),
                ],
                max_retries: 1,
                retryable_statuses: Vec::new(),
                allow_not_found: true,
                ..Default::default()
            },
        )
        .await
        .ok()?;
    if response.status().as_u16() != 200 {
        return None;
    }
    let payload = response.json::<Value>().await.ok()?;
    let data = payload.get("data")?.as_object()?;
    let desc_html = data.get("jobDescription")?.as_str()?;
    if desc_html.trim().is_empty() {
        return None;
    }
    let unescaped = html_unescape(desc_html).trim().to_string();
    if unescaped.is_empty() {
        None
    } else {
        Some(truncate_chars(&unescaped, 25_000))
    }
}

async fn enrich_jobs(ctx: &CollectorContext, config: &EightfoldConfig, jobs: &mut Vec<Job>) {
    let urls: Vec<String> = jobs.iter().map(|job| job.url.clone()).collect();
    let client = ctx.client.clone();
    let base_url = config.base_url.clone();
    let domain = config.domain.clone();
    let results: Vec<(usize, Option<String>)> = stream::iter(urls.into_iter().enumerate())
        .map(|(index, url)| {
            let client = client.clone();
            let base_url = base_url.clone();
            let domain = domain.clone();
            async move {
                let description = match position_id_from_url(&url) {
                    Some(position_id) => {
                        fetch_detail_description(&client, &base_url, &domain, &position_id).await
                    }
                    None => None,
                };
                (index, description)
            }
        })
        .buffer_unordered(DETAIL_CONCURRENCY)
        .collect()
        .await;
    for (index, description) in results {
        if let Some(description) = description {
            let missing = jobs[index]
                .description
                .as_deref()
                .map(|existing| existing.is_empty())
                .unwrap_or(true);
            if missing {
                jobs[index].description = Some(description);
            }
        }
    }
}
