use async_trait::async_trait;
use futures_util::future::join_all;
use regex::Regex;
use serde_json::{Map, Value};
use std::collections::HashSet;
use std::sync::OnceLock;

use crate::collectors::helpers::{html_unescape, parse_iso_datetime, truncate_chars};
use crate::collectors::{Collector, CollectorContext};
use crate::error::{AppError, Result};
use crate::http::{header_map, HttpClient, RequestOptions};
use crate::models::{AtsType, Job};

const API_URL: &str = "https://www.getmanfred.com/api/v2/public/offers";
const DETAIL_URL_TEMPLATE: &str = "https://www.getmanfred.com/api/v2/public/offers/{offer_id}";
const JOB_URL_TEMPLATE: &str = "https://www.getmanfred.com/job-offers/{slug}";
const DEFAULT_LANG: &str = "EN";
const DETAIL_CONCURRENCY: usize = 6;
const MAX_RETRIES: u32 = 3;
const RETRY_BASE_DELAY: f64 = 1.5;

struct Patterns {
    image: Regex,
    link: Regex,
    tag: Regex,
    markdown: Regex,
    crlf: Regex,
    horiz: Regex,
    blanks: Regex,
}

fn patterns() -> &'static Patterns {
    static PATTERNS: OnceLock<Patterns> = OnceLock::new();
    PATTERNS.get_or_init(|| Patterns {
        image: Regex::new(r"!\[[^\]]*\]\([^)]+\)").unwrap(),
        link: Regex::new(r"\[([^\]]+)\]\([^)]+\)").unwrap(),
        tag: Regex::new(r"<[^>]+>").unwrap(),
        markdown: Regex::new(r"[*_`#>]+").unwrap(),
        crlf: Regex::new(r"\r\n?").unwrap(),
        horiz: Regex::new(r"[ \t\f\v]+").unwrap(),
        blanks: Regex::new(r"\n{3,}").unwrap(),
    })
}

#[derive(Debug, Clone, Copy, Default)]
pub struct ManfredCollector;

pub fn create() -> Box<dyn Collector> {
    Box::new(ManfredCollector)
}

fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().map(|v| v != 0.0).unwrap_or(false),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

fn currency_code(symbol: &str) -> String {
    match symbol {
        "€" => "EUR".to_string(),
        "$" => "USD".to_string(),
        "£" => "GBP".to_string(),
        "¥" => "JPY".to_string(),
        "₣" => "CHF".to_string(),
        "kr" => "SEK".to_string(),
        other => other.chars().take(3).collect::<String>().to_uppercase(),
    }
}

fn format_location(value: Option<&Value>) -> Option<String> {
    let items = value?.as_array()?;
    if items.is_empty() {
        return None;
    }
    let cleaned: Vec<String> = items
        .iter()
        .filter_map(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect();
    if cleaned.is_empty() {
        return None;
    }
    Some(
        cleaned
            .iter()
            .take(5)
            .cloned()
            .collect::<Vec<_>>()
            .join(" | "),
    )
}

fn to_pos_float(value: Option<&Value>) -> Option<f64> {
    match value? {
        Value::Number(n) => n.as_f64().filter(|v| *v > 0.0),
        _ => None,
    }
}

fn markdown_to_text(value: &str) -> String {
    let pats = patterns();
    let mut text = html_unescape(value);
    text = pats.image.replace_all(&text, " ").into_owned();
    text = pats.link.replace_all(&text, "${1}").into_owned();
    text = pats.tag.replace_all(&text, " ").into_owned();
    text = pats.markdown.replace_all(&text, "").into_owned();
    text = pats.crlf.replace_all(&text, "\n").into_owned();
    text = pats.horiz.replace_all(&text, " ").into_owned();
    text = pats.blanks.replace_all(&text, "\n\n").into_owned();
    text.trim().to_string()
}

fn compose_description(item: &Map<String, Value>) -> Option<String> {
    let mut parts: Vec<String> = Vec::new();
    let add = |parts: &mut Vec<String>, value: Option<&Value>, label: &str| {
        let text = match value {
            Some(Value::String(raw)) => markdown_to_text(raw),
            Some(Value::Array(items)) => items
                .iter()
                .filter_map(Value::as_str)
                .filter(|raw| !raw.trim().is_empty())
                .map(|raw| format!("- {}", markdown_to_text(raw)))
                .collect::<Vec<_>>()
                .join("\n"),
            _ => String::new(),
        };
        if !text.trim().is_empty() {
            parts.push(if label.is_empty() {
                text
            } else {
                format!("{label}\n{text}")
            });
        }
    };
    add(&mut parts, item.get("introduction"), "");
    add(&mut parts, item.get("whatWillYouDo"), "");
    for (key, label) in [
        ("inOneMonth", "In 1 month"),
        ("inThreeMonths", "In 3 months"),
        ("inSixMonths", "In 6 months"),
    ] {
        add(&mut parts, item.get(key), label);
    }
    add(&mut parts, item.get("responsibilities"), "");
    add(&mut parts, item.get("howWillYouDoIt"), "");
    add(&mut parts, item.get("whenWillDoIt"), "");
    if let Some(watches) = item.get("watches").and_then(Value::as_object) {
        add(&mut parts, watches.get("description"), "");
        if let Some(faq) = watches.get("faq").and_then(Value::as_array) {
            for entry in faq {
                if let Some(entry) = entry.as_object() {
                    add(&mut parts, entry.get("question"), "");
                    add(&mut parts, entry.get("answer"), "");
                }
            }
        }
    }
    add(&mut parts, item.get("whereWillDoIt"), "");
    add(&mut parts, item.get("whoWillDoItWith"), "");
    add(&mut parts, item.get("whatTheyAskFor"), "");
    add(&mut parts, item.get("whatOffering"), "");
    if let Some(perks) = item.get("perks").and_then(Value::as_array) {
        for perk in perks {
            if let Some(perk) = perk.as_object() {
                add(&mut parts, perk.get("name"), "");
                add(&mut parts, perk.get("description"), "");
            }
        }
    }
    if let Some(faq) = item.get("faq").and_then(Value::as_array) {
        for entry in faq {
            if let Some(entry) = entry.as_object() {
                add(&mut parts, entry.get("question"), "");
                add(&mut parts, entry.get("answer"), "");
            }
        }
    }
    let text = parts
        .iter()
        .filter(|part| !part.trim().is_empty())
        .cloned()
        .collect::<Vec<_>>()
        .join("\n\n");
    let trimmed = text.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn parse_item(item: &Map<String, Value>) -> Option<Job> {
    let slug = item
        .get("slug")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let title = item
        .get("position")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    if slug.is_empty() || title.is_empty() {
        return None;
    }

    let status = item
        .get("status")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_uppercase();
    if status != "ACTIVE" {
        return None;
    }

    let company = item
        .get("company")
        .and_then(Value::as_object)
        .and_then(|c| c.get("name"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let company = if company.is_empty() {
        "Unknown".to_string()
    } else {
        company
    };

    let location = format_location(item.get("locations"));
    let remote_pct = item.get("remotePercentage").and_then(Value::as_f64);
    let is_remote = remote_pct.map(|v| v >= 50.0);

    let salary_min = to_pos_float(item.get("salaryFrom"));
    let salary_max = to_pos_float(item.get("salaryTo"));
    let currency_symbol = item
        .get("currency")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or("€");
    let salary_currency = currency_code(currency_symbol);

    let posted_at = parse_iso_datetime(item.get("updatedAt").and_then(Value::as_str));

    let mut raw = Map::new();
    if let Some(id) = item.get("id").filter(|v| !v.is_null()) {
        raw.insert("id".to_string(), id.clone());
    }
    if let Some(remote) = item.get("remotePercentage").filter(|v| v.is_number()) {
        raw.insert("remote_percentage".to_string(), remote.clone());
    }
    if let Some(languages) = item.get("offerLanguages").and_then(Value::as_array) {
        if !languages.is_empty() {
            raw.insert(
                "offer_languages".to_string(),
                Value::Array(languages.clone()),
            );
        }
    }
    if item
        .get("equityInf")
        .and_then(Value::as_f64)
        .map(|v| v > 0.0)
        .unwrap_or(false)
    {
        raw.insert(
            "equity_min".to_string(),
            item.get("equityInf").cloned().unwrap_or(Value::Null),
        );
    }
    if item
        .get("equitySup")
        .and_then(Value::as_f64)
        .map(|v| v > 0.0)
        .unwrap_or(false)
    {
        raw.insert(
            "equity_max".to_string(),
            item.get("equitySup").cloned().unwrap_or(Value::Null),
        );
    }
    if item
        .get("bonus")
        .and_then(Value::as_f64)
        .map(|v| v > 0.0)
        .unwrap_or(false)
    {
        raw.insert(
            "bonus".to_string(),
            item.get("bonus").cloned().unwrap_or(Value::Null),
        );
    }
    if let Some(ic) = item.get("internalCode").filter(|v| truthy(v)) {
        raw.insert("internal_code".to_string(), ic.clone());
    }

    let requisition_id = match item.get("internalCode") {
        Some(Value::String(s)) => Some(s.clone()),
        _ => None,
    };

    let url = JOB_URL_TEMPLATE.replace("{slug}", &slug);
    let mut job = Job::new(url, title, company, AtsType::Manfred, Some(slug));
    job.location = location;
    job.is_remote = is_remote;
    job.salary_currency = if salary_min.is_some() || salary_max.is_some() {
        Some(salary_currency)
    } else {
        None
    };
    job.salary_period = Some("YEAR".to_string());
    job.salary_min = salary_min;
    job.salary_max = salary_max;
    job.requisition_id = requisition_id;
    job.posted_at = posted_at;
    job.raw = if raw.is_empty() {
        None
    } else {
        Some(Value::Object(raw))
    };
    Some(job)
}

fn offer_id_for_job(job: &Job) -> Option<String> {
    let id = job.raw.as_ref()?.as_object()?.get("id")?;
    match id {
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

async fn fetch_detail_description(client: &HttpClient, lang: &str, job: &Job) -> Option<String> {
    let offer_id = offer_id_for_job(job)?;
    let url = DETAIL_URL_TEMPLATE.replace("{offer_id}", &offer_id);
    let response = client
        .request(
            reqwest::Method::GET,
            &url,
            RequestOptions {
                headers: header_map(&[
                    ("User-Agent", "Mozilla/5.0"),
                    ("Accept", "application/json"),
                ]),
                params: vec![("lang".to_string(), lang.to_string())],
                max_retries: 1,
                ..Default::default()
            },
        )
        .await
        .ok()?;
    let detail: Value = response.json().await.ok()?;
    let obj = detail.as_object()?;
    let description = compose_description(obj)?;
    let truncated = truncate_chars(&description, 25_000);
    if truncated.is_empty() {
        None
    } else {
        Some(truncated)
    }
}

#[async_trait]
impl Collector for ManfredCollector {
    fn ats(&self) -> AtsType {
        AtsType::Manfred
    }

    async fn fetch(&self, ctx: &CollectorContext) -> Result<Vec<Job>> {
        let response = ctx
            .client
            .request(
                reqwest::Method::GET,
                API_URL,
                RequestOptions {
                    headers: header_map(&[
                        ("User-Agent", "Mozilla/5.0"),
                        ("Accept", "application/json"),
                    ]),
                    params: vec![("lang".to_string(), DEFAULT_LANG.to_string())],
                    max_retries: MAX_RETRIES,
                    retry_base_delay: RETRY_BASE_DELAY,
                    retryable_statuses: vec![429],
                    ..Default::default()
                },
            )
            .await?;
        let payload: Value = response
            .json()
            .await
            .map_err(|e| AppError::Collector(format!("Manfred API returned non-JSON: {e}")))?;
        let offers = payload.as_array().ok_or_else(|| {
            AppError::Collector("Manfred API shape changed — expected a list".to_string())
        })?;

        let mut seen: HashSet<String> = HashSet::new();
        let mut jobs: Vec<Job> = Vec::new();
        for item in offers {
            let Some(obj) = item.as_object() else {
                continue;
            };
            let Some(job) = parse_item(obj) else {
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

        if ctx.include_descriptions && !jobs.is_empty() {
            let mut descriptions: Vec<Option<String>> = Vec::with_capacity(jobs.len());
            for chunk in jobs.chunks(DETAIL_CONCURRENCY) {
                let futures = chunk
                    .iter()
                    .map(|job| fetch_detail_description(&ctx.client, DEFAULT_LANG, job));
                descriptions.extend(join_all(futures).await);
            }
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
        Ok(fetch_detail_description(&ctx.client, DEFAULT_LANG, job).await)
    }
}
