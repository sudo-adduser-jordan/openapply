use std::collections::HashSet;
use std::future::Future;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, SecondsFormat, Utc};
use futures_util::future::{join_all, BoxFuture};
use regex::Regex;
use serde_json::{json, Map, Value};
use tokio::sync::Semaphore;

use crate::collectors::helpers::{html_unescape, truncate_chars};
use crate::collectors::{Collector, CollectorContext};
use crate::error::{AppError, Result};
use crate::models::{AtsType, Job};

const API_URL: &str = "https://europa.eu/eures/api/jv-searchengine/public/jv-search/search";
const DETAIL_API_URL_PREFIX: &str = "https://europa.eu/eures/api/jv-searchengine/public/jv/id/";
const PAGE_SIZE: i64 = 50;
const PAGE_LIMIT: i64 = 200;
const PAGINATION_CAP: i64 = PAGE_SIZE * PAGE_LIMIT;
const MAX_CONCURRENCY: usize = 6;
const MAX_RETRIES: u32 = 3;
const RETRY_BASE_DELAY: f64 = 1.5;
const MAX_SUBDIVISION_DEPTH: usize = 8;

const COUNTRIES: &[&str] = &[
    "at", "be", "bg", "ch", "cy", "cz", "de", "dk", "ee", "el", "es", "fi", "fr", "hr", "hu", "ie",
    "is", "it", "li", "lt", "lu", "lv", "mt", "nl", "no", "pl", "pt", "ro", "se", "si", "sk",
];

const NACE_SECTORS: &str = "abcdefghijklmnopqrstu";

const SCHEDULES: &[&str] = &["fulltime", "parttime", "flextime", "NS"];

const OFFERING_CODE_TO_EMPLOYMENT_TYPE: &[(&str, &str)] = &[
    ("directhire", "FULL_TIME"),
    ("permanent", "FULL_TIME"),
    ("regular", "FULL_TIME"),
    ("fulltime", "FULL_TIME"),
    ("parttime", "PART_TIME"),
    ("contract", "CONTRACT"),
    ("contracttohire", "CONTRACT"),
    ("selfemployed", "CONTRACT"),
    ("freelance", "CONTRACT"),
    ("temporary", "TEMPORARY"),
    ("temporarytohire", "TEMPORARY"),
    ("seasonal", "TEMPORARY"),
    ("oncall", "TEMPORARY"),
    ("casual", "TEMPORARY"),
    ("apprenticeship", "INTERN"),
    ("internship", "INTERN"),
    ("trainee", "INTERN"),
    ("traineeship", "INTERN"),
];

#[derive(Default)]
struct FetchState {
    seen: HashSet<String>,
    jobs: Vec<Job>,
}

struct RunCtx<'a> {
    ctx: &'a CollectorContext,
    client: &'a reqwest::Client,
    sem: &'a Semaphore,
    state: &'a Mutex<FetchState>,
}

#[derive(Clone, Copy)]
struct UsedDims {
    region: bool,
    sector: bool,
    schedule: bool,
}

impl UsedDims {
    fn new() -> Self {
        Self {
            region: false,
            sector: false,
            schedule: false,
        }
    }
}

pub struct EuresCollector;

pub fn create() -> Box<dyn Collector> {
    Box::new(EuresCollector)
}

#[async_trait]
impl Collector for EuresCollector {
    fn ats(&self) -> AtsType {
        AtsType::Eures
    }

    async fn fetch(&self, ctx: &CollectorContext) -> Result<Vec<Job>> {
        let client = ctx.client.inner();
        let sem = Semaphore::new(MAX_CONCURRENCY);
        let state = Mutex::new(FetchState::default());
        let run = RunCtx {
            ctx,
            client,
            sem: &sem,
            state: &state,
        };

        let futures = COUNTRIES.iter().map(|country| {
            let mut base = Map::new();
            base.insert("locationCodes".to_string(), json!([country]));
            self.exhaust_query(&run, base, 0, UsedDims::new())
        });
        gather_tolerant(futures, "country").await;

        let mut guard = state.lock().unwrap();
        Ok(std::mem::take(&mut guard.jobs))
    }

    async fn get_description(&self, ctx: &CollectorContext, job: &Job) -> Result<Option<String>> {
        if let Some(description) = &job.description {
            if !description.is_empty() {
                if let Some(cleaned) = clean_description_text(description) {
                    return Ok(Some(cleaned));
                }
            }
        }
        let Some(ats_id) = job.ats_id.as_deref() else {
            return Ok(job_summary_description(job));
        };
        if ats_id.is_empty() {
            return Ok(job_summary_description(job));
        }
        let url = format!("{DETAIL_API_URL_PREFIX}{ats_id}?requestLang=en&preferredLang=en");
        let response = match ctx
            .client
            .inner()
            .get(&url)
            .timeout(ctx.timeout)
            .header("Accept", "application/json")
            .header("User-Agent", "Mozilla/5.0")
            .send()
            .await
        {
            Ok(response) => response,
            Err(_) => return Ok(job_summary_description(job)),
        };
        if response.status().as_u16() != 200 {
            return Ok(job_summary_description(job));
        }
        let payload: Value = match response.json().await {
            Ok(payload) => payload,
            Err(_) => return Ok(job_summary_description(job)),
        };
        if let Some(description) = extract_detail_description(&payload) {
            return Ok(Some(description));
        }
        Ok(job_summary_description(job))
    }
}

impl EuresCollector {
    fn exhaust_query<'a>(
        &'a self,
        run: &'a RunCtx<'a>,
        base: Map<String, Value>,
        depth: usize,
        used_dims: UsedDims,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            let first = self.search(run, &base, 1).await?;
            let total = json_int(first.get("numberRecords"));
            if total == 0 {
                return Ok(());
            }
            absorb(run.state, first.get("jvs"));
            if total <= PAGINATION_CAP {
                return self.fan_out_pages(run, &base, total).await;
            }
            if depth >= MAX_SUBDIVISION_DEPTH {
                return self.fan_out_pages(run, &base, PAGINATION_CAP).await;
            }

            let location_codes = base.get("locationCodes");
            if !used_dims.region && location_codes.map(is_truthy).unwrap_or(false) {
                let facets = first.get("facets");
                let selected: Vec<String> = location_codes
                    .and_then(Value::as_array)
                    .map(|values| {
                        values
                            .iter()
                            .filter_map(|value| value.as_str().map(String::from))
                            .collect()
                    })
                    .unwrap_or_default();
                let children = region_children_for(facets, &selected);
                if !children.is_empty() {
                    let futures = children.into_iter().map(move |code| {
                        let mut child_base = base.clone();
                        child_base.insert("locationCodes".to_string(), json!([code]));
                        let child_dims = UsedDims {
                            region: true,
                            ..used_dims
                        };
                        self.exhaust_query(run, child_base, depth + 1, child_dims)
                    });
                    gather_tolerant(futures, "region").await;
                    return Ok(());
                }
            }

            if !used_dims.sector {
                let facet = first.get("facets").and_then(|value| value.get("NACE_CODE"));
                let mut sectors: Vec<String> = facet
                    .and_then(|value| value.get("facetEntriesList"))
                    .and_then(Value::as_array)
                    .map(|entries| {
                        entries
                            .iter()
                            .filter(|entry| json_int(entry.get("count")) > 0)
                            .filter_map(|entry| {
                                entry.get("code").and_then(Value::as_str).map(String::from)
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                if sectors.is_empty() {
                    sectors = NACE_SECTORS.chars().map(|code| code.to_string()).collect();
                }
                let futures = sectors.into_iter().map(move |code| {
                    let mut child_base = base.clone();
                    child_base.insert("sectorCodes".to_string(), json!([code]));
                    let child_dims = UsedDims {
                        sector: true,
                        ..used_dims
                    };
                    self.exhaust_query(run, child_base, depth + 1, child_dims)
                });
                gather_tolerant(futures, "sector").await;
                return Ok(());
            }

            if !used_dims.schedule {
                let futures = SCHEDULES.iter().map(move |code| {
                    let mut child_base = base.clone();
                    child_base.insert("positionScheduleCodes".to_string(), json!([code]));
                    let child_dims = UsedDims {
                        schedule: true,
                        ..used_dims
                    };
                    self.exhaust_query(run, child_base, depth + 1, child_dims)
                });
                gather_tolerant(futures, "schedule").await;
                return Ok(());
            }

            self.fan_out_pages(run, &base, PAGINATION_CAP).await
        })
    }

    async fn fan_out_pages(
        &self,
        run: &RunCtx<'_>,
        base: &Map<String, Value>,
        total: i64,
    ) -> Result<()> {
        let page_count = ((total + PAGE_SIZE - 1) / PAGE_SIZE).min(PAGE_LIMIT);
        if page_count <= 1 {
            return Ok(());
        }
        let futures = (2..=page_count).map(|page| self.fetch_page_and_absorb(run, base, page));
        gather_tolerant(futures, "page").await;
        Ok(())
    }

    async fn fetch_page_and_absorb(
        &self,
        run: &RunCtx<'_>,
        base: &Map<String, Value>,
        page: i64,
    ) -> Result<()> {
        let payload = self.search(run, base, page).await?;
        absorb(run.state, payload.get("jvs"));
        Ok(())
    }

    async fn search(
        &self,
        run: &RunCtx<'_>,
        base: &Map<String, Value>,
        page: i64,
    ) -> Result<Value> {
        let mut body = empty_search_body(page);
        for (key, value) in base {
            body.insert(key.clone(), value.clone());
        }
        let mut last_exc: Option<String> = None;
        for attempt in 1..=MAX_RETRIES {
            let response_result = {
                let _permit = run.sem.acquire().await.expect("semaphore closed");
                run.client
                    .post(API_URL)
                    .json(&Value::Object(body.clone()))
                    .timeout(run.ctx.timeout)
                    .header("Accept", "application/json")
                    .header("Content-Type", "application/json")
                    .header("User-Agent", "Mozilla/5.0")
                    .send()
                    .await
            };
            let response = match response_result {
                Ok(response) => response,
                Err(error) => {
                    last_exc = Some(error.to_string());
                    tokio::time::sleep(Duration::from_secs_f64(RETRY_BASE_DELAY * attempt as f64))
                        .await;
                    continue;
                }
            };
            let status = response.status().as_u16();
            if status == 200 {
                return match response.json::<Value>().await {
                    Ok(value) => Ok(value),
                    Err(error) => Err(AppError::collector(format!(
                        "EURES returned non-JSON for {base:?}: {error}"
                    ))),
                };
            }
            if status == 400 {
                return Ok(json!({"numberRecords": 0, "jvs": [], "facets": {}}));
            }
            if status == 307 || status == 429 || (500..600).contains(&status) {
                if attempt == MAX_RETRIES {
                    return Err(AppError::collector(format!(
                        "EURES returned {status} after {MAX_RETRIES} retries for {base:?} page={page}"
                    )));
                }
                let retry_after = response
                    .headers()
                    .get("Retry-After")
                    .and_then(|value| value.to_str().ok())
                    .map(str::to_string);
                let delay = match retry_after {
                    Some(ref value)
                        if !value.is_empty() && value.chars().all(|c| c.is_ascii_digit()) =>
                    {
                        value
                            .parse::<f64>()
                            .unwrap_or(RETRY_BASE_DELAY * 2_f64.powi(attempt as i32))
                    }
                    _ => RETRY_BASE_DELAY * 2_f64.powi(attempt as i32),
                };
                tokio::time::sleep(Duration::from_secs_f64(delay.max(0.0))).await;
                continue;
            }
            let text = response.text().await.unwrap_or_default();
            let short: String = text.chars().take(120).collect();
            return Err(AppError::collector(format!(
                "EURES returned {status} for {base:?} page={page}: {short}"
            )));
        }
        Err(AppError::collector(format!(
            "EURES exhausted retries for {base:?} page={page}: {}",
            last_exc.unwrap_or_default()
        )))
    }
}

fn empty_search_body(page: i64) -> Map<String, Value> {
    let mut body = Map::new();
    body.insert("resultsPerPage".to_string(), json!(PAGE_SIZE));
    body.insert("page".to_string(), json!(page));
    body.insert("sortSearch".to_string(), json!("MOST_RECENT"));
    body.insert("keywords".to_string(), json!([]));
    body.insert("publicationPeriod".to_string(), Value::Null);
    body.insert("occupationUris".to_string(), json!([]));
    body.insert("skillUris".to_string(), json!([]));
    body.insert("requiredExperienceCodes".to_string(), json!([]));
    body.insert("positionScheduleCodes".to_string(), json!([]));
    body.insert("sectorCodes".to_string(), json!([]));
    body.insert("educationAndQualificationLevelCodes".to_string(), json!([]));
    body.insert("positionOfferingCodes".to_string(), json!([]));
    body.insert("locationCodes".to_string(), json!([]));
    body.insert("euresFlagCodes".to_string(), json!([]));
    body.insert("otherBenefitsCodes".to_string(), json!([]));
    body.insert("requiredLanguages".to_string(), json!([]));
    body.insert("minNumberPost".to_string(), Value::Null);
    body.insert("sessionId".to_string(), json!("openats"));
    body.insert("requestLanguage".to_string(), json!("en"));
    body
}

async fn gather_tolerant<F, I>(futures: I, label: &str)
where
    I: IntoIterator<Item = F>,
    F: Future<Output = Result<()>>,
{
    let results = join_all(futures).await;
    for result in results {
        if let Err(error) = result {
            openapply_logging::error_fields(
                "collector_warning",
                serde_json::json!({
                    "collector": "eures",
                    "operation": label,
                    "error": error.to_string(),
                }),
            );
        }
    }
}

fn absorb(state: &Mutex<FetchState>, items: Option<&Value>) {
    let Some(array) = items.and_then(Value::as_array) else {
        return;
    };
    let mut guard = state.lock().unwrap();
    for item in array {
        if let Some(job) = parse_item(item) {
            if let Some(ats_id) = job.ats_id.clone() {
                if guard.seen.insert(ats_id) {
                    guard.jobs.push(job);
                }
            }
        }
    }
}

fn parse_item(item: &Value) -> Option<Job> {
    let obj = item.as_object()?;
    let jv_id = truthy_scalar_string(obj.get("id"))?;
    let title = match obj.get("title") {
        Some(Value::String(value)) => value.trim().to_string(),
        _ => String::new(),
    };
    if title.is_empty() {
        return None;
    }

    let employer_value = if is_truthy_opt(obj.get("employerName")) {
        obj.get("employerName")
    } else {
        obj.get("employer")
            .and_then(Value::as_object)
            .and_then(|employer| employer.get("name"))
    };
    let employer = if is_truthy_opt(employer_value) {
        employer_value
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string()
    } else {
        String::new()
    };

    let location_map = obj.get("locationMap");
    let location = flatten_location(location_map);
    let country_iso = extract_country_iso(location_map);
    let posted_at = epoch_ms_to_dt(obj.get("creationDate"));

    let mut employment_type: Option<String> = None;
    if let Some(Value::String(offering)) = obj.get("positionOfferingCode") {
        if !offering.trim().is_empty() {
            let normalized = offering.to_lowercase();
            let mut mapped: Option<&str> = None;
            for &(code, target) in OFFERING_CODE_TO_EMPLOYMENT_TYPE {
                if code == normalized.as_str() {
                    mapped = Some(target);
                    break;
                }
            }
            if mapped.is_none() {
                for &(needle, target) in OFFERING_CODE_TO_EMPLOYMENT_TYPE {
                    if normalized.contains(needle) {
                        mapped = Some(target);
                        break;
                    }
                }
            }
            employment_type = mapped.map(String::from);
        }
    }

    if employment_type.is_none() {
        let schedules: Vec<&str> = match obj.get("positionScheduleCodes") {
            Some(Value::Array(values)) => values.iter().filter_map(Value::as_str).collect(),
            _ => obj
                .get("positionScheduleCode")
                .and_then(Value::as_str)
                .into_iter()
                .collect(),
        };
        for schedule in schedules {
            let normalized = schedule.trim().to_lowercase();
            match normalized.as_str() {
                "fulltime" | "full-time" | "full_time" => {
                    employment_type = Some("FULL_TIME".to_string());
                    break;
                }
                "parttime" | "part-time" | "part_time" => {
                    employment_type = Some("PART_TIME".to_string());
                    break;
                }
                _ => {}
            }
        }
    }

    let mut raw_map = Map::new();
    for key in [
        "euresFlag",
        "numberOfPosts",
        "lastModificationDate",
        "positionOfferingCode",
        "positionScheduleCode",
        "positionScheduleCodes",
    ] {
        if let Some(value) = obj.get(key) {
            let is_empty_array = matches!(value, Value::Array(values) if values.is_empty());
            if !value.is_null()
                && !(value.is_string() && value.as_str() == Some(""))
                && !is_empty_array
            {
                raw_map.insert(key.to_string(), value.clone());
            }
        }
    }
    let raw = if raw_map.is_empty() {
        None
    } else {
        Some(Value::Object(raw_map))
    };

    let url = format!("https://europa.eu/eures/portal/jv-se/jv-details/{jv_id}?lang=en");
    let description = extract_description(obj);
    let places = location_places(location_map);
    let mut job = Job::new(url, title, employer, AtsType::Eures, Some(jv_id));
    job.location = location;
    job.locations = if places.is_empty() {
        None
    } else {
        Some(places)
    };
    job.country_iso = country_iso;
    job.employment_type = employment_type;
    job.description = description;
    job.posted_at = posted_at;
    job.raw = raw;
    Some(job)
}

fn flatten_location(location_map: Option<&Value>) -> Option<String> {
    let map = location_map?.as_object()?;
    let (country, regions_value) = map.iter().next()?;
    let mut regions: Vec<String> = Vec::new();
    if let Some(values) = regions_value.as_array() {
        for value in values {
            if let Some(region) = value.as_str() {
                regions.push(region.to_string());
            }
        }
    }
    if regions.is_empty() {
        Some(country.clone())
    } else {
        let joined = regions
            .iter()
            .take(3)
            .cloned()
            .collect::<Vec<_>>()
            .join(", ");
        Some(format!("{country} ({joined})"))
    }
}

fn location_places(location_map: Option<&Value>) -> Vec<String> {
    let Some(map) = location_map.and_then(Value::as_object) else {
        return Vec::new();
    };
    let mut places: Vec<String> = Vec::new();
    for (country, regions) in map {
        let code = country.trim().to_uppercase();
        if code.is_empty() || code == "NS" {
            continue;
        }
        let mapped_country = match code.as_str() {
            "EL" => "GR",
            "UK" => "GB",
            other => other,
        };
        let labels: Vec<String> = regions
            .as_array()
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::trim)
                    .filter(|region| {
                        !region.is_empty()
                            && !region.eq_ignore_ascii_case("NS")
                            && !region.eq_ignore_ascii_case(&format!("{code}-NS"))
                    })
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        if labels.is_empty() {
            places.push(mapped_country.to_string());
        } else {
            for label in labels {
                if !places.iter().any(|existing| existing == &label) {
                    places.push(label);
                }
            }
        }
    }
    places
}

fn extract_country_iso(location_map: Option<&Value>) -> Option<String> {
    let map = location_map?.as_object()?;
    let (code, _) = map.iter().next()?;
    let trimmed = code.trim();
    if trimmed.is_empty() {
        None
    } else {
        let upper = trimmed.to_uppercase();
        Some(match upper.as_str() {
            "EL" => "GR".to_string(),
            "UK" => "GB".to_string(),
            _ => upper,
        })
    }
}

fn epoch_ms_to_dt(value: Option<&Value>) -> Option<String> {
    let value = value?;
    let millis: i64 = match value {
        Value::Number(number) => {
            if let Some(integer) = number.as_i64() {
                integer
            } else if let Some(float) = number.as_f64() {
                float as i64
            } else {
                return None;
            }
        }
        Value::String(value) => value.trim().parse::<i64>().ok()?,
        Value::Bool(value) => {
            if *value {
                1
            } else {
                0
            }
        }
        _ => return None,
    };
    if millis <= 0 {
        return None;
    }
    let seconds = millis / 1000;
    let nanos = ((millis % 1000) as u32) * 1_000_000;
    let datetime = DateTime::<Utc>::from_timestamp(seconds, nanos)?;
    Some(datetime.to_rfc3339_opts(SecondsFormat::Secs, false))
}

fn extract_description(obj: &Map<String, Value>) -> Option<String> {
    let mut value: Option<&str> = obj.get("description").and_then(Value::as_str);
    let initial_ok = value
        .map(|description| !description.trim().is_empty())
        .unwrap_or(false);
    if !initial_ok {
        if let Some(translations) = obj.get("translations").and_then(Value::as_object) {
            for translation in translations.values() {
                if let Value::Object(translation_obj) = translation {
                    if let Some(Value::String(candidate)) = translation_obj.get("description") {
                        if !candidate.trim().is_empty() {
                            value = Some(candidate.as_str());
                            break;
                        }
                    }
                }
            }
        }
    }
    let value = value?;
    if value.trim().is_empty() {
        return None;
    }
    clean_description_text(value)
}

fn extract_detail_description(payload: &Value) -> Option<String> {
    let mut candidates: Vec<String> = Vec::new();
    if let Some(translation) = payload.get("translation").and_then(Value::as_object) {
        if let Some(Value::String(description)) = translation.get("description") {
            candidates.push(description.clone());
        }
    }

    if let Some(profiles_value) = payload.get("jvProfiles") {
        if is_truthy(profiles_value) {
            if let Some(profiles) = profiles_value.as_object() {
                let preferred = payload.get("preferredLanguage");
                let preferred_str = preferred.and_then(Value::as_str);
                let mut ordered: Vec<&Value> = Vec::new();
                if let Some(preferred_lang) = preferred_str {
                    if let Some(profile) = profiles.get(preferred_lang) {
                        ordered.push(profile);
                    }
                }
                for (language, profile) in profiles {
                    if Some(language.as_str()) == preferred_str {
                        continue;
                    }
                    ordered.push(profile);
                }
                for profile in ordered {
                    let Some(profile_obj) = profile.as_object() else {
                        continue;
                    };
                    if let Some(Value::String(description)) = profile_obj.get("description") {
                        candidates.push(description.clone());
                    }
                    if let Some(employer) = profile_obj.get("employer").and_then(Value::as_object) {
                        if let Some(Value::String(employer_description)) =
                            employer.get("description")
                        {
                            candidates.push(employer_description.clone());
                        }
                    }
                    if let Some(skills) = detail_skills_text(profile_obj.get("requiredSkills")) {
                        candidates.push(skills);
                    }
                    if let Some(instructions) =
                        detail_instructions_text(profile_obj.get("applicationInstructions"))
                    {
                        candidates.push(format!("Application instructions: {instructions}"));
                    }
                }
            }
        }
    }

    for candidate in candidates {
        if let Some(cleaned) = clean_description_text(&candidate) {
            return Some(cleaned);
        }
    }
    None
}

fn detail_instructions_text(values: Option<&Value>) -> Option<String> {
    let value = values?;
    let array = value.as_array()?;
    let mut parts: Vec<String> = Vec::new();
    for item in array {
        if is_truthy(item) {
            parts.push(py_str(item));
        }
    }
    let text = parts.join(" ");
    let trimmed = text.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn detail_skills_text(values: Option<&Value>) -> Option<String> {
    let value = values?;
    if !is_truthy(value) {
        return None;
    }
    let array = value.as_array()?;
    let mut parts: Vec<String> = Vec::new();
    for item in array {
        match item {
            Value::String(text) => parts.push(text.clone()),
            Value::Object(obj) => {
                for key in ["prefLabel", "label", "description", "name"] {
                    if let Some(Value::String(candidate)) = obj.get(key) {
                        if !candidate.trim().is_empty() {
                            parts.push(candidate.clone());
                            break;
                        }
                    }
                }
            }
            _ => {}
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(format!("Required skills: {}", parts.join("; ")))
    }
}

fn job_summary_description(job: &Job) -> Option<String> {
    let mut parts: Vec<String> = Vec::new();
    let title = job.title.trim();
    if !title.is_empty() {
        parts.push(title.to_string());
    }
    let company = job.company.trim();
    if !company.is_empty() {
        parts.push(format!("Employer: {company}"));
    }
    if let Some(location) = &job.location {
        let location = location.trim();
        if !location.is_empty() {
            parts.push(format!("Location: {location}"));
        }
    }
    if let Some(employment_type) = &job.employment_type {
        let employment_type = employment_type.trim();
        if !employment_type.is_empty() {
            parts.push(format!("Employment type: {employment_type}"));
        }
    }
    let combined = parts.join(". ");
    let truncated = truncate_chars(&combined, 25_000);
    if truncated.is_empty() {
        None
    } else {
        Some(truncated)
    }
}

fn clean_description_text(value: &str) -> Option<String> {
    static ZERO_WIDTH_RE: OnceLock<Regex> = OnceLock::new();
    static BR_RE: OnceLock<Regex> = OnceLock::new();
    static TAG_RE: OnceLock<Regex> = OnceLock::new();
    static HORIZ_RE: OnceLock<Regex> = OnceLock::new();
    static BLANK_RE: OnceLock<Regex> = OnceLock::new();
    let zero_width =
        ZERO_WIDTH_RE.get_or_init(|| Regex::new(r"[\u{200b}\u{200c}\u{200d}\ufeff]").unwrap());
    let br = BR_RE.get_or_init(|| Regex::new(r"(?i)<br\s*/?>").unwrap());
    let tag = TAG_RE.get_or_init(|| Regex::new(r"<[^>]+>").unwrap());
    let horiz = HORIZ_RE.get_or_init(|| Regex::new(r"[ \t\r\x0c\x0b]+").unwrap());
    let blank = BLANK_RE.get_or_init(|| Regex::new(r"\n{3,}").unwrap());

    let text = html_unescape(value);
    let text = zero_width.replace_all(&text, "");
    let text = br.replace_all(text.as_ref(), "\n");
    let text = tag.replace_all(text.as_ref(), " ");
    let text = html_unescape(text.as_ref());
    let text = horiz.replace_all(&text, " ");
    let text = blank.replace_all(text.as_ref(), "\n\n");
    let trimmed = text.trim();
    let truncated: String = trimmed.chars().take(25_000).collect();
    if truncated.chars().count() < 4 {
        return None;
    }
    Some(truncated)
}

fn region_children_for(facets: Option<&Value>, selected: &[String]) -> Vec<String> {
    if selected.is_empty() {
        return Vec::new();
    }
    let target = selected[0].to_lowercase();
    let entries = facets
        .and_then(|value| value.get("POSITION_LOCATION"))
        .and_then(|value| value.get("facetEntriesList"))
        .and_then(Value::as_array);
    let Some(entries) = entries else {
        return Vec::new();
    };
    for entry in entries {
        let code = entry
            .get("code")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_lowercase();
        if code != target {
            continue;
        }
        let mut codes: Vec<String> = Vec::new();
        if let Some(children) = entry.get("childrenList").and_then(Value::as_array) {
            for child in children {
                if let Some(Value::String(code)) = child.get("code") {
                    if !code.is_empty() && json_int(child.get("count")) > 0 {
                        codes.push(code.clone());
                    }
                }
            }
        }
        return codes;
    }
    Vec::new()
}

fn is_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(value) => *value,
        Value::Number(number) => number.as_f64().map(|value| value != 0.0).unwrap_or(false),
        Value::String(value) => !value.is_empty(),
        Value::Array(values) => !values.is_empty(),
        Value::Object(values) => !values.is_empty(),
    }
}

fn is_truthy_opt(value: Option<&Value>) -> bool {
    value.map(is_truthy).unwrap_or(false)
}

fn scalar_repr(value: &Value) -> Option<String> {
    match value {
        Value::String(value) => Some(value.clone()),
        Value::Number(number) => Some(number.to_string()),
        Value::Bool(value) => Some(if *value {
            "True".to_string()
        } else {
            "False".to_string()
        }),
        _ => None,
    }
}

fn py_str(value: &Value) -> String {
    match value {
        Value::String(value) => value.clone(),
        Value::Number(number) => number.to_string(),
        Value::Bool(value) => {
            if *value {
                "True".to_string()
            } else {
                "False".to_string()
            }
        }
        Value::Null => "None".to_string(),
        other => other.to_string(),
    }
}

fn truthy_scalar_string(value: Option<&Value>) -> Option<String> {
    let value = value?;
    if !is_truthy(value) {
        return None;
    }
    scalar_repr(value)
}

fn json_int(value: Option<&Value>) -> i64 {
    match value {
        Some(Value::Number(number)) => number
            .as_i64()
            .or_else(|| number.as_f64().map(|value| value as i64))
            .unwrap_or(0),
        Some(Value::String(value)) => value.trim().parse::<i64>().unwrap_or(0),
        Some(Value::Bool(value)) => {
            if *value {
                1
            } else {
                0
            }
        }
        _ => 0,
    }
}
