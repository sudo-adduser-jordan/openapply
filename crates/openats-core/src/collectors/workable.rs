use std::collections::HashSet;

use async_trait::async_trait;
use reqwest::Method;
use serde_json::{Map, Value};

use crate::collectors::helpers::{parse_iso_datetime, strip_html, truncate_chars, value_to_string};
use crate::collectors::{Collector, CollectorContext};
use crate::error::Result;
use crate::http::{header_map, RequestOptions};
use crate::models::{AtsType, EmploymentType, Job};

#[derive(Debug, Clone, Copy)]
pub struct WorkableCollector;

pub fn create() -> Box<dyn Collector> {
    Box::new(WorkableCollector)
}

const USER_AGENT: &str = "Mozilla/5.0 (compatible; openats/1.0)";
const MAX_RETRIES: u32 = 4;
const RETRY_BASE_DELAY: f64 = 1.5;
#[allow(dead_code)]
const DETAIL_CONCURRENCY: usize = 4;

const EMPLOYMENT_PATTERNS: &[(&str, EmploymentType)] = &[
    ("intern", EmploymentType::Intern),
    ("internship", EmploymentType::Intern),
    ("trainee", EmploymentType::Intern),
    ("contract", EmploymentType::Contract),
    ("contractor", EmploymentType::Contract),
    ("freelance", EmploymentType::Contract),
    ("fixed-term", EmploymentType::Contract),
    ("fixed term", EmploymentType::Contract),
    ("temporary", EmploymentType::Temporary),
    ("casual", EmploymentType::Temporary),
    ("seasonal", EmploymentType::Temporary),
    ("part-time", EmploymentType::PartTime),
    ("part time", EmploymentType::PartTime),
    ("parttime", EmploymentType::PartTime),
    ("full-time", EmploymentType::FullTime),
    ("full time", EmploymentType::FullTime),
    ("fulltime", EmploymentType::FullTime),
    ("permanent", EmploymentType::FullTime),
];

#[async_trait]
impl Collector for WorkableCollector {
    fn ats(&self) -> AtsType {
        AtsType::Workable
    }

    async fn fetch(&self, ctx: &CollectorContext) -> Result<Vec<Job>> {
        let url = if ctx.include_descriptions {
            format!(
                "https://apply.workable.com/api/v1/widget/accounts/{}?details=true",
                ctx.company.slug
            )
        } else {
            format!(
                "https://apply.workable.com/api/v1/widget/accounts/{}",
                ctx.company.slug
            )
        };
        let options = RequestOptions {
            headers: header_map(&[("User-Agent", USER_AGENT), ("Accept", "application/json")]),
            max_retries: MAX_RETRIES,
            retry_base_delay: RETRY_BASE_DELAY,
            retryable_statuses: vec![429],
            ..Default::default()
        };
        let response = ctx.client.request(Method::GET, &url, options).await?;
        let payload: Value = response.json().await?;
        let mut jobs = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        if let Some(items) = payload.get("jobs").and_then(Value::as_array) {
            for item in items {
                if let Some(job) = parse_job(ctx, item) {
                    if let Some(id) = job.ats_id.clone() {
                        if seen.insert(id) {
                            jobs.push(job);
                        }
                    } else {
                        jobs.push(job);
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
        let Some(shortcode) = job.ats_id.as_deref().filter(|value| !value.is_empty()) else {
            return Ok(None);
        };
        let detail_url = format!(
            "https://apply.workable.com/api/v2/accounts/{}/jobs/{}",
            ctx.company.slug, shortcode
        );
        let detail_options = RequestOptions {
            headers: header_map(&[("User-Agent", USER_AGENT), ("Accept", "application/json")]),
            max_retries: 1,
            allow_not_found: true,
            ..Default::default()
        };
        if let Ok(response) = ctx
            .client
            .request(Method::GET, &detail_url, detail_options)
            .await
        {
            if response.status().as_u16() == 200 {
                if let Ok(detail) = response.json::<Value>().await {
                    if let Some(description) = posting_body(&detail) {
                        return Ok(Some(truncate_chars(&description, 25_000)));
                    }
                }
            }
        }
        let url = format!(
            "https://apply.workable.com/{}/jobs/view/{}.md",
            ctx.company.slug, shortcode
        );
        let options = RequestOptions {
            headers: header_map(&[("User-Agent", USER_AGENT), ("Accept", "text/markdown")]),
            max_retries: 1,
            allow_not_found: true,
            ..Default::default()
        };
        let response = match ctx.client.request(Method::GET, &url, options).await {
            Ok(response) => response,
            Err(_) => return Ok(None),
        };
        if response.status().as_u16() != 200 {
            return Ok(None);
        }
        let text = match response.text().await {
            Ok(text) => text,
            Err(_) => return Ok(None),
        };
        let cleaned = strip_markdown_wrapper(&text);
        if cleaned.is_empty() {
            Ok(None)
        } else {
            Ok(Some(truncate_chars(&cleaned, 25_000)))
        }
    }

    async fn enrich_descriptions(&self, ctx: &CollectorContext, jobs: &mut Vec<Job>) -> Result<()> {
        for job in jobs.iter_mut() {
            if job
                .description
                .as_deref()
                .map(|description| !description.is_empty())
                .unwrap_or(false)
            {
                continue;
            }
            if let Some(description) = self.get_description(ctx, job).await? {
                if !description.is_empty() {
                    job.description = Some(description);
                }
            }
        }
        Ok(())
    }
}
fn posting_body(item: &Value) -> Option<String> {
    let mut parts: Vec<String> = Vec::new();
    for key in ["description", "requirements", "benefits"] {
        if let Some(text) = item.get(key).and_then(Value::as_str) {
            let stripped = strip_html(text);
            let trimmed = stripped.trim();
            if !trimmed.is_empty() && !parts.iter().any(|part| part == trimmed) {
                parts.push(trimmed.to_string());
            }
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(truncate_chars(&parts.join("\n\n"), 25_000))
    }
}

fn strip_markdown_wrapper(text: &str) -> String {
    let mut body = text.trim();
    if let Some(index) = body.find("## Description") {
        body = body[index + "## Description".len()..].trim_start();
    }
    if let Some(index) = body.find("## Apply") {
        body = body[..index].trim_end();
    }
    body.to_string()
}

fn is_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().map(|v| v != 0.0).unwrap_or(true),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

fn first_truthy<'a>(values: &[Option<&'a Value>]) -> Option<&'a Value> {
    for value in values.iter() {
        if let Some(candidate) = *value {
            if is_truthy(candidate) {
                return Some(candidate);
            }
        }
    }
    None
}

fn map_employment_type(commitment: Option<&str>) -> Option<&'static str> {
    let commitment = commitment?;
    let norm = commitment.to_lowercase();
    for &(needle, mapped) in EMPLOYMENT_PATTERNS {
        if norm.contains(needle) {
            return Some(mapped.as_str());
        }
    }
    None
}

fn join_parts(parts: &[Option<&Value>]) -> Option<String> {
    let mut values = Vec::new();
    for part in parts {
        if let Some(value) = part {
            if is_truthy(value) {
                if let Some(text) = value_to_string(Some(value)) {
                    values.push(text);
                }
            }
        }
    }
    if values.is_empty() {
        None
    } else {
        Some(values.join(", "))
    }
}

fn country_name_to_iso(value: Option<&Value>) -> Option<String> {
    let raw = value?.as_str()?;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.eq_ignore_ascii_case("uk") {
        return Some("GB".to_string());
    }
    crate::countries::infer_country_iso(Some(trimmed))
}

fn extract_country_iso(item: &Value) -> Option<String> {
    let from_locations = item
        .get("locations")
        .and_then(Value::as_array)
        .and_then(|locations| locations.first())
        .and_then(Value::as_object)
        .and_then(|first| first.get("country"));
    if let Some(result) = country_name_to_iso(from_locations) {
        return Some(result);
    }
    let from_nested = item
        .get("location")
        .and_then(Value::as_object)
        .filter(|nested| !nested.is_empty())
        .and_then(|nested| nested.get("country"));
    if let Some(result) = country_name_to_iso(from_nested) {
        return Some(result);
    }
    country_name_to_iso(item.get("country"))
}

fn extract_location(item: &Value) -> Option<String> {
    if let Some(first) = item
        .get("locations")
        .and_then(Value::as_array)
        .and_then(|locations| locations.first())
    {
        let object = first.as_object();
        let parts = [
            object.and_then(|value| value.get("city")),
            object.and_then(|value| value.get("region")),
            object.and_then(|value| value.get("country")),
        ];
        if let Some(joined) = join_parts(&parts) {
            return Some(joined);
        }
    }
    if let Some(nested) = item
        .get("location")
        .and_then(Value::as_object)
        .filter(|nested| !nested.is_empty())
    {
        let parts = [
            nested.get("city"),
            nested.get("region"),
            nested.get("country"),
        ];
        if let Some(joined) = join_parts(&parts) {
            return Some(joined);
        }
    }
    let parts = [item.get("city"), item.get("state"), item.get("country")];
    join_parts(&parts)
}

fn parse_job(ctx: &CollectorContext, item: &Value) -> Option<Job> {
    if !item.is_object() {
        return None;
    }

    let url_raw = first_truthy(&[item.get("url"), item.get("application_url")]);
    let url = url_raw
        .and_then(|value| value_to_string(Some(value)))
        .unwrap_or_default();

    let commitment_raw = first_truthy(&[item.get("type"), item.get("employment_type")]);
    let commitment = commitment_raw
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let employment_type = map_employment_type(commitment).map(str::to_string);

    let is_remote = match item.get("telecommuting") {
        Some(Value::Bool(flag)) => Some(*flag),
        _ => match item.get("remote") {
            Some(Value::Bool(flag)) => Some(*flag),
            _ => None,
        },
    };

    let country_iso = extract_country_iso(item);
    let location = extract_location(item);

    let mut raw = Map::new();
    for key in [
        "department",
        "function",
        "industry",
        "experience",
        "education",
        "language",
        "locations",
    ] {
        if let Some(value) = item.get(key) {
            if is_truthy(value) {
                raw.insert(key.to_string(), value.clone());
            }
        }
    }
    let raw_value = if raw.is_empty() {
        None
    } else {
        Some(Value::Object(raw))
    };

    let ats_id = match first_truthy(&[item.get("shortcode")]) {
        Some(value) => value_to_string(Some(value)).unwrap_or_default(),
        None => match first_truthy(&[item.get("code")]) {
            Some(value) => value_to_string(Some(value)).unwrap_or_default(),
            None => match item.get("id") {
                None | Some(Value::Null) => String::new(),
                Some(value) => value_to_string(Some(value)).unwrap_or_default(),
            },
        },
    };

    let published = first_truthy(&[item.get("published_on"), item.get("created_at")]);
    let posted_at = parse_iso_datetime(published.and_then(Value::as_str));
    let title = item
        .get("title")
        .and_then(|value| value_to_string(Some(value)))
        .unwrap_or_default();
    let language = item
        .get("language")
        .and_then(|value| value_to_string(Some(value)));
    let department = item
        .get("department")
        .and_then(Value::as_str)
        .map(str::to_string);

    let company = if ctx.company.name.trim().is_empty() {
        ctx.company.slug.clone()
    } else {
        ctx.company.name.clone()
    };
    let apply_url = item
        .get("application_url")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty() && *value != url)
        .map(str::to_string);
    let workplace = item
        .get("workplace")
        .and_then(Value::as_str)
        .map(str::to_string);
    let workplace_type = match workplace.as_deref() {
        Some("remote") | Some("hybrid") | Some("on-site") | Some("onsite") => workplace.clone(),
        _ => None,
    };
    let locations: Vec<String> = item
        .get("locations")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_object)
                .filter_map(|place| {
                    let parts = [place.get("city"), place.get("region"), place.get("country")];
                    join_parts(&parts)
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let mut job = Job::new(url, title, company, AtsType::Workable, Some(ats_id));
    job.location = location;
    if !locations.is_empty() {
        job.locations = Some(locations);
    }
    job.country_iso = country_iso;
    job.language = language;
    job.apply_url = apply_url;
    job.workplace_type = workplace_type;
    job.commitment = commitment.map(str::to_string);
    if ctx.include_descriptions {
        job.description = posting_body(item);
    }
    job.is_remote = is_remote;
    job.department = department;
    job.employment_type = employment_type;
    job.posted_at = posted_at;
    job.raw = raw_value;
    Some(job)
}
