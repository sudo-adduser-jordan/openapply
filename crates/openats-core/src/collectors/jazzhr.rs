use std::collections::HashSet;
use std::sync::OnceLock;
use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, NaiveDate, NaiveDateTime, Utc};
use regex::Regex;
use reqwest::Method;
use scraper::{Html, Selector};
use serde_json::Value;

use crate::collectors::browser;
use crate::collectors::helpers::{parse_iso_datetime, strip_html, truncate_chars};
use crate::collectors::{Collector, CollectorContext};
use crate::error::{AppError, Result};
use crate::http::{header_map, HttpClient, RequestOptions};
use crate::models::{AtsType, EmploymentType, Job, SalaryPeriod};

const LISTING_TEMPLATE: &str = "https://{slug}.applytojob.com/apply/jobs";
const JOB_URL_TEMPLATE: &str = "https://{slug}.applytojob.com/apply/jobs/details/{id}";
const MAX_RETRIES: u32 = 3;
const RETRY_BASE_DELAY: f64 = 1.5;
#[allow(dead_code)]
const DETAIL_CONCURRENCY: usize = 8;

fn row_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"(?is)<tr\s+id="row_job_[^"]+"[^>]*>(.*?)</tr>"#).unwrap())
}

fn title_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r#"(?is)<a[^>]+class="[^"]*job_title_link[^"]*"[^>]+href="/apply/jobs/details/([A-Za-z0-9_-]+)[^"]*"[^>]*>(.*?)</a>"#,
        )
        .unwrap()
    })
}

fn dept_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"(?is)<span[^>]*class="[^"]*resumator_department[^"]*"[^>]*>(.*?)</span>"#)
            .unwrap()
    })
}

fn td_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?is)<td[^>]*>(.*?)</td>").unwrap())
}

fn jsonld_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"(?is)<script[^>]+type=["']application/ld\+json["'][^>]*>([\s\S]+?)</script>"#)
            .unwrap()
    })
}

fn blank_lines_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\n{3,}").unwrap())
}

fn truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().map(|v| v != 0.0).unwrap_or(false),
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(a)) => !a.is_empty(),
        Some(Value::Object(o)) => !o.is_empty(),
    }
}

fn py_string(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => {
            if *b {
                "True".to_string()
            } else {
                "False".to_string()
            }
        }
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

fn missing(value: &Option<String>) -> bool {
    value.as_deref().map(|s| s.is_empty()).unwrap_or(true)
}

fn number_value(value: &Value) -> Option<f64> {
    match value {
        Value::Number(number) => number.as_f64(),
        _ => None,
    }
}

fn parse_date_loose(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(parsed) = parse_iso_datetime(Some(trimmed)) {
        return Some(parsed);
    }
    let normalized = trimmed.replace('Z', "+00:00");
    if let Ok(dt) = DateTime::parse_from_rfc3339(&normalized) {
        return Some(
            dt.with_timezone(&Utc)
                .to_rfc3339_opts(chrono::SecondsFormat::Secs, false),
        );
    }
    for fmt in [
        "%Y-%m-%dT%H:%M:%S",
        "%Y-%m-%d %H:%M:%S",
        "%Y-%m-%dT%H:%M:%S%.f",
        "%Y-%m-%d %H:%M:%S%.f",
    ] {
        if let Ok(dt) = NaiveDateTime::parse_from_str(trimmed, fmt) {
            return Some(
                dt.and_utc()
                    .to_rfc3339_opts(chrono::SecondsFormat::Secs, false),
            );
        }
    }
    if let Ok(date) = NaiveDate::parse_from_str(trimmed, "%Y-%m-%d") {
        return Some(format!("{}T00:00:00Z", date.format("%Y-%m-%d")));
    }
    None
}

fn employment_type_map(norm: &str) -> Option<String> {
    let mapped = match norm {
        "FULL_TIME" => EmploymentType::FullTime,
        "PART_TIME" => EmploymentType::PartTime,
        "CONTRACT" | "CONTRACTOR" => EmploymentType::Contract,
        "TEMPORARY" => EmploymentType::Temporary,
        "INTERN" | "INTERNSHIP" => EmploymentType::Intern,
        _ => return None,
    };
    Some(mapped.as_str().to_string())
}

fn salary_period(unit: &str) -> Option<String> {
    let period = match unit.trim().to_uppercase().as_str() {
        "HOUR" | "HOURLY" => SalaryPeriod::Hour,
        "DAY" | "DAILY" => SalaryPeriod::Day,
        "WEEK" | "WEEKLY" => SalaryPeriod::Week,
        "MONTH" | "MONTHLY" => SalaryPeriod::Month,
        "YEAR" | "YEARLY" | "ANNUAL" | "ANNUALLY" => SalaryPeriod::Year,
        _ => return None,
    };
    Some(period.as_str().to_string())
}

fn format_whole_with_commas(value: f64) -> String {
    let negative = value < 0.0;
    let digits = format!("{:.0}", value.abs());
    let mut out = String::new();
    let length = digits.len();
    for (index, ch) in digits.chars().enumerate() {
        if index > 0 && (length - index) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    if negative {
        format!("-{out}")
    } else {
        out
    }
}

fn salary_from_jsonld(
    value: Option<&Value>,
) -> Option<(
    Option<f64>,
    Option<f64>,
    Option<String>,
    Option<String>,
    Option<String>,
)> {
    let object = value?.as_object()?;
    let currency = match object.get("currency") {
        Some(Value::String(raw)) => {
            let upper = raw.trim().to_uppercase();
            if upper.chars().count() <= 6 {
                Some(upper)
            } else {
                None
            }
        }
        _ => None,
    };

    let mut sal_min: Option<f64> = None;
    let mut sal_max: Option<f64> = None;
    let mut period: Option<String> = None;
    if let Some(inner) = object.get("value") {
        match inner {
            Value::Object(inner_obj) => {
                if let Some(Value::String(unit)) = inner_obj.get("unitText") {
                    period = salary_period(unit);
                }
                for key in ["minValue", "value"] {
                    if sal_min.is_none() {
                        if let Some(parsed) = inner_obj.get(key).and_then(number_value) {
                            sal_min = Some(parsed);
                        }
                    }
                }
                if let Some(parsed) = inner_obj.get("maxValue").and_then(number_value) {
                    sal_max = Some(parsed);
                }
            }
            Value::Number(_) => {
                sal_min = number_value(inner);
            }
            _ => {}
        }
    }
    if sal_max.is_none() && sal_min.is_some() {
        sal_max = sal_min;
    }

    let currency_prefix = currency.as_deref().filter(|value| !value.is_empty());
    let mut summary: Option<String> = None;
    if sal_min.is_some() || sal_max.is_some() {
        if sal_min.is_some() && sal_min == sal_max {
            let formatted = format_whole_with_commas(sal_min.unwrap());
            summary = Some(match currency_prefix {
                Some(currency_value) => format!("{currency_value} {formatted}"),
                None => formatted,
            });
        } else {
            let min_part = sal_min.map(format_whole_with_commas).unwrap_or_default();
            let max_part = sal_max.map(format_whole_with_commas).unwrap_or_default();
            let base = match currency_prefix {
                Some(currency_value) => format!("{currency_value} {min_part}–{max_part}"),
                None => format!("{min_part}–{max_part}"),
            };
            summary = Some(match &period {
                Some(period_value) if !period_value.is_empty() => {
                    format!("{base} / {}", period_value.to_lowercase())
                }
                _ => base,
            });
        }
    }
    if sal_min.is_none() && currency.is_none() {
        return None;
    }
    Some((sal_min, sal_max, currency, period, summary))
}

fn location_from_jsonld(value: Option<&Value>) -> Option<String> {
    let value = value?;
    let candidates: Vec<&Value> = match value {
        Value::Array(items) => items.iter().collect(),
        _ => vec![value],
    };
    for candidate in candidates {
        let Some(candidate_obj) = candidate.as_object() else {
            continue;
        };
        let Some(address) = candidate_obj.get("address").and_then(Value::as_object) else {
            continue;
        };
        let mut parts = Vec::new();
        for key in ["addressLocality", "addressRegion", "addressCountry"] {
            if let Some(field) = address.get(key) {
                if truthy(Some(field)) {
                    let text = py_string(field);
                    let trimmed = text.trim();
                    if !trimmed.is_empty() {
                        parts.push(trimmed.to_string());
                    }
                }
            }
        }
        let joined = parts.join(", ");
        if !joined.is_empty() {
            return Some(joined);
        }
    }
    None
}

fn find_posting_in_value(node: &Value) -> Option<&Value> {
    match node {
        Value::Object(map) => {
            if map.get("@type").and_then(Value::as_str) == Some("JobPosting") {
                return Some(node);
            }
            if let Some(Value::Array(graph)) = map.get("@graph") {
                for item in graph {
                    if item.is_object()
                        && item.get("@type").and_then(Value::as_str) == Some("JobPosting")
                    {
                        return Some(item);
                    }
                }
            }
            None
        }
        Value::Array(items) => items.iter().find_map(find_posting_in_value),
        _ => None,
    }
}

fn find_job_posting(html_text: &str) -> Option<Value> {
    for captures in jsonld_re().captures_iter(html_text) {
        let body = captures.get(1).map(|m| m.as_str()).unwrap_or("").trim();
        let Ok(data) = serde_json::from_str::<Value>(body) else {
            continue;
        };
        if let Some(found) = find_posting_in_value(&data) {
            return Some(found.clone());
        }
    }
    None
}

fn description_from_html(html_text: &str) -> Option<String> {
    let document = Html::parse_document(html_text);
    let selector = Selector::parse("div.job_description").ok()?;
    let div = document.select(&selector).next()?;
    let raw = div
        .text()
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    let cleaned = blank_lines_re().replace_all(&raw, "\n\n");
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn apply_jsonld_to_job(job: &mut Job, html_text: &str) {
    let Some(posting_value) = find_job_posting(html_text) else {
        if missing(&job.description) {
            if let Some(fallback) = description_from_html(html_text) {
                job.description = Some(truncate_chars(&fallback, 25_000));
            }
        }
        return;
    };
    let Some(posting) = posting_value.as_object() else {
        return;
    };

    if missing(&job.description) {
        if let Some(Value::String(desc_html)) = posting.get("description") {
            if !desc_html.trim().is_empty() {
                let stripped = strip_html(desc_html);
                job.description = if stripped.is_empty() {
                    None
                } else {
                    Some(truncate_chars(&stripped, 25_000))
                };
            }
        }
    }

    if let Some(Value::String(emp_raw)) = posting.get("employmentType") {
        let norm = emp_raw
            .trim()
            .to_uppercase()
            .replace('-', "_")
            .replace(' ', "_");
        if let Some(mapped) = employment_type_map(&norm) {
            if missing(&job.employment_type) {
                job.employment_type = Some(mapped);
            }
        }
    }

    if missing(&job.posted_at) {
        if let Some(Value::String(date_raw)) = posting.get("datePosted") {
            if !date_raw.is_empty() {
                if let Some(parsed) = parse_date_loose(date_raw) {
                    job.posted_at = Some(parsed);
                }
            }
        }
    }

    if missing(&job.requisition_id) {
        if let Some(Value::String(code)) = posting.get("uniqueJobCode") {
            let trimmed = code.trim();
            if !trimmed.is_empty() {
                job.requisition_id = Some(trimmed.to_string());
            }
        }
    }

    if missing(&job.location) {
        if let Some(location) = location_from_jsonld(posting.get("jobLocation")) {
            job.location = Some(location);
        }
    }

    if let Some((sal_min, sal_max, currency, period, summary)) =
        salary_from_jsonld(posting.get("baseSalary"))
    {
        if sal_min.is_some() && job.salary_min.is_none() {
            job.salary_min = sal_min;
        }
        if sal_max.is_some() && job.salary_max.is_none() {
            job.salary_max = sal_max;
        }
        if let Some(currency_value) = currency {
            if !currency_value.is_empty() && missing(&job.salary_currency) {
                job.salary_currency = Some(currency_value);
            }
        }
        if let Some(period_value) = period {
            if !period_value.is_empty() && missing(&job.salary_period) {
                job.salary_period = Some(period_value);
            }
        }
        if let Some(summary_value) = summary {
            if !summary_value.is_empty() && missing(&job.salary_summary) {
                job.salary_summary = Some(summary_value);
            }
        }
    }
}

fn extract_location(row_body: &str) -> Option<String> {
    let tds: Vec<&str> = td_re()
        .captures_iter(row_body)
        .filter_map(|captures| captures.get(1).map(|m| m.as_str()))
        .collect();
    if tds.len() < 2 {
        return None;
    }
    let location = strip_html(tds[tds.len() - 1]);
    if location.is_empty() {
        None
    } else {
        Some(location)
    }
}

fn parse_listing(html_text: &str, slug: &str) -> Vec<Job> {
    let mut jobs = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for row in row_re().captures_iter(html_text) {
        let body = row.get(1).map(|m| m.as_str()).unwrap_or("");
        let Some(title_captures) = title_re().captures(body) else {
            continue;
        };
        let ats_id = title_captures
            .get(1)
            .map(|m| m.as_str())
            .unwrap_or("")
            .to_string();
        if !seen.insert(ats_id.clone()) {
            continue;
        }
        let title = strip_html(title_captures.get(2).map(|m| m.as_str()).unwrap_or(""));
        if title.is_empty() {
            continue;
        }
        let department = dept_re()
            .captures(body)
            .and_then(|captures| captures.get(1))
            .map(|m| strip_html(m.as_str()))
            .filter(|name| !name.is_empty());
        let location = extract_location(body);
        let url = JOB_URL_TEMPLATE
            .replace("{slug}", slug)
            .replace("{id}", &ats_id);
        let mut job = Job::new(url, title, slug, AtsType::Jazzhr, Some(ats_id));
        job.location = location;
        job.department = department;
        job.posted_at = None;
        jobs.push(job);
    }
    jobs
}

async fn enrich_detail(client: &HttpClient, job: &mut Job) {
    let url = job.url.clone();
    let response = match client
        .request(
            Method::GET,
            &url,
            RequestOptions {
                headers: header_map(&[("User-Agent", "Mozilla/5.0")]),
                max_retries: 1,
                allow_not_found: true,
                ..Default::default()
            },
        )
        .await
    {
        Ok(response) => response,
        Err(_) => return,
    };
    if response.status().as_u16() != 200 {
        return;
    }
    let html = match response.text().await {
        Ok(html) => html,
        Err(_) => return,
    };
    apply_jsonld_to_job(job, &html);
}

async fn enrich_all(client: &HttpClient, jobs: &mut [Job]) {
    for job in jobs.iter_mut() {
        enrich_detail(client, job).await;
    }
}

enum ListingOutcome {
    Text(String),
    Blocked,
}

async fn fetch_via_httpx(ctx: &CollectorContext, slug: &str) -> Result<ListingOutcome> {
    let url = LISTING_TEMPLATE.replace("{slug}", slug);
    let client = ctx.client.inner();
    for attempt in 1..=MAX_RETRIES {
        let sent = client
            .get(&url)
            .header("User-Agent", "Mozilla/5.0")
            .timeout(ctx.timeout)
            .send()
            .await;
        let response = match sent {
            Ok(response) => response,
            Err(err) => {
                if attempt == MAX_RETRIES {
                    return Err(AppError::collector(format!(
                        "JazzHR fetch failed for {slug}: {err}"
                    )));
                }
                tokio::time::sleep(Duration::from_secs_f64(RETRY_BASE_DELAY * attempt as f64))
                    .await;
                continue;
            }
        };
        let status = response.status().as_u16();
        if status == 404 {
            return Err(AppError::not_found(format!(
                "JazzHR tenant not found: {slug}"
            )));
        }
        if status == 403 {
            return Ok(ListingOutcome::Blocked);
        }
        if status == 200 {
            let text = response.text().await.map_err(|err| {
                AppError::collector(format!("JazzHR fetch failed for {slug}: {err}"))
            })?;
            return Ok(ListingOutcome::Text(text));
        }
        if status == 429 || (500..600).contains(&status) {
            if attempt == MAX_RETRIES {
                return Err(AppError::collector(format!(
                    "JazzHR ({slug}) returned {status} after {MAX_RETRIES} retries"
                )));
            }
            let retry_after = response
                .headers()
                .get("Retry-After")
                .and_then(|value| value.to_str().ok())
                .map(|value| value.to_string());
            let delay = retry_after
                .filter(|value| !value.is_empty() && value.chars().all(|c| c.is_ascii_digit()))
                .and_then(|value| value.parse::<f64>().ok())
                .unwrap_or_else(|| RETRY_BASE_DELAY * 2_f64.powi(attempt as i32));
            tokio::time::sleep(Duration::from_secs_f64(delay)).await;
            continue;
        }
        return Err(AppError::collector(format!(
            "JazzHR ({slug}) returned {status}"
        )));
    }
    Err(AppError::collector(format!(
        "JazzHR ({slug}) exhausted retries"
    )))
}

async fn fetch_via_fallback(ctx: &CollectorContext, slug: &str) -> Result<String> {
    // httpcloak is not available in the Rust port; the shared HttpClient is
    // the documented fallback attempt against the same listing endpoint.
    let url = LISTING_TEMPLATE.replace("{slug}", slug);
    let response = ctx
        .client
        .request(
            Method::GET,
            &url,
            RequestOptions {
                headers: header_map(&[("User-Agent", "Mozilla/5.0")]),
                max_retries: MAX_RETRIES,
                retry_base_delay: RETRY_BASE_DELAY,
                allow_not_found: true,
                ..Default::default()
            },
        )
        .await
        .map_err(|err| match err {
            AppError::Status(403) => AppError::collector(format!(
                "JazzHR ({slug}) blocked by WAF (403); set client_kind='httpcloak' to bypass"
            )),
            AppError::Collector(message) if message.contains("403") => {
                AppError::collector(format!(
                    "JazzHR ({slug}) blocked by WAF (403); set client_kind='httpcloak' to bypass"
                ))
            }
            AppError::CompanyNotFound(_) => {
                AppError::not_found(format!("JazzHR tenant not found: {slug}"))
            }
            AppError::Status(code) => {
                AppError::collector(format!("JazzHR ({slug}) httpcloak returned {code}"))
            }
            other => AppError::collector(format!("JazzHR ({slug}) httpcloak failed: {other}")),
        })?;
    let status = response.status().as_u16();
    if status == 404 {
        return Err(AppError::not_found(format!(
            "JazzHR tenant not found: {slug}"
        )));
    }
    if status != 200 {
        return Err(AppError::collector(format!(
            "JazzHR ({slug}) httpcloak returned {status}"
        )));
    }
    response
        .text()
        .await
        .map_err(|err| AppError::collector(format!("JazzHR ({slug}) httpcloak failed: {err}")))
}

#[derive(Debug, Clone, Copy)]
pub struct JazzHrCollector;

#[async_trait]
impl Collector for JazzHrCollector {
    fn ats(&self) -> AtsType {
        AtsType::Jazzhr
    }

    async fn fetch(&self, ctx: &CollectorContext) -> Result<Vec<Job>> {
        let slug = ctx.company.slug.as_str();
        let outcome = fetch_via_httpx(ctx, slug).await?;
        let (html_text, enriched_path) = match outcome {
            ListingOutcome::Text(text) => (text, true),
            ListingOutcome::Blocked => {
                let text = if browser::browser_is_enabled() {
                    let url = LISTING_TEMPLATE.replace("{slug}", slug);
                    browser::fetch_page_html(&ctx.browser, "JazzHR", &url, ctx.timeout).await?
                } else {
                    fetch_via_fallback(ctx, slug).await?
                };
                (text, false)
            }
        };
        let mut jobs = parse_listing(&html_text, slug);
        if enriched_path && ctx.include_descriptions && !jobs.is_empty() {
            enrich_all(&ctx.client, &mut jobs).await;
        }
        Ok(jobs)
    }

    async fn get_description(&self, ctx: &CollectorContext, job: &Job) -> Result<Option<String>> {
        if job
            .description
            .as_deref()
            .map(|description| !description.is_empty())
            .unwrap_or(false)
        {
            return Ok(job.description.clone());
        }
        let mut copy = job.clone();
        enrich_detail(&ctx.client, &mut copy).await;
        Ok(copy.description)
    }
}

pub fn create() -> Box<dyn Collector> {
    Box::new(JazzHrCollector)
}
