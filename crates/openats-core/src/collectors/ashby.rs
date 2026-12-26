use async_trait::async_trait;
use serde_json::{Map, Value};

use crate::collectors::helpers::{as_f64, parse_iso_datetime, value_to_string};
use crate::collectors::{Collector, CollectorContext};
use crate::error::Result;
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
        let payload: Value = ctx.client.get_json(&url).await?;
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
                .get("collectableCompensationSalarySummary")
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
    let location = item
        .get("location")
        .and_then(|value| value_to_string(Some(value)));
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
    job.is_remote = is_remote;
    job.description = description;
    job.employment_type = employment_type;
    job.department = department;
    job.salary_currency = salary_currency;
    job.salary_period = salary_period;
    job.salary_summary = summary;
    job.salary_min = salary_min;
    job.salary_max = salary_max;
    job.posted_at = posted_at;
    job.raw = raw_value;
    Some(job)
}
