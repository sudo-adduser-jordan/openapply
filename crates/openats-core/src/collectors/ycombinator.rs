use async_trait::async_trait;
use futures_util::future::join_all;
use regex::Regex;
use serde_json::{Map, Value};
use std::collections::HashSet;
use std::sync::OnceLock;

use crate::collectors::helpers::{html_unescape, truncate_chars};
use crate::collectors::{Collector, CollectorContext};
use crate::error::{AppError, Result};
use crate::http::{header_map, HttpClient, RequestOptions};
use crate::models::{AtsType, Job};

const WEB_HOST: &str = "https://www.ycombinator.com";
const COMPANIES_API: &str = "https://api.ycombinator.com/v0.1/companies";
const COMPANY_PAGE_TEMPLATE: &str = "https://www.ycombinator.com/companies/{slug}";
const MAX_CONCURRENCY: usize = 4;
const MAX_RETRIES: u32 = 3;
const RETRY_BASE_DELAY: f64 = 1.5;
const DEFAULT_MAX_COMPANY_PAGES: usize = 1_000;

struct Patterns {
    salary_range: Regex,
    single_salary: Regex,
    relative: Regex,
    tag: Regex,
    link: Regex,
    markdown: Regex,
    horiz: Regex,
}

fn patterns() -> &'static Patterns {
    static PATTERNS: OnceLock<Patterns> = OnceLock::new();
    PATTERNS.get_or_init(|| Patterns {
        salary_range: Regex::new(
            r"\$(\d+(?:\.\d+)?)\s*([KMm])?\s*(?:-|–|to)\s*\$?(\d+(?:\.\d+)?)\s*([KMm])?",
        )
        .unwrap(),
        single_salary: Regex::new(r"\$(\d+(?:\.\d+)?)\s*([KMm])?").unwrap(),
        relative: Regex::new(r"(?i)^\s*(\d+)\s*(minute|hour|day|week|month|year)s?\s*$").unwrap(),
        tag: Regex::new(r"<[^>]+>").unwrap(),
        link: Regex::new(r"\[([^\]]+)\]\([^)]+\)").unwrap(),
        markdown: Regex::new(r"[*_`#>]+").unwrap(),
        horiz: Regex::new(r"[ \t\r\f\v]+").unwrap(),
    })
}

#[derive(Debug, Clone, Copy, Default)]
pub struct YCombinatorCollector;

pub fn create() -> Box<dyn Collector> {
    Box::new(YCombinatorCollector)
}

fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().map(|v| v != 0.0).unwrap_or(false),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

fn py_str_or_empty(value: Option<&Value>) -> String {
    match value {
        Some(v) if truthy(v) => match v {
            Value::String(s) => s.clone(),
            Value::Number(n) => n.to_string(),
            Value::Bool(b) => {
                if *b {
                    "True".to_string()
                } else {
                    "False".to_string()
                }
            }
            _ => String::new(),
        },
        _ => String::new(),
    }
}

fn py_int(value: Option<&Value>) -> i64 {
    match value {
        Some(Value::Number(n)) => n
            .as_i64()
            .or_else(|| n.as_f64().map(|v| v as i64))
            .unwrap_or(0),
        Some(Value::String(s)) => s.trim().parse::<i64>().unwrap_or(0),
        Some(Value::Bool(b)) => {
            if *b {
                1
            } else {
                0
            }
        }
        _ => 0,
    }
}

fn extract_balanced_array<'a>(text: &'a str, marker: &str) -> Option<&'a str> {
    let idx = text.find(marker)?;
    let after_marker = idx + marker.len();
    let rel = text[after_marker..].find('[')?;
    let bracket = after_marker + rel;
    let bytes = text.as_bytes();
    let mut depth: i64 = 0;
    let mut in_str = false;
    let mut escape = false;
    for i in bracket..bytes.len() {
        let c = bytes[i];
        if escape {
            escape = false;
            continue;
        }
        if c == b'\\' && in_str {
            escape = true;
            continue;
        }
        if c == b'"' {
            in_str = !in_str;
            continue;
        }
        if in_str {
            continue;
        }
        if c == b'[' {
            depth += 1;
        } else if c == b']' {
            depth -= 1;
            if depth == 0 {
                return Some(&text[bracket..=i]);
            }
        }
    }
    None
}

fn scale_amount(num: &str, suffix: Option<&str>) -> Option<f64> {
    let value = num.parse::<f64>().ok()?;
    let suffix = match suffix {
        Some(s) if !s.is_empty() => s.to_lowercase(),
        _ => return Some(value),
    };
    match suffix.as_str() {
        "k" => Some(value * 1_000.0),
        "m" => Some(value * 1_000_000.0),
        _ => Some(value),
    }
}

fn parse_salary_range(raw: Option<&Value>) -> (Option<f64>, Option<f64>, Option<String>) {
    let raw = match raw.and_then(Value::as_str) {
        Some(s) if !s.trim().is_empty() => s,
        _ => return (None, None, None),
    };
    let pats = patterns();
    if let Some(caps) = pats.salary_range.captures(raw) {
        let lo = scale_amount(
            caps.get(1).map(|m| m.as_str()).unwrap_or(""),
            caps.get(2).map(|m| m.as_str()),
        );
        let hi_suffix = caps
            .get(4)
            .map(|m| m.as_str())
            .or_else(|| caps.get(2).map(|m| m.as_str()));
        let hi = scale_amount(caps.get(3).map(|m| m.as_str()).unwrap_or(""), hi_suffix);
        let lo_truthy = lo.map(|v| v != 0.0).unwrap_or(false);
        let hi_truthy = hi.map(|v| v != 0.0).unwrap_or(false);
        if lo_truthy || hi_truthy {
            return (lo, hi, Some("USD".to_string()));
        }
    }
    if let Some(caps) = pats.single_salary.captures(raw) {
        let amount = scale_amount(
            caps.get(1).map(|m| m.as_str()).unwrap_or(""),
            caps.get(2).map(|m| m.as_str()),
        );
        if amount.map(|v| v != 0.0).unwrap_or(false) {
            return (amount, amount, Some("USD".to_string()));
        }
    }
    (None, None, None)
}

fn employment_from_type(raw: Option<&Value>) -> Option<String> {
    let value = raw?.as_str()?.to_lowercase();
    let mapped = match value.as_str() {
        "full-time" => "FULL_TIME",
        "part-time" => "PART_TIME",
        "internship" => "INTERN",
        "intern" => "INTERN",
        "contract" => "CONTRACT",
        "contractor" => "CONTRACT",
        "temporary" => "TEMPORARY",
        _ => return None,
    };
    Some(mapped.to_string())
}

fn clean_description_text(value: &str) -> String {
    let pats = patterns();
    let mut text = html_unescape(value);
    text = pats.tag.replace_all(&text, " ").into_owned();
    text = pats.link.replace_all(&text, "${1}").into_owned();
    text = pats.markdown.replace_all(&text, "").into_owned();
    text = pats.horiz.replace_all(&text, " ").into_owned();
    text.trim().to_string()
}

fn compose_description(item: &Map<String, Value>) -> Option<String> {
    let mut parts: Vec<String> = Vec::new();
    for key in [
        "description",
        "descriptionPlain",
        "aboutRole",
        "responsibilities",
        "requirements",
        "companyOneLiner",
    ] {
        match item.get(key) {
            Some(Value::String(s)) if !s.trim().is_empty() => {
                parts.push(clean_description_text(s));
            }
            Some(Value::Array(items)) => {
                let cleaned: Vec<String> = items
                    .iter()
                    .filter_map(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
                    .map(clean_description_text)
                    .collect();
                if !cleaned.is_empty() {
                    parts.push(cleaned.join("\n"));
                }
            }
            _ => {}
        }
    }
    let text = parts
        .iter()
        .filter(|p| !p.is_empty())
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join("\n\n");
    let text = text.trim().to_string();
    if text.is_empty() {
        return None;
    }
    let truncated = truncate_chars(&text, 25_000);
    if truncated.is_empty() {
        None
    } else {
        Some(truncated)
    }
}

fn parse_relative_age(raw: Option<&Value>) -> Option<String> {
    let raw = raw?.as_str()?;
    if raw.trim().is_empty() {
        return None;
    }
    let pats = patterns();
    let caps = pats.relative.captures(raw)?;
    let n: i64 = caps.get(1)?.as_str().parse().ok()?;
    let unit = caps.get(2)?.as_str().to_lowercase();
    let seconds_per = match unit.as_str() {
        "minute" => 60,
        "hour" => 60 * 60,
        "day" => 60 * 60 * 24,
        "week" => 60 * 60 * 24 * 7,
        "month" => 60 * 60 * 24 * 30,
        "year" => 60 * 60 * 24 * 365,
        _ => 0,
    };
    let delta = n.checked_mul(seconds_per)?;
    if delta <= 0 {
        return None;
    }
    let now = chrono::Utc::now();
    let target = now - chrono::Duration::seconds(delta);
    Some(target.to_rfc3339_opts(chrono::SecondsFormat::Secs, false))
}

fn raw_field_included(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        _ => true,
    }
}

fn parse_posting(item: &Map<String, Value>, slug: &str) -> Option<Job> {
    let ats_id = py_str_or_empty(item.get("id")).trim().to_string();
    let title = item
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let url_path = item
        .get("url")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    if ats_id.is_empty() || title.is_empty() || url_path.is_empty() {
        return None;
    }

    let job_url = if url_path.starts_with("http") {
        url_path
    } else {
        format!("{WEB_HOST}{url_path}")
    };
    let company_raw = match item
        .get("companyName")
        .filter(|v| truthy(v))
        .and_then(Value::as_str)
    {
        Some(name) => name.to_string(),
        None => slug.to_string(),
    };
    let company = company_raw.trim().to_string();
    let location = item
        .get("location")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let location = if location.is_empty() {
        None
    } else {
        Some(location)
    };

    let (salary_min, salary_max, salary_currency) = parse_salary_range(item.get("salaryRange"));
    let employment_type = employment_from_type(item.get("type"));
    let posted_at = parse_relative_age(item.get("createdAt"));

    let mut raw = Map::new();
    for key in [
        "role",
        "prettyRole",
        "roleSpecificType",
        "minSchoolYear",
        "visa",
        "skills",
        "equityRange",
        "companyBatchName",
        "lastActive",
        "askUs",
    ] {
        if let Some(value) = item.get(key) {
            if raw_field_included(value) {
                raw.insert(key.to_string(), value.clone());
            }
        }
    }

    let description = compose_description(item);

    let mut job = Job::new(job_url, title, company, AtsType::Ycombinator, Some(ats_id));
    job.location = location;
    job.salary_currency = salary_currency.clone();
    job.salary_period = if salary_currency.is_some() {
        Some("YEAR".to_string())
    } else {
        None
    };
    job.salary_min = salary_min;
    job.salary_max = salary_max;
    job.employment_type = employment_type;
    job.department = match item.get("prettyRole") {
        Some(Value::String(s)) => Some(s.clone()),
        _ => None,
    };
    job.description = description;
    job.posted_at = posted_at;
    job.raw = if raw.is_empty() {
        None
    } else {
        Some(Value::Object(raw))
    };
    Some(job)
}

async fn request_json(
    client: &HttpClient,
    url: &str,
    params: Vec<(String, String)>,
) -> Result<Map<String, Value>> {
    let response = client
        .request(
            reqwest::Method::GET,
            url,
            RequestOptions {
                headers: header_map(&[
                    ("User-Agent", "Mozilla/5.0"),
                    ("Accept", "application/json"),
                ]),
                params,
                max_retries: MAX_RETRIES,
                retry_base_delay: RETRY_BASE_DELAY,
                retryable_statuses: vec![429],
                ..Default::default()
            },
        )
        .await?;
    let payload: Value = response
        .json()
        .await
        .map_err(|e| AppError::Collector(format!("YC api returned non-JSON for {url}: {e}")))?;
    match payload {
        Value::Object(map) => Ok(map),
        _ => Err(AppError::Collector(format!(
            "YC api returned non-object JSON for {url}"
        ))),
    }
}

async fn request_html(client: &HttpClient, url: &str) -> Result<String> {
    let response = client
        .request(
            reqwest::Method::GET,
            url,
            RequestOptions {
                headers: header_map(&[("User-Agent", "Mozilla/5.0"), ("Accept", "text/html,*/*")]),
                max_retries: MAX_RETRIES,
                retry_base_delay: RETRY_BASE_DELAY,
                retryable_statuses: vec![429],
                allow_not_found: true,
                ..Default::default()
            },
        )
        .await?;
    if response.status().as_u16() == 404 {
        return Ok(String::new());
    }
    Ok(response.text().await?)
}

async fn list_hiring_company_slugs(client: &HttpClient) -> Result<Vec<String>> {
    let mut slugs: Vec<String> = Vec::new();
    let mut seen_slugs: HashSet<String> = HashSet::new();
    let mut page = 1usize;
    while page <= DEFAULT_MAX_COMPANY_PAGES {
        let params = vec![("page".to_string(), page.to_string())];
        let payload = request_json(client, COMPANIES_API, params).await?;
        let companies = payload
            .get("companies")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        if companies.is_empty() {
            break;
        }
        let mut new_count = 0usize;
        for company in companies {
            let Some(object) = company.as_object() else {
                continue;
            };
            let Some(slug) = object
                .get("slug")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            let is_hiring = object
                .get("badges")
                .and_then(Value::as_array)
                .map(|badges| {
                    badges
                        .iter()
                        .any(|badge| badge.as_str() == Some("isHiring"))
                })
                .unwrap_or(false);
            if seen_slugs.insert(slug.to_string()) {
                new_count += 1;
                if is_hiring {
                    slugs.push(slug.to_string());
                }
            }
        }
        let total_pages = payload
            .get("totalPages")
            .map(|v| py_int(Some(v)))
            .unwrap_or(0);
        let next_page_truthy = payload.get("nextPage").map(truthy).unwrap_or(false);
        if !next_page_truthy && total_pages == 0 && new_count == 0 {
            break;
        }
        if total_pages != 0 && page as i64 >= total_pages {
            break;
        }
        page += 1;
    }
    Ok(slugs)
}

async fn fetch_company_jobs(client: &HttpClient, slug: &str) -> Result<Vec<Job>> {
    let url = COMPANY_PAGE_TEMPLATE.replace("{slug}", slug);
    let text = request_html(client, &url).await?;
    let decoded = html_unescape(&text);
    let Some(raw_array) = extract_balanced_array(&decoded, "\"jobPostings\":") else {
        return Ok(Vec::new());
    };
    let postings: Value = match serde_json::from_str(raw_array) {
        Ok(value) => value,
        Err(_) => return Ok(Vec::new()),
    };
    let Some(items) = postings.as_array() else {
        return Ok(Vec::new());
    };
    let mut jobs = Vec::new();
    for item in items {
        let Some(obj) = item.as_object() else {
            continue;
        };
        if let Some(job) = parse_posting(obj, slug) {
            jobs.push(job);
        }
    }
    Ok(jobs)
}

#[async_trait]
impl Collector for YCombinatorCollector {
    fn ats(&self) -> AtsType {
        AtsType::Ycombinator
    }

    async fn fetch(&self, ctx: &CollectorContext) -> Result<Vec<Job>> {
        let slugs = list_hiring_company_slugs(&ctx.client).await?;
        let mut seen: HashSet<String> = HashSet::new();
        let mut jobs: Vec<Job> = Vec::new();

        for chunk in slugs.chunks(MAX_CONCURRENCY) {
            let futures = chunk
                .iter()
                .map(|slug| fetch_company_jobs(&ctx.client, slug));
            let results = join_all(futures).await;
            for result in results {
                let company_jobs = result?;
                for job in company_jobs {
                    let Some(ats_id) = job.ats_id.clone() else {
                        continue;
                    };
                    if seen.contains(&ats_id) {
                        continue;
                    }
                    seen.insert(ats_id);
                    jobs.push(job);
                }
            }
        }
        Ok(jobs)
    }
}
