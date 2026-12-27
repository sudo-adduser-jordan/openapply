use std::sync::OnceLock;

use async_trait::async_trait;
use futures_util::stream::{self, StreamExt};
use regex::Regex;
use reqwest::Method;
use serde_json::{Map, Value};

use crate::collectors::helpers::{
    html_unescape, normalize_whitespace, parse_iso_datetime, truncate_chars, value_to_string,
};
use crate::collectors::{Collector, CollectorContext};
use crate::error::{AppError, Result};
use crate::http::{header_map, RequestOptions};
use crate::models::{AtsType, EmploymentType, Job, SalaryPeriod};

const BASE_URL: &str = "https://join.com";
const GRAPHQL_URL: &str = "https://join.com/candidate-api/graphql";
const JOBS_QUERY: &str = r#"query PublicJobsList($input: PublicJobsQueryInput!) {
  publicJobs(input: $input) {
    items {
      id
      idParam
      title
      createdAt
      workplaceType
      remoteType
      city { cityName countryName }
      category { name }
      employmentType { name }
    }
    pageInfo { pageCount rowCount }
  }
}"#;
const DETAIL_CONCURRENCY: usize = 8;

#[derive(Debug, Clone, Copy)]
pub struct JoinComCollector;

#[async_trait]
impl Collector for JoinComCollector {
    fn ats(&self) -> AtsType {
        AtsType::JoinCom
    }

    async fn fetch(&self, ctx: &CollectorContext) -> Result<Vec<Job>> {
        let company_id = resolve_company_id(ctx).await?;
        let company_id: i64 = company_id.parse().map_err(|_| {
            AppError::collector(format!(
                "join.com company id is not numeric for {}",
                ctx.company.slug
            ))
        })?;
        let mut by_id: std::collections::BTreeMap<String, Job> = std::collections::BTreeMap::new();
        let mut page: i64 = 1;
        loop {
            let body = serde_json::json!({
                "query": JOBS_QUERY,
                "variables": {
                    "input": {
                        "companyId": company_id,
                        "paginationPage": {"page": page, "pageSize": 100},
                        "sort": [
                            {"name": "title", "direction": "ASC"},
                            {"name": "id", "direction": "ASC"}
                        ]
                    }
                }
            });
            let response = ctx
                .client
                .post_json_with_headers(
                    GRAPHQL_URL,
                    body,
                    header_map(&[("content-language", "en-us")]),
                )
                .await
                .map_err(|err| {
                    AppError::collector(format!(
                        "join.com publicJobs fetch failed for {}: {err}",
                        ctx.company.slug
                    ))
                })?;
            let payload: Value = response.json().await.map_err(|err| {
                AppError::collector(format!(
                    "join.com publicJobs returned non-JSON for {}: {err}",
                    ctx.company.slug
                ))
            })?;
            if payload.get("errors").is_some_and(|e| !e.is_null()) {
                return Err(AppError::collector(format!(
                    "join.com publicJobs returned errors for {}: {}",
                    ctx.company.slug,
                    payload.get("errors").cloned().unwrap_or(Value::Null)
                )));
            }
            let listing = payload
                .get("data")
                .and_then(Value::as_object)
                .and_then(|data| data.get("publicJobs"))
                .and_then(Value::as_object)
                .ok_or_else(|| {
                    AppError::collector(format!(
                        "join.com publicJobs is unreadable for {}",
                        ctx.company.slug
                    ))
                })?;
            let items = listing
                .get("items")
                .and_then(Value::as_array)
                .ok_or_else(|| {
                    AppError::collector(format!(
                        "join.com publicJobs items are unreadable for {}",
                        ctx.company.slug
                    ))
                })?;
            let raw_len = items.len();
            let mut added = 0usize;
            for item in items {
                let Some(object) = item.as_object() else {
                    continue;
                };
                let job = parse_job(object, &ctx.company.slug)?;
                if let Some(id) = job.ats_id.clone() {
                    by_id.entry(id).or_insert(job);
                    added += 1;
                }
            }
            let page_info = listing.get("pageInfo").and_then(Value::as_object);
            let page_count = page_info
                .and_then(|info| info.get("pageCount"))
                .and_then(|v| v.as_i64())
                .unwrap_or(page);
            let row_count = page_info
                .and_then(|info| info.get("rowCount"))
                .and_then(|v| v.as_i64())
                .unwrap_or(0);
            if page >= page_count {
                if row_count > 0 && by_id.is_empty() {
                    return Err(AppError::collector(format!(
                        "join.com publicJobs for {} reported {row_count} jobs but returned none",
                        ctx.company.slug
                    )));
                }
                break;
            }
            if raw_len == 0 {
                return Err(AppError::collector(format!(
                    "join.com publicJobs for {} returned an empty page {page} of {page_count}",
                    ctx.company.slug
                )));
            }
            let _ = added;
            page += 1;
        }
        let mut all_jobs: Vec<Job> = by_id.into_values().collect();
        if ctx.include_descriptions && !all_jobs.is_empty() {
            enrich_with_details(ctx, &mut all_jobs).await;
        }
        Ok(all_jobs)
    }

    async fn get_description(&self, ctx: &CollectorContext, job: &Job) -> Result<Option<String>> {
        if job
            .description
            .as_deref()
            .is_some_and(|description| !description.is_empty())
        {
            return Ok(job.description.clone());
        }
        let mut copy = job.clone();
        if let Some(html) = fetch_detail_html(&ctx.client, &job.url).await {
            apply_jsonld_to_job(&mut copy, &html);
        }
        Ok(copy.description)
    }
}

pub fn create() -> Box<dyn Collector> {
    Box::new(JoinComCollector)
}

fn company_domain_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r#""company"\s*:\s*\{\s*"id"\s*:\s*"?(\d+)"?\s*,\s*"name"\s*:\s*"[^"]*"\s*,\s*"domain"\s*:\s*"([^"]+)""#,
        )
        .unwrap()
    })
}

fn company_fallback_regexes() -> &'static [Regex] {
    static RE: OnceLock<Vec<Regex>> = OnceLock::new();
    RE.get_or_init(|| {
        vec![
            Regex::new(r#""company"\s*:\s*\{\s*"id"\s*:\s*"?(\d+)"?"#).unwrap(),
            Regex::new(r#""companyId"\s*:\s*"?(\d+)"?"#).unwrap(),
        ]
    })
}

fn json_ld_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"(?is)<script[^>]+type=["']application/ld\+json["'][^>]*>(.*?)</script>"#)
            .unwrap()
    })
}

fn tag_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"<[^>]+>").unwrap())
}

async fn resolve_company_id(ctx: &CollectorContext) -> Result<String> {
    let slug = ctx.company.slug.clone();
    let url = format!("{BASE_URL}/companies/{slug}");
    let response = ctx
        .client
        .request(
            Method::GET,
            &url,
            RequestOptions {
                max_retries: 3,
                ..Default::default()
            },
        )
        .await
        .map_err(|err| match err {
            AppError::CompanyNotFound(_) => {
                AppError::not_found(format!("join.com company not found: {slug}"))
            }
            other => AppError::collector(format!(
                "join.com company resolve failed for {slug}: {other}"
            )),
        })?;
    let body = response.text().await.map_err(|err| {
        AppError::collector(format!("join.com company resolve failed for {slug}: {err}"))
    })?;

    if let Some(caps) = company_domain_regex().captures(&body) {
        let resolved_id = caps[1].to_string();
        let resolved_domain = caps[2].to_lowercase();
        if resolved_domain != slug.to_lowercase() {
            return Err(AppError::not_found(format!(
                "join.com slug {slug:?} resolved to a different tenant (domain={resolved_domain:?}, id={resolved_id}) - likely a placeholder/cached page"
            )));
        }
        return Ok(resolved_id);
    }
    for pattern in company_fallback_regexes() {
        if let Some(caps) = pattern.captures(&body) {
            return Ok(caps[1].to_string());
        }
    }
    Err(AppError::collector(format!(
        "join.com page for {slug} did not expose a company id"
    )))
}

fn python_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().map(|v| v != 0.0).unwrap_or(false),
        Value::String(s) => !s.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(map) => !map.is_empty(),
    }
}

fn scalar_string(value: &Value) -> Option<String> {
    match value {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(if *b {
            "True".to_string()
        } else {
            "False".to_string()
        }),
        _ => None,
    }
}

fn first_truthy_string(object: &Map<String, Value>, keys: &[&str]) -> Option<String> {
    for key in keys {
        if let Some(value) = object.get(*key) {
            if python_truthy(value) {
                if let Some(string) = scalar_string(value) {
                    return Some(string);
                }
            }
        }
    }
    None
}

fn first_truthy_value<'a>(object: &'a Map<String, Value>, keys: &[&str]) -> Option<&'a Value> {
    for key in keys {
        if let Some(value) = object.get(*key) {
            if python_truthy(value) {
                return Some(value);
            }
        }
    }
    None
}

fn parse_job(item: &Map<String, Value>, company_slug: &str) -> Result<Job> {
    let mut raw = Map::new();
    for key in [
        "department",
        "category",
        "industry",
        "skills",
        "language",
        "employmentType",
        "remoteWork",
        "workplaceType",
        "remoteType",
    ] {
        if let Some(value) = item.get(key) {
            if python_truthy(value) {
                raw.insert(key.to_string(), value.clone());
            }
        }
    }

    let location = flatten_location(item.get("location"), item.get("city"));
    let department = name_or_none(item.get("department"));
    let employment_type_raw = name_or_none(item.get("employmentType"));
    let employment_type = employment_type_raw.as_deref().and_then(map_employment_type);
    let is_remote = match item
        .get("workplaceType")
        .and_then(Value::as_str)
        .map(str::trim)
        .map(str::to_uppercase)
        .as_deref()
    {
        Some("REMOTE") => Some(true),
        Some("ONSITE") => Some(false),
        _ => None,
    };

    let id_value = item
        .get("id")
        .ok_or_else(|| AppError::collector("join.com job missing id"))?;
    let ats_id = scalar_string(id_value)
        .ok_or_else(|| AppError::collector("join.com job id is not a scalar"))?;
    let slug_param = first_truthy_string(item, &["idParam"]).unwrap_or_else(|| ats_id.clone());
    let url = first_truthy_string(item, &["url"])
        .unwrap_or_else(|| format!("{BASE_URL}/companies/{company_slug}/jobs/{slug_param}"));
    let title = item
        .get("title")
        .and_then(Value::as_str)
        .ok_or_else(|| AppError::collector("join.com job missing title"))?
        .trim()
        .to_string();
    let language = item
        .get("language")
        .and_then(|value| value_to_string(Some(value)));
    let posted_at = first_truthy_value(item, &["publishedAt", "createdAt"])
        .and_then(Value::as_str)
        .and_then(|value| parse_iso_datetime(Some(value)));

    let mut job = Job::new(
        url,
        title,
        company_slug.to_string(),
        AtsType::JoinCom,
        Some(ats_id),
    );
    job.location = location;
    job.language = language;
    job.department = department;
    job.posted_at = posted_at;
    job.employment_type = employment_type.map(str::to_string);
    job.is_remote = is_remote;
    job.raw = if raw.is_empty() {
        None
    } else {
        Some(Value::Object(raw))
    };
    Ok(job)
}

fn value_string_or(map: &Map<String, Value>, keys: &[&str]) -> String {
    for key in keys {
        if let Some(Value::String(value)) = map.get(*key) {
            if !value.is_empty() {
                return value.trim().to_string();
            }
        }
    }
    String::new()
}

fn flatten_location(location: Option<&Value>, city: Option<&Value>) -> Option<String> {
    for value in [location, city].into_iter().flatten() {
        if !python_truthy(value) {
            continue;
        }
        match value {
            Value::String(raw) => {
                let stripped = raw.trim();
                if !stripped.is_empty() {
                    return Some(stripped.to_string());
                }
            }
            Value::Object(map) => {
                let city_name = value_string_or(map, &["cityName", "city"]);
                let country_name = value_string_or(map, &["countryName", "country"]);
                let parts: Vec<&str> = [city_name.as_str(), country_name.as_str()]
                    .into_iter()
                    .filter(|part| !part.is_empty())
                    .collect();
                if !parts.is_empty() {
                    return Some(parts.join(", "));
                }
            }
            _ => {}
        }
    }
    None
}

fn name_or_none(value: Option<&Value>) -> Option<String> {
    match value? {
        Value::String(raw) => {
            let stripped = raw.trim();
            if stripped.is_empty() {
                None
            } else {
                Some(stripped.to_string())
            }
        }
        Value::Object(map) => map.get("name").and_then(Value::as_str).and_then(|name| {
            let stripped = name.trim();
            if stripped.is_empty() {
                None
            } else {
                Some(stripped.to_string())
            }
        }),
        _ => None,
    }
}

async fn fetch_detail_html(client: &crate::http::HttpClient, url: &str) -> Option<String> {
    let response = client
        .request(
            Method::GET,
            url,
            RequestOptions {
                headers: header_map(&[("User-Agent", "Mozilla/5.0")]),
                max_retries: 1,
                retryable_statuses: Vec::new(),
                allow_not_found: true,
                ..Default::default()
            },
        )
        .await
        .ok()?;
    if response.status().as_u16() != 200 {
        return None;
    }
    response.text().await.ok()
}

async fn enrich_with_details(ctx: &CollectorContext, jobs: &mut Vec<Job>) {
    let urls: Vec<String> = jobs.iter().map(|job| job.url.clone()).collect();
    let client = ctx.client.clone();
    let results: Vec<(usize, Option<String>)> = stream::iter(urls.into_iter().enumerate())
        .map(|(index, url)| {
            let client = client.clone();
            async move {
                let html = fetch_detail_html(&client, &url).await;
                (index, html)
            }
        })
        .buffer_unordered(DETAIL_CONCURRENCY)
        .collect()
        .await;
    for (index, html) in results {
        if let Some(html) = html {
            apply_jsonld_to_job(&mut jobs[index], &html);
        }
    }
}

fn find_job_posting(html_text: &str) -> Option<Value> {
    for caps in json_ld_regex().captures_iter(html_text) {
        let body = caps.get(1).map(|m| m.as_str().trim()).unwrap_or("");
        let Ok(data) = serde_json::from_str::<Value>(body) else {
            continue;
        };
        match data {
            Value::Object(map) => {
                if matches!(
                    map.get("@type"),
                    Some(Value::String(kind)) if kind.as_str() == "JobPosting"
                ) {
                    return Some(Value::Object(map));
                }
            }
            Value::Array(items) => {
                for item in items {
                    if let Value::Object(map) = item {
                        if matches!(
                            map.get("@type"),
                            Some(Value::String(kind)) if kind.as_str() == "JobPosting"
                        ) {
                            return Some(Value::Object(map));
                        }
                    }
                }
            }
            _ => {}
        }
    }
    None
}

fn strip_double_encoded(text: &str) -> String {
    let decoded = html_unescape(text);
    let decoded = tag_regex().replace_all(&decoded, " ");
    let decoded = html_unescape(&decoded);
    normalize_whitespace(&decoded)
}

fn map_employment_type(norm: &str) -> Option<&'static str> {
    let mapped = match norm {
        "FULL_TIME" => EmploymentType::FullTime,
        "PART_TIME" => EmploymentType::PartTime,
        "CONTRACT" | "CONTRACTOR" => EmploymentType::Contract,
        "TEMPORARY" => EmploymentType::Temporary,
        "INTERN" | "INTERNSHIP" => EmploymentType::Intern,
        _ => return None,
    };
    Some(mapped.as_str())
}

fn apply_jsonld_to_job(job: &mut Job, html_text: &str) {
    let Some(posting) = find_job_posting(html_text) else {
        return;
    };
    let Some(map) = posting.as_object() else {
        return;
    };

    if job
        .description
        .as_deref()
        .map(|s| s.is_empty())
        .unwrap_or(true)
    {
        if let Some(Value::String(description)) = map.get("description") {
            if !description.trim().is_empty() {
                let stripped = strip_double_encoded(description);
                let truncated = truncate_chars(&stripped, 25_000);
                job.description = if truncated.is_empty() {
                    None
                } else {
                    Some(truncated)
                };
            }
        }
    }

    if job
        .employment_type
        .as_deref()
        .map(|s| s.is_empty())
        .unwrap_or(true)
    {
        if let Some(Value::String(emp)) = map.get("employmentType") {
            let norm = emp
                .trim()
                .to_uppercase()
                .replace('-', "_")
                .replace(' ', "_");
            if let Some(mapped) = map_employment_type(&norm) {
                job.employment_type = Some(mapped.to_string());
            }
        }
    }

    if matches!(
        map.get("jobLocationType"),
        Some(Value::String(value)) if value.as_str() == "TELECOMMUTE"
    ) && job.is_remote.is_none()
    {
        job.is_remote = Some(true);
    }

    if let Some(salary) = salary_from_jsonld(map.get("baseSalary")) {
        if let Some(value) = salary.min {
            if job.salary_min.is_none() {
                job.salary_min = Some(value);
            }
        }
        if let Some(value) = salary.max {
            if job.salary_max.is_none() {
                job.salary_max = Some(value);
            }
        }
        if let Some(currency) = salary.currency {
            if !currency.is_empty() && job.salary_currency.is_none() {
                job.salary_currency = Some(currency);
            }
        }
        if let Some(period) = salary.period {
            if job.salary_period.is_none() {
                job.salary_period = Some(period);
            }
        }
        if let Some(summary) = salary.summary {
            if job.salary_summary.is_none() {
                job.salary_summary = Some(summary);
            }
        }
    }
}

struct SalaryData {
    min: Option<f64>,
    max: Option<f64>,
    currency: Option<String>,
    period: Option<String>,
    summary: Option<String>,
}

fn amount_value(value: Option<&Value>) -> Option<f64> {
    match value? {
        Value::Number(number) => number.as_f64(),
        _ => None,
    }
}

fn format_whole(value: f64) -> String {
    let raw = format!("{:.0}", value);
    let (sign, digits) = match raw.strip_prefix('-') {
        Some(rest) => ("-", rest),
        None => ("", raw.as_str()),
    };
    let chars: Vec<char> = digits.chars().collect();
    let mut out = String::new();
    for (index, ch) in chars.iter().enumerate() {
        if index > 0 && (chars.len() - index) % 3 == 0 {
            out.push(',');
        }
        out.push(*ch);
    }
    format!("{sign}{out}")
}

fn map_salary_period(unit: &str) -> Option<String> {
    let period = match unit.trim().to_uppercase().as_str() {
        "HOUR" => SalaryPeriod::Hour,
        "DAY" => SalaryPeriod::Day,
        "WEEK" => SalaryPeriod::Week,
        "MONTH" => SalaryPeriod::Month,
        "YEAR" => SalaryPeriod::Year,
        _ => return None,
    };
    Some(period.as_str().to_string())
}

fn salary_from_jsonld(value: Option<&Value>) -> Option<SalaryData> {
    let map = value?.as_object()?;
    let currency = match map.get("currency") {
        Some(Value::String(raw)) => {
            let trimmed = raw.trim().to_uppercase();
            if trimmed.chars().count() > 6 || trimmed.is_empty() {
                None
            } else {
                Some(trimmed)
            }
        }
        _ => None,
    };

    let inner = map.get("value");
    let mut min: Option<f64> = None;
    let mut max: Option<f64> = None;
    let mut period: Option<String> = None;
    if let Some(inner_map) = inner.and_then(Value::as_object) {
        if let Some(Value::String(unit)) = inner_map.get("unitText") {
            period = map_salary_period(unit);
        }
        min = amount_value(inner_map.get("minValue"));
        max = amount_value(inner_map.get("maxValue"));
        if min.is_none() {
            min = amount_value(inner_map.get("value"));
        }
    } else if inner.is_some() {
        min = amount_value(inner);
    }

    if max.is_none() && min.is_some() {
        max = min;
    }
    if min.is_none() && currency.is_none() {
        return None;
    }

    let summary = if min.is_some() || max.is_some() {
        let min_value = min.unwrap_or(0.0);
        let max_value = max.unwrap_or(0.0);
        let base = if min == max && min.is_some() {
            match &currency {
                Some(code) => format!("{code} {}", format_whole(min_value)),
                None => format_whole(min_value),
            }
        } else {
            match &currency {
                Some(code) => format!(
                    "{code} {}\u{2013}{}",
                    format_whole(min_value),
                    format_whole(max_value)
                ),
                None => format!(
                    "{}\u{2013}{}",
                    format_whole(min_value),
                    format_whole(max_value)
                ),
            }
        };
        Some(match &period {
            Some(period) => format!("{base} / {}", period.to_lowercase()),
            None => base,
        })
    } else {
        None
    };

    Some(SalaryData {
        min,
        max,
        currency,
        period,
        summary,
    })
}
