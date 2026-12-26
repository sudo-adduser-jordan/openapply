use std::collections::{HashMap, HashSet};

use async_trait::async_trait;
use futures_util::future::join_all;
use reqwest::Method;
use serde_json::{json, Map, Value};

use crate::collectors::helpers::{strip_html, truncate_chars, value_to_string};
use crate::collectors::{Collector, CollectorContext};
use crate::error::{AppError, Result};
use crate::http::{header_map, HttpClient, RequestOptions};
use crate::models::{AtsType, EmploymentType, Job};

const API_ROOT: &str = "https://www.getonbrd.com/api/v0";
const PER_PAGE: i64 = 120;
const MAX_CONCURRENCY: usize = 3;
const MAX_RETRIES: u32 = 5;
const RETRY_BASE_DELAY: f64 = 2.0;

#[derive(Debug, Clone, Copy)]
pub struct GetOnBrdCollector;

#[derive(Debug, Clone, Default)]
struct CityInfo {
    name: String,
    country: String,
}

#[async_trait]
impl Collector for GetOnBrdCollector {
    fn ats(&self) -> AtsType {
        AtsType::Getonbrd
    }

    async fn fetch(&self, ctx: &CollectorContext) -> Result<Vec<Job>> {
        let categories = list_categories(&ctx.client).await?;
        let modalities = fetch_lookup(&ctx.client, "modalities").await?;

        let category_futures = categories.into_iter().map(|category| {
            let client = HttpClient::clone(&ctx.client);
            async move { fetch_category_items(&client, &category).await }
        });
        let category_results = join_all(category_futures).await;

        let mut seen: HashSet<String> = HashSet::new();
        let mut items = Vec::new();
        for result in category_results {
            for item in result? {
                let ats_id = item
                    .get("id")
                    .and_then(|value| truthy_scalar(Some(value)))
                    .unwrap_or_default();
                if ats_id.is_empty() || !seen.insert(ats_id) {
                    continue;
                }
                items.push(item);
            }
        }

        let mut company_ids = Vec::new();
        let mut seen_companies: HashSet<String> = HashSet::new();
        let mut city_ids = Vec::new();
        let mut seen_cities: HashSet<String> = HashSet::new();
        for item in &items {
            let attributes = item.get("attributes").and_then(Value::as_object);
            let company_id = attributes
                .and_then(|attributes| attributes.get("company"))
                .and_then(Value::as_object)
                .and_then(|company| company.get("data"))
                .and_then(Value::as_object)
                .and_then(|data| data.get("id"))
                .and_then(|value| truthy_scalar(Some(value)))
                .unwrap_or_default();
            if !company_id.is_empty() && seen_companies.insert(company_id.clone()) {
                company_ids.push(company_id);
            }
            let city_id = attributes
                .and_then(|attributes| attributes.get("location_cities"))
                .and_then(Value::as_object)
                .and_then(|location| location.get("data"))
                .and_then(Value::as_array)
                .and_then(|refs| refs.first())
                .and_then(Value::as_object)
                .and_then(|first| first.get("id"))
                .and_then(|value| truthy_scalar(Some(value)))
                .unwrap_or_default();
            if !city_id.is_empty() && seen_cities.insert(city_id.clone()) {
                city_ids.push(city_id);
            }
        }

        let companies = resolve_companies(&ctx.client, company_ids).await?;
        let cities = resolve_cities(&ctx.client, city_ids).await?;

        let mut jobs = Vec::with_capacity(items.len());
        for item in &items {
            if let Some(job) = build_job(item, &companies, &cities, &modalities) {
                jobs.push(job);
            }
        }
        Ok(jobs)
    }
}

pub fn create() -> Box<dyn Collector> {
    Box::new(GetOnBrdCollector)
}

async fn request_json(client: &HttpClient, url: &str) -> Result<Value> {
    let options = RequestOptions {
        headers: header_map(&[
            ("User-Agent", "Mozilla/5.0"),
            ("Accept", "application/json"),
        ]),
        max_retries: MAX_RETRIES,
        retry_base_delay: RETRY_BASE_DELAY,
        retryable_statuses: vec![429],
        allow_not_found: true,
        ..Default::default()
    };
    match client.request(Method::GET, url, options).await {
        Ok(response) => {
            let status = response.status().as_u16();
            if status == 404 {
                return Ok(json!({}));
            }
            if status != 200 {
                return Err(AppError::collector(format!(
                    "Get on Board returned {status} for {url}"
                )));
            }
            response.json::<Value>().await.map_err(|error| {
                AppError::collector(format!("Get on Board returned non-JSON for {url}: {error}"))
            })
        }
        Err(AppError::Status(status)) => Err(AppError::collector(format!(
            "Get on Board returned {status} for {url}"
        ))),
        Err(error) => Err(AppError::collector(format!(
            "Get on Board fetch failed for {url}: {error}"
        ))),
    }
}

async fn list_categories(client: &HttpClient) -> Result<Vec<String>> {
    let url = format!("{API_ROOT}/categories");
    let payload = request_json(client, &url).await?;
    let categories: Vec<String> = payload
        .get("data")
        .and_then(Value::as_array)
        .map(|entries| {
            entries
                .iter()
                .filter_map(Value::as_object)
                .filter_map(|entry| entry.get("id"))
                .filter(|value| is_truthy(value))
                .filter_map(|value| value_to_string(Some(value)))
                .collect()
        })
        .unwrap_or_default();
    if categories.is_empty() {
        return Err(AppError::collector(
            "Get on Board /categories returned no entries",
        ));
    }
    Ok(categories)
}

async fn fetch_lookup(
    client: &HttpClient,
    resource: &str,
) -> Result<HashMap<String, Map<String, Value>>> {
    let url = format!("{API_ROOT}/{resource}");
    let payload = request_json(client, &url).await?;
    let mut result = HashMap::new();
    if let Some(entries) = payload.get("data").and_then(Value::as_array) {
        for entry in entries {
            let Some(object) = entry.as_object() else {
                continue;
            };
            let id_value = object.get("id");
            if !id_value.map(is_truthy).unwrap_or(false) {
                continue;
            }
            let Some(id) = value_to_string(id_value) else {
                continue;
            };
            let attributes = object
                .get("attributes")
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default();
            result.insert(id, attributes);
        }
    }
    Ok(result)
}

async fn fetch_category_items(client: &HttpClient, slug: &str) -> Result<Vec<Value>> {
    let mut items = Vec::new();
    let mut page: i64 = 1;
    loop {
        let url = format!("{API_ROOT}/categories/{slug}/jobs?per_page={PER_PAGE}&page={page}");
        let payload = request_json(client, &url).await?;
        if let Some(data) = payload.get("data").and_then(Value::as_array) {
            items.extend(data.iter().cloned());
        }
        let total_pages = match payload
            .get("meta")
            .and_then(Value::as_object)
            .and_then(|meta| meta.get("total_pages"))
        {
            Some(value) if is_truthy(value) => value_to_i64(Some(value)).unwrap_or(page),
            _ => page,
        };
        if page >= total_pages {
            return Ok(items);
        }
        page += 1;
    }
}

async fn resolve_companies(
    client: &HttpClient,
    ids: Vec<String>,
) -> Result<HashMap<String, String>> {
    let mut result = HashMap::new();
    for chunk in ids.chunks(MAX_CONCURRENCY) {
        let futures = chunk.iter().map(|id| {
            let client = HttpClient::clone(client);
            let id = id.clone();
            async move {
                let name = fetch_company_name(&client, &id).await;
                (id, name)
            }
        });
        let resolved = join_all(futures).await;
        for (id, name) in resolved {
            result.insert(id, name?);
        }
    }
    Ok(result)
}

async fn fetch_company_name(client: &HttpClient, company_id: &str) -> Result<String> {
    let url = format!("{API_ROOT}/companies/{company_id}");
    let payload = request_json(client, &url).await?;
    let name = payload
        .get("data")
        .and_then(Value::as_object)
        .and_then(|data| data.get("attributes"))
        .and_then(Value::as_object)
        .and_then(|attributes| attributes.get("name"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    if name.is_empty() {
        Ok(company_id.to_string())
    } else {
        Ok(name.to_string())
    }
}

async fn resolve_cities(
    client: &HttpClient,
    ids: Vec<String>,
) -> Result<HashMap<String, CityInfo>> {
    let mut result = HashMap::new();
    for chunk in ids.chunks(MAX_CONCURRENCY) {
        let futures = chunk.iter().map(|id| {
            let client = HttpClient::clone(client);
            let id = id.clone();
            async move {
                let city = fetch_city(&client, &id).await;
                (id, city)
            }
        });
        let resolved = join_all(futures).await;
        for (id, city) in resolved {
            result.insert(id, city?);
        }
    }
    Ok(result)
}

async fn fetch_city(client: &HttpClient, city_id: &str) -> Result<CityInfo> {
    let url = format!("{API_ROOT}/cities/{city_id}");
    let payload = request_json(client, &url).await?;
    let attributes = payload
        .get("data")
        .and_then(Value::as_object)
        .and_then(|data| data.get("attributes"))
        .and_then(Value::as_object);
    let name = attributes
        .and_then(|attributes| attributes.get("name"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let country = attributes
        .and_then(|attributes| attributes.get("country"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    Ok(CityInfo { name, country })
}

fn build_job(
    item: &Value,
    companies: &HashMap<String, String>,
    cities: &HashMap<String, CityInfo>,
    modalities: &HashMap<String, Map<String, Value>>,
) -> Option<Job> {
    let item_object = item.as_object()?;
    let ats_id = item_object
        .get("id")
        .and_then(|value| truthy_scalar(Some(value)))
        .unwrap_or_default();
    if ats_id.is_empty() {
        return None;
    }
    let attributes = item_object.get("attributes").and_then(Value::as_object);

    let title_raw = attributes
        .and_then(|attributes| attributes.get("title"))
        .filter(|value| is_truthy(value))
        .and_then(|value| value_to_string(Some(value)))
        .unwrap_or_else(|| "Untitled".to_string());
    let title = strip_html(&title_raw);

    let company_id = attributes
        .and_then(|attributes| attributes.get("company"))
        .and_then(Value::as_object)
        .and_then(|company| company.get("data"))
        .and_then(Value::as_object)
        .and_then(|data| data.get("id"))
        .and_then(|value| truthy_scalar(Some(value)))
        .unwrap_or_default();
    let company = if company_id.is_empty() {
        "Unknown".to_string()
    } else {
        companies
            .get(&company_id)
            .cloned()
            .unwrap_or_else(|| company_id.clone())
    };

    let mut location = None;
    let mut city_handled = false;
    if let Some(refs) = attributes
        .and_then(|attributes| attributes.get("location_cities"))
        .and_then(Value::as_object)
        .and_then(|location_cities| location_cities.get("data"))
        .and_then(Value::as_array)
    {
        if !refs.is_empty() {
            if let Some(first) = refs.first().and_then(Value::as_object) {
                let city_id = first
                    .get("id")
                    .and_then(|value| truthy_scalar(Some(value)))
                    .unwrap_or_default();
                if !city_id.is_empty() {
                    city_handled = true;
                    if let Some(city) = cities.get(&city_id) {
                        let name = city.name.as_str();
                        let country = city.country.as_str();
                        if !name.is_empty() && !country.is_empty() {
                            location = Some(format!("{name}, {country}"));
                        } else if !name.is_empty() {
                            location = Some(name.to_string());
                        } else if !country.is_empty() {
                            location = Some(country.to_string());
                        } else {
                            location = Some(String::new());
                        }
                    } else {
                        location = Some(String::new());
                    }
                }
            }
        }
    }
    if !city_handled {
        if let Some(Value::Array(countries)) =
            attributes.and_then(|attributes| attributes.get("countries"))
        {
            if !countries.is_empty() {
                let cleaned: Vec<&str> = countries
                    .iter()
                    .filter_map(Value::as_str)
                    .filter(|value| !value.trim().is_empty())
                    .collect();
                if !cleaned.is_empty() {
                    location = Some(
                        cleaned
                            .iter()
                            .take(3)
                            .copied()
                            .collect::<Vec<_>>()
                            .join(", "),
                    );
                }
            }
        }
    }

    let modality_id = attributes
        .and_then(|attributes| attributes.get("modality"))
        .and_then(Value::as_object)
        .and_then(|modality| modality.get("data"))
        .and_then(Value::as_object)
        .and_then(|data| data.get("id"))
        .and_then(|value| truthy_scalar(Some(value)))
        .unwrap_or_default();
    let employment_type = if modality_id.is_empty() {
        None
    } else {
        modalities
            .get(&modality_id)
            .and_then(|attributes| attributes.get("locale_key"))
            .and_then(Value::as_str)
            .map(|value| value.to_lowercase())
            .and_then(|key| match key.as_str() {
                "full_time" => Some(EmploymentType::FullTime.as_str().to_string()),
                "part_time" => Some(EmploymentType::PartTime.as_str().to_string()),
                "freelance" => Some(EmploymentType::Contract.as_str().to_string()),
                "internship" => Some(EmploymentType::Intern.as_str().to_string()),
                "temporary" => Some(EmploymentType::Temporary.as_str().to_string()),
                _ => None,
            })
    };

    let description = truncate_chars(&strip_html(&concat_descriptions(attributes)), 25_000);
    let salary_min =
        to_float_positive(attributes.and_then(|attributes| attributes.get("min_salary")));
    let salary_max =
        to_float_positive(attributes.and_then(|attributes| attributes.get("max_salary")));
    let salary_currency = if salary_min.is_some() || salary_max.is_some() {
        Some("USD".to_string())
    } else {
        None
    };

    let url = item_object
        .get("links")
        .and_then(Value::as_object)
        .and_then(|links| links.get("public_url"))
        .filter(|value| is_truthy(value))
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| format!("https://www.getonbrd.com/jobs/{ats_id}"));

    let mut raw = Map::new();
    if let Some(attributes) = attributes {
        for key in [
            "category_name",
            "lang",
            "perks",
            "remote_modality",
            "remote_zone",
            "applications_count",
        ] {
            if let Some(value) = attributes.get(key) {
                let excluded = matches!(value, Value::Null)
                    || matches!(value, Value::String(text) if text.is_empty())
                    || matches!(value, Value::Array(items) if items.is_empty());
                if !excluded {
                    raw.insert(key.to_string(), value.clone());
                }
            }
        }
    }

    let department = match attributes.and_then(|attributes| attributes.get("category_name")) {
        Some(Value::String(text)) => Some(text.clone()),
        Some(Value::Null) | None => None,
        Some(value) => value_to_string(Some(value)),
    };
    let is_remote = Some(
        attributes
            .and_then(|attributes| attributes.get("remote"))
            .map(is_truthy)
            .unwrap_or(false),
    );
    let posted_at = unix_to_dt(attributes.and_then(|attributes| attributes.get("published_at")));

    let mut job = Job::new(url, title, company, AtsType::Getonbrd, Some(ats_id));
    job.location = location;
    job.is_remote = is_remote;
    job.salary_currency = salary_currency;
    job.salary_period = Some("MONTH".to_string());
    job.salary_min = salary_min;
    job.salary_max = salary_max;
    job.employment_type = employment_type;
    job.department = department;
    job.description = Some(description);
    job.posted_at = posted_at;
    if !raw.is_empty() {
        job.raw = Some(Value::Object(raw));
    }
    Some(job)
}

fn concat_descriptions(attributes: Option<&Map<String, Value>>) -> String {
    let mut parts = Vec::new();
    if let Some(attributes) = attributes {
        for key in [
            "projects",
            "functions",
            "description",
            "desirable",
            "benefits",
        ] {
            if let Some(Value::String(value)) = attributes.get(key) {
                if !value.trim().is_empty() {
                    parts.push(value.clone());
                }
            }
        }
    }
    parts.join("\n\n")
}

fn to_float_positive(value: Option<&Value>) -> Option<f64> {
    match value? {
        Value::Number(number) => number.as_f64().filter(|value| *value > 0.0),
        Value::Bool(flag) => {
            if *flag {
                Some(1.0)
            } else {
                None
            }
        }
        _ => None,
    }
}

fn unix_to_dt(value: Option<&Value>) -> Option<String> {
    let seconds = match value? {
        Value::Number(number) => number
            .as_i64()
            .or_else(|| number.as_f64().map(|value| value as i64))?,
        Value::String(text) => text.trim().parse::<i64>().ok()?,
        Value::Bool(flag) => {
            if *flag {
                1
            } else {
                0
            }
        }
        _ => return None,
    };
    if seconds <= 0 {
        return None;
    }
    chrono::DateTime::<chrono::Utc>::from_timestamp(seconds, 0)
        .map(|dt| dt.to_rfc3339_opts(chrono::SecondsFormat::Secs, false))
}

fn value_to_i64(value: Option<&Value>) -> Option<i64> {
    match value? {
        Value::Number(number) => number
            .as_i64()
            .or_else(|| number.as_f64().map(|value| value as i64)),
        Value::String(text) => text.trim().parse::<i64>().ok(),
        Value::Bool(flag) => Some(if *flag { 1 } else { 0 }),
        _ => None,
    }
}

fn truthy_scalar(value: Option<&Value>) -> Option<String> {
    let value = value?;
    if !is_truthy(value) {
        return None;
    }
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        Value::Bool(_) => Some("True".to_string()),
        _ => None,
    }
}

fn is_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::Number(number) => number.as_f64().map(|value| value != 0.0).unwrap_or(true),
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(map) => !map.is_empty(),
    }
}
