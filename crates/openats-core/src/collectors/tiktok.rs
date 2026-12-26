use std::sync::OnceLock;

use async_trait::async_trait;
use regex::Regex;
use reqwest::Method;
use serde_json::{json, Map, Value};

use crate::collectors::helpers::{truncate_chars, value_to_string};
use crate::collectors::{Collector, CollectorContext};
use crate::error::{AppError, Result};
use crate::http::{header_map, RequestOptions};
use crate::models::{AtsType, EmploymentType, Job};

const API_URL: &str = "https://api.lifeattiktok.com/api/v1/public/supplier/search/job/posts";
const PAGE_SIZE: i64 = 100;

#[derive(Debug, Clone, Copy)]
pub struct TikTokCollector;

#[async_trait]
impl Collector for TikTokCollector {
    fn ats(&self) -> AtsType {
        AtsType::Tiktok
    }

    async fn fetch(&self, ctx: &CollectorContext) -> Result<Vec<Job>> {
        let mut all_jobs = Vec::new();
        let mut offset: i64 = 0;
        loop {
            let payload = json!({
                "limit": PAGE_SIZE,
                "offset": offset,
                "keyword": "",
                "category_id_list": [],
                "subject_id_list": [],
                "location_code_list": [],
                "job_function_id_list": [],
            });
            let options = RequestOptions {
                headers: header_map(&[
                    ("accept", "*/*"),
                    ("accept-language", "en-US"),
                    ("content-type", "application/json"),
                    ("website-path", "tiktok"),
                    ("origin", "https://lifeattiktok.com"),
                    ("referer", "https://lifeattiktok.com/"),
                    ("user-agent", "Mozilla/5.0"),
                ]),
                json: Some(payload),
                max_retries: 1,
                ..Default::default()
            };
            let response = ctx
                .client
                .request(Method::POST, API_URL, options)
                .await
                .map_err(|error| AppError::collector(format!("TikTok fetch failed: {error}")))?;
            let root: Value = response
                .json()
                .await
                .map_err(|error| AppError::collector(format!("TikTok fetch failed: {error}")))?;
            let data = root.get("data").and_then(Value::as_object);
            let jobs = match data
                .and_then(|item| item.get("job_post_list"))
                .and_then(Value::as_array)
            {
                Some(jobs) if !jobs.is_empty() => jobs,
                _ => break,
            };
            for item in jobs {
                all_jobs.push(parse_job(item));
            }
            let total = data
                .and_then(|item| item.get("count"))
                .and_then(|value| value_to_i64(Some(value)))
                .unwrap_or(0);
            offset += jobs.len() as i64;
            if offset >= total || jobs.len() < PAGE_SIZE as usize {
                break;
            }
        }
        Ok(all_jobs)
    }
}

pub fn create() -> Box<dyn Collector> {
    Box::new(TikTokCollector)
}

fn parse_job(item: &Value) -> Job {
    let ats_id = truthy_scalar(item.get("id")).unwrap_or_default();
    let post_info = item.get("job_post_info").and_then(Value::as_object);

    let requisition_id = match item.get("code") {
        Some(Value::String(code)) if !code.trim().is_empty() => Some(code.trim().to_string()),
        _ => {
            if ats_id.is_empty() {
                None
            } else {
                Some(ats_id.clone())
            }
        }
    };

    let mut raw = Map::new();
    let raw_keys = [
        "job_category",
        "job_subject",
        "recruit_type",
        "experience",
        "department_info",
        "skill_list",
        "tag_list",
        "process_type",
    ];
    for key in raw_keys {
        if let Some(value) = item.get(key) {
            if is_truthy(value) {
                raw.insert(key.to_string(), value.clone());
            }
        }
    }

    let title = first_truthy(&[item.get("title"), item.get("name")])
        .and_then(|value| value_to_string(Some(value)))
        .unwrap_or_else(|| "Untitled".to_string());
    let posted_at = parse_ts(first_truthy(&[
        item.get("publish_time"),
        item.get("post_time"),
    ]));

    let mut job = Job::new(
        format!("https://lifeattiktok.com/search/{ats_id}"),
        title,
        "TikTok",
        AtsType::Tiktok,
        Some(ats_id),
    );
    job.location = extract_location(item);
    job.department = extract_label(item.get("job_category"));
    job.employment_type = map_recruit_type(item.get("recruit_type"));
    job.description = compose_description(item.get("description"), item.get("requirement"));
    job.requisition_id = requisition_id;
    job.salary_min = to_float(post_info.and_then(|info| info.get("min_salary")));
    job.salary_max = to_float(post_info.and_then(|info| info.get("max_salary")));
    job.salary_currency = post_info
        .and_then(|info| info.get("currency"))
        .and_then(Value::as_str)
        .map(str::to_string);
    job.posted_at = posted_at;
    if !raw.is_empty() {
        job.raw = Some(Value::Object(raw));
    }
    job
}

fn compose_description(description: Option<&Value>, requirement: Option<&Value>) -> Option<String> {
    let mut parts = Vec::new();
    for source in [description, requirement] {
        if let Some(Value::String(text)) = source {
            let trimmed = text.trim();
            if !trimmed.is_empty() {
                parts.push(trimmed.to_string());
            }
        }
    }
    if parts.is_empty() {
        return None;
    }
    let text = parts.join("\n\n");
    static BLANK_RE: OnceLock<Regex> = OnceLock::new();
    let blank_re = BLANK_RE.get_or_init(|| Regex::new(r"\n{3,}").unwrap());
    let text = blank_re.replace_all(&text, "\n\n");
    let text = truncate_chars(text.trim(), 25_000);
    if text.is_empty() {
        None
    } else {
        Some(text)
    }
}

fn extract_label(value: Option<&Value>) -> Option<String> {
    let object = value?.as_object()?;
    for key in ["en_name", "i18n_name", "name"] {
        if let Some(Value::String(text)) = object.get(key) {
            let trimmed = text.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

fn map_recruit_type(value: Option<&Value>) -> Option<String> {
    let label = extract_label(value)?;
    let normalized = label.to_lowercase();
    const PATTERNS: &[(&str, EmploymentType)] = &[
        ("intern", EmploymentType::Intern),
        ("internship", EmploymentType::Intern),
        ("contract", EmploymentType::Contract),
        ("contractor", EmploymentType::Contract),
        ("temporary", EmploymentType::Temporary),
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
            return Some(mapped.as_str().to_string());
        }
    }
    None
}

fn extract_location(item: &Value) -> Option<String> {
    if let Some(city_info) = item.get("city_info") {
        if city_info.is_object() {
            let mut parts = Vec::new();
            let mut node = Some(city_info);
            while let Some(value) = node {
                let Some(object) = value.as_object() else {
                    break;
                };
                let name = first_truthy(&[object.get("en_name"), object.get("name")])
                    .and_then(|value| value_to_string(Some(value)));
                if let Some(name) = name {
                    if !name.is_empty() {
                        parts.push(name);
                    }
                }
                node = object.get("parent");
            }
            if !parts.is_empty() {
                return Some(parts.join(", "));
            }
        }
    }
    if let Some(Value::Array(city_list)) = item.get("city_list") {
        if let Some(first) = city_list.first().and_then(Value::as_object) {
            if let Some(name) = first
                .get("name")
                .and_then(|value| value_to_string(Some(value)))
            {
                return Some(name);
            }
        }
    }
    None
}

fn to_float(value: Option<&Value>) -> Option<f64> {
    match value? {
        Value::Number(number) => number.as_f64(),
        Value::String(text) => {
            if text.is_empty() {
                None
            } else {
                text.trim().parse::<f64>().ok()
            }
        }
        Value::Bool(flag) => Some(if *flag { 1.0 } else { 0.0 }),
        _ => None,
    }
}

fn parse_ts(value: Option<&Value>) -> Option<String> {
    let value = value?;
    if !is_truthy(value) {
        return None;
    }
    let seconds = match value {
        Value::Number(number) => number
            .as_i64()
            .or_else(|| number.as_f64().map(|value| value as i64))?,
        Value::String(text) => text.trim().parse::<i64>().ok()?,
        _ => return None,
    };
    chrono::DateTime::<chrono::Utc>::from_timestamp(seconds, 0)
        .map(|dt| dt.to_rfc3339_opts(chrono::SecondsFormat::Secs, false))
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
