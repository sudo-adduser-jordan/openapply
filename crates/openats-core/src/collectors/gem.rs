use async_trait::async_trait;
use chrono::{DateTime, Utc};
use futures_util::future::join_all;
use reqwest::Method;
use serde_json::{json, Map, Value};

use crate::collectors::helpers::{html_unescape, strip_html, truncate_chars};
use crate::collectors::{Collector, CollectorContext};
use crate::error::{AppError, Result};
use crate::http::{header_map, RequestOptions};
use crate::models::{AtsType, EmploymentType, Job};

const BASE_URL: &str = "https://jobs.gem.com";
const GRAPHQL_URL: &str = "https://jobs.gem.com/api/public/graphql/batch";
const DETAIL_BATCH_SIZE: usize = 20;

const JOB_BOARD_LIST_QUERY: &str = r#"
query JobBoardList($boardId: String!) {
  oatsExternalJobPostings(boardId: $boardId) {
    jobPostings {
      id
      extId
      title
      locations { id name city isoCountry isRemote extId __typename }
      job {
        id
        department { id name extId __typename }
        locationType
        employmentType
        __typename
      }
      __typename
    }
    __typename
  }
}
"#;

const EXTERNAL_JOB_POSTING_QUERY: &str = r#"
query ExternalJobPostingQuery($boardId: String!, $extId: String!) {
  oatsExternalJobPosting(boardId: $boardId, extId: $extId) {
    id
    title
    descriptionHtml
    extId
    startDateTs
    firstPublishedTsSec
    companyUrl
    locations {
      id
      extId
      name
      city
      isoCountry
      isRemote
      __typename
    }
    job {
      id
      locationType
      employmentType
      requisitionId
      teamDisplayName
      department { id extId name __typename }
      __typename
    }
    compensationHtml
    __typename
  }
}
"#;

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

fn map_employment_type(raw: &str) -> Option<String> {
    let mapped = match raw.to_uppercase().as_str() {
        "FULL_TIME" | "FULLTIME" => EmploymentType::FullTime,
        "PART_TIME" | "PARTTIME" => EmploymentType::PartTime,
        "CONTRACT" | "CONTRACTOR" => EmploymentType::Contract,
        "TEMPORARY" | "TEMP" => EmploymentType::Temporary,
        "INTERN" | "INTERNSHIP" => EmploymentType::Intern,
        _ => return None,
    };
    Some(mapped.as_str().to_string())
}

fn html_unescape_for_desc(value: &Value, cap: usize) -> Option<String> {
    let raw = match value {
        Value::String(s) => s,
        _ => return None,
    };
    let unescaped = html_unescape(raw);
    let trimmed = unescaped.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(truncate_chars(trimmed, cap))
    }
}

fn locations_slice(value: Option<&Value>) -> &[Value] {
    match value {
        Some(Value::Array(items)) => items.as_slice(),
        _ => &[],
    }
}

fn extract_location(locations: &[Value]) -> Option<String> {
    let first = locations.first()?.as_object()?;
    let mut parts = Vec::new();
    for key in ["city", "isoCountry"] {
        if let Some(value) = first.get(key) {
            if truthy(Some(value)) {
                let text = py_string(value);
                if !text.is_empty() {
                    parts.push(text);
                }
            }
        }
    }
    let joined = parts.join(", ");
    if !joined.is_empty() {
        Some(joined)
    } else {
        first
            .get("name")
            .and_then(Value::as_str)
            .map(str::to_string)
    }
}

fn extract_is_remote(locations: &[Value]) -> Option<bool> {
    if locations.is_empty() {
        return None;
    }
    let mut any_dict = false;
    for location in locations {
        if let Some(object) = location.as_object() {
            any_dict = true;
            if object.get("isRemote") == Some(&Value::Bool(true)) {
                return Some(true);
            }
        }
    }
    if any_dict {
        Some(false)
    } else {
        None
    }
}

fn parse_job(item: &Map<String, Value>, slug: &str) -> Job {
    let ext_value = item
        .get("extId")
        .filter(|value| truthy(Some(*value)))
        .or_else(|| item.get("id"));
    let ext_id = ext_value.map(py_string).unwrap_or_default();

    let job_obj = item.get("job").and_then(Value::as_object);
    let employment_type = job_obj
        .and_then(|object| object.get("employmentType"))
        .and_then(Value::as_str)
        .and_then(map_employment_type);

    let department = job_obj
        .and_then(|object| object.get("department"))
        .and_then(Value::as_object)
        .and_then(|dept| dept.get("name"))
        .and_then(Value::as_str)
        .map(str::to_string);

    let mut raw = Map::new();
    if let Some(object) = job_obj {
        for key in ["locationType", "employmentType"] {
            if let Some(value) = object.get(key) {
                if truthy(Some(value)) {
                    raw.insert(key.to_string(), value.clone());
                }
            }
        }
    }

    let title = item.get("title").map(py_string).unwrap_or_default();
    let locations = locations_slice(item.get("locations"));
    let mut job = Job::new(
        format!("{BASE_URL}/{slug}/{ext_id}"),
        title,
        slug,
        AtsType::Gem,
        Some(ext_id),
    );
    job.location = extract_location(locations);
    job.is_remote = extract_is_remote(locations);
    job.department = department;
    job.employment_type = employment_type;
    job.posted_at = None;
    job.raw = if raw.is_empty() {
        None
    } else {
        Some(Value::Object(raw))
    };
    job
}

fn apply_detail_to_job(job: &mut Job, detail: &Map<String, Value>) {
    if let Some(desc_html) = detail.get("descriptionHtml") {
        if let Value::String(raw) = desc_html {
            if !raw.trim().is_empty() {
                job.description = html_unescape_for_desc(desc_html, 25_000);
            }
        }
    }

    for key in ["firstPublishedTsSec", "startDateTs"] {
        if let Some(value) = detail.get(key) {
            if let Some(timestamp) = value.as_f64() {
                if timestamp > 0.0 {
                    let seconds = timestamp.trunc() as i64;
                    let nanos = ((timestamp.fract().abs()) * 1_000_000_000.0) as u32;
                    if let Some(datetime) = DateTime::<Utc>::from_timestamp(seconds, nanos) {
                        job.posted_at =
                            Some(datetime.to_rfc3339_opts(chrono::SecondsFormat::Secs, false));
                        break;
                    }
                }
            }
        }
    }

    if let Some(Value::Object(job_obj)) = detail.get("job") {
        if let Some(Value::String(requisition)) = job_obj.get("requisitionId") {
            let trimmed = requisition.trim();
            if !trimmed.is_empty() && job.requisition_id.is_none() {
                job.requisition_id = Some(trimmed.to_string());
            }
        }
    }

    if let Some(Value::String(comp_html)) = detail.get("compensationHtml") {
        if !comp_html.trim().is_empty() && job.salary_summary.is_none() {
            let stripped = strip_html(comp_html);
            let truncated = truncate_chars(&stripped, 500);
            job.salary_summary = if truncated.is_empty() {
                None
            } else {
                Some(truncated)
            };
        }
    }
}

async fn fetch_list(ctx: &CollectorContext, slug: &str) -> Result<Vec<Value>> {
    let payload = json!([
        {
            "operationName": "JobBoardList",
            "variables": {"boardId": slug},
            "query": JOB_BOARD_LIST_QUERY,
        }
    ]);
    let response = ctx
        .client
        .request(
            Method::POST,
            GRAPHQL_URL,
            RequestOptions {
                headers: header_map(&[("Content-Type", "application/json")]),
                json: Some(payload),
                allow_not_found: true,
                ..Default::default()
            },
        )
        .await
        .map_err(|err| match err {
            AppError::Status(code) => {
                AppError::collector(format!("Gem returned {code} for {slug}"))
            }
            AppError::CompanyNotFound(_) => {
                AppError::collector(format!("Gem returned 404 for {slug}"))
            }
            other => AppError::collector(format!("Gem fetch failed for {slug}: {other}")),
        })?;
    let status = response.status().as_u16();
    if status != 200 {
        return Err(AppError::collector(format!(
            "Gem returned {status} for {slug}"
        )));
    }
    let text = response
        .text()
        .await
        .map_err(|err| AppError::collector(format!("Gem fetch failed for {slug}: {err}")))?;
    let batch: Value = serde_json::from_str(&text).map_err(|err| {
        AppError::collector(format!("Gem returned malformed JSON for {slug}: {err}"))
    })?;
    if !truthy(Some(&batch)) {
        return Ok(Vec::new());
    }
    let batch_items = batch
        .as_array()
        .ok_or_else(|| AppError::collector(format!("Gem returned malformed JSON for {slug}")))?;
    let Some(first) = batch_items.first() else {
        return Ok(Vec::new());
    };
    let result_map = match first {
        Value::Object(map) => (*map).clone(),
        _ => Map::new(),
    };
    if truthy(result_map.get("errors")) {
        let message = result_map
            .get("errors")
            .and_then(Value::as_array)
            .and_then(|errors| errors.first())
            .and_then(Value::as_object)
            .and_then(|error| error.get("message"))
            .and_then(Value::as_str)
            .unwrap_or("");
        return Err(AppError::not_found(format!(
            "Gem board not found: {slug} ({message})"
        )));
    }
    let postings = result_map
        .get("data")
        .filter(|value| truthy(Some(*value)))
        .and_then(Value::as_object)
        .and_then(|data| data.get("oatsExternalJobPostings"))
        .filter(|value| truthy(Some(*value)))
        .and_then(Value::as_object)
        .and_then(|board| board.get("jobPostings"))
        .and_then(Value::as_array);
    Ok(postings
        .map(|items| {
            items
                .iter()
                .filter(|item| item.is_object())
                .cloned()
                .collect()
        })
        .unwrap_or_default())
}

async fn fetch_batch(
    ctx: &CollectorContext,
    slug: &str,
    batch: Vec<(usize, Value)>,
) -> Vec<(usize, Map<String, Value>)> {
    let payload = Value::Array(
        batch
            .iter()
            .map(|(_, ext_id)| {
                json!({
                    "operationName": "ExternalJobPostingQuery",
                    "variables": {"boardId": slug, "extId": ext_id},
                    "query": EXTERNAL_JOB_POSTING_QUERY,
                })
            })
            .collect(),
    );
    let response = match ctx
        .client
        .request(
            Method::POST,
            GRAPHQL_URL,
            RequestOptions {
                headers: header_map(&[("Content-Type", "application/json")]),
                json: Some(payload),
                max_retries: 1,
                allow_not_found: true,
                ..Default::default()
            },
        )
        .await
    {
        Ok(response) => response,
        Err(_) => return Vec::new(),
    };
    if response.status().as_u16() != 200 {
        return Vec::new();
    }
    let text = match response.text().await {
        Ok(text) => text,
        Err(_) => return Vec::new(),
    };
    let results: Value = match serde_json::from_str(&text) {
        Ok(results) => results,
        Err(_) => return Vec::new(),
    };
    let Some(array) = results.as_array() else {
        return Vec::new();
    };
    let mut updates = Vec::new();
    for ((index, _), result) in batch.iter().zip(array.iter()) {
        let Some(result_obj) = result.as_object() else {
            continue;
        };
        if truthy(result_obj.get("errors")) {
            continue;
        }
        let detail = result_obj
            .get("data")
            .filter(|value| truthy(Some(*value)))
            .and_then(Value::as_object)
            .and_then(|data| data.get("oatsExternalJobPosting"))
            .and_then(Value::as_object);
        if let Some(detail) = detail {
            updates.push((*index, (*detail).clone()));
        }
    }
    updates
}

async fn enrich_with_details(
    ctx: &CollectorContext,
    slug: &str,
    jobs: &mut [Job],
    postings: &[Value],
) {
    let mut pairs: Vec<(usize, Value)> = Vec::new();
    for (index, (_, posting)) in jobs.iter().zip(postings.iter()).enumerate() {
        let Some(object) = posting.as_object() else {
            continue;
        };
        let ext_id = object
            .get("extId")
            .filter(|value| truthy(Some(*value)))
            .or_else(|| object.get("id").filter(|value| truthy(Some(*value))));
        if let Some(ext_id) = ext_id {
            pairs.push((index, ext_id.clone()));
        }
    }
    if pairs.is_empty() {
        return;
    }
    let batches: Vec<Vec<(usize, Value)>> = pairs
        .chunks(DETAIL_BATCH_SIZE)
        .map(|chunk| chunk.to_vec())
        .collect();
    let results = join_all(
        batches
            .into_iter()
            .map(|batch| fetch_batch(ctx, slug, batch)),
    )
    .await;
    for updates in results {
        for (index, detail) in updates {
            if let Some(job) = jobs.get_mut(index) {
                apply_detail_to_job(job, &detail);
            }
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct GemCollector;

#[async_trait]
impl Collector for GemCollector {
    fn ats(&self) -> AtsType {
        AtsType::Gem
    }

    async fn fetch(&self, ctx: &CollectorContext) -> Result<Vec<Job>> {
        let slug = ctx.company.slug.clone();
        let postings = fetch_list(ctx, &slug).await?;
        let mut jobs = Vec::with_capacity(postings.len());
        for posting in &postings {
            if let Some(object) = posting.as_object() {
                jobs.push(parse_job(object, &slug));
            }
        }
        if ctx.include_descriptions && !jobs.is_empty() {
            enrich_with_details(ctx, &slug, &mut jobs, &postings).await;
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
        let ats_id = job.ats_id.clone();
        let posting = json!({"extId": ats_id});
        enrich_with_details(
            ctx,
            &ctx.company.slug,
            std::slice::from_mut(&mut copy),
            std::slice::from_ref(&posting),
        )
        .await;
        Ok(copy.description)
    }
}

pub fn create() -> Box<dyn Collector> {
    Box::new(GemCollector)
}
