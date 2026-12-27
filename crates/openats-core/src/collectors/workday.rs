use std::collections::{HashSet, VecDeque};
use std::sync::OnceLock;

use async_trait::async_trait;
use chrono::{NaiveDate, Utc};
use futures_util::future::join_all;
use regex::Regex;
use reqwest::Method;
use serde_json::{Map, Value};

use crate::collectors::helpers::{html_unescape, truncate_chars, value_to_string};
use crate::collectors::{Collector, CollectorContext};
use crate::error::{AppError, Result};
use crate::http::{header_map, RequestOptions};
use crate::models::{AtsType, EmploymentType, Job};

const PAGE_LIMIT: usize = 20;
const QUERY_TOTAL_CAP: i64 = 2000;
const MAX_SUBDIVISION_DEPTH: usize = 8;
const MAX_CONCURRENCY: usize = 10;

const TIMETYPE_TO_EMPLOYMENT_TYPE: &[(&str, EmploymentType)] = &[
    ("full time", EmploymentType::FullTime),
    ("full_time", EmploymentType::FullTime),
    ("fulltime", EmploymentType::FullTime),
    ("part time", EmploymentType::PartTime),
    ("part_time", EmploymentType::PartTime),
    ("parttime", EmploymentType::PartTime),
    ("fixed term", EmploymentType::Contract),
    ("contract", EmploymentType::Contract),
    ("intern", EmploymentType::Intern),
    ("internship", EmploymentType::Intern),
    ("temporary", EmploymentType::Temporary),
];

const SUBDIVISION_FACETS: &[&str] = &[
    "jobFamilyGroup",
    "timeType",
    "locations",
    "workerSubType",
    "locationCountry",
    "Location_Country",
    "locationRegionStateProvince",
];

#[derive(Debug, Clone, Copy, Default)]
pub struct WorkdayCollector;

pub fn create() -> Box<dyn Collector> {
    Box::new(WorkdayCollector)
}

struct WorkdayTarget {
    slug: String,
    base: String,
    api: String,
    detail_prefix: String,
    display_company: String,
}

fn url_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"^https://(?P<company>[^.]+)\.(?P<instance>wd\d+)\.myworkdayjobs\.com/(?P<site>[^/?#]+)")
            .unwrap()
    })
}

fn rollup_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)^\s*\d+\s+Locations?\s*$").unwrap())
}

fn posted_on_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)^\s*posted\s+(?:(today)|(yesterday)|(\d{1,2})\s+days?\s+ago)\s*$").unwrap()
    })
}

fn listing_posted_day(label: Option<&str>) -> Option<String> {
    let captures = posted_on_re().captures(label?.trim())?;
    let back: i64 = if captures.get(1).is_some() {
        0
    } else if captures.get(2).is_some() {
        1
    } else {
        captures.get(3)?.as_str().parse().ok()?
    };
    let day = Utc::now().date_naive() - chrono::Duration::days(back);
    Some(format!("{}T00:00:00Z", day.format("%Y-%m-%d")))
}

fn posting_day(value: Option<&Value>) -> Option<String> {
    let raw = value?.as_str()?;
    if raw.len() != 10 {
        return None;
    }
    NaiveDate::parse_from_str(raw, "%Y-%m-%d")
        .ok()
        .map(|day| format!("{}T00:00:00Z", day.format("%Y-%m-%d")))
}

fn tag_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"<[^>]+>").unwrap())
}

fn whitespace_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\s+").unwrap())
}

fn target_url(ctx: &CollectorContext) -> String {
    ctx.company
        .url
        .as_deref()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or(&ctx.company.slug)
        .to_string()
}

fn parse_target(ctx: &CollectorContext) -> Result<WorkdayTarget> {
    let slug = target_url(ctx);
    let trimmed = slug.trim_end_matches('/');
    let captures = url_re().captures(trimmed).ok_or_else(|| {
        AppError::collector(format!(
            "Workday URL must look like https://{{co}}.wdN.myworkdayjobs.com/{{site}} — got {:?}",
            slug
        ))
    })?;
    let company = captures
        .name("company")
        .map(|m| m.as_str())
        .unwrap_or("")
        .to_string();
    let instance = captures
        .name("instance")
        .map(|m| m.as_str())
        .unwrap_or("")
        .to_string();
    let site = captures
        .name("site")
        .map(|m| m.as_str())
        .unwrap_or("")
        .to_string();
    let base = slug
        .split("/wday/")
        .next()
        .unwrap_or(&slug)
        .trim_end_matches('/')
        .to_string();
    let name = ctx.company.name.trim();
    let display_company = if name.is_empty() {
        company.clone()
    } else {
        name.to_string()
    };
    let api = format!(
        "https://{}.{}.myworkdayjobs.com/wday/cxs/{}/{}/jobs",
        company, instance, company, site
    );
    let detail_prefix = format!(
        "https://{}.{}.myworkdayjobs.com/wday/cxs/{}/{}",
        company, instance, company, site
    );
    Ok(WorkdayTarget {
        slug,
        base,
        api,
        detail_prefix,
        display_company,
    })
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

async fn request_postings(
    ctx: &CollectorContext,
    target: &WorkdayTarget,
    applied_facets: &Map<String, Value>,
    offset: i64,
) -> Result<Value> {
    let mut body = Map::new();
    body.insert(
        "appliedFacets".to_string(),
        Value::Object(applied_facets.clone()),
    );
    body.insert("limit".to_string(), Value::from(PAGE_LIMIT as i64));
    body.insert("offset".to_string(), Value::from(offset));
    body.insert("searchText".to_string(), Value::String(String::new()));
    let options = RequestOptions {
        headers: header_map(&[("Content-Type", "application/json")]),
        json: Some(Value::Object(body)),
        max_retries: 3,
        retry_base_delay: 1.5,
        retryable_statuses: vec![403, 429, 502, 503, 504],
        ..Default::default()
    };
    match ctx.client.request(Method::POST, &target.api, options).await {
        Ok(response) => Ok(response.json::<Value>().await?),
        Err(AppError::CompanyNotFound(_)) => Err(AppError::not_found(format!(
            "Workday site not found: {}",
            target.slug
        ))),
        Err(AppError::Status(code)) => Err(AppError::collector(format!(
            "Workday returned {} for {} (offset={})",
            code, target.slug, offset
        ))),
        Err(err) => Err(err),
    }
}

fn pick_subdivision_facet(
    facets: Option<&Value>,
    already_applied: &Map<String, Value>,
) -> Option<(String, Vec<(String, i64)>)> {
    let facets = facets?.as_array()?;
    let mut by_param: Vec<(String, Vec<(String, i64)>)> = Vec::new();
    for facet in facets {
        let Some(obj) = facet.as_object() else {
            continue;
        };
        let param = obj
            .get("facetParameter")
            .and_then(Value::as_str)
            .unwrap_or("");
        let values = match obj.get("values").and_then(Value::as_array) {
            Some(values) => values,
            None => continue,
        };
        if param.is_empty() || already_applied.contains_key(param) || values.len() < 2 {
            continue;
        }
        let mut items: Vec<(String, i64)> = Vec::new();
        for value in values {
            let Some(vobj) = value.as_object() else {
                continue;
            };
            let Some(id_value) = vobj.get("id") else {
                continue;
            };
            if !is_truthy(id_value) {
                continue;
            }
            let Some(id) = value_to_string(Some(id_value)) else {
                continue;
            };
            if id.is_empty() {
                continue;
            }
            let count = int_value(vobj.get("count"), 0);
            if count > 0 {
                items.push((id, count));
            }
        }
        if !items.is_empty() {
            if let Some(existing) = by_param.iter_mut().find(|entry| entry.0.as_str() == param) {
                existing.1 = items;
            } else {
                by_param.push((param.to_string(), items));
            }
        }
    }
    for &preferred in SUBDIVISION_FACETS {
        if let Some((_, values)) = by_param.iter().find(|entry| entry.0.as_str() == preferred) {
            return Some((preferred.to_string(), values.clone()));
        }
    }
    let mut best: Option<(String, Vec<(String, i64)>)> = None;
    for (param, values) in by_param {
        let replace = match &best {
            None => true,
            Some((_, current)) => values.len() > current.len(),
        };
        if replace {
            best = Some((param, values));
        }
    }
    best
}

async fn fetch_pages(
    ctx: &CollectorContext,
    target: &WorkdayTarget,
    applied_facets: &Map<String, Value>,
    total: i64,
) -> Vec<Value> {
    let offsets: Vec<i64> = (PAGE_LIMIT as i64..total).step_by(PAGE_LIMIT).collect();
    let mut out = Vec::new();
    for chunk in offsets.chunks(MAX_CONCURRENCY) {
        let futures = chunk.iter().map(|&offset| {
            let facets = applied_facets.clone();
            async move {
                match request_postings(ctx, target, &facets, offset).await {
                    Ok(payload) => payload
                        .get("jobPostings")
                        .and_then(Value::as_array)
                        .cloned()
                        .unwrap_or_default(),
                    Err(_) => Vec::new(),
                }
            }
        });
        let batches = join_all(futures).await;
        for batch in batches {
            out.extend(batch);
        }
    }
    out
}

async fn exhaust_query(
    ctx: &CollectorContext,
    target: &WorkdayTarget,
    base_facets: Map<String, Value>,
) -> Result<Vec<Value>> {
    let mut postings = Vec::new();
    let mut queue: VecDeque<(Map<String, Value>, usize)> = VecDeque::new();
    queue.push_back((base_facets, 0));
    while let Some((applied_facets, depth)) = queue.pop_front() {
        let first = request_postings(ctx, target, &applied_facets, 0).await?;
        let total = int_value(first.get("total"), 0);
        if let Some(items) = first.get("jobPostings").and_then(Value::as_array) {
            postings.extend(items.iter().cloned());
        }
        if total <= PAGE_LIMIT as i64 {
            continue;
        }
        let is_capped = total == QUERY_TOTAL_CAP;
        if !is_capped || depth >= MAX_SUBDIVISION_DEPTH {
            postings.extend(fetch_pages(ctx, target, &applied_facets, total).await);
            continue;
        }
        let facet = pick_subdivision_facet(first.get("facets"), &applied_facets);
        match facet {
            None => {
                postings.extend(fetch_pages(ctx, target, &applied_facets, total).await);
            }
            Some((param, values)) => {
                for (value_id, _count) in values {
                    let mut child = applied_facets.clone();
                    child.insert(param.clone(), Value::Array(vec![Value::String(value_id)]));
                    queue.push_back((child, depth + 1));
                }
            }
        }
    }
    Ok(postings)
}

fn map_employment_type(value: Option<&Value>) -> Option<String> {
    let raw = value?.as_str()?;
    let commitment = raw.trim();
    if commitment.is_empty() {
        return None;
    }
    let norm = commitment.to_lowercase().replace('-', " ");
    for &(needle, mapped) in TIMETYPE_TO_EMPLOYMENT_TYPE {
        if norm == needle {
            return Some(mapped.as_str().to_string());
        }
    }
    for &(needle, mapped) in TIMETYPE_TO_EMPLOYMENT_TYPE {
        if norm.contains(needle) {
            return Some(mapped.as_str().to_string());
        }
    }
    None
}

fn map_remote_type(value: Option<&Value>) -> Option<bool> {
    let raw = value?.as_str()?;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let norm = trimmed.to_lowercase();
    match norm.as_str() {
        "remote" | "fully remote" | "100% remote" | "work from home" | "telecommute"
        | "telework" => return Some(true),
        "on-site" | "onsite" | "in office" | "in-office" | "office" => return Some(false),
        _ => {}
    }
    if norm.contains("remote") && !norm.contains("hybrid") {
        return Some(true);
    }
    if !norm.contains("hybrid") && (norm.contains("site") || norm.contains("office")) {
        return Some(false);
    }
    None
}

fn parse_job(item: &Value, target: &WorkdayTarget) -> Job {
    let obj = item.as_object();
    let get = |key: &str| obj.and_then(|o| o.get(key));
    let external_path = get("externalPath")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let bullet_req = get("bulletFields")
        .and_then(Value::as_array)
        .and_then(|fields| fields.first())
        .and_then(|value| value_to_string(Some(value)))
        .filter(|value| !value.is_empty());
    let ats_id = bullet_req
        .clone()
        .or_else(|| {
            let last = external_path.rsplit('/').next().unwrap_or("");
            if last.is_empty() {
                None
            } else {
                Some(last.to_string())
            }
        })
        .unwrap_or_else(|| "unknown".to_string());
    let requisition_id = bullet_req;
    let employment_type = map_employment_type(get("timeType"));
    let is_remote = map_remote_type(get("remoteType"));
    let department = get("jobFamilyGroup")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    let title = get("title")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .unwrap_or("Untitled")
        .to_string();
    let url = if external_path.is_empty() {
        target.base.clone()
    } else {
        format!("{}{}", target.base, external_path)
    };
    let mut raw = Map::new();
    if let Some(bullet_fields) = get("bulletFields").filter(|value| is_truthy(*value)) {
        raw.insert("bullet_fields".to_string(), bullet_fields.clone());
    }
    for key in [
        "locations",
        "timeType",
        "jobFamilyGroup",
        "remoteType",
        "postedOn",
    ] {
        if let Some(value) = get(key).filter(|value| is_truthy(*value)) {
            raw.insert(key.to_string(), value.clone());
        }
    }
    if !external_path.is_empty() {
        raw.insert("externalPath".to_string(), Value::String(external_path));
    }
    let location = get("locationsText")
        .and_then(Value::as_str)
        .map(str::to_string);
    let locations: Vec<String> = get("locations")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| value_to_string(Some(item)))
                .filter(|value| !value.trim().is_empty())
                .collect()
        })
        .unwrap_or_default();
    let workplace_type = get("remoteType")
        .and_then(Value::as_str)
        .map(str::to_string);
    let mut job = Job::new(
        url,
        title,
        target.display_company.clone(),
        AtsType::Workday,
        Some(ats_id),
    );
    job.location = location;
    if !locations.is_empty() {
        job.locations = Some(locations);
    }
    job.workplace_type = workplace_type;
    job.is_remote = is_remote;
    job.employment_type = employment_type;
    job.department = department;
    job.requisition_id = requisition_id;
    job.posted_at = listing_posted_day(get("postedOn").and_then(Value::as_str));
    job.raw = if raw.is_empty() {
        None
    } else {
        Some(Value::Object(raw))
    };
    job
}

fn job_external_path(job: &Job) -> Option<String> {
    if let Some(raw) = &job.raw {
        if let Some(external) = raw.get("externalPath").and_then(Value::as_str) {
            if !external.is_empty() {
                return Some(external.to_string());
            }
        }
    }
    let index = job.url.find("/job/")?;
    Some(job.url[index..].to_string())
}

fn extract_description(job_posting_info: &Value) -> Option<String> {
    let obj = job_posting_info.as_object()?;
    for key in ["jobDescription", "externalJobDescription", "description"] {
        let Some(value) = obj.get(key).and_then(Value::as_str) else {
            continue;
        };
        if value.trim().is_empty() {
            continue;
        }
        let unescaped = html_unescape(value);
        let without_tags = tag_re().replace_all(&unescaped, " ");
        let unescaped_again = html_unescape(&without_tags);
        let collapsed = whitespace_re().replace_all(&unescaped_again, " ");
        let trimmed = collapsed.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
    None
}

fn push_location(locations: &mut Vec<String>, value: &str) {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return;
    }
    if !locations.iter().any(|existing| existing == trimmed) {
        locations.push(trimmed.to_string());
    }
}

fn format_locations(primary: Option<&Value>, additional: Option<&Value>) -> Option<String> {
    let mut locations: Vec<String> = Vec::new();
    if let Some(value) = primary.and_then(Value::as_str) {
        push_location(&mut locations, value);
    }
    if let Some(values) = additional.and_then(Value::as_array) {
        for value in values {
            if let Some(value) = value.as_str() {
                push_location(&mut locations, value);
            }
        }
    }
    if locations.is_empty() {
        None
    } else {
        Some(locations.join(" | "))
    }
}

async fn enrich_one(ctx: &CollectorContext, detail_prefix: &str, job: &mut Job) {
    let Some(external_path) = job_external_path(job) else {
        return;
    };
    let url = format!("{}{}", detail_prefix, external_path);
    let options = RequestOptions {
        headers: header_map(&[
            ("Accept", "application/json"),
            ("User-Agent", "Mozilla/5.0"),
        ]),
        max_retries: 1,
        ..Default::default()
    };
    let response = match ctx.client.request(Method::GET, &url, options).await {
        Ok(response) => response,
        Err(_) => return,
    };
    let payload = match response.json::<Value>().await {
        Ok(payload) => payload,
        Err(_) => return,
    };
    let jpi = payload
        .get("jobPostingInfo")
        .cloned()
        .unwrap_or(Value::Null);
    if let Some(description) = extract_description(&jpi) {
        let empty = job
            .description
            .as_deref()
            .map(|value| value.is_empty())
            .unwrap_or(true);
        if !description.is_empty() && empty {
            job.description = Some(truncate_chars(&description, 25_000));
        }
    }
    let primary = jpi.get("location");
    let additional = jpi.get("additionalLocations");
    let has_additional = additional
        .and_then(Value::as_array)
        .map(|items| !items.is_empty())
        .unwrap_or(false);
    if let Some(resolved) = format_locations(primary, additional) {
        let should_replace = job
            .location
            .as_deref()
            .map(|location| location.trim().is_empty() || rollup_re().is_match(location))
            .unwrap_or(true)
            || has_additional;
        if should_replace {
            job.location = Some(resolved);
        }
    }
    if let Some(additional) = jpi.get("additionalLocations").and_then(Value::as_array) {
        let resolved: Vec<String> = additional
            .iter()
            .filter_map(|value| value.as_str())
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
            .collect();
        if !resolved.is_empty() {
            job.locations = Some(resolved);
        }
    }
    if let Some(remote_type) = jpi.get("remoteType").and_then(Value::as_str) {
        job.workplace_type = Some(remote_type.to_string());
    }
    if let Some(start_date) = jpi.get("startDate") {
        if let Some(posted) = posting_day(Some(start_date)) {
            job.posted_at = Some(posted);
        }
    }
    if let Some(end_date) = jpi.get("endDate") {
        if let Some(deadline) = posting_day(Some(end_date)) {
            job.application_deadline = Some(deadline);
        }
    }
    if let (Some(raw), Some(end_date)) = (job.raw.as_mut(), jpi.get("endDate")) {
        if !end_date.is_null() {
            if let Some(object) = raw.as_object_mut() {
                object.insert("endDate".to_string(), end_date.clone());
            }
        }
    }
}

async fn enrich_details(ctx: &CollectorContext, detail_prefix: &str, jobs: &mut [Job]) {
    for chunk in jobs.chunks_mut(MAX_CONCURRENCY) {
        let futures = chunk
            .iter_mut()
            .map(|job| enrich_one(ctx, detail_prefix, job));
        join_all(futures).await;
    }
}

#[async_trait]
impl Collector for WorkdayCollector {
    fn ats(&self) -> AtsType {
        AtsType::Workday
    }

    async fn fetch(&self, ctx: &CollectorContext) -> Result<Vec<Job>> {
        let target = parse_target(ctx)?;
        let postings = exhaust_query(ctx, &target, Map::new()).await?;
        let mut seen: HashSet<String> = HashSet::new();
        let mut all_jobs: Vec<Job> = Vec::new();
        for posting in &postings {
            let job = parse_job(posting, &target);
            let key = job
                .ats_id
                .clone()
                .filter(|value| !value.is_empty())
                .unwrap_or_else(|| job.url.clone());
            if seen.insert(key) {
                all_jobs.push(job);
            }
        }
        if ctx.include_descriptions {
            enrich_details(ctx, &target.detail_prefix, &mut all_jobs).await;
        }
        Ok(all_jobs)
    }

    async fn get_description(&self, ctx: &CollectorContext, job: &Job) -> Result<Option<String>> {
        if let Some(description) = &job.description {
            if !description.is_empty() {
                return Ok(Some(description.clone()));
            }
        }
        let target = match parse_target(ctx) {
            Ok(target) => target,
            Err(_) => return Ok(None),
        };
        let mut copy = job.clone();
        enrich_one(ctx, &target.detail_prefix, &mut copy).await;
        Ok(copy.description)
    }
}
