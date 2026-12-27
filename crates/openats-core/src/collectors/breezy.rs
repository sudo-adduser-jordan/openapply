use std::collections::HashSet;

use async_trait::async_trait;
use reqwest::Method;
use scraper::{Html, Selector};
use serde_json::{Map, Value};

use crate::collectors::helpers::{parse_iso_datetime, truncate_chars, value_to_string};
use crate::collectors::{Collector, CollectorContext};
use crate::error::{AppError, Result};
use crate::http::{header_map, HttpClient, RequestOptions};
use crate::models::{AtsType, EmploymentType, Job};

const API_TEMPLATE: &str = "https://{slug}.breezy.hr/json";
const MAX_RETRIES: u32 = 3;
const RETRY_BASE_DELAY: f64 = 1.5;
#[allow(dead_code)]
const DETAIL_CONCURRENCY: usize = 4;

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

fn truthy_value_string(value: Option<&Value>) -> Option<String> {
    if !truthy(value) {
        return None;
    }
    value_to_string(value)
}

fn employment_type_map(key: &str) -> Option<String> {
    let mapped = match key {
        "fullTime" => EmploymentType::FullTime,
        "partTime" => EmploymentType::PartTime,
        "contract" => EmploymentType::Contract,
        "intern" | "internship" => EmploymentType::Intern,
        "temporary" => EmploymentType::Temporary,
        _ => return None,
    };
    Some(mapped.as_str().to_string())
}

fn extract_description(html: &str) -> Option<String> {
    let document = Html::parse_document(html);
    let selector = Selector::parse(".description").ok()?;
    let block = document.select(&selector).next()?;
    let text = block
        .text()
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    if text.is_empty() {
        None
    } else {
        Some(text)
    }
}

fn format_location(value: Option<&Value>) -> Option<String> {
    let location = value?.as_object()?;
    if let Some(Value::String(name)) = location.get("name") {
        let trimmed = name.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
    let mut parts = Vec::new();
    if let Some(Value::String(city)) = location.get("city") {
        let trimmed = city.trim();
        if !trimmed.is_empty() {
            parts.push(trimmed.to_string());
        }
    }
    if let Some(Value::Object(state)) = location.get("state") {
        let state_name = state
            .get("name")
            .filter(|value| truthy(Some(*value)))
            .or_else(|| state.get("id").filter(|value| truthy(Some(*value))));
        if let Some(Value::String(name)) = state_name {
            let trimmed = name.trim();
            if !trimmed.is_empty() {
                parts.push(trimmed.to_string());
            }
        }
    }
    if let Some(Value::Object(country)) = location.get("country") {
        if let Some(Value::String(name)) = country.get("name") {
            let trimmed = name.trim();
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

fn extract_is_remote(value: Option<&Value>) -> Option<bool> {
    let location = value?.as_object()?;
    if let Some(label) = location
        .get("remote_details")
        .and_then(Value::as_object)
        .and_then(|details| details.get("value"))
        .and_then(Value::as_str)
    {
        let lower = label.trim().to_lowercase();
        if lower == "hybrid" {
            return None;
        }
        if lower == "remote" {
            return Some(true);
        }
    }
    match location.get("is_remote") {
        Some(Value::Bool(flag)) => Some(*flag),
        _ => None,
    }
}

fn parse_position(item: &Map<String, Value>, slug: &str) -> Option<Job> {
    let ats_id = value_str_trimmed(item.get("id"));
    let title = value_str_trimmed(item.get("name"));
    let url = match item.get("url") {
        Some(Value::String(s)) if !s.is_empty() => s.clone(),
        Some(value) if truthy(Some(value)) => py_string(value),
        _ => String::new(),
    };
    if ats_id.is_empty() || title.is_empty() || url.is_empty() {
        return None;
    }

    let employment_type = item
        .get("type")
        .and_then(Value::as_object)
        .and_then(|type_info| type_info.get("id"))
        .filter(|value| truthy(Some(*value)))
        .and_then(|type_id| employment_type_map(&py_string(type_id)));

    let company_name = item
        .get("company")
        .and_then(Value::as_object)
        .and_then(|company| company.get("name"))
        .filter(|value| truthy(Some(*value)))
        .map(py_string)
        .unwrap_or_else(|| slug.to_string());

    let mut raw = Map::new();
    for key in ["category", "experience", "education", "tags"] {
        if let Some(value) = item.get(key) {
            if truthy(Some(value)) {
                raw.insert(key.to_string(), value.clone());
            }
        }
    }

    let mut job = Job::new(url, title, company_name, AtsType::Breezy, Some(ats_id));
    job.location = format_location(item.get("location"));
    job.is_remote = extract_is_remote(item.get("location"));
    job.department = truthy_value_string(item.get("department"));
    job.salary_summary = truthy_value_string(item.get("salary"));
    job.employment_type = employment_type;
    job.posted_at = parse_iso_datetime(item.get("published_date").and_then(Value::as_str));
    job.raw = if raw.is_empty() {
        None
    } else {
        Some(Value::Object(raw))
    };
    Some(job)
}

async fn enrich_description(client: &HttpClient, job: &mut Job) {
    let url = job.url.clone();
    let response = match client
        .request(
            Method::GET,
            &url,
            RequestOptions {
                headers: header_map(&[("User-Agent", "Mozilla/5.0")]),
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
    if let Some(description) = extract_description(&html) {
        job.description = Some(truncate_chars(&description, 25_000));
    }
}

async fn enrich_all(client: &HttpClient, jobs: &mut [Job]) {
    for job in jobs.iter_mut() {
        enrich_description(client, job).await;
    }
}

#[derive(Debug, Clone, Copy)]
pub struct BreezyCollector;

#[async_trait]
impl Collector for BreezyCollector {
    fn ats(&self) -> AtsType {
        AtsType::Breezy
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
                    headers: header_map(&[
                        ("User-Agent", "Mozilla/5.0"),
                        ("Accept", "application/json"),
                    ]),
                    max_retries: MAX_RETRIES,
                    retry_base_delay: RETRY_BASE_DELAY,
                    allow_not_found: true,
                    ..Default::default()
                },
            )
            .await
            .map_err(|err| match err {
                AppError::CompanyNotFound(_) => err,
                AppError::Status(code) => {
                    AppError::collector(format!("BreezyHR returned {code} for {slug}"))
                }
                other => AppError::collector(format!("BreezyHR fetch failed for {slug}: {other}")),
            })?;

        if response.url().as_str() != url.as_str() {
            return Err(AppError::not_found(format!(
                "BreezyHR tenant has no active careers site: {slug}"
            )));
        }
        let status = response.status().as_u16();
        if matches!(status, 301 | 302 | 303 | 307 | 308) {
            return Err(AppError::not_found(format!(
                "BreezyHR tenant has no active careers site: {slug}"
            )));
        }
        if status == 404 {
            return Err(AppError::not_found(format!(
                "BreezyHR tenant not found: {slug}"
            )));
        }
        if status != 200 {
            return Err(AppError::collector(format!(
                "BreezyHR returned {status} for {slug}"
            )));
        }
        let text = response.text().await?;
        let payload: Value = serde_json::from_str(&text).map_err(|err| {
            AppError::collector(format!(
                "BreezyHR returned malformed JSON for {slug}: {err}"
            ))
        })?;
        let items = payload.as_array().ok_or_else(|| {
            AppError::collector(format!("BreezyHR returned non-list JSON for {slug}"))
        })?;
        let mut jobs = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        for item in items {
            let Some(object) = item.as_object() else {
                continue;
            };
            if let Some(job) = parse_position(object, slug) {
                if let Some(ats_id) = job.ats_id.clone() {
                    if seen.insert(ats_id) {
                        jobs.push(job);
                    }
                }
            }
        }
        if ctx.include_descriptions && !jobs.is_empty() {
            enrich_all(&ctx.client, &mut jobs).await;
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
        enrich_description(&ctx.client, &mut copy).await;
        Ok(copy.description)
    }
}

pub fn create() -> Box<dyn Collector> {
    Box::new(BreezyCollector)
}
