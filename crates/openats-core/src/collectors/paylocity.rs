use async_trait::async_trait;
use reqwest::Method;
use serde_json::Value;

use crate::collectors::helpers::{
    apply_job_posting_json, find_job_posting_json, parse_iso_datetime,
};
use crate::collectors::{Collector, CollectorContext};
use crate::error::{AppError, Result};
use crate::http::{header_map, RequestOptions};
use crate::models::{AtsType, Job};

const BASE_URL: &str = "https://recruiting.paylocity.com";

#[derive(Debug, Clone, Copy)]
pub struct PaylocityCollector;

pub fn create() -> Box<dyn Collector> {
    Box::new(PaylocityCollector)
}

#[async_trait]
impl Collector for PaylocityCollector {
    fn ats(&self) -> AtsType {
        AtsType::Paylocity
    }

    async fn fetch(&self, ctx: &CollectorContext) -> Result<Vec<Job>> {
        let board_id = board_id(ctx)?;
        let url = format!("{BASE_URL}/Recruiting/Jobs/All/{board_id}");
        let response = ctx
            .client
            .request(
                Method::GET,
                &url,
                RequestOptions {
                    headers: headers(),
                    max_retries: 3,
                    retry_base_delay: 1.5,
                    retryable_statuses: vec![429],
                    ..Default::default()
                },
            )
            .await
            .map_err(|error| match error {
                AppError::CompanyNotFound(_) => {
                    AppError::not_found(format!("Paylocity board {board_id} does not exist"))
                }
                other => {
                    AppError::collector(format!("Paylocity ({board_id}) fetch failed: {other}"))
                }
            })?;
        if response
            .url()
            .path()
            .to_lowercase()
            .contains("/recruiting/jobs/jobnotfound")
        {
            return Err(AppError::not_found(format!(
                "Paylocity board {board_id} does not exist"
            )));
        }
        if response.status().as_u16() != 200 {
            return Err(AppError::collector(format!(
                "Paylocity ({board_id}) returned {}",
                response.status().as_u16()
            )));
        }
        let page = response.text().await?;
        let payload = extract_page_data(&page)?;
        let mut jobs = parse_listing(&payload, &board_id, ctx)?;
        if ctx.include_descriptions && !jobs.is_empty() {
            for chunk in jobs.chunks_mut(8) {
                let futures = chunk.iter_mut().map(|job| enrich_one(&ctx.client, job));
                futures_util::future::join_all(futures).await;
            }
        }
        Ok(jobs)
    }

    async fn get_description(&self, ctx: &CollectorContext, job: &Job) -> Result<Option<String>> {
        if job
            .description
            .as_deref()
            .is_some_and(|value| !value.is_empty())
        {
            return Ok(job.description.clone());
        }
        let mut copy = job.clone();
        enrich_one(&ctx.client, &mut copy).await;
        Ok(copy.description)
    }
}

fn headers() -> reqwest::header::HeaderMap {
    header_map(&[
        ("User-Agent", "Mozilla/5.0"),
        ("Accept", "text/html,application/xhtml+xml"),
    ])
}

fn board_id(ctx: &CollectorContext) -> Result<String> {
    let raw = if !ctx.company.slug.trim().is_empty() {
        ctx.company.slug.trim()
    } else {
        ctx.company.url.as_deref().unwrap_or("").trim()
    };
    if raw.contains("://") {
        let parsed = url::Url::parse(raw)
            .map_err(|_| AppError::collector(format!("Invalid Paylocity URL: {raw}")))?;
        let segments: Vec<&str> = parsed
            .path()
            .split('/')
            .filter(|segment| !segment.is_empty())
            .collect();
        if segments.len() >= 4
            && segments[0].eq_ignore_ascii_case("recruiting")
            && segments[1].eq_ignore_ascii_case("jobs")
            && segments[2].eq_ignore_ascii_case("all")
        {
            return Ok(segments[3].to_string());
        }
    }
    let trimmed = raw.trim_matches('/');
    if trimmed.is_empty() {
        return Err(AppError::collector("Paylocity board id cannot be empty"));
    }
    Ok(trimmed.to_string())
}

fn extract_page_data(page: &str) -> Result<Value> {
    let marker = "window.pageData";
    let Some(index) = page.find(marker) else {
        return Err(AppError::collector(
            "Paylocity listing omitted window.pageData",
        ));
    };
    let rest = &page[index + marker.len()..];
    let Some(eq) = rest.find('=') else {
        return Err(AppError::collector(
            "Paylocity listing omitted window.pageData",
        ));
    };
    let mut start = index + marker.len() + eq + 1;
    while start < page.len() && page.as_bytes()[start].is_ascii_whitespace() {
        start += 1;
    }
    let mut stream = serde_json::Deserializer::from_str(&page[start..]).into_iter::<Value>();
    match stream.next() {
        Some(Ok(value)) if value.is_object() => Ok(value),
        _ => Err(AppError::collector(
            "Paylocity listing pageData was not valid JSON",
        )),
    }
}

fn string_value(value: Option<&Value>) -> Option<String> {
    match value? {
        Value::String(text) => {
            let trimmed = text.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_string())
            }
        }
        Value::Number(number) => Some(number.to_string()),
        _ => None,
    }
}

fn country_code(value: Option<&Value>) -> Option<String> {
    let raw = match value? {
        Value::String(text) => text.trim().to_uppercase(),
        Value::Object(object) => object
            .get("name")
            .and_then(Value::as_str)?
            .trim()
            .to_uppercase(),
        _ => return None,
    };
    if raw.len() == 2 && raw.chars().all(|ch| ch.is_ascii_alphabetic()) {
        return Some(raw);
    }
    let mapped = match raw.as_str() {
        "AUS" => "AU",
        "AUT" => "AT",
        "BEL" => "BE",
        "BRA" => "BR",
        "CAN" | "CANADA" => "CA",
        "CHE" => "CH",
        "CHN" => "CN",
        "DEU" => "DE",
        "DNK" => "DK",
        "ESP" => "ES",
        "FIN" => "FI",
        "FRA" => "FR",
        "GBR" => "GB",
        "IND" => "IN",
        "IRL" => "IE",
        "ITA" => "IT",
        "JPN" => "JP",
        "MEX" | "MEXICO" => "MX",
        "NLD" => "NL",
        "NOR" => "NO",
        "NZL" => "NZ",
        "POL" => "PL",
        "PRT" => "PT",
        "SWE" => "SE",
        "UNITED STATES" | "UNITED STATES OF AMERICA" | "USA" => "US",
        _ => return None,
    };
    Some(mapped.to_string())
}

fn parse_listing(payload: &Value, board_id: &str, ctx: &CollectorContext) -> Result<Vec<Job>> {
    let Some(object) = payload.as_object() else {
        return Err(AppError::collector(
            "Paylocity listing pageData was not an object",
        ));
    };
    let rows = object
        .get("Jobs")
        .and_then(Value::as_array)
        .ok_or_else(|| AppError::collector(format!("Paylocity ({board_id}) omitted Jobs list")))?;
    let module_title = string_value(object.get("ModuleTitle"));
    let module_id = string_value(object.get("ModuleId"));
    let fallback_company = if !ctx.company.name.trim().is_empty() {
        ctx.company.name.trim().to_string()
    } else if let Some(title) = module_title.clone().filter(|value| {
        !matches!(
            value.to_lowercase().as_str(),
            "career opportunities" | "employment opportunities" | "job opportunities"
        )
    }) {
        title
    } else {
        board_id.to_string()
    };
    let mut jobs = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for row in rows {
        let Some(row) = row.as_object() else {
            continue;
        };
        if row.get("IsInternal") == Some(&Value::Bool(true)) {
            continue;
        }
        let Some(job_id) = string_value(row.get("JobId")) else {
            continue;
        };
        if !seen.insert(job_id.clone()) {
            continue;
        }
        let Some(title) = string_value(row.get("JobTitle")) else {
            continue;
        };
        let location_obj = row.get("JobLocation").and_then(Value::as_object);
        let location = location_obj.and_then(|location| {
            let parts: Vec<String> = ["City", "Metro", "State"]
                .iter()
                .filter_map(|key| {
                    string_value(location.get(*key)).or_else(|| {
                        if *key == "City" {
                            string_value(location.get("Metro"))
                        } else {
                            None
                        }
                    })
                })
                .collect();
            let mut parts = parts;
            if let Some(country) = country_code(location.get("Country")) {
                if !parts.contains(&country) {
                    parts.push(country);
                }
            }
            if parts.is_empty() {
                None
            } else {
                Some(parts.join(", "))
            }
        });
        let location = location.or_else(|| string_value(row.get("LocationName")));
        let country_iso = location_obj.and_then(|location| country_code(location.get("Country")));
        let is_remote = match row.get("IsRemote") {
            Some(Value::Bool(flag)) => Some(*flag),
            _ => location
                .as_deref()
                .map(|value| value.to_lowercase().contains("remote")),
        };
        let posted_at = parse_iso_datetime(row.get("PublishedDate").and_then(Value::as_str));
        let ats_id = format!("{board_id}:{job_id}");
        let url = format!("{BASE_URL}/Recruiting/Jobs/Details/{job_id}");
        let mut job = Job::new(
            url,
            title,
            fallback_company.clone(),
            AtsType::Paylocity,
            Some(ats_id),
        );
        job.apply_url = Some(format!("{BASE_URL}/Recruiting/Jobs/Apply/{job_id}"));
        job.location = location;
        job.country_iso = country_iso;
        job.is_remote = is_remote;
        job.department = string_value(row.get("HiringDepartment"));
        job.posted_at = posted_at;
        job.requisition_id = Some(job_id);
        let mut raw = serde_json::Map::new();
        if let Some(value) = module_id.clone() {
            raw.insert("module_id".to_string(), Value::String(value));
        }
        if let Some(value) = module_title.clone() {
            raw.insert("module_title".to_string(), Value::String(value));
        }
        if let Some(value) = location_obj
            .and_then(|location| location.get("LocationId"))
            .filter(|value| !value.is_null())
        {
            raw.insert("location_id".to_string(), value.clone());
        }
        if let Some(value) = row
            .get("IndeedRemoteType")
            .filter(|value| !value.is_null() && !value.as_str().is_some_and(str::is_empty))
        {
            raw.insert("indeed_remote_type".to_string(), value.clone());
        }
        if !raw.is_empty() {
            job.raw = Some(Value::Object(raw));
        }
        jobs.push(job);
    }
    Ok(jobs)
}

async fn enrich_one(client: &crate::http::HttpClient, job: &mut Job) {
    let Ok(response) = client
        .request(
            Method::GET,
            &job.url,
            RequestOptions {
                headers: headers(),
                max_retries: 1,
                allow_not_found: true,
                ..Default::default()
            },
        )
        .await
    else {
        return;
    };
    if response
        .url()
        .path()
        .to_lowercase()
        .contains("/recruiting/jobs/jobnotfound")
    {
        return;
    }
    if response.status().as_u16() != 200 {
        return;
    }
    let Ok(page) = response.text().await else {
        return;
    };
    if let Some(posting) = find_job_posting_json(&page) {
        apply_job_posting_json(job, &posting, true);
    }
}
