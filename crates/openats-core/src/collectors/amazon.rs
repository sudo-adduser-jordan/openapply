use std::collections::HashSet;
use std::sync::OnceLock;

use async_trait::async_trait;
use chrono::NaiveDate;
use futures_util::future::join_all;
use regex::Regex;
use reqwest::Method;
use serde_json::{Map, Value};

use crate::collectors::helpers::{parse_iso_datetime, value_to_string};
use crate::collectors::{Collector, CollectorContext};
use crate::error::{AppError, Result};
use crate::http::{header_map, RequestOptions};
use crate::models::{AtsType, EmploymentType, Job};

const FACET_URL: &str = "https://www.amazon.jobs/api/jobs/search";
const SEARCH_URL: &str = "https://www.amazon.jobs/en/search.json";
const PAGE_SIZE: usize = 100;
const PAGINATION_CAP: i64 = 10_000;
const MAX_CONCURRENCY: usize = 6;

#[derive(Debug, Clone, Copy, Default)]
pub struct AmazonCollector;

pub fn create() -> Box<dyn Collector> {
    Box::new(AmazonCollector)
}

fn whitespace_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\s+").unwrap())
}

fn is_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().map(|f| f != 0.0).unwrap_or(true),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

fn included_in_raw(value: &Value) -> bool {
    !matches!(value, Value::Null)
        && !matches!(value, Value::String(s) if s.is_empty())
        && !matches!(value, Value::Array(a) if a.is_empty())
}

fn int_value(value: Option<&Value>, default: i64) -> i64 {
    match value {
        Some(Value::Number(n)) => n
            .as_i64()
            .or_else(|| n.as_f64().map(|f| f as i64))
            .unwrap_or(default),
        Some(Value::String(s)) => s.trim().parse::<i64>().unwrap_or(default),
        Some(Value::Bool(b)) => {
            if *b {
                1
            } else {
                0
            }
        }
        _ => default,
    }
}

fn stringify(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

fn first_truthy<'a>(item: &'a Map<String, Value>, keys: &[&str]) -> Option<&'a Value> {
    for key in keys {
        if let Some(value) = item.get(*key) {
            if is_truthy(value) {
                return Some(value);
            }
        }
    }
    None
}

fn first_truthy_string(item: &Map<String, Value>, keys: &[&str]) -> Option<String> {
    let value = first_truthy(item, keys)?;
    let text = value_to_string(Some(value))?;
    if text.is_empty() {
        None
    } else {
        Some(text)
    }
}

async fn post_facets(ctx: &CollectorContext) -> Result<Value> {
    let body = serde_json::json!({
        "searchType": "JOB_SEARCH",
        "start": 0,
        "size": 1,
        "filters": [],
    });
    let options = RequestOptions {
        headers: header_map(&[
            ("Content-Type", "application/json"),
            ("Accept", "application/json"),
            ("User-Agent", "Mozilla/5.0"),
            ("Accept-Encoding", "identity"),
        ]),
        json: Some(body),
        max_retries: 3,
        retry_base_delay: 1.5,
        retryable_statuses: vec![429],
        ..Default::default()
    };
    match ctx.client.request(Method::POST, FACET_URL, options).await {
        Ok(response) => Ok(response.json::<Value>().await?),
        Err(AppError::Status(code)) => {
            Err(AppError::collector(format!("Amazon facet POST {}", code)))
        }
        Err(AppError::CompanyNotFound(_)) => Err(AppError::collector("Amazon facet POST 404")),
        Err(err) => Err(err),
    }
}

async fn get_jobs(
    ctx: &CollectorContext,
    extra: &[(String, String)],
    offset: i64,
) -> Result<Value> {
    let mut params = extra.to_vec();
    params.push(("result_limit".to_string(), PAGE_SIZE.to_string()));
    params.push(("offset".to_string(), offset.to_string()));
    let options = RequestOptions {
        headers: header_map(&[
            ("Accept", "application/json"),
            ("User-Agent", "Mozilla/5.0"),
            ("Accept-Encoding", "identity"),
        ]),
        params,
        max_retries: 3,
        retry_base_delay: 1.5,
        retryable_statuses: vec![429],
        ..Default::default()
    };
    match ctx.client.request(Method::GET, SEARCH_URL, options).await {
        Ok(response) => Ok(response.json::<Value>().await?),
        Err(AppError::Status(400)) => Ok(serde_json::json!({"jobs": [], "hits": 0})),
        Err(AppError::CompanyNotFound(_)) => Err(AppError::collector("Amazon GET returned 404")),
        Err(AppError::Status(code)) => {
            Err(AppError::collector(format!("Amazon GET returned {}", code)))
        }
        Err(err) => Err(err),
    }
}

async fn fetch_pages(
    ctx: &CollectorContext,
    extra: &[(String, String)],
    offsets: &[i64],
) -> Result<Vec<Vec<Value>>> {
    let mut out: Vec<Vec<Value>> = Vec::new();
    for chunk in offsets.chunks(MAX_CONCURRENCY) {
        let futures = chunk.iter().map(|&offset| {
            let extra = extra.to_vec();
            async move {
                let payload = get_jobs(ctx, &extra, offset).await?;
                Ok::<Vec<Value>, AppError>(
                    payload
                        .get("jobs")
                        .and_then(Value::as_array)
                        .cloned()
                        .unwrap_or_default(),
                )
            }
        });
        let results = join_all(futures).await;
        for result in results {
            out.push(result?);
        }
    }
    Ok(out)
}

fn extract_facet_values(facets: Option<&Value>, field: &str) -> Vec<(String, i64)> {
    let Some(facets) = facets.and_then(Value::as_array) else {
        return Vec::new();
    };
    for facet in facets {
        let Some(obj) = facet.as_object() else {
            continue;
        };
        if obj.get("name").and_then(Value::as_str) != Some(field) {
            continue;
        }
        let mut out: Vec<(String, i64)> = Vec::new();
        if let Some(values) = obj.get("values").and_then(Value::as_array) {
            for value in values {
                let Some(vobj) = value.as_object() else {
                    continue;
                };
                let Some(name) = vobj.get("name").and_then(Value::as_str) else {
                    continue;
                };
                if name.is_empty() {
                    continue;
                }
                let count = int_value(vobj.get("count"), 0);
                if count > 0 {
                    out.push((name.to_string(), count));
                }
            }
        }
        return out;
    }
    Vec::new()
}

fn map_employment_type(schedule: Option<&Value>, item: &Map<String, Value>) -> Option<String> {
    if item.get("is_intern").map(is_truthy).unwrap_or(false) {
        return Some(EmploymentType::Intern.as_str().to_string());
    }
    let Some(Value::String(schedule)) = schedule else {
        return None;
    };
    let s = schedule.to_lowercase();
    if s.contains("full") {
        return Some(EmploymentType::FullTime.as_str().to_string());
    }
    if s.contains("part") {
        return Some(EmploymentType::PartTime.as_str().to_string());
    }
    if s.contains("contract") || s.contains("fixed") {
        return Some(EmploymentType::Contract.as_str().to_string());
    }
    if s.contains("intern") {
        return Some(EmploymentType::Intern.as_str().to_string());
    }
    if s.contains("temp") {
        return Some(EmploymentType::Temporary.as_str().to_string());
    }
    None
}

fn parse_amazon_date(value: Option<&Value>) -> Option<String> {
    let raw = value?.as_str()?;
    if raw.is_empty() {
        return None;
    }
    if let Some(iso) = parse_iso_datetime(Some(raw)) {
        return Some(iso);
    }
    let normalized = raw.replace('Z', "+00:00");
    for format in [
        "%Y-%m-%dT%H:%M:%S%.f",
        "%Y-%m-%dT%H:%M:%S",
        "%Y-%m-%d %H:%M:%S",
    ] {
        if let Ok(date) = chrono::NaiveDateTime::parse_from_str(&normalized, format) {
            return Some(date.format("%Y-%m-%dT%H:%M:%S").to_string());
        }
    }
    if let Ok(date) = NaiveDate::parse_from_str(raw.trim(), "%Y-%m-%d") {
        return Some(date.format("%Y-%m-%dT00:00:00").to_string());
    }
    let cleaned = whitespace_re().replace_all(raw.trim(), " ");
    NaiveDate::parse_from_str(cleaned.trim(), "%B %d, %Y")
        .ok()
        .map(|date| date.format("%Y-%m-%dT00:00:00").to_string())
}

fn decode_locations(item: &Map<String, Value>) -> Vec<String> {
    let Some(raw_list) = item.get("locations").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut out: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for entry in raw_list {
        let parsed: Option<Map<String, Value>> = if let Some(obj) = entry.as_object() {
            Some(obj.clone())
        } else if let Some(text) = entry.as_str() {
            serde_json::from_str::<Value>(text)
                .ok()
                .and_then(|value| value.as_object().cloned())
        } else {
            None
        };
        let Some(data) = parsed else {
            continue;
        };
        let label_value = data
            .get("normalizedLocation")
            .filter(|value| is_truthy(*value))
            .or_else(|| data.get("location"));
        if let Some(Value::String(label)) = label_value {
            if !label.is_empty() && seen.insert(label.clone()) {
                out.push(label.clone());
            }
        }
    }
    out
}

fn parse_hit(hit: &Value) -> Vec<Job> {
    let item: Map<String, Value> =
        if let Some(fields) = hit.get("fields").and_then(Value::as_object) {
            fields
                .iter()
                .map(|(key, value)| {
                    let value = match value {
                        Value::Array(items) if !items.is_empty() => items[0].clone(),
                        _ => value.clone(),
                    };
                    (key.clone(), value)
                })
                .collect()
        } else if let Some(obj) = hit.as_object() {
            obj.clone()
        } else {
            Map::new()
        };
    let req_id = first_truthy_string(&item, &["icimsJobId", "id_icims", "jobCode", "id"])
        .or_else(|| {
            hit.get("id")
                .map(stringify)
                .filter(|value| !value.is_empty())
        })
        .unwrap_or_default();
    let path = first_truthy_string(
        &item,
        &["job_path", "jobUrl", "urlNextStep", "url_next_step"],
    )
    .unwrap_or_default();
    let url = if !path.is_empty() && !path.starts_with("http") {
        format!("https://www.amazon.jobs{}", path)
    } else if !path.is_empty() {
        path.clone()
    } else {
        format!("https://www.amazon.jobs/en/jobs/{}", req_id)
    };
    let description = first_truthy(
        &item,
        &["description", "description_short", "businessJobDescription"],
    )
    .and_then(Value::as_str)
    .map(str::to_string);
    let schedule = first_truthy(&item, &["job_schedule_type", "scheduleType", "schedule"]);
    let employment_type = map_employment_type(schedule, &item);
    let mut locations: Vec<Option<String>> =
        decode_locations(&item).into_iter().map(Some).collect();
    let company = "Amazon".to_string();
    let title = first_truthy_string(&item, &["title", "jobTitle"])
        .unwrap_or_else(|| "Untitled".to_string());
    let posted_at = parse_amazon_date(first_truthy(
        &item,
        &["posted_date", "postedDate", "createdDate", "created_date"],
    ));
    let department = first_truthy_string(&item, &["job_category", "jobCategory", "teamCategory"]);
    let primary_location = first_truthy(
        &item,
        &["normalizedLocation", "normalized_location", "location"],
    )
    .and_then(Value::as_str)
    .filter(|value| !value.is_empty())
    .map(str::to_string);
    if let Some(primary) = &primary_location {
        let exists = locations
            .iter()
            .any(|location| location.as_deref() == Some(primary.as_str()));
        if !exists {
            locations.insert(0, Some(primary.clone()));
        }
    }
    if locations.is_empty() {
        if let Some(primary) = &primary_location {
            locations.push(Some(primary.clone()));
        } else {
            locations.push(None);
        }
    }
    let raw_keys = [
        "business_category",
        "businessCategory",
        "job_family",
        "jobFamily",
        "basic_qualifications",
        "preferred_qualifications",
        "city",
        "state",
        "country_code",
        "country",
        "is_intern",
        "is_manager",
        "team_id",
        "primary_search_label",
        "updated_time",
    ];
    let multiple = locations.len() > 1;
    let all_locations: Vec<Value> = locations
        .iter()
        .filter_map(|location| location.clone())
        .map(Value::String)
        .collect();
    let mut rows: Vec<Job> = Vec::new();
    for (idx, loc) in locations.iter().enumerate() {
        let ats_id = if !multiple || idx == 0 {
            req_id.clone()
        } else {
            format!("{}@loc{}", req_id, idx)
        };
        let mut raw = Map::new();
        for key in raw_keys {
            if let Some(value) = item.get(key) {
                if included_in_raw(value) {
                    raw.insert(key.to_string(), value.clone());
                }
            }
        }
        if multiple {
            raw.insert(
                "all_locations".to_string(),
                Value::Array(all_locations.clone()),
            );
            raw.insert("location_index".to_string(), Value::from(idx as i64));
        }
        let mut job = Job::new(
            url.clone(),
            title.clone(),
            company.clone(),
            AtsType::Amazon,
            Some(ats_id),
        );
        job.location = loc.clone();
        job.department = department.clone();
        job.description = description.clone();
        job.employment_type = employment_type.clone();
        job.requisition_id = if req_id.is_empty() {
            None
        } else {
            Some(req_id.clone())
        };
        job.posted_at = posted_at.clone();
        job.raw = if raw.is_empty() {
            None
        } else {
            Some(Value::Object(raw))
        };
        rows.push(job);
    }
    rows
}

fn absorb(jobs_payload: &[Value], seen: &mut HashSet<String>, all_jobs: &mut Vec<Job>) {
    for hit in jobs_payload {
        for job in parse_hit(hit) {
            let Some(ats_id) = job.ats_id.clone() else {
                continue;
            };
            if ats_id.is_empty() || seen.contains(&ats_id) {
                continue;
            }
            seen.insert(ats_id);
            all_jobs.push(job);
        }
    }
}

#[async_trait]
impl Collector for AmazonCollector {
    fn ats(&self) -> AtsType {
        AtsType::Amazon
    }

    async fn fetch(&self, ctx: &CollectorContext) -> Result<Vec<Job>> {
        let facets_payload = post_facets(ctx).await?;
        let found = int_value(facets_payload.get("found"), 0);
        let categories = extract_facet_values(facets_payload.get("facets"), "businessCategory");
        let category_total: i64 = categories.iter().map(|(_, count)| *count).sum();
        let total = found.max(category_total);
        if total == 0 {
            return Ok(Vec::new());
        }
        let mut seen: HashSet<String> = HashSet::new();
        let mut all_jobs: Vec<Job> = Vec::new();

        if total <= PAGINATION_CAP {
            let offsets: Vec<i64> = (0..total).step_by(PAGE_SIZE).collect();
            let pages = fetch_pages(ctx, &[], &offsets).await?;
            for page in &pages {
                absorb(page, &mut seen, &mut all_jobs);
            }
            return Ok(all_jobs);
        }

        if categories.is_empty() {
            let offsets: Vec<i64> = (0..PAGINATION_CAP).step_by(PAGE_SIZE).collect();
            let pages = fetch_pages(ctx, &[], &offsets).await?;
            for page in &pages {
                absorb(page, &mut seen, &mut all_jobs);
            }
            return Ok(all_jobs);
        }

        for (name, count) in categories {
            let local_total = count.min(PAGINATION_CAP);
            let offsets: Vec<i64> = (0..local_total).step_by(PAGE_SIZE).collect();
            let extra = vec![("business_category[]".to_string(), name)];
            let pages = fetch_pages(ctx, &extra, &offsets).await?;
            for page in &pages {
                absorb(page, &mut seen, &mut all_jobs);
            }
        }
        Ok(all_jobs)
    }
}
