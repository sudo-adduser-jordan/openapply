use async_trait::async_trait;
use regex::Regex;
use serde_json::Value;
use std::collections::HashSet;
use std::sync::OnceLock;

use crate::collectors::helpers::{html_unescape, parse_iso_datetime, strip_html, truncate_chars};
use crate::collectors::{Collector, CollectorContext};
use crate::error::{AppError, Result};
use crate::http::{header_map, HttpClient, RequestOptions};
use crate::models::{AtsType, EmploymentType, Job};

const API_ROOT: &str = "https://builtin.com";
const DEFAULT_MAX_PAGES: usize = 400;
const PAGE_SIZE: usize = 25;
const MAX_RETRIES: u32 = 3;
const RETRY_BASE_DELAY: f64 = 1.5;

struct Patterns {
    ld: Regex,
    job_url_id: Regex,
}

fn patterns() -> &'static Patterns {
    static PATTERNS: OnceLock<Patterns> = OnceLock::new();
    PATTERNS.get_or_init(|| Patterns {
        ld: Regex::new(
            r#"(?is)<script[^>]+type="application/ld(?:\+|&#x2B;)json"[^>]*>(.*?)</script>"#,
        )
        .unwrap(),
        job_url_id: Regex::new(r"^https?://[^/]+/job/[^/]+/(?P<id>\d+)/?$").unwrap(),
    })
}

#[derive(Debug, Clone, Copy, Default)]
pub struct BuiltInCollector;

pub fn create() -> Box<dyn Collector> {
    Box::new(BuiltInCollector)
}

fn html_unescape_for_desc(value: Option<&Value>) -> Option<String> {
    let raw = value?.as_str()?;
    let out = html_unescape(raw);
    let out = out.trim();
    if out.is_empty() {
        None
    } else {
        let truncated = truncate_chars(out, 25_000);
        if truncated.is_empty() {
            None
        } else {
            Some(truncated)
        }
    }
}

fn parse_item(item: &Value) -> Option<Job> {
    let obj = item.as_object()?;
    let url = obj.get("url").and_then(Value::as_str).unwrap_or("").trim();
    let title = obj.get("name").and_then(Value::as_str).unwrap_or("").trim();
    if url.is_empty() || title.is_empty() {
        return None;
    }
    let pats = patterns();
    let id_caps = pats.job_url_id.captures(url)?;
    let ats_id = id_caps.name("id")?.as_str().to_string();
    let description = html_unescape_for_desc(obj.get("description"));

    let mut job = Job::new(url, title, "Unknown", AtsType::Builtin, Some(ats_id));
    job.description = description;
    Some(job)
}

fn find_job_posting(html_text: &str) -> Option<Value> {
    let pats = patterns();
    for caps in pats.ld.captures_iter(html_text) {
        let raw = caps.get(1).map(|m| m.as_str()).unwrap_or("");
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

fn number_value(value: Option<&Value>) -> Option<f64> {
    match value? {
        Value::Number(number) => number.as_f64(),
        Value::String(text) => text.trim().parse().ok(),
        _ => None,
    }
}

fn salary_period(value: Option<&str>) -> Option<String> {
    let raw = value?.trim().to_lowercase();
    match raw.as_str() {
        "hour" | "hourly" => Some("HOUR".to_string()),
        "day" | "daily" => Some("DAY".to_string()),
        "week" | "weekly" => Some("WEEK".to_string()),
        "month" | "monthly" => Some("MONTH".to_string()),
        "year" | "yearly" | "annual" | "annually" => Some("YEAR".to_string()),
        _ => None,
    }
}

fn apply_job_posting(job: &mut Job, posting: &Value) {
    let Some(object) = posting.as_object() else {
        return;
    };
    if let Some(description) = html_unescape_for_desc(object.get("description")) {
        let cleaned = strip_html(&description);
        if !cleaned.trim().is_empty() {
            job.description = Some(truncate_chars(cleaned.trim(), 25_000));
        }
    }
    if let Some(name) = object
        .get("hiringOrganization")
        .and_then(Value::as_object)
        .and_then(|org| org.get("name"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        job.company = name.to_string();
    }
    if let Some(posted) = object.get("datePosted").and_then(Value::as_str) {
        job.posted_at = parse_iso_datetime(Some(posted));
        job.source_created_at = job.posted_at.clone();
    }
    if let Some(deadline) = object.get("validThrough").and_then(Value::as_str) {
        job.application_deadline = parse_iso_datetime(Some(deadline));
    }
    if let Some(kinds) = object.get("employmentType") {
        let list = match kinds {
            Value::Array(items) => items.iter().collect::<Vec<_>>(),
            other => vec![other],
        };
        for kind in list {
            let Some(kind) = kind.as_str() else { continue };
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
            .and_then(|value| number_value(Some(value)))
            .or_else(|| {
                value
                    .and_then(|value| value.get("value"))
                    .and_then(|value| number_value(Some(value)))
            });
        let max = value
            .and_then(|value| value.get("maxValue"))
            .and_then(|value| number_value(Some(value)));
        if currency.is_some() && min.is_some() {
            job.salary_currency = currency.map(|value| value.to_uppercase());
            job.salary_min = min;
            job.salary_max = max.or(min);
            job.salary_period = salary_period(
                value
                    .and_then(|value| value.get("unitText"))
                    .and_then(Value::as_str),
            );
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
                job.lat = number_value(geo.get("latitude"));
                job.lon = number_value(geo.get("longitude"));
            }
        }
    }
    if !labels.is_empty() {
        if job
            .location
            .as_deref()
            .map(|value| value.is_empty())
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

fn parse_listing(text: &str) -> Vec<Job> {
    let pats = patterns();
    for caps in pats.ld.captures_iter(text) {
        let raw = caps.get(1).map(|m| m.as_str()).unwrap_or("");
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
            let Some(node_obj) = node.as_object() else {
                continue;
            };
            if !matches!(node_obj.get("@type"), Some(Value::String(s)) if s.as_str() == "ItemList")
            {
                continue;
            }
            let items: &[Value] = node_obj
                .get("itemListElement")
                .and_then(Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            let mut jobs = Vec::new();
            for item in items {
                if let Some(job) = parse_item(item) {
                    jobs.push(job);
                }
            }
            return jobs;
        }
    }
    Vec::new()
}

async fn request_direct(client: &HttpClient, url: &str) -> Result<reqwest::Response> {
    client
        .request(
            reqwest::Method::GET,
            url,
            RequestOptions {
                headers: header_map(&[
                    (
                        "User-Agent",
                        "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Safari/537.36",
                    ),
                    ("Accept", "text/html,*/*"),
                ]),
                max_retries: MAX_RETRIES,
                retry_base_delay: RETRY_BASE_DELAY,
                retryable_statuses: vec![429],
                ..Default::default()
            },
        )
        .await
}

async fn request_fallback(client: &HttpClient, url: &str) -> Result<reqwest::Response> {
    client
        .request(
            reqwest::Method::GET,
            url,
            RequestOptions {
                headers: header_map(&[
                    (
                        "User-Agent",
                        "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Safari/537.36",
                    ),
                    ("Accept", "text/html,*/*"),
                ]),
                max_retries: MAX_RETRIES,
                retry_base_delay: RETRY_BASE_DELAY,
                retryable_statuses: vec![403],
                ..Default::default()
            },
        )
        .await
}

async fn request_html(client: &HttpClient, url: &str) -> Result<String> {
    match request_direct(client, url).await {
        Ok(response) => Ok(response.text().await?),
        Err(AppError::Status(403)) => {
            let response = request_fallback(client, url).await?;
            Ok(response.text().await?)
        }
        Err(err) => Err(err),
    }
}

async fn fetch_listing_page(client: &HttpClient, page: usize) -> Result<Vec<Job>> {
    let url = format!("{API_ROOT}/jobs?pageSize={PAGE_SIZE}&page={page}");
    let text = request_html(client, &url).await?;
    Ok(parse_listing(&text))
}

async fn enrich_one(client: &HttpClient, job: &mut Job) {
    let url = job.url.clone();
    let Ok(text) = request_html(client, &url).await else {
        return;
    };
    if let Some(posting) = find_job_posting(&text) {
        apply_job_posting(job, &posting);
    }
}

#[async_trait]
impl Collector for BuiltInCollector {
    fn ats(&self) -> AtsType {
        AtsType::Builtin
    }

    async fn fetch(&self, ctx: &CollectorContext) -> Result<Vec<Job>> {
        let mut seen: HashSet<String> = HashSet::new();
        let mut jobs: Vec<Job> = Vec::new();
        let mut consecutive_empty = 0usize;
        let mut page = 1usize;

        while page <= DEFAULT_MAX_PAGES && consecutive_empty < 3 {
            let page_jobs = match fetch_listing_page(&ctx.client, page).await {
                Ok(items) => items,
                Err(err) => {
                    if page == 1 {
                        return Err(err);
                    }
                    break;
                }
            };
            let new_count = page_jobs
                .iter()
                .filter(|j| {
                    j.ats_id
                        .as_ref()
                        .map(|id| !seen.contains(id))
                        .unwrap_or(false)
                })
                .count();
            for job in page_jobs {
                let Some(ats_id) = job.ats_id.clone() else {
                    continue;
                };
                if seen.contains(&ats_id) {
                    continue;
                }
                seen.insert(ats_id);
                jobs.push(job);
            }
            if new_count == 0 {
                consecutive_empty += 1;
            } else {
                consecutive_empty = 0;
            }
            page += 1;
        }
        if ctx.include_descriptions && !jobs.is_empty() {
            for chunk in jobs.chunks_mut(4) {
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
