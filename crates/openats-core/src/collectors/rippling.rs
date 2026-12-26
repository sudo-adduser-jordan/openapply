use async_trait::async_trait;
use reqwest::Method;
use serde_json::{Map, Value};

use crate::collectors::helpers::{parse_iso_datetime, strip_html, truncate_chars};
use crate::collectors::{Collector, CollectorContext};
use crate::error::{AppError, Result};
use crate::http::{header_map, HttpClient, RequestOptions};
use crate::models::{AtsType, EmploymentType, Job};

const API_TEMPLATE: &str = "https://api.rippling.com/platform/api/ats/v1/board/{slug}/jobs";
const DETAIL_TEMPLATE: &str = "https://api.rippling.com/platform/api/ats/v1/board/{slug}/jobs/{id}";
#[allow(dead_code)]
const DETAIL_CONCURRENCY: usize = 8;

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

fn employment_type_map(label: &str) -> Option<EmploymentType> {
    match label.trim().to_uppercase().as_str() {
        "SALARIED_FT" | "HOURLY_FT" | "FULL_TIME" => Some(EmploymentType::FullTime),
        "SALARIED_PT" | "HOURLY_PT" | "PART_TIME" => Some(EmploymentType::PartTime),
        "CONTRACTOR" | "CONTRACT" => Some(EmploymentType::Contract),
        "TEMPORARY" => Some(EmploymentType::Temporary),
        "INTERN" | "INTERNSHIP" => Some(EmploymentType::Intern),
        _ => None,
    }
}

fn extract_location(item: &Map<String, Value>) -> Option<String> {
    let location = item
        .get("workLocation")
        .filter(|value| truthy(Some(*value)))
        .or_else(|| item.get("location").filter(|value| truthy(Some(*value))));
    match location {
        Some(Value::String(raw)) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_string())
            }
        }
        Some(Value::Object(map)) => {
            for key in ["displayName", "label", "city", "country"] {
                if let Some(Value::String(raw)) = map.get(key) {
                    let trimmed = raw.trim();
                    if !trimmed.is_empty() {
                        return Some(trimmed.to_string());
                    }
                }
            }
            None
        }
        _ => None,
    }
}

fn parse_job(item: &Map<String, Value>, slug: &str) -> Job {
    let department = match item.get("department") {
        Some(Value::Object(dept)) => {
            let selected = dept
                .get("label")
                .filter(|value| truthy(Some(*value)))
                .or_else(|| dept.get("id"));
            match selected {
                Some(Value::String(name)) => Some(name.clone()),
                _ => None,
            }
        }
        Some(Value::String(name)) => Some(name.clone()),
        _ => None,
    };

    let mut raw = Map::new();
    for key in [
        "department",
        "team",
        "employmentType",
        "workLocation",
        "workType",
        "experienceLevel",
        "compensation",
    ] {
        if let Some(value) = item.get(key) {
            if truthy(Some(value)) {
                raw.insert(key.to_string(), value.clone());
            }
        }
    }

    let mut ats_id = String::new();
    for key in ["uuid", "id"] {
        if let Some(value) = item.get(key) {
            if truthy(Some(value)) {
                ats_id = py_string(value);
                break;
            }
        }
    }

    let mut url = String::new();
    for key in ["url", "hostedUrl"] {
        if let Some(value) = item.get(key) {
            if truthy(Some(value)) {
                url = py_string(value);
                break;
            }
        }
    }
    if url.is_empty() {
        url = format!("https://ats.rippling.com/{slug}/jobs/{ats_id}");
    }

    let mut title = String::new();
    for key in ["name", "title"] {
        if let Some(value) = item.get(key) {
            if truthy(Some(value)) {
                title = py_string(value);
                break;
            }
        }
    }
    if title.is_empty() {
        title = "Untitled".to_string();
    }

    let posted_at = {
        let date_value = if item
            .get("createdAt")
            .map(|value| truthy(Some(value)))
            .unwrap_or(false)
        {
            item.get("createdAt")
        } else {
            item.get("created_at")
        };
        parse_iso_datetime(date_value.and_then(Value::as_str))
    };

    let mut job = Job::new(url, title, slug, AtsType::Rippling, Some(ats_id));
    job.location = extract_location(item);
    job.department = department;
    job.posted_at = posted_at;
    job.raw = if raw.is_empty() {
        None
    } else {
        Some(Value::Object(raw))
    };
    job
}

fn apply_detail_to_job(job: &mut Job, detail: &Map<String, Value>) {
    if let Some(Value::Object(desc_obj)) = detail.get("description") {
        if missing(&job.description) {
            let mut parts = Vec::new();
            for key in ["role", "company"] {
                if let Some(Value::String(html)) = desc_obj.get(key) {
                    if !html.trim().is_empty() {
                        parts.push(strip_html(html));
                    }
                }
            }
            if !parts.is_empty() {
                let joined = parts.join("\n\n");
                job.description = Some(truncate_chars(&joined, 25_000));
            }
        }
    }

    if let Some(Value::Object(emp)) = detail.get("employmentType") {
        if let Some(Value::String(label)) = emp.get("label") {
            if let Some(mapped) = employment_type_map(label) {
                if missing(&job.employment_type) {
                    job.employment_type = Some(mapped.as_str().to_string());
                }
            }
        }
    }

    if let Some(Value::String(created)) = detail.get("createdOn") {
        if missing(&job.posted_at) {
            job.posted_at = parse_iso_datetime(Some(created));
        }
    }

    if missing(&job.location) {
        if let Some(Value::Array(locations)) = detail.get("workLocations") {
            if let Some(first) = locations.first() {
                match first {
                    Value::String(raw) => {
                        let trimmed = raw.trim();
                        job.location = if trimmed.is_empty() {
                            None
                        } else {
                            Some(trimmed.to_string())
                        };
                    }
                    Value::Object(map) => {
                        let label = map
                            .get("label")
                            .filter(|value| truthy(Some(*value)))
                            .or_else(|| map.get("displayName"));
                        if let Some(Value::String(raw)) = label {
                            let trimmed = raw.trim();
                            job.location = if trimmed.is_empty() {
                                None
                            } else {
                                Some(trimmed.to_string())
                            };
                        }
                    }
                    _ => {}
                }
            }
        }
    }
}

async fn enrich_detail(client: &HttpClient, slug: &str, job: &mut Job) {
    let Some(ats_id) = job.ats_id.clone() else {
        return;
    };
    let url = DETAIL_TEMPLATE
        .replace("{slug}", slug)
        .replace("{id}", &ats_id);
    let response = match client
        .request(
            Method::GET,
            &url,
            RequestOptions {
                headers: header_map(&[("Accept", "application/json")]),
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
    let text = match response.text().await {
        Ok(text) => text,
        Err(_) => return,
    };
    let data: Value = match serde_json::from_str(&text) {
        Ok(data) => data,
        Err(_) => return,
    };
    if let Some(detail) = data.as_object() {
        apply_detail_to_job(job, detail);
    }
}

async fn enrich_all(client: &HttpClient, slug: &str, jobs: &mut [Job]) {
    for job in jobs.iter_mut() {
        enrich_detail(client, slug, job).await;
    }
}

#[derive(Debug, Clone, Copy)]
pub struct RipplingCollector;

#[async_trait]
impl Collector for RipplingCollector {
    fn ats(&self) -> AtsType {
        AtsType::Rippling
    }

    async fn fetch(&self, ctx: &CollectorContext) -> Result<Vec<Job>> {
        let slug = ctx.company.slug.as_str();
        let url = API_TEMPLATE.replace("{slug}", slug);
        let response = ctx
            .client
            .request(
                Method::GET,
                &url,
                RequestOptions {
                    headers: header_map(&[("Accept", "application/json")]),
                    allow_not_found: true,
                    ..Default::default()
                },
            )
            .await
            .map_err(|err| match err {
                AppError::Status(code) => {
                    AppError::collector(format!("Rippling returned {code} for {slug}"))
                }
                AppError::CompanyNotFound(_) => {
                    AppError::not_found(format!("Rippling board not found: {slug}"))
                }
                other => AppError::collector(format!("Rippling fetch failed for {slug}: {other}")),
            })?;
        let status = response.status().as_u16();
        if status == 404 {
            return Err(AppError::not_found(format!(
                "Rippling board not found: {slug}"
            )));
        }
        if status != 200 {
            return Err(AppError::collector(format!(
                "Rippling returned {status} for {slug}"
            )));
        }
        let text = response.text().await.map_err(|err| {
            AppError::collector(format!("Rippling fetch failed for {slug}: {err}"))
        })?;
        let payload: Value = serde_json::from_str(&text).map_err(|err| {
            AppError::collector(format!(
                "Rippling returned malformed JSON for {slug}: {err}"
            ))
        })?;
        let items: Vec<&Value> = match &payload {
            Value::Object(object) => {
                let selected = object
                    .get("items")
                    .filter(|value| truthy(Some(*value)))
                    .or_else(|| object.get("jobs"));
                match selected {
                    Some(Value::Array(array)) => array.iter().collect(),
                    _ => Vec::new(),
                }
            }
            Value::Array(array) => array.iter().collect(),
            _ => Vec::new(),
        };
        let mut jobs: Vec<Job> = items
            .iter()
            .filter_map(|item| item.as_object().map(|object| parse_job(object, slug)))
            .collect();
        if ctx.include_descriptions && !jobs.is_empty() {
            enrich_all(&ctx.client, slug, &mut jobs).await;
        }
        Ok(jobs)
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
        enrich_detail(&ctx.client, &ctx.company.slug, &mut copy).await;
        Ok(copy.description)
    }
}

pub fn create() -> Box<dyn Collector> {
    Box::new(RipplingCollector)
}
