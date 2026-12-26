use std::collections::HashSet;

use async_trait::async_trait;
use reqwest::Method;
use serde_json::{json, Map, Value};

use crate::collectors::helpers::{parse_iso_datetime, truncate_chars, value_to_string};
use crate::collectors::{Collector, CollectorContext};
use crate::error::{AppError, Result};
use crate::http::{header_map, HttpClient, RequestOptions};
use crate::models::{AtsType, EmploymentType, Job};

const API_URL: &str = "https://www.uber.com/api/loadSearchJobsResults";
const PAGE_SIZE: i64 = 100;
const MAX_RETRIES: u32 = 3;
const RETRY_BASE_DELAY: f64 = 1.5;

#[derive(Debug, Clone, Copy)]
pub struct UberCollector;

#[async_trait]
impl Collector for UberCollector {
    fn ats(&self) -> AtsType {
        AtsType::Uber
    }

    async fn fetch(&self, ctx: &CollectorContext) -> Result<Vec<Job>> {
        let mut seen: HashSet<String> = HashSet::new();
        let mut all_jobs = Vec::new();
        let mut page: i64 = 0;
        loop {
            let data = fetch_page(&ctx.client, page).await?;
            let results = match data.get("results").and_then(Value::as_array) {
                Some(results) if !results.is_empty() => results,
                _ => break,
            };
            for item in results {
                let job = parse_job(item);
                let Some(ats_id) = job.ats_id.clone() else {
                    continue;
                };
                if seen.insert(ats_id) {
                    all_jobs.push(job);
                }
            }
            let total = extract_total(&data);
            if (page + 1) * PAGE_SIZE >= total || results.len() < PAGE_SIZE as usize {
                break;
            }
            page += 1;
        }
        Ok(all_jobs)
    }
}

pub fn create() -> Box<dyn Collector> {
    Box::new(UberCollector)
}

async fn fetch_page(client: &HttpClient, page: i64) -> Result<Value> {
    let payload = json!({
        "limit": PAGE_SIZE,
        "page": page,
        "params": {
            "department": [],
            "lineOfBusinessName": [],
            "location": [],
            "programAndPlatform": [],
            "team": [],
        },
    });
    let options = RequestOptions {
        headers: header_map(&[
            ("User-Agent", "Mozilla/5.0"),
            ("Content-Type", "application/json"),
            ("x-csrf-token", "x"),
        ]),
        json: Some(payload),
        params: vec![("localeCode".to_string(), "en".to_string())],
        max_retries: MAX_RETRIES,
        retry_base_delay: RETRY_BASE_DELAY,
        retryable_statuses: vec![429],
        ..Default::default()
    };
    let response = client
        .request(Method::POST, API_URL, options)
        .await
        .map_err(|error| {
            AppError::collector(format!("Uber fetch failed at page={page}: {error}"))
        })?;
    let body: Value = response.json().await.map_err(|error| {
        AppError::collector(format!("Uber fetch failed at page={page}: {error}"))
    })?;
    let data = match body.get("data") {
        Some(value) if value.is_object() => value.clone(),
        _ => json!({}),
    };
    Ok(data)
}

fn parse_job(item: &Value) -> Job {
    let ats_id = truthy_scalar(item.get("id")).unwrap_or_default();
    let all_locations = item.get("allLocations").and_then(Value::as_array);
    let first_loc = all_locations
        .and_then(|locations| locations.first())
        .or_else(|| item.get("location").filter(|value| is_truthy(value)));
    let location = match first_loc {
        Some(Value::Object(object)) => {
            let parts: Vec<String> = [
                object
                    .get("city")
                    .and_then(|value| value_to_string(Some(value))),
                object
                    .get("region")
                    .and_then(|value| value_to_string(Some(value))),
                first_truthy(&[object.get("countryName"), object.get("country")])
                    .and_then(|value| value_to_string(Some(value))),
            ]
            .into_iter()
            .flatten()
            .filter(|part| !part.is_empty())
            .collect();
            if parts.is_empty() {
                None
            } else {
                Some(parts.join(", "))
            }
        }
        Some(Value::String(text)) => Some(text.clone()),
        _ => None,
    };

    let description = item
        .get("description")
        .and_then(Value::as_str)
        .and_then(|raw| {
            let trimmed = raw.trim();
            let truncated = truncate_chars(trimmed, 25_000);
            if truncated.is_empty() {
                None
            } else {
                Some(truncated)
            }
        });

    let commitment = item
        .get("timeType")
        .and_then(Value::as_str)
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
    let mut employment_type = None;
    if let Some(commitment) = commitment {
        let normalized = commitment.to_lowercase();
        const PATTERNS: &[(&str, EmploymentType)] = &[
            ("intern", EmploymentType::Intern),
            ("internship", EmploymentType::Intern),
            ("trainee", EmploymentType::Intern),
            ("contract", EmploymentType::Contract),
            ("contractor", EmploymentType::Contract),
            ("fixed-term", EmploymentType::Contract),
            ("fixed term", EmploymentType::Contract),
            ("temporary", EmploymentType::Temporary),
            ("casual", EmploymentType::Temporary),
            ("part-time", EmploymentType::PartTime),
            ("part time", EmploymentType::PartTime),
            ("parttime", EmploymentType::PartTime),
            ("full-time", EmploymentType::FullTime),
            ("full time", EmploymentType::FullTime),
            ("fulltime", EmploymentType::FullTime),
            ("regular", EmploymentType::FullTime),
            ("permanent", EmploymentType::FullTime),
        ];
        for &(needle, mapped) in PATTERNS {
            if normalized.contains(needle) {
                employment_type = Some(mapped.as_str().to_string());
                break;
            }
        }
    }

    let mut raw = Map::new();
    let raw_keys = [
        "department",
        "team",
        "category",
        "subCategory",
        "level",
        "otherLevels",
        "remote",
        "allLocations",
        "programAndPlatform",
        "type",
        "timeType",
        "uniqueSkills",
    ];
    for key in raw_keys {
        if let Some(value) = item.get(key) {
            if is_truthy(value) {
                raw.insert(key.to_string(), value.clone());
            }
        }
    }

    let title = first_truthy(&[item.get("title")])
        .and_then(|value| value_to_string(Some(value)))
        .unwrap_or_else(|| "Untitled".to_string());
    let department = match item.get("department") {
        Some(Value::String(text)) => Some(text.clone()),
        _ => None,
    };
    let requisition_id = if ats_id.is_empty() {
        None
    } else {
        Some(ats_id.clone())
    };
    let date_value = first_truthy(&[
        item.get("creationDate"),
        item.get("createdDate"),
        item.get("updatedDate"),
    ]);
    let posted_at = parse_iso_datetime(date_value.and_then(Value::as_str));

    let mut job = Job::new(
        format!("https://www.uber.com/global/en/careers/list/{ats_id}/"),
        title,
        "Uber",
        AtsType::Uber,
        Some(ats_id),
    );
    job.location = location;
    job.department = department;
    job.employment_type = employment_type;
    job.description = description;
    job.requisition_id = requisition_id;
    job.posted_at = posted_at;
    if !raw.is_empty() {
        job.raw = Some(Value::Object(raw));
    }
    job
}

fn extract_total(data: &Value) -> i64 {
    match data.get("totalResults") {
        Some(Value::Object(object)) => object
            .get("low")
            .and_then(|value| value_to_i64(Some(value)))
            .unwrap_or(0),
        Some(Value::Number(number)) => number
            .as_i64()
            .or_else(|| number.as_f64().map(|value| value as i64))
            .unwrap_or(0),
        _ => 0,
    }
}

fn value_to_i64(value: Option<&Value>) -> Option<i64> {
    match value? {
        Value::Number(number) => number
            .as_i64()
            .or_else(|| number.as_f64().map(|value| value as i64)),
        Value::String(text) => text.trim().parse::<i64>().ok(),
        Value::Bool(flag) => Some(if *flag { 1 } else { 0 }),
        _ => None,
    }
}

fn truthy_scalar(value: Option<&Value>) -> Option<String> {
    let value = value?;
    if !is_truthy(value) {
        return None;
    }
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        Value::Bool(_) => Some("True".to_string()),
        _ => None,
    }
}

fn first_truthy<'a>(values: &[Option<&'a Value>]) -> Option<&'a Value> {
    values
        .iter()
        .flatten()
        .copied()
        .find(|value| is_truthy(value))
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
