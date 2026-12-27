use std::collections::{HashMap, HashSet};
use std::time::Duration;

use async_trait::async_trait;
use futures_util::future::join_all;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use reqwest::Method;
use serde_json::{Map, Value};

use crate::collectors::helpers::{parse_iso_datetime, truncate_chars, value_to_string};
use crate::collectors::{Collector, CollectorContext};
use crate::error::{AppError, Result};
use crate::http::{header_map, RequestOptions};
use crate::models::{AtsType, EmploymentType, Job};

const BASE_URL: &str = "https://jobs.apple.com";
const CSRF_URL: &str = "https://jobs.apple.com/api/v1/CSRFToken";
const SEARCH_URL: &str = "https://jobs.apple.com/api/v1/search";
const PAGE_SIZE: usize = 20;
const MAX_RETRIES: usize = 3;
const RETRY_BASE_DELAY: f64 = 1.0;
const DETAIL_CONCURRENCY: usize = 25;
const DETAIL_TIMEOUT_S: f64 = 10.0;

#[derive(Debug, Clone, Copy, Default)]
pub struct AppleCollector;

pub fn create() -> Box<dyn Collector> {
    Box::new(AppleCollector)
}

fn is_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().map(|f| f != 0.0).unwrap_or(true),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

fn is_meaningful(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().map(|f| f != 0.0).unwrap_or(true),
        Value::Object(_) => true,
    }
}

fn first_truthy_string(item: &Value, keys: &[&str]) -> Option<String> {
    let obj = item.as_object()?;
    for key in keys {
        let Some(value) = obj.get(*key) else {
            continue;
        };
        if is_truthy(value) {
            if let Some(text) = value_to_string(Some(value)) {
                if !text.is_empty() {
                    return Some(text);
                }
            }
        }
    }
    None
}

fn apple_headers(csrf: Option<&str>, cookie: Option<&str>) -> HeaderMap {
    let mut headers = header_map(&[
        ("User-Agent", "Mozilla/5.0"),
        ("Accept", "application/json"),
        ("Origin", BASE_URL),
        ("Referer", "https://jobs.apple.com/en-us/search"),
    ]);
    if let Some(token) = csrf {
        if let Ok(value) = HeaderValue::from_str(token) {
            headers.insert(HeaderName::from_static("x-apple-csrf-token"), value);
        }
    }
    if let Some(cookie) = cookie {
        if let Ok(value) = HeaderValue::from_str(cookie) {
            headers.insert(HeaderName::from_static("cookie"), value);
        }
    }
    headers
}

fn decode_locations(item: &Value) -> Vec<String> {
    let locs_value = item
        .get("locations")
        .filter(|value| is_truthy(*value))
        .or_else(|| item.get("locationsList").filter(|value| is_truthy(*value)));
    let mut out: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    if let Some(Value::Array(entries)) = locs_value {
        for entry in entries {
            let label: Option<String> = if let Some(obj) = entry.as_object() {
                let name = obj
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim()
                    .to_string();
                if !name.is_empty() {
                    Some(name)
                } else {
                    let parts: Vec<String> = ["city", "stateProvince", "countryName"]
                        .iter()
                        .filter_map(|key| {
                            obj.get(*key)
                                .and_then(Value::as_str)
                                .map(str::trim)
                                .filter(|part| !part.is_empty())
                                .map(str::to_string)
                        })
                        .collect();
                    if parts.is_empty() {
                        None
                    } else {
                        Some(parts.join(", "))
                    }
                }
            } else if let Some(text) = entry.as_str() {
                let trimmed = text.trim();
                if trimmed.is_empty() {
                    None
                } else {
                    Some(trimmed.to_string())
                }
            } else {
                None
            };
            if let Some(label) = label {
                if !label.is_empty() && seen.insert(label.clone()) {
                    out.push(label);
                }
            }
        }
    }
    if out.is_empty() {
        if let Some(location) = item.get("location").and_then(Value::as_str) {
            let trimmed = location.trim();
            if !trimmed.is_empty() {
                out.push(trimmed.to_string());
            }
        }
    }
    out
}

fn parse_job(item: &Value) -> Vec<Job> {
    let req_id = first_truthy_string(item, &["reqId", "id"]).unwrap_or_default();
    let position_id = first_truthy_string(item, &["positionId", "id"]).unwrap_or_default();
    let slug = first_truthy_string(item, &["transformedPostingTitle", "titleSlug"])
        .unwrap_or_else(|| "role".to_string());
    let url = format!("{}/en-us/details/{}/{}", BASE_URL, position_id, slug);
    let title = first_truthy_string(item, &["postingTitle", "title"])
        .unwrap_or_else(|| "Untitled".to_string());
    let description = item
        .get("jobSummary")
        .filter(|value| is_truthy(*value))
        .and_then(Value::as_str)
        .map(str::to_string);
    let employment_type = item
        .get("standardWeeklyHours")
        .and_then(Value::as_f64)
        .filter(|hours| *hours > 0.0)
        .map(|hours| {
            if hours >= 30.0 {
                EmploymentType::FullTime.as_str().to_string()
            } else {
                EmploymentType::PartTime.as_str().to_string()
            }
        });
    let posted_at = parse_iso_datetime(item.get("postDateInGMT").and_then(Value::as_str))
        .or_else(|| parse_iso_datetime(item.get("postedDate").and_then(Value::as_str)));
    let is_remote = item.get("homeOffice").and_then(Value::as_bool);
    let mut locations: Vec<Option<String>> = decode_locations(item).into_iter().map(Some).collect();
    if locations.is_empty() {
        locations.push(None);
    }
    let raw_keys = [
        "type",
        "managedPipelineRole",
        "isMultiLocation",
        "postExternal",
        "minimumQualifications",
        "preferredQualifications",
        "education",
        "keyQualifications",
    ];
    let mut raw_base = Map::new();
    for key in raw_keys {
        if let Some(value) = item.get(key) {
            if is_meaningful(value) {
                raw_base.insert(key.to_string(), value.clone());
            }
        }
    }
    let team_name = item
        .get("team")
        .and_then(|team| {
            team.as_str()
                .map(str::to_string)
                .or_else(|| team.get("name").and_then(Value::as_str).map(str::to_string))
        })
        .filter(|name| !name.trim().is_empty());
    if let Some(team) = item.get("team") {
        if team.is_object() {
            raw_base.insert("team".to_string(), team.clone());
        }
    }
    let commitment = item
        .get("standardWeeklyHours")
        .and_then(Value::as_f64)
        .filter(|hours| *hours > 0.0)
        .map(|hours| format!("{}h/week", hours as i64));
    let multiple = locations.len() > 1;
    let all_locations: Vec<Value> = locations
        .iter()
        .filter_map(|location| location.clone())
        .map(Value::String)
        .collect();
    let mut rows: Vec<Job> = Vec::new();
    for (idx, loc) in locations.iter().enumerate() {
        let ats_id = if !multiple || idx == 0 {
            position_id.clone()
        } else {
            format!("{}@loc{}", position_id, idx)
        };
        let mut raw = raw_base.clone();
        if multiple {
            raw.insert(
                "all_locations".to_string(),
                Value::Array(all_locations.clone()),
            );
            raw.insert("location_index".to_string(), Value::from(idx as i64));
        }
        let mut job = Job::new(
            url.clone(),
            title.clone(),
            "Apple",
            AtsType::Apple,
            Some(ats_id),
        );
        job.location = loc.clone();
        job.is_remote = is_remote;
        job.description = description.clone();
        job.employment_type = employment_type.clone();
        job.team = team_name.clone();
        job.commitment = commitment.clone();
        job.requisition_id = if !req_id.is_empty() {
            Some(req_id.clone())
        } else if !position_id.is_empty() {
            Some(position_id.clone())
        } else {
            None
        };
        job.posted_at = posted_at.clone();
        job.raw = if raw.is_empty() {
            None
        } else {
            Some(Value::Object(raw))
        };
        rows.push(job);
    }
    rows
}

fn extract_js_string_literal(html: &str, marker: &str) -> Option<String> {
    let start = html.find(marker)?;
    let mut chars = html[start + marker.len()..].chars();
    let mut body = String::new();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            let next = chars.next()?;
            body.push(ch);
            body.push(next);
            continue;
        }
        if ch == '"' {
            return Some(body);
        }
        body.push(ch);
    }
    None
}

fn extract_apple_posting(html: &str) -> Option<Value> {
    let encoded = extract_js_string_literal(html, "JSON.parse(\"")?;
    let quoted = format!("\"{}\"", encoded);
    let raw_json: String = serde_json::from_str(&quoted).ok()?;
    let data: Value = serde_json::from_str(&raw_json).ok()?;
    let null = Value::Null;
    let loader = data.get("loaderData").unwrap_or(&null);
    let job_details = loader.get("jobDetails").unwrap_or(&null);
    let jobs_data = job_details.get("jobsData").unwrap_or(&null);
    let localizations = jobs_data.get("localizations").and_then(Value::as_object);
    if let Some(localizations) = localizations {
        for key in ["en_US", "en_UK"] {
            if let Some(loc) = localizations.get(key).and_then(Value::as_object) {
                if let Some(posting) = loc.get("posting") {
                    if is_truthy(posting) {
                        return Some(posting.clone());
                    }
                }
            }
        }
        for loc in localizations.values() {
            if let Some(obj) = loc.as_object() {
                if let Some(posting) = obj.get("posting") {
                    if is_truthy(posting) {
                        return Some(posting.clone());
                    }
                }
            }
        }
    }
    let mut top = Map::new();
    if let Some(obj) = jobs_data.as_object() {
        for key in [
            "jobSummary",
            "description",
            "minimumQualifications",
            "preferredQualifications",
        ] {
            if let Some(value) = obj.get(key) {
                top.insert(key.to_string(), value.clone());
            }
        }
    }
    if top.is_empty() {
        None
    } else {
        Some(Value::Object(top))
    }
}

fn trimmed_field(posting: &Value, key: &str) -> String {
    posting
        .get(key)
        .and_then(Value::as_str)
        .map(|value| value.trim().to_string())
        .unwrap_or_default()
}

fn assemble_apple_description(posting: &Value) -> Option<String> {
    let mut parts: Vec<String> = Vec::new();
    let summary = trimmed_field(posting, "jobSummary");
    if !summary.is_empty() {
        parts.push(summary);
    }
    let body = trimmed_field(posting, "description");
    if !body.is_empty() {
        parts.push(format!("## Description\n\n{}", body));
    }
    let min_q = trimmed_field(posting, "minimumQualifications");
    if !min_q.is_empty() {
        parts.push(format!("## Minimum qualifications\n\n{}", min_q));
    }
    let pref_q = trimmed_field(posting, "preferredQualifications");
    if !pref_q.is_empty() {
        parts.push(format!("## Preferred qualifications\n\n{}", pref_q));
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("\n\n"))
    }
}

async fn fetch_detail_description(ctx: &CollectorContext, url: &str) -> Option<String> {
    let headers = header_map(&[("User-Agent", "Mozilla/5.0"), ("Accept", "text/html")]);
    let response = ctx
        .client
        .inner()
        .get(url)
        .headers(headers)
        .timeout(Duration::from_secs_f64(DETAIL_TIMEOUT_S))
        .send()
        .await
        .ok()?;
    if response.status().as_u16() != 200 {
        return None;
    }
    let html = response.text().await.ok()?;
    let posting = extract_apple_posting(&html)?;
    let description = assemble_apple_description(&posting)?;
    if description.is_empty() {
        None
    } else {
        Some(truncate_chars(&description, 25_000))
    }
}

async fn enrich_apple_details(ctx: &CollectorContext, jobs: &mut Vec<Job>) {
    let mut positions: Vec<(String, String)> = Vec::new();
    let mut seen_positions: HashSet<String> = HashSet::new();
    for job in jobs.iter() {
        let pid = job
            .requisition_id
            .as_deref()
            .unwrap_or("")
            .split('@')
            .next()
            .unwrap_or("")
            .to_string();
        if pid.is_empty() {
            continue;
        }
        if seen_positions.insert(pid.clone()) {
            positions.push((pid, job.url.clone()));
        }
    }
    let mut hydrated: HashMap<String, String> = HashMap::new();
    for chunk in positions.chunks(DETAIL_CONCURRENCY) {
        let futures = chunk.iter().map(|(pid, url)| {
            let pid = pid.clone();
            let url = url.clone();
            async move {
                let description = fetch_detail_description(ctx, &url).await;
                (pid, description)
            }
        });
        let results = join_all(futures).await;
        for (pid, description) in results {
            if let Some(description) = description {
                hydrated.insert(pid, description);
            }
        }
    }
    for job in jobs.iter_mut() {
        let pid = job
            .requisition_id
            .as_deref()
            .unwrap_or("")
            .split('@')
            .next()
            .unwrap_or("")
            .to_string();
        if let Some(description) = hydrated.get(&pid) {
            job.description = Some(description.clone());
        }
    }
}

#[async_trait]
impl Collector for AppleCollector {
    fn ats(&self) -> AtsType {
        AtsType::Apple
    }

    async fn fetch(&self, ctx: &CollectorContext) -> Result<Vec<Job>> {
        let csrf_options = RequestOptions {
            headers: apple_headers(None, None),
            max_retries: 1,
            retry_base_delay: RETRY_BASE_DELAY,
            ..Default::default()
        };
        let csrf_response = match ctx
            .client
            .request(Method::GET, CSRF_URL, csrf_options)
            .await
        {
            Ok(response) => response,
            Err(AppError::Status(code)) => {
                return Err(AppError::collector(format!(
                    "Apple CSRF endpoint returned {}",
                    code
                )));
            }
            Err(AppError::CompanyNotFound(_)) => {
                return Err(AppError::collector("Apple CSRF endpoint returned 404"));
            }
            Err(err) => {
                return Err(AppError::collector(format!(
                    "Apple CSRF fetch failed: {}",
                    err
                )));
            }
        };
        let csrf_token = csrf_response
            .headers()
            .get("x-apple-csrf-token")
            .and_then(|value| value.to_str().ok())
            .filter(|token| !token.is_empty())
            .map(str::to_string)
            .ok_or_else(|| {
                AppError::collector("Apple did not return an x-apple-csrf-token header")
            })?;
        let cookies: Vec<String> = csrf_response
            .headers()
            .get_all("set-cookie")
            .iter()
            .filter_map(|value| value.to_str().ok())
            .filter_map(|value| value.split(';').next())
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
            .collect();
        let cookie_header = if cookies.is_empty() {
            None
        } else {
            Some(cookies.join("; "))
        };
        let headers = apple_headers(Some(&csrf_token), cookie_header.as_deref());

        let mut all_jobs: Vec<Job> = Vec::new();
        let mut page: i64 = 1;
        loop {
            let payload = serde_json::json!({
                "query": "",
                "filters": {},
                "page": page,
                "locale": "en-us",
                "sort": "",
                "format": {
                    "longDate": "MMMM D, YYYY",
                    "mediumDate": "MMM D, YYYY",
                },
            });
            let mut response: Option<reqwest::Response> = None;
            let mut last_exc: Option<String> = None;
            let mut last_status: Option<u16> = None;
            for attempt in 1..=MAX_RETRIES {
                let result = ctx
                    .client
                    .inner()
                    .post(SEARCH_URL)
                    .headers(headers.clone())
                    .json(&payload)
                    .timeout(ctx.timeout)
                    .send()
                    .await;
                match result {
                    Ok(resp) => {
                        let status = resp.status().as_u16();
                        if status == 200 {
                            response = Some(resp);
                            break;
                        }
                        last_status = Some(status);
                        if status == 429 || (500..600).contains(&status) {
                            if attempt < MAX_RETRIES {
                                let delay = RETRY_BASE_DELAY * 2_f64.powi((attempt - 1) as i32);
                                tokio::time::sleep(Duration::from_secs_f64(delay)).await;
                            }
                            continue;
                        }
                        let text = resp.text().await.unwrap_or_default();
                        let snippet: String = text.chars().take(120).collect();
                        return Err(AppError::collector(format!(
                            "Apple search returned {}: {}",
                            status, snippet
                        )));
                    }
                    Err(err) => {
                        last_exc = Some(err.to_string());
                        if attempt < MAX_RETRIES {
                            let delay = RETRY_BASE_DELAY * 2_f64.powi((attempt - 1) as i32);
                            tokio::time::sleep(Duration::from_secs_f64(delay)).await;
                        }
                    }
                }
            }
            let Some(response) = response else {
                if all_jobs.is_empty() {
                    return Err(AppError::collector(format!(
                        "Apple search page {} failed after {} retries (last_status={:?} last_exc={:?})",
                        page, MAX_RETRIES, last_status, last_exc
                    )));
                }
                break;
            };
            let data: Value = response.json().await?;
            let postings = data
                .pointer("/res/searchResults")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            if postings.is_empty() {
                break;
            }
            for posting in &postings {
                all_jobs.extend(parse_job(posting));
            }
            let total = data
                .pointer("/res/totalRecords")
                .and_then(Value::as_i64)
                .unwrap_or(0);
            if page * PAGE_SIZE as i64 >= total || postings.len() < PAGE_SIZE {
                break;
            }
            page += 1;
        }
        if ctx.include_descriptions && !all_jobs.is_empty() {
            enrich_apple_details(ctx, &mut all_jobs).await;
        }
        Ok(all_jobs)
    }
}
