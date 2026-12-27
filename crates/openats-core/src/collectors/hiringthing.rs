use async_trait::async_trait;
use regex::Regex;
use reqwest::Method;
use scraper::{Html, Selector};
use serde_json::Value;
use std::sync::OnceLock;

use crate::collectors::helpers::{apply_job_posting_json, find_job_posting_json};
use crate::collectors::{Collector, CollectorContext};
use crate::error::{AppError, Result};
use crate::http::{header_map, RequestOptions};
use crate::models::{AtsType, Job};

#[derive(Debug, Clone, Copy)]
pub struct HiringThingCollector;

pub fn create() -> Box<dyn Collector> {
    Box::new(HiringThingCollector)
}

#[async_trait]
impl Collector for HiringThingCollector {
    fn ats(&self) -> AtsType {
        AtsType::Hiringthing
    }

    async fn fetch(&self, ctx: &CollectorContext) -> Result<Vec<Job>> {
        let host = board_host(ctx);
        if host.is_empty() || host.starts_with("www.") {
            return Err(AppError::collector("HiringThing board host is invalid"));
        }
        let base = format!("https://{host}");
        let response = ctx
            .client
            .request(
                Method::GET,
                &format!("{base}/"),
                RequestOptions {
                    headers: headers(),
                    max_retries: 3,
                    retry_base_delay: 1.5,
                    retryable_statuses: vec![429],
                    ..Default::default()
                },
            )
            .await
            .map_err(|error| match error {
                AppError::CompanyNotFound(_) => {
                    AppError::not_found(format!("HiringThing ({host}) has no board"))
                }
                other => AppError::collector(format!("HiringThing ({host}) fetch failed: {other}")),
            })?;
        if response.url().host_str().unwrap_or("").to_lowercase() != host {
            return Err(AppError::not_found(format!(
                "HiringThing ({host}) has no board"
            )));
        }
        if response.status().as_u16() != 200 {
            return Err(AppError::collector(format!(
                "HiringThing ({host}) returned {}",
                response.status().as_u16()
            )));
        }
        let page = response.text().await?;
        let mut jobs = parse_board(&page, &base, &host)?;
        if ctx.include_descriptions && !jobs.is_empty() {
            for chunk in jobs.chunks_mut(4) {
                let futures = chunk.iter_mut().map(|job| enrich_one(&ctx.client, job));
                futures_util::future::join_all(futures).await;
            }
        }
        Ok(jobs)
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
        enrich_one(&ctx.client, &mut copy).await;
        Ok(copy.description)
    }
}

fn headers() -> reqwest::header::HeaderMap {
    header_map(&[
        ("User-Agent", "Mozilla/5.0"),
        ("Accept", "text/html,application/xhtml+xml"),
    ])
}

fn board_host(ctx: &CollectorContext) -> String {
    let raw = if !ctx.company.slug.trim().is_empty() {
        ctx.company.slug.trim()
    } else {
        ctx.company.url.as_deref().unwrap_or("").trim()
    };
    if raw.contains("://") {
        if let Ok(parsed) = url::Url::parse(raw) {
            return parsed.host_str().unwrap_or("").to_lowercase();
        }
    }
    if raw.contains('.') {
        raw.to_lowercase()
    } else {
        format!("{}.hiringthing.com", raw.to_lowercase())
    }
}

fn parse_board(page: &str, base: &str, host: &str) -> Result<Vec<Job>> {
    let document = Html::parse_document(page);
    let card_selector = Selector::parse(".job-container[data-job-id]").unwrap();
    let link_selector = Selector::parse("a[href]").unwrap();
    let heading_selector = Selector::parse("h2").unwrap();
    let location_selector = Selector::parse(".job-location").unwrap();
    let props_selector = Selector::parse("[data-react-class][data-react-props]").unwrap();
    let path_re = Regex::new(r"^/job/(\d+)(?:/[^?#]*)?$").ok();
    let mut remote_ids: std::collections::HashSet<String> = std::collections::HashSet::new();
    for node in document.select(&props_selector) {
        if node.value().attr("data-react-class")
            != Some("HiringThing.Components.JobFiltersContainer")
        {
            continue;
        }
        if let Some(props) = node
            .value()
            .attr("data-react-props")
            .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
        {
            if let Some(remote) = props.get("remotePositions").and_then(Value::as_array) {
                for id in remote {
                    match id {
                        Value::String(text) => {
                            remote_ids.insert(text.trim().to_string());
                        }
                        Value::Number(number) => {
                            remote_ids.insert(number.to_string());
                        }
                        _ => {}
                    }
                }
            }
        }
        break;
    }
    let company = company_name(page, host);
    let mut jobs = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let Some(path_re) = path_re else {
        return Ok(Vec::new());
    };
    for card in document.select(&card_selector) {
        let Some(job_id) = card.value().attr("data-job-id") else {
            continue;
        };
        let job_id = job_id.trim().to_string();
        if job_id.is_empty() || !seen.insert(job_id.clone()) {
            continue;
        }
        let path = card.select(&link_selector).find_map(|link| {
            let href = link.value().attr("href")?;
            let matched = path_re.captures(href)?;
            if matched.get(1)?.as_str() == job_id {
                Some(href.to_string())
            } else {
                None
            }
        });
        let Some(path) = path else {
            continue;
        };
        let Some(title) = card
            .select(&heading_selector)
            .next()
            .map(|heading| {
                heading
                    .text()
                    .collect::<Vec<_>>()
                    .join(" ")
                    .trim()
                    .to_string()
            })
            .filter(|value| !value.is_empty())
        else {
            continue;
        };
        let location = card
            .select(&location_selector)
            .next()
            .map(|node| node.text().collect::<Vec<_>>().join(" ").trim().to_string())
            .filter(|value| !value.is_empty());
        let mut job = Job::new(
            format!("{base}{path}"),
            title,
            company.clone(),
            AtsType::Hiringthing,
            Some(job_id.clone()),
        );
        job.apply_url = Some(format!("{base}{path}"));
        job.location = location;
        job.is_remote = if remote_ids.contains(&job_id) {
            Some(true)
        } else {
            None
        };
        apply_salary(&mut job, &card);
        jobs.push(job);
    }
    if jobs.is_empty() && page.contains("job-container") {
        return Err(AppError::collector(format!(
            "HiringThing ({host}) returned an unrecognized page"
        )));
    }
    Ok(jobs)
}

fn company_name(page: &str, host: &str) -> String {
    static META_RE: OnceLock<Regex> = OnceLock::new();
    let regex = META_RE.get_or_init(|| {
        Regex::new(r#"(?is)<meta[^>]+property=["']og:title["'][^>]+content=["']([^"']+)["']"#)
            .unwrap()
    });
    if let Some(captures) = regex.captures(page) {
        let name = captures
            .get(1)
            .map(|value| {
                value
                    .as_str()
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .unwrap_or_default();
        if !name.is_empty() {
            return name;
        }
    }
    let title_re = Regex::new(r"(?is)<title[^>]*>(.*?)</title>").ok();
    if let Some(title_re) = title_re {
        if let Some(captures) = title_re.captures(page) {
            let raw = captures.get(1).map(|value| value.as_str()).unwrap_or("");
            let cleaned = crate::collectors::helpers::strip_html(raw);
            let lowered = cleaned.to_lowercase();
            let kept_len = if lowered.ends_with(" career opportunities") {
                cleaned.len() - " career opportunities".len()
            } else if lowered.ends_with(" careers") {
                cleaned.len() - " careers".len()
            } else {
                cleaned.len()
            };
            if kept_len > 0 {
                let kept = cleaned[..kept_len].trim();
                if !kept.is_empty() {
                    return kept.to_string();
                }
            }
        }
    }
    host.to_string()
}

fn apply_salary(job: &mut Job, card: &scraper::ElementRef<'_>) {
    let selector =
        Selector::parse("[data-react-class='HiringThing.Components.JobSalary'][data-react-props]")
            .unwrap();
    let Some(node) = card.select(&selector).next() else {
        return;
    };
    let Some(props) = node
        .value()
        .attr("data-react-props")
        .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
    else {
        return;
    };
    let amount = |side: Option<&Value>| -> Option<f64> {
        match side? {
            Value::Object(object) => object.get("amount")?.as_f64().filter(|value| *value > 0.0),
            Value::Number(number) => number.as_f64().filter(|value| *value > 0.0),
            _ => None,
        }
    };
    let minimum = amount(props.get("minSalary"));
    let maximum = amount(props.get("maxSalary"));
    if minimum.is_none() && maximum.is_none() {
        return;
    }
    let currency = ["minSalary", "maxSalary"].iter().find_map(|key| {
        props
            .get(*key)
            .and_then(Value::as_object)
            .and_then(|side| side.get("currency"))
            .and_then(Value::as_str)
            .filter(|value| value.len() == 3)
            .map(|value| value.to_uppercase())
    });
    let period = props
        .get("payFrequency")
        .and_then(Value::as_str)
        .map(str::to_lowercase)
        .and_then(|value| match value.as_str() {
            "hourly" => Some("HOUR"),
            "daily" => Some("DAY"),
            "weekly" => Some("WEEK"),
            "monthly" => Some("MONTH"),
            "annually" | "yearly" => Some("YEAR"),
            _ => None,
        })
        .map(str::to_string);
    let mut summary = match (minimum, maximum) {
        (Some(low), Some(high)) if low != high => format!("{low} - {high}"),
        (Some(value), _) => format!("{value}"),
        (None, Some(value)) => format!("{value}"),
        _ => String::new(),
    };
    if let Some(period) = &period {
        summary.push_str(&format!(" per {}", period.to_lowercase()));
    }
    job.salary_currency = currency;
    job.salary_period = period;
    job.salary_summary = if summary.is_empty() {
        None
    } else {
        Some(summary)
    };
    job.salary_min = minimum;
    job.salary_max = maximum;
}

async fn enrich_one(client: &crate::http::HttpClient, job: &mut Job) {
    let Ok(response) = client
        .request(
            Method::GET,
            &job.url,
            RequestOptions {
                headers: headers(),
                max_retries: 1,
                allow_not_found: true,
                ..Default::default()
            },
        )
        .await
    else {
        return;
    };
    if response.status().as_u16() != 200 {
        return;
    }
    let Ok(page) = response.text().await else {
        return;
    };
    if let Some(posting) = find_job_posting_json(&page) {
        apply_job_posting_json(job, &posting, true);
    }
}
