use async_trait::async_trait;
use reqwest::Method;
use serde_json::{Map, Value};

use crate::collectors::helpers::{parse_iso_datetime, strip_html, truncate_chars, value_to_string};
use crate::collectors::{Collector, CollectorContext};
use crate::error::{AppError, Result};
use crate::http::{header_map, RequestOptions};
use crate::models::{AtsType, EmploymentType, Job};

#[derive(Debug, Clone, Copy)]
pub struct JobScoreCollector;

pub fn create() -> Box<dyn Collector> {
    Box::new(JobScoreCollector)
}

#[async_trait]
impl Collector for JobScoreCollector {
    fn ats(&self) -> AtsType {
        AtsType::Jobscore
    }

    async fn fetch(&self, ctx: &CollectorContext) -> Result<Vec<Job>> {
        let slug = company_slug(ctx);
        if slug.is_empty() {
            return Err(AppError::collector("JobScore slug is empty"));
        }
        let url = format!("https://careers.jobscore.com/jobs/{slug}/feed.json");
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
                    max_retries: 3,
                    retry_base_delay: 1.5,
                    retryable_statuses: vec![429],
                    allow_not_found: true,
                    ..Default::default()
                },
            )
            .await
            .map_err(|error| match error {
                AppError::CompanyNotFound(_) => {
                    AppError::not_found(format!("JobScore board {slug} was not found"))
                }
                other => AppError::collector(format!("JobScore ({slug}) fetch failed: {other}")),
            })?;
        if response.status().as_u16() != 200 {
            return Err(AppError::not_found(format!(
                "JobScore board {slug} was not found"
            )));
        }
        let payload: Value = response.json().await.map_err(|error| {
            AppError::collector(format!("JobScore ({slug}) returned invalid JSON: {error}"))
        })?;
        let Some(object) = payload.as_object() else {
            return Err(AppError::collector(format!(
                "JobScore ({slug}) returned an unexpected feed payload"
            )));
        };
        let feed_company = object
            .get("company_name")
            .and_then(Value::as_str)
            .map(|value| value.split_whitespace().collect::<Vec<_>>().join(" "))
            .filter(|value| !value.is_empty());
        let feed_website = object
            .get("company_url")
            .and_then(Value::as_str)
            .filter(|value| value.starts_with("http://") || value.starts_with("https://"))
            .map(str::to_string);
        let jobs = object
            .get("jobs")
            .and_then(Value::as_array)
            .ok_or_else(|| {
                AppError::collector(format!(
                    "JobScore ({slug}) returned an unexpected feed payload"
                ))
            })?;
        let company_name = if ctx.company.name.trim().is_empty() {
            feed_company.clone().unwrap_or_else(|| slug.clone())
        } else {
            ctx.company.name.trim().to_string()
        };
        let mut seen = std::collections::HashSet::new();
        let mut out = Vec::new();
        for item in jobs {
            let Some(item) = item.as_object() else {
                continue;
            };
            if let Some(job) = parse_job(
                item,
                &slug,
                &company_name,
                feed_website.as_deref(),
                ctx.include_descriptions,
            ) {
                if let Some(id) = job.ats_id.clone() {
                    if seen.insert(id) {
                        out.push(job);
                    }
                }
            }
        }
        Ok(out)
    }
}

fn company_slug(ctx: &CollectorContext) -> String {
    let raw = if !ctx.company.slug.trim().is_empty() {
        ctx.company.slug.trim()
    } else {
        ctx.company.url.as_deref().unwrap_or("").trim()
    };
    if raw.contains("://") || raw.contains("careers.jobscore.com") {
        let candidate = if raw.contains("://") {
            raw.to_string()
        } else {
            format!("https://{raw}")
        };
        if let Ok(url) = url::Url::parse(&candidate) {
            let segments: Vec<&str> = url
                .path()
                .split('/')
                .filter(|segment| !segment.is_empty())
                .collect();
            if segments.len() >= 2 && matches!(segments[0], "careers" | "jobs") {
                return segments[1].to_string();
            }
        }
    }
    raw.trim_matches('/').to_string()
}

fn text(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

fn collapse_text(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_str)
        .map(|value| value.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|value| !value.is_empty())
}

fn number_value(value: Option<&Value>) -> Option<f64> {
    match value? {
        Value::Number(number) => number.as_f64(),
        Value::String(text) => text.trim().parse().ok(),
        _ => None,
    }
}

fn minor_to_major(value: Option<&Value>) -> Option<f64> {
    let amount = number_value(value)?;
    if !amount.is_finite() || amount <= 0.0 {
        None
    } else {
        Some((amount / 100.0 * 100.0).round() / 100.0)
    }
}

fn employment_type(raw: Option<&str>) -> Option<String> {
    let raw = raw?;
    let mut mapped: Option<EmploymentType> = None;
    for token in raw.split(',') {
        let token = token.trim().to_lowercase();
        if token.is_empty() {
            continue;
        }
        let value = match token.as_str() {
            "full time" | "full-time" => EmploymentType::FullTime,
            "part time" | "part-time" => EmploymentType::PartTime,
            "contract" | "contractor" => EmploymentType::Contract,
            "temporary" | "temp" | "temp to full time" | "temp-to-hire" => {
                EmploymentType::Temporary
            }
            "internship" | "intern" => EmploymentType::Intern,
            _ => return None,
        };
        if mapped.is_some_and(|existing| existing != value) {
            return None;
        }
        mapped = Some(value);
    }
    mapped.map(|value| value.as_str().to_string())
}

fn workplace(raw: Option<&str>) -> (Option<String>, Option<bool>) {
    let Some(raw) = raw else {
        return (None, None);
    };
    let head = raw.split('|').next().unwrap_or("").trim().to_lowercase();
    if head == "yes" || head.contains("remote") {
        (Some("remote".to_string()), Some(true))
    } else if head == "hybrid" {
        (Some("hybrid".to_string()), None)
    } else if head == "no" || head.contains("onsite") || head.contains("on-site") {
        (Some("onsite".to_string()), Some(false))
    } else {
        (None, None)
    }
}

fn salary_period(raw: Option<&str>) -> Option<String> {
    match raw?.trim().to_lowercase().as_str() {
        "per hour" | "hourly" | "hour" => Some("HOUR".to_string()),
        "per day" | "daily" | "day" => Some("DAY".to_string()),
        "per week" | "weekly" | "week" => Some("WEEK".to_string()),
        "per month" | "monthly" | "month" => Some("MONTH".to_string()),
        "per year" | "yearly" | "annual" | "annually" | "year" => Some("YEAR".to_string()),
        _ => None,
    }
}

fn parse_job(
    item: &Map<String, Value>,
    slug: &str,
    company_name: &str,
    feed_website: Option<&str>,
    include_description: bool,
) -> Option<Job> {
    let ats_id = value_to_string(item.get("id"))?.trim().to_string();
    let title = collapse_text(item.get("title"))?;
    if ats_id.is_empty() {
        return None;
    }
    let item_company = collapse_text(item.get("company_name"));
    let company = if !company_name.is_empty() {
        company_name.to_string()
    } else {
        item_company.unwrap_or_else(|| slug.to_string())
    };
    let url = text(item.get("detail_url"))
        .unwrap_or_else(|| format!("https://careers.jobscore.com/careers/{slug}/jobs/{ats_id}"));
    let apply_url = text(item.get("apply_url"));
    let mut location = collapse_text(item.get("location"));
    if location.is_none() {
        let parts: Vec<String> = ["city", "state", "country"]
            .iter()
            .filter_map(|key| collapse_text(item.get(*key)))
            .collect();
        if !parts.is_empty() {
            location = Some(parts.join(", "));
        }
    }
    let country_raw = collapse_text(item.get("country"))
        .unwrap_or_default()
        .to_uppercase();
    let country_iso =
        if country_raw.len() == 2 && country_raw.chars().all(|ch| ch.is_ascii_alphabetic()) {
            Some(country_raw)
        } else {
            crate::countries::infer_country_iso(location.as_deref().or(Some(country_raw.as_str())))
        };
    let department = collapse_text(item.get("department"));
    let employment_type = employment_type(item.get("job_type").and_then(Value::as_str));
    let (workplace_type, is_remote) = workplace(item.get("remote").and_then(Value::as_str));
    let salary_min = minor_to_major(item.get("public_salary_minimum"));
    let salary_max = minor_to_major(item.get("public_salary_maximum"));
    let salary_summary = collapse_text(item.get("formatted_public_compensation"));
    let salary_currency = if salary_min.is_some() || salary_max.is_some() {
        collapse_text(item.get("currency_code"))
            .map(|value| value.to_uppercase())
            .filter(|value| value.len() == 3 && value.chars().all(|ch| ch.is_ascii_alphabetic()))
    } else {
        None
    };
    let salary_period = salary_period(
        item.get("public_compensation_interval")
            .and_then(Value::as_str),
    );
    let posted_at = parse_iso_datetime(item.get("opened_date").and_then(Value::as_str))
        .or_else(|| parse_iso_datetime(item.get("created_on").and_then(Value::as_str)));
    let source_updated_at =
        parse_iso_datetime(item.get("last_updated_date").and_then(Value::as_str));
    let description = if include_description {
        item.get("description")
            .and_then(Value::as_str)
            .map(strip_html)
            .map(|value| truncate_chars(value.trim(), 25_000))
            .filter(|value| !value.is_empty())
    } else {
        None
    };
    let mut raw = Map::new();
    for key in [
        "experience_level",
        "formatted_public_compensation",
        "postal_code",
        "atom_id",
        "job_type",
        "remote",
    ] {
        if let Some(value) = text(item.get(key)) {
            raw.insert(key.to_string(), Value::String(value));
        }
    }
    let mut job = Job::new(url, title, company, AtsType::Jobscore, Some(ats_id));
    job.apply_url = apply_url;
    job.company_website = feed_website.map(str::to_string);
    job.location = location;
    job.country_iso = country_iso;
    job.department = department;
    job.employment_type = employment_type;
    job.workplace_type = workplace_type;
    job.is_remote = is_remote;
    job.salary_min = salary_min;
    job.salary_max = salary_max;
    job.salary_currency = salary_currency;
    job.salary_period = salary_period;
    job.salary_summary = salary_summary;
    job.posted_at = posted_at;
    job.source_updated_at = source_updated_at;
    job.description = description;
    job.raw = if raw.is_empty() {
        None
    } else {
        Some(Value::Object(raw))
    };
    Some(job)
}
