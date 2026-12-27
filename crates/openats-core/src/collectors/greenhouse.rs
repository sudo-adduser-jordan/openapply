use async_trait::async_trait;
use serde_json::{Map, Value};

use crate::collectors::helpers::{
    html_unescape, parse_iso_datetime, truncate_chars, value_to_string,
};
use crate::collectors::{Collector, CollectorContext};
use crate::error::Result;
use crate::models::{AtsType, Job};

#[derive(Debug, Clone, Copy)]
pub struct GreenhouseCollector;

pub fn create() -> Box<dyn Collector> {
    Box::new(GreenhouseCollector)
}

#[async_trait]
impl Collector for GreenhouseCollector {
    fn ats(&self) -> AtsType {
        AtsType::Greenhouse
    }

    async fn fetch(&self, ctx: &CollectorContext) -> Result<Vec<Job>> {
        let url = format!(
            "https://boards-api.greenhouse.io/v1/boards/{}/jobs?content=true",
            ctx.company.slug
        );
        let payload: Value = ctx.client.get_json(&url).await?;
        let mut company = ctx.company.name.trim().to_string();
        if company.is_empty() {
            let board_url = format!(
                "https://boards-api.greenhouse.io/v1/boards/{}",
                ctx.company.slug
            );
            if let Ok(board) = ctx.client.get_json::<Value>(&board_url).await {
                if let Some(name) = board.get("name").and_then(Value::as_str) {
                    if !name.trim().is_empty() {
                        company = name.trim().to_string();
                    }
                }
            }
        }
        let mut jobs = Vec::new();
        if let Some(items) = payload.get("jobs").and_then(Value::as_array) {
            for item in items {
                if let Some(job) = parse_job(ctx, item, &company) {
                    jobs.push(job);
                }
            }
        }
        Ok(jobs)
    }

    async fn get_description(&self, ctx: &CollectorContext, job: &Job) -> Result<Option<String>> {
        if job
            .description
            .as_deref()
            .is_some_and(|text| !text.is_empty())
        {
            return Ok(job.description.clone());
        }
        let Some(job_id) = job.ats_id.as_deref().filter(|id| !id.trim().is_empty()) else {
            return Ok(None);
        };
        let url = format!(
            "https://boards-api.greenhouse.io/v1/boards/{}/jobs/{}",
            ctx.company.slug, job_id
        );
        let payload: Value = match ctx.client.get_json(&url).await {
            Ok(payload) => payload,
            Err(_) => return Ok(None),
        };
        Ok(clean_description(payload.get("content")))
    }
}

fn is_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().map(|v| v != 0.0).unwrap_or(true),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

fn clean_description(value: Option<&Value>) -> Option<String> {
    let raw = value?.as_str()?;
    if raw.trim().is_empty() {
        return None;
    }
    let text = html_unescape(raw);
    let trimmed = text.trim();
    let truncated = truncate_chars(trimmed, 25_000);
    if truncated.is_empty() {
        None
    } else {
        Some(truncated)
    }
}

fn parse_requisition_id(value: Option<&Value>) -> Option<String> {
    let raw = match value? {
        Value::String(s) => s.clone(),
        Value::Number(n) => {
            if n.is_i64() || n.is_u64() {
                n.to_string()
            } else {
                return None;
            }
        }
        _ => return None,
    };
    let trimmed = raw.trim();
    let lowered = trimmed.to_lowercase();
    if trimmed.is_empty() || matches!(lowered.as_str(), "see opening id" | "tbd" | "n/a" | "tba") {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn parse_job(ctx: &CollectorContext, item: &Value, board_company: &str) -> Option<Job> {
    if !item.is_object() {
        return None;
    }

    let departments = item.get("departments").and_then(Value::as_array);
    let offices = item.get("offices").and_then(Value::as_array);

    let first_dept = departments.and_then(|items| {
        items.iter().find_map(|department| {
            let object = department.as_object()?;
            let name = object.get("name")?;
            if is_truthy(name) {
                value_to_string(Some(name))
            } else {
                None
            }
        })
    });

    let mut raw = Map::new();
    if let Some(metadata) = item.get("metadata") {
        if is_truthy(metadata) {
            raw.insert("metadata".to_string(), metadata.clone());
        }
    }
    if let Some(departments_value) = item.get("departments") {
        if is_truthy(departments_value) {
            let names = departments
                .map(|items| {
                    items
                        .iter()
                        .filter_map(|department| department.as_object())
                        .map(|object| object.get("name").cloned().unwrap_or(Value::Null))
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            raw.insert("departments".to_string(), Value::Array(names));
        }
    }
    if let Some(offices_value) = item.get("offices") {
        if is_truthy(offices_value) {
            let names = offices
                .map(|items| {
                    items
                        .iter()
                        .filter_map(|office| office.as_object())
                        .map(|object| object.get("name").cloned().unwrap_or(Value::Null))
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            raw.insert("offices".to_string(), Value::Array(names));
        }
    }
    if let Some(internal_id) = item.get("internal_job_id") {
        if !internal_id.is_null() {
            raw.insert("internal_job_id".to_string(), internal_id.clone());
        }
    }

    let description = clean_description(item.get("content"));
    let posted_at = parse_iso_datetime(item.get("first_published").and_then(Value::as_str))
        .or_else(|| parse_iso_datetime(item.get("updated_at").and_then(Value::as_str)));
    let requisition_id = parse_requisition_id(item.get("requisition_id"));
    let location = item
        .get("location")
        .and_then(Value::as_object)
        .and_then(|location| location.get("name"))
        .and_then(|name| value_to_string(Some(name)));
    let url = item
        .get("absolute_url")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let title = item
        .get("title")
        .and_then(|value| value_to_string(Some(value)))
        .unwrap_or_default();
    let ats_id = item
        .get("id")
        .and_then(|value| value_to_string(Some(value)))
        .unwrap_or_default();
    let raw_value = if raw.is_empty() {
        None
    } else {
        Some(Value::Object(raw))
    };

    let company = if !board_company.trim().is_empty() {
        board_company.trim().to_string()
    } else if let Some(name) = item.get("company_name").and_then(Value::as_str) {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            ctx.company.slug.clone()
        } else {
            trimmed.to_string()
        }
    } else {
        ctx.company.slug.clone()
    };
    let mut job = Job::new(url, title, company, AtsType::Greenhouse, Some(ats_id));
    job.location = location;
    job.department = first_dept;
    job.description = description;
    job.requisition_id = requisition_id;
    job.posted_at = posted_at;
    job.raw = raw_value;
    Some(job)
}
