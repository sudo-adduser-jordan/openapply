use async_trait::async_trait;
use reqwest::Method;
use serde_json::{Map, Value};

use crate::collectors::helpers::{parse_iso_datetime, strip_html, truncate_chars, value_to_string};
use crate::collectors::{Collector, CollectorContext};
use crate::error::Result;
use crate::http::{form_params, RequestOptions};
use crate::models::{AtsType, EmploymentType, Job};

#[derive(Debug, Clone, Copy)]
pub struct SmartRecruitersCollector;

pub fn create() -> Box<dyn Collector> {
    Box::new(SmartRecruitersCollector)
}

const PAGE_LIMIT: usize = 100;
#[allow(dead_code)]
const DETAIL_CONCURRENCY: usize = 8;

const EMPLOYMENT_MAP: &[(&str, EmploymentType)] = &[
    ("permanent", EmploymentType::FullTime),
    ("regular", EmploymentType::FullTime),
    ("full-time", EmploymentType::FullTime),
    ("fulltime", EmploymentType::FullTime),
    ("full_time", EmploymentType::FullTime),
    ("part-time", EmploymentType::PartTime),
    ("parttime", EmploymentType::PartTime),
    ("part_time", EmploymentType::PartTime),
    ("contract", EmploymentType::Contract),
    ("contractor", EmploymentType::Contract),
    ("freelance", EmploymentType::Contract),
    ("fixed-term", EmploymentType::Contract),
    ("fixed_term", EmploymentType::Contract),
    ("intern", EmploymentType::Intern),
    ("internship", EmploymentType::Intern),
    ("trainee", EmploymentType::Intern),
    ("apprentice", EmploymentType::Intern),
    ("temporary", EmploymentType::Temporary),
    ("seasonal", EmploymentType::Temporary),
    ("casual", EmploymentType::Temporary),
];

#[async_trait]
impl Collector for SmartRecruitersCollector {
    fn ats(&self) -> AtsType {
        AtsType::Smartrecruiters
    }

    async fn fetch(&self, ctx: &CollectorContext) -> Result<Vec<Job>> {
        let url = format!(
            "https://api.smartrecruiters.com/v1/companies/{}/postings",
            ctx.company.slug
        );
        let mut all_jobs = Vec::new();
        let mut offset: usize = 0;
        loop {
            let offset_value = offset.to_string();
            let options = RequestOptions {
                params: form_params(&[("limit", "100"), ("offset", offset_value.as_str())]),
                max_retries: 1,
                ..Default::default()
            };
            let response = ctx.client.request(Method::GET, &url, options).await?;
            let payload: Value = response.json().await?;
            let content = payload.get("content").and_then(Value::as_array);
            let count = content.map(|items| items.len()).unwrap_or(0);
            if let Some(items) = content {
                for item in items {
                    if let Some(job) = parse_job(ctx, item) {
                        all_jobs.push(job);
                    }
                }
            }
            if count < PAGE_LIMIT {
                break;
            }
            offset += PAGE_LIMIT;
        }
        Ok(all_jobs)
    }

    async fn get_description(&self, ctx: &CollectorContext, job: &Job) -> Result<Option<String>> {
        if let Some(description) = &job.description {
            if !description.is_empty() {
                return Ok(Some(description.clone()));
            }
        }
        let Some(ats_id) = job.ats_id.as_deref().filter(|value| !value.is_empty()) else {
            return Ok(None);
        };
        let url = format!(
            "https://api.smartrecruiters.com/v1/companies/{}/postings/{}",
            ctx.company.slug, ats_id
        );
        let options = RequestOptions {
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
        let data: Value = match response.json().await {
            Ok(data) => data,
            Err(_) => return Ok(None),
        };
        Ok(detail_description(&data))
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

fn detail_description(detail: &Value) -> Option<String> {
    let sections = detail
        .get("jobAd")
        .and_then(Value::as_object)
        .and_then(|job_ad| job_ad.get("sections"))
        .and_then(Value::as_object)?;
    let mut parts = Vec::new();
    for key in [
        "jobDescription",
        "qualifications",
        "additionalInformation",
        "companyDescription",
    ] {
        if let Some(section) = sections.get(key).and_then(Value::as_object) {
            if let Some(text) = section.get("text").and_then(Value::as_str) {
                if !text.trim().is_empty() {
                    parts.push(strip_html(text));
                }
            }
        }
    }
    if parts.is_empty() {
        None
    } else {
        let joined = parts.join("\n\n");
        Some(truncate_chars(&joined, 25_000))
    }
}

fn format_location(location: &Map<String, Value>) -> Option<String> {
    let mut parts = Vec::new();
    for key in ["city", "region", "country"] {
        if let Some(value) = location.get(key).and_then(Value::as_str) {
            let trimmed = value.trim();
            if !trimmed.is_empty() {
                parts.push(trimmed.to_string());
            }
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join(", "))
    }
}

fn country_name_to_iso(country: &str) -> Option<String> {
    let key = country.trim().to_lowercase();
    if key.is_empty() {
        return None;
    }
    if key.chars().count() == 2 {
        if key == "uk" {
            Some("GB".to_string())
        } else {
            None
        }
    } else {
        crate::countries::infer_country_iso(Some(key.as_str()))
    }
}

fn infer_country_from_location(location: &Map<String, Value>) -> Option<String> {
    let country = location.get("country").and_then(Value::as_str)?;
    country_name_to_iso(country)
}

fn map_employment_type(value: Option<&Value>) -> Option<&'static str> {
    let raw = value?.as_str()?;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let norm = trimmed.to_lowercase().replace('-', "_").replace(' ', "_");
    for &(key, mapped) in EMPLOYMENT_MAP {
        if key == norm.as_str() {
            return Some(mapped.as_str());
        }
    }
    for &(needle, mapped) in EMPLOYMENT_MAP {
        if norm.contains(needle) {
            return Some(mapped.as_str());
        }
    }
    None
}

fn parse_job(ctx: &CollectorContext, item: &Value) -> Option<Job> {
    if !item.is_object() {
        return None;
    }

    let location = item.get("location").and_then(Value::as_object);
    let location_string = location.and_then(format_location);
    let country_iso = location.and_then(infer_country_from_location);

    let is_remote = if let Some(location) = location {
        let remote_flag = location.get("remote");
        let explicit_true = matches!(remote_flag, Some(Value::Bool(true)));
        let country_remote = matches!(
            location.get("country"),
            Some(Value::String(value)) if value.as_str() == "remote"
        );
        if explicit_true || country_remote {
            Some(true)
        } else if matches!(remote_flag, Some(Value::Bool(_))) {
            Some(false)
        } else {
            None
        }
    } else {
        None
    };

    let department_label = item
        .get("department")
        .and_then(Value::as_object)
        .and_then(|department| department.get("label"))
        .and_then(Value::as_str)
        .map(str::to_string);
    let function_label = item
        .get("function")
        .and_then(Value::as_object)
        .and_then(|function| function.get("label"))
        .and_then(Value::as_str)
        .map(str::to_string);
    let mut department = department_label;
    if department
        .as_deref()
        .map(|value| value.is_empty())
        .unwrap_or(true)
    {
        if let Some(function) = function_label {
            department = Some(function);
        }
    }

    let type_object = item.get("typeOfEmployment").and_then(Value::as_object);
    let employment_id = type_object.and_then(|object| object.get("id"));
    let employment_label = type_object.and_then(|object| object.get("label"));
    let employment_type =
        map_employment_type(employment_id).or_else(|| map_employment_type(employment_label));

    let mut raw = Map::new();
    for key in [
        "industry",
        "function",
        "department",
        "experienceLevel",
        "creator",
        "company",
        "refNumber",
        "customField",
        "language",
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

    let id = item
        .get("id")
        .and_then(|value| value_to_string(Some(value)))
        .unwrap_or_default();
    let title = item
        .get("name")
        .and_then(|value| value_to_string(Some(value)))
        .unwrap_or_default();
    let language = match item.get("language") {
        Some(Value::Object(object)) => object
            .get("code")
            .and_then(|value| value_to_string(Some(value))),
        Some(value) => value_to_string(Some(value)),
        None => None,
    };
    let requisition_id = item
        .get("refNumber")
        .filter(|value| is_truthy(value))
        .and_then(|value| value_to_string(Some(value)));
    let posted_at = parse_iso_datetime(item.get("releasedDate").and_then(Value::as_str));

    let mut job = Job::new(
        format!(
            "https://jobs.smartrecruiters.com/{}/{}",
            ctx.company.slug, id
        ),
        title,
        ctx.company.slug.clone(),
        AtsType::Smartrecruiters,
        Some(id),
    );
    job.location = location_string;
    job.country_iso = country_iso;
    job.language = language;
    job.is_remote = is_remote;
    job.department = department;
    job.employment_type = employment_type.map(str::to_string);
    job.requisition_id = requisition_id;
    job.posted_at = posted_at;
    job.raw = raw_value;
    Some(job)
}
