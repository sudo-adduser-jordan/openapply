use async_trait::async_trait;
use regex::Regex;
use serde_json::Value;
use std::collections::HashSet;
use std::sync::OnceLock;

use crate::collectors::helpers::{html_unescape, truncate_chars};
use crate::collectors::{Collector, CollectorContext};
use crate::error::{AppError, Result};
use crate::http::{header_map, HttpClient, RequestOptions};
use crate::models::{AtsType, Job};

const API_ROOT: &str = "https://builtin.com";
const DEFAULT_MAX_PAGES: usize = 200;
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
    let url = format!("{API_ROOT}/jobs?page={page}");
    let text = request_html(client, &url).await?;
    Ok(parse_listing(&text))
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
        Ok(jobs)
    }
}
