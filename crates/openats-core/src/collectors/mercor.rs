use std::collections::HashSet;

use async_trait::async_trait;
use serde_json::{Map, Value};

use crate::collectors::browser;
use crate::collectors::helpers::{as_f64, parse_iso_datetime, slugify, truncate_chars};
use crate::collectors::{Collector, CollectorContext};
use crate::error::{AppError, Result};
use crate::http::header_map;
use crate::models::{AtsType, EmploymentType, Job, SalaryPeriod};

const API_URL: &str = "https://aws.api.mercor.com/work/listings-explore-page";
const WORK_BASE_URL: &str = "https://work.mercor.com";

fn headers() -> reqwest::header::HeaderMap {
    header_map(&[
        ("Accept", "application/json, text/plain, */*"),
        ("Accept-Language", "en-US,en;q=0.9"),
        ("Authorization", "Bearer"),
        ("Origin", "https://work.mercor.com"),
        ("Referer", "https://work.mercor.com/"),
        (
            "User-Agent",
            "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/143.0.0.0 Safari/537.36",
        ),
        ("X-Client-Ip", "true"),
    ])
}

#[derive(Debug, Clone, Copy)]
pub struct MercorCollector;

#[async_trait]
impl Collector for MercorCollector {
    fn ats(&self) -> AtsType {
        AtsType::Mercor
    }

    async fn fetch(&self, ctx: &CollectorContext) -> Result<Vec<Job>> {
        let direct = async {
            let response = ctx.client.get_with_headers(API_URL, headers()).await?;
            let payload = response.json::<Value>().await.map_err(|_| {
                AppError::collector(format!("malformed JSON for mercor: {}", ctx.company.slug))
            })?;
            Ok::<Value, AppError>(payload)
        }
        .await;
        let payload = match direct {
            Ok(payload) => payload,
            Err(error) => {
                if !browser::browser_is_enabled() {
                    return Err(error);
                }
                openapply_logging::error_fields(
                    "collector_warning",
                    serde_json::json!({
                        "collector": "mercor",
                        "reason": "browser_fallback",
                        "message": error.to_string(),
                    }),
                );
                let page = ctx.browser.open_page("Mercor").await?;
                let result = async {
                    page.navigate(WORK_BASE_URL, ctx.timeout).await?;
                    page.fetch_json(API_URL, ctx.timeout).await
                }
                .await;
                page.close().await;
                result?
            }
        };
        Ok(parse_payload(&payload))
    }
}

fn parse_payload(payload: &Value) -> Vec<Job> {
    let listings = payload
        .get("listings")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();

    let mut seen: HashSet<String> = HashSet::new();
    let mut jobs = Vec::new();
    for item in listings {
        let Some(object) = item.as_object() else {
            continue;
        };
        let Some(job) = parse_listing(object) else {
            continue;
        };
        let key = job.ats_id.clone().unwrap_or_default();
        if seen.contains(&key) {
            continue;
        }
        if job.ats_id.is_none() {
            continue;
        }
        seen.insert(key);
        jobs.push(job);
    }
    jobs
}

pub fn create() -> Box<dyn Collector> {
    Box::new(MercorCollector)
}

fn python_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().map(|v| v != 0.0).unwrap_or(false),
        Value::String(s) => !s.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(map) => !map.is_empty(),
    }
}

fn scalar_string(value: &Value) -> Option<String> {
    match value {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(if *b {
            "True".to_string()
        } else {
            "False".to_string()
        }),
        _ => None,
    }
}

fn first_truthy_string(object: &Map<String, Value>, keys: &[&str]) -> Option<String> {
    for key in keys {
        if let Some(value) = object.get(*key) {
            if python_truthy(value) {
                if let Some(string) = scalar_string(value) {
                    return Some(string);
                }
            }
        }
    }
    None
}

fn include_raw_value(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(false) => false,
        Value::String(s) if s.is_empty() => false,
        Value::Array(items) if items.is_empty() => false,
        Value::Number(n) if n.as_f64().map(|v| v == 0.0).unwrap_or(false) => false,
        _ => true,
    }
}

fn format_whole(value: f64) -> String {
    let raw = format!("{:.0}", value);
    let (sign, digits) = match raw.strip_prefix('-') {
        Some(rest) => ("-", rest),
        None => ("", raw.as_str()),
    };
    let chars: Vec<char> = digits.chars().collect();
    let mut out = String::new();
    for (index, ch) in chars.iter().enumerate() {
        if index > 0 && (chars.len() - index) % 3 == 0 {
            out.push(',');
        }
        out.push(*ch);
    }
    format!("{sign}{out}")
}

fn build_salary_summary(
    rate_min: Option<f64>,
    rate_max: Option<f64>,
    pay_freq: &str,
) -> Option<String> {
    if rate_min.is_none() && rate_max.is_none() {
        return None;
    }
    let suffix = if pay_freq.is_empty() {
        String::new()
    } else {
        format!("/{pay_freq}")
    };
    if rate_min == rate_max {
        if let Some(min) = rate_min {
            return Some(format!("${}{}", format_whole(min), suffix));
        }
    }
    match (rate_min, rate_max) {
        (None, Some(max)) => Some(format!("up to ${}{}", format_whole(max), suffix)),
        (Some(min), None) => Some(format!("from ${}{}", format_whole(min), suffix)),
        (Some(min), Some(max)) => Some(format!(
            "${}\u{2013}{}{}",
            format_whole(min),
            format_whole(max),
            suffix
        )),
        (None, None) => None,
    }
}

fn parse_listing(item: &Map<String, Value>) -> Option<Job> {
    let listing_id = first_truthy_string(item, &["listingId"])
        .map(|s| s.trim().to_string())
        .unwrap_or_default();
    let title = first_truthy_string(item, &["title"])
        .map(|s| s.trim().to_string())
        .unwrap_or_default();
    if listing_id.is_empty() || title.is_empty() {
        return None;
    }

    let company = first_truthy_string(item, &["companyName"])
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Mercor".to_string());
    let url = format!("{}/jobs/{}/{}", WORK_BASE_URL, listing_id, slugify(&title));

    let rate_min = as_f64(item.get("rateMin"));
    let rate_max = as_f64(item.get("rateMax"));
    let pay_freq = first_truthy_string(item, &["payRateFrequency"])
        .unwrap_or_default()
        .to_lowercase();
    let salary_period = match pay_freq.as_str() {
        "hourly" => Some(SalaryPeriod::Hour.as_str().to_string()),
        "daily" => Some(SalaryPeriod::Day.as_str().to_string()),
        "weekly" => Some(SalaryPeriod::Week.as_str().to_string()),
        "monthly" => Some(SalaryPeriod::Month.as_str().to_string()),
        "yearly" | "annually" => Some(SalaryPeriod::Year.as_str().to_string()),
        _ => None,
    };

    let work_arrangement = first_truthy_string(item, &["workArrangement"])
        .unwrap_or_default()
        .trim()
        .to_lowercase();
    let is_remote = if work_arrangement == "remote" {
        Some(true)
    } else if matches!(
        work_arrangement.as_str(),
        "onsite" | "on-site" | "in-office" | "office"
    ) {
        Some(false)
    } else {
        None
    };

    let salary_summary = build_salary_summary(rate_min, rate_max, &pay_freq);
    let description = item
        .get("description")
        .and_then(Value::as_str)
        .map(|raw| {
            let trimmed = raw.trim();
            truncate_chars(trimmed, 25_000)
        })
        .filter(|s| !s.is_empty());

    let mut raw = Map::new();
    for key in [
        "commitment",
        "category",
        "skills",
        "tags",
        "experienceLevel",
        "remote",
        "tier",
        "workArrangement",
        "eligibleResidenceLocation",
        "ineligibleResidenceLocation",
        "offersEquity",
        "hoursPerWeek",
    ] {
        if let Some(value) = item.get(key) {
            if include_raw_value(value) {
                raw.insert(key.to_string(), value.clone());
            }
        }
    }

    let location = first_truthy_string(item, &["location"])
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let currency = if rate_min.is_some_and(|v| v != 0.0) || rate_max.is_some_and(|v| v != 0.0) {
        Some("USD".to_string())
    } else {
        None
    };
    let posted_at = parse_iso_datetime(item.get("postedAt").and_then(Value::as_str));

    let mut job = Job::new(url, title, company, AtsType::Mercor, Some(listing_id));
    job.location = location;
    job.is_remote = is_remote;
    job.salary_min = rate_min;
    job.salary_max = rate_max;
    job.salary_currency = currency;
    job.salary_period = salary_period;
    job.salary_summary = salary_summary;
    job.employment_type = Some(EmploymentType::Contract.as_str().to_string());
    job.description = description;
    job.posted_at = posted_at;
    job.raw = if raw.is_empty() {
        None
    } else {
        Some(Value::Object(raw))
    };
    Some(job)
}
