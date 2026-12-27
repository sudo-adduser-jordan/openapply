use async_trait::async_trait;
use reqwest::Method;
use serde_json::{Map, Value};

use crate::collectors::helpers::{parse_iso_datetime, strip_html, truncate_chars};
use crate::collectors::{Collector, CollectorContext};
use crate::error::{AppError, Result};
use crate::http::{header_map, RequestOptions};
use crate::models::{AtsType, EmploymentType, Job};

#[derive(Debug, Clone, Copy)]
pub struct ComeetCollector;

pub fn create() -> Box<dyn Collector> {
    Box::new(ComeetCollector)
}

#[async_trait]
impl Collector for ComeetCollector {
    fn ats(&self) -> AtsType {
        AtsType::Comeet
    }

    async fn fetch(&self, ctx: &CollectorContext) -> Result<Vec<Job>> {
        let (company, uid) = target(ctx)?;
        let page_url = format!("https://www.comeet.com/jobs/{company}/{uid}");
        let response = ctx
            .client
            .request(
                Method::GET,
                &page_url,
                RequestOptions {
                    headers: header_map(&[
                        ("User-Agent", "Mozilla/5.0"),
                        ("Accept", "text/html,application/xhtml+xml"),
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
                    AppError::not_found(format!("Comeet has no company {company}/{uid}"))
                }
                other => {
                    AppError::collector(format!("Comeet fetch failed for {company}/{uid}: {other}"))
                }
            })?;
        let page = response.text().await?;
        let data = page_data(&page);
        let company_data = data.get("COMPANY_DATA").and_then(Value::as_object);
        let positions = data
            .get("COMPANY_POSITIONS_DATA")
            .and_then(Value::as_array)
            .ok_or_else(|| {
                AppError::collector(format!("Comeet page {page_url} carries no company data"))
            })?;
        let listed_name = company_data
            .and_then(|value| value.get("name"))
            .and_then(Value::as_str)
            .map(|value| value.split_whitespace().collect::<Vec<_>>().join(" "))
            .filter(|value| !value.is_empty());
        let company_name = if ctx.company.name.trim().is_empty() {
            listed_name.unwrap_or_else(|| format!("{company}/{uid}"))
        } else {
            ctx.company.name.trim().to_string()
        };
        let website = company_data
            .and_then(|value| value.get("website"))
            .and_then(Value::as_str)
            .filter(|value| value.starts_with("http://") || value.starts_with("https://"))
            .map(str::to_string);
        let mut jobs = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for position in positions {
            let Some(object) = position.as_object() else {
                continue;
            };
            if object.get("is_internal") == Some(&Value::Bool(true)) {
                continue;
            }
            if let Some(job) = parse_position(
                object,
                &uid,
                &company_name,
                website.as_deref(),
                ctx.include_descriptions,
            ) {
                if let Some(id) = job.ats_id.clone() {
                    if seen.insert(id) {
                        jobs.push(job);
                    }
                }
            }
        }
        Ok(jobs)
    }
}

fn target(ctx: &CollectorContext) -> Result<(String, String)> {
    let raw = if !ctx.company.slug.trim().is_empty() {
        ctx.company.slug.trim()
    } else {
        ctx.company.url.as_deref().unwrap_or("").trim()
    };
    let value = raw.trim_end_matches('/').to_string();
    let (company, uid) = if value.contains("comeet.com") || value.contains("comeet.co") {
        let candidate = if value.contains("://") {
            value.clone()
        } else {
            format!("https://{value}")
        };
        let parsed = url::Url::parse(&candidate)
            .map_err(|_| AppError::collector(format!("Invalid Comeet target: {raw}")))?;
        let segments: Vec<&str> = parsed
            .path()
            .split('/')
            .filter(|segment| !segment.is_empty())
            .collect();
        if segments.len() < 3 || segments[0] != "jobs" {
            return Err(AppError::collector(format!(
                "Comeet needs a company page /jobs/{{company}}/{{uid}}, got {raw:?}"
            )));
        }
        (segments[1].to_string(), segments[2].to_string())
    } else {
        let mut parts = value.splitn(2, '/');
        let company = parts.next().unwrap_or("").to_string();
        let uid = parts.next().unwrap_or("").to_string();
        (company, uid)
    };
    if company.is_empty() || uid.is_empty() {
        return Err(AppError::collector(format!(
            "Comeet needs {{company}}/{{uid}}, got {raw:?}"
        )));
    }
    Ok((company.to_lowercase(), uid.to_uppercase()))
}

fn page_data(page: &str) -> Map<String, Value> {
    let mut found = Map::new();
    for marker in ["COMPANY_DATA", "COMPANY_POSITIONS_DATA"] {
        let mut search_from = 0usize;
        while let Some(index) = page[search_from..].find(marker) {
            let absolute = search_from + index + marker.len();
            let rest = &page[absolute..];
            let Some(eq) = rest.find('=') else {
                break;
            };
            let mut start = absolute + eq + 1;
            while start < page.len() && page.as_bytes()[start].is_ascii_whitespace() {
                start += 1;
            }
            let mut stream =
                serde_json::Deserializer::from_str(&page[start..]).into_iter::<Value>();
            if let Some(Ok(value)) = stream.next() {
                found.insert(marker.to_string(), value);
                break;
            }
            search_from = absolute;
        }
    }
    found
}

fn text(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

fn location_label(location: &Map<String, Value>) -> Option<String> {
    if let Some(name) = text(location.get("name")) {
        return Some(name);
    }
    let mut parts: Vec<String> = Vec::new();
    for key in ["city", "state"] {
        if let Some(value) = text(location.get(key)) {
            parts.push(value);
        }
    }
    if let Some(country) =
        text(location.get("country")).or_else(|| text(location.get("country_code")))
    {
        parts.push(country);
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join(", "))
    }
}

fn employment_type(raw: Option<&str>) -> Option<String> {
    let raw = raw?.trim().to_lowercase();
    let mapped = match raw.as_str() {
        "full-time" | "full_time" => EmploymentType::FullTime,
        "part-time" | "part_time" => EmploymentType::PartTime,
        "contractor" | "freelance" | "contract" => EmploymentType::Contract,
        "temporary" => EmploymentType::Temporary,
        "internship" | "intern" => EmploymentType::Intern,
        _ => return None,
    };
    Some(mapped.as_str().to_string())
}

fn description(position: &Map<String, Value>) -> Option<String> {
    let details = position
        .get("custom_fields")
        .and_then(Value::as_object)
        .and_then(|fields| fields.get("details"))
        .and_then(Value::as_array)?;
    let mut entries: Vec<(i64, String)> = Vec::new();
    for detail in details {
        let Some(object) = detail.as_object() else {
            continue;
        };
        let order = object.get("order").and_then(Value::as_i64).unwrap_or(0);
        let Some(value) = object.get("value").and_then(Value::as_str) else {
            continue;
        };
        let body = strip_html(value);
        let body = body.trim();
        if body.is_empty() {
            continue;
        }
        let name = text(object.get("name"));
        entries.push((
            order,
            match name {
                Some(name) => format!("{name}\n{body}"),
                None => body.to_string(),
            },
        ));
    }
    if entries.is_empty() {
        return None;
    }
    entries.sort_by_key(|(order, _)| *order);
    let joined = entries
        .into_iter()
        .map(|(_, value)| value)
        .collect::<Vec<_>>()
        .join("\n\n");
    Some(truncate_chars(&joined, 25_000))
}

fn parse_position(
    position: &Map<String, Value>,
    company_uid: &str,
    company: &str,
    website: Option<&str>,
    include_description: bool,
) -> Option<Job> {
    let uid = text(position.get("uid"))?;
    let title = text(position.get("name"))?;
    let url = text(position.get("url_active_page"))
        .or_else(|| text(position.get("url_comeet_hosted_page")))?;
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return None;
    }
    let ats_id = format!("{company_uid}/{uid}");
    let location_obj = position.get("location").and_then(Value::as_object);
    let location = location_obj.and_then(location_label);
    let country_iso = location_obj
        .and_then(|location| {
            text(location.get("country")).or_else(|| text(location.get("country_code")))
        })
        .and_then(|value| crate::countries::infer_country_iso(Some(&value)));
    let workplace = text(position.get("workplace_type")).map(|value| value.to_lowercase());
    let is_remote = if workplace.as_deref() == Some("remote") {
        Some(true)
    } else if location_obj.and_then(|location| location.get("is_remote"))
        == Some(&Value::Bool(true))
    {
        Some(true)
    } else {
        None
    };
    let kind = text(position.get("employment_type"));
    let updated = parse_iso_datetime(position.get("time_updated").and_then(Value::as_str));
    let company_name = if company.is_empty() {
        text(position.get("company_name")).unwrap_or_else(|| company_uid.to_string())
    } else {
        company.to_string()
    };
    let mut job = Job::new(
        url,
        title.split_whitespace().collect::<Vec<_>>().join(" "),
        company_name,
        AtsType::Comeet,
        Some(ats_id),
    );
    job.company_website = website.map(str::to_string);
    job.location = location;
    job.country_iso = country_iso;
    job.workplace_type = workplace.clone();
    job.is_remote = is_remote;
    job.department = text(position.get("department"));
    job.employment_type = employment_type(kind.as_deref());
    job.commitment = kind;
    job.source_updated_at = updated;
    job.description = if include_description {
        description(position)
    } else {
        None
    };
    Some(job)
}
