use std::sync::OnceLock;

use async_trait::async_trait;
use regex::Regex;
use serde_json::Value;

use crate::collectors::browser;
use crate::collectors::helpers::strip_html;
use crate::collectors::{Collector, CollectorContext};
use crate::error::Result;
use crate::http::{header_map, RequestOptions};
use crate::models::{now_iso, AtsType, Job};

pub const BASE_URL: &str = "https://www.tesla.com";
pub const CAREERS_HOME: &str = "/careers/search/";
pub const STATE_ENDPOINT: &str = "/cua-api/apps/careers/state";
pub const JOB_DETAIL_ENDPOINT: &str = "/cua-api/careers/job/{job_id}";
pub const INITIAL_SETTLE_S: u64 = 5;
pub const POST_SCROLL_S: u64 = 2;
pub const POST_MOUSE_S: u64 = 2;
pub const DETAIL_CONCURRENCY: usize = 10;
pub const DETAIL_BATCH_DELAY_S: f64 = 0.3;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TeslaCollector;

pub fn create() -> Box<dyn Collector> {
    Box::new(TeslaCollector)
}

#[async_trait]
impl Collector for TeslaCollector {
    fn ats(&self) -> AtsType {
        AtsType::Tesla
    }

    async fn fetch(&self, ctx: &CollectorContext) -> Result<Vec<Job>> {
        let url = format!("{BASE_URL}{STATE_ENDPOINT}");
        if let Ok(response) = ctx
            .client
            .request(
                reqwest::Method::GET,
                &url,
                RequestOptions {
                    headers: tesla_headers(),
                    max_retries: 1,
                    params: Vec::new(),
                    ..Default::default()
                },
            )
            .await
        {
            if response.status().as_u16() == 200 {
                if let Ok(payload) = response.json::<Value>().await {
                    let jobs = parse_payload(&payload);
                    if !jobs.is_empty() {
                        return Ok(jobs);
                    }
                }
            }
        }
        if !browser::browser_is_enabled() {
            browser::browser_warn_disabled("Tesla");
            return Ok(Vec::new());
        }
        browser::require_browser_transport("Tesla")?;
        let page = ctx.browser.open_page("Tesla").await?;
        let careers_url = format!("{BASE_URL}{CAREERS_HOME}");
        let result = async {
            page.navigate(&careers_url, ctx.timeout).await?;
            let text = page.fetch_text(&url, ctx.timeout).await?;
            let payload: Value = serde_json::from_str(&text).map_err(|error| {
                crate::error::AppError::collector(format!(
                    "Tesla: browser state endpoint returned invalid JSON: {error}"
                ))
            })?;
            Ok::<Vec<Job>, crate::error::AppError>(parse_payload(&payload))
        }
        .await;
        page.close().await;
        result
    }

    async fn get_description(&self, ctx: &CollectorContext, job: &Job) -> Result<Option<String>> {
        if let Some(description) = &job.description {
            if !description.is_empty() {
                return Ok(Some(description.clone()));
            }
        }
        let Some(job_id) = job.ats_id.as_deref().filter(|id| !id.is_empty()) else {
            return Ok(None);
        };
        let url = format!(
            "{BASE_URL}{}",
            JOB_DETAIL_ENDPOINT.replace("{job_id}", job_id)
        );
        if let Ok(response) = ctx
            .client
            .request(
                reqwest::Method::GET,
                &url,
                RequestOptions {
                    headers: tesla_headers(),
                    max_retries: 1,
                    ..Default::default()
                },
            )
            .await
        {
            if response.status().as_u16() == 200 {
                if let Ok(payload) = response.json::<Value>().await {
                    let detail = payload
                        .get("data")
                        .and_then(Value::as_object)
                        .map(|data| Value::Object(data.clone()))
                        .unwrap_or(payload);
                    let description = format_description(&detail);
                    if !description.is_empty() {
                        return Ok(Some(description));
                    }
                }
            }
        }
        if !browser::browser_is_enabled() {
            return Ok(None);
        }
        browser::require_browser_transport("Tesla")?;
        let page = ctx.browser.open_page("Tesla").await?;
        let careers_url = format!("{BASE_URL}{CAREERS_HOME}");
        let result = async {
            page.navigate(&careers_url, ctx.timeout).await?;
            let text = page.fetch_text(&url, ctx.timeout).await?;
            let payload: Value = serde_json::from_str(&text).map_err(|error| {
                crate::error::AppError::collector(format!(
                    "Tesla: browser detail endpoint returned invalid JSON: {error}"
                ))
            })?;
            let detail = payload
                .get("data")
                .and_then(Value::as_object)
                .map(|data| Value::Object(data.clone()))
                .unwrap_or(payload);
            let description = format_description(&detail);
            if description.is_empty() {
                Ok(None)
            } else {
                Ok(Some(description))
            }
        }
        .await;
        page.close().await;
        result
    }

    async fn enrich_descriptions(&self, ctx: &CollectorContext, jobs: &mut Vec<Job>) -> Result<()> {
        for chunk in jobs.chunks_mut(4) {
            let futures = chunk.iter_mut().map(|job| {
                let ctx = ctx.clone();
                async move {
                    if let Ok(Some(description)) = self.get_description(&ctx, job).await {
                        job.description = Some(description);
                    }
                }
            });
            futures_util::future::join_all(futures).await;
        }
        Ok(())
    }
}

impl TeslaCollector {
    pub fn parse_payload(payload: &Value) -> Vec<Job> {
        parse_payload(payload)
    }

    pub fn url_slug(title: &str, job_id: &str) -> String {
        url_slug(title, job_id)
    }

    pub fn format_description(detail: &Value) -> String {
        format_description(detail)
    }

    pub fn detail_department(detail: &Value) -> Option<String> {
        detail_department(detail)
    }
}

fn tesla_headers() -> reqwest::header::HeaderMap {
    header_map(&[
        (
            "User-Agent",
            "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/143.0.0.0 Safari/537.36",
        ),
        ("Accept", "application/json, text/plain, */*"),
        ("Referer", "https://www.tesla.com/careers/search/"),
        ("Origin", "https://www.tesla.com"),
    ])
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
        Value::Bool(true) => Some("true".to_string()),
        _ => None,
    }
}

pub fn url_slug(title: &str, job_id: &str) -> String {
    static NON_ALNUM_RE: OnceLock<Regex> = OnceLock::new();
    let regex = NON_ALNUM_RE.get_or_init(|| Regex::new(r"[^a-z0-9]+").unwrap());
    let lowered = title.to_lowercase();
    let replaced = regex.replace_all(&lowered, "-");
    let slug = replaced.trim_matches('-');
    if slug.is_empty() {
        job_id.to_string()
    } else {
        format!("{slug}-{job_id}")
    }
}

pub fn parse_payload(payload: &Value) -> Vec<Job> {
    let Some(root) = payload.as_object() else {
        return Vec::new();
    };
    let listings = root
        .get("listings")
        .and_then(Value::as_array)
        .map(|items| items.as_slice())
        .unwrap_or(&[]);
    let lookup = root.get("lookup").and_then(Value::as_object);
    let locations = lookup
        .and_then(|node| node.get("locations"))
        .and_then(Value::as_object);
    let departments = lookup
        .and_then(|node| node.get("departments"))
        .and_then(Value::as_object);
    let fetched_at = now_iso();
    let mut jobs: Vec<Job> = Vec::new();
    for entry in listings {
        let Some(object) = entry.as_object() else {
            continue;
        };
        let job_id =
            truthy_json_string(object.get("id")).or_else(|| truthy_json_string(object.get("ji")));
        let title =
            truthy_json_string(object.get("t")).or_else(|| truthy_json_string(object.get("title")));
        let (Some(job_id), Some(title)) = (job_id, title) else {
            continue;
        };
        let location = object
            .get("l")
            .and_then(Value::as_str)
            .and_then(|key| locations.and_then(|table| table.get(key)))
            .and_then(|value| match value {
                Value::String(text) => Some(text.clone()),
                _ => None,
            });
        let department = object
            .get("d")
            .and_then(|value| match value {
                Value::String(text) if !text.is_empty() => Some(text.as_str()),
                _ => None,
            })
            .and_then(|key| departments.and_then(|table| table.get(key)))
            .and_then(|value| match value {
                Value::String(text) => Some(text.clone()),
                _ => None,
            });
        let slug = url_slug(&title, &job_id);
        let url = format!("{BASE_URL}/careers/search/job/{slug}");
        let mut job = Job::new(url, title, "Tesla", AtsType::Tesla, Some(job_id));
        job.location = location;
        job.department = department;
        job.fetched_at = Some(fetched_at.clone());
        job.raw = Some(entry.clone());
        jobs.push(job);
    }
    jobs
}

pub fn detail_department(detail: &Value) -> Option<String> {
    match detail.get("department") {
        Some(Value::String(text)) if !text.is_empty() => Some(text.clone()),
        _ => None,
    }
}

pub fn format_description(detail: &Value) -> String {
    let Some(object) = detail.as_object() else {
        return String::new();
    };
    let sections = [
        ("Description", "jobDescription"),
        ("Responsibilities", "jobResponsibilities"),
        ("Requirements", "jobRequirements"),
        ("Compensation & Benefits", "jobCompensationAndBenefits"),
    ];
    let mut parts: Vec<String> = Vec::new();
    for (label, key) in sections {
        if let Some(Value::String(value)) = object.get(key) {
            let cleaned = strip_html(value);
            if !cleaned.is_empty() {
                parts.push(format!("{label}:\n{cleaned}"));
            }
        }
    }
    parts.join("\n\n")
}

pub fn description_from_detail(detail: &Value) -> Option<String> {
    let description = format_description(detail);
    if description.is_empty() {
        None
    } else {
        Some(description)
    }
}
