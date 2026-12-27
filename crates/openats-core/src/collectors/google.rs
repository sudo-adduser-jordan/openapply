use std::collections::HashSet;
use std::sync::OnceLock;

use async_trait::async_trait;
use futures_util::future::join_all;
use regex::Regex;
use reqwest::Method;
use scraper::{ElementRef, Html, Node, Selector};

use crate::collectors::helpers::{html_unescape, truncate_chars};
use crate::collectors::{Collector, CollectorContext};
use crate::error::{AppError, Result};
use crate::http::{header_map, RequestOptions};
use crate::models::{AtsType, Job};

const LISTING_URL: &str = "https://www.google.com/about/careers/applications/jobs/results";
const APPLICATIONS_BASE: &str = "https://www.google.com/about/careers/applications/";
const MAX_PAGES: usize = 500;
const DETAIL_CONCURRENCY: usize = 8;
const PAGES_WITHOUT_NEW: usize = 3;
const MIN_COMPLETE: f64 = 0.95;
const SECTION_HEADINGS: &[&str] = &[
    "About the job",
    "Minimum qualifications",
    "Preferred qualifications",
    "Responsibilities",
    "Benefits",
];

#[derive(Debug, Clone, Copy, Default)]
pub struct GoogleCollector;

pub fn create() -> Box<dyn Collector> {
    Box::new(GoogleCollector)
}

fn chip_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r#"(?i)<i[^>]+>(?P<icon>place|corporate_fare)</i>(?:<i[^>]*>[^<]*</i>)?<span[^>]*>(?P<value>[^<]{1,200})</span>"#,
        )
        .unwrap()
    })
}

fn total_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"(?i)([\d,]+)\s+jobs? matched"#).unwrap())
}

fn meta_desc_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"(?s)<meta[^>]+name=["']description["'][^>]+content=["']([^"']+)"#).unwrap()
    })
}

fn blank_lines_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\n{3,}").unwrap())
}

fn google_headers() -> reqwest::header::HeaderMap {
    header_map(&[
        ("User-Agent", "Mozilla/5.0"),
        ("Accept", "text/html,application/xhtml+xml"),
        ("Accept-Language", "en-US,en;q=0.9"),
    ])
}

async fn fetch_page(ctx: &CollectorContext, page: usize) -> Result<String> {
    let mut params: Vec<(String, String)> = vec![("hl".to_string(), "en_US".to_string())];
    if page > 1 {
        params.push(("page".to_string(), page.to_string()));
    }
    let options = RequestOptions {
        headers: google_headers(),
        params,
        max_retries: 3,
        retry_base_delay: 1.5,
        retryable_statuses: vec![429],
        allow_not_found: true,
        ..Default::default()
    };
    match ctx.client.request(Method::GET, LISTING_URL, options).await {
        Ok(response) => {
            let status = response.status().as_u16();
            if status == 200 {
                Ok(response.text().await?)
            } else {
                Err(AppError::collector(format!(
                    "Google returned {} at page={}",
                    status, page
                )))
            }
        }
        Err(AppError::Status(code)) => Err(AppError::collector(format!(
            "Google returned {} at page={}",
            code, page
        ))),
        Err(err) => Err(err),
    }
}

fn announced_total(html: &str) -> Option<usize> {
    let captures = total_re().captures(html)?;
    let digits = captures[1].replace(',', "");
    digits.parse::<usize>().ok()
}

fn extract_id(full_url: &str) -> String {
    let path = match url::Url::parse(full_url) {
        Ok(url) => url.path().to_string(),
        Err(_) => full_url.split('?').next().unwrap_or(full_url).to_string(),
    };
    let trimmed = path.trim_end_matches('/');
    let last = trimmed.rsplit('/').next().unwrap_or("");
    if let Some((head, _)) = last.split_once('-') {
        head.to_string()
    } else {
        last.to_string()
    }
}

fn parse_page(html_text: &str) -> Vec<Job> {
    let document = Html::parse_document(html_text);
    let selector = Selector::parse("a[aria-label][href]").unwrap();
    let mut jobs: Vec<Job> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for anchor in document.select(&selector) {
        let Some(aria) = anchor.value().attr("aria-label") else {
            continue;
        };
        if !aria.starts_with("Learn more about") {
            continue;
        }
        let Some(href) = anchor.value().attr("href") else {
            continue;
        };
        let Ok(base) = url::Url::parse(APPLICATIONS_BASE) else {
            continue;
        };
        let Ok(mut joined) = base.join(href) else {
            continue;
        };
        joined.set_query(None);
        joined.set_fragment(None);
        let full_url = joined.to_string();
        let ats_id = extract_id(&full_url);
        if ats_id.is_empty() || !seen.insert(ats_id.clone()) {
            continue;
        }
        let title = aria.strip_prefix("Learn more about").unwrap_or("").trim();
        let title = if title.is_empty() {
            "Untitled".to_string()
        } else {
            title.to_string()
        };
        jobs.push(Job::new(
            full_url,
            title,
            "Google",
            AtsType::Google,
            Some(ats_id),
        ));
    }
    jobs
}

fn element_text_lines(element: &ElementRef<'_>) -> String {
    let parts: Vec<String> = element
        .text()
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_string)
        .collect();
    parts.join("\n")
}

fn element_text_compact(element: &ElementRef<'_>) -> String {
    element.text().map(str::trim).collect::<Vec<_>>().join("")
}

fn has_descendant_tag(element: &ElementRef<'_>, tags: &[&str]) -> bool {
    element
        .descendants()
        .any(|node| matches!(node.value(), Node::Element(el) if tags.contains(&el.name())))
}

fn collect_section_body(heading: &ElementRef<'_>) -> String {
    let mut parent_node = heading.parent();
    for _ in 0..4 {
        let Some(node) = parent_node else {
            break;
        };
        let Some(parent_element) = ElementRef::wrap(node.clone()) else {
            break;
        };
        if has_descendant_tag(&parent_element, &["ul", "ol", "p"]) {
            let h3_count = parent_element
                .descendants()
                .filter(|descendant| {
                    matches!(descendant.value(), Node::Element(el) if el.name() == "h3")
                })
                .count();
            if h3_count <= 1 {
                let mut text = element_text_lines(&parent_element);
                let heading_text = element_text_compact(heading);
                if !heading_text.is_empty() && text.starts_with(&heading_text) {
                    let rest = text[heading_text.len()..].to_string();
                    text = rest
                        .trim_start_matches(|ch| ch == ':' || ch == '\n' || ch == ' ')
                        .to_string();
                }
                return text;
            }
        }
        parent_node = node.parent();
    }
    let mut parts: Vec<String> = Vec::new();
    let mut sibling = heading.next_sibling();
    while let Some(node) = sibling {
        let next = node.next_sibling();
        match node.value() {
            Node::Element(element) => {
                if element.name() == "h3" {
                    break;
                }
                if let Some(element) = ElementRef::wrap(node.clone()) {
                    let text = element_text_lines(&element);
                    if !text.is_empty() {
                        parts.push(text);
                    }
                }
            }
            Node::Text(text) => {
                let trimmed = (&**text).trim();
                if !trimmed.is_empty() {
                    parts.push(trimmed.to_string());
                }
            }
            _ => {}
        }
        sibling = next;
    }
    parts.join("\n").trim().to_string()
}

fn meta_description(html: &str) -> Option<String> {
    let captures = meta_desc_re().captures(html)?;
    let decoded = html_unescape(&captures[1]);
    let trimmed = decoded.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn extract_full_description(html: &str) -> Option<String> {
    let document = Html::parse_document(html);
    let h3_selector = Selector::parse("h3").unwrap();
    let mut sections: Vec<(&str, String)> = Vec::new();
    for &heading_label in SECTION_HEADINGS {
        let target = heading_label.to_lowercase();
        let mut found: Option<ElementRef<'_>> = None;
        for heading in document.select(&h3_selector) {
            let text = element_text_compact(&heading);
            let normalized = text.trim().trim_end_matches(':').to_lowercase();
            if normalized == target {
                found = Some(heading);
                break;
            }
        }
        if let Some(heading) = found {
            let body_text = collect_section_body(&heading);
            if !body_text.is_empty() {
                sections.push((heading_label, body_text));
            }
        }
    }
    if sections.is_empty() {
        return meta_description(html);
    }
    let mut parts: Vec<String> = Vec::new();
    for (label, body) in sections {
        if label == "About the job" {
            parts.push(body);
        } else {
            parts.push(format!("{}\n{}", label, body));
        }
    }
    let text = parts.join("\n\n");
    let collapsed = blank_lines_re().replace_all(&text, "\n\n");
    let trimmed = collapsed.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn apply_detail_to_job(job: &mut Job, html: &str) {
    if let Some(description) = extract_full_description(html) {
        let empty = job
            .description
            .as_deref()
            .map(|value| value.is_empty())
            .unwrap_or(true);
        if !description.is_empty() && empty {
            job.description = Some(truncate_chars(&description, 25_000));
        }
    }
    for captures in chip_re().captures_iter(html) {
        let icon = &captures["icon"];
        let value = html_unescape(&captures["value"]).trim().to_string();
        if value.is_empty() {
            continue;
        }
        let location_empty = job
            .location
            .as_deref()
            .map(|location| location.is_empty())
            .unwrap_or(true);
        if icon == "place" && location_empty {
            job.location = Some(value.clone());
        }
        if icon == "corporate_fare" && job.team.is_none() {
            job.team = Some(value);
        }
    }
}

async fn enrich_one(ctx: &CollectorContext, job: &mut Job) {
    let url = job.url.clone();
    let options = RequestOptions {
        headers: google_headers(),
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
    apply_detail_to_job(job, &html_text);
}

async fn enrich_details(ctx: &CollectorContext, jobs: &mut [Job]) {
    for chunk in jobs.chunks_mut(DETAIL_CONCURRENCY) {
        let futures = chunk.iter_mut().map(|job| enrich_one(ctx, job));
        join_all(futures).await;
    }
}

#[async_trait]
impl Collector for GoogleCollector {
    fn ats(&self) -> AtsType {
        AtsType::Google
    }

    async fn fetch(&self, ctx: &CollectorContext) -> Result<Vec<Job>> {
        let mut seen: HashSet<String> = HashSet::new();
        let mut all_jobs: Vec<Job> = Vec::new();
        let mut total: Option<usize> = None;
        let mut without_new = 0usize;
        for page_num in 1..=MAX_PAGES {
            let mut html_text = fetch_page(ctx, page_num).await?;
            if page_num == 1 {
                total = announced_total(&html_text);
            }
            let mut new_jobs: Vec<Job> = parse_page(&html_text)
                .into_iter()
                .filter(|job| match &job.ats_id {
                    Some(id) => !seen.contains(id),
                    None => true,
                })
                .collect();
            let short = total.is_some_and(|count| all_jobs.len() < count);
            if new_jobs.is_empty() && short {
                html_text = fetch_page(ctx, page_num).await?;
                new_jobs = parse_page(&html_text)
                    .into_iter()
                    .filter(|job| match &job.ats_id {
                        Some(id) => !seen.contains(id),
                        None => true,
                    })
                    .collect();
            }
            if new_jobs.is_empty() {
                without_new += 1;
                if !short || without_new >= PAGES_WITHOUT_NEW {
                    break;
                }
                continue;
            }
            without_new = 0;
            for job in &new_jobs {
                if let Some(id) = &job.ats_id {
                    seen.insert(id.clone());
                }
            }
            all_jobs.extend(new_jobs);
        }
        if let Some(total) = total {
            if (all_jobs.len() as f64) < (total as f64) * MIN_COMPLETE {
                return Err(AppError::collector(format!(
                    "Google careers listed {} of {} jobs",
                    all_jobs.len(),
                    total
                )));
            }
        }
        if ctx.include_descriptions && !all_jobs.is_empty() {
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
