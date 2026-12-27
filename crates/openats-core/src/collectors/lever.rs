use async_trait::async_trait;
use chrono::{DateTime, SecondsFormat, Utc};
use serde_json::{Map, Value};

use crate::collectors::helpers::{as_f64, truncate_chars, value_to_string};
use crate::collectors::{Collector, CollectorContext};
use crate::error::Result;
use crate::models::{AtsType, EmploymentType, Job};

#[derive(Debug, Clone, Copy)]
pub struct LeverCollector;

pub fn create() -> Box<dyn Collector> {
    Box::new(LeverCollector)
}

const COMMITMENT_MAP: &[(&str, EmploymentType)] = &[
    ("full-time", EmploymentType::FullTime),
    ("fulltime", EmploymentType::FullTime),
    ("full time", EmploymentType::FullTime),
    ("regular", EmploymentType::FullTime),
    ("part-time", EmploymentType::PartTime),
    ("parttime", EmploymentType::PartTime),
    ("part time", EmploymentType::PartTime),
    ("contract", EmploymentType::Contract),
    ("contractor", EmploymentType::Contract),
    ("consultant", EmploymentType::Contract),
    ("freelance", EmploymentType::Contract),
    ("fixed-term", EmploymentType::Contract),
    ("internship", EmploymentType::Intern),
    ("intern", EmploymentType::Intern),
    ("co-op", EmploymentType::Intern),
    ("temporary", EmploymentType::Temporary),
    ("temp", EmploymentType::Temporary),
    ("seasonal", EmploymentType::Temporary),
];

#[async_trait]
impl Collector for LeverCollector {
    fn ats(&self) -> AtsType {
        AtsType::Lever
    }

    async fn fetch(&self, ctx: &CollectorContext) -> Result<Vec<Job>> {
        let (tenant, api_host) = lever_target(ctx);
        let url = format!("https://{api_host}/v0/postings/{tenant}?mode=json");
        let payload: Value = ctx.client.get_json(&url).await?;
        let mut jobs = Vec::new();
        if let Some(items) = payload.as_array() {
            for item in items {
                if let Some(job) = parse_job(ctx, item) {
                    jobs.push(job);
                }
            }
        }
        Ok(jobs)
    }
}

fn lever_target(ctx: &CollectorContext) -> (String, String) {
    let raw = ctx.company.slug.trim();
    if raw.contains("://") {
        if let Ok(parsed) = url::Url::parse(raw) {
            let host = parsed.host_str().unwrap_or("jobs.lever.co").to_lowercase();
            let api_host = if host == "jobs.eu.lever.co" {
                "api.eu.lever.co"
            } else {
                "api.lever.co"
            };
            let tenant = parsed
                .path()
                .trim_matches('/')
                .split('/')
                .next()
                .unwrap_or("")
                .to_string();
            return (tenant, api_host.to_string());
        }
    }
    let api_host = ctx
        .company
        .url
        .as_deref()
        .and_then(|value| url::Url::parse(value.trim()).ok())
        .and_then(|url| url.host_str().map(str::to_lowercase))
        .filter(|host| host == "jobs.eu.lever.co")
        .map(|_| "api.eu.lever.co")
        .unwrap_or("api.lever.co");
    (raw.to_string(), api_host.to_string())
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

fn map_commitment(value: Option<&Value>) -> Option<&'static str> {
    let commitment = value?.as_str()?;
    let norm = commitment.trim().to_lowercase();
    for &(needle, mapped) in COMMITMENT_MAP {
        if norm.contains(needle) {
            return Some(mapped.as_str());
        }
    }
    None
}

fn map_period(interval: &str) -> Option<&'static str> {
    match interval {
        "1-YEAR" | "PER-YEAR-SALARY" | "YEAR" => Some("YEAR"),
        "1-MONTH" | "MONTH" => Some("MONTH"),
        "1-WEEK" | "WEEK" => Some("WEEK"),
        "1-DAY" | "DAY" => Some("DAY"),
        "1-HOUR" | "PER-HOUR-WAGE" | "HOUR" => Some("HOUR"),
        _ => None,
    }
}

fn parse_ms(value: Option<&Value>) -> Option<String> {
    let value = value?;
    if value.is_null() {
        return None;
    }
    let millis = match value {
        Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64))?,
        _ => return None,
    };
    DateTime::<Utc>::from_timestamp_millis(millis)
        .map(|dt| dt.to_rfc3339_opts(SecondsFormat::Secs, false))
}

fn parse_job(ctx: &CollectorContext, item: &Value) -> Option<Job> {
    if !item.is_object() {
        return None;
    }

    let categories = item.get("categories").and_then(Value::as_object);
    let commitment = categories.and_then(|value| value.get("commitment"));
    let salary_range = item.get("salaryRange").and_then(Value::as_object);

    let salary_min = salary_range
        .and_then(|range| range.get("min"))
        .and_then(|value| as_f64(Some(value)));
    let salary_max = salary_range
        .and_then(|range| range.get("max"))
        .and_then(|value| as_f64(Some(value)));
    let salary_currency = salary_range
        .and_then(|range| range.get("currency"))
        .and_then(|value| value_to_string(Some(value)));
    let interval = salary_range
        .and_then(|range| range.get("interval"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_uppercase();
    let salary_period = map_period(&interval).map(str::to_string);
    let employment_type = map_commitment(commitment).map(str::to_string);

    let intro_html = item
        .get("description")
        .and_then(Value::as_str)
        .unwrap_or("");
    let mut parts: Vec<String> = Vec::new();
    if !intro_html.trim().is_empty() {
        parts.push(intro_html.to_string());
    }
    if let Some(sections) = item.get("lists").and_then(Value::as_array) {
        for section in sections {
            let Some(object) = section.as_object() else {
                continue;
            };
            let heading = object
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();
            let content = object
                .get("content")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();
            if content.is_empty() {
                continue;
            }
            if heading.is_empty() {
                parts.push(content.to_string());
            } else {
                parts.push(format!("<h3>{heading}</h3>\n{content}"));
            }
        }
    }
    let description = if !parts.is_empty() {
        let assembled = parts.join("\n\n");
        let trimmed = assembled.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(truncate_chars(trimmed, 25_000))
        }
    } else if let Some(plain) = item.get("descriptionPlain").and_then(Value::as_str) {
        let trimmed = plain.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(truncate_chars(trimmed, 25_000))
        }
    } else {
        None
    };

    let mut raw = Map::new();
    if let Some(value) = item.get("categories") {
        if is_truthy(value) {
            raw.insert("categories".to_string(), value.clone());
        }
    }
    for key in ["workplaceType", "country", "tags", "additionalPlain"] {
        if let Some(value) = item.get(key) {
            if is_truthy(value) {
                raw.insert(key.to_string(), value.clone());
            }
        }
    }
    let raw_value = if raw.is_empty() {
        None
    } else {
        Some(Value::Object(raw))
    };

    let workplace = item
        .get("workplaceType")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_lowercase();
    let is_remote = if workplace == "remote" {
        Some(true)
    } else if matches!(workplace.as_str(), "on-site" | "onsite" | "in-office") {
        Some(false)
    } else {
        None
    };

    let url = item
        .get("hostedUrl")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let title = item
        .get("text")
        .and_then(|value| value_to_string(Some(value)))
        .unwrap_or_default();
    let ats_id = item
        .get("id")
        .and_then(|value| value_to_string(Some(value)))
        .unwrap_or_default();
    let location_labels: Vec<String>;
    let location = {
        let mut labels: Vec<String> = Vec::new();
        if let Some(primary) = categories
            .and_then(|value| value.get("location"))
            .and_then(|value| value_to_string(Some(value)))
        {
            labels.push(primary);
        }
        if let Some(all) = categories
            .and_then(|value| value.get("allLocations"))
            .and_then(Value::as_array)
        {
            for item in all {
                if let Some(label) = value_to_string(Some(item)) {
                    if !labels.iter().any(|existing| existing == &label) {
                        labels.push(label);
                    }
                }
            }
        }
        location_labels = labels.clone();
        if labels.is_empty() {
            None
        } else {
            Some(labels.join("; "))
        }
    };
    let country_iso = item
        .get("country")
        .and_then(Value::as_str)
        .and_then(|country| crate::countries::infer_country_iso(Some(country)));
    let department = categories
        .and_then(|value| value.get("department"))
        .and_then(|value| value_to_string(Some(value)));

    let mut job = Job::new(
        url,
        title,
        ctx.company.slug.clone(),
        AtsType::Lever,
        Some(ats_id),
    );
    job.location = location;
    job.locations = if location_labels.is_empty() {
        None
    } else {
        Some(location_labels)
    };
    job.country_iso = country_iso;
    job.department = department;
    job.team = categories
        .and_then(|value| value.get("team"))
        .and_then(|value| value_to_string(Some(value)));
    job.apply_url = item
        .get("applyUrl")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    job.commitment = commitment
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    job.workplace_type = item
        .get("workplaceType")
        .and_then(Value::as_str)
        .map(str::to_string);
    job.employment_type = employment_type;
    job.description = description;
    job.is_remote = is_remote;
    job.salary_min = salary_min;
    job.salary_max = salary_max;
    job.salary_currency = salary_currency;
    job.salary_period = salary_period;
    job.posted_at = parse_ms(item.get("createdAt"));
    job.raw = raw_value;
    Some(job)
}
