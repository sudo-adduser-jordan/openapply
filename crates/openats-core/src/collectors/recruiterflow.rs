use async_trait::async_trait;
use reqwest::Method;
use serde_json::Value;

use crate::collectors::helpers::{
    apply_job_posting_json, find_job_posting_json, parse_iso_datetime,
};
use crate::collectors::{Collector, CollectorContext};
use crate::error::{AppError, Result};
use crate::http::{header_map, RequestOptions};
use crate::models::{AtsType, EmploymentType, Job};

const DETAIL_CONCURRENCY: usize = 4;

#[derive(Debug, Clone, Copy)]
pub struct RecruiterflowCollector;

pub fn create() -> Box<dyn Collector> {
    Box::new(RecruiterflowCollector)
}

#[async_trait]
impl Collector for RecruiterflowCollector {
    fn ats(&self) -> AtsType {
        AtsType::Recruiterflow
    }

    async fn fetch(&self, ctx: &CollectorContext) -> Result<Vec<Job>> {
        let slug = company_slug(ctx);
        if slug.is_empty() {
            return Err(AppError::collector("Recruiterflow board slug is empty"));
        }
        let board_url = format!("https://recruiterflow.com/{slug}/jobs");
        let response = ctx
            .client
            .request(
                Method::GET,
                &board_url,
                RequestOptions {
                    headers: board_headers(),
                    max_retries: 3,
                    retry_base_delay: 1.5,
                    retryable_statuses: vec![429],
                    allow_not_found: true,
                    ..Default::default()
                },
            )
            .await
            .map_err(|error| match error {
                AppError::CompanyNotFound(_) => {
                    AppError::not_found(format!("Recruiterflow ({slug}) has no board"))
                }
                other => {
                    AppError::collector(format!("Recruiterflow ({slug}) fetch failed: {other}"))
                }
            })?;
        if response.status().as_u16() != 200 {
            return Err(AppError::not_found(format!(
                "Recruiterflow ({slug}) has no board"
            )));
        }
        let final_url = response.url().clone();
        if !final_url.path().starts_with(&format!("/{slug}/jobs")) {
            return Err(AppError::not_found(format!(
                "Recruiterflow ({slug}) has no board"
            )));
        }
        let page = response.text().await?;
        let fallback_company = if ctx.company.name.trim().is_empty() {
            slug.clone()
        } else {
            ctx.company.name.trim().to_string()
        };
        let mut jobs = parse_board(&page, &slug, &fallback_company)?;
        if ctx.include_descriptions && !jobs.is_empty() {
            for chunk in jobs.chunks_mut(DETAIL_CONCURRENCY) {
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

fn board_headers() -> reqwest::header::HeaderMap {
    header_map(&[
        ("User-Agent", "Mozilla/5.0"),
        ("Accept", "text/html,application/xhtml+xml"),
    ])
}

fn company_slug(ctx: &CollectorContext) -> String {
    let raw = if !ctx.company.slug.trim().is_empty() {
        ctx.company.slug.trim()
    } else {
        ctx.company.url.as_deref().unwrap_or("").trim()
    };
    if raw.contains("recruiterflow.com") || raw.contains("://") {
        let candidate = if raw.contains("://") {
            raw.to_string()
        } else {
            format!("https://{raw}")
        };
        if let Ok(parsed) = url::Url::parse(&candidate) {
            let segments: Vec<&str> = parsed
                .path()
                .split('/')
                .filter(|segment| !segment.is_empty())
                .collect();
            if let Some(segment) = segments.first() {
                return segment.to_lowercase();
            }
        }
    }
    raw.split('/').next().unwrap_or("").to_lowercase()
}

fn parse_board(page: &str, slug: &str, fallback_company: &str) -> Result<Vec<Job>> {
    let marker = "window.jobsList";
    let Some(index) = page.find(marker) else {
        return Err(AppError::collector(format!(
            "Recruiterflow ({slug}) returned an unrecognized page"
        )));
    };
    let rest = &page[index + marker.len()..];
    let Some(eq) = rest.find('=') else {
        return Err(AppError::collector(format!(
            "Recruiterflow ({slug}) returned an unrecognized page"
        )));
    };
    let mut start = index + marker.len() + eq + 1;
    while start < page.len() && page.as_bytes()[start].is_ascii_whitespace() {
        start += 1;
    }
    let mut stream = serde_json::Deserializer::from_str(&page[start..]).into_iter::<Value>();
    let groups = match stream.next() {
        Some(Ok(Value::Object(map))) => map,
        _ => {
            return Err(AppError::collector(format!(
                "Recruiterflow ({slug}) returned an invalid jobsList"
            )))
        }
    };
    let company = meta_company(page).unwrap_or_else(|| fallback_company.to_string());
    let mut jobs: Vec<Job> = Vec::new();
    let mut index_by_id: std::collections::HashMap<String, usize> =
        std::collections::HashMap::new();
    for (name, buckets) in &groups {
        let Some(buckets) = buckets.as_array() else {
            continue;
        };
        for bucket in buckets {
            let Some(bucket) = bucket.as_array() else {
                continue;
            };
            if bucket.len() != 2 {
                continue;
            }
            let Some(items) = bucket.get(1).and_then(Value::as_array) else {
                continue;
            };
            let department = if name == "department" {
                bucket
                    .get(0)
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
            } else {
                None
            };
            for item in items {
                let Some(object) = item.as_object() else {
                    continue;
                };
                let job_id = object
                    .get("job_id")
                    .map(|value| match value {
                        Value::String(text) => text.trim().to_string(),
                        Value::Number(number) => number.to_string(),
                        _ => String::new(),
                    })
                    .unwrap_or_default();
                if job_id.is_empty() || !job_id.chars().all(|ch| ch.is_ascii_digit()) {
                    continue;
                }
                if let Some(&existing) = index_by_id.get(&job_id) {
                    if let Some(department) = department {
                        if jobs[existing].department.is_none() {
                            jobs[existing].department = Some(department.to_string());
                        }
                    }
                    continue;
                }
                let Some(title) = object
                    .get("job_name")
                    .and_then(Value::as_str)
                    .map(|value| value.split_whitespace().collect::<Vec<_>>().join(" "))
                    .filter(|value| !value.is_empty())
                else {
                    continue;
                };
                let url = format!("https://recruiterflow.com/{slug}/jobs/{job_id}");
                let details = object
                    .get("details")
                    .and_then(Value::as_str)
                    .map(|value| value.split_whitespace().collect::<Vec<_>>().join(" "))
                    .filter(|value| !value.is_empty());
                let remote = details
                    .as_deref()
                    .map(|value| value.eq_ignore_ascii_case("remote"))
                    .unwrap_or(false);
                let workplace = object
                    .get("remote_type")
                    .and_then(Value::as_str)
                    .map(|value| value.trim().to_lowercase());
                let commitment = object
                    .get("employment_type")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|value| !value.is_empty());
                let employment_type = commitment.and_then(map_employment_type);
                let posted = object
                    .get("last_opened")
                    .or_else(|| object.get("created_at"))
                    .and_then(|value| match value {
                        Value::String(text) => parse_iso_datetime(Some(text)),
                        Value::Number(number) => number
                            .as_i64()
                            .and_then(|seconds| {
                                chrono::DateTime::<chrono::Utc>::from_timestamp(seconds, 0)
                            })
                            .map(|value| value.to_rfc3339()),
                        _ => None,
                    });
                let mut job = Job::new(
                    url.clone(),
                    title,
                    company.clone(),
                    AtsType::Recruiterflow,
                    Some(job_id.clone()),
                );
                job.apply_url = Some(url);
                job.location = details.clone();
                job.country_iso = crate::countries::infer_country_iso(details.as_deref());
                job.is_remote = if remote || workplace.as_deref() == Some("remote") {
                    Some(true)
                } else {
                    None
                };
                job.workplace_type = workplace;
                job.commitment = commitment.map(str::to_string);
                job.employment_type = employment_type;
                job.department = department.map(str::to_string);
                job.posted_at = posted;
                index_by_id.insert(job_id, jobs.len());
                jobs.push(job);
            }
        }
    }
    Ok(jobs)
}

fn meta_company(page: &str) -> Option<String> {
    let regex = regex::Regex::new(
        r#"(?is)<meta[^>]+(?:name|property)=["'](?:twitter:data2|og:description)["'][^>]+content=["']([^"']+)["']"#,
    )
    .ok()?;
    for captures in regex.captures_iter(page) {
        let content = captures.get(1)?.as_str().trim();
        if let Some(prefix) = content.strip_suffix(" is hiring") {
            return Some(prefix.trim().to_string());
        }
        if !content.to_lowercase().contains("hiring") && !content.is_empty() {
            return Some(content.to_string());
        }
    }
    None
}

fn map_employment_type(value: &str) -> Option<String> {
    let lower = value.trim().to_lowercase();
    let mapped = if lower.contains("full") {
        EmploymentType::FullTime
    } else if lower.contains("part") {
        EmploymentType::PartTime
    } else if lower.contains("contract") || lower.contains("freelance") {
        EmploymentType::Contract
    } else if lower.contains("intern") {
        EmploymentType::Intern
    } else if lower.contains("temp") {
        EmploymentType::Temporary
    } else {
        return None;
    };
    Some(mapped.as_str().to_string())
}

async fn enrich_one(client: &crate::http::HttpClient, job: &mut Job) {
    let Ok(response) = client
        .request(
            Method::GET,
            &job.url,
            RequestOptions {
                headers: board_headers(),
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
