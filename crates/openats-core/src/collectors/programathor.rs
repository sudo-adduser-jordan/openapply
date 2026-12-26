use async_trait::async_trait;
use futures_util::future::join_all;
use regex::Regex;
use serde_json::{Map, Value};
use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use crate::collectors::helpers::{html_unescape, strip_html, truncate_chars};
use crate::collectors::{Collector, CollectorContext};
use crate::error::{AppError, Result};
use crate::http::{header_map, HttpClient, RequestOptions};
use crate::models::{AtsType, EmploymentType, Job};

const API_ROOT: &str = "https://programathor.com.br";
const DEFAULT_MAX_PAGES: usize = 200;
const MAX_RETRIES: u32 = 4;
const RETRY_BASE_DELAY: f64 = 2.0;

const EMPLOYMENT_MAP: &[(&str, EmploymentType)] = &[
    ("clt", EmploymentType::FullTime),
    ("pj", EmploymentType::Contract),
    ("estágio", EmploymentType::Intern),
    ("estagio", EmploymentType::Intern),
    ("freelance", EmploymentType::Contract),
    ("temporário", EmploymentType::Temporary),
    ("temporario", EmploymentType::Temporary),
];

struct Patterns {
    meta_tag: Regex,
    attr: Regex,
    detail_description: Regex,
    card: Regex,
    title: Regex,
    briefcase: Regex,
    location: Regex,
    company_type: Regex,
    salary: Regex,
    contract: Regex,
    skill_tag: Regex,
    nova_suffix: Regex,
    brl_number: Regex,
}

fn patterns() -> &'static Patterns {
    static PATTERNS: OnceLock<Patterns> = OnceLock::new();
    PATTERNS.get_or_init(|| Patterns {
        meta_tag: Regex::new(r"(?is)<meta\b([^>]*)>").unwrap(),
        attr: Regex::new(r#"(?is)([a-zA-Z_:][-a-zA-Z0-9_:.]*)\s*=\s*(?:"([^"]*)"|'([^']*)')"#)
            .unwrap(),
        detail_description: Regex::new(
            r#"(?is)<(?:div|section|article)[^>]+class=["'][^"']*(?:job-description|description|job-detail)[^"']*["'][^>]*>(?P<body>.*?)</(?:div|section|article)>"#,
        )
        .unwrap(),
        card: Regex::new(
            r#"(?s)<div class="cell-list[^"]*">\s*<a[^>]+href="(/jobs/(?P<id>\d+)-[^"]+)"\s*>(?P<body>.*?)</a>\s*</div>"#,
        )
        .unwrap(),
        title: Regex::new(
            r"(?s)<h3[^>]*>(?P<t>.*?)(?:<span[^>]*>NOVA</span>)?</h3>",
        )
        .unwrap(),
        briefcase: Regex::new(r"<i[^>]+fa-briefcase[^>]*>\s*</i>(?P<v>[^<]+)").unwrap(),
        location: Regex::new(r"<i[^>]+fa-map-marker-alt[^>]*>\s*</i>(?P<v>[^<]+)").unwrap(),
        company_type: Regex::new(r"<i[^>]+fa-building[^>]*>\s*</i>(?P<v>[^<]+)").unwrap(),
        salary: Regex::new(r"<i[^>]+fa-money-bill-alt[^>]*>\s*</i>(?P<v>[^<]+)").unwrap(),
        contract: Regex::new(r"<i[^>]+fa-file-alt[^>]*>\s*</i>(?P<v>[^<]+)").unwrap(),
        skill_tag: Regex::new(r"<span class='tag-list[^']*'>([^<]+)</span>").unwrap(),
        nova_suffix: Regex::new(r"\s*NOVA\s*$").unwrap(),
        brl_number: Regex::new(r"R\$\s*([\d.,]+)").unwrap(),
    })
}

#[derive(Debug, Clone, Copy, Default)]
pub struct ProgramathorCollector;

pub fn create() -> Box<dyn Collector> {
    Box::new(ProgramathorCollector)
}

fn extract(body: &str, pattern: &Regex) -> String {
    pattern
        .captures(body)
        .and_then(|c| c.name("v"))
        .map(|m| m.as_str().trim().to_string())
        .unwrap_or_default()
}

fn normalize_location(raw: &str) -> Option<String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    if raw.to_lowercase() == "remoto" {
        return Some("Remote, Brazil".to_string());
    }
    Some(format!("{raw}, Brazil"))
}

fn parse_brl_amount(raw: &str) -> Option<f64> {
    if raw.is_empty() {
        return None;
    }
    let cleaned = raw.replace('.', "").replace(',', ".");
    cleaned.parse::<f64>().ok().filter(|v| *v > 0.0)
}

fn parse_salary(raw: &str) -> (Option<f64>, Option<f64>, Option<String>) {
    if raw.is_empty() {
        return (None, None, None);
    }
    let pats = patterns();
    let nums: Vec<&str> = pats
        .brl_number
        .captures_iter(raw)
        .filter_map(|c| c.get(1).map(|m| m.as_str()))
        .collect();
    if nums.is_empty() {
        return (None, None, None);
    }
    let parsed: Vec<f64> = nums.iter().filter_map(|n| parse_brl_amount(n)).collect();
    if parsed.is_empty() {
        return (None, None, None);
    }
    if parsed.len() == 1 {
        let value = parsed[0];
        let lower = raw.to_lowercase();
        if lower.contains("até") || lower.contains("ate") {
            return (None, Some(value), Some("BRL".to_string()));
        }
        if lower.contains("partir") {
            return (Some(value), None, Some("BRL".to_string()));
        }
        return (None, Some(value), Some("BRL".to_string()));
    }
    (
        Some(parsed[0]),
        Some(*parsed.last().unwrap()),
        Some("BRL".to_string()),
    )
}

fn extract_meta_description(text: &str) -> Option<String> {
    let pats = patterns();
    for tag in pats.meta_tag.captures_iter(text) {
        let attrs_raw = tag.get(1).map(|m| m.as_str()).unwrap_or("");
        let mut attrs: HashMap<String, String> = HashMap::new();
        for cap in pats.attr.captures_iter(attrs_raw) {
            let name = cap
                .get(1)
                .map(|m| m.as_str().to_lowercase())
                .unwrap_or_default();
            let value = cap
                .get(2)
                .or_else(|| cap.get(3))
                .map(|m| m.as_str())
                .unwrap_or("");
            attrs.insert(name, html_unescape(value));
        }
        let kind = attrs
            .get("name")
            .filter(|v| !v.is_empty())
            .or_else(|| attrs.get("property"))
            .cloned()
            .unwrap_or_default()
            .to_lowercase();
        if kind != "description" && kind != "og:description" {
            continue;
        }
        let content = attrs.get("content").map(String::as_str).unwrap_or("");
        let cleaned = strip_html(content);
        if !cleaned.is_empty() {
            return Some(cleaned);
        }
    }
    None
}

fn extract_description(text: &str) -> Option<String> {
    let pats = patterns();
    if let Some(caps) = pats.detail_description.captures(text) {
        let cleaned = strip_html(caps.name("body").map(|m| m.as_str()).unwrap_or(""));
        if !cleaned.is_empty() {
            return Some(cleaned);
        }
    }
    extract_meta_description(text)
}

fn parse_card(ats_id: &str, href: &str, body: &str) -> Option<Job> {
    let pats = patterns();
    let title_match = pats.title.captures(body)?;
    let title_html = title_match.name("t").map(|m| m.as_str()).unwrap_or("");
    let title = strip_html(title_html);
    let title = pats.nova_suffix.replace(&title, "").trim().to_string();
    if title.is_empty() {
        return None;
    }

    let company_raw = strip_html(&extract(body, &pats.briefcase));
    let company = if company_raw.is_empty() {
        "Unknown".to_string()
    } else {
        company_raw
    };
    let location_raw = extract(body, &pats.location);
    let location = normalize_location(&location_raw);
    let company_type = strip_html(&extract(body, &pats.company_type));
    let salary_raw = strip_html(&extract(body, &pats.salary));
    let contract_raw = strip_html(&extract(body, &pats.contract));

    let employment_type = if contract_raw.is_empty() {
        None
    } else {
        let lower = contract_raw.to_lowercase();
        EMPLOYMENT_MAP
            .iter()
            .find(|entry| entry.0 == lower.as_str())
            .map(|entry| entry.1.as_str().to_string())
    };

    let (salary_min, salary_max, salary_currency) = parse_salary(&salary_raw);

    let skills: Vec<String> = pats
        .skill_tag
        .captures_iter(body)
        .filter_map(|c| c.get(1))
        .map(|m| strip_html(m.as_str()).trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();

    let is_remote = !location_raw.is_empty() && location_raw.to_lowercase().contains("remoto");

    let mut raw = Map::new();
    if !skills.is_empty() {
        let limited: Vec<Value> = skills.iter().take(30).cloned().map(Value::String).collect();
        raw.insert("skills".to_string(), Value::Array(limited));
    }
    if !company_type.is_empty() {
        raw.insert("company_type".to_string(), Value::String(company_type));
    }
    if !salary_raw.is_empty() && salary_min.is_none() && salary_max.is_none() {
        raw.insert("salary_text".to_string(), Value::String(salary_raw));
    }

    let mut job = Job::new(
        format!("{API_ROOT}{href}"),
        title,
        company,
        AtsType::Programathor,
        Some(ats_id.to_string()),
    );
    job.location = location;
    job.is_remote = Some(is_remote);
    job.salary_currency = salary_currency;
    job.salary_period = Some("MONTH".to_string());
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
    let pats = patterns();
    let mut jobs = Vec::new();
    for caps in pats.card.captures_iter(html) {
        let ats_id = caps.name("id").map(|m| m.as_str()).unwrap_or("");
        let href = caps.get(1).map(|m| m.as_str()).unwrap_or("");
        let body = caps.name("body").map(|m| m.as_str()).unwrap_or("");
        if let Some(job) = parse_card(ats_id, href, body) {
            jobs.push(job);
        }
    }
    jobs
}

async fn request_html(client: &HttpClient, url: &str) -> Result<String> {
    let result = client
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
                    ("Accept-Language", "pt-BR,pt;q=0.9,en;q=0.8"),
                ]),
                max_retries: MAX_RETRIES,
                retry_base_delay: RETRY_BASE_DELAY,
                retryable_statuses: vec![429],
                ..Default::default()
            },
        )
        .await;
    match result {
        Ok(response) => Ok(response.text().await?),
        Err(AppError::Status(403)) => Err(AppError::Collector(format!(
            "Programathor returned 403 for {url} — site geo-blocks non-Brazilian IPs; set the PROXY env variable or pass proxy_url to the collector"
        ))),
        Err(err) => Err(err),
    }
}

async fn fetch_page(client: &HttpClient, page: usize) -> Result<Vec<Job>> {
    let url = format!("{API_ROOT}/jobs?page={page}");
    let text = request_html(client, &url).await?;
    Ok(parse_listing(&text))
}

async fn description_for_url(client: &HttpClient, url: &str) -> Option<String> {
    match request_html(client, url).await {
        Ok(text) => extract_description(&text)
            .map(|d| truncate_chars(&d, 25_000))
            .filter(|d| !d.is_empty()),
        Err(_) => None,
    }
}

#[async_trait]
impl Collector for ProgramathorCollector {
    fn ats(&self) -> AtsType {
        AtsType::Programathor
    }

    async fn fetch(&self, ctx: &CollectorContext) -> Result<Vec<Job>> {
        let mut seen_ids: HashSet<String> = HashSet::new();
        let mut jobs: Vec<Job> = Vec::new();

        let mut consecutive_empty = 0usize;
        let mut page = 1usize;
        while page <= DEFAULT_MAX_PAGES && consecutive_empty < 3 {
            let page_jobs = fetch_page(&ctx.client, page).await?;
            let new_count = page_jobs
                .iter()
                .filter(|j| {
                    j.ats_id
                        .as_ref()
                        .map(|id| !seen_ids.contains(id))
                        .unwrap_or(false)
                })
                .count();
            for job in page_jobs {
                let Some(ats_id) = job.ats_id.clone() else {
                    continue;
                };
                if seen_ids.contains(&ats_id) {
                    continue;
                }
                seen_ids.insert(ats_id);
                jobs.push(job);
            }
            if new_count == 0 {
                consecutive_empty += 1;
            } else {
                consecutive_empty = 0;
            }
            page += 1;
        }

        if ctx.include_descriptions && !jobs.is_empty() {
            let client = &ctx.client;
            let futures = jobs.iter().map(move |job| {
                let client = client;
                async move {
                    if job.description.is_some() {
                        None
                    } else {
                        description_for_url(client, &job.url).await
                    }
                }
            });
            let descriptions = join_all(futures).await;
            for (job, description) in jobs.iter_mut().zip(descriptions) {
                if job.description.is_none() {
                    if let Some(description) = description {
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
        Ok(description_for_url(&ctx.client, &job.url).await)
    }
}
