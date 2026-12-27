use std::collections::HashSet;
use std::sync::OnceLock;

use async_trait::async_trait;
use chrono::{DateTime, NaiveDate, NaiveDateTime, Utc};
use regex::Regex;
use reqwest::Method;
use serde_json::{Map, Value};

use crate::collectors::helpers::{parse_iso_datetime, strip_html, truncate_chars};
use crate::collectors::{Collector, CollectorContext};
use crate::error::{AppError, Result};
use crate::http::{header_map, HttpClient, RequestOptions};
use crate::models::{AtsType, EmploymentType, Job};

const WIDGET_TEMPLATE: &str = "https://{slug}.bamboohr.com/jobs/embed2.php";
const DETAIL_TEMPLATE: &str = "https://{slug}.bamboohr.com/careers/{id}/detail";
#[allow(dead_code)]
const MAX_CONCURRENCY: usize = 8;
const MAX_RETRIES: u32 = 3;
const RETRY_BASE_DELAY: f64 = 1.5;

const EMPLOYMENT_TYPE_MAP: &[(&str, EmploymentType)] = &[
    ("full-time", EmploymentType::FullTime),
    ("fulltime", EmploymentType::FullTime),
    ("full time", EmploymentType::FullTime),
    ("regular full-time", EmploymentType::FullTime),
    ("part-time", EmploymentType::PartTime),
    ("parttime", EmploymentType::PartTime),
    ("part time", EmploymentType::PartTime),
    ("regular part-time", EmploymentType::PartTime),
    ("contract", EmploymentType::Contract),
    ("contractor", EmploymentType::Contract),
    ("temporary", EmploymentType::Temporary),
    ("temp", EmploymentType::Temporary),
    ("seasonal", EmploymentType::Temporary),
    ("intern", EmploymentType::Intern),
    ("internship", EmploymentType::Intern),
];

fn dept_open_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r#"(?is)<li id="bhrDepartmentID_(\d+)"[^>]*class="BambooHR-ATS-Department-Item"[^>]*>"#,
        )
        .unwrap()
    })
}

fn dept_name_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r#"(?is)<div[^>]*class="BambooHR-ATS-Department-Header"[^>]*>\s*([^<]+?)\s*</div>"#,
        )
        .unwrap()
    })
}

fn position_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r#"(?is)<li id="bhrPositionID_(\d+)"[^>]*class="BambooHR-ATS-Jobs-Item"[^>]*>(.*?)</li>"#,
        )
        .unwrap()
    })
}

fn position_link_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"(?is)<a[^>]+href="([^"]+)"[^>]*>\s*(.*?)\s*</a>"#).unwrap())
}

fn position_location_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"(?is)<span[^>]*class="BambooHR-ATS-Location"[^>]*>\s*([^<]+?)\s*</span>"#)
            .unwrap()
    })
}

fn truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().map(|v| v != 0.0).unwrap_or(false),
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(a)) => !a.is_empty(),
        Some(Value::Object(o)) => !o.is_empty(),
    }
}

fn py_string(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => {
            if *b {
                "True".to_string()
            } else {
                "False".to_string()
            }
        }
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

fn parse_date_loose(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(parsed) = parse_iso_datetime(Some(trimmed)) {
        return Some(parsed);
    }
    let normalized = trimmed.replace('Z', "+00:00");
    if let Ok(dt) = DateTime::parse_from_rfc3339(&normalized) {
        return Some(
            dt.with_timezone(&Utc)
                .to_rfc3339_opts(chrono::SecondsFormat::Secs, false),
        );
    }
    for fmt in ["%Y-%m-%dT%H:%M:%S", "%Y-%m-%d %H:%M:%S"] {
        if let Ok(dt) = NaiveDateTime::parse_from_str(trimmed, fmt) {
            return Some(
                dt.and_utc()
                    .to_rfc3339_opts(chrono::SecondsFormat::Secs, false),
            );
        }
    }
    for fmt in ["%Y-%m-%dT%H:%M:%S%.f", "%Y-%m-%d %H:%M:%S%.f"] {
        if let Ok(dt) = NaiveDateTime::parse_from_str(trimmed, fmt) {
            return Some(
                dt.and_utc()
                    .to_rfc3339_opts(chrono::SecondsFormat::Secs, false),
            );
        }
    }
    if let Ok(date) = NaiveDate::parse_from_str(trimmed, "%Y-%m-%d") {
        return Some(format!("{}T00:00:00Z", date.format("%Y-%m-%d")));
    }
    None
}

fn apply_opening_to_job(job: &mut Job, opening: &Map<String, Value>) {
    if let Some(Value::String(desc_html)) = opening.get("description") {
        if !desc_html.trim().is_empty() {
            let stripped = strip_html(desc_html);
            job.description = if stripped.is_empty() {
                None
            } else {
                Some(truncate_chars(&stripped, 25_000))
            };
        }
    }

    if let Some(Value::String(emp_label)) = opening.get("employmentStatusLabel") {
        let trimmed = emp_label.trim();
        if !trimmed.is_empty() {
            let norm = trimmed.to_lowercase();
            for (needle, mapped) in EMPLOYMENT_TYPE_MAP.iter().copied() {
                if norm.contains(needle) {
                    job.employment_type = Some(mapped.as_str().to_string());
                    break;
                }
            }
        }
    }

    if let Some(Value::String(compensation)) = opening.get("compensation") {
        let trimmed = compensation.trim();
        if !trimmed.is_empty() && job.salary_summary.is_none() {
            job.salary_summary = Some(trimmed.to_string());
        }
    }

    if job.posted_at.is_none() {
        if let Some(Value::String(date_posted)) = opening.get("datePosted") {
            if !date_posted.is_empty() {
                if let Some(parsed) = parse_date_loose(date_posted) {
                    job.posted_at = Some(parsed);
                }
            }
        }
    }

    if let Some(Value::Object(location)) = opening.get("location") {
        let mut parts = Vec::new();
        for key in ["city", "state", "addressCountry"] {
            if let Some(value) = location.get(key) {
                if truthy(Some(value)) {
                    let text = py_string(value);
                    let trimmed = text.trim();
                    if !trimmed.is_empty() {
                        parts.push(trimmed.to_string());
                    }
                }
            }
        }
        let canonical = parts.join(", ");
        if !canonical.is_empty() {
            job.location = Some(canonical);
        }
        if let Some(Value::String(country)) = location.get("addressCountry") {
            let trimmed = country.trim();
            if !trimmed.is_empty() {
                job.country_iso = crate::countries::infer_country_iso(Some(trimmed))
                    .or_else(|| (trimmed.len() == 2).then(|| trimmed.to_uppercase()));
            }
        }
    }

    if let Some(loc_type) = opening.get("locationType") {
        if !loc_type.is_null() && job.is_remote.is_none() {
            let rendered = py_string(loc_type);
            let trimmed = rendered.trim();
            let contains_remote =
                matches!(loc_type, Value::String(s) if s.to_lowercase().contains("remote"));
            if matches!(trimmed, "1" | "true") || contains_remote {
                job.is_remote = Some(true);
            } else if trimmed == "0" {
                job.is_remote = Some(false);
            }
        }
    }
}

fn parse_position(ats_id: &str, body: &str, department: Option<String>, slug: &str) -> Option<Job> {
    let link = position_link_re().captures(body)?;
    let href = link.get(1)?.as_str();
    let title = strip_html(link.get(2)?.as_str());
    if title.is_empty() {
        return None;
    }
    let href = href.trim();
    let url = if href.starts_with("http") {
        href.to_string()
    } else if href.starts_with("//") {
        format!("https:{href}")
    } else {
        format!("https://{slug}.bamboohr.com{href}")
    };
    let location = position_location_re()
        .captures(body)
        .and_then(|cap| cap.get(1))
        .map(|m| m.as_str().trim().to_string());
    let mut job = Job::new(
        url,
        title,
        slug,
        AtsType::Bamboohr,
        Some(ats_id.to_string()),
    );
    job.location = location;
    job.department = department;
    job.posted_at = None;
    Some(job)
}

fn parse_widget(html: &str, slug: &str) -> Vec<Job> {
    let mut jobs = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let openings: Vec<(usize, usize)> = dept_open_re()
        .find_iter(html)
        .map(|m| (m.start(), m.end()))
        .collect();
    let mut consumed_end = 0usize;
    for (index, (_, end)) in openings.iter().enumerate() {
        let next_start = openings
            .get(index + 1)
            .map(|(start, _)| *start)
            .unwrap_or(html.len());
        let dept_body = &html[*end..next_start];
        consumed_end = next_start;
        let dept_name = dept_name_re()
            .captures(dept_body)
            .and_then(|cap| cap.get(1))
            .map(|m| strip_html(m.as_str()));
        for position in position_re().captures_iter(dept_body) {
            let ats_id = position.get(1).map(|m| m.as_str()).unwrap_or("");
            let body = position.get(2).map(|m| m.as_str()).unwrap_or("");
            if let Some(job) = parse_position(ats_id, body, dept_name.clone(), slug) {
                if let Some(id) = job.ats_id.clone() {
                    if seen.insert(id) {
                        jobs.push(job);
                    }
                }
            }
        }
    }
    let tail = &html[consumed_end.min(html.len())..];
    for position in position_re().captures_iter(tail) {
        let ats_id = position.get(1).map(|m| m.as_str()).unwrap_or("");
        let body = position.get(2).map(|m| m.as_str()).unwrap_or("");
        if let Some(job) = parse_position(ats_id, body, None, slug) {
            if let Some(id) = job.ats_id.clone() {
                if seen.insert(id) {
                    jobs.push(job);
                }
            }
        }
    }
    jobs
}

fn parse_widget_json(payload: &Value, slug: &str) -> Result<Vec<Job>> {
    let object = payload.as_object().ok_or_else(|| {
        AppError::collector(format!(
            "BambooHR widget for {slug} returned JSON that is not an object"
        ))
    })?;
    if object.get("success") == Some(&Value::Bool(false)) {
        return Err(AppError::collector(format!(
            "BambooHR widget for {slug} reported failure (success=false)"
        )));
    }
    let departments = object
        .get("departments")
        .and_then(Value::as_array)
        .ok_or_else(|| {
            AppError::collector(format!(
                "BambooHR widget for {slug} returned JSON without a departments list"
            ))
        })?;
    let mut jobs = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut positions_seen = 0usize;
    for department in departments {
        let Some(department) = department.as_object() else {
            continue;
        };
        let dept_name = department
            .get("label")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string);
        let Some(positions) = department.get("positions").and_then(Value::as_array) else {
            continue;
        };
        for position in positions {
            positions_seen += 1;
            let Some(position) = position.as_object() else {
                continue;
            };
            let Some(raw_id) = position.get("id") else {
                continue;
            };
            if raw_id.is_null() {
                continue;
            }
            let ats_id = py_string(raw_id).trim().to_string();
            let Some(name) = position.get("name").and_then(Value::as_str) else {
                continue;
            };
            let title = name.split_whitespace().collect::<Vec<_>>().join(" ");
            if ats_id.is_empty() || title.is_empty() || !seen.insert(ats_id.clone()) {
                continue;
            }
            let url = match position.get("url").and_then(Value::as_str) {
                Some(value) if value.starts_with("http://") || value.starts_with("https://") => {
                    value.to_string()
                }
                _ => format!("https://{slug}.bamboohr.com/careers/{ats_id}"),
            };
            let location = position
                .get("location")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_string);
            let mut job = Job::new(url, title, slug, AtsType::Bamboohr, Some(ats_id));
            job.location = location;
            job.department = dept_name.clone();
            jobs.push(job);
        }
    }
    if positions_seen > 0 && jobs.is_empty() {
        return Err(AppError::collector(format!(
            "BambooHR widget for {slug} contains jobs but none matched the parser"
        )));
    }
    Ok(jobs)
}

async fn enrich_one(client: &HttpClient, slug: &str, job: &mut Job) {
    let Some(ats_id) = job.ats_id.clone() else {
        return;
    };
    let url = DETAIL_TEMPLATE
        .replace("{slug}", slug)
        .replace("{id}", &ats_id);
    let headers = header_map(&[
        ("User-Agent", "Mozilla/5.0"),
        ("Accept", "application/json"),
        ("X-Requested-With", "XMLHttpRequest"),
    ]);
    let response = match client
        .request(
            Method::GET,
            &url,
            RequestOptions {
                headers,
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
    let text = match response.text().await {
        Ok(text) => text,
        Err(_) => return,
    };
    let payload: Value = match serde_json::from_str(&text) {
        Ok(payload) => payload,
        Err(_) => return,
    };
    let opening = payload
        .get("result")
        .filter(|value| truthy(Some(*value)))
        .and_then(Value::as_object)
        .and_then(|result| result.get("jobOpening"))
        .filter(|value| truthy(Some(*value)))
        .and_then(Value::as_object);
    let Some(opening) = opening else {
        return;
    };
    apply_opening_to_job(job, opening);
}

async fn enrich_all(client: &HttpClient, slug: &str, jobs: &mut [Job]) {
    for job in jobs.iter_mut() {
        enrich_one(client, slug, job).await;
    }
}

#[derive(Debug, Clone, Copy)]
pub struct BambooHrCollector;

#[async_trait]
impl Collector for BambooHrCollector {
    fn ats(&self) -> AtsType {
        AtsType::Bamboohr
    }

    async fn fetch(&self, ctx: &CollectorContext) -> Result<Vec<Job>> {
        let slug = ctx.company.slug.as_str();
        let url = WIDGET_TEMPLATE.replace("{slug}", slug);
        let response = ctx
            .client
            .request(
                Method::GET,
                &url,
                RequestOptions {
                    headers: header_map(&[("User-Agent", "Mozilla/5.0")]),
                    max_retries: MAX_RETRIES,
                    retry_base_delay: RETRY_BASE_DELAY,
                    allow_not_found: true,
                    ..Default::default()
                },
            )
            .await
            .map_err(|err| match err {
                AppError::CompanyNotFound(_) => err,
                AppError::Status(code) => {
                    AppError::collector(format!("BambooHR ({slug}) returned {code}"))
                }
                other => AppError::collector(format!("BambooHR fetch failed for {slug}: {other}")),
            })?;
        let status = response.status().as_u16();
        if status == 404 {
            return Err(AppError::not_found(format!(
                "BambooHR tenant not found: {slug}"
            )));
        }
        if status != 200 {
            return Err(AppError::collector(format!(
                "BambooHR ({slug}) returned {status}"
            )));
        }
        let body = response.text().await?;
        let mut jobs = if body.trim_start().starts_with('{') {
            let payload: Value = serde_json::from_str(&body).map_err(|error| {
                AppError::collector(format!(
                    "BambooHR widget for {slug} returned malformed JSON: {error}"
                ))
            })?;
            parse_widget_json(&payload, slug)?
        } else {
            let jobs = parse_widget(&body, slug);
            if jobs.is_empty() && body.to_ascii_lowercase().contains("bhrpositionid_") {
                return Err(AppError::collector(format!(
                    "BambooHR widget for {slug} contains jobs but none matched the parser"
                )));
            }
            jobs
        };
        if ctx.include_descriptions && !jobs.is_empty() {
            enrich_all(&ctx.client, slug, &mut jobs).await;
        }
        Ok(jobs)
    }

    async fn get_description(&self, ctx: &CollectorContext, job: &Job) -> Result<Option<String>> {
        if job
            .description
            .as_deref()
            .map(|description| !description.is_empty())
            .unwrap_or(false)
        {
            return Ok(job.description.clone());
        }
        let mut copy = job.clone();
        enrich_one(&ctx.client, &ctx.company.slug, &mut copy).await;
        Ok(copy.description)
    }
}

pub fn create() -> Box<dyn Collector> {
    Box::new(BambooHrCollector)
}
