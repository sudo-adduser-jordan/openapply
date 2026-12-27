use async_trait::async_trait;
use regex::Regex;
use scraper::{Html, Selector};
use serde_json::{Map, Value};
use std::collections::HashSet;
use std::sync::OnceLock;

use crate::collectors::helpers::{apply_job_posting_json, find_job_posting_json};
use crate::collectors::{Collector, CollectorContext};
use crate::error::Result;
use crate::http::{header_map, HttpClient, RequestOptions};
use crate::models::{AtsType, EmploymentType, Job};

const BASE_URL: &str = "https://www.jobs.cz";
const MAX_RETRIES: u32 = 4;
const RETRY_BASE_DELAY: f64 = 1.5;
const DEFAULT_MAX_PAGES: usize = 60;

const LOCATION_SEEDS: &[&str] = &[
    "praha",
    "brno",
    "ostrava",
    "plzen",
    "liberec",
    "olomouc",
    "usti-nad-labem",
    "ceske-budejovice",
    "hradec-kralove",
    "pardubice",
    "zlin",
    "jihlava",
    "karlovy-vary",
    "zahranici",
];

const EMPLOYMENT_TYPE_MAP: &[(&str, EmploymentType)] = &[
    ("plný úvazek", EmploymentType::FullTime),
    ("hlavní pracovní poměr", EmploymentType::FullTime),
    ("částečný úvazek", EmploymentType::PartTime),
    ("brigáda", EmploymentType::PartTime),
    ("stáž", EmploymentType::Intern),
    ("dohoda o provedení práce", EmploymentType::Contract),
    ("dohoda o provedení činnosti", EmploymentType::Contract),
    ("dohoda o pracovní činnosti", EmploymentType::Contract),
];

struct Selectors {
    card: Selector,
    link: Selector,
    company: Selector,
    locality: Selector,
    body: Selector,
    tag: Selector,
}

fn build_selectors() -> Selectors {
    Selectors {
        card: Selector::parse("article.SearchResultCard").unwrap(),
        link: Selector::parse("a[data-jobad-id]").unwrap(),
        company: Selector::parse("span[translate='no']").unwrap(),
        locality: Selector::parse("li[data-test='serp-locality']").unwrap(),
        body: Selector::parse("div.SearchResultCard__body").unwrap(),
        tag: Selector::parse("span.Tag").unwrap(),
    }
}

fn salary_regex() -> &'static Regex {
    static SALARY_RE: OnceLock<Regex> = OnceLock::new();
    SALARY_RE.get_or_init(|| {
        Regex::new(r"(\d[\d\s\u{00a0}]*)\s*(?:[–\-]\s*(\d[\d\s\u{00a0}]*))?\s*Kč").unwrap()
    })
}

fn amount_ws_regex() -> &'static Regex {
    static WS_RE: OnceLock<Regex> = OnceLock::new();
    WS_RE.get_or_init(|| Regex::new(r"[\s\u{00a0}]+").unwrap())
}

fn ws_regex() -> &'static Regex {
    static WS_RE: OnceLock<Regex> = OnceLock::new();
    WS_RE.get_or_init(|| Regex::new(r"\s+").unwrap())
}

#[derive(Debug, Clone, Copy, Default)]
pub struct JobsCzCollector;

pub fn create() -> Box<dyn Collector> {
    Box::new(JobsCzCollector)
}

fn text_no_sep(el: scraper::ElementRef<'_>) -> String {
    el.text()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("")
}

fn text_with_space(el: scraper::ElementRef<'_>) -> String {
    el.text()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn absolutize(href: &str) -> String {
    if href.starts_with("http://") || href.starts_with("https://") {
        return href.to_string();
    }
    if let Some(rest) = href.strip_prefix("//") {
        return format!("https:{rest}");
    }
    if href.starts_with('/') {
        return format!("{BASE_URL}{href}");
    }
    format!("{BASE_URL}/{href}")
}

fn normalize_salary_whitespace(text: &str) -> String {
    let out = text.replace('\u{200d}', "").replace('\u{00a0}', " ");
    ws_regex().replace_all(&out, " ").trim().to_string()
}

fn parse_amount(raw: Option<&str>) -> Option<f64> {
    let raw = raw?;
    let cleaned = amount_ws_regex().replace_all(raw, "").into_owned();
    if cleaned.is_empty() || !cleaned.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    cleaned.parse::<f64>().ok()
}

fn parse_salary(text: Option<&str>) -> (Option<f64>, Option<f64>, Option<String>) {
    let Some(text) = text else {
        return (None, None, None);
    };
    if text.is_empty() {
        return (None, None, None);
    }
    let summary = text.to_string();
    let Some(caps) = salary_regex().captures(text) else {
        return (None, None, Some(summary));
    };
    let lo = parse_amount(caps.get(1).map(|m| m.as_str()));
    let hi = parse_amount(caps.get(2).map(|m| m.as_str()));
    (lo, hi, Some(summary))
}

fn employment_type_from_tags(tags: &[String]) -> Option<String> {
    for tag in tags {
        let lower = tag.to_lowercase();
        for &(needle, kind) in EMPLOYMENT_TYPE_MAP {
            if lower.contains(needle) {
                return Some(kind.as_str().to_string());
            }
        }
    }
    None
}

fn parse_card(card: scraper::ElementRef<'_>, sels: &Selectors) -> Option<Job> {
    let link = card.select(&sels.link).next()?;
    let ats_id = link
        .value()
        .attr("data-jobad-id")
        .unwrap_or("")
        .trim()
        .to_string();
    if ats_id.is_empty() {
        return None;
    }
    let attr_title = link.value().attr("data-test-ad-title");
    let raw_title = match attr_title {
        Some(v) if !v.is_empty() => v.to_string(),
        _ => text_no_sep(link),
    };
    let title = raw_title.trim().to_string();
    if title.is_empty() {
        return None;
    }
    let href = link.value().attr("href").unwrap_or("");
    if href.is_empty() {
        return None;
    }
    let url = absolutize(href);
    let url = url.split('?').next().unwrap_or(&url).to_string();

    let company = card
        .select(&sels.company)
        .next()
        .map(text_no_sep)
        .unwrap_or_default();

    let location = card.select(&sels.locality).next().map(text_with_space);

    let mut tag_texts: Vec<String> = Vec::new();
    let mut salary_text: Option<String> = None;
    if let Some(body) = card.select(&sels.body).next() {
        for tag in body.select(&sels.tag) {
            let text = text_with_space(tag);
            if text.is_empty() {
                continue;
            }
            let css_class = tag.value().attr("class").unwrap_or("");
            if css_class.contains("Tag--success") {
                salary_text = Some(normalize_salary_whitespace(&text));
            } else {
                tag_texts.push(text);
            }
        }
    }

    let (salary_min, salary_max, salary_summary) = parse_salary(salary_text.as_deref());
    let employment_type = employment_type_from_tags(&tag_texts);

    let mut raw = Map::new();
    if !tag_texts.is_empty() {
        let modality: Vec<Value> = tag_texts.iter().cloned().map(Value::String).collect();
        raw.insert("modality".to_string(), Value::Array(modality));
    }

    let has_salary = salary_min.is_some()
        || salary_summary
            .as_deref()
            .map(|s| !s.is_empty())
            .unwrap_or(false);

    let mut job = Job::new(
        url,
        title,
        if company.is_empty() {
            "Unknown".to_string()
        } else {
            company
        },
        AtsType::JobsCz,
        Some(ats_id),
    );
    job.location = location;
    job.country_iso = Some("CZ".to_string());
    job.language = Some("cs".to_string());
    job.salary_currency = if has_salary {
        Some("CZK".to_string())
    } else {
        None
    };
    job.salary_period = if has_salary {
        Some("MONTH".to_string())
    } else {
        None
    };
    job.salary_summary = salary_summary;
    job.salary_min = salary_min;
    job.salary_max = salary_max;
    job.employment_type = employment_type;
    job.raw = if raw.is_empty() {
        None
    } else {
        Some(Value::Object(raw))
    };
    Some(job)
}

fn parse_listing(html: &str) -> Vec<Job> {
    if html.is_empty() {
        return Vec::new();
    }
    let sels = build_selectors();
    let document = Html::parse_document(html);
    let mut jobs = Vec::new();
    for card in document.select(&sels.card) {
        if let Some(job) = parse_card(card, &sels) {
            jobs.push(job);
        }
    }
    jobs
}

async fn fetch_page(client: &HttpClient, url: &str, page: usize) -> Result<String> {
    let params = if page > 1 {
        vec![("page".to_string(), page.to_string())]
    } else {
        Vec::new()
    };
    let response = client
        .request(
            reqwest::Method::GET,
            url,
            RequestOptions {
                headers: header_map(&[
                    ("User-Agent", "Mozilla/5.0"),
                    ("Accept-Language", "cs-CZ,cs;q=0.9,en;q=0.5"),
                    ("Accept", "text/html,application/xhtml+xml"),
                    ("Cookie", "beta_bucket=6:B"),
                ]),
                params,
                max_retries: MAX_RETRIES,
                retry_base_delay: RETRY_BASE_DELAY,
                retryable_statuses: vec![429],
                allow_not_found: true,
                ..Default::default()
            },
        )
        .await?;
    if response.status().as_u16() == 404 {
        return Ok(String::new());
    }
    Ok(response.text().await?)
}

async fn run_seed(client: &HttpClient, seed: &str) -> Result<Vec<Job>> {
    let mut seen_ids: HashSet<String> = HashSet::new();
    let mut jobs: Vec<Job> = Vec::new();
    let url = format!("{BASE_URL}/prace/{seed}/");

    for page in 1..=DEFAULT_MAX_PAGES {
        let html = fetch_page(client, &url, page).await?;
        let page_jobs = parse_listing(&html);
        if page_jobs.is_empty() {
            break;
        }
        let mut new_on_page = 0usize;
        for job in page_jobs {
            let Some(ats_id) = job.ats_id.clone() else {
                continue;
            };
            if seen_ids.contains(&ats_id) {
                continue;
            }
            seen_ids.insert(ats_id);
            jobs.push(job);
            new_on_page += 1;
        }
        if new_on_page == 0 {
            break;
        }
    }
    Ok(jobs)
}

async fn enrich_job(client: &HttpClient, job: &mut Job) {
    let response = match client
        .request(
            reqwest::Method::GET,
            &job.url,
            RequestOptions {
                headers: header_map(&[
                    ("User-Agent", "Mozilla/5.0"),
                    ("Accept-Language", "cs-CZ,cs;q=0.9,en;q=0.5"),
                    ("Accept", "text/html,application/xhtml+xml"),
                    ("Cookie", "beta_bucket=6:B"),
                ]),
                max_retries: 1,
                allow_not_found: true,
                ..Default::default()
            },
        )
        .await
    {
        Ok(response) => response,
        Err(_) => return,
    };
    if response.status().as_u16() != 200 {
        return;
    }
    let Ok(html) = response.text().await else {
        return;
    };
    if let Some(posting) = find_job_posting_json(&html) {
        apply_job_posting_json(job, &posting, true);
    }
}

#[async_trait]
impl Collector for JobsCzCollector {
    fn ats(&self) -> AtsType {
        AtsType::JobsCz
    }

    async fn fetch(&self, ctx: &CollectorContext) -> Result<Vec<Job>> {
        let mut seen: HashSet<String> = HashSet::new();
        let mut all_jobs: Vec<Job> = Vec::new();

        for seed in LOCATION_SEEDS {
            let slice_jobs = match run_seed(&ctx.client, seed).await {
                Ok(jobs) => jobs,
                Err(_) => continue,
            };
            for job in slice_jobs {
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
        if ctx.include_descriptions && !all_jobs.is_empty() {
            for chunk in all_jobs.chunks_mut(4) {
                let futures = chunk.iter_mut().map(|job| enrich_job(&ctx.client, job));
                futures_util::future::join_all(futures).await;
            }
        }
        Ok(all_jobs)
    }

    async fn get_description(&self, ctx: &CollectorContext, job: &Job) -> Result<Option<String>> {
        if job
            .description
            .as_deref()
            .is_some_and(|value| !value.is_empty())
        {
            return Ok(job.description.clone());
        }
        let mut copy = job.clone();
        enrich_job(&ctx.client, &mut copy).await;
        Ok(copy.description)
    }
}
