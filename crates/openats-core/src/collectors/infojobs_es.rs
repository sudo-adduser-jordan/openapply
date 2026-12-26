use async_trait::async_trait;
use serde_json::{Map, Value};
use std::collections::HashSet;

use crate::collectors::helpers::parse_iso_datetime;
use crate::collectors::{Collector, CollectorContext};
use crate::error::{AppError, Result};
use crate::http::{HttpClient, RequestOptions};
use crate::models::{AtsType, EmploymentType, Job};

const API_ROOT: &str = "https://www.infojobs.net";
const LISTING_URL: &str = "https://www.infojobs.net/ofertas-trabajo";
const DEFAULT_MAX_PAGES: usize = 3500;
const MAX_RETRIES: u32 = 3;
const RETRY_BASE_DELAY: f64 = 1.5;

const CONTRACT_TYPE_MAP: &[(&str, EmploymentType)] = &[
    ("Contrato indefinido", EmploymentType::FullTime),
    ("Indefinido", EmploymentType::FullTime),
    (
        "Contrato de duración determinada",
        EmploymentType::Temporary,
    ),
    ("Duración determinada", EmploymentType::Temporary),
    ("Contrato fijo discontinuo", EmploymentType::Temporary),
    ("Fijo discontinuo", EmploymentType::Temporary),
    ("Contrato de prácticas", EmploymentType::Intern),
    ("Prácticas", EmploymentType::Intern),
    ("Becario", EmploymentType::Intern),
    ("De formación", EmploymentType::Intern),
    ("Contrato formativo", EmploymentType::Intern),
    ("Contrato autónomo", EmploymentType::Contract),
    ("Autónomo", EmploymentType::Contract),
    ("Otros contratos", EmploymentType::Contract),
    ("Otro tipo de contrato", EmploymentType::Contract),
    ("A tiempo parcial", EmploymentType::PartTime),
];

const REMOTE_TELEWORKING: &[&str] = &["Remoto", "100% remoto", "Teletrabajo", "Remote"];
const ONSITE_TELEWORKING: &[&str] = &["Presencial", "Híbrido", "Hybrid", "Mixto"];

const INITIAL_PROPS_MARKER: &str = "window.__INITIAL_PROPS__";
const JSON_PARSE_OPEN: &str = "JSON.parse(";

#[derive(Debug, Clone, Copy, Default)]
pub struct InfoJobsSpainCollector;

pub fn create() -> Box<dyn Collector> {
    Box::new(InfoJobsSpainCollector)
}

fn decode_js_string_literal(literal: &str) -> std::result::Result<String, String> {
    let chars: Vec<char> = literal.chars().collect();
    if chars.len() < 2 {
        return Err("not a quoted string".to_string());
    }
    let quote = chars[0];
    if (quote != '"' && quote != '\'') || *chars.last().unwrap() != quote {
        return Err("not a quoted string".to_string());
    }
    let end = chars.len() - 1;
    let mut out = String::new();
    let mut i = 1usize;
    while i < end {
        let c = chars[i];
        if c != '\\' {
            out.push(c);
            i += 1;
            continue;
        }
        i += 1;
        if i >= end {
            return Err("unterminated escape".to_string());
        }
        let esc = chars[i];
        if esc == 'u' {
            let mut code: u32 = 0;
            for k in 1..=4 {
                let digit = chars
                    .get(i + k)
                    .and_then(|ch| ch.to_digit(16))
                    .ok_or_else(|| "invalid unicode escape".to_string())?;
                code = code * 16 + digit;
            }
            if (0xD800..=0xDBFF).contains(&code)
                && i + 10 < chars.len()
                && chars[i + 5] == '\\'
                && chars[i + 6] == 'u'
            {
                let mut low: u32 = 0;
                let mut ok = true;
                for k in 7..=10 {
                    match chars.get(i + k).and_then(|ch| ch.to_digit(16)) {
                        Some(digit) => low = low * 16 + digit,
                        None => {
                            ok = false;
                            break;
                        }
                    }
                }
                if ok && (0xDC00..=0xDFFF).contains(&low) {
                    let combined = 0x10000 + ((code - 0xD800) << 10) + (low - 0xDC00);
                    out.push(char::from_u32(combined).unwrap_or('\u{FFFD}'));
                    i += 11;
                    continue;
                }
            }
            out.push(char::from_u32(code).unwrap_or('\u{FFFD}'));
            i += 5;
            continue;
        }
        let decoded = match esc {
            '"' => '"',
            '\'' => '\'',
            '\\' => '\\',
            '/' => '/',
            'b' => '\u{8}',
            'f' => '\u{c}',
            'n' => '\n',
            'r' => '\r',
            't' => '\t',
            other => other,
        };
        out.push(decoded);
        i += 1;
    }
    Ok(out)
}

fn extract_initial_props(html_text: &str) -> Result<Value> {
    let idx = html_text.find(INITIAL_PROPS_MARKER).ok_or_else(|| {
        AppError::Collector(
            "InfoJobs Spain: __INITIAL_PROPS__ not found — likely captcha-gated. Verify httpcloak is up to date.".to_string(),
        )
    })?;
    let rest = &html_text[idx..];
    let start = rest.find(JSON_PARSE_OPEN).ok_or_else(|| {
        AppError::Collector(
            "InfoJobs Spain: __INITIAL_PROPS__ marker found but JSON.parse(...) wrapper is missing — site shape changed.".to_string(),
        )
    })?;
    let bytes = rest.as_bytes();
    let mut j = start + JSON_PARSE_OPEN.len();
    while j < bytes.len() {
        let ch = rest[j..].chars().next().unwrap();
        if ch.is_whitespace() {
            j += ch.len_utf8();
        } else {
            break;
        }
    }
    if j >= bytes.len() || (bytes[j] != b'"' && bytes[j] != b'\'') {
        return Err(AppError::Collector(
            "InfoJobs Spain: JSON.parse argument is not a string literal — site shape changed."
                .to_string(),
        ));
    }
    let quote = bytes[j];
    let mut i = j + 1;
    while i < bytes.len() {
        let c = bytes[i];
        if c == b'\\' {
            i += 2;
            continue;
        }
        if c == quote {
            break;
        }
        i += 1;
    }
    if i >= bytes.len() {
        return Err(AppError::Collector(
            "InfoJobs Spain: unterminated JSON.parse string literal.".to_string(),
        ));
    }
    let quoted = &rest[j..=i];
    let inner = decode_js_string_literal(quoted).map_err(|msg| {
        AppError::Collector(format!(
            "InfoJobs Spain: __INITIAL_PROPS__ failed to parse: {msg}"
        ))
    })?;
    let data: Value = serde_json::from_str(&inner).map_err(|e| {
        AppError::Collector(format!(
            "InfoJobs Spain: __INITIAL_PROPS__ failed to parse: {e}"
        ))
    })?;
    if !data.is_object() {
        return Err(AppError::Collector(
            "InfoJobs Spain: __INITIAL_PROPS__ did not decode to an object.".to_string(),
        ));
    }
    Ok(data)
}

fn page_url(listing_url: &str, page: usize) -> String {
    match url::Url::parse(listing_url) {
        Ok(mut parsed) => {
            let pairs: Vec<(String, String)> = parsed
                .query_pairs()
                .filter(|pair| {
                    let key: &str = &pair.0;
                    key != "page"
                })
                .map(|(k, v)| (k.into_owned(), v.into_owned()))
                .collect();
            let mut serializer = url::form_urlencoded::Serializer::new(String::new());
            for (key, value) in pairs {
                serializer.append_pair(&key, &value);
            }
            serializer.append_pair("page", &page.to_string());
            parsed.set_query(Some(&serializer.finish()));
            parsed.to_string()
        }
        Err(_) => {
            if listing_url.contains('?') {
                format!("{listing_url}&page={page}")
            } else {
                format!("{listing_url}?page={page}")
            }
        }
    }
}

fn absolutize_link(link: &str) -> String {
    let link = link.trim();
    if let Some(rest) = link.strip_prefix("//") {
        return format!("https://{rest}");
    }
    if link.starts_with('/') {
        return format!("{API_ROOT}{link}");
    }
    if link.starts_with("http://") || link.starts_with("https://") {
        return link.to_string();
    }
    format!("{API_ROOT}/{}", link.trim_start_matches('/'))
}

fn infer_remote(teleworking: Option<&Value>) -> Option<bool> {
    let value = teleworking?.as_str()?;
    if value.is_empty() {
        return None;
    }
    if REMOTE_TELEWORKING.contains(&value) {
        return Some(true);
    }
    if ONSITE_TELEWORKING.contains(&value) {
        return Some(false);
    }
    None
}

fn parse_published_at(raw: Option<&Value>) -> Option<String> {
    let value = raw?.as_str()?;
    if value.is_empty() {
        return None;
    }
    parse_iso_datetime(Some(value))
}

fn fmt_amount(value: f64) -> String {
    if value == value.trunc() {
        let int_value = value.trunc() as i64;
        let digits = int_value.to_string();
        let len = digits.len();
        let mut out = String::new();
        for (idx, ch) in digits.chars().enumerate() {
            if idx > 0 && (len - idx) % 3 == 0 {
                out.push('.');
            }
            out.push(ch);
        }
        out
    } else {
        format!("{value:.2}")
    }
}

fn parse_salary(
    raw: Option<&Value>,
) -> (
    Option<f64>,
    Option<f64>,
    Option<String>,
    Option<String>,
    Option<String>,
) {
    let Some(obj) = raw.and_then(Value::as_object) else {
        return (None, None, None, None, None);
    };
    let Some(range) = obj.get("range").and_then(Value::as_object) else {
        return (None, None, None, None, None);
    };
    let pos_float = |value: Option<&Value>| -> Option<f64> {
        match value? {
            Value::Number(n) => n.as_f64().filter(|v| *v > 0.0),
            _ => None,
        }
    };
    let smin = pos_float(range.get("min"));
    let smax = pos_float(range.get("max"));
    if smin.is_none() && smax.is_none() {
        return (None, None, None, None, None);
    }
    let currency = obj
        .get("currency")
        .and_then(Value::as_str)
        .filter(|s| s.chars().count() == 3)
        .map(str::to_string);
    let period = obj
        .get("period")
        .and_then(Value::as_str)
        .and_then(|p| match p {
            "MONTH" => Some("MONTH".to_string()),
            "YEAR" => Some("YEAR".to_string()),
            "HOUR" => Some("HOUR".to_string()),
            "WEEK" => Some("WEEK".to_string()),
            "DAY" => Some("DAY".to_string()),
            _ => None,
        });

    let mut parts: Vec<String> = Vec::new();
    match (smin, smax) {
        (Some(lo), Some(hi)) => {
            parts.push(format!("{} - {}", fmt_amount(lo), fmt_amount(hi)));
        }
        (Some(lo), None) => {
            parts.push(format!("desde {}", fmt_amount(lo)));
        }
        (None, Some(hi)) => {
            parts.push(format!("hasta {}", fmt_amount(hi)));
        }
        _ => {}
    }
    if let Some(currency) = &currency {
        if currency == "EUR" {
            parts.push("€".to_string());
        } else {
            parts.push(currency.clone());
        }
    }
    if let Some(period) = &period {
        let suffix = match period.as_str() {
            "MONTH" => Some("/ mes"),
            "YEAR" => Some("/ año"),
            "HOUR" => Some("/ hora"),
            "WEEK" => Some("/ semana"),
            "DAY" => Some("/ día"),
            _ => None,
        };
        if let Some(suffix) = suffix {
            parts.push(suffix.to_string());
        }
    }
    let summary = if parts.is_empty() {
        None
    } else {
        Some(parts.join(" "))
    };
    (smin, smax, currency, period, summary)
}

fn map_contract_type(raw: Option<&Value>) -> Option<String> {
    let value = raw?.as_str()?;
    CONTRACT_TYPE_MAP
        .iter()
        .find(|entry| entry.0 == value)
        .map(|entry| entry.1.as_str().to_string())
}

fn parse_offer(offer: &Map<String, Value>) -> Option<Job> {
    let code = offer
        .get("code")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())?;
    let title_raw = offer
        .get("title")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())?;
    let link = offer
        .get("link")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())?;

    let url = absolutize_link(link);
    let company = offer
        .get("companyName")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let company = if company.is_empty() {
        "Empresa confidencial".to_string()
    } else {
        company
    };

    let location = match offer.get("city") {
        Some(Value::String(s)) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_string())
            }
        }
        _ => None,
    };

    let contract_type_raw = offer.get("contractType");
    let employment_type = map_contract_type(contract_type_raw);

    let teleworking_raw = offer.get("teleworking");
    let is_remote = infer_remote(teleworking_raw);

    let (salary_min, salary_max, salary_currency, salary_period, salary_summary) =
        parse_salary(offer.get("salary"));
    let posted_at = parse_published_at(offer.get("publishedAt"));

    let description = match offer.get("description") {
        Some(Value::String(s)) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_string())
            }
        }
        _ => None,
    };

    let mut raw = Map::new();
    if let Some(Value::String(workday)) = offer.get("workday") {
        if !workday.is_empty() {
            raw.insert("workday".to_string(), Value::String(workday.clone()));
        }
    }
    if let Some(Value::String(teleworking)) = teleworking_raw {
        if !teleworking.is_empty() {
            raw.insert("modality".to_string(), Value::String(teleworking.clone()));
        }
    }
    if let Some(Value::String(contract_type)) = contract_type_raw {
        if !contract_type.is_empty() {
            raw.insert(
                "contract_type".to_string(),
                Value::String(contract_type.clone()),
            );
        }
    }
    if let Some(Value::String(company_link)) = offer.get("companyLink") {
        if !company_link.is_empty() {
            raw.insert(
                "company_link".to_string(),
                Value::String(company_link.clone()),
            );
        }
    }
    if matches!(offer.get("executive"), Some(Value::Bool(true))) {
        raw.insert("executive".to_string(), Value::Bool(true));
    }

    let mut job = Job::new(
        url,
        title_raw.trim(),
        company,
        AtsType::InfojobsEs,
        Some(code.to_string()),
    );
    job.location = location;
    job.country_iso = Some("ES".to_string());
    job.is_remote = is_remote;
    job.salary_currency = salary_currency;
    job.salary_period = salary_period;
    job.salary_summary = salary_summary;
    job.salary_min = salary_min;
    job.salary_max = salary_max;
    job.employment_type = employment_type;
    job.description = description;
    job.posted_at = posted_at;
    job.language = Some("es".to_string());
    job.raw = if raw.is_empty() {
        None
    } else {
        Some(Value::Object(raw))
    };
    Some(job)
}

async fn fetch_page(client: &HttpClient, listing_url: &str, page: usize) -> Result<Value> {
    let url = page_url(listing_url, page);
    let response = match client
        .request(
            reqwest::Method::GET,
            &url,
            RequestOptions {
                max_retries: MAX_RETRIES,
                retry_base_delay: RETRY_BASE_DELAY,
                retryable_statuses: vec![403, 429],
                ..Default::default()
            },
        )
        .await
    {
        Ok(response) => response,
        Err(AppError::Status(status)) => {
            return Err(AppError::Collector(format!(
                "InfoJobs Spain returned {status} for {url}"
            )));
        }
        Err(err) => return Err(err),
    };
    let text = response.text().await?;
    extract_initial_props(&text)
}

#[async_trait]
impl Collector for InfoJobsSpainCollector {
    fn ats(&self) -> AtsType {
        AtsType::InfojobsEs
    }

    async fn fetch(&self, ctx: &CollectorContext) -> Result<Vec<Job>> {
        let mut seen: HashSet<String> = HashSet::new();
        let mut jobs: Vec<Job> = Vec::new();
        let mut total_elements: Option<i64> = None;
        let mut consecutive_empty = 0usize;
        let mut page = 1usize;

        while page <= DEFAULT_MAX_PAGES && consecutive_empty < 3 {
            let payload = match fetch_page(&ctx.client, LISTING_URL, page).await {
                Ok(payload) => payload,
                Err(err) => {
                    if page == 1 {
                        return Err(err);
                    }
                    break;
                }
            };
            let offers = payload
                .get("offers")
                .and_then(Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            if total_elements.is_none() {
                if let Some(overview) = payload.get("overview").and_then(Value::as_object) {
                    if let Some(te) = overview.get("totalElements").and_then(Value::as_i64) {
                        if te >= 0 {
                            total_elements = Some(te);
                        }
                    }
                }
            }
            let mut new_count = 0usize;
            for offer in offers {
                let Some(obj) = offer.as_object() else {
                    continue;
                };
                let Some(job) = parse_offer(obj) else {
                    continue;
                };
                let Some(ats_id) = job.ats_id.clone() else {
                    continue;
                };
                if seen.contains(&ats_id) {
                    continue;
                }
                seen.insert(ats_id);
                jobs.push(job);
                new_count += 1;
            }
            if offers.is_empty() || new_count == 0 {
                consecutive_empty += 1;
            } else {
                consecutive_empty = 0;
            }
            if let Some(total) = total_elements {
                if jobs.len() as i64 >= total {
                    break;
                }
            }
            page += 1;
        }
        Ok(jobs)
    }
}
