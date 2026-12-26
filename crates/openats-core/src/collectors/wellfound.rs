use std::collections::HashSet;
use std::sync::OnceLock;

use async_trait::async_trait;
use futures_util::future::join_all;
use regex::Regex;
use reqwest::Method;
use serde_json::{json, Value};

use crate::collectors::helpers::truncate_chars;
use crate::collectors::{Collector, CollectorContext};
use crate::error::{AppError, Result};
use crate::http::{header_map, HttpClient, RequestOptions};
use crate::models::{AtsType, Job};

const WELLFOUND_BASE: &str = "https://wellfound.com";
const FIRECRAWL_BASE: &str = "https://api.firecrawl.dev";
const MAX_RETRIES: u32 = 3;
const RETRY_BASE_DELAY: f64 = 2.0;

const DEFAULT_ROLE_SLUGS: &[&str] = &[
    "software-engineer",
    "frontend-engineer",
    "backend-engineer",
    "fullstack-engineer",
    "mobile-engineer",
    "data-engineer",
    "data-scientist",
    "machine-learning-engineer",
    "devops-engineer",
    "engineering-manager",
    "founding-engineer",
    "product-manager",
    "designer",
    "ux-designer",
    "product-designer",
    "marketing-manager",
    "growth-marketing-manager",
    "content-marketing-manager",
    "account-executive",
    "customer-success-manager",
    "operations-manager",
    "finance-manager",
    "founders-associate",
];

#[derive(Debug, Clone, Copy)]
pub struct WellfoundCollector;

#[async_trait]
impl Collector for WellfoundCollector {
    fn ats(&self) -> AtsType {
        AtsType::Wellfound
    }

    async fn fetch(&self, ctx: &CollectorContext) -> Result<Vec<Job>> {
        let api_key = match firecrawl_api_key() {
            Some(api_key) => api_key,
            None => {
                return Err(AppError::collector(
                    "Wellfound requires a Firecrawl API key — the site is gated behind Akamai and won't respond to direct httpx requests. Pass firecrawl_api_key=… to the collector or set the FIRECRAWL_API_KEY env variable.",
                ));
            }
        };

        let mut urls = vec![format!("{WELLFOUND_BASE}/jobs")];
        for slug in DEFAULT_ROLE_SLUGS {
            urls.push(format!("{WELLFOUND_BASE}/role/{slug}"));
        }
        let fetch_futures = urls.into_iter().map(|url| {
            let client = ctx.client.clone();
            let api_key = api_key.clone();
            async move { fetch_url(&client, &api_key, &url).await }
        });
        let fetch_results = join_all(fetch_futures).await;

        let mut jobs = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        for result in fetch_results {
            for job in result? {
                if let Some(ats_id) = job.ats_id.clone() {
                    if seen.insert(ats_id) {
                        jobs.push(job);
                    }
                }
            }
        }

        if ctx.include_descriptions && !jobs.is_empty() {
            let enrich_futures = jobs.iter().map(|job| {
                let client = ctx.client.clone();
                let api_key = api_key.clone();
                let url = job.url.clone();
                let title = job.title.clone();
                async move { enrich_description(&client, &api_key, &url, &title).await }
            });
            let descriptions = join_all(enrich_futures).await;
            for (job, description) in jobs.iter_mut().zip(descriptions) {
                if let Some(description) = description {
                    let existing_falsy = job
                        .description
                        .as_deref()
                        .map(|value| value.is_empty())
                        .unwrap_or(true);
                    if existing_falsy {
                        job.description = Some(description);
                    }
                }
            }
        }

        Ok(jobs)
    }

    async fn get_description(&self, ctx: &CollectorContext, job: &Job) -> Result<Option<String>> {
        if let Some(description) = &job.description {
            if !description.is_empty() {
                return Ok(Some(description.clone()));
            }
        }
        let Some(api_key) = firecrawl_api_key() else {
            return Ok(None);
        };
        match firecrawl_collect(&ctx.client, &api_key, &job.url).await {
            Ok(markdown) if !markdown.is_empty() => {
                if let Some(description) = description_from_markdown(&markdown, &job.title) {
                    let description = truncate_chars(&description, 25_000);
                    let existing_falsy = job
                        .description
                        .as_deref()
                        .map(|value| value.is_empty())
                        .unwrap_or(true);
                    if !description.is_empty() && existing_falsy {
                        return Ok(Some(description));
                    }
                }
                Ok(job.description.clone())
            }
            _ => Ok(job.description.clone()),
        }
    }
}

pub fn create() -> Box<dyn Collector> {
    Box::new(WellfoundCollector)
}

fn firecrawl_api_key() -> Option<String> {
    std::env::var("FIRECRAWL_API_KEY")
        .ok()
        .filter(|value| !value.is_empty())
}

async fn fetch_url(client: &HttpClient, api_key: &str, url: &str) -> Result<Vec<Job>> {
    let markdown = firecrawl_collect(client, api_key, url).await?;
    if markdown.is_empty() {
        return Ok(Vec::new());
    }
    Ok(parse_markdown(&markdown))
}

async fn enrich_description(
    client: &HttpClient,
    api_key: &str,
    url: &str,
    title: &str,
) -> Option<String> {
    let markdown = match firecrawl_collect(client, api_key, url).await {
        Ok(markdown) => markdown,
        Err(_) => return None,
    };
    if markdown.is_empty() {
        return None;
    }
    let description = description_from_markdown(&markdown, title)?;
    Some(truncate_chars(&description, 25_000))
}

async fn firecrawl_collect(client: &HttpClient, api_key: &str, url: &str) -> Result<String> {
    let body = json!({"url": url, "formats": ["markdown"]});
    let authorization = format!("Bearer {api_key}");
    let options = RequestOptions {
        headers: header_map(&[
            ("Authorization", authorization.as_str()),
            ("Content-Type", "application/json"),
        ]),
        json: Some(body),
        max_retries: MAX_RETRIES,
        retry_base_delay: RETRY_BASE_DELAY,
        retryable_statuses: vec![408, 429],
        allow_not_found: true,
        ..Default::default()
    };
    let endpoint = format!("{FIRECRAWL_BASE}/v1/collect");
    match client.request(Method::POST, &endpoint, options).await {
        Ok(response) => {
            let status = response.status().as_u16();
            if status == 200 {
                let payload: Value = match response.json().await {
                    Ok(payload) => payload,
                    Err(_) => return Ok(String::new()),
                };
                let markdown = payload
                    .get("data")
                    .and_then(Value::as_object)
                    .and_then(|data| data.get("markdown"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                Ok(markdown)
            } else {
                let text = response.text().await.unwrap_or_default();
                let snippet: String = text.chars().take(200).collect();
                Err(AppError::collector(format!(
                    "Firecrawl returned {status} for {url}: {snippet}"
                )))
            }
        }
        Err(AppError::Status(status)) => Err(AppError::collector(format!(
            "Firecrawl returned {status} for {url}: "
        ))),
        Err(_) => Ok(String::new()),
    }
}

struct Marker {
    start: usize,
    end: usize,
    is_job: bool,
    company: String,
    ats_id: String,
    title: String,
    slug: String,
}

fn parse_markdown(markdown: &str) -> Vec<Job> {
    let mut markers = Vec::new();
    for captures in company_header_re().captures_iter(markdown) {
        let Some(full) = captures.get(0) else {
            continue;
        };
        let company = captures
            .get(1)
            .map(|value| value.as_str().to_string())
            .unwrap_or_default();
        markers.push(Marker {
            start: full.start(),
            end: full.end(),
            is_job: false,
            company,
            ats_id: String::new(),
            title: String::new(),
            slug: String::new(),
        });
    }
    for captures in title_re().captures_iter(markdown) {
        let Some(full) = captures.get(0) else {
            continue;
        };
        let title = captures
            .get(1)
            .map(|value| value.as_str().to_string())
            .unwrap_or_default();
        let ats_id = captures
            .get(2)
            .map(|value| value.as_str().to_string())
            .unwrap_or_default();
        let slug = captures
            .get(3)
            .map(|value| value.as_str().to_string())
            .unwrap_or_default();
        markers.push(Marker {
            start: full.start(),
            end: full.end(),
            is_job: true,
            company: String::new(),
            ats_id,
            title,
            slug,
        });
    }
    markers.sort_by_key(|marker| marker.start);

    let mut seen_ids: HashSet<String> = HashSet::new();
    let mut jobs = Vec::new();
    let mut current_company = "Unknown".to_string();
    for index in 0..markers.len() {
        let marker = &markers[index];
        if !marker.is_job {
            let name = marker.company.trim();
            current_company = if name.is_empty() {
                "Unknown".to_string()
            } else {
                name.to_string()
            };
            continue;
        }
        let ats_id = marker.ats_id.clone();
        if !seen_ids.insert(ats_id.clone()) {
            continue;
        }
        let title = marker.title.trim().to_string();
        let slug = marker.slug.clone();
        let url = format!("{WELLFOUND_BASE}/jobs/{ats_id}-{slug}");
        let window_start = marker.end;
        let window = if index + 1 < markers.len() {
            markdown
                .get(window_start..markers[index + 1].start)
                .unwrap_or("")
                .to_string()
        } else {
            markdown
                .get(window_start..)
                .map(|tail| tail.chars().take(800).collect::<String>())
                .unwrap_or_default()
        };
        let (location, is_remote, salary_min, salary_max, posted) = parse_job_window(&window);
        let has_salary = salary_min.map(|value| value != 0.0).unwrap_or(false)
            || salary_max.map(|value| value != 0.0).unwrap_or(false);
        let mut job = Job::new(
            url,
            title,
            current_company.clone(),
            AtsType::Wellfound,
            Some(ats_id),
        );
        job.location = location;
        job.is_remote = is_remote;
        job.salary_currency = if has_salary {
            Some("USD".to_string())
        } else {
            None
        };
        job.salary_period = if has_salary {
            Some("YEAR".to_string())
        } else {
            None
        };
        job.salary_min = salary_min;
        job.salary_max = salary_max;
        job.posted_at = posted;
        jobs.push(job);
    }
    jobs
}

fn description_from_markdown(markdown: &str, title: &str) -> Option<String> {
    if company_header_re().is_match(markdown) {
        return None;
    }
    let mut lines: Vec<String> = Vec::new();
    let mut skip_until_body = !title.is_empty();
    let title_lower = title.to_lowercase();
    for raw in markdown.lines() {
        let line = raw.trim();
        if line.is_empty() {
            if !lines.is_empty() && lines.last().map(|value| value.as_str()) != Some("") {
                lines.push(String::new());
            }
            continue;
        }
        if skip_until_body {
            if line.to_lowercase().contains(&title_lower) {
                skip_until_body = false;
            }
            continue;
        }
        if matches!(line, "Apply" | "Save" | "SaveApply") {
            continue;
        }
        if line.starts_with('[') && line.contains("wellfound.com/jobs/") {
            continue;
        }
        if parse_relative(line).is_some() {
            continue;
        }
        if line.contains('$') && parse_salary(line).is_some() {
            continue;
        }
        let cleaned = markdown_to_text(line);
        if !cleaned.is_empty() {
            lines.push(cleaned);
        }
    }
    let text = lines.join("\n");
    let text = text.trim();
    static BLANK_RE: OnceLock<Regex> = OnceLock::new();
    let blank_re = BLANK_RE.get_or_init(|| Regex::new(r"\n{3,}").unwrap());
    let text = blank_re.replace_all(text, "\n\n");
    let text = text.trim();
    if text.is_empty() {
        None
    } else {
        Some(text.to_string())
    }
}

fn markdown_to_text(value: &str) -> String {
    static IMAGE_RE: OnceLock<Regex> = OnceLock::new();
    static LINK_RE: OnceLock<Regex> = OnceLock::new();
    static FORMAT_RE: OnceLock<Regex> = OnceLock::new();
    static SPACE_RE: OnceLock<Regex> = OnceLock::new();
    let image_re = IMAGE_RE.get_or_init(|| Regex::new(r"!\[[^\]]*\]\([^)]+\)").unwrap());
    let link_re = LINK_RE.get_or_init(|| Regex::new(r"\[([^\]]+)\]\([^)]+\)").unwrap());
    let format_re = FORMAT_RE.get_or_init(|| Regex::new(r"[*_`#>]+").unwrap());
    let space_re = SPACE_RE.get_or_init(|| Regex::new(r"[ \t\r\f\v]+").unwrap());
    let value = image_re.replace_all(value, " ");
    let value = link_re.replace_all(value.as_ref(), "$1");
    let value = format_re.replace_all(value.as_ref(), "");
    let value = space_re.replace_all(value.as_ref(), " ");
    value.trim().to_string()
}

fn parse_job_window(
    window: &str,
) -> (
    Option<String>,
    Option<bool>,
    Option<f64>,
    Option<f64>,
    Option<String>,
) {
    let mut location = None;
    let mut is_remote = None;
    let mut salary_min = None;
    let mut salary_max = None;
    let mut posted = None;

    for raw in window.lines() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        if matches!(line, "SaveApply" | "Save" | "Apply") {
            continue;
        }
        if line.ends_with("Save") {
            continue;
        }
        if matches!(line, "Full-time" | "Part-time" | "Contract" | "Internship") {
            continue;
        }
        if line.contains('$') && salary_min.is_none() {
            if let Some((minimum, maximum)) = parse_salary(line) {
                salary_min = Some(minimum);
                salary_max = Some(maximum);
                continue;
            }
        }
        if posted.is_none() {
            if let Some(date) = parse_relative(line) {
                posted = Some(date);
                continue;
            }
        }
        if experience_re().is_match(line) {
            continue;
        }
        if let Some(remote_match) = remote_prefix_re().find(line) {
            is_remote = Some(true);
            let tail = line[remote_match.end()..]
                .trim_start_matches(|character| character == ' ' || character == '•');
            if location.is_none() {
                if tail.is_empty() {
                    location = Some("Remote".to_string());
                } else {
                    location = Some(tail.to_string());
                }
            }
            continue;
        }
        let lower = line.to_lowercase();
        if matches!(
            lower.as_str(),
            "in office" | "on-site" | "onsite" | "in-office"
        ) {
            is_remote = Some(false);
            continue;
        }
        if location.is_none() && !line.starts_with('[') && line.chars().count() < 120 {
            location = Some(line.to_string());
        }
    }

    (location, is_remote, salary_min, salary_max, posted)
}

fn parse_salary(text: &str) -> Option<(f64, f64)> {
    if let Some(captures) = salary_range_re().captures(text) {
        let first = captures.get(1)?.as_str();
        let first_suffix = captures.get(2).map(|value| value.as_str()).unwrap_or("");
        let second = captures.get(3)?.as_str();
        let second_suffix = captures.get(4).map(|value| value.as_str()).unwrap_or("");
        let effective_second_suffix = if second_suffix.is_empty() {
            first_suffix
        } else {
            second_suffix
        };
        let low = scale_salary(first, first_suffix);
        let high = scale_salary(second, effective_second_suffix);
        return Some((low, high));
    }
    if let Some(captures) = salary_single_re().captures(text) {
        if text.contains('$') {
            let amount = scale_salary(
                captures.get(1)?.as_str(),
                captures.get(2).map(|value| value.as_str()).unwrap_or(""),
            );
            return Some((amount, amount));
        }
    }
    None
}

fn scale_salary(number: &str, suffix: &str) -> f64 {
    let value = number.parse::<f64>().unwrap_or(0.0);
    if suffix.eq_ignore_ascii_case("k") {
        value * 1_000.0
    } else {
        value
    }
}

fn parse_relative(text: &str) -> Option<String> {
    if today_re().is_match(text) {
        return Some(chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, false));
    }
    let captures = relative_re().captures(text)?;
    let count = captures.get(1)?.as_str().parse::<i64>().ok()?;
    let unit = captures.get(2)?.as_str().to_lowercase();
    let seconds_per_unit: i64 = match unit.as_str() {
        "minute" => 60,
        "hour" => 3_600,
        "day" => 86_400,
        "week" => 86_400 * 7,
        "month" => 86_400 * 30,
        "year" => 86_400 * 365,
        _ => 0,
    };
    let delta = count.saturating_mul(seconds_per_unit);
    if delta == 0 {
        return None;
    }
    let timestamp = chrono::Utc::now() - chrono::Duration::seconds(delta);
    Some(timestamp.to_rfc3339_opts(chrono::SecondsFormat::Secs, false))
}

fn company_header_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"\[\*\*([^*\n]{1,200})\*\*\]\((https?://wellfound\.com/company/[^)]+)\)")
            .unwrap()
    })
}

fn title_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"\[([^\]\n]{2,200})\]\(https?://wellfound\.com/jobs/(\d+)-([a-z0-9-]+)\)")
            .unwrap()
    })
}

fn salary_range_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"\$(\d+(?:\.\d+)?)\s*([Kk]?)\s*[–-]\s*\$?(\d+(?:\.\d+)?)\s*([Kk]?)").unwrap()
    })
}

fn salary_single_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\$(\d+(?:\.\d+)?)\s*([Kk]?)").unwrap())
}

fn relative_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)^\s*(\d+)\s*(minute|hour|day|week|month|year)s?\s*ago\s*$").unwrap()
    })
}

fn today_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)^\s*(today|yesterday|just posted)\s*$").unwrap())
}

fn experience_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)^\s*(\d+)\s*years?\s*of\s*exp\b").unwrap())
}

fn remote_prefix_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)^\s*(?:remote(?:\s+only)?|fully\s+remote)\b\s*").unwrap())
}
