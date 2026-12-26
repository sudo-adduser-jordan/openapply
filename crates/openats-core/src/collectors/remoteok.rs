use async_trait::async_trait;
use regex::Regex;
use serde_json::{Map, Value};
use std::sync::OnceLock;

use crate::collectors::helpers::{html_unescape, parse_iso_datetime, truncate_chars};
use crate::collectors::{Collector, CollectorContext};
use crate::error::{AppError, Result};
use crate::http::{header_map, RequestOptions};
use crate::models::{AtsType, Job};

const API_URL: &str = "https://remoteok.com/api";
const MAX_RETRIES: u32 = 3;
const RETRY_BASE_DELAY: f64 = 1.5;

#[derive(Debug, Clone, Copy, Default)]
pub struct RemoteOkCollector;

pub fn create() -> Box<dyn Collector> {
    Box::new(RemoteOkCollector)
}

fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().map(|v| v != 0.0).unwrap_or(false),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

fn py_str_or_empty(value: Option<&Value>) -> String {
    match value {
        Some(v) if truthy(v) => match v {
            Value::String(s) => s.clone(),
            Value::Number(n) => n.to_string(),
            Value::Bool(b) => {
                if *b {
                    "True".to_string()
                } else {
                    "False".to_string()
                }
            }
            _ => String::new(),
        },
        _ => String::new(),
    }
}

fn to_pos_float(value: Option<&Value>) -> Option<f64> {
    match value? {
        Value::Number(n) => n.as_f64().filter(|v| *v > 0.0),
        _ => None,
    }
}

fn epoch_to_dt(value: Option<&Value>) -> Option<String> {
    let value = value?;
    let sec: i64 = match value {
        Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64))?,
        Value::String(s) => s.trim().parse::<i64>().ok()?,
        Value::Bool(b) => {
            if *b {
                1
            } else {
                0
            }
        }
        _ => return None,
    };
    if sec <= 0 {
        return None;
    }
    chrono::DateTime::<chrono::Utc>::from_timestamp(sec, 0)
        .map(|dt| dt.to_rfc3339_opts(chrono::SecondsFormat::Secs, false))
}

fn iso_to_dt(value: Option<&Value>) -> Option<String> {
    parse_iso_datetime(value.and_then(Value::as_str))
}

fn clean_description(value: Option<&Value>) -> Option<String> {
    let raw = value?.as_str()?;
    if raw.trim().is_empty() {
        return None;
    }
    static ANTIBOT_RE: OnceLock<Regex> = OnceLock::new();
    static TAG_RE: OnceLock<Regex> = OnceLock::new();
    static WS_RE: OnceLock<Regex> = OnceLock::new();
    let antibot_re = ANTIBOT_RE.get_or_init(|| {
        Regex::new(
            r"(?s)Please mention the word \*\*[A-Z]+\*\* and tag [^\s]+ when applying.+?\(.+?\)\.\s*(This is a beta feature.+?human\.)?",
        )
        .unwrap()
    });
    let tag_re = TAG_RE.get_or_init(|| Regex::new(r"<[^>]+>").unwrap());
    let ws_re = WS_RE.get_or_init(|| Regex::new(r"\s+").unwrap());

    let mut text = html_unescape(raw);
    text = antibot_re.replace_all(&text, "").into_owned();
    text = tag_re.replace_all(&text, " ").into_owned();
    text = ws_re.replace_all(&text, " ").trim().to_string();
    let text = truncate_chars(&text, 25_000);
    if text.is_empty() {
        None
    } else {
        Some(text)
    }
}

fn parse_job(item: &serde_json::Map<String, Value>) -> Option<Job> {
    let ats_id = py_str_or_empty(item.get("id"));
    let title_source = item
        .get("position")
        .filter(|v| truthy(v))
        .or_else(|| item.get("title").filter(|v| truthy(v)));
    let title = title_source
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let company = item
        .get("company")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let url = item.get("url").and_then(Value::as_str).unwrap_or("");
    if ats_id.is_empty() || title.is_empty() || url.is_empty() {
        return None;
    }

    let location = item
        .get("location")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let salary_min = to_pos_float(item.get("salary_min"));
    let salary_max = to_pos_float(item.get("salary_max"));
    let salary_currency = if salary_min.is_some() || salary_max.is_some() {
        Some("USD".to_string())
    } else {
        None
    };

    let description = clean_description(item.get("description"));
    let posted_at = epoch_to_dt(item.get("epoch")).or_else(|| iso_to_dt(item.get("date")));

    let tags_clean: Vec<String> = item
        .get("tags")
        .and_then(Value::as_array)
        .map(|tags| {
            tags.iter()
                .filter_map(|t| t.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();

    let mut raw = Map::new();
    if !tags_clean.is_empty() {
        let limited: Vec<Value> = tags_clean
            .iter()
            .take(30)
            .cloned()
            .map(Value::String)
            .collect();
        raw.insert("tags".to_string(), Value::Array(limited));
    }
    if let Some(verified) = item.get("verified") {
        if truthy(verified) {
            raw.insert("verified".to_string(), verified.clone());
        }
    }
    if let Some(original) = item.get("original") {
        if truthy(original) {
            raw.insert("original_post_id".to_string(), original.clone());
        }
    }

    let mut job = Job::new(
        url,
        title,
        if company.is_empty() {
            "Unknown".to_string()
        } else {
            company
        },
        AtsType::Remoteok,
        Some(ats_id),
    );
    job.location = location;
    job.is_remote = Some(true);
    job.salary_currency = salary_currency;
    job.salary_period = Some("YEAR".to_string());
    job.salary_min = salary_min;
    job.salary_max = salary_max;
    job.description = description;
    job.posted_at = posted_at;
    job.raw = if raw.is_empty() {
        None
    } else {
        Some(Value::Object(raw))
    };
    Some(job)
}

#[async_trait]
impl Collector for RemoteOkCollector {
    fn ats(&self) -> AtsType {
        AtsType::Remoteok
    }

    async fn fetch(&self, ctx: &CollectorContext) -> Result<Vec<Job>> {
        let response = ctx
            .client
            .request(
                reqwest::Method::GET,
                API_URL,
                RequestOptions {
                    headers: header_map(&[
                        ("User-Agent", "Mozilla/5.0"),
                        ("Accept", "application/json"),
                    ]),
                    max_retries: MAX_RETRIES,
                    retry_base_delay: RETRY_BASE_DELAY,
                    retryable_statuses: vec![429],
                    ..Default::default()
                },
            )
            .await?;
        let payload: Value = response
            .json()
            .await
            .map_err(|e| AppError::Collector(format!("Remote OK returned non-JSON: {e}")))?;
        let items = payload.as_array().ok_or_else(|| {
            AppError::Collector("Remote OK API shape changed — expected a list".to_string())
        })?;

        let mut seen = std::collections::HashSet::new();
        let mut jobs = Vec::new();
        for item in items {
            let Some(obj) = item.as_object() else {
                continue;
            };
            match obj.get("id") {
                Some(v) if truthy(v) => {}
                _ => continue,
            }
            let Some(job) = parse_job(obj) else {
                continue;
            };
            let Some(ats_id) = job.ats_id.clone() else {
                continue;
            };
            if seen.contains(&ats_id) {
                continue;
            }
            seen.insert(ats_id);
            jobs.push(job);
        }
        Ok(jobs)
    }
}
