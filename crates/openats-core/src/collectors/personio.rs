use async_trait::async_trait;
use regex::Regex;
use reqwest::Method;
use serde_json::{Map, Value};
use url::Url;

use crate::collectors::helpers::{
    html_unescape, parse_iso_datetime, truncate_chars, value_to_string,
};
use crate::collectors::{Collector, CollectorContext};
use crate::error::{AppError, Result};
use crate::http::{header_map, RequestOptions};
use crate::models::{AtsType, EmploymentType, Job};

#[derive(Debug, Clone, Copy)]
pub struct PersonioCollector;

pub fn create() -> Box<dyn Collector> {
    Box::new(PersonioCollector)
}

const ENDPOINTS: &[&str] = &["/search.json", "/api/careers/jobs/list/"];
#[allow(dead_code)]
const DETAIL_CONCURRENCY: usize = 8;

const EMPLOYMENT_PATTERNS: &[(&str, EmploymentType)] = &[
    ("intern", EmploymentType::Intern),
    ("trainee", EmploymentType::Intern),
    ("working student", EmploymentType::Intern),
    ("apprentice", EmploymentType::Intern),
    ("freelance", EmploymentType::Contract),
    ("freelancer", EmploymentType::Contract),
    ("contract", EmploymentType::Contract),
    ("fixed term", EmploymentType::Contract),
    ("fixed-term", EmploymentType::Contract),
    ("temp", EmploymentType::Temporary),
    ("temporary", EmploymentType::Temporary),
    ("seasonal", EmploymentType::Temporary),
    ("permanent", EmploymentType::FullTime),
    ("regular", EmploymentType::FullTime),
    ("full-time", EmploymentType::FullTime),
    ("fulltime", EmploymentType::FullTime),
    ("part-time", EmploymentType::PartTime),
    ("parttime", EmploymentType::PartTime),
];

#[async_trait]
impl Collector for PersonioCollector {
    fn ats(&self) -> AtsType {
        AtsType::Personio
    }

    async fn fetch(&self, ctx: &CollectorContext) -> Result<Vec<Job>> {
        let base = resolve_base_url(&ctx.company.slug);
        let mut last_error = false;
        let mut answered = false;
        let mut jobs: Vec<Job> = Vec::new();
        for path in ENDPOINTS {
            let url = format!("{base}{path}");
            let options = RequestOptions {
                max_retries: 3,
                allow_not_found: true,
                ..Default::default()
            };
            let response = match ctx.client.request(Method::GET, &url, options).await {
                Ok(response) => response,
                Err(_) => {
                    last_error = true;
                    continue;
                }
            };
            let status = response.status().as_u16();
            if status == 404 {
                continue;
            }
            if status != 200 {
                last_error = true;
                continue;
            }
            let payload: Value = match response.json().await {
                Ok(payload) => payload,
                Err(_) => continue,
            };
            answered = true;
            let items = normalize_items(&payload);
            if !items.is_empty() {
                jobs = items
                    .into_iter()
                    .filter_map(|item| parse_job(item, &base, ctx))
                    .collect();
                break;
            }
        }
        if !jobs.is_empty() {
            return Ok(jobs);
        }
        if last_error || !answered {
            return Err(AppError::not_found(format!(
                "Personio tenant {} did not respond on any known endpoint",
                ctx.company.slug
            )));
        }
        Ok(Vec::new())
    }

    async fn get_description(&self, ctx: &CollectorContext, job: &Job) -> Result<Option<String>> {
        if let Some(description) = &job.description {
            if !description.is_empty() {
                return Ok(Some(description.clone()));
            }
        }
        let options = RequestOptions {
            headers: header_map(&[("User-Agent", "Mozilla/5.0")]),
            max_retries: 1,
            allow_not_found: true,
            ..Default::default()
        };
        let response = match ctx.client.request(Method::GET, &job.url, options).await {
            Ok(response) => response,
            Err(_) => return Ok(None),
        };
        if response.status().as_u16() != 200 {
            return Ok(None);
        }
        let html = match response.text().await {
            Ok(html) => html,
            Err(_) => return Ok(None),
        };
        let description = extract_description(&html);
        Ok(description
            .map(|text| truncate_chars(&text, 25_000))
            .filter(|text| !text.is_empty()))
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

fn resolve_base_url(slug: &str) -> String {
    if slug.starts_with("http://") || slug.starts_with("https://") {
        slug.trim_end_matches('/').to_string()
    } else {
        format!("https://{slug}.jobs.personio.com")
    }
}

fn normalize_items(payload: &Value) -> Vec<&Value> {
    if let Some(items) = payload.as_array() {
        return items.iter().filter(|item| item.is_object()).collect();
    }
    if let Some(object) = payload.as_object() {
        for key in ["data", "jobs", "results", "items"] {
            if let Some(items) = object.get(key).and_then(Value::as_array) {
                return items.iter().filter(|item| item.is_object()).collect();
            }
        }
    }
    Vec::new()
}

fn extract_location(item: &Value) -> Option<String> {
    if let Some(Value::String(office)) = item.get("office") {
        return Some(office.clone());
    }
    let location = first_truthy(&[item.get("location"), item.get("office")]);
    match location {
        Some(Value::String(value)) => Some(value.clone()),
        Some(Value::Object(object)) => match object.get("name") {
            Some(value) if is_truthy(value) => value_to_string(Some(value)),
            _ => match object.get("city") {
                Some(value) if is_truthy(value) => value_to_string(Some(value)),
                _ => None,
            },
        },
        _ => None,
    }
}

fn parse_job(item: &Value, base: &str, ctx: &CollectorContext) -> Option<Job> {
    if !item.is_object() {
        return None;
    }

    let ats_id = first_truthy(&[item.get("id"), item.get("jobId"), item.get("uuid")])
        .and_then(|value| value_to_string(Some(value)))
        .unwrap_or_default();

    let mut employment_type: Option<&'static str> = None;
    for label in [
        item.get("employment_type"),
        item.get("employmentType"),
        item.get("schedule"),
    ] {
        if let Some(label) = label.and_then(Value::as_str) {
            if !label.trim().is_empty() {
                let normalized = label.trim().to_lowercase();
                for &(needle, mapped) in EMPLOYMENT_PATTERNS {
                    if normalized.contains(needle) {
                        employment_type = Some(mapped.as_str());
                        break;
                    }
                }
                if employment_type.is_some() {
                    break;
                }
            }
        }
    }

    let mut raw = Map::new();
    for key in [
        "subcompany",
        "department",
        "office",
        "occupation",
        "occupationCategory",
        "yearsOfExperience",
        "employment_type",
        "schedule",
        "category",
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

    let department = match item.get("department") {
        Some(Value::String(value)) => Some(value.clone()),
        Some(Value::Object(object)) => object
            .get("name")
            .and_then(Value::as_str)
            .map(str::to_string),
        _ => None,
    };

    let url = first_truthy(&[item.get("url")])
        .and_then(|value| value_to_string(Some(value)))
        .unwrap_or_else(|| format!("{base}/job/{ats_id}"));
    let title = first_truthy(&[item.get("name"), item.get("title"), item.get("subcompany")])
        .and_then(|value| value_to_string(Some(value)))
        .unwrap_or_else(|| "None".to_string());
    let company = Url::parse(base)
        .ok()
        .and_then(|parsed| parsed.host_str().map(str::to_string))
        .unwrap_or_else(|| ctx.company.slug.clone());
    let posted_at = parse_iso_datetime(
        first_truthy(&[item.get("createdAt"), item.get("created_at")]).and_then(Value::as_str),
    );

    let mut job = Job::new(url, title, company, AtsType::Personio, Some(ats_id));
    job.location = extract_location(item);
    job.department = department;
    job.employment_type = employment_type.map(str::to_string);
    job.posted_at = posted_at;
    job.raw = raw_value;
    Some(job)
}

fn extract_description(html: &str) -> Option<String> {
    let open_re = Regex::new(r"(?is)<\s*([a-zA-Z][a-zA-Z0-9:-]*)\b([^>]*)>").ok()?;
    let class_re = Regex::new(r#"(?is)\bclass\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>]+))"#).ok()?;
    let tag_re = Regex::new(r"(?is)<[^>]*>").ok()?;

    let mut block: Option<&str> = None;
    for captures in open_re.captures_iter(html) {
        let whole = captures.get(0)?;
        let name = captures.get(1)?.as_str();
        let attrs = captures.get(2)?.as_str();
        let Some(class_captures) = class_re.captures(attrs) else {
            continue;
        };
        let mut has_class = false;
        for index in 1..=3 {
            if let Some(value) = class_captures.get(index) {
                if value
                    .as_str()
                    .to_lowercase()
                    .contains("page_jobdescription")
                {
                    has_class = true;
                    break;
                }
            }
        }
        if !has_class {
            continue;
        }
        if whole.as_str().trim_end().ends_with("/>") {
            block = Some("");
        } else {
            let tag_lower = name.to_ascii_lowercase();
            let start = whole.end();
            let mut depth: usize = 1;
            let mut inner_end = html.len();
            for tag in tag_re.find_iter(&html[start..]) {
                let text = tag.as_str();
                let trimmed = text.trim_start_matches('<').trim_start();
                let (closing, rest) = if let Some(rest) = trimmed.strip_prefix('/') {
                    (true, rest)
                } else {
                    (false, trimmed)
                };
                let inner_name: String = rest
                    .chars()
                    .take_while(|character| {
                        character.is_ascii_alphanumeric() || *character == ':' || *character == '-'
                    })
                    .collect();
                if inner_name.is_empty() {
                    continue;
                }
                if closing {
                    if inner_name.eq_ignore_ascii_case(&tag_lower) {
                        depth -= 1;
                        if depth == 0 {
                            inner_end = start + tag.start();
                            break;
                        }
                    }
                } else if !text.trim_end().ends_with("/>")
                    && inner_name.eq_ignore_ascii_case(&tag_lower)
                {
                    depth += 1;
                }
            }
            block = Some(&html[start..inner_end]);
            break;
        }
        if block.is_some() {
            break;
        }
    }

    let inner = block?;
    let without_tags = tag_re.replace_all(inner, "\n");
    let unescaped = html_unescape(&without_tags);
    let mut lines: Vec<String> = Vec::new();
    for line in unescaped.lines() {
        let trimmed = line.trim();
        if !trimmed.is_empty() {
            lines.push(trimmed.to_string());
        }
    }
    if lines.is_empty() {
        return None;
    }
    let joined = lines.join("\n");
    let squashed = Regex::new(r"\n{3,}")
        .ok()?
        .replace_all(&joined, "\n\n")
        .trim()
        .to_string();
    if squashed.is_empty() {
        None
    } else {
        Some(squashed)
    }
}
