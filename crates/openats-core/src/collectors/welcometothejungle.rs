use std::collections::HashSet;
use std::sync::OnceLock;

use async_trait::async_trait;
use regex::Regex;
use reqwest::Method;
use serde_json::{json, Map, Value};

use crate::collectors::helpers::{parse_iso_datetime, truncate_chars, value_to_string};
use crate::collectors::{Collector, CollectorContext};
use crate::error::{AppError, Result};
use crate::http::{header_map, HttpClient, RequestOptions};
use crate::models::{AtsType, EmploymentType, Job};

const APP_ID: &str = "CSEKHVMS53";
const API_KEY: &str = "4bd8f6215d0cc52b26430765769e65a0";
const PAGE_SIZE: i64 = 1000;

#[derive(Debug, Clone, Copy)]
pub struct WTTJCollector;

#[async_trait]
impl Collector for WTTJCollector {
    fn ats(&self) -> AtsType {
        AtsType::Welcometothejungle
    }

    async fn fetch(&self, ctx: &CollectorContext) -> Result<Vec<Job>> {
        let language = "en";
        let company_slug = ctx.company.slug.as_str();
        let index = format!("wttj_jobs_production_{language}");
        let base_url = format!("https://{APP_ID}-dsn.algolia.net/1/indexes/{index}/query");
        let sorted_url =
            format!("https://{APP_ID}-dsn.algolia.net/1/indexes/{index}_published_at_desc/query");
        let is_all = company_slug == "*" || company_slug == "all" || company_slug.is_empty();

        let mut all_jobs = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        if !is_all {
            for page in 0_i64..9 {
                let hits = query(&ctx.client, &base_url, company_slug, page, None).await?;
                if hits.is_empty() {
                    break;
                }
                for hit in &hits {
                    if let Some(object_id) = hit_object_id(hit) {
                        if seen.insert(object_id) {
                            all_jobs.push(parse_hit(hit, company_slug, language));
                        }
                    }
                }
                if hits.len() < PAGE_SIZE as usize {
                    break;
                }
            }
        } else {
            let mut cursor_ts: Option<i64> = None;
            let mut page_count = 0;
            let max_pages = 200;
            while page_count < max_pages {
                let hits = query(&ctx.client, &sorted_url, company_slug, 0, cursor_ts).await?;
                if hits.is_empty() {
                    break;
                }
                let mut new_count = 0;
                let mut oldest_ts = cursor_ts;
                for hit in &hits {
                    let Some(object_id) = hit_object_id(hit) else {
                        continue;
                    };
                    if !seen.insert(object_id) {
                        continue;
                    }
                    all_jobs.push(parse_hit(hit, company_slug, language));
                    new_count += 1;
                    if let Some(timestamp) =
                        hit.get("published_at_timestamp").and_then(Value::as_f64)
                    {
                        let is_older = oldest_ts
                            .map(|oldest| timestamp < oldest as f64)
                            .unwrap_or(true);
                        if is_older {
                            oldest_ts = Some(timestamp as i64);
                        }
                    }
                }
                if new_count == 0 || oldest_ts == cursor_ts {
                    break;
                }
                cursor_ts = oldest_ts;
                page_count += 1;
            }
        }
        Ok(all_jobs)
    }
}

pub fn create() -> Box<dyn Collector> {
    Box::new(WTTJCollector)
}

async fn query(
    client: &HttpClient,
    url: &str,
    company_slug: &str,
    page: i64,
    cursor_ts: Option<i64>,
) -> Result<Vec<Value>> {
    let is_all = company_slug == "*" || company_slug == "all" || company_slug.is_empty();
    let mut params = vec![format!("hitsPerPage={PAGE_SIZE}")];
    if !is_all {
        params.push(format!("filters=organization.slug%3A{company_slug}"));
    }
    if let Some(cursor) = cursor_ts {
        params.push(format!(
            "numericFilters=published_at_timestamp%3C%3D{cursor}"
        ));
    }
    params.push(format!("page={page}"));
    let request = json!({"params": params.join("&")});
    let options = RequestOptions {
        headers: algolia_headers(),
        json: Some(request),
        max_retries: 1,
        allow_not_found: true,
        ..Default::default()
    };
    let response = match client.request(Method::POST, url, options).await {
        Ok(response) => response,
        Err(AppError::Status(status)) => {
            return Err(AppError::collector(format!(
                "WTTJ Algolia returned {status}: "
            )));
        }
        Err(error) => {
            return Err(AppError::collector(format!(
                "WTTJ Algolia call failed: {error}"
            )));
        }
    };
    let status = response.status().as_u16();
    if status != 200 {
        let text = response.text().await.unwrap_or_default();
        let snippet: String = text.chars().take(120).collect();
        return Err(AppError::collector(format!(
            "WTTJ Algolia returned {status}: {snippet}"
        )));
    }
    let payload: Value = response
        .json()
        .await
        .map_err(|error| AppError::collector(format!("WTTJ Algolia call failed: {error}")))?;
    Ok(payload
        .get("hits")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default())
}

fn algolia_headers() -> reqwest::header::HeaderMap {
    header_map(&[
        ("x-algolia-application-id", APP_ID),
        ("x-algolia-api-key", API_KEY),
        ("content-type", "application/json"),
        ("origin", "https://www.welcometothejungle.com"),
        ("referer", "https://www.welcometothejungle.com/"),
        ("user-agent", "Mozilla/5.0"),
    ])
}

fn parse_hit(hit: &Value, company_slug: &str, language: &str) -> Job {
    let org_value = hit.get("organization").filter(|value| is_truthy(value));
    let (org_name, org_ref) = match org_value {
        Some(Value::Object(object)) => (
            object.get("name").and_then(|value| match value {
                Value::Null => None,
                _ => value_to_string(Some(value)),
            }),
            object.get("reference").and_then(|value| match value {
                Value::Null => None,
                _ => value_to_string(Some(value)),
            }),
        ),
        Some(value) => (value_to_string(Some(value)), Some(company_slug.to_string())),
        None => (None, None),
    };

    let mut location_parts = Vec::new();
    if let Some(office) = hit
        .get("offices")
        .and_then(Value::as_array)
        .and_then(|offices| offices.first())
        .filter(|value| value.is_object())
        .and_then(Value::as_object)
    {
        for key in ["city", "state", "country"] {
            if let Some(part) = office
                .get(key)
                .and_then(|value| value_to_string(Some(value)))
            {
                if !part.is_empty() {
                    location_parts.push(part);
                }
            }
        }
    }
    let location = if location_parts.is_empty() {
        None
    } else {
        Some(location_parts.join(", "))
    };

    let mut salary_min = to_float(hit.get("salary_minimum"));
    let salary_max = to_float(hit.get("salary_maximum"));
    if salary_min.is_none() {
        salary_min = to_float(hit.get("salary_yearly_minimum"));
    }

    let department = hit
        .get("sectors")
        .and_then(Value::as_array)
        .and_then(|sectors| sectors.first())
        .filter(|value| value.is_object())
        .and_then(Value::as_object)
        .and_then(|sector| sector.get("name"))
        .and_then(|value| match value {
            Value::Null => None,
            _ => value_to_string(Some(value)),
        });

    let ats_id = match hit.get("reference") {
        Some(value) if is_truthy(value) => value_to_string(Some(value)),
        _ => fallback_object_id(hit),
    };
    let slug = match hit.get("slug") {
        Some(value) if is_truthy(value) => {
            value_to_string(Some(value)).unwrap_or_else(|| "None".to_string())
        }
        _ => slug_object_id(hit),
    };
    let org_slug = org_value
        .and_then(Value::as_object)
        .and_then(|object| object.get("slug"))
        .filter(|value| is_truthy(value))
        .and_then(|value| value_to_string(Some(value)))
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| company_slug.to_string());
    let _ = org_ref;
    let url =
        format!("https://www.welcometothejungle.com/{language}/companies/{org_slug}/jobs/{slug}");

    let currency = hit.get("salary_currency").and_then(Value::as_str);
    let salary_summary = compose_salary_summary(salary_min, salary_max, currency);
    let period_key = hit
        .get("salary_period")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .unwrap_or("yearly");
    let salary_period = match period_key {
        "yearly" => "YEAR",
        "monthly" => "MONTH",
        "weekly" => "WEEK",
        "daily" => "DAY",
        "hourly" => "HOUR",
        _ => "YEAR",
    };
    let employment_type = match hit
        .get("contract_type")
        .and_then(Value::as_str)
        .unwrap_or("")
    {
        "full_time" => Some(EmploymentType::FullTime.as_str().to_string()),
        "part_time" => Some(EmploymentType::PartTime.as_str().to_string()),
        "freelance" => Some(EmploymentType::Contract.as_str().to_string()),
        "temporary" => Some(EmploymentType::Temporary.as_str().to_string()),
        "internship" | "apprenticeship" => Some(EmploymentType::Intern.as_str().to_string()),
        "vie" => Some(EmploymentType::Temporary.as_str().to_string()),
        _ => None,
    };

    let mut raw = Map::new();
    let raw_keys = [
        "contract_type",
        "remote",
        "education_level",
        "languages",
        "profession",
        "sector",
        "tags",
        "office_distribution",
        "telework",
    ];
    for key in raw_keys {
        if let Some(value) = hit.get(key) {
            if is_truthy(value) {
                raw.insert(key.to_string(), value.clone());
            }
        }
    }

    let title = hit
        .get("name")
        .filter(|value| is_truthy(value))
        .and_then(|value| value_to_string(Some(value)))
        .unwrap_or_else(|| "Untitled".to_string());
    let company = org_name
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| company_slug.to_string());
    let requisition_id = hit
        .get("reference")
        .and_then(Value::as_str)
        .map(str::to_string);

    let mut job = Job::new(url, title, company, AtsType::Welcometothejungle, ats_id);
    let geoloc = hit
        .get("_geoloc")
        .and_then(|value| {
            value
                .as_array()
                .and_then(|items| items.first())
                .or(Some(value))
        })
        .and_then(Value::as_object);
    let lat = geoloc
        .and_then(|value| value.get("lat"))
        .and_then(number_value);
    let lon = geoloc
        .and_then(|value| value.get("lng"))
        .and_then(number_value);
    let workplace_type = hit.get("remote").and_then(Value::as_str).map(|value| {
        match value.trim().to_lowercase().as_str() {
            "full" | "fulltime" | "full_remote" => "remote".to_string(),
            "partial" | "punctual" | "occasional" | "punctually" => "hybrid".to_string(),
            "no" | "none" => "on-site".to_string(),
            other => other.to_string(),
        }
    });
    let experience = hit
        .get("experience_level_minimum")
        .and_then(|value| match value {
            Value::Number(number) => Some(number.to_string()),
            Value::String(text) => Some(text.trim().to_string()),
            _ => None,
        });
    let commitment = hit
        .get("contract_type")
        .and_then(Value::as_str)
        .map(str::to_string);
    job.location = location;
    job.language = Some(language.to_string());
    job.lat = lat;
    job.lon = lon;
    job.is_remote = remote_to_bool(hit.get("remote"));
    job.salary_currency = currency.map(str::to_string);
    job.salary_period = Some(salary_period.to_string());
    job.salary_min = salary_min;
    job.salary_max = salary_max;
    job.salary_summary = salary_summary;
    job.employment_type = employment_type;
    job.department = department;
    job.requisition_id = requisition_id;
    job.workplace_type = workplace_type;
    job.experience = experience;
    job.commitment = commitment;
    job.description = compose_description(hit);
    job.posted_at = parse_iso_wttj(hit.get("published_at"));
    if !raw.is_empty() {
        job.raw = Some(Value::Object(raw));
    }
    job
}

fn hit_object_id(hit: &Value) -> Option<String> {
    match hit.get("objectID") {
        None | Some(Value::Null) => None,
        Some(value) => value_to_string(Some(value)),
    }
}

fn fallback_object_id(hit: &Value) -> Option<String> {
    match hit.get("objectID") {
        None => Some(String::new()),
        Some(Value::Null) => None,
        Some(value) => value_to_string(Some(value)),
    }
}

fn slug_object_id(hit: &Value) -> String {
    match hit.get("objectID") {
        None => String::new(),
        Some(Value::Null) => "None".to_string(),
        Some(value) => value_to_string(Some(value)).unwrap_or_else(|| "None".to_string()),
    }
}

fn number_value(value: &Value) -> Option<f64> {
    match value {
        Value::Number(number) => number.as_f64(),
        Value::String(text) => text.trim().parse().ok(),
        _ => None,
    }
}

fn remote_to_bool(value: Option<&Value>) -> Option<bool> {
    let value = value?.as_str()?;
    let normalized = value.trim().to_lowercase();
    match normalized.as_str() {
        "full" | "fulltime" | "full_remote" => Some(true),
        "no" | "none" | "" => Some(false),
        _ => None,
    }
}

fn compose_salary_summary(
    min_v: Option<f64>,
    max_v: Option<f64>,
    currency: Option<&str>,
) -> Option<String> {
    if min_v.is_none() && max_v.is_none() {
        return None;
    }
    let currency = currency.unwrap_or("");
    let value = match (min_v, max_v) {
        (Some(minimum), Some(maximum)) => {
            let core = format!(
                "{} - {}",
                format_int_commas(minimum as i64),
                format_int_commas(maximum as i64)
            );
            if currency.is_empty() {
                core
            } else {
                format!("{currency} {core}")
            }
        }
        (Some(minimum), None) => {
            let core = format!("{}+", format_int_commas(minimum as i64));
            if currency.is_empty() {
                core
            } else {
                format!("{currency} {core}")
            }
        }
        (None, Some(maximum)) => {
            if maximum == 0.0 {
                return None;
            }
            let core = format!("up to {}", format_int_commas(maximum as i64));
            if currency.is_empty() {
                core
            } else {
                format!("{currency} {core}")
            }
        }
        (None, None) => return None,
    };
    let trimmed = value.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn format_int_commas(value: i64) -> String {
    let negative = value < 0;
    let digits = value.unsigned_abs().to_string();
    let mut out = String::new();
    for (index, character) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index) % 3 == 0 {
            out.push(',');
        }
        out.push(character);
    }
    if negative {
        format!("-{out}")
    } else {
        out
    }
}

fn compose_description(hit: &Value) -> Option<String> {
    let mut parts = Vec::new();
    if let Some(Value::String(summary)) = hit.get("summary") {
        if !summary.is_empty() {
            parts.push(summary.clone());
        }
    }
    if let Some(Value::Array(missions)) = hit.get("key_missions") {
        if !missions.is_empty() {
            let joined = missions
                .iter()
                .filter_map(Value::as_str)
                .map(|mission| format!("- {mission}"))
                .collect::<Vec<_>>()
                .join("\n");
            parts.push(joined);
        }
    }
    if let Some(Value::String(profile)) = hit.get("profile") {
        if !profile.is_empty() {
            parts.push(profile.clone());
        }
    }
    let full = parts.join("\n\n");
    let trimmed = full.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(truncate_chars(trimmed, 25_000))
    }
}

fn parse_iso_wttj(value: Option<&Value>) -> Option<String> {
    let text = value?.as_str()?;
    if text.trim().is_empty() {
        return None;
    }
    if let Some(parsed) = parse_iso_datetime(Some(text)) {
        return Some(parsed);
    }
    let normalized = text.replace('Z', "+00:00");
    for format in [
        "%Y-%m-%dT%H:%M:%S",
        "%Y-%m-%dT%H:%M:%S%.f",
        "%Y-%m-%d %H:%M:%S",
        "%Y-%m-%d %H:%M:%S%.f",
    ] {
        if let Ok(naive) = chrono::NaiveDateTime::parse_from_str(&normalized, format) {
            let timestamp =
                chrono::DateTime::<chrono::Utc>::from_naive_utc_and_offset(naive, chrono::Utc);
            return Some(timestamp.to_rfc3339_opts(chrono::SecondsFormat::Secs, false));
        }
    }
    static DATE_RE: OnceLock<Regex> = OnceLock::new();
    let date_re = DATE_RE.get_or_init(|| Regex::new(r"^(\d{4}-\d{2}-\d{2})").unwrap());
    if let Some(captures) = date_re.captures(text) {
        if let Some(date) = captures.get(1) {
            if let Ok(naive_date) = chrono::NaiveDate::parse_from_str(date.as_str(), "%Y-%m-%d") {
                let naive = naive_date.and_hms_opt(0, 0, 0)?;
                let timestamp =
                    chrono::DateTime::<chrono::Utc>::from_naive_utc_and_offset(naive, chrono::Utc);
                return Some(timestamp.to_rfc3339_opts(chrono::SecondsFormat::Secs, false));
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
