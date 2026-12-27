use std::collections::HashSet;

use async_trait::async_trait;
use reqwest::Method;
use serde_json::{Map, Value};

use crate::collectors::helpers::{html_unescape, parse_iso_datetime, truncate_chars};
use crate::collectors::{Collector, CollectorContext};
use crate::error::{AppError, Result};
use crate::http::{header_map, RequestOptions};
use crate::models::{AtsType, EmploymentType, Job};

const API_TEMPLATE: &str = "https://{slug}.pinpointhq.com/postings.json";
const MAX_RETRIES: u32 = 3;
const RETRY_BASE_DELAY: f64 = 1.5;

const TYPE_MAP: &[(&str, EmploymentType)] = &[
    ("full_time", EmploymentType::FullTime),
    ("part_time", EmploymentType::PartTime),
    ("contract", EmploymentType::Contract),
    ("fixed_term", EmploymentType::Contract),
    ("fixed_term_full_time", EmploymentType::Contract),
    ("fixed_term_part_time", EmploymentType::Contract),
    ("freelance", EmploymentType::Contract),
    ("intern", EmploymentType::Intern),
    ("internship", EmploymentType::Intern),
    ("trainee", EmploymentType::Intern),
    ("apprentice", EmploymentType::Intern),
    ("apprenticeship", EmploymentType::Intern),
    ("temporary", EmploymentType::Temporary),
    ("casual", EmploymentType::Temporary),
    ("seasonal", EmploymentType::Temporary),
    ("permanent_full_time", EmploymentType::FullTime),
    ("permanent_part_time", EmploymentType::PartTime),
    ("permanent", EmploymentType::FullTime),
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

fn lookup_employment_type(norm: &str) -> Option<EmploymentType> {
    TYPE_MAP
        .iter()
        .find(|entry| entry.0 == norm)
        .map(|entry| entry.1)
}

fn map_employment_type(value: Option<&Value>) -> Option<String> {
    let raw = match value {
        Some(Value::String(s)) => s,
        _ => return None,
    };
    let norm = raw.trim().to_lowercase();
    if norm.is_empty() {
        return None;
    }
    if let Some(mapped) = lookup_employment_type(&norm) {
        return Some(mapped.as_str().to_string());
    }
    for prefix in ["permanent_", "fixed_term_", "regular_"] {
        if let Some(tail) = norm.strip_prefix(prefix) {
            if let Some(mapped) = lookup_employment_type(tail) {
                return Some(mapped.as_str().to_string());
            }
        }
    }
    for (needle, mapped) in TYPE_MAP.iter().copied() {
        if norm.contains(needle) {
            return Some(mapped.as_str().to_string());
        }
    }
    None
}

fn period_map(frequency: &str) -> Option<String> {
    let period = match frequency {
        "yearly" => "YEAR",
        "monthly" => "MONTH",
        "weekly" => "WEEK",
        "daily" => "DAY",
        "hourly" => "HOUR",
        _ => return None,
    };
    Some(period.to_string())
}

fn to_float(value: Option<&Value>) -> Option<f64> {
    match value? {
        Value::Null => None,
        Value::String(raw) => {
            if raw.is_empty() {
                None
            } else {
                raw.trim().parse::<f64>().ok()
            }
        }
        Value::Number(number) => number.as_f64(),
        Value::Bool(flag) => Some(if *flag { 1.0 } else { 0.0 }),
        _ => None,
    }
}

fn assemble_description(item: &Map<String, Value>) -> String {
    let mut parts: Vec<String> = Vec::new();
    if let Some(intro) = item.get("description").and_then(Value::as_str) {
        if !intro.trim().is_empty() {
            parts.push(intro.to_string());
        }
    }
    for (body_key, header_key) in [
        ("key_responsibilities", "key_responsibilities_header"),
        (
            "skills_knowledge_expertise",
            "skills_knowledge_expertise_header",
        ),
        ("benefits", "benefits_header"),
    ] {
        let Some(body) = item.get(body_key).and_then(Value::as_str) else {
            continue;
        };
        if body.trim().is_empty() {
            continue;
        }
        if let Some(header) = item
            .get(header_key)
            .and_then(Value::as_str)
            .filter(|header| !header.trim().is_empty())
        {
            parts.push(format!("<h3>{}</h3>\n{}", header.trim(), body.trim()));
        } else {
            parts.push(body.trim().to_string());
        }
    }
    parts.join("\n\n")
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
    if let Some(Value::String(name)) = location.get("name") {
        let trimmed = name.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
    let mut parts = Vec::new();
    for key in ["city", "province", "country"] {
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

fn extract_is_remote(value: Option<&Value>) -> Option<bool> {
    let workplace = match value {
        Some(Value::String(raw)) => raw.trim().to_lowercase(),
        _ => return None,
    };
    match workplace.as_str() {
        "remote" => Some(true),
        "onsite" | "on_site" | "office" => Some(false),
        _ => None,
    }
}

fn parse_posting(item: &Map<String, Value>, slug: &str) -> Option<Job> {
    let ats_id = value_str_trimmed(item.get("id"));
    let title = value_str_trimmed(item.get("title"));
    let url = match item.get("url") {
        Some(Value::String(s)) if !s.is_empty() => s.clone(),
        Some(value) if truthy(Some(value)) => py_string(value),
        _ => String::new(),
    };
    if ats_id.is_empty() || title.is_empty() || url.is_empty() {
        return None;
    }

    let compensation_visible = truthy(item.get("compensation_visible"));
    let comp_currency = if compensation_visible {
        match item.get("compensation_currency") {
            Some(Value::String(s)) => Some(s.clone()),
            _ => None,
        }
    } else {
        None
    };
    let comp_min = if compensation_visible {
        to_float(item.get("compensation_minimum"))
    } else {
        None
    };
    let comp_max = if compensation_visible {
        to_float(item.get("compensation_maximum"))
    } else {
        None
    };
    let comp_period = if compensation_visible {
        let frequency = item
            .get("compensation_frequency")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_lowercase();
        period_map(&frequency)
    } else {
        None
    };

    let job_meta = item.get("job").and_then(Value::as_object);
    let department = job_meta
        .and_then(|meta| meta.get("department"))
        .and_then(Value::as_object)
        .and_then(|dept| dept.get("name"))
        .filter(|value| truthy(Some(*value)))
        .and_then(Value::as_str)
        .map(str::to_string);

    let mut raw = Map::new();
    for key in [
        "employment_type",
        "workplace_type",
        "experience_level",
        "office",
        "schedule",
        "tags",
        "remote_country_restriction",
    ] {
        if let Some(value) = item.get(key) {
            if truthy(Some(value)) {
                raw.insert(key.to_string(), value.clone());
            }
        }
    }

    let mut job = Job::new(url, title, slug, AtsType::Pinpoint, Some(ats_id));
    job.location = format_location(item.get("location"));
    job.is_remote = extract_is_remote(item.get("workplace_type"));
    job.employment_type = map_employment_type(item.get("employment_type"));
    job.department = department;
    job.requisition_id = match item.get("reference") {
        Some(Value::String(reference)) => Some(reference.clone()),
        _ => None,
    };
    let assembled = assemble_description(item);
    job.description = html_unescape_for_desc(Some(&Value::String(assembled)), 25_000);
    job.salary_currency = comp_currency;
    job.salary_min = comp_min;
    job.salary_max = comp_max;
    job.salary_period = comp_period;
    job.posted_at = parse_iso_datetime(item.get("first_published_at").and_then(Value::as_str));
    job.raw = if raw.is_empty() {
        None
    } else {
        Some(Value::Object(raw))
    };
    Some(job)
}

#[derive(Debug, Clone, Copy)]
pub struct PinpointCollector;

#[async_trait]
impl Collector for PinpointCollector {
    fn ats(&self) -> AtsType {
        AtsType::Pinpoint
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
                    AppError::collector(format!("Pinpoint returned {code} for {slug}"))
                }
                other => AppError::collector(format!("Pinpoint fetch failed for {slug}: {other}")),
            })?;

        if response.url().as_str() != url.as_str() {
            return Err(AppError::not_found(format!(
                "Pinpoint tenant has no active careers site: {slug}"
            )));
        }
        let status = response.status().as_u16();
        if matches!(status, 301 | 302 | 303 | 307 | 308) {
            return Err(AppError::not_found(format!(
                "Pinpoint tenant has no active careers site: {slug}"
            )));
        }
        if status == 404 {
            return Err(AppError::not_found(format!(
                "Pinpoint tenant not found: {slug}"
            )));
        }
        if status != 200 {
            return Err(AppError::collector(format!(
                "Pinpoint returned {status} for {slug}"
            )));
        }
        let text = response.text().await?;
        let payload: Value = serde_json::from_str(&text).map_err(|err| {
            AppError::collector(format!(
                "Pinpoint returned malformed JSON for {slug}: {err}"
            ))
        })?;
        let data = payload
            .as_object()
            .and_then(|object| object.get("data"))
            .and_then(Value::as_array)
            .ok_or_else(|| {
                AppError::collector(format!("Pinpoint returned unexpected payload for {slug}"))
            })?;
        let mut jobs = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        for item in data {
            let Some(object) = item.as_object() else {
                continue;
            };
            if let Some(job) = parse_posting(object, slug) {
                if let Some(ats_id) = job.ats_id.clone() {
                    if seen.insert(ats_id) {
                        jobs.push(job);
                    }
                }
            }
        }
        Ok(jobs)
    }
}

pub fn create() -> Box<dyn Collector> {
    Box::new(PinpointCollector)
}
