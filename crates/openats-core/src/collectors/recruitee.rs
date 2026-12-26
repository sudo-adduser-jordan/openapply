use async_trait::async_trait;
use chrono::{NaiveDate, NaiveDateTime, SecondsFormat};
use regex::Regex;
use reqwest::Method;
use serde_json::{Map, Value};

use crate::collectors::helpers::{
    html_unescape, parse_iso_datetime, truncate_chars, value_to_string,
};
use crate::collectors::{Collector, CollectorContext};
use crate::error::Result;
use crate::http::{header_map, RequestOptions};
use crate::models::{AtsType, EmploymentType, Job};

#[derive(Debug, Clone, Copy)]
pub struct RecruiteeCollector;

pub fn create() -> Box<dyn Collector> {
    Box::new(RecruiteeCollector)
}

const EMPLOYMENT_MAP: &[(&str, EmploymentType)] = &[
    ("permanent", EmploymentType::FullTime),
    ("fulltime", EmploymentType::FullTime),
    ("fulltime_permanent", EmploymentType::FullTime),
    ("full_time", EmploymentType::FullTime),
    ("permanent_fulltime", EmploymentType::FullTime),
    ("permanent_full_time", EmploymentType::FullTime),
    ("fixed_term", EmploymentType::Contract),
    ("temporary", EmploymentType::Temporary),
    ("contract", EmploymentType::Contract),
    ("freelance", EmploymentType::Contract),
    ("internship", EmploymentType::Intern),
    ("intern", EmploymentType::Intern),
    ("trainee", EmploymentType::Intern),
    ("apprentice", EmploymentType::Intern),
    ("part_time", EmploymentType::PartTime),
    ("parttime", EmploymentType::PartTime),
    ("parttime_permanent", EmploymentType::PartTime),
    ("permanent_parttime", EmploymentType::PartTime),
    ("permanent_part_time", EmploymentType::PartTime),
    ("casual", EmploymentType::Temporary),
    ("seasonal", EmploymentType::Temporary),
];

#[async_trait]
impl Collector for RecruiteeCollector {
    fn ats(&self) -> AtsType {
        AtsType::Recruitee
    }

    async fn fetch(&self, ctx: &CollectorContext) -> Result<Vec<Job>> {
        let url = resolve_api_url(&ctx.company.slug);
        let options = RequestOptions {
            headers: header_map(&[
                ("User-Agent", "Mozilla/5.0"),
                ("Accept", "application/json"),
            ]),
            max_retries: 1,
            ..Default::default()
        };
        let response = ctx.client.request(Method::GET, &url, options).await?;
        let payload: Value = response.json().await?;
        let mut jobs = Vec::new();
        if let Some(offers) = payload.get("offers").and_then(Value::as_array) {
            for offer in offers {
                if offer.is_object() {
                    jobs.push(parse_offer(ctx, offer));
                }
            }
        }
        Ok(jobs)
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

fn first_truthy<'a>(values: &[Option<&'a Value>]) -> Option<&'a Value> {
    for value in values.iter() {
        if let Some(candidate) = *value {
            if is_truthy(candidate) {
                return Some(candidate);
            }
        }
    }
    None
}

fn resolve_api_url(slug: &str) -> String {
    let trimmed = slug.trim().trim_end_matches('/');
    if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        if trimmed.ends_with("/api/offers") {
            trimmed.to_string()
        } else {
            format!("{trimmed}/api/offers")
        }
    } else {
        format!("https://{trimmed}.recruitee.com/api/offers")
    }
}

fn fallback_url(slug: &str, offer: &Value) -> String {
    let offer_slug = match offer.get("slug") {
        Some(value) if is_truthy(value) => value_to_string(Some(value)).unwrap_or_default(),
        _ => match offer.get("id") {
            Some(value) if value.is_null() => "None".to_string(),
            Some(value) => value_to_string(Some(value)).unwrap_or_default(),
            None => String::new(),
        },
    };
    let base = slug.trim().trim_end_matches('/');
    if base.starts_with("http://") || base.starts_with("https://") {
        format!("{base}/o/{offer_slug}")
    } else {
        format!("https://{base}.recruitee.com/o/{offer_slug}")
    }
}

fn format_location(offer: &Value) -> Option<String> {
    if let Some(Value::String(location)) = offer.get("location") {
        let trimmed = location.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
    let mut parts = Vec::new();
    for value in [
        offer.get("city"),
        offer.get("state_code"),
        offer.get("country_code"),
    ] {
        if let Some(value) = value {
            if is_truthy(value) {
                if let Some(text) = value_to_string(Some(value)) {
                    parts.push(text);
                }
            }
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join(", "))
    }
}

fn extract_country_iso(offer: &Value) -> Option<String> {
    if let Some(code) = offer
        .get("country_code")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|code| code.chars().count() == 2)
    {
        return Some(code.to_uppercase());
    }
    if let Some(location) = offer.get("location").and_then(Value::as_object) {
        let candidate = match location.get("country_code") {
            Some(value) if is_truthy(value) => Some(value),
            _ => location.get("countryCode").filter(|value| is_truthy(value)),
        };
        if let Some(code) = candidate
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|code| code.chars().count() == 2)
        {
            return Some(code.to_uppercase());
        }
    }
    None
}

fn map_employment_type(value: Option<&Value>) -> Option<&'static str> {
    let raw = value?.as_str()?;
    if raw.trim().is_empty() {
        return None;
    }
    let norm = raw.to_lowercase().replace('-', "_").trim().to_string();
    for &(key, mapped) in EMPLOYMENT_MAP {
        if key == norm.as_str() {
            return Some(mapped.as_str());
        }
    }
    for &(needle, mapped) in EMPLOYMENT_MAP {
        if norm.contains(needle) {
            return Some(mapped.as_str());
        }
    }
    None
}

fn to_float(value: Option<&Value>) -> Option<f64> {
    match value? {
        Value::Null => None,
        Value::String(text) => {
            if text.is_empty() {
                None
            } else {
                text.trim().parse::<f64>().ok()
            }
        }
        Value::Number(number) => number.as_f64(),
        Value::Bool(flag) => Some(if *flag { 1.0 } else { 0.0 }),
        _ => None,
    }
}

fn compose_description(offer: &Value) -> Option<String> {
    let tag_re = Regex::new(r"<[^>]+>").ok()?;
    let whitespace_re = Regex::new(r"\s+").ok()?;
    let mut parts = Vec::new();
    for key in ["description", "requirements"] {
        if let Some(value) = offer.get(key).and_then(Value::as_str) {
            if !value.trim().is_empty() {
                let without_tags = tag_re.replace_all(value, " ");
                let unescaped = html_unescape(&without_tags);
                let collapsed = whitespace_re.replace_all(&unescaped, " ");
                let cleaned = collapsed.trim();
                if !cleaned.is_empty() {
                    parts.push(cleaned.to_string());
                }
            }
        }
    }
    if parts.is_empty() {
        None
    } else {
        let joined = parts.join("\n\n");
        Some(truncate_chars(&joined, 25_000))
    }
}

fn parse_recruitee_iso(value: Option<&Value>) -> Option<String> {
    let raw = value?.as_str()?;
    if raw.trim().is_empty() {
        return None;
    }
    let cleaned = raw.trim();
    if let Some(parsed) = parse_iso_datetime(Some(cleaned)) {
        return Some(parsed);
    }
    for format in [
        "%Y-%m-%dT%H:%M:%S%.f",
        "%Y-%m-%d %H:%M:%S%.f",
        "%Y-%m-%dT%H:%M:%S",
        "%Y-%m-%d %H:%M:%S",
    ] {
        if let Ok(naive) = NaiveDateTime::parse_from_str(cleaned, format) {
            return Some(naive.and_utc().to_rfc3339_opts(SecondsFormat::Secs, false));
        }
    }
    if let Ok(date) = NaiveDate::parse_from_str(cleaned, "%Y-%m-%d") {
        return date
            .and_hms_opt(0, 0, 0)
            .map(|naive| naive.and_utc().to_rfc3339_opts(SecondsFormat::Secs, false));
    }
    let trimmed = Regex::new(r"\s+UTC\s*$")
        .ok()?
        .replace(cleaned, "")
        .to_string();
    for format in ["%Y-%m-%d %H:%M:%S", "%Y-%m-%d"] {
        if let Ok(naive) = NaiveDateTime::parse_from_str(&trimmed, format) {
            return Some(naive.and_utc().to_rfc3339_opts(SecondsFormat::Secs, false));
        }
    }
    if let Ok(date) = NaiveDate::parse_from_str(&trimmed, "%Y-%m-%d") {
        return date
            .and_hms_opt(0, 0, 0)
            .map(|naive| naive.and_utc().to_rfc3339_opts(SecondsFormat::Secs, false));
    }
    None
}

fn parse_offer(ctx: &CollectorContext, offer: &Value) -> Job {
    let location = format_location(offer);
    let country_iso = extract_country_iso(offer);
    let url = first_truthy(&[offer.get("careers_url"), offer.get("careers_apply_url")])
        .and_then(|value| value_to_string(Some(value)))
        .unwrap_or_else(|| fallback_url(&ctx.company.slug, offer));

    let is_remote = match offer.get("remote") {
        Some(Value::Bool(flag)) => Some(*flag),
        _ => None,
    };

    let salary_object = offer.get("salary").and_then(Value::as_object);
    let has_salary = salary_object
        .map(|salary| !salary.is_empty())
        .unwrap_or(false);
    let salary_min = if has_salary {
        to_float(salary_object.and_then(|salary| salary.get("min")))
    } else {
        None
    };
    let salary_max = if has_salary {
        to_float(salary_object.and_then(|salary| salary.get("max")))
    } else {
        None
    };
    let salary_currency = if has_salary {
        salary_object
            .and_then(|salary| salary.get("currency"))
            .and_then(|value| value_to_string(Some(value)))
    } else {
        None
    };

    let mut raw = Map::new();
    for key in [
        "category",
        "experience",
        "education",
        "tags",
        "industry",
        "function",
        "kind",
        "schedule",
    ] {
        if let Some(value) = offer.get(key) {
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

    let ats_id = if let Some(value) = first_truthy(&[offer.get("id")]) {
        value_to_string(Some(value)).unwrap_or_default()
    } else if let Some(value) = first_truthy(&[offer.get("slug")]) {
        value_to_string(Some(value)).unwrap_or_default()
    } else {
        String::new()
    };
    let title = first_truthy(&[offer.get("title"), offer.get("position")])
        .and_then(|value| value_to_string(Some(value)))
        .unwrap_or_else(|| "Untitled".to_string());
    let company = first_truthy(&[offer.get("company_name")])
        .and_then(|value| value_to_string(Some(value)))
        .unwrap_or_else(|| ctx.company.slug.clone());
    let employment_raw = first_truthy(&[
        offer.get("employment_type_code"),
        offer.get("employment_type"),
    ]);
    let employment_type = map_employment_type(employment_raw).map(str::to_string);
    let department = first_truthy(&[offer.get("department"), offer.get("department_name")])
        .and_then(|value| value_to_string(Some(value)));
    let description = compose_description(offer);
    let posted_at = parse_recruitee_iso(first_truthy(&[
        offer.get("created_at"),
        offer.get("published_at"),
    ]));

    let mut job = Job::new(url, title, company, AtsType::Recruitee, Some(ats_id));
    job.location = location;
    job.country_iso = country_iso;
    job.is_remote = is_remote;
    job.employment_type = employment_type;
    job.department = department;
    job.salary_min = salary_min;
    job.salary_max = salary_max;
    job.salary_currency = salary_currency;
    job.description = description;
    job.posted_at = posted_at;
    job.raw = raw_value;
    job
}
