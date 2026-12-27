use std::collections::HashSet;
use std::time::Duration;

use async_trait::async_trait;
use futures_util::future::join_all;
use reqwest::Method;
use serde_json::{json, Map, Value};

use crate::collectors::helpers::truncate_chars;
use crate::collectors::{Collector, CollectorContext};
use crate::error::{AppError, Result};
use crate::http::{header_map, HttpClient, RequestOptions};
use crate::models::{AtsType, Job};

const API_ROOT: &str = "https://www.wanted.co.kr";
const JOBS_PATH: &str = "/api/v4/jobs";
const DETAIL_PATH_TEMPLATE: &str = "/api/chaos/jobs/v5/{job_id}/details";
const PER_PAGE: i64 = 100;
const MAX_CONCURRENCY: usize = 4;
const MAX_RETRIES: u32 = 4;
const RETRY_BASE_DELAY: f64 = 1.5;
const DEFAULT_COUNTRIES: &[&str] = &["kr", "jp"];

#[derive(Debug, Clone, Copy)]
pub struct WantedCollector;

#[async_trait]
impl Collector for WantedCollector {
    fn ats(&self) -> AtsType {
        AtsType::Wanted
    }

    async fn fetch(&self, ctx: &CollectorContext) -> Result<Vec<Job>> {
        let country_futures = DEFAULT_COUNTRIES.iter().map(|country| {
            let client = ctx.client.clone();
            let country = country.to_string();
            async move { fetch_country(&client, &country).await }
        });
        let country_results = join_all(country_futures).await;

        let mut jobs = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        for result in country_results {
            for job in result? {
                if let Some(ats_id) = job.ats_id.clone() {
                    if seen.insert(ats_id) {
                        jobs.push(job);
                    }
                }
            }
        }

        if ctx.include_descriptions && !jobs.is_empty() {
            let mut index = 0;
            while index < jobs.len() {
                let end = (index + MAX_CONCURRENCY).min(jobs.len());
                let futures = jobs[index..end].iter().map(|job| {
                    let client = ctx.client.clone();
                    let job = job.clone();
                    async move { fetch_job_description(&client, &job).await }
                });
                let results = join_all(futures).await;
                for (offset, description) in results.into_iter().enumerate() {
                    if let Some(description) = description {
                        let job = &mut jobs[index + offset];
                        let existing_falsy = job
                            .description
                            .as_deref()
                            .map(|value| value.is_empty())
                            .unwrap_or(true);
                        if existing_falsy {
                            job.description = Some(description);
                        }
                    }
                }
                index = end;
                if index < jobs.len() {
                    tokio::time::sleep(Duration::from_millis(1250)).await;
                }
            }
        }

        Ok(jobs)
    }

    async fn get_description(&self, ctx: &CollectorContext, job: &Job) -> Result<Option<String>> {
        if let Some(description) = &job.description {
            if !description.is_empty() {
                return Ok(Some(description.clone()));
            }
        }
        match fetch_job_description(&ctx.client, job).await {
            Some(description) => {
                let existing_falsy = job
                    .description
                    .as_deref()
                    .map(|value| value.is_empty())
                    .unwrap_or(true);
                if existing_falsy {
                    Ok(Some(description))
                } else {
                    Ok(job.description.clone())
                }
            }
            None => Ok(job.description.clone()),
        }
    }
}

pub fn create() -> Box<dyn Collector> {
    Box::new(WantedCollector)
}

async fn fetch_country(client: &HttpClient, country: &str) -> Result<Vec<Job>> {
    let mut jobs = Vec::new();
    let mut url = format!("{API_ROOT}{JOBS_PATH}?country={country}&limit={PER_PAGE}&offset=0");
    loop {
        let payload = request_json(client, &url).await?;
        let items = match payload.get("data").and_then(Value::as_array) {
            Some(items) if !items.is_empty() => items,
            _ => return Ok(jobs),
        };
        for item in items {
            if let Some(job) = parse_job(item, country) {
                jobs.push(job);
            }
        }
        let next_path = payload
            .get("links")
            .and_then(Value::as_object)
            .and_then(|links| links.get("next"))
            .and_then(Value::as_str)
            .filter(|path| !path.is_empty());
        let Some(next_path) = next_path else {
            return Ok(jobs);
        };
        url = if next_path.starts_with("http") {
            next_path.to_string()
        } else {
            format!("{API_ROOT}{next_path}")
        };
    }
}

async fn fetch_job_description(client: &HttpClient, job: &Job) -> Option<String> {
    let ats_id = job.ats_id.as_deref()?;
    if ats_id.is_empty() {
        return None;
    }
    let path = DETAIL_PATH_TEMPLATE.replace("{job_id}", ats_id);
    let url = format!("{API_ROOT}{path}");
    let payload = request_json(client, &url).await.ok()?;
    let detail = payload
        .get("data")
        .and_then(Value::as_object)
        .and_then(|data| data.get("job"))
        .and_then(Value::as_object)
        .and_then(|job| job.get("detail"))
        .and_then(Value::as_object)
        .or_else(|| {
            payload
                .get("job")
                .and_then(Value::as_object)
                .and_then(|job| job.get("detail"))
                .and_then(Value::as_object)
        });
    let description = compose_description(detail)?;
    if description.is_empty() {
        None
    } else {
        Some(truncate_chars(&description, 25_000))
    }
}

async fn request_json(client: &HttpClient, url: &str) -> Result<Value> {
    let options = RequestOptions {
        headers: header_map(&[
            (
                "User-Agent",
                "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/143.0.0.0 Safari/537.36",
            ),
            ("Accept", "application/json"),
        ]),
        max_retries: MAX_RETRIES,
        retry_base_delay: RETRY_BASE_DELAY,
        retryable_statuses: vec![429],
        ..Default::default()
    };
    match client.request(Method::GET, url, options).await {
        Ok(response) => response.json::<Value>().await.map_err(|error| {
            AppError::collector(format!("Wanted returned non-JSON for {url}: {error}"))
        }),
        Err(AppError::Status(422)) => Ok(json!({"data": [], "links": {}})),
        Err(error) => Err(AppError::collector(format!(
            "Wanted fetch failed for {url}: {error}"
        ))),
    }
}

fn parse_job(item: &Value, country: &str) -> Option<Job> {
    let item_object = item.as_object()?;
    let raw_id = match item_object.get("id") {
        None | Some(Value::Null) => return None,
        Some(value) => value,
    };
    let ats_id = scalar_string(raw_id)?;
    let title = item_object
        .get("position")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    if ats_id.is_empty() || title.is_empty() {
        return None;
    }

    let company_object = item_object.get("company").and_then(Value::as_object);
    let company_name = company_object
        .and_then(|company| company.get("name"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let company_name = if company_name.is_empty() {
        "Unknown".to_string()
    } else {
        company_name
    };
    let company_id = company_object
        .and_then(|company| company.get("id"))
        .and_then(|value| truthy_scalar(Some(value)));
    let location = format_location(item_object.get("address").and_then(Value::as_object));
    let annual_from = to_int(item_object.get("annual_from"));
    let annual_to = to_int(item_object.get("annual_to"));

    let mut raw = Map::new();
    if let Some(annual_to) = annual_to {
        raw.insert("annual_to".to_string(), json!(annual_to));
    }
    if let Some(industry_name) = company_object
        .and_then(|company| company.get("industry_name"))
        .filter(|value| is_truthy(value))
    {
        raw.insert("industry_name".to_string(), industry_name.clone());
    }
    if let Some(company_id) = &company_id {
        raw.insert("company_id".to_string(), Value::String(company_id.clone()));
    }
    if let Some(full_location) = item_object
        .get("address")
        .and_then(Value::as_object)
        .and_then(|address| address.get("full_location"))
        .and_then(Value::as_str)
    {
        let trimmed = full_location.trim();
        if !trimmed.is_empty() {
            raw.insert(
                "full_location".to_string(),
                Value::String(trimmed.to_string()),
            );
        }
    }
    if let Some(Value::Array(category_tags)) = item_object.get("category_tags") {
        if !category_tags.is_empty() {
            let ids: Vec<Value> = category_tags
                .iter()
                .filter_map(Value::as_object)
                .filter_map(|tag| tag.get("id"))
                .filter(|value| !matches!(value, Value::Null))
                .cloned()
                .collect();
            raw.insert("category_tag_ids".to_string(), Value::Array(ids));
        }
    }
    raw.insert("country".to_string(), Value::String(country.to_uppercase()));

    let mut job = Job::new(
        format!("{API_ROOT}/wd/{ats_id}"),
        title,
        company_name,
        AtsType::Wanted,
        Some(ats_id),
    );
    job.location = location;
    job.experience = annual_from.map(|value| value.to_string());
    job.raw = Some(Value::Object(raw));
    Some(job)
}

fn format_location(address: Option<&Map<String, Value>>) -> Option<String> {
    if let Some(address) = address {
        let mut parts: Vec<String> = Vec::new();
        for key in ["district", "location", "country"] {
            if let Some(value) = address.get(key).and_then(Value::as_str) {
                let trimmed = value.trim();
                if !trimmed.is_empty() && !parts.iter().any(|part| part.as_str() == trimmed) {
                    parts.push(trimmed.to_string());
                }
            }
        }
        if !parts.is_empty() {
            return Some(parts.join(", "));
        }
        if let Some(full_location) = address.get("full_location").and_then(Value::as_str) {
            let trimmed = full_location.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

fn compose_description(detail: Option<&Map<String, Value>>) -> Option<String> {
    let detail = detail?;
    let mut parts = Vec::new();
    for key in [
        "intro",
        "main_tasks",
        "requirements",
        "preferred_points",
        "benefits",
        "hire_rounds",
    ] {
        if let Some(Value::String(value)) = detail.get(key) {
            let trimmed = value.trim();
            if !trimmed.is_empty() {
                parts.push(trimmed.to_string());
            }
        }
    }
    let text = parts.join("\n\n");
    let trimmed = text.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn to_int(value: Option<&Value>) -> Option<i64> {
    match value? {
        Value::Number(number) => number.as_i64(),
        Value::String(text) => {
            if !text.is_empty() && text.chars().all(|character| character.is_ascii_digit()) {
                text.parse::<i64>().ok()
            } else {
                None
            }
        }
        _ => None,
    }
}

fn scalar_string(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        Value::Bool(flag) => Some(if *flag {
            "True".to_string()
        } else {
            "False".to_string()
        }),
        _ => None,
    }
}

fn truthy_scalar(value: Option<&Value>) -> Option<String> {
    let value = value?;
    if !is_truthy(value) {
        return None;
    }
    scalar_string(value)
}

fn is_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::Number(number) => number.as_f64().map(|value| value != 0.0).unwrap_or(true),
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(map) => !map.is_empty(),
    }
}
