use std::collections::HashSet;

use async_trait::async_trait;
use chrono::{DateTime, SecondsFormat, Utc};
use quick_xml::events::Event;
use quick_xml::Reader;
use regex::Regex;
use reqwest::Method;

use crate::collectors::helpers::{strip_html, truncate_chars};
use crate::collectors::{Collector, CollectorContext};
use crate::error::{AppError, Result};
use crate::http::{header_map, RequestOptions};
use crate::models::{AtsType, Job};

#[derive(Debug, Clone, Copy)]
pub struct TeamtailorCollector;

pub fn create() -> Box<dyn Collector> {
    Box::new(TeamtailorCollector)
}

const MAX_RETRIES: u32 = 3;
const RETRY_BASE_DELAY: f64 = 1.5;

#[derive(Default)]
struct RssLocation {
    name: Option<String>,
    city: Option<String>,
    country: Option<String>,
}

#[derive(Default)]
struct RssItem {
    title: Option<String>,
    link: Option<String>,
    pub_date: Option<String>,
    guid: Option<String>,
    description: Option<String>,
    remote_status: Option<String>,
    department: Option<String>,
    locations: Vec<RssLocation>,
}

#[async_trait]
impl Collector for TeamtailorCollector {
    fn ats(&self) -> AtsType {
        AtsType::Teamtailor
    }

    async fn fetch(&self, ctx: &CollectorContext) -> Result<Vec<Job>> {
        let raw = ctx.company.slug.trim();
        let base = if raw.starts_with("http://") || raw.starts_with("https://") {
            raw.trim_end_matches('/').to_string()
        } else {
            format!("https://{raw}.teamtailor.com")
        };
        let feed_url = format!("{base}/jobs.rss");
        let mut all_jobs: Vec<Job> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        for page in 0..100usize {
            let options = RequestOptions {
                headers: header_map(&[
                    ("User-Agent", "Mozilla/5.0"),
                    ("Accept", "application/rss+xml, text/xml"),
                ]),
                params: if page == 0 {
                    Vec::new()
                } else {
                    vec![("offset".to_string(), (page * 100).to_string())]
                },
                max_retries: MAX_RETRIES,
                retry_base_delay: RETRY_BASE_DELAY,
                ..Default::default()
            };
            let response = ctx.client.request(Method::GET, &feed_url, options).await?;
            let xml = response.text().await?;
            let page_jobs = parse_rss(&xml, ctx.company.slug.as_str())?;
            let item_count = page_jobs.len();
            let mut added = 0usize;
            for job in page_jobs {
                if let Some(id) = job.ats_id.clone() {
                    if seen.insert(id) {
                        all_jobs.push(job);
                        added += 1;
                    }
                }
            }
            if item_count < 100 || added == 0 {
                return Ok(all_jobs);
            }
        }
        Err(AppError::collector(format!(
            "Teamtailor ({}) still returned full pages after {} postings; refusing partial list",
            ctx.company.slug,
            all_jobs.len()
        )))
    }
}

fn parse_rss(xml: &str, slug: &str) -> Result<Vec<Job>> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(false);
    let mut items: Vec<RssItem> = Vec::new();
    let mut current_item: Option<RssItem> = None;
    let mut item_stack: Vec<String> = Vec::new();
    let mut root_name: Option<String> = None;
    let mut has_channel = false;
    let mut seen_root = false;

    loop {
        let event = match reader.read_event() {
            Ok(event) => event,
            Err(error) => {
                return Err(AppError::collector(format!(
                    "Teamtailor ({slug}) returned malformed RSS: {error}"
                )));
            }
        };
        match event {
            Event::Eof => break,
            Event::Start(element) => {
                let qname = element.name().as_ref().to_string();
                let local = qname
                    .rsplit(':')
                    .next()
                    .unwrap_or(qname.as_str())
                    .to_string();
                if !seen_root {
                    root_name = Some(local.to_lowercase());
                    seen_root = true;
                }
                if local.eq_ignore_ascii_case("channel") {
                    has_channel = true;
                }
                if local == "item" && current_item.is_none() {
                    current_item = Some(RssItem::default());
                    item_stack.clear();
                } else if current_item.is_some() {
                    if local == "location" && item_stack.len() == 1 && item_stack[0] == "locations"
                    {
                        if let Some(item) = current_item.as_mut() {
                            item.locations.push(RssLocation::default());
                        }
                    }
                    item_stack.push(local);
                }
            }
            Event::End(element) => {
                let qname = element.name().as_ref().to_string();
                let local = qname.rsplit(':').next().unwrap_or(qname.as_str());
                if current_item.is_some() {
                    if local == "item" && item_stack.is_empty() {
                        if let Some(item) = current_item.take() {
                            items.push(item);
                        }
                    } else if let Some(position) =
                        item_stack.iter().rposition(|name| name.as_str() == local)
                    {
                        item_stack.truncate(position);
                    } else if !item_stack.is_empty() {
                        item_stack.pop();
                    }
                }
            }
            Event::Text(text) => {
                if let Some(item) = current_item.as_mut() {
                    let content = text.xml10_content();
                    append_item_text(item, &item_stack, &content);
                }
            }
            Event::CData(cdata) => {
                if let Some(item) = current_item.as_mut() {
                    append_item_text(item, &item_stack, &cdata);
                }
            }
            Event::GeneralRef(reference) => {
                if let Some(item) = current_item.as_mut() {
                    let name: &str = reference.as_ref();
                    let resolved = match reference.resolve_char_ref() {
                        Ok(Some(character)) => character.to_string(),
                        _ => quick_xml::escape::resolve_xml_entity(name)
                            .map(str::to_string)
                            .unwrap_or_else(|| format!("&{name};")),
                    };
                    append_item_text(item, &item_stack, &resolved);
                }
            }
            _ => {}
        }
    }

    if root_name.as_deref() != Some("rss") && !has_channel {
        return Err(AppError::collector(format!(
            "Teamtailor ({slug}) returned malformed RSS: root element <{}> is not <rss>",
            root_name.unwrap_or_default()
        )));
    }

    let id_re = Regex::new(r"/jobs/(\d+)").ok();
    let mut jobs = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for item in items {
        if let Some(job) = parse_item(&item, slug, id_re.as_ref()) {
            if let Some(ats_id) = &job.ats_id {
                if seen.contains(ats_id) {
                    continue;
                }
                seen.insert(ats_id.clone());
                jobs.push(job);
            }
        }
    }
    Ok(jobs)
}

fn append_item_text(item: &mut RssItem, stack: &[String], text: &str) {
    if text.is_empty() {
        return;
    }
    let target: Option<&mut Option<String>> = match stack {
        [name] if name.as_str() == "title" => Some(&mut item.title),
        [name] if name.as_str() == "link" => Some(&mut item.link),
        [name] if name.as_str() == "pubDate" => Some(&mut item.pub_date),
        [name] if name.as_str() == "guid" => Some(&mut item.guid),
        [name] if name.as_str() == "description" => Some(&mut item.description),
        [name] if name.as_str() == "remoteStatus" => Some(&mut item.remote_status),
        [name] if name.as_str() == "department" => Some(&mut item.department),
        [locations, location, field]
            if locations.as_str() == "locations" && location.as_str() == "location" =>
        {
            item.locations
                .last_mut()
                .and_then(|entry| match field.as_str() {
                    "name" => Some(&mut entry.name),
                    "city" => Some(&mut entry.city),
                    "country" => Some(&mut entry.country),
                    _ => None,
                })
        }
        _ => None,
    };
    if let Some(target) = target {
        target.get_or_insert_with(String::new).push_str(text);
    }
}

fn parse_item(item: &RssItem, slug: &str, id_re: Option<&Regex>) -> Option<Job> {
    let link = item.link.as_deref().unwrap_or("").trim().to_string();
    if link.is_empty() {
        return None;
    }
    let mut ats_id = String::new();
    if let Some(regex) = id_re {
        if let Some(captures) = regex.captures(&link) {
            if let Some(matched) = captures.get(1) {
                ats_id = matched.as_str().to_string();
            }
        }
    }
    if ats_id.is_empty() {
        ats_id = item.guid.as_deref().unwrap_or("").trim().to_string();
    }
    if ats_id.is_empty() {
        return None;
    }

    let raw_title = item.title.as_deref().unwrap_or("").trim();
    let title = if raw_title.is_empty() {
        "Untitled".to_string()
    } else {
        raw_title.to_string()
    };
    let description = strip_description(item.description.as_deref());
    let department = {
        let value = item.department.as_deref().unwrap_or("").trim();
        if value.is_empty() {
            None
        } else {
            Some(value.to_string())
        }
    };

    let mut job = Job::new(
        link,
        title,
        slug.to_string(),
        AtsType::Teamtailor,
        Some(ats_id),
    );
    job.location = format_location(item);
    job.is_remote = extract_remote(item);
    job.department = department;
    job.posted_at = parse_pubdate(item.pub_date.as_deref());
    job.description = description;
    Some(job)
}

fn strip_description(raw: Option<&str>) -> Option<String> {
    let raw = raw?;
    if raw.is_empty() {
        return None;
    }
    let cleaned = strip_html(raw);
    if cleaned.is_empty() {
        None
    } else {
        Some(truncate_chars(&cleaned, 25_000))
    }
}

fn format_location(item: &RssItem) -> Option<String> {
    let mut labels: Vec<String> = Vec::new();
    for location in &item.locations {
        let mut parts = Vec::new();
        if let Some(city) = &location.city {
            let value = city.trim();
            if !value.is_empty() {
                parts.push(value.to_string());
            }
        }
        if let Some(country) = &location.country {
            let value = country.trim();
            if !value.is_empty() {
                parts.push(value.to_string());
            }
        }
        let label = if parts.is_empty() {
            location.name.as_deref().unwrap_or("").trim().to_string()
        } else {
            parts.join(", ")
        };
        if !label.is_empty() && !labels.contains(&label) {
            labels.push(label);
        }
    }
    if labels.is_empty() {
        None
    } else {
        Some(labels.join("; "))
    }
}

fn extract_remote(item: &RssItem) -> Option<bool> {
    let status = item
        .remote_status
        .as_deref()
        .unwrap_or("")
        .trim()
        .to_lowercase();
    match status.as_str() {
        "fully" => Some(true),
        "none" => Some(false),
        _ => None,
    }
}

fn parse_pubdate(value: Option<&str>) -> Option<String> {
    let value = value?.trim();
    if value.is_empty() {
        return None;
    }
    DateTime::parse_from_rfc2822(value)
        .ok()
        .or_else(|| {
            chrono::DateTime::<chrono::FixedOffset>::parse_from_str(
                value,
                "%a, %d %b %Y %H:%M:%S %z",
            )
            .ok()
        })
        .map(|parsed| {
            parsed
                .with_timezone(&Utc)
                .to_rfc3339_opts(SecondsFormat::Secs, false)
        })
}
