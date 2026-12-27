use std::collections::HashSet;
use std::sync::OnceLock;

use async_trait::async_trait;
use futures_util::future::join_all;
use regex::Regex;
use reqwest::Method;
use serde_json::{Map, Value};

use crate::collectors::helpers::{parse_iso_datetime, strip_html, truncate_chars, value_to_string};
use crate::collectors::{Collector, CollectorContext};
use crate::error::{AppError, Result};
use crate::http::{header_map, RequestOptions};
use crate::models::{AtsType, EmploymentType, Job};

const PAGE_LIMIT: i64 = 200;
const DEFAULT_SITE: &str = "CX_1";
const DETAIL_CONCURRENCY: usize = 8;

const EMPLOYMENT_TYPE_PATTERNS: &[(&str, EmploymentType)] = &[
    ("intern", EmploymentType::Intern),
    ("internship", EmploymentType::Intern),
    ("co-op", EmploymentType::Intern),
    ("temporary", EmploymentType::Temporary),
    ("seasonal", EmploymentType::Temporary),
    ("contractor", EmploymentType::Contract),
    ("contract", EmploymentType::Contract),
    ("fixed-term", EmploymentType::Contract),
    ("fixed term", EmploymentType::Contract),
    ("part-time", EmploymentType::PartTime),
    ("part time", EmploymentType::PartTime),
    ("parttime", EmploymentType::PartTime),
    ("full-time", EmploymentType::FullTime),
    ("full time", EmploymentType::FullTime),
    ("fulltime", EmploymentType::FullTime),
    ("regular", EmploymentType::FullTime),
    ("permanent", EmploymentType::FullTime),
];

const RAW_KEYS: &[&str] = &[
    "Category",
    "JobFamily",
    "JobFamilyName",
    "JobFunction",
    "JobFunctionCode",
    "WorkLocation",
    "WorkerType",
    "WorkerCategory",
    "WorkplaceTypeCode",
    "ContractType",
    "JobSchedule",
    "JobShift",
    "JobType",
    "Department",
    "Organization",
    "BusinessUnit",
    "PrimaryLocationCountry",
    "GeographyId",
    "LegalEmployer",
];

#[derive(Debug, Clone, Copy, Default)]
pub struct OracleCollector;

pub fn create() -> Box<dyn Collector> {
    Box::new(OracleCollector)
}

fn site_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"site_number=([^&]+)").unwrap())
}

fn site_path_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"/sites/([^/?#]+)").unwrap())
}

fn target_url(ctx: &CollectorContext) -> String {
    ctx.company
        .url
        .as_deref()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or(&ctx.company.slug)
        .to_string()
}

fn normalize_oracle_target(raw_url: &str) -> (String, String) {
    let site_match = site_re()
        .captures(raw_url)
        .and_then(|caps| caps.get(1))
        .map(|m| m.as_str().to_string());
    let mut site = site_match
        .clone()
        .unwrap_or_else(|| DEFAULT_SITE.to_string());
    if let Ok(parsed) = url::Url::parse(raw_url) {
        if let Some(host) = parsed.host_str() {
            if !parsed.scheme().is_empty() && !host.is_empty() {
                if site_match.is_none() {
                    if let Some(path_site) = site_path_re()
                        .captures(parsed.path())
                        .and_then(|caps| caps.get(1))
                    {
                        site = path_site.as_str().to_string();
                    }
                }
                let host_root = match parsed.port() {
                    Some(port) => format!("{}://{}:{}", parsed.scheme(), host, port),
                    None => format!("{}://{}", parsed.scheme(), host),
                };
                return (host_root.trim_end_matches('/').to_string(), site);
            }
        }
    }
    let base = raw_url
        .split('?')
        .next()
        .unwrap_or(raw_url)
        .trim_end_matches('/')
        .to_string();
    (base, site)
}

fn is_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().map(|f| f != 0.0).unwrap_or(true),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

fn is_meaningful(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().map(|f| f != 0.0).unwrap_or(true),
        Value::Object(_) => true,
    }
}

fn int_value(value: Option<&Value>, default: i64) -> i64 {
    match value {
        Some(Value::Number(n)) => n
            .as_i64()
            .or_else(|| n.as_f64().map(|f| f as i64))
            .unwrap_or(default),
        Some(Value::String(s)) => s.trim().parse::<i64>().unwrap_or(default),
        Some(Value::Bool(b)) => {
            if *b {
                1
            } else {
                0
            }
        }
        _ => default,
    }
}

fn first_truthy_string(item: &Value, keys: &[&str]) -> Option<String> {
    let obj = item.as_object()?;
    for key in keys {
        let Some(value) = obj.get(*key) else {
            continue;
        };
        if is_truthy(value) {
            if let Some(text) = value_to_string(Some(value)) {
                if !text.is_empty() {
                    return Some(text);
                }
            }
        }
    }
    None
}

fn first_truthy_value<'a>(item: &'a Value, keys: &[&str]) -> Option<&'a Value> {
    let obj = item.as_object()?;
    for key in keys {
        let Some(value) = obj.get(*key) else {
            continue;
        };
        if is_truthy(value) {
            return Some(value);
        }
    }
    None
}

async fn fetch_once(
    ctx: &CollectorContext,
    api: &str,
    base: &str,
    site: &str,
    offset: i64,
    expand: Option<&str>,
) -> Result<Value> {
    let mut params = vec![
        ("onlyData".to_string(), "true".to_string()),
        (
            "finder".to_string(),
            format!(
                "findReqs;siteNumber={},limit={},offset={}",
                site, PAGE_LIMIT, offset
            ),
        ),
    ];
    if let Some(expand) = expand {
        params.push(("expand".to_string(), expand.to_string()));
    }
    let options = RequestOptions {
        headers: header_map(&[("Accept", "application/json")]),
        params,
        max_retries: 3,
        retry_base_delay: 1.5,
        retryable_statuses: vec![429],
        ..Default::default()
    };
    match ctx.client.request(Method::GET, api, options).await {
        Ok(response) => Ok(response.json::<Value>().await?),
        Err(AppError::CompanyNotFound(_)) => Err(AppError::not_found(format!(
            "Oracle careers site not found: {}",
            base
        ))),
        Err(AppError::Status(code)) => Err(AppError::collector(format!(
            "Oracle returned {} for {} at offset={}",
            code, base, offset
        ))),
        Err(err) => Err(err),
    }
}

async fn fetch_with_retry(
    ctx: &CollectorContext,
    api: &str,
    base: &str,
    site: &str,
    offset: i64,
) -> Result<Value> {
    let not_found = || AppError::not_found(format!("Oracle careers site not found: {base}"));
    match fetch_once(
        ctx,
        api,
        base,
        site,
        offset,
        Some("requisitionList.secondaryLocations"),
    )
    .await
    {
        Ok(payload) => return Ok(payload),
        Err(AppError::CompanyNotFound(_)) => return Err(not_found()),
        Err(_) => {}
    }
    match fetch_once(ctx, api, base, site, offset, Some("requisitionList")).await {
        Ok(payload) => return Ok(payload),
        Err(AppError::CompanyNotFound(_)) => return Err(not_found()),
        Err(_) => {}
    }
    match fetch_once(ctx, api, base, site, offset, None).await {
        Ok(payload) => Ok(payload),
        Err(AppError::CompanyNotFound(_)) => Err(not_found()),
        Err(error) => Err(error),
    }
}

fn unwrap_payload(payload: &Value) -> (Vec<Value>, Option<i64>) {
    let Some(items) = payload.get("items").and_then(Value::as_array) else {
        return (Vec::new(), None);
    };
    let Some(first) = items.first().and_then(Value::as_object) else {
        return (Vec::new(), None);
    };
    let total_value = first.get("TotalJobsCount");
    let total = match total_value {
        Some(Value::Null) | None => None,
        Some(value) => Some(int_value(Some(value), 0)),
    };
    let requests = first
        .get("requisitionList")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    (requests, total)
}

fn parse_job(item: &Value, base: &str, site: &str, ctx: &CollectorContext) -> Job {
    let obj = item.as_object();
    let source_id = first_truthy_string(item, &["Id"])
        .or_else(|| first_truthy_string(item, &["RequisitionNumber"]))
        .unwrap_or_default();
    let host = url::Url::parse(base)
        .ok()
        .and_then(|url| url.host_str().map(str::to_lowercase))
        .unwrap_or_else(|| ctx.company.slug.to_lowercase());
    let ats_id = if source_id.is_empty() {
        String::new()
    } else {
        format!("{host}:{source_id}")
    };
    let company = url::Url::parse(base)
        .ok()
        .and_then(|url| url.host_str().map(str::to_string))
        .unwrap_or_else(|| ctx.company.slug.clone());
    let title = first_truthy_string(item, &["Title"]).unwrap_or_else(|| "Untitled".to_string());
    let description = obj
        .and_then(|o| o.get("ShortDescriptionStr"))
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .map(|value| truncate_chars(&strip_html(value), 25_000));
    let is_remote = obj
        .and_then(|o| o.get("WorkplaceTypeCode"))
        .and_then(Value::as_str)
        .map(|code| code.trim().to_uppercase())
        .and_then(|code| match code.as_str() {
            "ORA_REMOTE" | "ORA_FULL_TIME_REMOTE" => Some(true),
            "ORA_ON_SITE" | "ORA_ONSITE" => Some(false),
            _ => None,
        });
    let mut department: Option<String> = None;
    for key in ["Department", "Organization", "BusinessUnit"] {
        if let Some(value) = obj
            .and_then(|o| o.get(key))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            department = Some(value.to_string());
            break;
        }
    }
    let mut employment_type: Option<String> = None;
    for key in ["WorkerType", "JobType", "ContractType", "JobSchedule"] {
        let Some(value) = obj.and_then(|o| o.get(key)).and_then(Value::as_str) else {
            continue;
        };
        let trimmed = value.trim();
        if trimmed.is_empty() {
            continue;
        }
        let norm = trimmed.to_lowercase();
        for &(needle, mapped) in EMPLOYMENT_TYPE_PATTERNS {
            if norm.contains(needle) {
                employment_type = Some(mapped.as_str().to_string());
                break;
            }
        }
        if employment_type.is_some() {
            break;
        }
    }
    let requisition_id =
        first_truthy_string(item, &["RequisitionNumber", "RequisitionId", "ReqNumber"])
            .map(|value| value.trim().to_string());
    let mut raw = Map::new();
    for key in RAW_KEYS {
        if let Some(value) = obj
            .and_then(|o| o.get(*key))
            .filter(|value| is_meaningful(*value))
        {
            raw.insert((*key).to_string(), value.clone());
        }
    }
    let external_url = first_truthy_string(item, &["ExternalURL"]).unwrap_or_else(|| {
        format!(
            "{}/hcmUI/CandidateExperience/en/sites/{}/job/{}",
            base, site, source_id
        )
    });
    let date_value =
        first_truthy_value(item, &["PostedDate"]).or_else(|| obj.and_then(|o| o.get("CreatedOn")));
    let posted_at = parse_iso_datetime(date_value.and_then(Value::as_str));
    let location = obj
        .and_then(|o| o.get("PrimaryLocation"))
        .and_then(Value::as_str)
        .map(str::to_string);
    let mut job = Job::new(external_url, title, company, AtsType::Oracle, Some(ats_id));
    job.location = location;
    job.is_remote = is_remote;
    job.department = department;
    job.employment_type = employment_type;
    job.description = description;
    job.requisition_id = requisition_id;
    job.posted_at = posted_at;
    job.raw = if raw.is_empty() {
        None
    } else {
        Some(Value::Object(raw))
    };
    job
}

async fn enrich_one(ctx: &CollectorContext, detail_url: &str, job: &mut Job) {
    let Some(ats_id) = job
        .ats_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| value.rsplit(':').next().unwrap_or(value).to_string())
    else {
        return;
    };
    let options = RequestOptions {
        headers: header_map(&[("Accept", "application/json")]),
        params: vec![
            ("finder".to_string(), format!("ById;Id={}", ats_id)),
            ("onlyData".to_string(), "true".to_string()),
        ],
        max_retries: 1,
        ..Default::default()
    };
    let response = match ctx.client.request(Method::GET, detail_url, options).await {
        Ok(response) => response,
        Err(_) => return,
    };
    let data = match response.json::<Value>().await {
        Ok(data) => data,
        Err(_) => return,
    };
    let Some(detail) = data
        .get("items")
        .and_then(Value::as_array)
        .and_then(|items| items.first())
        .and_then(Value::as_object)
    else {
        return;
    };
    let mut parts: Vec<String> = Vec::new();
    for key in [
        "ExternalDescriptionStr",
        "ExternalResponsibilitiesStr",
        "ExternalQualificationsStr",
    ] {
        if let Some(value) = detail.get(key).and_then(Value::as_str) {
            if !value.trim().is_empty() {
                parts.push(strip_html(value));
            }
        }
    }
    if !parts.is_empty() {
        let joined = truncate_chars(&parts.join("\n\n"), 25_000);
        let should_replace = job
            .description
            .as_deref()
            .map(|existing| joined.len() > existing.len())
            .unwrap_or(true);
        if should_replace {
            job.description = Some(joined);
        }
    }
    if let Some(end) = detail.get("ExternalPostedEndDate").and_then(Value::as_str) {
        if let Some(object) = job.raw.as_mut().and_then(Value::as_object_mut) {
            object.insert(
                "ExternalPostedEndDate".to_string(),
                Value::String(end.to_string()),
            );
        }
    }
    if job.location.is_none() {
        if let Some(primary) = detail.get("PrimaryLocation").and_then(Value::as_str) {
            job.location = Some(primary.to_string());
        }
    }
}

async fn enrich_details(ctx: &CollectorContext, detail_url: &str, jobs: &mut [Job]) {
    for chunk in jobs.chunks_mut(DETAIL_CONCURRENCY) {
        let futures = chunk.iter_mut().map(|job| enrich_one(ctx, detail_url, job));
        join_all(futures).await;
    }
}

#[async_trait]
impl Collector for OracleCollector {
    fn ats(&self) -> AtsType {
        AtsType::Oracle
    }

    async fn fetch(&self, ctx: &CollectorContext) -> Result<Vec<Job>> {
        let raw_url = target_url(ctx);
        let (base, site) = normalize_oracle_target(&raw_url);
        if !(base.starts_with("http://") || base.starts_with("https://")) {
            return Err(AppError::collector(format!(
                "Oracle slug must be a full URL (https://...oraclecloud.com), got {:?}",
                base
            )));
        }
        let api = format!(
            "{}/hcmRestApi/resources/latest/recruitingCEJobRequisitions",
            base
        );
        let mut all_jobs: Vec<Job> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        let first = fetch_with_retry(ctx, &api, &base, &site, 0).await?;
        let (items, total) = unwrap_payload(&first);
        for item in &items {
            let job = parse_job(item, &base, &site, ctx);
            if let Some(id) = job.ats_id.clone().filter(|value| !value.is_empty()) {
                if seen.insert(id) {
                    all_jobs.push(job);
                }
            }
        }
        if let Some(total) = total {
            if total > items.len() as i64 {
                let page_size = (items.len() as i64).max(1);
                let mut offset = page_size;
                while offset < total {
                    let payload = fetch_with_retry(ctx, &api, &base, &site, offset).await?;
                    let (page_items, _) = unwrap_payload(&payload);
                    if page_items.is_empty() {
                        break;
                    }
                    for item in &page_items {
                        let job = parse_job(item, &base, &site, ctx);
                        if let Some(id) = job.ats_id.clone().filter(|value| !value.is_empty()) {
                            if seen.insert(id) {
                                all_jobs.push(job);
                            }
                        }
                    }
                    offset += page_size;
                }
            }
        }
        if ctx.include_descriptions && !all_jobs.is_empty() {
            let detail_url = format!(
                "{}/hcmRestApi/resources/latest/recruitingCEJobRequisitionDetails",
                base
            );
            enrich_details(ctx, &detail_url, &mut all_jobs).await;
        }
        Ok(all_jobs)
    }

    async fn get_description(&self, ctx: &CollectorContext, job: &Job) -> Result<Option<String>> {
        if let Some(description) = &job.description {
            if !description.is_empty() {
                return Ok(Some(description.clone()));
            }
        }
        let raw_url = target_url(ctx);
        let (base, _site) = normalize_oracle_target(&raw_url);
        if !(base.starts_with("http://") || base.starts_with("https://")) {
            return Ok(None);
        }
        let detail_url = format!(
            "{}/hcmRestApi/resources/latest/recruitingCEJobRequisitionDetails",
            base
        );
        let mut copy = job.clone();
        enrich_one(ctx, &detail_url, &mut copy).await;
        Ok(copy.description)
    }
}
