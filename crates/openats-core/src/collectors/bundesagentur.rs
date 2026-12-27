use std::collections::HashSet;
use std::sync::Mutex;
use std::time::Duration;

use async_trait::async_trait;
use futures_util::future::{join_all, BoxFuture};
use serde_json::{json, Map, Value};
use tokio::sync::Semaphore;

use crate::collectors::helpers::{parse_iso_datetime, truncate_chars};
use crate::collectors::{Collector, CollectorContext};
use crate::error::{AppError, Result};
use crate::models::{AtsType, Job};

const API_URL: &str = "https://rest.arbeitsagentur.de/jobboerse/jobsuche-service/pc/v6/jobs";
const DETAIL_URL_PREFIX: &str =
    "https://rest.arbeitsagentur.de/jobboerse/jobsuche-service/pc/v4/jobdetails/";
const API_KEY: &str = "jobboerse-jobsuche";
const PAGE_SIZE: i64 = 100;
const PAGE_LIMIT: i64 = 100;
const PAGINATION_CAP: i64 = PAGE_SIZE * PAGE_LIMIT;
const MAX_CONCURRENCY: usize = 2;
const MAX_RETRIES: u32 = 6;
const RETRY_BASE_DELAY: f64 = 2.0;
const RETRY_JITTER: f64 = 0.5;

const SUBDIVISION_FACETS: &[&str] = &[
    "berufsfeld",
    "eintrittsdatum",
    "arbeitszeit",
    "befristung",
    "zeitarbeit",
    "arbeitgeber",
];
const MAX_SUBDIVISION_DEPTH: usize = SUBDIVISION_FACETS.len();

const ARBEITSZEIT_TO_EMPLOYMENT_TYPE: &[(&str, &str)] = &[
    ("vz", "FULL_TIME"),
    ("tz", "PART_TIME"),
    ("ho", "FULL_TIME"),
    ("mj", "PART_TIME"),
    ("ne", "PART_TIME"),
    ("saison", "TEMPORARY"),
    ("selb", "CONTRACT"),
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

enum PageError {
    Exhausted(String),
    Fatal(String),
}

pub struct BundesagenturCollector;

pub fn create() -> Box<dyn Collector> {
    Box::new(BundesagenturCollector)
}

#[async_trait]
impl Collector for BundesagenturCollector {
    fn ats(&self) -> AtsType {
        AtsType::Bundesagentur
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
        self.exhaust_query(&run, Vec::new(), 0).await?;
        let mut guard = state.lock().unwrap();
        Ok(std::mem::take(&mut guard.jobs))
    }

    async fn get_description(&self, ctx: &CollectorContext, job: &Job) -> Result<Option<String>> {
        if let Some(description) = &job.description {
            if !description.is_empty() {
                return Ok(Some(description.clone()));
            }
        }
        let Some(ats_id) = job.ats_id.as_deref() else {
            return Ok(job.description.clone());
        };
        if ats_id.trim().is_empty() {
            return Ok(job.description.clone());
        }
        let sem = Semaphore::new(1);
        let client = ctx.client.inner();
        match fetch_detail_description(ctx, client, &sem, ats_id).await {
            Some(description) => Ok(Some(description)),
            None => Ok(job.description.clone()),
        }
    }
}

impl BundesagenturCollector {
    fn exhaust_query<'a>(
        &'a self,
        run: &'a RunCtx<'a>,
        base: Vec<(String, String)>,
        depth: usize,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            let probe_params = with_params(
                &base,
                &[("size", "1".to_string()), ("page", "1".to_string())],
            );
            let first = match self.fetch_page(run, &probe_params).await {
                Ok(value) => value,
                Err(PageError::Exhausted(error)) => {
                    openapply_logging::error_fields(
                        "collector_warning",
                        serde_json::json!({
                            "collector": "bundesagentur",
                            "operation": "probe",
                            "depth": depth,
                            "error": error.to_string(),
                        }),
                    );
                    return Ok(());
                }
                Err(PageError::Fatal(error)) => return Err(AppError::collector(error)),
            };
            let total = json_int(first.get("maxErgebnisse"));
            if total == 0 {
                return Ok(());
            }
            self.absorb(run, result_items(&first)).await;
            if total <= PAGINATION_CAP {
                return self.fan_out_pages(run, &base, total).await;
            }

            let applied: HashSet<&str> = base.iter().map(|(key, _)| key.as_str()).collect();
            let facet_name = SUBDIVISION_FACETS
                .iter()
                .copied()
                .find(|facet| !applied.contains(facet));
            drop(applied);
            let Some(facet_name) = facet_name else {
                return self.fan_out_pages(run, &base, PAGINATION_CAP).await;
            };
            if depth >= MAX_SUBDIVISION_DEPTH {
                return self.fan_out_pages(run, &base, PAGINATION_CAP).await;
            }

            let facets = first.get("facetten").cloned().unwrap_or_else(|| json!({}));
            let bucket_counts = bucket_counts(&facets, facet_name);
            if bucket_counts.is_empty() {
                return self.fan_out_pages(run, &base, PAGINATION_CAP).await;
            }

            let futures = bucket_counts
                .into_iter()
                .filter(|(_, count)| *count != 0)
                .map(move |(value, _count)| {
                    let mut child_base = base.clone();
                    child_base.push((facet_name.to_string(), value));
                    self.exhaust_query(run, child_base, depth + 1)
                });
            let results = join_all(futures).await;
            for result in results {
                result?;
            }
            Ok(())
        })
    }

    async fn absorb(&self, run: &RunCtx<'_>, items: Option<&Value>) {
        let mut new_jobs: Vec<Job> = Vec::new();
        if let Some(array) = items.and_then(Value::as_array) {
            let mut state = run.state.lock().unwrap();
            for item in array {
                if let Some(job) = parse_item(item) {
                    let Some(ats_id) = job.ats_id.clone() else {
                        continue;
                    };
                    if state.seen.insert(ats_id) {
                        new_jobs.push(job);
                    }
                }
            }
        }
        if run.ctx.include_descriptions {
            let targets: Vec<(usize, String)> = new_jobs
                .iter()
                .enumerate()
                .filter(|(_, job)| {
                    job.description
                        .as_deref()
                        .map(|description| description.is_empty())
                        .unwrap_or(true)
                })
                .filter_map(|(index, job)| job.ats_id.as_ref().map(|id| (index, id.clone())))
                .collect();
            let futures = targets
                .iter()
                .map(|(_, ats_id)| fetch_detail_description(run.ctx, run.client, run.sem, ats_id));
            let results = join_all(futures).await;
            for ((index, _), result) in targets.into_iter().zip(results.into_iter()) {
                if let Some(description) = result {
                    if let Some(job) = new_jobs.get_mut(index) {
                        job.description = Some(description);
                    }
                }
            }
        }
        if !new_jobs.is_empty() {
            let mut state = run.state.lock().unwrap();
            state.jobs.extend(new_jobs);
        }
    }

    async fn fan_out_pages(
        &self,
        run: &RunCtx<'_>,
        base: &[(String, String)],
        total: i64,
    ) -> Result<()> {
        let page_count = ((total + PAGE_SIZE - 1) / PAGE_SIZE).min(PAGE_LIMIT);
        for page in 1..=page_count {
            let params = with_params(
                base,
                &[("size", PAGE_SIZE.to_string()), ("page", page.to_string())],
            );
            match self.fetch_page(run, &params).await {
                Ok(payload) => {
                    self.absorb(run, result_items(&payload)).await;
                }
                Err(PageError::Exhausted(error)) => {
                    openapply_logging::error_fields(
                        "collector_warning",
                        serde_json::json!({
                            "collector": "bundesagentur",
                            "operation": "page_fetch",
                            "page": page,
                            "page_count": page_count,
                            "error": error.to_string(),
                        }),
                    );
                }
                Err(PageError::Fatal(error)) => return Err(AppError::collector(error)),
            }
        }
        Ok(())
    }

    async fn fetch_page(
        &self,
        run: &RunCtx<'_>,
        params: &[(String, String)],
    ) -> std::result::Result<Value, PageError> {
        let mut last_exc: Option<String> = None;
        for attempt in 1..=MAX_RETRIES {
            let response_result = {
                let _permit = run.sem.acquire().await.expect("semaphore closed");
                run.client
                    .get(API_URL)
                    .query(params)
                    .timeout(run.ctx.timeout)
                    .header("X-API-Key", API_KEY)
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
                    Err(error) => Err(PageError::Fatal(format!(
                        "Bundesagentur returned non-JSON for {params:?}: {error}"
                    ))),
                };
            }
            if status == 400 {
                return Err(PageError::Fatal(format!(
                    "Bundesagentur rejected request for {params:?}"
                )));
            }
            if status == 403 || status == 429 || (500..600).contains(&status) {
                if attempt == MAX_RETRIES {
                    return Err(PageError::Exhausted(format!(
                        "Bundesagentur returned {status} for {params:?} after {MAX_RETRIES} retries"
                    )));
                }
                let retry_after = response
                    .headers()
                    .get("Retry-After")
                    .and_then(|value| value.to_str().ok())
                    .map(str::to_string);
                let base_delay = match retry_after {
                    Some(ref value)
                        if !value.is_empty() && value.chars().all(|c| c.is_ascii_digit()) =>
                    {
                        value
                            .parse::<f64>()
                            .unwrap_or(RETRY_BASE_DELAY * 2_f64.powi(attempt as i32))
                    }
                    _ => RETRY_BASE_DELAY * 2_f64.powi(attempt as i32),
                };
                let jitter = (rand::random::<f64>() * 2.0 - 1.0) * RETRY_JITTER;
                let delay = base_delay * (1.0 + jitter);
                tokio::time::sleep(Duration::from_secs_f64(delay.max(0.0))).await;
                continue;
            }
            let text = response.text().await.unwrap_or_default();
            let short: String = text.chars().take(120).collect();
            return Err(PageError::Fatal(format!(
                "Bundesagentur returned {status} for {params:?}: {short}"
            )));
        }
        Err(PageError::Exhausted(format!(
            "Bundesagentur exhausted retries for {params:?}: {}",
            last_exc.unwrap_or_default()
        )))
    }
}

async fn fetch_detail_description(
    ctx: &CollectorContext,
    client: &reqwest::Client,
    sem: &Semaphore,
    ats_id: &str,
) -> Option<String> {
    let encoded = base64_encode(ats_id.as_bytes());
    let url = format!("{DETAIL_URL_PREFIX}{encoded}");
    let response = {
        let _permit = sem.acquire().await.ok()?;
        match client
            .get(&url)
            .timeout(ctx.timeout)
            .header("X-API-Key", API_KEY)
            .header("User-Agent", "Mozilla/5.0")
            .header("Accept", "application/json")
            .send()
            .await
        {
            Ok(response) => response,
            Err(_) => return None,
        }
    };
    if response.status().as_u16() != 200 {
        return None;
    }
    let detail: Value = response.json().await.ok()?;
    let description = detail
        .get("stellenangebotsBeschreibung")
        .and_then(Value::as_str)?;
    let trimmed = description.trim();
    if trimmed.is_empty() {
        return None;
    }
    Some(truncate_chars(trimmed, 25_000))
}

fn with_params(base: &[(String, String)], extra: &[(&str, String)]) -> Vec<(String, String)> {
    let mut params = base.to_vec();
    for (key, value) in extra {
        params.push(((*key).to_string(), value.clone()));
    }
    params
}

fn bucket_counts(facets: &Value, facet_name: &str) -> Vec<(String, i64)> {
    let Some(facet) = facets.get(facet_name).and_then(Value::as_object) else {
        return Vec::new();
    };
    let Some(counts) = facet.get("counts").and_then(Value::as_object) else {
        return Vec::new();
    };
    counts
        .iter()
        .filter_map(|(key, value)| {
            let count = json_int(Some(value));
            if count > 0 {
                Some((key.clone(), count))
            } else {
                None
            }
        })
        .collect()
}

fn result_items(payload: &Value) -> Option<&Value> {
    payload
        .get("ergebnisliste")
        .filter(|value| value.is_array())
        .or_else(|| {
            payload
                .get("stellenangebote")
                .filter(|value| value.is_array())
        })
}

fn number_value(value: Option<&Value>) -> Option<f64> {
    match value? {
        Value::Number(number) => number.as_f64(),
        Value::String(text) => text.trim().parse::<f64>().ok(),
        _ => None,
    }
}

fn parse_item(item: &Value) -> Option<Job> {
    let obj = item.as_object()?;
    let ats_id = truthy_scalar_string(obj.get("referenznummer"))
        .or_else(|| truthy_scalar_string(obj.get("refnr")))
        .unwrap_or_default()
        .trim()
        .to_string();
    let title = ["stellenangebotsTitel", "titel", "hauptberuf", "beruf"]
        .iter()
        .find_map(|key| {
            obj.get(*key)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_string)
        })
        .unwrap_or_default();
    if ats_id.is_empty() || title.is_empty() {
        return None;
    }

    let location_items: Vec<&Map<String, Value>> = obj
        .get("stellenlokationen")
        .and_then(Value::as_array)
        .map(|items| items.iter().filter_map(Value::as_object).collect())
        .filter(|items: &Vec<&Map<String, Value>>| !items.is_empty())
        .unwrap_or_else(|| {
            obj.get("arbeitsort")
                .and_then(Value::as_object)
                .into_iter()
                .collect()
        });
    let mut labels: Vec<String> = Vec::new();
    let mut places: Vec<String> = Vec::new();
    for location in &location_items {
        let address = location
            .get("adresse")
            .and_then(Value::as_object)
            .unwrap_or(location);
        let mut parts: Vec<String> = Vec::new();
        for key in ["ort", "region", "land"] {
            if let Some(value) = address
                .get(key)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty() && *value != "null")
            {
                if !parts.iter().any(|part| part == value) {
                    parts.push(value.to_string());
                }
            }
        }
        if !parts.is_empty() {
            let label = parts.join(", ");
            if !labels.contains(&label) {
                labels.push(label.clone());
            }
            if !places.contains(&label) {
                places.push(label);
            }
        }
    }
    let location = if labels.is_empty() {
        None
    } else {
        Some(labels.join(" | "))
    };
    let first_address = location_items.first().map(|location| {
        location
            .get("adresse")
            .and_then(Value::as_object)
            .unwrap_or(location)
    });
    let country_iso = first_address
        .and_then(|address| address.get("land"))
        .and_then(Value::as_str)
        .and_then(|land| {
            if land.eq_ignore_ascii_case("deutschland") || land.eq_ignore_ascii_case("de") {
                Some("DE".to_string())
            } else {
                crate::countries::infer_country_iso(Some(land))
            }
        })
        .or_else(|| Some("DE".to_string()));
    let lat = location_items
        .first()
        .and_then(|location| number_value(location.get("breite")));
    let lon = location_items
        .first()
        .and_then(|location| number_value(location.get("laenge")));

    let company = ["firma", "arbeitgeber"]
        .iter()
        .find_map(|key| {
            obj.get(*key)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_string)
        })
        .unwrap_or_else(|| "Bundesagentur".to_string());

    let url = format!("https://www.arbeitsagentur.de/jobsuche/jobdetail/{ats_id}");

    let mut commitment: Option<String> = None;
    let mut employment_type: Option<String> = None;
    if let Some(legacy) = obj.get("arbeitszeit").and_then(Value::as_str) {
        let code = legacy.trim().to_lowercase();
        commitment = match code.as_str() {
            "vz" => Some("Vollzeit".to_string()),
            "tz" => Some("Teilzeit".to_string()),
            "mj" => Some("Minijob".to_string()),
            "ho" => Some("Home office".to_string()),
            "saison" => Some("Saisonarbeit".to_string()),
            "ne" => Some("Nebenjob".to_string()),
            "selb" => Some("Selbständig".to_string()),
            "snw" => Some("Schicht/Nacht/Wochenende".to_string()),
            _ if !code.is_empty() => Some(legacy.trim().to_string()),
            _ => None,
        };
        for &(key, mapped) in ARBEITSZEIT_TO_EMPLOYMENT_TYPE {
            if key == code {
                employment_type = Some(mapped.to_string());
                break;
            }
        }
    }
    if employment_type.is_none() {
        let full_time = obj.get("arbeitszeitVollzeit") == Some(&Value::Bool(true));
        let part_time = [
            "arbeitszeitTeilzeitAbend",
            "arbeitszeitTeilzeitFlexibel",
            "arbeitszeitTeilzeitNachmittag",
            "arbeitszeitTeilzeitVormittag",
        ]
        .iter()
        .any(|key| obj.get(*key) == Some(&Value::Bool(true)));
        let mini_job = obj.get("istGeringfuegigeBeschaeftigung") == Some(&Value::Bool(true));
        let mut labels: Vec<&str> = Vec::new();
        if full_time {
            labels.push("Vollzeit");
        }
        if part_time {
            labels.push("Teilzeit");
        }
        if mini_job {
            labels.push("Minijob");
        }
        if obj.get("arbeitszeitSchichtNachtWochenende") == Some(&Value::Bool(true)) {
            labels.push("Schicht/Nacht/Wochenende");
        }
        if commitment.is_none() && !labels.is_empty() {
            commitment = Some(labels.join(", "));
        }
        if obj.get("istArbeitnehmerUeberlassung") == Some(&Value::Bool(true)) {
            employment_type = Some("TEMPORARY".to_string());
        } else if full_time {
            employment_type = Some("FULL_TIME".to_string());
        } else if part_time || mini_job {
            employment_type = Some("PART_TIME".to_string());
        } else if obj.get("vertragsdauer").and_then(Value::as_str) == Some("BEFRISTET") {
            employment_type = Some("CONTRACT".to_string());
        }
    }
    if employment_type.is_none() && matches!(obj.get("zeitarbeit"), Some(Value::Bool(true))) {
        employment_type = Some("TEMPORARY".to_string());
    }
    if employment_type.is_none()
        && obj.get("befristung").is_some_and(|value| match value {
            Value::String(text) => text == "2",
            Value::Number(number) => number.as_i64() == Some(2),
            _ => false,
        })
    {
        employment_type = Some("CONTRACT".to_string());
    }

    let is_remote = match obj.get("homeofficemoeglich") {
        Some(Value::Bool(flag)) => Some(*flag),
        _ => match obj.get("arbeitszeit").and_then(Value::as_str) {
            Some(value) if value.eq_ignore_ascii_case("ho") => Some(true),
            _ => None,
        },
    };

    let department = obj
        .get("berufsfeld")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    let team = obj
        .get("branche")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .filter(|value| Some(value.as_str()) != department.as_deref());

    let salary_min = number_value(obj.get("gehaltsspanneVon"));
    let salary_max = number_value(obj.get("gehaltsspanneBis"));
    let salary_period = obj
        .get("verguetungsangabe")
        .and_then(Value::as_str)
        .and_then(|value| match value.trim().to_uppercase().as_str() {
            "HOUR" | "STUNDE" | "HOURLY" => Some("HOUR"),
            "DAY" | "TAG" | "DAILY" => Some("DAY"),
            "WEEK" | "WOCHE" | "WEEKLY" => Some("WEEK"),
            "MONTH" | "MONAT" | "MONTHLY" => Some("MONTH"),
            "YEAR" | "JAHR" | "YEARLY" | "ANNUALLY" => Some("YEAR"),
            _ => None,
        })
        .map(str::to_string);

    let apply_url = ["externeURL", "externeUrl"].iter().find_map(|key| {
        obj.get(*key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| value.starts_with("http://") || value.starts_with("https://"))
            .map(str::to_string)
    });

    let mut raw_map = Map::new();
    for key in [
        "branche",
        "berufsfeld",
        "befristung",
        "zeitarbeit",
        "arbeitgeberHashId",
        "kundennummerHash",
        "externeUrl",
        "externeURL",
        "arbeitszeit",
        "modifikationsTimestamp",
        "stellenlokationen",
        "verguetungsangabe",
    ] {
        if let Some(value) = obj.get(key) {
            if !value.is_null() && !(value.is_string() && value.as_str() == Some("")) {
                raw_map.insert(key.to_string(), value.clone());
            }
        }
    }
    let raw = if raw_map.is_empty() {
        None
    } else {
        Some(Value::Object(raw_map))
    };

    let description = obj
        .get("stellenangebotsBeschreibung")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| truncate_chars(value, 25_000));

    let posted_at = parse_iso_datetime(
        [
            "datumErsteVeroeffentlichung",
            "aktuelleVeroeffentlichungsdatum",
            "eintrittsdatum",
        ]
        .iter()
        .find_map(|key| obj.get(*key).and_then(Value::as_str)),
    );

    let mut job = Job::new(url, title, company, AtsType::Bundesagentur, Some(ats_id));
    job.location = location;
    job.locations = if places.is_empty() {
        None
    } else {
        Some(places)
    };
    job.country_iso = country_iso;
    job.lat = lat;
    job.lon = lon;
    job.is_remote = is_remote;
    job.department = department;
    job.team = team;
    job.employment_type = employment_type;
    job.commitment = commitment;
    job.salary_currency = if salary_min.is_some() || salary_max.is_some() {
        Some("EUR".to_string())
    } else {
        None
    };
    job.salary_min = salary_min;
    job.salary_max = salary_max;
    job.salary_period = salary_period;
    job.apply_url = apply_url;
    job.requisition_id = truthy_scalar_string(obj.get("chiffrenummer"))
        .or_else(|| truthy_scalar_string(obj.get("hashId")));
    job.description = description;
    job.posted_at = posted_at;
    job.language = Some("de".to_string());
    job.raw = raw;
    Some(job)
}

#[allow(dead_code)]
fn format_location(value: Option<&Value>) -> Option<String> {
    let map = value?.as_object()?;
    let mut parts: Vec<String> = Vec::new();
    for key in ["ort", "region", "land"] {
        if let Some(Value::String(value)) = map.get(key) {
            if !value.trim().is_empty() && value != "null" {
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

#[allow(dead_code)]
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

fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut output = String::with_capacity((input.len() + 2) / 3 * 4);
    let mut index = 0;
    while index < input.len() {
        let first = input[index] as u32;
        let second = if index + 1 < input.len() {
            input[index + 1] as u32
        } else {
            0
        };
        let third = if index + 2 < input.len() {
            input[index + 2] as u32
        } else {
            0
        };
        let combined = (first << 16) | (second << 8) | third;
        output.push(TABLE[((combined >> 18) & 63) as usize] as char);
        output.push(TABLE[((combined >> 12) & 63) as usize] as char);
        if index + 1 < input.len() {
            output.push(TABLE[((combined >> 6) & 63) as usize] as char);
        } else {
            output.push('=');
        }
        if index + 2 < input.len() {
            output.push(TABLE[(combined & 63) as usize] as char);
        } else {
            output.push('=');
        }
        index += 3;
    }
    output
}
