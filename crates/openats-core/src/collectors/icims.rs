use std::collections::HashSet;
use std::sync::OnceLock;

use async_trait::async_trait;
use chrono::NaiveDateTime;
use futures_util::future::join_all;
use regex::Regex;
use reqwest::Method;
use serde_json::Value;

use crate::collectors::helpers::{html_unescape, parse_iso_datetime, strip_html, truncate_chars};
use crate::collectors::{Collector, CollectorContext};
use crate::error::{AppError, Result};
use crate::http::{header_map, RequestOptions};
use crate::models::{AtsType, EmploymentType, Job};

const MAX_PAGES: usize = 2_000;
const DETAIL_CONCURRENCY: usize = 8;

#[derive(Debug, Clone, Copy, Default)]
pub struct IcimsCollector;

pub fn create() -> Box<dyn Collector> {
    Box::new(IcimsCollector)
}

fn json_ld_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"(?is)<script[^>]+type=["']application/ld\+json["'][^>]*>(.*?)</script>"#)
            .unwrap()
    })
}

fn job_card_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"(?is)<li[^>]+class="[^"]*iCIMS_JobCardItem[^"]*"[^>]*>(?P<body>.*?)</li>"#)
            .unwrap()
    })
}

fn job_anchor_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r#"(?is)<a[^>]+href="(?P<href>https?://[^"]*?/jobs/(?P<id>\d+)/[^"]*?/job[^"]*)"[^>]*class="[^"]*iCIMS_Anchor[^"]*"[^>]*>(?P<inner>.*?)</a>"#,
        )
        .unwrap()
    })
}

fn title_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?is)<h3[^>]*>(?P<title>.*?)</h3>").unwrap())
}

fn location_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r#"(?is)<span[^>]+class="[^"]*sr-only[^"]*field-label[^"]*"[^>]*>\s*Job Locations\s*</span>\s*<span[^>]*>\s*(?P<loc>[^<]*?)\s*</span>"#,
        )
        .unwrap()
    })
}

fn date_title_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r#"(?i)<span[^>]+title="(?P<date>\d{1,2}/\d{1,2}/\d{4}\s+\d{1,2}:\d{2}\s*(?:AM|PM)?)"#,
        )
        .unwrap()
    })
}

fn header_tag_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"(?is)<dt[^>]*>(?P<label_html>.*?)</dt>\s*<dd[^>]*>\s*<span[^>]*>(?P<value>.*?)</span>",
        )
        .unwrap()
    })
}

fn desc_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r#"(?is)<div[^>]+class="[^"]*col-xs-12[^"]*description[^"]*"[^>]*>(?P<desc>.*?)</div>"#,
        )
        .unwrap()
    })
}

fn dash_loc_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"^(?P<country>[A-Z]{2,3})-(?P<state>[A-Z0-9 ]{1,40})(?:-(?P<city>[^-].*))?$")
            .unwrap()
    })
}

fn target_url(ctx: &CollectorContext) -> String {
    ctx.company
        .url
        .as_deref()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or(&ctx.company.slug)
        .to_string()
}

fn resolve_base_url(slug: &str) -> String {
    if slug.starts_with("http://") || slug.starts_with("https://") {
        slug.trim_end_matches('/').to_string()
    } else {
        format!("https://careers-{}.icims.com", slug)
    }
}

fn company_name(base_url: &str) -> String {
    let stripped = base_url
        .strip_prefix("https://")
        .or_else(|| base_url.strip_prefix("http://"))
        .unwrap_or(base_url);
    let host = stripped.split('/').next().unwrap_or(stripped);
    if let Some(rest) = host.strip_prefix("careers-") {
        return rest.split('.').next().unwrap_or(rest).to_string();
    }
    if let Some(rest) = host.strip_prefix("uscareers-") {
        return rest.split('.').next().unwrap_or(rest).to_string();
    }
    host.split('.').next().unwrap_or(host).to_string()
}

async fn fetch_page(ctx: &CollectorContext, base_url: &str, page: usize) -> Result<String> {
    let options = RequestOptions {
        headers: header_map(&[("User-Agent", "Mozilla/5.0")]),
        params: vec![
            ("ss".to_string(), "1".to_string()),
            ("pr".to_string(), page.to_string()),
            ("in_iframe".to_string(), "1".to_string()),
        ],
        max_retries: 3,
        retry_base_delay: 1.5,
        ..Default::default()
    };
    let url = format!("{}/jobs/search", base_url);
    match ctx.client.request(Method::GET, &url, options).await {
        Ok(response) => Ok(response.text().await?),
        Err(AppError::CompanyNotFound(_)) => Err(AppError::not_found(format!(
            "iCIMS site not found: {}",
            base_url
        ))),
        Err(AppError::Status(code)) => Err(AppError::collector(format!(
            "iCIMS returned {} for {} at page={}",
            code, base_url, page
        ))),
        Err(err) => Err(err),
    }
}

fn normalize_location(raw: &str) -> String {
    let Some(captures) = dash_loc_re().captures(raw) else {
        return raw.to_string();
    };
    let city = captures.name("city").map(|m| m.as_str());
    let state = captures.name("state").map(|m| m.as_str());
    let country = captures.name("country").map(|m| m.as_str());
    let parts: Vec<&str> = [city, state, country]
        .into_iter()
        .flatten()
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .collect();
    parts.join(", ")
}

fn extract_location(card_body: &str) -> Option<String> {
    if let Some(captures) = location_re().captures(card_body) {
        let raw = strip_html(&captures["loc"]);
        if !raw.is_empty() {
            return Some(normalize_location(&raw));
        }
    }
    let mut city: Option<String> = None;
    let mut state: Option<String> = None;
    let mut country: Option<String> = None;
    for tag in header_tag_re().captures_iter(card_body) {
        let label = strip_html(&tag["label_html"]).to_lowercase();
        let value = strip_html(&tag["value"]);
        if value.is_empty() {
            continue;
        }
        if label.contains("city") {
            city = Some(value);
        } else if label.contains("state") || label.contains("province") {
            state = Some(value);
        } else if label.contains("country") {
            country = Some(value);
        }
    }
    let parts: Vec<String> = [city, state, country].into_iter().flatten().collect();
    if parts.is_empty() {
        None
    } else {
        Some(parts.join(", "))
    }
}

fn extract_posted_at(card_body: &str) -> Option<String> {
    let captures = date_title_re().captures(card_body)?;
    let raw = captures["date"].trim();
    NaiveDateTime::parse_from_str(raw, "%m/%d/%Y %I:%M %p")
        .or_else(|_| NaiveDateTime::parse_from_str(raw, "%m/%d/%Y %H:%M"))
        .ok()
        .map(|date| date.format("%Y-%m-%dT%H:%M:%S").to_string())
}

fn extract_description(card_body: &str) -> Option<String> {
    let captures = desc_re().captures(card_body)?;
    let text = strip_html(&captures["desc"]);
    if text.is_empty() {
        None
    } else {
        Some(text)
    }
}

fn extract_header_value(card_body: &str, label_match: &str) -> Option<String> {
    let needle = label_match.to_lowercase();
    for tag in header_tag_re().captures_iter(card_body) {
        if strip_html(&tag["label_html"]).to_lowercase() == needle {
            let value = strip_html(&tag["value"]);
            return if value.is_empty() { None } else { Some(value) };
        }
    }
    None
}

fn extract_requisition_id(card_body: &str) -> Option<String> {
    extract_header_value(card_body, "Requisition ID")
        .or_else(|| extract_header_value(card_body, "ID"))
}

fn parse_page(html_text: &str, base_url: &str) -> Vec<Job> {
    let mut jobs: Vec<Job> = Vec::new();
    let mut seen_in_page: HashSet<String> = HashSet::new();
    let company = company_name(base_url);
    for card in job_card_re().captures_iter(html_text) {
        let body = &card["body"];
        let Some(anchor) = job_anchor_re().captures(body) else {
            continue;
        };
        let ats_id = anchor["id"].to_string();
        if !seen_in_page.insert(ats_id.clone()) {
            continue;
        }
        let Some(title_match) = title_re().captures(&anchor["inner"]) else {
            continue;
        };
        let title = strip_html(&title_match["title"]);
        if title.is_empty() {
            continue;
        }
        let href = html_unescape(&anchor["href"]);
        let mut job = Job::new(href, title, company.clone(), AtsType::Icims, Some(ats_id));
        job.location = extract_location(body);
        job.posted_at = extract_posted_at(body);
        job.description = extract_description(body);
        job.requisition_id = extract_requisition_id(body);
        job.department = extract_header_value(body, "Category");
        jobs.push(job);
    }
    jobs
}

fn find_posting_in_node(node: &Value) -> Option<Value> {
    match node {
        Value::Object(obj) => {
            if obj.get("@type").and_then(Value::as_str) == Some("JobPosting") {
                return Some(Value::Object(obj.clone()));
            }
            if let Some(Value::Array(graph)) = obj.get("@graph") {
                for item in graph {
                    if let Value::Object(gobj) = item {
                        if gobj.get("@type").and_then(Value::as_str) == Some("JobPosting") {
                            return Some(Value::Object(gobj.clone()));
                        }
                    }
                }
            }
            None
        }
        Value::Array(items) => {
            for item in items {
                if let Some(found) = find_posting_in_node(item) {
                    return Some(found);
                }
            }
            None
        }
        _ => None,
    }
}

fn find_job_posting(html_text: &str) -> Option<Value> {
    for captures in json_ld_re().captures_iter(html_text) {
        let body = captures[1].trim();
        let Ok(data) = serde_json::from_str::<Value>(body) else {
            continue;
        };
        if let Some(found) = find_posting_in_node(&data) {
            return Some(found);
        }
    }
    None
}

fn location_from_jsonld(value: Option<&Value>) -> Option<String> {
    let candidates: Vec<&Value> = match value {
        Some(Value::Array(items)) => items.iter().collect(),
        Some(item) => vec![item],
        None => return None,
    };
    for candidate in candidates {
        let Some(obj) = candidate.as_object() else {
            continue;
        };
        let Some(address) = obj.get("address").and_then(Value::as_object) else {
            continue;
        };
        let mut parts: Vec<String> = Vec::new();
        for key in ["addressLocality", "addressRegion", "addressCountry"] {
            let Some(value) = address.get(key) else {
                continue;
            };
            let text = match value {
                Value::String(s) => s.clone(),
                Value::Number(n) => n.to_string(),
                Value::Bool(b) => b.to_string(),
                _ => continue,
            };
            let trimmed = text.trim();
            if !trimmed.is_empty() {
                parts.push(trimmed.to_string());
            }
        }
        if !parts.is_empty() {
            return Some(parts.join(", "));
        }
    }
    None
}

fn map_employment_type(raw: &str) -> Option<&'static str> {
    match raw {
        "FULL_TIME" => Some(EmploymentType::FullTime.as_str()),
        "PART_TIME" => Some(EmploymentType::PartTime.as_str()),
        "CONTRACT" | "CONTRACTOR" => Some(EmploymentType::Contract.as_str()),
        "TEMPORARY" => Some(EmploymentType::Temporary.as_str()),
        "INTERN" | "INTERNSHIP" => Some(EmploymentType::Intern.as_str()),
        _ => None,
    }
}

fn parse_jsonld_date(raw: &str) -> Option<String> {
    if let Some(parsed) = parse_iso_datetime(Some(raw)) {
        return Some(parsed);
    }
    let normalized = raw.replace('Z', "+00:00");
    for format in [
        "%Y-%m-%dT%H:%M:%S%.f",
        "%Y-%m-%dT%H:%M:%S",
        "%Y-%m-%d %H:%M:%S",
    ] {
        if let Ok(date) = NaiveDateTime::parse_from_str(&normalized, format) {
            return Some(date.format("%Y-%m-%dT%H:%M:%S").to_string());
        }
    }
    chrono::NaiveDate::parse_from_str(raw.trim(), "%Y-%m-%d")
        .ok()
        .map(|date| date.format("%Y-%m-%dT00:00:00").to_string())
}

fn apply_jsonld_to_job(job: &mut Job, html_text: &str) {
    let Some(posting) = find_job_posting(html_text) else {
        return;
    };
    if let Some(desc_html) = posting.get("description").and_then(Value::as_str) {
        if !desc_html.trim().is_empty() {
            let text = truncate_chars(&strip_html(desc_html), 25_000);
            let current_len = job.description.as_deref().map(str::len).unwrap_or(0);
            if !text.is_empty() && text.len() > current_len {
                job.description = Some(text);
            }
        }
    }
    if let Some(emp_raw) = posting.get("employmentType").and_then(Value::as_str) {
        let norm = emp_raw
            .trim()
            .to_uppercase()
            .replace('-', "_")
            .replace(' ', "_");
        if let Some(mapped) = map_employment_type(&norm) {
            let empty = job
                .employment_type
                .as_deref()
                .map(|value| value.is_empty())
                .unwrap_or(true);
            if empty {
                job.employment_type = Some(mapped.to_string());
            }
        }
    }
    let posted_empty = job
        .posted_at
        .as_deref()
        .map(|value| value.is_empty())
        .unwrap_or(true);
    if posted_empty {
        if let Some(date_raw) = posting.get("datePosted").and_then(Value::as_str) {
            if !date_raw.is_empty() {
                if let Some(parsed) = parse_jsonld_date(date_raw) {
                    job.posted_at = Some(parsed);
                }
            }
        }
    }
    let department_empty = job
        .department
        .as_deref()
        .map(|value| value.is_empty())
        .unwrap_or(true);
    if department_empty {
        if let Some(category) = posting
            .get("occupationalCategory")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            job.department = Some(category.to_string());
        }
    }
    let location_empty = job
        .location
        .as_deref()
        .map(|value| value.is_empty())
        .unwrap_or(true);
    if location_empty {
        if let Some(loc_str) = location_from_jsonld(posting.get("jobLocation")) {
            job.location = Some(loc_str);
        }
    }
}

async fn enrich_one(ctx: &CollectorContext, job: &mut Job) {
    let url = job.url.clone();
    let options = RequestOptions {
        headers: header_map(&[("User-Agent", "Mozilla/5.0")]),
        max_retries: 1,
        ..Default::default()
    };
    let response = match ctx.client.request(Method::GET, &url, options).await {
        Ok(response) => response,
        Err(_) => return,
    };
    let html_text = match response.text().await {
        Ok(text) => text,
        Err(_) => return,
    };
    apply_jsonld_to_job(job, &html_text);
}

async fn enrich_details(ctx: &CollectorContext, jobs: &mut [Job]) {
    for chunk in jobs.chunks_mut(DETAIL_CONCURRENCY) {
        let futures = chunk.iter_mut().map(|job| enrich_one(ctx, job));
        join_all(futures).await;
    }
}

#[async_trait]
impl Collector for IcimsCollector {
    fn ats(&self) -> AtsType {
        AtsType::Icims
    }

    async fn fetch(&self, ctx: &CollectorContext) -> Result<Vec<Job>> {
        let slug = target_url(ctx);
        let base_url = resolve_base_url(&slug);
        let mut seen: HashSet<String> = HashSet::new();
        let mut all_jobs: Vec<Job> = Vec::new();
        let mut reached_guard = true;
        for page_num in 0..MAX_PAGES {
            let html_text = fetch_page(ctx, &base_url, page_num).await?;
            let page_jobs = parse_page(&html_text, &base_url);
            let new_jobs: Vec<Job> = page_jobs
                .into_iter()
                .filter(|job| match &job.ats_id {
                    Some(id) => !seen.contains(id),
                    None => true,
                })
                .collect();
            if new_jobs.is_empty() {
                reached_guard = false;
                break;
            }
            for job in &new_jobs {
                if let Some(id) = &job.ats_id {
                    seen.insert(id.clone());
                }
            }
            all_jobs.extend(new_jobs);
        }
        if reached_guard {
            return Err(AppError::collector(format!(
                "iCIMS ({}) still returned new jobs after {} pages",
                base_url, MAX_PAGES
            )));
        }
        if all_jobs.is_empty() {
            return Ok(all_jobs);
        }
        if ctx.include_descriptions {
            enrich_details(ctx, &mut all_jobs).await;
        }
        Ok(all_jobs)
    }

    async fn get_description(&self, ctx: &CollectorContext, job: &Job) -> Result<Option<String>> {
        if let Some(description) = &job.description {
            if !description.is_empty() {
                return Ok(Some(description.clone()));
            }
        }
        let mut copy = job.clone();
        enrich_one(ctx, &mut copy).await;
        Ok(copy.description)
    }
}
