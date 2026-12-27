use std::collections::BTreeMap;

use async_trait::async_trait;
use serde_json::{Map, Value};

use crate::collectors::helpers::{parse_iso_datetime, strip_html, truncate_chars};
use crate::collectors::{Collector, CollectorContext};
use crate::error::{AppError, Result};
use crate::http::{header_map, RequestOptions};
use crate::models::{AtsType, EmploymentType, Job};

const API_URL: &str = "https://jobs.uber.com/api/jobs/search/";
const JOBS_ORIGIN: &str = "https://jobs.uber.com";
const PAGE_SIZE: i64 = 1000;
const MAX_RETRIES: u32 = 3;
const RETRY_BASE_DELAY: f64 = 1.5;

const EMPLOYMENT_PATTERNS: &[(&str, EmploymentType)] = &[
    ("intern", EmploymentType::Intern),
    ("trainee", EmploymentType::Intern),
    ("contract", EmploymentType::Contract),
    ("fixed-term", EmploymentType::Contract),
    ("fixed term", EmploymentType::Contract),
    ("temporary", EmploymentType::Temporary),
    ("casual", EmploymentType::Temporary),
    ("part-time", EmploymentType::PartTime),
    ("part time", EmploymentType::PartTime),
    ("parttime", EmploymentType::PartTime),
    ("full-time", EmploymentType::FullTime),
    ("full time", EmploymentType::FullTime),
    ("fulltime", EmploymentType::FullTime),
    ("regular", EmploymentType::FullTime),
    ("permanent", EmploymentType::FullTime),
];

#[derive(Debug, Clone, Copy)]
pub struct UberCollector;

#[async_trait]
impl Collector for UberCollector {
    fn ats(&self) -> AtsType {
        AtsType::Uber
    }

    async fn fetch(&self, ctx: &CollectorContext) -> Result<Vec<Job>> {
        let first = fetch_page(&ctx.client, 1).await?;
        let total = positive_int(first.get("totalJobs"), "totalJobs")?;
        let total_pages = positive_int(first.get("totalPages"), "totalPages")?;
        let first_items = first
            .get("jobs")
            .and_then(Value::as_array)
            .cloned()
            .ok_or_else(|| AppError::collector("Uber careers returned an invalid jobs payload"))?;
        if first_items.is_empty() {
            return Err(AppError::collector("Uber careers page 1 returned no jobs"));
        }
        let mut items = first_items;
        for page in 2..=total_pages {
            let payload = fetch_page(&ctx.client, page).await?;
            let page_total = positive_int(payload.get("totalJobs"), "totalJobs")?;
            if page_total != total {
                return Err(AppError::collector(format!(
                    "Uber careers total changed during pagination: {total} -> {page_total}"
                )));
            }
            let page_items = payload
                .get("jobs")
                .and_then(Value::as_array)
                .ok_or_else(|| {
                    AppError::collector("Uber careers returned an invalid jobs payload")
                })?;
            if page_items.is_empty() {
                return Err(AppError::collector(format!(
                    "Uber careers page {page} returned no jobs"
                )));
            }
            items.extend(page_items.iter().cloned());
        }

        let mut jobs_by_id: BTreeMap<String, Job> = BTreeMap::new();
        for item in &items {
            let job = parse_job(item)?;
            let job_id = job.ats_id.clone().unwrap_or_default();
            if job_id.is_empty() {
                return Err(AppError::collector(
                    "Uber careers parsed a job without an ID",
                ));
            }
            if jobs_by_id.contains_key(&job_id) {
                return Err(AppError::collector(format!(
                    "Uber careers returned duplicate job ID {job_id}"
                )));
            }
            jobs_by_id.insert(job_id, job);
        }
        if jobs_by_id.len() as i64 != total {
            return Err(AppError::collector(format!(
                "Uber careers advertised {total} jobs but returned {} unique IDs",
                jobs_by_id.len()
            )));
        }
        Ok(jobs_by_id.into_values().collect())
    }
}

pub fn create() -> Box<dyn Collector> {
    Box::new(UberCollector)
}

async fn fetch_page(client: &crate::http::HttpClient, page: i64) -> Result<Value> {
    let options = RequestOptions {
        headers: header_map(&[
            (
                "User-Agent",
                "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/143.0.0.0 Safari/537.36",
            ),
            ("Accept", "application/json"),
            ("Referer", "https://jobs.uber.com/en/jobs/"),
        ]),
        params: vec![
            ("page".to_string(), page.to_string()),
            ("pagesize".to_string(), PAGE_SIZE.to_string()),
        ],
        max_retries: MAX_RETRIES,
        retry_base_delay: RETRY_BASE_DELAY,
        retryable_statuses: vec![429],
        ..Default::default()
    };
    let response = client
        .request(reqwest::Method::GET, API_URL, options)
        .await
        .map_err(|error| {
            AppError::collector(format!("Uber fetch failed at page={page}: {error}"))
        })?;
    let payload: Value = response.json().await.map_err(|error| {
        AppError::collector(format!("Uber fetch failed at page={page}: {error}"))
    })?;
    if !payload.is_object() || !payload.get("jobs").is_some_and(Value::is_array) {
        return Err(AppError::collector(
            "Uber careers returned an invalid jobs payload",
        ));
    }
    Ok(payload)
}

fn parse_job(item: &Value) -> Result<Job> {
    let object = item
        .as_object()
        .ok_or_else(|| AppError::collector("Uber careers returned a non-object job"))?;
    let job_id = text_value(object.get("Id")).unwrap_or_default();
    let title = text_value(object.get("Title")).unwrap_or_default();
    if job_id.is_empty() || title.is_empty() {
        return Err(AppError::collector(
            "Uber careers returned a job without an ID or title",
        ));
    }

    let location_items = object
        .get("Locations")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_object)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let mut labels: Vec<String> = Vec::new();
    for location in &location_items {
        if let Some(label) = location_text(location) {
            if !labels.contains(&label) {
                labels.push(label);
            }
        }
    }
    let location = if labels.is_empty() {
        None
    } else {
        Some(labels.join("; "))
    };
    let country_iso = location_items
        .first()
        .and_then(|location| text_value(location.get("CountryCode")))
        .filter(|code| code.len() == 2)
        .map(|code| code.to_uppercase());
    let coordinates = location_items
        .first()
        .and_then(|location| location.get("LocationPoint"))
        .and_then(Value::as_object)
        .and_then(|point| point.get("coordinates"))
        .and_then(Value::as_array);
    let lon = coordinates
        .and_then(|values| values.first())
        .and_then(number_value);
    let lat = coordinates
        .and_then(|values| values.get(1))
        .and_then(number_value);

    let teams = object
        .get("Teams")
        .and_then(Value::as_array)
        .map(|values| {
            values
                .iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let contract_type = text_value(object.get("ContractType"));
    let work_pattern = text_value(object.get("WorkPattern"));
    let mut commitment_parts: Vec<String> = Vec::new();
    for part in [contract_type, work_pattern].into_iter().flatten() {
        if !commitment_parts.contains(&part) {
            commitment_parts.push(part);
        }
    }
    let commitment = if commitment_parts.is_empty() {
        None
    } else {
        Some(commitment_parts.join(" / "))
    };
    let employment_type = commitment.as_deref().and_then(map_employment_type);
    let is_remote = object.get("Remote").and_then(Value::as_bool);

    let salary = object.get("Salary").and_then(Value::as_object);
    let salary_currency = salary
        .and_then(|value| text_value(value.get("Currency")))
        .filter(|currency| currency.len() == 3)
        .map(|currency| currency.to_uppercase());
    let salary_period = salary
        .and_then(|value| text_value(value.get("Period")))
        .and_then(|period| salary_period(&period));
    let salary_summary = salary.and_then(|value| text_value(value.get("Description")));
    let salary_min = salary
        .and_then(|value| value.get("MinValue"))
        .and_then(number_value);
    let salary_max = salary
        .and_then(|value| value.get("MaxValue"))
        .and_then(number_value);

    let url = job_url(object.get("Urls"), &job_id);
    let description = object
        .get("Description")
        .and_then(Value::as_str)
        .map(strip_html)
        .map(|text| truncate_chars(text.trim(), 25_000))
        .filter(|text| !text.is_empty());
    let posted_at = parse_iso_datetime(object.get("DisplayDate").and_then(Value::as_str));

    let mut raw = Map::new();
    for key in [
        "AdditionalText",
        "ContractType",
        "ExperienceLevel",
        "Locations",
        "Remote",
        "Salary",
        "Summary",
        "Teams",
        "WorkPattern",
    ] {
        if let Some(value) = object.get(key) {
            if !matches!(value, Value::Null) && !is_empty_json(value) {
                raw.insert(key.to_string(), value.clone());
            }
        }
    }

    let mut job = Job::new(url, title, "Uber", AtsType::Uber, Some(job_id.clone()));
    job.location = location;
    job.country_iso = country_iso;
    job.lat = lat;
    job.lon = lon;
    job.is_remote = is_remote;
    job.commitment = commitment.clone();
    job.team = if teams.is_empty() {
        None
    } else {
        Some(teams.join(", "))
    };
    job.apply_url = object
        .get("Urls")
        .and_then(Value::as_array)
        .and_then(|urls| {
            urls.iter().find_map(|entry| {
                let object = entry.as_object()?;
                object
                    .get("ApplyUrl")
                    .or_else(|| object.get("Url"))
                    .and_then(Value::as_str)
                    .filter(|value| value.starts_with("http"))
                    .map(str::to_string)
            })
        });
    job.salary_currency = salary_currency;
    job.salary_period = salary_period;
    job.salary_summary = salary_summary;
    job.salary_min = salary_min;
    job.salary_max = salary_max;
    job.employment_type = employment_type.map(|value| value.as_str().to_string());
    job.department = text_value(object.get("AdditionalText"));
    job.requisition_id = text_value(object.get("Reference")).or(Some(job_id));
    job.description = description;
    job.posted_at = posted_at;
    if !teams.is_empty() {
        raw.insert(
            "team_names".to_string(),
            Value::Array(
                teams
                    .iter()
                    .map(|value| Value::String((*value).to_string()))
                    .collect(),
            ),
        );
    }
    job.raw = if raw.is_empty() {
        None
    } else {
        Some(Value::Object(raw))
    };
    Ok(job)
}

fn positive_int(value: Option<&Value>, field: &str) -> Result<i64> {
    let parsed = match value {
        Some(Value::Number(number)) => number
            .as_i64()
            .or_else(|| number.as_f64().map(|v| v as i64)),
        Some(Value::String(text)) => text.trim().parse::<i64>().ok(),
        _ => None,
    }
    .ok_or_else(|| AppError::collector(format!("Uber careers returned invalid {field}")))?;
    if parsed <= 0 {
        return Err(AppError::collector(format!(
            "Uber careers returned invalid {field}"
        )));
    }
    Ok(parsed)
}

fn text_value(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_string)
}

fn number_value(value: &Value) -> Option<f64> {
    match value {
        Value::Number(number) => number.as_f64(),
        Value::String(text) => text.trim().parse::<f64>().ok(),
        _ => None,
    }
}

fn location_text(location: &Map<String, Value>) -> Option<String> {
    if let Some(address) = text_value(location.get("Address")) {
        return Some(address);
    }
    let mut parts: Vec<String> = Vec::new();
    for key in ["City", "Region", "Country"] {
        if let Some(part) = text_value(location.get(key)) {
            if !parts.contains(&part) {
                parts.push(part);
            }
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join(", "))
    }
}

fn job_url(urls: Option<&Value>, job_id: &str) -> String {
    let candidates = urls.and_then(Value::as_array);
    if let Some(candidates) = candidates {
        let objects: Vec<&Map<String, Value>> =
            candidates.iter().filter_map(Value::as_object).collect();
        let selected = objects
            .iter()
            .find(|value| value.get("IsDefault") == Some(&Value::Bool(true)))
            .copied()
            .or_else(|| objects.first().copied());
        if let Some(path) = selected.and_then(|value| text_value(value.get("Url"))) {
            if let Ok(base) = url::Url::parse(JOBS_ORIGIN) {
                if let Ok(joined) = base.join(&path) {
                    return joined.to_string();
                }
            }
        }
    }
    format!("{JOBS_ORIGIN}/en/jobs/{job_id}/")
}

fn map_employment_type(commitment: &str) -> Option<EmploymentType> {
    let normalized = commitment.trim().to_lowercase();
    EMPLOYMENT_PATTERNS
        .iter()
        .find(|(needle, _)| normalized.contains(needle))
        .map(|(_, mapped)| *mapped)
}

fn salary_period(value: &str) -> Option<String> {
    match value.trim().to_lowercase().as_str() {
        "hour" | "hourly" => Some("HOUR".to_string()),
        "day" | "daily" => Some("DAY".to_string()),
        "week" | "weekly" => Some("WEEK".to_string()),
        "month" | "monthly" => Some("MONTH".to_string()),
        "year" | "yearly" | "annual" | "annually" => Some("YEAR".to_string()),
        _ => None,
    }
}

fn is_empty_json(value: &Value) -> bool {
    match value {
        Value::String(text) => text.is_empty(),
        Value::Array(items) => items.is_empty(),
        Value::Object(map) => map.is_empty(),
        _ => false,
    }
}
