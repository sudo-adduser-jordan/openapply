use async_trait::async_trait;
use futures_util::future::join_all;
use quick_xml::escape::resolve_predefined_entity;
use quick_xml::events::Event;
use quick_xml::Reader;
use regex::Regex;
use serde_json::{Map, Value};
use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use crate::collectors::helpers::{parse_iso_datetime, strip_html, truncate_chars};
use crate::collectors::{Collector, CollectorContext};
use crate::error::{AppError, Result};
use crate::http::{header_map, HttpClient, RequestOptions};
use crate::models::{AtsType, Job};

const API_ROOT: &str = "https://weworkremotely.com";
const MAX_RETRIES: u32 = 3;
const RETRY_BASE_DELAY: f64 = 1.5;

const CATEGORY_FEEDS: &[&str] = &[
    "all-other-remote-jobs",
    "remote-back-end-programming-jobs",
    "remote-customer-support-jobs",
    "remote-design-jobs",
    "remote-devops-sysadmin-jobs",
    "remote-front-end-programming-jobs",
    "remote-full-stack-programming-jobs",
    "remote-management-and-finance-jobs",
    "remote-product-jobs",
    "remote-sales-and-marketing-jobs",
];

#[derive(Debug, Clone, Copy, Default)]
pub struct WeWorkRemotelyCollector;

pub fn create() -> Box<dyn Collector> {
    Box::new(WeWorkRemotelyCollector)
}

fn local_name(raw: &str) -> String {
    raw.rsplit(':').next().unwrap_or(raw).to_string()
}

fn parse_feed(xml_text: &str) -> Result<Vec<HashMap<String, String>>> {
    let mut reader = Reader::from_str(xml_text);
    let mut items = Vec::new();
    let mut current: Option<HashMap<String, String>> = None;
    let mut stack: Vec<String> = Vec::new();
    let mut field: Option<String> = None;
    let mut buffer = String::new();

    loop {
        let event = reader
            .read_event()
            .map_err(|e| AppError::Collector(format!("WWR returned malformed RSS: {e}")))?;
        match event {
            Event::Start(e) => {
                let name = local_name(e.name().as_ref());
                if name == "item" {
                    current = Some(HashMap::new());
                    stack.clear();
                    stack.push(name);
                    field = None;
                    buffer.clear();
                } else if current.is_some() {
                    stack.push(name);
                    if stack.len() == 2 && stack[0] == "item" {
                        field = Some(stack[1].clone());
                        buffer.clear();
                    }
                }
            }
            Event::Empty(e) => {
                let name = local_name(e.name().as_ref());
                if current.is_some() && stack.len() == 1 && stack[0] == "item" {
                    if let Some(map) = current.as_mut() {
                        map.entry(name).or_default();
                    }
                }
            }
            Event::Text(e) => {
                if field.is_some() && stack.len() == 2 {
                    let content = e.xml10_content();
                    buffer.push_str(&content);
                }
            }
            Event::CData(e) => {
                if field.is_some() && stack.len() == 2 {
                    buffer.push_str(e.as_ref());
                }
            }
            Event::GeneralRef(e) => {
                if field.is_some() && stack.len() == 2 {
                    match e.resolve_char_ref() {
                        Ok(Some(ch)) => buffer.push(ch),
                        _ => {
                            let name = e.as_ref();
                            if let Some(resolved) = resolve_predefined_entity(name) {
                                buffer.push_str(resolved);
                            } else {
                                let candidate = format!("&{name};");
                                buffer.push_str(&crate::collectors::helpers::html_unescape(
                                    &candidate,
                                ));
                            }
                        }
                    }
                }
            }
            Event::End(e) => {
                let name = local_name(e.name().as_ref());
                if name == "item" {
                    if let Some(done) = current.take() {
                        items.push(done);
                    }
                    stack.clear();
                    field = None;
                    buffer.clear();
                } else if current.is_some() {
                    if field.as_deref() == Some(name.as_str()) && stack.len() == 2 {
                        if let Some(map) = current.as_mut() {
                            map.entry(name.clone()).or_insert_with(|| buffer.clone());
                        }
                        field = None;
                        buffer.clear();
                    }
                    if let Some(pos) = stack.iter().rposition(|tag| tag == &name) {
                        stack.truncate(pos);
                    }
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    Ok(items)
}

fn split_company_title(raw: &str) -> (String, String) {
    static TITLE_RE: OnceLock<Regex> = OnceLock::new();
    let re =
        TITLE_RE.get_or_init(|| Regex::new(r"^(?P<co>[^:]{1,80}):\s+(?P<rest>.{2,})$").unwrap());
    if let Some(caps) = re.captures(raw) {
        let co = caps
            .name("co")
            .map(|m| m.as_str().trim().to_string())
            .unwrap_or_default();
        let rest = caps
            .name("rest")
            .map(|m| m.as_str().trim().to_string())
            .unwrap_or_default();
        if !co.is_empty() && !rest.is_empty() {
            return (co, rest);
        }
    }
    (String::new(), raw.to_string())
}

fn parse_pubdate(value: Option<&str>) -> Option<String> {
    let raw = value?.trim();
    if raw.is_empty() {
        return None;
    }
    chrono::DateTime::parse_from_rfc2822(raw)
        .ok()
        .map(|dt| {
            dt.with_timezone(&chrono::Utc)
                .to_rfc3339_opts(chrono::SecondsFormat::Secs, false)
        })
        .or_else(|| parse_iso_datetime(Some(raw)))
}

fn format_location(country: &str, region: &str, state: &str) -> Option<String> {
    fn is_anywhere(v: &str) -> bool {
        v.to_lowercase().starts_with("anywhere")
    }

    let mut specific: Vec<String> = Vec::new();
    for v in [state, country] {
        if !v.is_empty() && !is_anywhere(v) {
            specific.push(v.to_string());
        }
    }
    if !region.is_empty() && !is_anywhere(region) {
        specific.push(region.to_string());
    }
    if !specific.is_empty() {
        let mut seen = HashSet::new();
        let mut unique: Vec<String> = Vec::new();
        for part in specific {
            if seen.insert(part.clone()) {
                unique.push(part);
            }
        }
        return Some(unique.join(", "));
    }
    for v in [region, country, state] {
        if !v.is_empty() {
            return Some(v.to_string());
        }
    }
    None
}

fn item_field<'a>(item: &'a HashMap<String, String>, key: &str) -> &'a str {
    item.get(key).map(String::as_str).unwrap_or("").trim()
}

fn parse_item(item: &HashMap<String, String>) -> Option<Job> {
    let guid = item_field(item, "guid");
    let link = item_field(item, "link");
    if guid.is_empty() || link.is_empty() {
        return None;
    }

    let title_raw = match item_field(item, "title") {
        "" => "Untitled",
        value => value,
    };
    let (company, title) = split_company_title(title_raw);

    let location = format_location(
        item_field(item, "country"),
        item_field(item, "region"),
        item_field(item, "state"),
    );

    let raw_desc = item.get("description").map(String::as_str);
    let description = match raw_desc {
        Some(desc) if !desc.trim().is_empty() => {
            let cleaned = strip_html(desc);
            let truncated = truncate_chars(&cleaned, 25_000);
            if truncated.is_empty() {
                None
            } else {
                Some(truncated)
            }
        }
        _ => None,
    };
    let posted_at = parse_pubdate(item.get("pubDate").map(String::as_str));

    let mut raw = Map::new();
    let skills = item_field(item, "skills");
    if !skills.is_empty() {
        let values: Vec<Value> = skills
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| Value::String(s.to_string()))
            .collect();
        raw.insert("skills".to_string(), Value::Array(values));
    }
    let category = item_field(item, "category");
    if !category.is_empty() {
        raw.insert("category".to_string(), Value::String(category.to_string()));
    }
    let expires_at = item_field(item, "expires_at");
    if !expires_at.is_empty() {
        raw.insert(
            "expires_at".to_string(),
            Value::String(expires_at.to_string()),
        );
    }

    let mut job = Job::new(
        link,
        if title.is_empty() {
            "Untitled".to_string()
        } else {
            title
        },
        if company.is_empty() {
            "Unknown".to_string()
        } else {
            company
        },
        AtsType::Weworkremotely,
        Some(guid.to_string()),
    );
    job.location = location;
    job.is_remote = Some(true);
    job.description = description;
    job.posted_at = posted_at;
    job.raw = if raw.is_empty() {
        None
    } else {
        Some(Value::Object(raw))
    };
    Some(job)
}

async fn fetch_feed(client: &HttpClient, category_slug: &str) -> Result<String> {
    let url = format!("{API_ROOT}/categories/{category_slug}.rss");
    let response = client
        .request(
            reqwest::Method::GET,
            &url,
            RequestOptions {
                headers: header_map(&[
                    ("User-Agent", "Mozilla/5.0"),
                    ("Accept", "application/rss+xml, application/xml, text/xml"),
                ]),
                max_retries: MAX_RETRIES,
                retry_base_delay: RETRY_BASE_DELAY,
                retryable_statuses: vec![429],
                ..Default::default()
            },
        )
        .await?;
    Ok(response.text().await?)
}

#[async_trait]
impl Collector for WeWorkRemotelyCollector {
    fn ats(&self) -> AtsType {
        AtsType::Weworkremotely
    }

    async fn fetch(&self, ctx: &CollectorContext) -> Result<Vec<Job>> {
        let futures = CATEGORY_FEEDS
            .iter()
            .map(|slug| fetch_feed(&ctx.client, slug));
        let results = join_all(futures).await;

        let mut seen: HashSet<String> = HashSet::new();
        let mut jobs: Vec<Job> = Vec::new();
        for result in results {
            let xml_text = result?;
            let items = parse_feed(&xml_text)?;
            for item in &items {
                let Some(job) = parse_item(item) else {
                    continue;
                };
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
        Ok(jobs)
    }
}
