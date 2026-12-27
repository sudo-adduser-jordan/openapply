use std::collections::HashSet;
use std::sync::OnceLock;

use async_trait::async_trait;
use futures_util::stream::{self, StreamExt};
use regex::Regex;
use reqwest::Method;
use serde_json::{json, Map, Value};

use crate::collectors::helpers::{parse_iso_datetime, strip_html, truncate_chars};
use crate::collectors::{Collector, CollectorContext};
use crate::error::{AppError, Result};
use crate::http::{header_map, RequestOptions};
use crate::models::{AtsType, Job};

const PAGE_SIZE: usize = 25;
const MAX_CONCURRENCY: usize = 4;
const DEFAULT_API_HOST: &str = "https://na.api.csod.com";

#[derive(Debug, Clone, Copy)]
pub struct CornerstoneCollector;

#[async_trait]
impl Collector for CornerstoneCollector {
    fn ats(&self) -> AtsType {
        AtsType::Cornerstone
    }

    async fn fetch(&self, ctx: &CollectorContext) -> Result<Vec<Job>> {
        let config = resolve_config(ctx);
        let (token, api_host) = init_session(ctx, &config).await?;
        let first = search(ctx, &config, &token, &api_host, 1).await?;
        let data = first
            .get("data")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        let total = data
            .get("totalCount")
            .and_then(integer_value)
            .unwrap_or(0)
            .max(0) as usize;
        let requisitions = data
            .get("requisitions")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();

        let mut seen: HashSet<String> = HashSet::new();
        let mut all_jobs = Vec::new();
        absorb_requisitions(&requisitions, &config, &mut seen, &mut all_jobs);

        if total > requisitions.len() {
            let last_page = (total + PAGE_SIZE - 1) / PAGE_SIZE;
            if last_page >= 2 {
                let client = ctx.client.clone();
                let results: Vec<Result<Value>> = stream::iter(2..=last_page)
                    .map(|page| {
                        let client = client.clone();
                        let config = config.clone();
                        let token = token.clone();
                        let api_host = api_host.clone();
                        async move {
                            search_with_client(&client, &config, &token, &api_host, page).await
                        }
                    })
                    .buffer_unordered(MAX_CONCURRENCY)
                    .collect()
                    .await;
                for result in results {
                    let payload = result?;
                    let requisitions = payload
                        .get("data")
                        .and_then(Value::as_object)
                        .and_then(|data| data.get("requisitions"))
                        .and_then(Value::as_array)
                        .cloned()
                        .unwrap_or_default();
                    absorb_requisitions(&requisitions, &config, &mut seen, &mut all_jobs);
                }
            }
        }
        Ok(all_jobs)
    }
}

pub fn create() -> Box<dyn Collector> {
    Box::new(CornerstoneCollector)
}

#[derive(Debug, Clone)]
struct CornerstoneConfig {
    career_url: String,
    slug: String,
    site_id: i64,
    company_name: String,
    career_origin: String,
}

fn token_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"csod\.context\.token\s*=\s*['"]([^'"]+)['"]"#).unwrap())
}

fn token_fallback_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#""token"\s*:\s*"([^"]+)""#).unwrap())
}

fn api_host_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(https?://[a-z0-9-]+\.api\.csod\.com)").unwrap())
}

fn slug_param_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"[?&]c=([^&#]+)").unwrap())
}

fn site_id_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"/careersite/(\d+)/").unwrap())
}

fn resolve_config(ctx: &CollectorContext) -> CornerstoneConfig {
    let slug_or_url = if !ctx.company.slug.trim().is_empty() {
        ctx.company.slug.trim().to_string()
    } else {
        ctx.company
            .url
            .clone()
            .unwrap_or_default()
            .trim()
            .to_string()
    };
    let (career_url, slug, site_id) =
        if slug_or_url.starts_with("http://") || slug_or_url.starts_with("https://") {
            let slug = if let Some(caps) = slug_param_regex().captures(&slug_or_url) {
                caps[1].to_string()
            } else {
                let host = url::Url::parse(&slug_or_url)
                    .ok()
                    .and_then(|url| url.host_str().map(|host| host.to_string()))
                    .unwrap_or_default();
                if host.is_empty() {
                    slug_or_url.clone()
                } else {
                    host.split('.').next().unwrap_or(&host).to_string()
                }
            };
            let site_id = site_id_regex()
                .captures(&slug_or_url)
                .and_then(|caps| caps[1].parse::<i64>().ok())
                .unwrap_or(1);
            (slug_or_url.clone(), slug, site_id)
        } else {
            let slug = slug_or_url.clone();
            let career_url = format!("https://{slug}.csod.com/ux/ats/careersite/1/home?c={slug}");
            (career_url, slug, 1)
        };
    let career_origin = url::Url::parse(&career_url)
        .ok()
        .and_then(|url| url.host_str().map(|host| format!("https://{host}")))
        .unwrap_or_else(|| "https://".to_string());
    let name = ctx.company.name.trim();
    let company_name = if !name.is_empty() {
        name.to_string()
    } else {
        slug.clone()
    };
    CornerstoneConfig {
        career_url,
        slug,
        site_id,
        company_name,
        career_origin,
    }
}

async fn init_session(
    ctx: &CollectorContext,
    config: &CornerstoneConfig,
) -> Result<(String, String)> {
    let response = ctx
        .client
        .request(
            Method::GET,
            &config.career_url,
            RequestOptions {
                headers: header_map(&[("User-Agent", "Mozilla/5.0")]),
                max_retries: 1,
                retryable_statuses: Vec::new(),
                allow_not_found: true,
                ..Default::default()
            },
        )
        .await
        .map_err(|err| {
            AppError::collector(format!(
                "Cornerstone init failed for {}: {err}",
                config.career_url
            ))
        })?;
    let status = response.status().as_u16();
    if status == 404 {
        return Err(AppError::not_found(format!(
            "Cornerstone career site not found: {}",
            config.career_url
        )));
    }
    if status != 200 {
        return Err(AppError::collector(format!(
            "Cornerstone init returned {status} for {}",
            config.career_url
        )));
    }
    let text = response.text().await.map_err(|err| {
        AppError::collector(format!(
            "Cornerstone init failed for {}: {err}",
            config.career_url
        ))
    })?;
    let token = token_regex()
        .captures(&text)
        .or_else(|| token_fallback_regex().captures(&text))
        .map(|caps| caps[1].to_string())
        .ok_or_else(|| {
            AppError::collector(format!(
                "Cornerstone: couldn't extract JWT token from {}. The career-site page format may have changed.",
                config.career_url
            ))
        })?;
    let api_host = api_host_regex()
        .captures(&text)
        .map(|caps| caps[1].to_string())
        .unwrap_or_else(|| DEFAULT_API_HOST.to_string());
    Ok((token, api_host))
}

async fn search(
    ctx: &CollectorContext,
    config: &CornerstoneConfig,
    token: &str,
    api_host: &str,
    page: usize,
) -> Result<Value> {
    search_with_client(&ctx.client, config, token, api_host, page).await
}

async fn search_with_client(
    client: &crate::http::HttpClient,
    config: &CornerstoneConfig,
    token: &str,
    api_host: &str,
    page: usize,
) -> Result<Value> {
    let url = format!("{api_host}/rec-job-search/external/jobs");
    let body = json!({
        "careerSiteId": config.site_id,
        "careerSitePageId": config.site_id,
        "pageNumber": page,
        "pageSize": PAGE_SIZE,
        "cultureId": 1,
        "cultureName": "en-US",
    });
    let authorization = format!("Bearer {token}");
    let referer = format!("{}/", config.career_origin);
    let headers = header_map(&[
        ("User-Agent", "Mozilla/5.0"),
        ("Authorization", authorization.as_str()),
        ("Content-Type", "application/json"),
        ("Accept", "application/json"),
        ("Origin", config.career_origin.as_str()),
        ("Referer", referer.as_str()),
    ]);
    let response = client
        .request(
            Method::POST,
            &url,
            RequestOptions {
                headers,
                json: Some(body),
                max_retries: 3,
                retry_base_delay: 1.5,
                retryable_statuses: vec![429, 502, 503, 504],
                ..Default::default()
            },
        )
        .await
        .map_err(|err| {
            AppError::collector(format!("Cornerstone search failed at page={page}: {err}"))
        })?;
    response.json::<Value>().await.map_err(|err| {
        AppError::collector(format!(
            "Cornerstone returned malformed JSON at page={page}: {err}"
        ))
    })
}

fn integer_value(value: &Value) -> Option<i64> {
    match value {
        Value::Number(number) => number
            .as_i64()
            .or_else(|| number.as_u64().map(|v| v as i64)),
        Value::String(text) => text.trim().parse::<i64>().ok(),
        _ => None,
    }
}

fn python_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().map(|v| v != 0.0).unwrap_or(false),
        Value::String(s) => !s.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(map) => !map.is_empty(),
    }
}

fn scalar_string(value: &Value) -> Option<String> {
    match value {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(if *b {
            "True".to_string()
        } else {
            "False".to_string()
        }),
        _ => None,
    }
}

fn first_truthy_string(object: &Map<String, Value>, keys: &[&str]) -> Option<String> {
    for key in keys {
        if let Some(value) = object.get(*key) {
            if python_truthy(value) {
                if let Some(string) = scalar_string(value) {
                    return Some(string);
                }
            }
        }
    }
    None
}

fn absorb_requisitions(
    items: &[Value],
    config: &CornerstoneConfig,
    seen: &mut HashSet<String>,
    all_jobs: &mut Vec<Job>,
) {
    for item in items {
        let Some(object) = item.as_object() else {
            continue;
        };
        let Some(job) = parse_requisition(object, config) else {
            continue;
        };
        let Some(ats_id) = job.ats_id.clone() else {
            continue;
        };
        if seen.contains(&ats_id) {
            continue;
        }
        seen.insert(ats_id);
        all_jobs.push(job);
    }
}

fn parse_requisition(item: &Map<String, Value>, config: &CornerstoneConfig) -> Option<Job> {
    let ats_id = first_truthy_string(item, &["requisitionId"]).unwrap_or_default();
    if ats_id.is_empty() {
        return None;
    }
    let title = first_truthy_string(item, &["displayJobTitle"])
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "Untitled".to_string());
    let url = format!(
        "{}/ux/ats/careersite/{}/home/requisition/{}?c={}",
        config.career_origin, config.site_id, ats_id, config.slug
    );

    let mut raw = Map::new();
    for key in [
        "jobType",
        "schedule",
        "shift",
        "department",
        "industry",
        "category",
        "experienceLevel",
    ] {
        if let Some(value) = item.get(key) {
            if python_truthy(value) {
                raw.insert(key.to_string(), value.clone());
            }
        }
    }

    let location = format_locations(item.get("locations"));
    let description = clean_external_desc(item.get("externalDescription"));
    let posted_at = parse_cornerstone_date(item.get("postingEffectiveDate"));

    let mut job = Job::new(
        url,
        title,
        config.company_name.clone(),
        AtsType::Cornerstone,
        Some(ats_id.clone()),
    );
    job.location = location;
    job.requisition_id = Some(ats_id);
    job.description = description;
    job.posted_at = posted_at;
    job.raw = if raw.is_empty() {
        None
    } else {
        Some(Value::Object(raw))
    };
    Some(job)
}

fn format_locations(value: Option<&Value>) -> Option<String> {
    let items = value?.as_array()?;
    let first = items.first()?;
    if let Some(text) = first.as_str() {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_string())
        }
    } else if let Some(map) = first.as_object() {
        let mut parts = Vec::new();
        for key in ["city", "state", "country"] {
            if let Some(Value::String(text)) = map.get(key) {
                let trimmed = text.trim();
                if !trimmed.is_empty() {
                    parts.push(trimmed.to_string());
                }
            }
        }
        if !parts.is_empty() {
            return Some(parts.join(", "));
        }
        let name = first_truthy_string(map, &["name", "displayName"])?;
        let trimmed = name.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_string())
        }
    } else {
        None
    }
}

fn is_placeholder(cleaned: &str) -> bool {
    const PLACEHOLDERS: &[&str] = &[
        "please upload the job description",
        "please upload a job description",
        "please add the job description",
        "no description available",
        "to be confirmed",
        "tbc",
        "used for itt applications",
        "n/a",
        "tba",
        "see job description",
    ];
    let lower = cleaned.to_lowercase();
    PLACEHOLDERS.contains(&lower.as_str())
}

fn clean_external_desc(value: Option<&Value>) -> Option<String> {
    let raw = value?.as_str()?;
    if raw.trim().is_empty() {
        return None;
    }
    let cleaned = strip_html(raw);
    if cleaned.is_empty() {
        return None;
    }
    if is_placeholder(&cleaned) {
        return None;
    }
    Some(truncate_chars(&cleaned, 25_000))
}

fn parse_cornerstone_date(value: Option<&Value>) -> Option<String> {
    let raw = value?.as_str()?.trim();
    if raw.is_empty() {
        return None;
    }
    if let Some(parsed) = parse_iso_datetime(Some(raw)) {
        return Some(parsed);
    }
    for format in [
        "%Y-%m-%dT%H:%M:%S",
        "%Y-%m-%d %H:%M:%S",
        "%Y-%m-%dT%H:%M:%S%.f",
    ] {
        if let Ok(parsed) = chrono::NaiveDateTime::parse_from_str(raw, format) {
            return Some(
                parsed
                    .and_utc()
                    .to_rfc3339_opts(chrono::SecondsFormat::Secs, false),
            );
        }
    }
    if raw.contains('/') {
        let parts: Vec<&str> = raw.split('/').collect();
        if parts.len() == 3 {
            if let (Ok(a), Ok(b), Ok(year)) = (
                parts[0].parse::<u32>(),
                parts[1].parse::<u32>(),
                parts[2].parse::<i32>(),
            ) {
                let date = chrono::NaiveDate::from_ymd_opt(year, a, b)
                    .or_else(|| chrono::NaiveDate::from_ymd_opt(year, b, a));
                if let Some(date) = date {
                    return Some(
                        date.and_hms_opt(0, 0, 0)
                            .unwrap()
                            .and_utc()
                            .to_rfc3339_opts(chrono::SecondsFormat::Secs, false),
                    );
                }
            }
        }
    }
    if let Ok(date) = chrono::NaiveDate::parse_from_str(raw, "%Y-%m-%d") {
        return Some(
            date.and_hms_opt(0, 0, 0)
                .unwrap()
                .and_utc()
                .to_rfc3339_opts(chrono::SecondsFormat::Secs, false),
        );
    }
    None
}
