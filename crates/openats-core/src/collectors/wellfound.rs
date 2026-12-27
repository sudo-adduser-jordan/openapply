use std::collections::HashSet;
use std::sync::OnceLock;

use async_trait::async_trait;
use chrono::{DateTime, SecondsFormat, Utc};
use regex::Regex;
use reqwest::Method;
use serde_json::{Map, Value};

use crate::collectors::helpers::{strip_html, truncate_chars};
use crate::collectors::{Collector, CollectorContext};
use crate::error::{AppError, Result};
use crate::http::{header_map, HttpClient, RequestOptions};
use crate::models::{AtsType, EmploymentType, Job};

const WELLFOUND_BASE: &str = "https://wellfound.com";
const MAX_RETRIES: u32 = 3;
const RETRY_BASE_DELAY: f64 = 2.0;
const MAX_PAGES_PER_ROLE: usize = 200;
const RESULTS_PREFIX: &str = "seoLandingPageJobSearchResults(";

const DEFAULT_ROLE_SLUGS: &[&str] = &[
    "software-engineer",
    "frontend-engineer",
    "backend-engineer",
    "full-stack-engineer",
    "mobile-engineer",
    "devops-engineer",
    "engineering-manager",
    "data-engineer",
    "data-scientist",
    "data-analyst",
    "machine-learning-engineer",
    "product-manager",
    "designer",
    "product-designer",
    "ux-designer",
    "ui-ux-designer",
    "graphic-designer",
    "marketing-manager",
    "growth-marketer",
    "sales-manager",
    "account-executive",
    "account-manager",
    "operations-manager",
    "finance-manager",
    "financial-analyst",
    "hr-manager",
];

#[derive(Debug, Clone, Copy)]
pub struct WellfoundCollector;

#[async_trait]
impl Collector for WellfoundCollector {
    fn ats(&self) -> AtsType {
        AtsType::Wellfound
    }

    async fn fetch(&self, ctx: &CollectorContext) -> Result<Vec<Job>> {
        let mut jobs: Vec<Job> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        for role in DEFAULT_ROLE_SLUGS {
            let listings = match fetch_role(&ctx.client, role).await {
                Ok(listings) => listings,
                Err(_) => Vec::new(),
            };
            for job in listings {
                if let Some(id) = job.ats_id.clone() {
                    if seen.insert(id) {
                        jobs.push(job);
                    }
                }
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
        let Ok(response) = ctx
            .client
            .request(
                Method::GET,
                &job.url,
                RequestOptions {
                    headers: wellfound_headers(),
                    max_retries: 1,
                    allow_not_found: true,
                    ..Default::default()
                },
            )
            .await
        else {
            return Ok(None);
        };
        if response.status().as_u16() != 200 {
            return Ok(None);
        }
        let Ok(html) = response.text().await else {
            return Ok(None);
        };
        Ok(posting_description(&html))
    }
}

pub fn create() -> Box<dyn Collector> {
    Box::new(WellfoundCollector)
}

fn wellfound_headers() -> reqwest::header::HeaderMap {
    header_map(&[
        ("User-Agent", "Mozilla/5.0 (compatible; openats/1.0)"),
        ("Accept", "text/html,application/xhtml+xml"),
    ])
}

fn next_data_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"(?is)<script id="__NEXT_DATA__"[^>]*>(.*?)</script>"#).unwrap())
}

async fn fetch_role(client: &HttpClient, role: &str) -> Result<Vec<Job>> {
    let first = match fetch_role_page(client, role, 1).await? {
        Some(page) => page,
        None => return Ok(Vec::new()),
    };
    let mut listings = first.0;
    let page_count = first.1.min(MAX_PAGES_PER_ROLE);
    for page in 2..=page_count {
        if let Some((mut more, _)) = fetch_role_page(client, role, page).await? {
            listings.append(&mut more);
        }
    }
    Ok(listings)
}

async fn fetch_role_page(
    client: &HttpClient,
    role: &str,
    page: usize,
) -> Result<Option<(Vec<Job>, usize)>> {
    let mut url = format!("{WELLFOUND_BASE}/role/{role}");
    if page > 1 {
        url.push_str(&format!("?page={page}"));
    }
    let response = client
        .request(
            Method::GET,
            &url,
            RequestOptions {
                headers: wellfound_headers(),
                max_retries: MAX_RETRIES,
                retry_base_delay: RETRY_BASE_DELAY,
                retryable_statuses: vec![403, 429],
                allow_not_found: true,
                ..Default::default()
            },
        )
        .await;
    let response = match response {
        Ok(response) => response,
        Err(AppError::CompanyNotFound(_))
        | Err(AppError::Status(301 | 302 | 303 | 307 | 308 | 404)) => return Ok(None),
        Err(error) => return Err(error),
    };
    if matches!(
        response.status().as_u16(),
        301 | 302 | 303 | 307 | 308 | 404
    ) {
        return Ok(None);
    }
    if response.status().as_u16() != 200 {
        return Err(AppError::collector(format!(
            "Wellfound returned {} for {url}",
            response.status().as_u16()
        )));
    }
    let html = response.text().await?;
    parse_role_page(&html, role, page, &url)
}

fn parse_role_page(
    html: &str,
    role: &str,
    page: usize,
    url: &str,
) -> Result<Option<(Vec<Job>, usize)>> {
    let raw = next_data_re()
        .captures(html)
        .and_then(|captures| captures.get(1))
        .map(|value| value.as_str())
        .ok_or_else(|| AppError::collector(format!("Wellfound page {url} carries no job data")))?;
    let data: Value = serde_json::from_str(raw)
        .map_err(|_| AppError::collector(format!("Wellfound page {url} carries no job data")))?;
    let cache = data
        .get("props")
        .and_then(|value| value.get("pageProps"))
        .and_then(|value| value.get("apolloState"))
        .and_then(|value| value.get("data"))
        .and_then(Value::as_object)
        .ok_or_else(|| AppError::collector(format!("Wellfound page {url} carries no job data")))?;
    let queries = cache
        .get("ROOT_QUERY")
        .and_then(|value| value.get("talent"))
        .and_then(Value::as_object)
        .ok_or_else(|| AppError::collector(format!("Wellfound page {url} carries no job data")))?;
    let mut selected: Option<&Value> = None;
    let mut page_count = 1usize;
    for (key, value) in queries {
        if !key.starts_with(RESULTS_PREFIX) || !key.ends_with(')') {
            continue;
        }
        let args_raw = &key[RESULTS_PREFIX.len()..key.len() - 1];
        let Ok(args) = serde_json::from_str::<Value>(args_raw) else {
            continue;
        };
        if args.get("role").and_then(Value::as_str) != Some(role) {
            continue;
        }
        let args_page = args.get("page").and_then(Value::as_u64).unwrap_or(1) as usize;
        if args_page == 1 {
            if let Some(count) = value.get("pageCount").and_then(Value::as_u64) {
                if count > 0 {
                    page_count = count as usize;
                }
            }
        }
        if args_page == page {
            selected = Some(value);
        }
    }
    let Some(results) = selected else {
        if page > 1 {
            return Ok(None);
        }
        return Err(AppError::collector(format!(
            "Wellfound page {url} carries no job search results"
        )));
    };
    let mut jobs = Vec::new();
    if let Some(startups) = results.get("startups").and_then(Value::as_array) {
        for startup_ref in startups {
            let Some(startup) = resolve_ref(cache, startup_ref) else {
                continue;
            };
            let Some(listings) = startup
                .get("highlightedJobListings")
                .and_then(Value::as_array)
            else {
                continue;
            };
            for listing_ref in listings {
                let Some(listing) = resolve_ref(cache, listing_ref) else {
                    continue;
                };
                if let Some(job) = parse_listing(startup, listing) {
                    jobs.push(job);
                }
            }
        }
    }
    Ok(Some((jobs, page_count)))
}

fn resolve_ref<'a>(cache: &'a Map<String, Value>, value: &Value) -> Option<&'a Map<String, Value>> {
    let reference = value.get("__ref").and_then(Value::as_str)?;
    cache.get(reference).and_then(Value::as_object)
}

fn parse_listing(startup: &Map<String, Value>, item: &Map<String, Value>) -> Option<Job> {
    let ats_id = value_text(item.get("id"))?;
    if !ats_id.chars().all(|ch| ch.is_ascii_digit()) {
        return None;
    }
    let title = value_text(item.get("title"))?;
    let slug = value_text(item.get("slug"))?;
    let company = value_text(startup.get("name"))?;
    let ats_source = item.get("atsSource").filter(|value| !value.is_null());
    let auto_posted = item.get("autoPosted") == Some(&Value::Bool(true));
    if ats_source.is_some() || auto_posted {
        return None;
    }
    let compensation = value_text(item.get("compensation"));
    let (currency, salary_min, salary_max) = parse_compensation(compensation.as_deref());
    let locations = string_list(item.get("locationNames"));
    let remote_locations = string_list(item.get("acceptedRemoteLocationNames"));
    let location = if locations.is_empty() {
        if remote_locations.is_empty() {
            None
        } else {
            Some(remote_locations.join("; "))
        }
    } else {
        Some(locations.join("; "))
    };
    let workplace_type = item
        .get("remoteConfig")
        .and_then(Value::as_object)
        .and_then(|config| config.get("kind"))
        .and_then(Value::as_str)
        .map(str::to_string);
    let is_remote = item.get("remote").and_then(Value::as_bool);
    let experience = item
        .get("yearsExperienceMin")
        .and_then(Value::as_i64)
        .map(|value| value.to_string());
    let employment_type = match item.get("jobType").and_then(Value::as_str) {
        Some("full-time") => Some(EmploymentType::FullTime),
        Some("part-time") => Some(EmploymentType::PartTime),
        Some("contract") => Some(EmploymentType::Contract),
        Some("internship") => Some(EmploymentType::Intern),
        _ => None,
    };
    let description = item
        .get("description")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| truncate_chars(value, 25_000));
    let posted_at = item
        .get("liveStartAt")
        .and_then(Value::as_i64)
        .filter(|value| *value > 0)
        .and_then(|value| DateTime::<Utc>::from_timestamp(value, 0))
        .map(|value| value.to_rfc3339_opts(SecondsFormat::Secs, false));
    let url = format!("{WELLFOUND_BASE}/jobs/{ats_id}-{slug}");
    let mut raw = Map::new();
    for (key, value) in [
        ("company_slug", startup.get("slug")),
        ("company_id", startup.get("id")),
        ("role", item.get("primaryRoleTitle")),
        ("years_experience_max", item.get("yearsExperienceMax")),
    ] {
        if let Some(value) = value.filter(|value| !value.is_null()) {
            raw.insert(key.to_string(), value.clone());
        }
    }
    if !remote_locations.is_empty() {
        raw.insert(
            "remote_locations".to_string(),
            Value::Array(remote_locations.into_iter().map(Value::String).collect()),
        );
    }
    let mut job = Job::new(url, title, company, AtsType::Wellfound, Some(ats_id));
    job.location = location;
    job.workplace_type = workplace_type;
    job.is_remote = is_remote;
    job.salary_summary = compensation;
    job.salary_currency = currency;
    job.salary_period = job.salary_currency.as_ref().map(|_| "YEAR".to_string());
    job.salary_min = salary_min;
    job.salary_max = salary_max;
    job.experience = experience;
    job.employment_type = employment_type.map(|value| value.as_str().to_string());
    job.description = description;
    job.posted_at = posted_at;
    job.raw = if raw.is_empty() {
        None
    } else {
        Some(Value::Object(raw))
    };
    Some(job)
}

fn value_text(value: Option<&Value>) -> Option<String> {
    let text = match value? {
        Value::String(text) => text.clone(),
        Value::Number(number) => number.to_string(),
        _ => return None,
    };
    let trimmed = text.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn string_list(value: Option<&Value>) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(items) = value.and_then(Value::as_array) {
        for item in items {
            if let Some(text) = item.as_str().map(str::trim).filter(|text| !text.is_empty()) {
                if !out.iter().any(|existing| existing == text) {
                    out.push(text.to_string());
                }
            }
        }
    }
    out
}

fn parse_compensation(text: Option<&str>) -> (Option<String>, Option<f64>, Option<f64>) {
    let Some(text) = text else {
        return (None, None, None);
    };
    let part = text.split('•').next().unwrap_or("").trim();
    let lower = part.to_lowercase();
    let up_to = lower.starts_with("up to ");
    let body = if up_to { part[6..].trim() } else { part };
    let numbers: Vec<&str> = body
        .split(|ch: char| !(ch.is_ascii_digit() || ch == ',' || ch == '.'))
        .filter(|token| !token.is_empty())
        .collect();
    if numbers.is_empty() {
        return (None, None, None);
    }
    let currency = if body.contains('$') {
        if body.contains("CAD") {
            Some("CAD")
        } else {
            Some("USD")
        }
    } else if body.contains('€') {
        Some("EUR")
    } else if body.contains('£') {
        Some("GBP")
    } else if body.contains('₹') {
        Some("INR")
    } else if body.contains("AED") {
        Some("AED")
    } else {
        None
    };
    let Some(currency) = currency else {
        return (None, None, None);
    };
    let parse_amount = |token: &str| -> Option<f64> {
        let mut value = token.replace(',', "").parse::<f64>().ok()?;
        let tail = body
            .find(token)
            .map(|index| body[index + token.len()..].trim_start())
            .unwrap_or("");
        if tail.starts_with('k') || tail.starts_with('K') {
            value *= 1_000.0;
        } else if tail.starts_with('L') || tail.starts_with('l') {
            value *= 100_000.0;
        }
        Some(value)
    };
    let low = numbers.first().and_then(|token| parse_amount(token));
    let high = numbers.get(1).and_then(|token| parse_amount(token));
    if up_to {
        (Some(currency.to_string()), None, low)
    } else {
        (Some(currency.to_string()), low, high.or(low))
    }
}

fn posting_description(html: &str) -> Option<String> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let regex = RE.get_or_init(|| {
        Regex::new(r#"(?is)<script[^>]+type=["']application/ld\+json["'][^>]*>(.*?)</script>"#)
            .unwrap()
    });
    for captures in regex.captures_iter(html) {
        let raw = captures.get(1).map(|value| value.as_str()).unwrap_or("");
        let Ok(value) = serde_json::from_str::<Value>(raw) else {
            continue;
        };
        let Some(object) = value.as_object() else {
            continue;
        };
        let is_posting = match object.get("@type") {
            Some(Value::String(kind)) => kind == "JobPosting",
            Some(Value::Array(kinds)) => {
                kinds.iter().any(|kind| kind.as_str() == Some("JobPosting"))
            }
            _ => false,
        };
        if !is_posting {
            continue;
        }
        if let Some(description) = object.get("description").and_then(Value::as_str) {
            let text = strip_html(description);
            if !text.trim().is_empty() {
                return Some(truncate_chars(text.trim(), 25_000));
            }
        }
    }
    None
}
