use std::collections::HashSet;
use std::sync::OnceLock;
use std::time::Duration;

use async_trait::async_trait;
use futures_util::stream::{self, StreamExt};
use regex::Regex;
use serde_json::Value;

use crate::collectors::browser;
use crate::collectors::helpers::html_unescape;
use crate::collectors::{Collector, CollectorContext};
use crate::error::{AppError, Result};
use crate::http::{header_map, HttpClient, RequestOptions};
use crate::models::{now_iso, AtsType, Job};

pub const LISTING_URL: &str = "https://www.metacareers.com/jobs";
pub const GRAPHQL_SETTLE_MS: u64 = 8_000;
pub const DETAIL_CONCURRENCY: usize = 4;
pub const MAX_DESCRIPTION_CHARS: usize = 25_000;

fn json_ld_re() -> &'static Regex {
    static JSON_LD_RE: OnceLock<Regex> = OnceLock::new();
    JSON_LD_RE.get_or_init(|| {
        Regex::new(r#"(?is)<script[^>]+type=["']application/ld\+json["'][^>]*>(.*?)</script>"#)
            .unwrap()
    })
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MetaCollector;

pub fn create() -> Box<dyn Collector> {
    Box::new(MetaCollector)
}

#[async_trait]
impl Collector for MetaCollector {
    fn ats(&self) -> AtsType {
        AtsType::Meta
    }

    async fn fetch(&self, ctx: &CollectorContext) -> Result<Vec<Job>> {
        if !browser::browser_is_enabled() {
            browser::browser_warn_disabled("Meta");
            return Ok(Vec::new());
        }
        browser::require_browser_transport("Meta")?;
        let page = ctx.browser.open_page("Meta").await?;
        let responses = page
            .navigate_and_capture_json(
                LISTING_URL,
                ctx.timeout,
                Duration::from_millis(GRAPHQL_SETTLE_MS),
            )
            .await;
        page.close().await;
        let responses = responses?;
        let payloads: Vec<Value> = responses
            .into_iter()
            .filter_map(|response| serde_json::from_str::<Value>(&response.body).ok())
            .collect();
        if payloads.is_empty() {
            return Err(AppError::collector(
                "Meta: browser page loaded but no JSON/GraphQL responses were captured.",
            ));
        }
        let jobs = parse_responses(&payloads);
        if jobs.is_empty() {
            return Err(AppError::collector(
                "Meta: captured browser responses contained no job entries.",
            ));
        }
        Ok(jobs)
    }

    async fn get_description(&self, ctx: &CollectorContext, job: &Job) -> Result<Option<String>> {
        if let Some(description) = &job.description {
            if !description.is_empty() {
                return Ok(Some(description.clone()));
            }
        }
        let mut jobs = vec![job.clone()];
        enrich_detail_descriptions(ctx, &mut jobs).await?;
        Ok(jobs.into_iter().next().and_then(|job| job.description))
    }

    async fn enrich_descriptions(&self, ctx: &CollectorContext, jobs: &mut Vec<Job>) -> Result<()> {
        enrich_detail_descriptions(ctx, jobs).await
    }
}

impl MetaCollector {
    pub fn parse_responses(responses: &[Value]) -> Vec<Job> {
        parse_responses(responses)
    }

    pub fn format_locations(value: Option<&Value>) -> Option<String> {
        format_locations(value)
    }

    pub fn first(value: Option<&Value>) -> Option<String> {
        first(value)
    }

    pub fn description(entry: &Value) -> Option<String> {
        description(entry)
    }

    pub fn description_from_detail_html(text: &str) -> Option<String> {
        description_from_detail_html(text)
    }
}

fn truthy_json_string(value: Option<&Value>) -> Option<String> {
    match value? {
        Value::String(text) if !text.is_empty() => Some(text.clone()),
        Value::Number(number) => {
            if number.as_f64() == Some(0.0) {
                None
            } else {
                Some(number.to_string())
            }
        }
        Value::Bool(true) => Some("True".to_string()),
        _ => None,
    }
}

pub fn iter_job_entries(payload: &Value) -> Vec<&Value> {
    let Some(data) = payload.get("data").and_then(Value::as_object) else {
        return Vec::new();
    };
    for key in [
        "job_search_with_featured_jobs",
        "job_search_with_featured_jobs_v2",
    ] {
        if let Some(jobs) = data
            .get(key)
            .and_then(Value::as_object)
            .and_then(|node| node.get("all_jobs"))
            .and_then(Value::as_array)
        {
            if !jobs.is_empty() {
                return jobs.iter().collect();
            }
        }
    }
    for key in ["job_search_results", "jobSearchResults"] {
        if let Some(results) = data
            .get(key)
            .and_then(Value::as_object)
            .and_then(|node| node.get("results"))
            .and_then(Value::as_array)
        {
            if !results.is_empty() {
                return results.iter().collect();
            }
        }
    }
    if let Some(careers_jobs) = data
        .get("careers")
        .and_then(Value::as_object)
        .and_then(|node| node.get("jobs"))
        .and_then(Value::as_array)
    {
        return careers_jobs.iter().collect();
    }
    Vec::new()
}

pub fn format_locations(value: Option<&Value>) -> Option<String> {
    match value? {
        Value::Array(items) => {
            let names: Vec<&str> = items
                .iter()
                .filter_map(|item| match item {
                    Value::String(text) => Some(text.as_str()),
                    _ => None,
                })
                .collect();
            if names.is_empty() {
                None
            } else {
                Some(names.join(", "))
            }
        }
        Value::String(text) => {
            if text.is_empty() {
                None
            } else {
                Some(text.clone())
            }
        }
        _ => None,
    }
}

pub fn first(value: Option<&Value>) -> Option<String> {
    match value? {
        Value::Array(items) if !items.is_empty() => match &items[0] {
            Value::String(text) => Some(text.clone()),
            _ => None,
        },
        Value::String(text) => Some(text.clone()),
        _ => None,
    }
}

pub fn description(entry: &Value) -> Option<String> {
    let object = entry.as_object()?;
    let mut parts: Vec<String> = Vec::new();
    for key in [
        "description",
        "description_plain",
        "descriptionPlain",
        "responsibilities",
        "minimum_qualifications",
        "preferred_qualifications",
    ] {
        match object.get(key) {
            Some(Value::String(value)) => {
                let trimmed = value.trim();
                if !trimmed.is_empty() {
                    parts.push(trimmed.to_string());
                }
            }
            Some(Value::Array(items)) => {
                let cleaned: Vec<&str> = items
                    .iter()
                    .filter_map(|item| match item {
                        Value::String(value) => {
                            let trimmed = value.trim();
                            if trimmed.is_empty() {
                                None
                            } else {
                                Some(trimmed)
                            }
                        }
                        _ => None,
                    })
                    .collect();
                if !cleaned.is_empty() {
                    parts.push(cleaned.join("\n"));
                }
            }
            _ => {}
        }
    }
    let text = parts.join("\n\n");
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    let truncated: String = text.chars().take(MAX_DESCRIPTION_CHARS).collect();
    if truncated.is_empty() {
        None
    } else {
        Some(truncated)
    }
}

pub fn parse_responses(responses: &[Value]) -> Vec<Job> {
    let fetched_at = now_iso();
    let mut seen: HashSet<String> = HashSet::new();
    let mut jobs: Vec<Job> = Vec::new();
    for payload in responses {
        for entry in iter_job_entries(payload) {
            let Some(object) = entry.as_object() else {
                continue;
            };
            let Some(job_id) = truthy_json_string(object.get("id")) else {
                continue;
            };
            let Some(title) = truthy_json_string(object.get("title")) else {
                continue;
            };
            if !seen.insert(job_id.clone()) {
                continue;
            }
            let url = format!("https://www.metacareers.com/jobs/{job_id}/");
            let mut job = Job::new(url, title, "Meta", AtsType::Meta, Some(job_id));
            job.location = format_locations(object.get("locations"));
            job.department = first(object.get("sub_teams"));
            job.description = description(entry);
            job.fetched_at = Some(fetched_at.clone());
            job.raw = Some(entry.clone());
            jobs.push(job);
        }
    }
    jobs
}

pub fn iter_json_ld_items(value: &Value) -> Vec<&Value> {
    match value {
        Value::Array(items) => items.iter().collect(),
        Value::Object(object) => match object.get("@graph") {
            Some(Value::Array(graph)) => graph.iter().collect(),
            _ => vec![value],
        },
        _ => Vec::new(),
    }
}

pub fn description_from_detail_html(text: &str) -> Option<String> {
    for captures in json_ld_re().captures_iter(text) {
        let Some(body) = captures.get(1) else {
            continue;
        };
        let raw = html_unescape(body.as_str());
        let raw = raw.trim();
        let Ok(payload) = serde_json::from_str::<Value>(raw) else {
            continue;
        };
        for item in iter_json_ld_items(&payload) {
            let Some(object) = item.as_object() else {
                continue;
            };
            if object.get("@type").and_then(Value::as_str) != Some("JobPosting") {
                continue;
            }
            let mut parts: Vec<&str> = Vec::new();
            for key in ["description", "responsibilities"] {
                if let Some(Value::String(value)) = object.get(key) {
                    let trimmed = value.trim();
                    if !trimmed.is_empty() {
                        parts.push(trimmed);
                    }
                }
            }
            if !parts.is_empty() {
                return Some(parts.join("\n\n"));
            }
        }
    }
    None
}

async fn fetch_detail_description(client: &HttpClient, url: &str) -> Option<String> {
    let options = RequestOptions {
        headers: header_map(&[("User-Agent", "Mozilla/5.0")]),
        max_retries: 1,
        ..RequestOptions::default()
    };
    let response = client
        .request(reqwest::Method::GET, url, options)
        .await
        .ok()?;
    let text = response.text().await.ok()?;
    description_from_detail_html(&text)
}

pub async fn enrich_detail_descriptions(ctx: &CollectorContext, jobs: &mut [Job]) -> Result<()> {
    let targets: Vec<(usize, String)> = jobs
        .iter()
        .enumerate()
        .filter(|(_, job)| {
            job.description
                .as_deref()
                .map(|description| description.is_empty())
                .unwrap_or(true)
        })
        .map(|(index, job)| (index, job.url.clone()))
        .collect();
    if targets.is_empty() {
        return Ok(());
    }
    let client = ctx.client.clone();
    let browser_ctx = ctx.clone();
    let results: Vec<(usize, Option<String>)> =
        stream::iter(targets.into_iter().map(|(index, url)| {
            let client = client.clone();
            let browser_ctx = browser_ctx.clone();
            async move {
                let mut description = fetch_detail_description(&client, &url).await;
                if description.is_none() && browser::browser_is_enabled() {
                    if let Ok(html) = browser::fetch_page_html(
                        &browser_ctx.browser,
                        "Meta",
                        &url,
                        browser_ctx.timeout,
                    )
                    .await
                    {
                        description = description_from_detail_html(&html);
                    }
                }
                (index, description)
            }
        }))
        .buffer_unordered(DETAIL_CONCURRENCY)
        .collect()
        .await;
    for (index, description) in results {
        if let Some(description) = description {
            let truncated: String = description.chars().take(MAX_DESCRIPTION_CHARS).collect();
            if !truncated.is_empty() {
                jobs[index].description = Some(truncated);
            }
        }
    }
    Ok(())
}
