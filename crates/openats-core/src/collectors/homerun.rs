use async_trait::async_trait;
use regex::Regex;
use reqwest::Method;

use crate::collectors::helpers::{
    apply_job_posting_json, find_job_posting_json, html_unescape, strip_html, truncate_chars,
};
use crate::collectors::{Collector, CollectorContext};
use crate::error::{AppError, Result};
use crate::http::{header_map, RequestOptions};
use crate::models::{AtsType, EmploymentType, Job};

#[derive(Debug, Clone, Copy)]
pub struct HomerunCollector;

pub fn create() -> Box<dyn Collector> {
    Box::new(HomerunCollector)
}

#[async_trait]
impl Collector for HomerunCollector {
    fn ats(&self) -> AtsType {
        AtsType::Homerun
    }

    async fn fetch(&self, ctx: &CollectorContext) -> Result<Vec<Job>> {
        let slug = company_slug(ctx);
        if slug.is_empty() {
            return Err(AppError::collector("Homerun company slug is empty"));
        }
        let feed_url = format!("https://feed.homerun.co/{slug}");
        let response = ctx
            .client
            .request(
                Method::GET,
                &feed_url,
                RequestOptions {
                    headers: header_map(&[
                        ("User-Agent", "Mozilla/5.0"),
                        (
                            "Accept",
                            "application/atom+xml, application/xml;q=0.9, text/html;q=0.8",
                        ),
                    ]),
                    max_retries: 3,
                    retry_base_delay: 1.5,
                    retryable_statuses: vec![429],
                    ..Default::default()
                },
            )
            .await
            .map_err(|error| match error {
                AppError::CompanyNotFound(_) => {
                    AppError::not_found(format!("Homerun has no company {slug}"))
                }
                other => AppError::collector(format!("Homerun feed for {slug} failed: {other}")),
            })?;
        let final_host = response.url().host_str().unwrap_or("").to_lowercase();
        if final_host == "404.homerun.co" {
            return Err(AppError::not_found(format!(
                "Homerun has no company {slug}"
            )));
        }
        if response.status().as_u16() != 200 {
            return Err(AppError::collector(format!(
                "Homerun feed for {slug} returned {}",
                response.status().as_u16()
            )));
        }
        let xml = response.text().await?;
        if !xml.contains("<feed") {
            return Err(AppError::collector(format!(
                "Homerun feed for {slug} is not an Atom feed"
            )));
        }
        let title = first_tag(&xml, "title").unwrap_or_default();
        let company = if ctx.company.name.trim().is_empty() {
            if title.is_empty() || page_title(&title) {
                slug
            } else {
                title
            }
        } else {
            ctx.company.name.trim().to_string()
        };
        let entry_re = Regex::new(r"(?is)<entry\b[^>]*>(.*?)</entry>").unwrap();
        let mut jobs = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for captures in entry_re.captures_iter(&xml) {
            let entry = captures.get(1).map(|value| value.as_str()).unwrap_or("");
            let Some(job) = parse_entry(entry, &company, ctx.include_descriptions) else {
                continue;
            };
            if let Some(id) = job.ats_id.clone() {
                if seen.insert(id) {
                    jobs.push(job);
                }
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
        let Ok(response) = ctx
            .client
            .request(
                Method::GET,
                &job.url,
                RequestOptions {
                    headers: header_map(&[
                        ("User-Agent", "Mozilla/5.0"),
                        ("Accept", "text/html,application/xhtml+xml"),
                    ]),
                    max_retries: 1,
                    allow_not_found: true,
                    ..Default::default()
                },
            )
            .await
        else {
            return Ok(None);
        };
        if response.status().as_u16() != 200 {
            return Ok(None);
        }
        let page = response.text().await?;
        let mut copy = job.clone();
        if let Some(posting) = find_job_posting_json(&page) {
            apply_job_posting_json(&mut copy, &posting, true);
        }
        Ok(copy.description)
    }
}

fn company_slug(ctx: &CollectorContext) -> String {
    let raw = if !ctx.company.slug.trim().is_empty() {
        ctx.company.slug.trim()
    } else {
        ctx.company.url.as_deref().unwrap_or("").trim()
    };
    let value = raw.trim_end_matches('/');
    if value.contains("homerun.co") || value.contains("://") {
        let candidate = if value.contains("://") {
            value.to_string()
        } else {
            format!("https://{value}")
        };
        if let Ok(parsed) = url::Url::parse(&candidate) {
            let host = parsed.host_str().unwrap_or("").to_lowercase();
            if host == "feed.homerun.co" {
                if let Some(segment) = parsed.path().split('/').find(|segment| !segment.is_empty())
                {
                    return segment.to_string();
                }
            } else if let Some(label) = host.split('.').next() {
                if !matches!(label, "www" | "app" | "api" | "feed" | "404") {
                    return label.to_string();
                }
            }
        }
    }
    value
        .trim_start_matches("https://")
        .split('.')
        .next()
        .unwrap_or(value)
        .to_string()
}

fn first_tag(xml: &str, tag: &str) -> Option<String> {
    let pattern = format!(r"(?is)<{tag}\b[^>]*>(.*?)</{tag}>");
    let regex = Regex::new(&pattern).ok()?;
    let raw = regex.captures(xml)?.get(1)?.as_str();
    let text = strip_html(raw.replace("<![CDATA[", "").replace("]]>", "").as_str());
    let trimmed = text.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn named_field(entry: &str, tag: &str) -> Option<String> {
    let pattern = format!(r"(?is)<{tag}\b[^>]*>(.*?)</{tag}>");
    let regex = Regex::new(&pattern).ok()?;
    let block = regex.captures(entry)?.get(1)?.as_str();
    let name = first_tag(block, "name")?;
    if name.eq_ignore_ascii_case("other") {
        None
    } else {
        Some(name)
    }
}

fn page_title(title: &str) -> bool {
    let lower = title.to_lowercase();
    ["werken", "jobs", "careers", "vacatures", "karriere"]
        .iter()
        .any(|needle| lower.contains(needle))
        || title.contains('|')
        || title.contains(" - ")
}

fn parse_entry(entry: &str, company: &str, include_description: bool) -> Option<Job> {
    let job_id = first_tag(entry, "id")?;
    if !job_id.starts_with("job_") {
        return None;
    }
    let title = first_tag(entry, "title")?;
    let lower_title = title.to_lowercase();
    if lower_title.contains("open sollicitatie")
        || lower_title.contains("spontaneous application")
        || lower_title.contains("unsolicited")
    {
        return None;
    }
    let link_re = Regex::new(r#"(?is)<link\b[^>]*href=["']([^"']+)["'][^>]*>"#).ok()?;
    let mut link = None;
    for captures in link_re.captures_iter(entry) {
        let tag = captures.get(0).map(|value| value.as_str()).unwrap_or("");
        if tag.contains("rel=\"alternate\"")
            || tag.contains("rel='alternate'")
            || !tag.contains("rel=")
        {
            link = captures.get(1).map(|value| html_unescape(value.as_str()));
            if link.is_some() {
                break;
            }
        }
    }
    let link = link?;
    let location = named_field(entry, "location");
    let department = named_field(entry, "department");
    let kind = named_field(entry, "type");
    let description = if include_description {
        first_tag(entry, "description").map(|value| truncate_chars(&value, 25_000))
    } else {
        None
    };
    let posted_at = first_tag(entry, "updated").and_then(|value| {
        let date = value.get(..10)?;
        chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d")
            .ok()
            .map(|date| format!("{}T00:00:00Z", date.format("%Y-%m-%d")))
    });
    let employment_type =
        kind.as_deref()
            .and_then(|value| match value.trim().to_lowercase().as_str() {
                "full-time" => Some(EmploymentType::FullTime),
                "part-time" => Some(EmploymentType::PartTime),
                "temporary" | "seasonal" => Some(EmploymentType::Temporary),
                "contracted" | "freelance" => Some(EmploymentType::Contract),
                "internship" => Some(EmploymentType::Intern),
                _ => None,
            });
    let mut job = Job::new(
        link,
        title,
        company.to_string(),
        AtsType::Homerun,
        Some(job_id),
    );
    job.location = location.clone();
    job.locations = location.clone().map(|value| vec![value]);
    job.country_iso = location
        .as_deref()
        .and_then(|value| crate::countries::infer_country_iso(Some(value)));
    job.department = department;
    job.commitment = kind;
    job.employment_type = employment_type.map(|value| value.as_str().to_string());
    job.posted_at = posted_at;
    job.description = description;
    Some(job)
}
