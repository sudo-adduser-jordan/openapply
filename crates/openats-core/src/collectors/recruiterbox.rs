use std::collections::HashSet;

use async_trait::async_trait;
use reqwest::Method;
use serde_json::{Map, Value};

use crate::collectors::helpers::{html_unescape, parse_iso_datetime, truncate_chars};
use crate::collectors::{Collector, CollectorContext};
use crate::error::{AppError, Result};
use crate::http::{header_map, RequestOptions};
use crate::models::{AtsType, EmploymentType, Job};

const API_URL: &str = "https://jsapi.recruiterbox.com/v1/openings";
const PAGE_LIMIT: usize = 100;
const MAX_RETRIES: u32 = 3;
const RETRY_BASE_DELAY: f64 = 1.5;

const TYPE_MAP: &[(&str, EmploymentType)] = &[
    ("full_time", EmploymentType::FullTime),
    ("part_time", EmploymentType::PartTime),
    ("contract", EmploymentType::Contract),
    ("intern", EmploymentType::Intern),
    ("internship", EmploymentType::Intern),
    ("temporary", EmploymentType::Temporary),
];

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

fn value_str_trimmed(value: Option<&Value>) -> String {
    let Some(value) = value else {
        return String::new();
    };
    if !truthy(Some(value)) {
        return String::new();
    }
    match value {
        Value::String(s) => s.trim().to_string(),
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

fn map_employment_type(value: Option<&Value>) -> Option<String> {
    let position_type = match value {
        Some(Value::String(s)) => s.to_lowercase(),
        _ => return None,
    };
    TYPE_MAP
        .iter()
        .find(|entry| entry.0 == position_type.as_str())
        .map(|entry| entry.1.as_str().to_string())
}

fn html_unescape_for_desc(value: Option<&Value>, cap: usize) -> Option<String> {
    let raw = match value {
        Some(Value::String(s)) => s,
        _ => return None,
    };
    let unescaped = html_unescape(raw);
    let trimmed = unescaped.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(truncate_chars(trimmed, cap))
    }
}

fn format_location(value: Option<&Value>) -> Option<String> {
    let location = value?.as_object()?;
    let mut parts = Vec::new();
    for key in ["city", "state", "country"] {
        if let Some(Value::String(field)) = location.get(key) {
            let trimmed = field.trim();
            if !trimmed.is_empty() {
                parts.push(trimmed.to_string());
            }
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join(", "))
    }
}

fn parse_opening(item: &Map<String, Value>, slug: &str) -> Option<Job> {
    let ats_id = value_str_trimmed(item.get("id"));
    let title = value_str_trimmed(item.get("title"));
    let url_value = item
        .get("hosted_url")
        .filter(|value| truthy(Some(*value)))
        .or_else(|| item.get("url").filter(|value| truthy(Some(*value))));
    let url = match url_value {
        Some(Value::String(s)) => s.clone(),
        Some(value) => py_string(value),
        None => String::new(),
    };
    if ats_id.is_empty() || title.is_empty() || url.is_empty() {
        return None;
    }

    let company_raw = match item.get("client_name") {
        Some(Value::String(s)) if !s.is_empty() => s.trim().to_string(),
        Some(value) if truthy(Some(value)) => py_string(value).trim().to_string(),
        _ => String::new(),
    };
    let company = if company_raw.is_empty() {
        slug.to_string()
    } else {
        company_raw
    };

    let is_remote = match item.get("allows_remote") {
        Some(Value::Bool(flag)) => Some(*flag),
        _ => None,
    };

    let mut raw = Map::new();
    for key in [
        "position_type",
        "experience",
        "education",
        "industry",
        "department",
        "category",
        "responsibilities",
    ] {
        if let Some(value) = item.get(key) {
            if truthy(Some(value)) {
                raw.insert(key.to_string(), value.clone());
            }
        }
    }

    let date_value = if item
        .get("created_on")
        .map(|value| truthy(Some(value)))
        .unwrap_or(false)
    {
        item.get("created_on")
    } else {
        item.get("updated_on")
    };

    let mut job = Job::new(url, title, company, AtsType::Recruiterbox, Some(ats_id));
    job.location = format_location(item.get("location"));
    job.is_remote = is_remote;
    job.employment_type = map_employment_type(item.get("position_type"));
    job.description = html_unescape_for_desc(item.get("description"), 25_000);
    job.posted_at = parse_iso_datetime(date_value.and_then(Value::as_str));
    job.raw = if raw.is_empty() {
        None
    } else {
        Some(Value::Object(raw))
    };
    Some(job)
}

async fn handle_bad_request(
    ctx: &CollectorContext,
    slug: &str,
    offset: usize,
    headers: reqwest::header::HeaderMap,
) -> Result<Value> {
    let mut url = url::Url::parse(API_URL)
        .map_err(|err| AppError::collector(format!("Recruiterbox invalid API URL: {err}")))?;
    {
        let mut query = url.query_pairs_mut();
        query.append_pair("client_name", slug);
        query.append_pair("offset", &offset.to_string());
        query.append_pair("limit", &PAGE_LIMIT.to_string());
    }
    let response = ctx
        .client
        .inner()
        .get(url)
        .headers(headers)
        .timeout(ctx.timeout)
        .send()
        .await
        .map_err(|err| {
            AppError::collector(format!(
                "Recruiterbox fetch failed for {slug} at offset={offset}: {err}"
            ))
        })?;
    let text = response.text().await.unwrap_or_default();
    let err: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    let contains_invalid = match err.get("client_name") {
        Some(Value::String(name)) => name.contains("Invalid client name"),
        Some(Value::Null) | None => false,
        Some(other) => py_string(other).contains("Invalid client name"),
    };
    if contains_invalid {
        return Err(AppError::not_found(format!(
            "Recruiterbox tenant not found: {slug}"
        )));
    }
    let detail = if truthy(Some(&err)) {
        err.to_string()
    } else {
        truncate_chars(&text, 120)
    };
    Err(AppError::collector(format!(
        "Recruiterbox 400 for {slug}: {detail}"
    )))
}

async fn fetch_page(ctx: &CollectorContext, slug: &str, offset: usize) -> Result<Value> {
    let headers = header_map(&[
        ("User-Agent", "Mozilla/5.0"),
        ("Accept", "application/json"),
    ]);
    let params = vec![
        ("client_name".to_string(), slug.to_string()),
        ("offset".to_string(), offset.to_string()),
        ("limit".to_string(), PAGE_LIMIT.to_string()),
    ];
    let response = ctx
        .client
        .request(
            Method::GET,
            API_URL,
            RequestOptions {
                headers: headers.clone(),
                params,
                max_retries: MAX_RETRIES,
                retry_base_delay: RETRY_BASE_DELAY,
                retryable_statuses: vec![429],
                allow_not_found: true,
                ..Default::default()
            },
        )
        .await;
    let response = match response {
        Ok(response) => response,
        Err(AppError::Status(400)) => {
            return handle_bad_request(ctx, slug, offset, headers).await;
        }
        Err(AppError::Status(code)) => {
            return Err(AppError::collector(format!(
                "Recruiterbox returned {code} for {slug} at offset={offset}"
            )));
        }
        Err(AppError::CompanyNotFound(_)) => {
            return Err(AppError::not_found(format!(
                "Recruiterbox tenant not found: {slug}"
            )));
        }
        Err(other) => {
            return Err(AppError::collector(format!(
                "Recruiterbox fetch failed for {slug} at offset={offset}: {other}"
            )));
        }
    };
    let status = response.status().as_u16();
    if status == 404 {
        return Err(AppError::not_found(format!(
            "Recruiterbox tenant not found: {slug}"
        )));
    }
    if status != 200 {
        return Err(AppError::collector(format!(
            "Recruiterbox returned {status} for {slug} at offset={offset}"
        )));
    }
    let text = response.text().await?;
    serde_json::from_str(&text).map_err(|err| {
        AppError::collector(format!(
            "Recruiterbox returned malformed JSON for {slug}: {err}"
        ))
    })
}

#[derive(Debug, Clone, Copy)]
pub struct RecruiterboxCollector;

#[async_trait]
impl Collector for RecruiterboxCollector {
    fn ats(&self) -> AtsType {
        AtsType::Recruiterbox
    }

    async fn fetch(&self, ctx: &CollectorContext) -> Result<Vec<Job>> {
        let slug = ctx.company.slug.as_str();
        let mut seen: HashSet<String> = HashSet::new();
        let mut jobs = Vec::new();
        let mut offset: usize = 0;
        loop {
            let payload = fetch_page(ctx, slug, offset).await?;
            let (meta, objects) = match payload.as_object() {
                Some(object) => {
                    let meta = object.get("meta").and_then(Value::as_object);
                    let objects: Vec<&Value> = match object.get("objects") {
                        Some(Value::Array(items)) => items.iter().collect(),
                        _ => Vec::new(),
                    };
                    (meta, objects)
                }
                None => (None, Vec::new()),
            };
            for item in &objects {
                let Some(object) = item.as_object() else {
                    continue;
                };
                if let Some(job) = parse_opening(object, slug) {
                    if let Some(ats_id) = job.ats_id.clone() {
                        if seen.insert(ats_id) {
                            jobs.push(job);
                        }
                    }
                }
            }
            if objects.is_empty() {
                break;
            }
            let total = meta
                .and_then(|meta_map| meta_map.get("total"))
                .and_then(Value::as_i64);
            offset += objects.len();
            if let Some(total) = total {
                if offset as i64 >= total {
                    break;
                }
            } else if objects.len() < PAGE_LIMIT {
                break;
            }
        }
        Ok(jobs)
    }
}

pub fn create() -> Box<dyn Collector> {
    Box::new(RecruiterboxCollector)
}
