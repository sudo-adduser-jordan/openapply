use std::collections::HashSet;

use async_trait::async_trait;
use reqwest::Method;
use serde_json::{Map, Value};

use crate::collectors::helpers::{
    html_unescape, parse_iso_datetime, truncate_chars, value_to_string,
};
use crate::collectors::{Collector, CollectorContext};
use crate::error::{AppError, Result};
use crate::http::{header_map, HttpClient, RequestOptions};
use crate::models::{AtsType, EmploymentType, Job, SalaryPeriod};

const API_URL: &str = "https://data.usajobs.gov/api/Search";
const PAGE_SIZE: usize = 500;
const MAX_RETRIES: u32 = 3;
const RETRY_BASE_DELAY: f64 = 1.5;
const ENV_API_KEY: &str = "USAJOBS_API_KEY";
const ENV_USER_AGENT: &str = "USAJOBS_USER_AGENT";
const DEFAULT_USER_AGENT: &str = "stapply-ai (open-source jobs dataset)";

#[derive(Debug, Clone, Copy)]
pub struct USAJobsCollector;

#[async_trait]
impl Collector for USAJobsCollector {
    fn ats(&self) -> AtsType {
        AtsType::Usajobs
    }

    async fn fetch(&self, ctx: &CollectorContext) -> Result<Vec<Job>> {
        let api_key = std::env::var(ENV_API_KEY)
            .unwrap_or_default()
            .trim()
            .to_string();
        if api_key.is_empty() {
            return Err(AppError::collector(format!(
                "{ENV_API_KEY} env var is required. Register at https://developer.usajobs.gov to get a free key."
            )));
        }
        let user_agent =
            std::env::var(ENV_USER_AGENT).unwrap_or_else(|_| DEFAULT_USER_AGENT.to_string());

        let mut seen: HashSet<String> = HashSet::new();
        let mut jobs = Vec::new();
        let mut page: i64 = 1;
        loop {
            let payload = fetch_page(&ctx.client, &api_key, &user_agent, page).await?;
            let result = match payload.get("SearchResult").and_then(Value::as_object) {
                Some(result) => result,
                None => break,
            };
            let items = match result.get("SearchResultItems").and_then(Value::as_array) {
                Some(items) if !items.is_empty() => items,
                _ => break,
            };
            for item in items {
                if let Some(job) = parse_item(item) {
                    if let Some(ats_id) = job.ats_id.clone() {
                        if seen.insert(ats_id) {
                            jobs.push(job);
                        }
                    }
                }
            }
            let page_total = result
                .get("UserArea")
                .and_then(Value::as_object)
                .and_then(|user_area| user_area.get("NumberOfPages"))
                .and_then(|value| value_to_i64(Some(value)))
                .unwrap_or(0);
            if page_total != 0 && page >= page_total {
                break;
            }
            if items.len() < PAGE_SIZE {
                break;
            }
            page += 1;
        }
        Ok(jobs)
    }
}

pub fn create() -> Box<dyn Collector> {
    Box::new(USAJobsCollector)
}

async fn fetch_page(
    client: &HttpClient,
    api_key: &str,
    user_agent: &str,
    page: i64,
) -> Result<Value> {
    let options = RequestOptions {
        headers: header_map(&[
            ("Host", "data.usajobs.gov"),
            ("User-Agent", user_agent),
            ("Authorization-Key", api_key),
            ("Accept", "application/json"),
        ]),
        params: vec![
            ("ResultsPerPage".to_string(), PAGE_SIZE.to_string()),
            ("Page".to_string(), page.to_string()),
        ],
        max_retries: MAX_RETRIES,
        retry_base_delay: RETRY_BASE_DELAY,
        retryable_statuses: vec![429],
        ..Default::default()
    };
    let response = match client.request(Method::GET, API_URL, options).await {
        Ok(response) => response,
        Err(AppError::Status(401)) => {
            return Err(AppError::collector(format!(
                "USAJOBS rejected the API key (401). Check {ENV_API_KEY}."
            )));
        }
        Err(error) => {
            return Err(AppError::collector(format!(
                "USAJOBS fetch failed at page={page}: {error}"
            )));
        }
    };
    response.json::<Value>().await.map_err(|error| {
        AppError::collector(format!(
            "USAJOBS returned malformed JSON at page={page}: {error}"
        ))
    })
}

fn parse_item(item: &Value) -> Option<Job> {
    let item_object = item.as_object()?;
    let descriptor = item_object.get("MatchedObjectDescriptor")?.as_object()?;

    let ats_id = truthy_scalar(descriptor.get("PositionID"))
        .unwrap_or_default()
        .trim()
        .to_string();
    let title = truthy_scalar(descriptor.get("PositionTitle"))
        .unwrap_or_default()
        .trim()
        .to_string();
    let mut url_value = first_truthy(&[descriptor.get("PositionURI"), descriptor.get("ApplyURI")]);
    if let Some(Value::Array(items)) = url_value {
        url_value = items.first();
    }
    let url = url_value.and_then(|value| value_to_string(Some(value)));
    let url = match url {
        Some(url) if !url.is_empty() => url,
        _ => return None,
    };
    if ats_id.is_empty() || title.is_empty() {
        return None;
    }

    let org = first_truthy(&[
        descriptor.get("OrganizationName"),
        descriptor.get("DepartmentName"),
    ])
    .and_then(|value| value_to_string(Some(value)))
    .unwrap_or_else(|| "USAJOBS".to_string());

    let mut location = None;
    if let Some(Value::Array(locations)) = descriptor.get("PositionLocation") {
        if !locations.is_empty() {
            let names: Vec<String> = locations
                .iter()
                .filter_map(Value::as_object)
                .filter_map(|location| location.get("LocationName"))
                .filter(|value| is_truthy(value))
                .map(|value| {
                    value_to_string(Some(value))
                        .unwrap_or_default()
                        .trim()
                        .to_string()
                })
                .collect();
            if !names.is_empty() {
                let mut joined = names.iter().take(3).cloned().collect::<Vec<_>>().join("; ");
                if names.len() > 3 {
                    joined.push_str(&format!(" (+{} more)", names.len() - 3));
                }
                location = Some(joined);
            }
        }
    }

    let emp_name = descriptor
        .get("PositionSchedule")
        .and_then(Value::as_array)
        .and_then(|schedules| schedules.first())
        .and_then(Value::as_object)
        .and_then(|schedule| schedule.get("Name"))
        .and_then(|value| value_to_string(Some(value)))
        .unwrap_or_default();
    let employment_type = match emp_name.to_lowercase().as_str() {
        "full-time" | "full time" => Some(EmploymentType::FullTime.as_str().to_string()),
        "part-time" | "part time" => Some(EmploymentType::PartTime.as_str().to_string()),
        "intermittent" | "temporary" => Some(EmploymentType::Temporary.as_str().to_string()),
        "internships" => Some(EmploymentType::Intern.as_str().to_string()),
        _ => None,
    };

    let mut salary_min = None;
    let mut salary_max = None;
    let mut salary_period = None;
    if let Some(rem) = descriptor
        .get("PositionRemuneration")
        .and_then(Value::as_array)
        .and_then(|items| items.first())
        .and_then(Value::as_object)
    {
        salary_min = to_float(rem.get("MinimumRange"));
        salary_max = to_float(rem.get("MaximumRange"));
        let interval = rem
            .get("RateIntervalCode")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_lowercase();
        salary_period = match interval.as_str() {
            "per year" => Some(SalaryPeriod::Year.as_str().to_string()),
            "per hour" => Some(SalaryPeriod::Hour.as_str().to_string()),
            "per month" => Some(SalaryPeriod::Month.as_str().to_string()),
            "per week" => Some(SalaryPeriod::Week.as_str().to_string()),
            "per day" => Some(SalaryPeriod::Day.as_str().to_string()),
            _ => None,
        };
    }
    let has_salary = salary_min.map(|value| value != 0.0).unwrap_or(false)
        || salary_max.map(|value| value != 0.0).unwrap_or(false);
    let salary_currency = if has_salary {
        Some("USD".to_string())
    } else {
        None
    };
    let salary_period = if has_salary { salary_period } else { None };

    let description_html = descriptor
        .get("UserArea")
        .and_then(Value::as_object)
        .and_then(|user_area| user_area.get("Details"))
        .and_then(Value::as_object)
        .and_then(|details| details.get("JobSummary"));
    let description = html_unescape_for_desc(description_html);

    let mut raw = Map::new();
    let raw_keys = [
        "DepartmentName",
        "JobCategory",
        "JobGrade",
        "QualificationSummary",
        "PositionFormattedDescription",
        "WhoMayApply",
        "SecurityClearanceRequired",
    ];
    for key in raw_keys {
        if let Some(value) = descriptor.get(key) {
            if is_truthy(value) {
                raw.insert(key.to_string(), value.clone());
            }
        }
    }

    let mut job = Job::new(url, title, org, AtsType::Usajobs, Some(ats_id.clone()));
    job.location = location;
    job.employment_type = employment_type;
    job.requisition_id = Some(ats_id);
    job.description = description;
    job.salary_min = salary_min;
    job.salary_max = salary_max;
    job.salary_currency = salary_currency;
    job.salary_period = salary_period;
    job.posted_at = parse_iso_datetime(
        descriptor
            .get("PublicationStartDate")
            .and_then(Value::as_str),
    );
    if !raw.is_empty() {
        job.raw = Some(Value::Object(raw));
    }
    Some(job)
}

fn html_unescape_for_desc(value: Option<&Value>) -> Option<String> {
    let text = value?.as_str()?;
    let unescaped = html_unescape(text);
    let trimmed = unescaped.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(truncate_chars(trimmed, 25_000))
    }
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
