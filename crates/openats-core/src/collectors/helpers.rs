use chrono::{DateTime, Utc};
use regex::Regex;
use serde_json::Value;
use std::sync::OnceLock;

pub fn parse_iso_datetime(value: Option<&str>) -> Option<String> {
    let raw = value?.trim();
    if raw.is_empty() {
        return None;
    }
    let normalized = raw.replace('Z', "+00:00");
    if let Ok(dt) = DateTime::parse_from_rfc3339(&normalized) {
        return Some(
            dt.with_timezone(&Utc)
                .to_rfc3339_opts(chrono::SecondsFormat::Secs, false),
        );
    }
    if let Ok(dt) = DateTime::parse_from_str(&normalized, "%Y-%m-%d %H:%M:%S%z") {
        return Some(
            dt.with_timezone(&Utc)
                .to_rfc3339_opts(chrono::SecondsFormat::Secs, false),
        );
    }
    use chrono::{NaiveDate, NaiveDateTime};
    for format in [
        "%Y-%m-%dT%H:%M:%S",
        "%Y-%m-%dT%H:%M:%S%.f",
        "%Y-%m-%d %H:%M:%S",
        "%Y-%m-%d %H:%M:%S%.f",
    ] {
        if let Ok(dt) = NaiveDateTime::parse_from_str(raw, format) {
            return Some(
                dt.and_utc()
                    .to_rfc3339_opts(chrono::SecondsFormat::Secs, false),
            );
        }
    }
    if let Ok(date) = NaiveDate::parse_from_str(raw, "%Y-%m-%d") {
        return Some(format!("{}T00:00:00Z", date.format("%Y-%m-%d")));
    }
    None
}

pub fn parse_iso_datetime_value(value: Option<&Value>) -> Option<String> {
    parse_iso_datetime(value.and_then(Value::as_str))
}

pub fn html_unescape(raw: &str) -> String {
    html_escape::decode_html_entities(raw).to_string()
}

pub fn strip_html(raw: &str) -> String {
    static BLOCK_RE: OnceLock<Regex> = OnceLock::new();
    static TAG_RE: OnceLock<Regex> = OnceLock::new();
    static HORIZ_RE: OnceLock<Regex> = OnceLock::new();
    static BLANK_RE: OnceLock<Regex> = OnceLock::new();
    let block_re = BLOCK_RE.get_or_init(|| {
        Regex::new(r"(?i)<\s*(?:br\s*/?|/li|/p|/div|/h[1-6]|/tr|/ul|/ol)\s*>").unwrap()
    });
    let tag_re = TAG_RE.get_or_init(|| Regex::new(r"<[^>]+>").unwrap());
    let horiz_re = HORIZ_RE.get_or_init(|| Regex::new(r"[ \t\r\f\v]+").unwrap());
    let blank_re = BLANK_RE.get_or_init(|| Regex::new(r"\n{3,}").unwrap());
    let text = html_unescape(raw);
    let text = block_re.replace_all(&text, "\n");
    let text = tag_re.replace_all(&text, "");
    let text = horiz_re.replace_all(&text, " ");
    blank_re.replace_all(&text, "\n\n").trim().to_string()
}

pub fn truncate_chars(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        text.to_string()
    } else {
        text.chars().take(max).collect()
    }
}

pub fn optional_string(value: Option<&Value>) -> Option<String> {
    match value? {
        Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_string())
            }
        }
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

pub fn value_to_string(value: Option<&Value>) -> Option<String> {
    match value? {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        Value::Array(items) => {
            let strings: Vec<String> = items
                .iter()
                .filter_map(|item| string_or_scalar(item))
                .collect();
            if strings.is_empty() {
                None
            } else {
                Some(strings.join(", "))
            }
        }
        Value::Object(_) => None,
        Value::Null => None,
    }
}

fn string_or_scalar(value: &Value) -> Option<String> {
    match value {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

pub fn as_f64(value: Option<&Value>) -> Option<f64> {
    match value? {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => {
            let cleaned = s.trim().replace(',', "");
            cleaned.parse::<f64>().ok()
        }
        _ => None,
    }
}

pub fn as_bool(value: Option<&Value>) -> Option<bool> {
    match value? {
        Value::Bool(b) => Some(*b),
        Value::Number(n) => n.as_i64().map(|n| n != 0),
        Value::String(s) => match s.trim().to_ascii_lowercase().as_str() {
            "true" | "1" | "yes" => Some(true),
            "false" | "0" | "no" => Some(false),
            _ => None,
        },
        _ => None,
    }
}

pub fn first_word(value: Option<&Value>) -> Option<String> {
    value?
        .as_str()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

pub fn normalize_whitespace(value: &str) -> String {
    value.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn url_encode_query(pairs: &[(&str, String)]) -> String {
    let mut serializer = url::form_urlencoded::Serializer::new(String::new());
    for (key, value) in pairs {
        serializer.append_pair(key, value);
    }
    serializer.finish()
}

pub fn slugify(text: &str) -> String {
    let mut out = String::new();
    for ch in text.to_lowercase().chars() {
        if ch.is_alphanumeric() || ch == ' ' || ch == '-' || ch == '_' {
            out.push(ch);
        }
    }
    let replaced = out.replace([' ', '_'], "-");
    replaced
        .split('-')
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("-")
}

pub fn find_job_posting_json(html_text: &str) -> Option<Value> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let regex = RE.get_or_init(|| {
        Regex::new(r#"(?is)<script[^>]+type=["']application/ld\+json["'][^>]*>(.*?)</script>"#)
            .unwrap()
    });
    for captures in regex.captures_iter(html_text) {
        let raw = captures.get(1).map(|value| value.as_str()).unwrap_or("");
        let Ok(payload) = serde_json::from_str::<Value>(raw) else {
            continue;
        };
        let nodes: Vec<&Value> = match &payload {
            Value::Object(map) => match map.get("@graph") {
                Some(Value::Array(arr)) => arr.iter().collect(),
                Some(other) => vec![other],
                None => vec![&payload],
            },
            Value::Array(arr) => arr.iter().collect(),
            _ => vec![&payload],
        };
        for node in nodes {
            let Some(object) = node.as_object() else {
                continue;
            };
            let is_posting = match object.get("@type") {
                Some(Value::String(kind)) => kind == "JobPosting",
                Some(Value::Array(kinds)) => {
                    kinds.iter().any(|kind| kind.as_str() == Some("JobPosting"))
                }
                _ => false,
            };
            if is_posting {
                return Some(node.clone());
            }
        }
    }
    None
}

fn json_number(value: Option<&Value>) -> Option<f64> {
    match value? {
        Value::Number(number) => number.as_f64(),
        Value::String(text) => text.trim().parse().ok(),
        _ => None,
    }
}

fn json_salary_period(value: Option<&Value>) -> Option<String> {
    let raw = value?.as_str()?.trim().to_lowercase();
    match raw.as_str() {
        "hour" | "hourly" => Some("HOUR".to_string()),
        "day" | "daily" => Some("DAY".to_string()),
        "week" | "weekly" => Some("WEEK".to_string()),
        "month" | "monthly" => Some("MONTH".to_string()),
        "year" | "yearly" | "annual" | "annually" => Some("YEAR".to_string()),
        _ => None,
    }
}

pub fn apply_job_posting_json(
    job: &mut crate::models::Job,
    posting: &Value,
    include_description: bool,
) {
    use crate::models::EmploymentType;
    let Some(object) = posting.as_object() else {
        return;
    };
    if include_description {
        if let Some(description) = object.get("description").and_then(Value::as_str) {
            let cleaned = strip_html(description);
            let trimmed = cleaned.trim();
            if !trimmed.is_empty() {
                job.description = Some(truncate_chars(trimmed, 25_000));
            }
        }
    }
    if let Some(name) = object
        .get("hiringOrganization")
        .and_then(Value::as_object)
        .and_then(|organization| organization.get("name"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        job.company = name.to_string();
    }
    if let Some(posted) = object.get("datePosted").and_then(Value::as_str) {
        if let Some(parsed) = parse_iso_datetime(Some(posted)) {
            job.posted_at = Some(parsed.clone());
            job.source_created_at = Some(parsed);
        }
    }
    if let Some(deadline) = object.get("validThrough").and_then(Value::as_str) {
        job.application_deadline = parse_iso_datetime(Some(deadline));
    }
    if let Some(kinds) = object.get("employmentType") {
        let list: Vec<&Value> = match kinds {
            Value::Array(items) => items.iter().collect(),
            other => vec![other],
        };
        for kind in list {
            let Some(kind) = kind.as_str() else {
                continue;
            };
            let mapped = match kind.trim().to_uppercase().as_str() {
                "FULL_TIME" => Some(EmploymentType::FullTime),
                "PART_TIME" => Some(EmploymentType::PartTime),
                "CONTRACT" | "CONTRACTOR" => Some(EmploymentType::Contract),
                "INTERN" | "INTERNSHIP" => Some(EmploymentType::Intern),
                "TEMPORARY" => Some(EmploymentType::Temporary),
                _ => None,
            };
            if let Some(mapped) = mapped {
                job.employment_type = Some(mapped.as_str().to_string());
                break;
            }
        }
    }
    if let Some(salary) = object.get("baseSalary").and_then(Value::as_object) {
        let value = salary.get("value").and_then(Value::as_object);
        let currency = salary
            .get("currency")
            .and_then(Value::as_str)
            .map(str::to_string);
        let min = value
            .and_then(|value| value.get("minValue"))
            .and_then(|value| json_number(Some(value)))
            .or_else(|| {
                value
                    .and_then(|value| value.get("value"))
                    .and_then(|value| json_number(Some(value)))
            });
        let max = value
            .and_then(|value| value.get("maxValue"))
            .and_then(|value| json_number(Some(value)));
        if min.is_some() || max.is_some() {
            if let Some(currency) = currency {
                if currency.trim().len() == 3 {
                    job.salary_currency = Some(currency.trim().to_uppercase());
                }
            }
            job.salary_min = min;
            job.salary_max = max.or(min);
            job.salary_period = json_salary_period(value.and_then(|value| value.get("unitText")));
        }
    }
    let locations: Vec<&Value> = match object.get("jobLocation") {
        Some(Value::Array(items)) => items.iter().collect(),
        Some(value) => vec![value],
        None => Vec::new(),
    };
    let mut labels: Vec<String> = Vec::new();
    for location in locations {
        let Some(address) = location.get("address").and_then(Value::as_object) else {
            continue;
        };
        let mut parts: Vec<String> = Vec::new();
        for key in ["addressLocality", "addressRegion"] {
            if let Some(part) = address
                .get(key)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
            {
                parts.push(part.to_string());
            }
        }
        if let Some(country) = address.get("addressCountry").and_then(|value| {
            value.as_str().map(str::to_string).or_else(|| {
                value
                    .get("name")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
        }) {
            let trimmed = country.trim();
            if !trimmed.is_empty() {
                parts.push(trimmed.to_string());
            }
            if job.country_iso.is_none() {
                job.country_iso = crate::countries::infer_country_iso(Some(trimmed));
            }
        }
        if !parts.is_empty() {
            let label = parts.join(", ");
            if !labels.contains(&label) {
                labels.push(label);
            }
        }
        if labels.len() == 1 {
            if let Some(geo) = location.get("geo").and_then(Value::as_object) {
                job.lat = json_number(geo.get("latitude"));
                job.lon = json_number(geo.get("longitude"));
            }
        }
    }
    if !labels.is_empty() {
        if job
            .location
            .as_deref()
            .map(|value| value.trim().is_empty())
            .unwrap_or(true)
        {
            job.location = Some(labels[0].clone());
        }
        job.locations = Some(labels);
    }
    if object.get("jobLocationType").and_then(Value::as_str) == Some("TELECOMMUTE") {
        job.is_remote = Some(true);
    }
}
