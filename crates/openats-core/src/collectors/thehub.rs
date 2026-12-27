use async_trait::async_trait;
use futures_util::future::join_all;
use serde_json::{Map, Value};
use std::collections::HashSet;

use crate::collectors::helpers::{parse_iso_datetime, strip_html, truncate_chars};
use crate::collectors::{Collector, CollectorContext};
use crate::error::{AppError, Result};
use crate::http::{header_map, HttpClient, RequestOptions};
use crate::models::{AtsType, Job};

const API_URL: &str = "https://thehub.io/api/v2/jobs";
const DETAIL_API_URL_TEMPLATE: &str = "https://thehub.io/api/jobs/{job_id}";
const MARKETS: &[Option<&str>] = &[
    None,
    Some("DK"),
    Some("SE"),
    Some("NO"),
    Some("FI"),
    Some("IS"),
    Some("EU"),
];
const JOB_URL_TEMPLATE: &str = "https://thehub.io/jobs/{job_id}";
const MAX_CONCURRENCY: usize = 4;
const MAX_RETRIES: u32 = 3;
const RETRY_BASE_DELAY: f64 = 1.5;
const MAX_PAGES: usize = 200;

#[derive(Debug, Clone, Copy, Default)]
pub struct TheHubCollector;

pub fn create() -> Box<dyn Collector> {
    Box::new(TheHubCollector)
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

fn format_location(loc: &Map<String, Value>) -> Option<String> {
    let address = loc
        .get("address")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    if !address.is_empty() {
        return Some(address.to_string());
    }
    let parts: Vec<&str> = ["locality", "country"]
        .iter()
        .filter_map(|key| loc.get(*key).and_then(Value::as_str))
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .collect();
    if parts.is_empty() {
        None
    } else {
        Some(parts.join(", "))
    }
}

fn to_pos_float(value: Option<&Value>) -> Option<f64> {
    match value? {
        Value::Number(n) => n.as_f64().filter(|v| *v > 0.0),
        Value::String(s) => s.trim().parse::<f64>().ok().filter(|v| *v > 0.0),
        _ => None,
    }
}

fn parse_salary(
    _salary: Option<&Value>,
    salary_range: Option<&Value>,
) -> (Option<f64>, Option<f64>, Option<String>) {
    if let Some(range) = salary_range.and_then(Value::as_object) {
        let lo = ["from", "min", "low"]
            .iter()
            .find_map(|key| range.get(*key).filter(|v| truthy(v)));
        let hi = ["to", "max", "high"]
            .iter()
            .find_map(|key| range.get(*key).filter(|v| truthy(v)));
        let cur = range
            .get("currency")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let lo_f = to_pos_float(lo);
        let hi_f = to_pos_float(hi);
        if lo_f.is_some() || hi_f.is_some() {
            return (lo_f, hi_f, cur);
        }
    }
    (None, None, None)
}

fn parse_item(item: &Map<String, Value>) -> Option<Job> {
    let raw_id = item
        .get("id")
        .filter(|v| truthy(v))
        .or_else(|| item.get("_id").filter(|v| truthy(v)));
    let ats_id = raw_id
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let title = item
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    if ats_id.is_empty() || title.is_empty() {
        return None;
    }

    let status = item
        .get("status")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_uppercase();
    if status != "ACTIVE" {
        return None;
    }

    let company = item
        .get("company")
        .and_then(Value::as_object)
        .and_then(|c| c.get("name"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let company = if company.is_empty() {
        "Unknown".to_string()
    } else {
        company
    };

    let empty_map = Map::new();
    let location_obj = item
        .get("location")
        .and_then(Value::as_object)
        .unwrap_or(&empty_map);
    let location = format_location(location_obj);

    let is_remote = item.get("isRemote").map(truthy).unwrap_or(false);

    let description = match item.get("description") {
        Some(Value::String(raw)) if !raw.is_empty() && !raw.trim().is_empty() => {
            let cleaned = strip_html(raw);
            let truncated = truncate_chars(&cleaned, 25_000);
            if truncated.is_empty() {
                None
            } else {
                Some(truncated)
            }
        }
        _ => None,
    };

    let date_value = ["publishedAt", "approvedAt", "createdAt"]
        .iter()
        .find_map(|key| item.get(*key).filter(|v| truthy(v)));
    let posted_at = parse_iso_datetime(date_value.and_then(Value::as_str));

    let (salary_min, salary_max, salary_currency) =
        parse_salary(item.get("salary"), item.get("salaryRange"));

    let cc = item.get("countryCode");
    let country_iso = match cc {
        Some(Value::String(s)) => {
            let trimmed = s.trim();
            if trimmed.chars().count() == 2 {
                Some(trimmed.to_uppercase())
            } else {
                None
            }
        }
        _ => None,
    };

    let mut raw = Map::new();
    if let Some(equity) = item.get("equity").filter(|v| truthy(v)) {
        raw.insert("equity".to_string(), equity.clone());
    }
    if let Some(cc) = cc.filter(|v| truthy(v)) {
        raw.insert("country_code".to_string(), cc.clone());
    }
    if let Some(roles) = item.get("jobRoles").and_then(Value::as_array) {
        if !roles.is_empty() {
            raw.insert(
                "job_role_ids".to_string(),
                Value::Array(roles.iter().take(10).cloned().collect()),
            );
        }
    }
    if let Some(position_types) = item.get("jobPositionTypes").and_then(Value::as_array) {
        if !position_types.is_empty() {
            raw.insert(
                "job_position_type_ids".to_string(),
                Value::Array(position_types.iter().take(5).cloned().collect()),
            );
        }
    }

    let coordinates = item
        .get("geoLocation")
        .and_then(Value::as_object)
        .and_then(|geo| geo.get("center"))
        .and_then(Value::as_object)
        .and_then(|center| center.get("coordinates"))
        .and_then(Value::as_array);
    let lon = coordinates
        .and_then(|values| values.first())
        .and_then(|value| to_pos_float(Some(value)));
    let lat = coordinates
        .and_then(|values| values.get(1))
        .and_then(|value| to_pos_float(Some(value)));
    let apply_url = item
        .get("applyUrl")
        .or_else(|| item.get("url"))
        .and_then(Value::as_str)
        .filter(|value| value.starts_with("http"))
        .map(str::to_string);
    let url = JOB_URL_TEMPLATE.replace("{job_id}", &ats_id);
    let mut job = Job::new(url, title, company, AtsType::Thehub, Some(ats_id));
    job.location = location;
    job.country_iso = country_iso;
    job.lat = lat;
    job.lon = lon;
    job.apply_url = apply_url;
    job.is_remote = Some(is_remote);
    job.salary_currency = salary_currency.clone();
    job.salary_period = if salary_currency.is_some() {
        Some("YEAR".to_string())
    } else {
        None
    };
    job.salary_min = salary_min;
    job.salary_max = salary_max;
    job.description = description;
    job.posted_at = posted_at;
    job.raw = if raw.is_empty() {
        None
    } else {
        Some(Value::Object(raw))
    };
    Some(job)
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

async fn fetch_page(
    client: &HttpClient,
    page: usize,
    market: Option<&str>,
) -> Result<Map<String, Value>> {
    let mut params = vec![("page".to_string(), page.to_string())];
    if let Some(market) = market {
        params.push(("countryCode".to_string(), market.to_string()));
    }
    let response = client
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
        .await?;
    let payload: Value = response.json().await.map_err(|e| {
        AppError::Collector(format!("The Hub returned non-JSON at page={page}: {e}"))
    })?;
    match payload {
        Value::Object(map) => Ok(map),
        _ => Err(AppError::Collector(format!(
            "The Hub returned non-object JSON at page={page}"
        ))),
    }
}

async fn fetch_detail(client: &HttpClient, job_id: &str) -> Option<Map<String, Value>> {
    let url = DETAIL_API_URL_TEMPLATE.replace("{job_id}", job_id);
    let response = client
        .request(
            reqwest::Method::GET,
            &url,
            RequestOptions {
                headers: header_map(&[
                    ("User-Agent", "Mozilla/5.0"),
                    ("Accept", "application/json"),
                ]),
                max_retries: MAX_RETRIES,
                retry_base_delay: RETRY_BASE_DELAY,
                retryable_statuses: vec![429],
                allow_not_found: true,
                ..Default::default()
            },
        )
        .await
        .ok()?;
    let payload: Value = response.json().await.ok()?;
    payload.get("doc").and_then(Value::as_object).cloned()
}

#[async_trait]
impl Collector for TheHubCollector {
    fn ats(&self) -> AtsType {
        AtsType::Thehub
    }

    async fn fetch(&self, ctx: &CollectorContext) -> Result<Vec<Job>> {
        let mut market_jobs: Vec<Job> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        for market in MARKETS {
            let first = fetch_page(&ctx.client, 1, *market).await?;
            let pages_total = match first.get("pages").filter(|v| truthy(v)) {
                Some(v) => py_int(Some(v)).max(0) as usize,
                None => 1,
            };
            absorb_documents(first.get("docs"), &mut seen, &mut market_jobs);
            let page_count = pages_total.min(MAX_PAGES);
            if page_count > 1 {
                let pages: Vec<usize> = (2..=page_count).collect();
                for chunk in pages.chunks(MAX_CONCURRENCY) {
                    let futures = chunk
                        .iter()
                        .map(|page| fetch_page(&ctx.client, *page, *market));
                    let results = join_all(futures).await;
                    for result in results {
                        let payload = result?;
                        absorb_documents(payload.get("docs"), &mut seen, &mut market_jobs);
                    }
                }
            }
        }
        if !ctx.include_descriptions || market_jobs.is_empty() {
            return Ok(market_jobs);
        }
        let mut detailed: Vec<Job> = Vec::new();
        for chunk in market_jobs.chunks(MAX_CONCURRENCY) {
            let futures = chunk.iter().map(|job| {
                let client = ctx.client.clone();
                let job = job.clone();
                async move {
                    let id = job.ats_id.clone().unwrap_or_default();
                    match fetch_detail(&client, &id).await {
                        Some(doc) => parse_item(&doc).unwrap_or(job),
                        None => job,
                    }
                }
            });
            detailed.extend(join_all(futures).await);
        }
        let mut deduped = Vec::new();
        let mut final_seen = HashSet::new();
        for job in detailed {
            if let Some(id) = job.ats_id.clone() {
                if final_seen.insert(id) {
                    deduped.push(job);
                }
            }
        }
        Ok(deduped)
    }
}
