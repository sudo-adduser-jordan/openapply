use std::collections::HashSet;
use std::sync::Mutex;
use std::time::Duration;

use async_trait::async_trait;
use futures_util::future::join_all;
use serde_json::{json, Map, Value};
use tokio::sync::Semaphore;

use crate::collectors::helpers::parse_iso_datetime;
use crate::collectors::{Collector, CollectorContext};
use crate::error::{AppError, Result};
use crate::models::{AtsType, Job};

const API_URL: &str = "https://jobsearch.api.jobtechdev.se/search";
const PAGE_SIZE: i64 = 100;
const PAGINATION_CAP: i64 = 10_000;
const MAX_CONCURRENCY: usize = 8;
const MAX_RETRIES: u32 = 3;
const RETRY_BASE_DELAY: f64 = 1.5;

const SWEDEN_REGIONS: &[&str] = &[
    "CifL_Rzy_Mku",
    "zdoY_6u5_Krt",
    "CaRE_1nn_cSU",
    "oLT3_Q9p_3nn",
    "MtbE_xWT_eMi",
    "g5Tt_CXo_GTH",
    "9hXe_F4g_eTG",
    "EVe9_z5Q_DJv",
    "Pnmw_Tbx_2Eg",
    "yiyJ_KFi_LX9",
    "JkJv_Ssr_2hG",
    "qXSE_AC1_RkA",
    "tF3y_MF9_h5G",
    "9TLG_xj1_VKA",
    "K8iD_VQv_2BB",
    "DQZd_uYs_oKb",
    "8QQ6_e95_R2P",
    "EFLm_8iL_4Wy",
    "NvUF_SP1_1zo",
    "txzq_TmJ_jUn",
    "9YR1_AsT_eSc",
];

const EMP_TYPE_MAP: &[(&str, &str)] = &[
    ("praktik", "INTERN"),
    ("ferieanställning", "INTERN"),
    ("sommarjobb", "TEMPORARY"),
    ("sommarjobb / feriejobb", "TEMPORARY"),
    ("säsongsarbete", "TEMPORARY"),
    ("säsongsanställning", "TEMPORARY"),
    ("behovsanställning", "TEMPORARY"),
    ("tidsbegränsad anställning", "CONTRACT"),
    ("tidsbegränsad", "CONTRACT"),
    ("vikariat", "CONTRACT"),
    ("projektanställning", "CONTRACT"),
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

pub struct ArbetsformedlingenCollector;

pub fn create() -> Box<dyn Collector> {
    Box::new(ArbetsformedlingenCollector)
}

#[async_trait]
impl Collector for ArbetsformedlingenCollector {
    fn ats(&self) -> AtsType {
        AtsType::Arbetsformedlingen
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

        let seed = self
            .fetch_page(
                &run,
                &qs(&[("limit", "0"), ("stats", "region"), ("stats.limit", "30")]),
            )
            .await?;

        let mut regions: Vec<String> = Vec::new();
        if let Some(stats) = seed.get("stats").and_then(Value::as_array) {
            if let Some(first) = stats.first().and_then(Value::as_object) {
                if let Some(values) = first.get("values").and_then(Value::as_array) {
                    for value in values {
                        if let Some(obj) = value.as_object() {
                            if let Some(concept_id) = obj.get("concept_id") {
                                if is_truthy(concept_id) {
                                    if let Some(code) = scalar_repr(concept_id) {
                                        regions.push(code);
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        if regions.is_empty() {
            regions = SWEDEN_REGIONS
                .iter()
                .map(|region| (*region).to_string())
                .collect();
        }

        let futures = regions
            .iter()
            .map(|region| self.exhaust_region(&run, region));
        let results = join_all(futures).await;
        for result in results {
            result?;
        }

        let mut guard = state.lock().unwrap();
        Ok(std::mem::take(&mut guard.jobs))
    }
}

impl ArbetsformedlingenCollector {
    async fn exhaust_region(&self, run: &RunCtx<'_>, region: &str) -> Result<()> {
        let first_params = vec![
            ("region".to_string(), region.to_string()),
            ("limit".to_string(), PAGE_SIZE.to_string()),
            ("offset".to_string(), "0".to_string()),
        ];
        let first = self.fetch_page(run, &first_params).await?;
        let total = total_value(&first);
        if total == 0 {
            return Ok(());
        }
        absorb(run.state, first.get("hits"));
        if total <= PAGE_SIZE {
            return Ok(());
        }
        if total > PAGINATION_CAP {
            return self.subdivide_by_occupation(run, region).await;
        }

        let offsets: Vec<i64> = (PAGE_SIZE..total).step_by(PAGE_SIZE as usize).collect();
        let param_sets: Vec<Vec<(String, String)>> = offsets
            .iter()
            .map(|offset| {
                vec![
                    ("region".to_string(), region.to_string()),
                    ("limit".to_string(), PAGE_SIZE.to_string()),
                    ("offset".to_string(), offset.to_string()),
                ]
            })
            .collect();
        let futures = param_sets
            .iter()
            .map(|params| self.fetch_and_absorb(run, params));
        let results = join_all(futures).await;
        for result in results {
            result?;
        }
        Ok(())
    }

    async fn subdivide_by_occupation(&self, run: &RunCtx<'_>, region: &str) -> Result<()> {
        let stats_params = vec![
            ("region".to_string(), region.to_string()),
            ("limit".to_string(), "0".to_string()),
            ("stats".to_string(), "occupation-field".to_string()),
        ];
        let stats = self.fetch_page(run, &stats_params).await?;
        let mut codes: Vec<String> = Vec::new();
        if let Some(fields) = stats.get("stats").and_then(Value::as_array) {
            if let Some(first) = fields.first().and_then(Value::as_object) {
                if let Some(values) = first.get("values").and_then(Value::as_array) {
                    for value in values {
                        if let Some(obj) = value.as_object() {
                            if let Some(concept_id) = obj.get("concept_id") {
                                if is_truthy(concept_id) {
                                    if let Some(code) = scalar_repr(concept_id) {
                                        codes.push(code);
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        if codes.is_empty() {
            let offsets: Vec<i64> = (PAGE_SIZE..PAGINATION_CAP)
                .step_by(PAGE_SIZE as usize)
                .collect();
            let param_sets: Vec<Vec<(String, String)>> = offsets
                .iter()
                .map(|offset| {
                    vec![
                        ("region".to_string(), region.to_string()),
                        ("limit".to_string(), PAGE_SIZE.to_string()),
                        ("offset".to_string(), offset.to_string()),
                    ]
                })
                .collect();
            let futures = param_sets
                .iter()
                .map(|params| self.fetch_and_absorb(run, params));
            let results = join_all(futures).await;
            for result in results {
                result?;
            }
            return Ok(());
        }

        let futures = codes
            .iter()
            .map(|code| self.occupation_bucket(run, region, code));
        let results = join_all(futures).await;
        for result in results {
            result?;
        }
        Ok(())
    }

    async fn occupation_bucket(&self, run: &RunCtx<'_>, region: &str, code: &str) -> Result<()> {
        let first_params = vec![
            ("region".to_string(), region.to_string()),
            ("occupation-field".to_string(), code.to_string()),
            ("limit".to_string(), PAGE_SIZE.to_string()),
            ("offset".to_string(), "0".to_string()),
        ];
        let sub = self.fetch_page(run, &first_params).await?;
        let sub_total = total_value(&sub).min(PAGINATION_CAP);
        absorb(run.state, sub.get("hits"));
        if sub_total <= PAGE_SIZE {
            return Ok(());
        }
        let offsets: Vec<i64> = (PAGE_SIZE..sub_total).step_by(PAGE_SIZE as usize).collect();
        let param_sets: Vec<Vec<(String, String)>> = offsets
            .iter()
            .map(|offset| {
                vec![
                    ("region".to_string(), region.to_string()),
                    ("occupation-field".to_string(), code.to_string()),
                    ("limit".to_string(), PAGE_SIZE.to_string()),
                    ("offset".to_string(), offset.to_string()),
                ]
            })
            .collect();
        let futures = param_sets
            .iter()
            .map(|params| self.fetch_and_absorb(run, params));
        let results = join_all(futures).await;
        for result in results {
            result?;
        }
        Ok(())
    }

    async fn fetch_and_absorb(&self, run: &RunCtx<'_>, params: &[(String, String)]) -> Result<()> {
        let payload = self.fetch_page(run, params).await?;
        absorb(run.state, payload.get("hits"));
        Ok(())
    }

    async fn fetch_page(&self, run: &RunCtx<'_>, params: &[(String, String)]) -> Result<Value> {
        let mut last_exc: Option<String> = None;
        for attempt in 1..=MAX_RETRIES {
            let response_result = {
                let _permit = run.sem.acquire().await.expect("semaphore closed");
                run.client
                    .get(API_URL)
                    .query(params)
                    .timeout(run.ctx.timeout)
                    .header("User-Agent", "Mozilla/5.0")
                    .header("Accept", "application/json")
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
                        "Arbetsförmedlingen returned non-JSON for {params:?}: {error}"
                    ))),
                };
            }
            if status == 400 {
                return Ok(json!({"hits": [], "total": {"value": 0}}));
            }
            if status == 429 || (500..600).contains(&status) {
                if attempt == MAX_RETRIES {
                    return Err(AppError::collector(format!(
                        "Arbetsförmedlingen returned {status} after {MAX_RETRIES} retries for {params:?}"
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
            return Err(AppError::collector(format!(
                "Arbetsförmedlingen returned {status} for {params:?}"
            )));
        }
        Err(AppError::collector(format!(
            "Arbetsförmedlingen exhausted retries for {params:?}: {}",
            last_exc.unwrap_or_default()
        )))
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
    let ats_id = truthy_scalar_string(obj.get("id"))
        .unwrap_or_default()
        .trim()
        .to_string();
    let title = match obj.get("headline") {
        Some(Value::String(value)) => value.trim().to_string(),
        _ => String::new(),
    };
    let url_value = obj.get("webpage_url");
    if ats_id.is_empty() || title.is_empty() || !is_truthy_opt(url_value) {
        return None;
    }
    let url = py_str(url_value?);

    let company_raw = obj
        .get("employer")
        .and_then(Value::as_object)
        .and_then(|employer| employer.get("name"))
        .map(|name| {
            if is_truthy(name) {
                scalar_repr(name).unwrap_or_default().trim().to_string()
            } else {
                String::new()
            }
        })
        .unwrap_or_default();
    let company = if company_raw.is_empty() {
        "Arbetsförmedlingen".to_string()
    } else {
        company_raw
    };

    let location = format_location(obj.get("workplace_address"));

    let description = match obj.get("description") {
        Some(Value::Object(desc_obj)) => match desc_obj.get("text") {
            Some(Value::String(text)) => {
                let trimmed = text.trim();
                if trimmed.is_empty() {
                    None
                } else {
                    Some(trimmed.to_string())
                }
            }
            _ => None,
        },
        _ => None,
    };

    let mut salary_summary = truthy_value_string(obj.get("salary_description"));
    if salary_summary.is_none() {
        if let Some(salary_type) = obj.get("salary_type").and_then(Value::as_object) {
            salary_summary = truthy_value_string(salary_type.get("label"));
        }
    }

    let hours_label = obj
        .get("working_hours_type")
        .and_then(Value::as_object)
        .and_then(|value| value.get("label"))
        .and_then(Value::as_str)
        .map(String::from);

    let emp_label = obj
        .get("employment_type")
        .and_then(Value::as_object)
        .and_then(|value| value.get("label"))
        .and_then(Value::as_str)
        .map(String::from);
    let employment_type = map_employment_type(emp_label.as_deref(), hours_label.as_deref());

    let department = obj
        .get("occupation_field")
        .and_then(Value::as_object)
        .and_then(|value| value.get("label"))
        .and_then(Value::as_str)
        .map(String::from);

    let chosen_id = if is_truthy_opt(obj.get("external_id")) {
        obj.get("external_id")
    } else {
        obj.get("original_id")
    };
    let requisition_id = chosen_id
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(String::from);

    let is_remote = obj.get("remote_work").and_then(Value::as_bool);

    let mut raw_map = Map::new();
    for key in [
        "occupation",
        "occupation_field",
        "occupation_group",
        "duration",
        "scope_of_work",
        "experience_required",
        "salary_type",
        "must_have",
        "nice_to_have",
        "employment_type",
        "working_hours_type",
    ] {
        if let Some(value) = obj.get(key) {
            if is_truthy(value) {
                raw_map.insert(key.to_string(), value.clone());
            }
        }
    }
    let raw = if raw_map.is_empty() {
        None
    } else {
        Some(Value::Object(raw_map))
    };

    let posted_value = if is_truthy_opt(obj.get("publication_date")) {
        obj.get("publication_date")
    } else {
        obj.get("application_deadline")
    };
    let posted_at = parse_iso_datetime(posted_value.and_then(Value::as_str));

    let mut job = Job::new(
        url,
        title,
        company,
        AtsType::Arbetsformedlingen,
        Some(ats_id),
    );
    job.location = location;
    job.country_iso = Some("SE".to_string());
    job.language = Some("sv".to_string());
    job.is_remote = is_remote;
    job.description = description;
    job.department = department;
    job.employment_type = employment_type;
    job.requisition_id = requisition_id;
    job.salary_summary = salary_summary;
    job.posted_at = posted_at;
    job.raw = raw;
    Some(job)
}

fn map_employment_type(emp_label: Option<&str>, hours_label: Option<&str>) -> Option<String> {
    if let Some(label) = emp_label {
        let trimmed = label.trim();
        if !trimmed.is_empty() {
            let key = trimmed.to_lowercase();
            for &(needle, mapped) in EMP_TYPE_MAP {
                if key.contains(needle) {
                    return Some(mapped.to_string());
                }
            }
        }
    }
    if let Some(hours) = hours_label {
        let normalized = hours.trim().to_lowercase();
        if normalized.contains("heltid") {
            return Some("FULL_TIME".to_string());
        }
        if normalized.contains("deltid") {
            return Some("PART_TIME".to_string());
        }
    }
    if let Some(label) = emp_label {
        if !label.trim().is_empty() {
            return Some("FULL_TIME".to_string());
        }
    }
    None
}

fn format_location(value: Option<&Value>) -> Option<String> {
    let map = value?.as_object()?;
    let mut parts: Vec<String> = Vec::new();
    for key in ["municipality", "region", "country"] {
        if let Some(Value::String(value)) = map.get(key) {
            if !value.trim().is_empty() {
                parts.push(value.trim().to_string());
            }
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join(", "))
    }
}

fn total_value(value: &Value) -> i64 {
    value
        .get("total")
        .and_then(|total| total.get("value"))
        .map(|value| json_int(Some(value)))
        .unwrap_or(0)
}

fn qs(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
    pairs
        .iter()
        .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
        .collect()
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

fn truthy_value_string(value: Option<&Value>) -> Option<String> {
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
