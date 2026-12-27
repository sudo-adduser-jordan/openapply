use async_trait::async_trait;
use serde_json::{Map, Value};

use crate::collectors::helpers::{as_f64, parse_iso_datetime, value_to_string};
use crate::collectors::{Collector, CollectorContext};
use crate::error::{AppError, Result};
use crate::models::{AtsType, EmploymentType, Job, SalaryPeriod};

#[derive(Debug, Clone, Copy)]
pub struct AshbyCollector;

pub fn create() -> Box<dyn Collector> {
    Box::new(AshbyCollector)
}

const INTERVAL_MAP: &[(&str, SalaryPeriod)] = &[
    ("HOURLY", SalaryPeriod::Hour),
    ("DAILY", SalaryPeriod::Day),
    ("WEEKLY", SalaryPeriod::Week),
    ("MONTHLY", SalaryPeriod::Month),
    ("ANNUALLY", SalaryPeriod::Year),
    ("YEARLY", SalaryPeriod::Year),
    ("1 YEAR", SalaryPeriod::Year),
    ("1 MONTH", SalaryPeriod::Month),
    ("1 WEEK", SalaryPeriod::Week),
    ("1 DAY", SalaryPeriod::Day),
    ("1 HOUR", SalaryPeriod::Hour),
];

const EMPLOYMENT_MAP: &[(&str, EmploymentType)] = &[
    ("FULLTIME", EmploymentType::FullTime),
    ("FULL_TIME", EmploymentType::FullTime),
    ("PARTTIME", EmploymentType::PartTime),
    ("PART_TIME", EmploymentType::PartTime),
    ("CONTRACT", EmploymentType::Contract),
    ("INTERNSHIP", EmploymentType::Intern),
    ("INTERN", EmploymentType::Intern),
    ("TEMPORARY", EmploymentType::Temporary),
];

#[async_trait]
impl Collector for AshbyCollector {
    fn ats(&self) -> AtsType {
        AtsType::Ashby
    }

    async fn fetch(&self, ctx: &CollectorContext) -> Result<Vec<Job>> {
        let url = format!(
            "https://api.ashbyhq.com/posting-api/job-board/{}?includeCompensation=true",
            ctx.company.slug
        );
        let payload: Value = match ctx.client.get_json(&url).await {
            Ok(payload) => payload,
            Err(AppError::CompanyNotFound(_)) => return fetch_embed(ctx).await,
            Err(error) => return Err(error),
        };
        let mut jobs = Vec::new();
        if let Some(items) = payload.get("jobs").and_then(Value::as_array) {
            for item in items {
                if let Some(job) = parse_job(ctx, item) {
                    jobs.push(job);
                }
            }
        }
        Ok(jobs)
    }
}

fn parse_app_data(html: &str) -> Option<Value> {
    let marker = html.find("window.__appData")?;
    let rest = &html[marker..];
    let start = rest.find('{')?;
    let mut stream = serde_json::Deserializer::from_str(&rest[start..]).into_iter::<Value>();
    stream.next()?.ok()
}

async fn fetch_embed(ctx: &CollectorContext) -> Result<Vec<Job>> {
    let board_url = format!("https://jobs.ashbyhq.com/{}", ctx.company.slug);
    let embed_url = format!("{board_url}?embed=js");
    let html = ctx.client.get_text(&embed_url).await?;
    let data = parse_app_data(&html).ok_or_else(|| {
        AppError::collector(format!(
            "Ashby ({}) embed page has no readable app data",
            ctx.company.slug
        ))
    })?;
    let board = data
        .get("jobBoard")
        .and_then(Value::as_object)
        .ok_or_else(|| {
            AppError::not_found(format!(
                "Ashby ({}) has no public job board",
                ctx.company.slug
            ))
        })?;
    let postings = board
        .get("jobPostings")
        .and_then(Value::as_array)
        .ok_or_else(|| {
            AppError::collector(format!(
                "Ashby ({}) hosted board has an unreadable listing",
                ctx.company.slug
            ))
        })?;
    let mut jobs = Vec::new();
    for posting in postings {
        let Some(object) = posting.as_object() else {
            continue;
        };
        let Some(id) = object.get("id").and_then(|v| value_to_string(Some(v))) else {
            continue;
        };
        let Some(title) = object.get("title").and_then(|v| value_to_string(Some(v))) else {
            continue;
        };
        if id.trim().is_empty() || title.trim().is_empty() {
            continue;
        }
        let mut synthetic = Map::new();
        synthetic.insert("id".to_string(), Value::String(id.clone()));
        synthetic.insert("title".to_string(), Value::String(title));
        if let Some(location) = object.get("locationName").filter(|v| is_truthy(v)) {
            synthetic.insert("location".to_string(), location.clone());
        }
        for key in ["employmentType", "workplaceType"] {
            if let Some(value) = object.get(key).filter(|v| is_truthy(v)) {
                synthetic.insert(key.to_string(), value.clone());
            }
        }
        synthetic.insert(
            "jobUrl".to_string(),
            Value::String(format!("{board_url}/{id}?embed=js")),
        );
        let mut compensation = Map::new();
        for key in [
            "compensationTierSummary",
            "scrapeableCompensationSalarySummary",
        ] {
            if let Some(value) = object.get(key).filter(|v| is_truthy(v)) {
                compensation.insert(key.to_string(), value.clone());
            }
        }
        if let Some(tiers) = object.get("compensationTiers").filter(|v| is_truthy(v)) {
            compensation.insert("compensationTiers".to_string(), tiers.clone());
        }
        if !compensation.is_empty() {
            synthetic.insert("compensation".to_string(), Value::Object(compensation));
        }
        if let Some(job) = parse_job(ctx, &Value::Object(synthetic)) {
            jobs.push(job);
        }
    }
    Ok(jobs)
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

fn pick_truthy_string(value: Option<&Value>) -> Option<String> {
    let value = value?;
    if !is_truthy(value) {
        return None;
    }
    value_to_string(Some(value))
}

fn parse_comp(
    comp: &Map<String, Value>,
) -> (Option<f64>, Option<f64>, Option<String>, Option<String>) {
    if comp.is_empty() {
        return (None, None, None, None);
    }
    let Some(tiers) = comp.get("compensationTiers").and_then(Value::as_array) else {
        return (None, None, None, None);
    };
    for tier in tiers {
        let Some(tier_object) = tier.as_object() else {
            continue;
        };
        let Some(components) = tier_object.get("components").and_then(Value::as_array) else {
            continue;
        };
        for component in components {
            let Some(object) = component.as_object() else {
                continue;
            };
            if object.get("compensationType").and_then(Value::as_str) != Some("Salary") {
                continue;
            }
            let interval = object.get("interval").and_then(Value::as_str).unwrap_or("");
            let mut period = SalaryPeriod::Year;
            for &(key, mapped) in INTERVAL_MAP {
                if key == interval {
                    period = mapped;
                    break;
                }
            }
            let min = object.get("minValue").and_then(|value| as_f64(Some(value)));
            let max = object.get("maxValue").and_then(|value| as_f64(Some(value)));
            let currency = object
                .get("currencyCode")
                .and_then(|value| value_to_string(Some(value)));
            return (min, max, currency, Some(period.as_str().to_string()));
        }
    }
    (None, None, None, None)
}

fn map_employment_type(value: Option<&Value>) -> Option<&'static str> {
    let raw = value?.as_str()?.to_uppercase();
    for &(key, mapped) in EMPLOYMENT_MAP {
        if key == raw.as_str() {
            return Some(mapped.as_str());
        }
    }
    None
}

fn parse_job(ctx: &CollectorContext, item: &Value) -> Option<Job> {
    if !item.is_object() {
        return None;
    }

    let comp_value = item.get("compensation");
    let comp = comp_value.and_then(Value::as_object);
    let comp_nonempty = comp.map(|value| !value.is_empty()).unwrap_or(false);

    let summary = comp.and_then(|value| {
        let first = value.get("compensationTierSummary");
        let chosen = match first {
            Some(candidate) if is_truthy(candidate) => Some(candidate),
            _ => value
                .get("scrapeableCompensationSalarySummary")
                .filter(|candidate| is_truthy(candidate)),
        };
        chosen.and_then(|candidate| value_to_string(Some(candidate)))
    });

    let (salary_min, salary_max, salary_currency, salary_period) = match comp {
        Some(value) => parse_comp(value),
        None => (None, None, None, None),
    };

    let employment_type = map_employment_type(item.get("employmentType")).map(str::to_string);

    let is_remote = match item.get("isRemote") {
        Some(Value::Bool(flag)) => Some(*flag),
        _ => {
            let mut result = None;
            if let Some(workplace) = item.get("workplaceType").and_then(Value::as_str) {
                let norm = workplace
                    .trim()
                    .to_lowercase()
                    .replace('-', "")
                    .replace(' ', "");
                if norm == "remote" {
                    result = Some(true);
                } else if matches!(norm.as_str(), "onsite" | "inperson" | "office") {
                    result = Some(false);
                }
            }
            result
        }
    };

    let description = pick_truthy_string(item.get("descriptionHtml"))
        .or_else(|| pick_truthy_string(item.get("descriptionPlain")));

    let mut raw = Map::new();
    if let Some(value) = item.get("department") {
        if is_truthy(value) {
            raw.insert("department".to_string(), value.clone());
        }
    }
    if let Some(value) = item.get("team") {
        if is_truthy(value) {
            raw.insert("team".to_string(), value.clone());
        }
    }
    if let Some(value) = item.get("secondaryLocations") {
        if is_truthy(value) {
            let mut locations = Vec::new();
            if let Some(items) = value.as_array() {
                for location in items {
                    let Some(object) = location.as_object() else {
                        continue;
                    };
                    if let Some(place) = object.get("location") {
                        if is_truthy(place) {
                            locations.push(place.clone());
                        }
                    }
                }
            }
            raw.insert("secondary_locations".to_string(), Value::Array(locations));
        }
    }
    if let Some(value) = item.get("address") {
        if is_truthy(value) {
            raw.insert("address".to_string(), value.clone());
        }
    }
    if let Some(value) = item.get("workplaceType") {
        if is_truthy(value) {
            raw.insert("workplace_type".to_string(), value.clone());
        }
    }
    if comp_nonempty {
        let tiers = comp
            .and_then(|value| value.get("compensationTiers"))
            .cloned()
            .unwrap_or(Value::Null);
        raw.insert("compensation_tiers".to_string(), tiers);
    }
    let raw_value = if raw.is_empty() {
        None
    } else {
        Some(Value::Object(raw))
    };

    let url = pick_truthy_string(item.get("jobUrl"))
        .or_else(|| pick_truthy_string(item.get("applyUrl")))
        .unwrap_or_default();
    let title = item
        .get("title")
        .and_then(|value| value_to_string(Some(value)))
        .unwrap_or_default();
    let ats_id = item
        .get("id")
        .and_then(|value| value_to_string(Some(value)))
        .unwrap_or_default();
    let primary_location = item
        .get("location")
        .and_then(|value| value_to_string(Some(value)));
    let mut locations: Vec<String> = Vec::new();
    if let Some(primary) = &primary_location {
        if !primary.trim().is_empty() {
            locations.push(primary.clone());
        }
    }
    if let Some(secondary) = item.get("secondaryLocations").and_then(Value::as_array) {
        for entry in secondary {
            if let Some(place) = entry
                .as_object()
                .and_then(|object| object.get("location"))
                .and_then(|value| value_to_string(Some(value)))
            {
                if !locations.iter().any(|existing| existing == &place) {
                    locations.push(place);
                }
            }
        }
    }
    let location = primary_location;
    let department = item
        .get("department")
        .and_then(Value::as_str)
        .map(str::to_string);
    let posted_at = parse_iso_datetime(item.get("publishedAt").and_then(Value::as_str));

    let mut job = Job::new(
        url,
        title,
        ctx.company.slug.clone(),
        AtsType::Ashby,
        Some(ats_id),
    );
    job.location = location;
    if !locations.is_empty() {
        job.locations = Some(locations);
    }
    job.is_remote = is_remote;
    job.description = description;
    job.employment_type = employment_type;
    job.department = department;
    job.team = item.get("team").and_then(Value::as_str).map(str::to_string);
    job.apply_url = item
        .get("applyUrl")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    job.workplace_type = item
        .get("workplaceType")
        .and_then(Value::as_str)
        .map(str::to_string);
    job.salary_currency = salary_currency;
    job.salary_period = salary_period;
    job.salary_summary = summary;
    job.salary_min = salary_min;
    job.salary_max = salary_max;
    job.posted_at = posted_at;
    job.raw = raw_value;
    Some(job)
}
