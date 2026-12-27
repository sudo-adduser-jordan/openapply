use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use async_trait::async_trait;
use quick_xml::events::Event;
use quick_xml::Reader;
use regex::Regex;
use reqwest::Method;
use serde_json::{Map, Value};

use crate::collectors::helpers::{parse_iso_datetime, strip_html, truncate_chars};
use crate::collectors::{Collector, CollectorContext};
use crate::error::{AppError, Result};
use crate::http::{header_map, RequestOptions};
use crate::models::{AtsType, EmploymentType, Job};

#[derive(Debug, Clone, Copy)]
pub struct SuccessFactorsCollector;

pub type SuccessfactorsCollector = SuccessFactorsCollector;

#[async_trait]
impl Collector for SuccessFactorsCollector {
    fn ats(&self) -> AtsType {
        AtsType::Successfactors
    }

    async fn fetch(&self, ctx: &CollectorContext) -> Result<Vec<Job>> {
        let (feed_url, legacy_company) = resolve_feed_target(ctx);
        let response = ctx
            .client
            .request(
                Method::GET,
                &feed_url,
                RequestOptions {
                    headers: header_map(&[
                        ("User-Agent", "Mozilla/5.0"),
                        ("Accept", "application/rss+xml, application/xml, text/xml"),
                    ]),
                    max_retries: 3,
                    retry_base_delay: 1.5,
                    ..Default::default()
                },
            )
            .await
            .map_err(|err| match err {
                AppError::CompanyNotFound(_) => {
                    AppError::not_found(format!("SuccessFactors RSS feed not found: {feed_url}"))
                }
                other => AppError::collector(format!(
                    "SuccessFactors fetch failed for {feed_url}: {other}"
                )),
            })?;
        let xml_text = response.text().await.map_err(|err| {
            AppError::collector(format!("SuccessFactors fetch failed for {feed_url}: {err}"))
        })?;
        if let Some(company_id) = legacy_company {
            return parse_legacy_feed(&xml_text, &feed_url, &company_id, ctx);
        }
        parse_feed(&xml_text, &ctx.company.slug)
    }
}

pub fn create() -> Box<dyn Collector> {
    Box::new(SuccessFactorsCollector)
}

fn is_legacy_host(host: &str) -> bool {
    let normalized = host.trim_end_matches('.').to_lowercase();
    [
        ".successfactors.com",
        ".successfactors.eu",
        ".sapsf.com",
        ".sapsf.eu",
        ".sapsf.cn",
    ]
    .iter()
    .any(|suffix| normalized.ends_with(suffix))
}

fn resolve_feed_target(ctx: &CollectorContext) -> (String, Option<String>) {
    let url = ctx
        .company
        .url
        .clone()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| ctx.company.slug.clone());
    let trimmed = url.trim();
    if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        if let Ok(parsed) = url::Url::parse(trimmed) {
            let host = parsed.host_str().unwrap_or("").to_string();
            let company = parsed
                .query_pairs()
                .find(|(key, _)| key == "company")
                .map(|(_, value)| value.trim().to_string())
                .filter(|value| !value.is_empty());
            let path = parsed.path().to_lowercase();
            if is_legacy_host(&host) && company.is_some() && !path.ends_with("/sitemal.xml") {
                let company_id = company.unwrap();
                let mut feed = url::Url::parse(&format!("https://{host}/career")).unwrap();
                {
                    let mut query = feed.query_pairs_mut();
                    query.append_pair("company", &company_id);
                    query.append_pair("career_ns", "job_listing_summary");
                    query.append_pair("resultType", "XML");
                    if let Some((_, locale)) = parsed
                        .query_pairs()
                        .find(|(key, _)| key == "rcm_site_locale")
                    {
                        if !locale.trim().is_empty() {
                            query.append_pair("rcm_site_locale", locale.trim());
                        }
                    }
                }
                return (feed.to_string(), Some(company_id));
            }
        }
    }
    let trimmed = trimmed.trim_end_matches('/');
    let base = if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        trimmed.to_string()
    } else if trimmed.contains('.') {
        format!("https://{trimmed}")
    } else {
        format!("https://job.{trimmed}.com")
    };
    (format!("{base}/sitemal.xml"), None)
}

fn legacy_tag(block: &str, tag: &str) -> Option<String> {
    let pattern = format!(r"(?is)<{tag}\b[^>]*>(.*?)</{tag}>");
    let regex = Regex::new(&pattern).ok()?;
    let raw = regex.captures(block)?.get(1)?.as_str();
    let without_cdata = raw.replace("<![CDATA[", "").replace("]]>", "");
    let text = strip_html(&without_cdata);
    let trimmed = text.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn parse_legacy_date(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    for format in ["%m/%d/%Y", "%Y-%m-%d", "%d/%m/%Y", "%m/%d/%Y %H:%M:%S"] {
        if let Ok(date) = chrono::NaiveDate::parse_from_str(trimmed, format) {
            return Some(format!("{}T00:00:00Z", date.format("%Y-%m-%d")));
        }
    }
    parse_iso_datetime(Some(trimmed))
}

fn parse_legacy_feed(
    xml_text: &str,
    feed_url: &str,
    company_id: &str,
    ctx: &CollectorContext,
) -> Result<Vec<Job>> {
    if !xml_text.contains("<Job-Listing") && !xml_text.contains("<Job>") {
        return Err(AppError::collector(format!(
            "SuccessFactors returned non-job-listing XML for {}",
            ctx.company.slug
        )));
    }
    let host = url::Url::parse(feed_url)
        .ok()
        .and_then(|url| url.host_str().map(str::to_string))
        .unwrap_or_else(|| ctx.company.slug.clone());
    let company = if ctx.company.name.trim().is_empty() {
        company_id.to_string()
    } else {
        ctx.company.name.trim().to_string()
    };
    let block_re = Regex::new(r"(?is)<Job[^>]*>(.*?)</Job>").unwrap();
    let mut jobs = Vec::new();
    let mut seen = HashSet::new();
    for captures in block_re.captures_iter(xml_text) {
        let block = captures.get(1).map(|value| value.as_str()).unwrap_or("");
        let Some(req_id) = legacy_tag(block, "ReqId") else {
            continue;
        };
        let Some(title) = legacy_tag(block, "JobTitle") else {
            continue;
        };
        if !seen.insert(req_id.clone()) {
            continue;
        }
        let url = format!(
            "https://{host}/sfcareer/jobreqcareer?jobId={}&company={}",
            req_id, company_id
        );
        let location = legacy_tag(block, "Location");
        let department = legacy_tag(block, "Department").or_else(|| legacy_tag(block, "Division"));
        let posted_at =
            legacy_tag(block, "Posted-Date").and_then(|value| parse_legacy_date(&value));
        let description = if ctx.include_descriptions {
            legacy_tag(block, "Job-Description").map(|value| truncate_chars(&value, 25_000))
        } else {
            None
        };
        let country_iso = location
            .as_deref()
            .and_then(|value| crate::countries::infer_country_iso(Some(value)));
        let mut job = Job::new(
            url,
            title,
            company.clone(),
            AtsType::Successfactors,
            Some(req_id.clone()),
        );
        job.requisition_id = Some(req_id);
        job.location = location;
        job.country_iso = country_iso;
        job.department = department;
        job.posted_at = posted_at;
        job.description = description;
        jobs.push(job);
    }
    Ok(jobs)
}

struct FieldCapture {
    name: String,
    value: String,
    depth: usize,
    in_item: bool,
}

fn store_field(
    field: FieldCapture,
    item: &mut Option<HashMap<String, String>>,
    channel_title: &mut Option<String>,
) {
    if field.in_item {
        if let Some(map) = item.as_mut() {
            map.insert(field.name, field.value);
        }
    } else if field.name == "title" && channel_title.is_none() {
        let trimmed = field.value.trim();
        if !trimmed.is_empty() {
            *channel_title = Some(trimmed.to_string());
        }
    }
}

fn parse_feed(xml_text: &str, company_slug: &str) -> Result<Vec<Job>> {
    let mut reader = Reader::from_str(xml_text);
    let mut stack: Vec<String> = Vec::new();
    let mut root_tag: Option<String> = None;
    let mut saw_channel = false;
    let mut channel_depth: Option<usize> = None;
    let mut channel_title: Option<String> = None;
    let mut item_depth: Option<usize> = None;
    let mut current_item: Option<HashMap<String, String>> = None;
    let mut current_field: Option<FieldCapture> = None;
    let mut items: Vec<HashMap<String, String>> = Vec::new();

    loop {
        match reader.read_event() {
            Ok(Event::Eof) => break,
            Ok(Event::Start(e)) => {
                let name = e.name().as_ref().to_string();
                if root_tag.is_none() {
                    root_tag = Some(name.clone());
                }
                stack.push(name.clone());
                let depth = stack.len();
                if name == "item" {
                    current_item = Some(HashMap::new());
                    item_depth = Some(depth);
                } else if name == "channel" {
                    saw_channel = true;
                    channel_depth = Some(depth);
                } else if let Some(item_at) = item_depth {
                    if depth == item_at + 1 {
                        current_field = Some(FieldCapture {
                            name,
                            value: String::new(),
                            depth,
                            in_item: true,
                        });
                    }
                } else if let Some(channel_at) = channel_depth {
                    if depth == channel_at + 1 && name == "title" && channel_title.is_none() {
                        current_field = Some(FieldCapture {
                            name,
                            value: String::new(),
                            depth,
                            in_item: false,
                        });
                    }
                }
            }
            Ok(Event::Empty(e)) => {
                let name = e.name().as_ref().to_string();
                if root_tag.is_none() {
                    root_tag = Some(name.clone());
                }
                if name == "channel" {
                    saw_channel = true;
                }
                if let Some(item_at) = item_depth {
                    if stack.len() + 1 == item_at + 1 {
                        if let Some(map) = current_item.as_mut() {
                            map.entry(name).or_insert_with(String::new);
                        }
                    }
                }
            }
            Ok(Event::End(e)) => {
                let name = e.name().as_ref().to_string();
                let depth = stack.len();
                if let Some(field) = current_field.as_ref() {
                    if field.depth == depth {
                        let finished = current_field.take().unwrap();
                        store_field(finished, &mut current_item, &mut channel_title);
                    }
                }
                if name == "item" && item_depth == Some(depth) {
                    if let Some(map) = current_item.take() {
                        items.push(map);
                    }
                    item_depth = None;
                }
                if name == "channel" && channel_depth == Some(depth) {
                    channel_depth = None;
                }
                if !stack.is_empty() {
                    stack.pop();
                }
            }
            Ok(Event::Text(e)) => {
                if let Some(field) = current_field.as_mut() {
                    let text: &str = &e;
                    field.value.push_str(text);
                }
            }
            Ok(Event::CData(e)) => {
                if let Some(field) = current_field.as_mut() {
                    let text: &str = &e;
                    field.value.push_str(text);
                }
            }
            Ok(Event::GeneralRef(e)) => {
                if let Some(field) = current_field.as_mut() {
                    match e.resolve_char_ref() {
                        Ok(Some(ch)) => field.value.push(ch),
                        Ok(None) => {
                            let name: &str = &e;
                            match name {
                                "amp" => field.value.push('&'),
                                "lt" => field.value.push('<'),
                                "gt" => field.value.push('>'),
                                "quot" => field.value.push('"'),
                                "apos" => field.value.push('\''),
                                other => {
                                    field.value.push('&');
                                    field.value.push_str(other);
                                    field.value.push(';');
                                }
                            }
                        }
                        Err(_) => {}
                    }
                }
            }
            Ok(_) => {}
            Err(err) => {
                return Err(AppError::collector(format!(
                    "SuccessFactors returned malformed XML: {err}"
                )));
            }
        }
    }

    if !stack.is_empty() {
        return Err(AppError::collector(
            "SuccessFactors returned malformed XML: unclosed elements",
        ));
    }
    let root_tag = root_tag.ok_or_else(|| {
        AppError::collector("SuccessFactors returned malformed XML: no root element")
    })?;
    if root_tag.to_lowercase() != "rss" && !saw_channel {
        return Err(AppError::collector(format!(
            "SuccessFactors returned non-RSS XML for {company_slug} (root <{root_tag}>); tenant may not expose sitemal.xml"
        )));
    }

    let company = channel_title.unwrap_or_else(|| company_slug.to_string());
    let mut jobs = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for item in items {
        let Some(job) = parse_item(&item, &company, company_slug) else {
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
    }
    Ok(jobs)
}

fn field<'a>(item: &'a HashMap<String, String>, key: &str) -> Option<&'a str> {
    if let Some(value) = item.get(key) {
        return Some(value.as_str());
    }
    if let Some(local) = key.strip_prefix("g:") {
        for (name, value) in item {
            if let Some((_, name_local)) = name.split_once(':') {
                if name_local == local {
                    return Some(value.as_str());
                }
            }
        }
    }
    None
}

fn first_text(value: Option<&str>) -> Option<String> {
    let raw = value?.trim();
    if raw.is_empty() {
        None
    } else {
        Some(raw.to_string())
    }
}

fn title_location_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^(?P<title>.+?)\s*\((?P<loc>[^()]+)\)\s*$").unwrap())
}

fn split_title_location(raw: &str) -> (String, Option<String>) {
    let Some(caps) = title_location_regex().captures(raw) else {
        return (raw.to_string(), None);
    };
    let inner = caps.name("loc").map(|m| m.as_str().trim()).unwrap_or("");
    let inner_has_state = Regex::new(r"\b[A-Z]{2}\b")
        .map(|re| re.is_match(inner))
        .unwrap_or(false);
    if inner.contains(',') || inner_has_state {
        let title = caps.name("title").map(|m| m.as_str().trim()).unwrap_or("");
        return (title.to_string(), Some(inner.to_string()));
    }
    (raw.to_string(), None)
}

fn parse_pubdate(value: Option<&str>) -> Option<String> {
    let raw = value?.trim();
    if raw.is_empty() {
        return None;
    }
    if let Some(parsed) = parse_iso_datetime(Some(raw)) {
        return Some(parsed);
    }
    if let Ok(parsed) = chrono::DateTime::parse_from_rfc2822(raw) {
        return Some(
            parsed
                .with_timezone(&chrono::Utc)
                .to_rfc3339_opts(chrono::SecondsFormat::Secs, false),
        );
    }
    for format in ["%a, %d %b %Y %H:%M:%S %z", "%d %b %Y %H:%M:%S %z"] {
        if let Ok(parsed) = chrono::DateTime::parse_from_str(raw, format) {
            return Some(
                parsed
                    .with_timezone(&chrono::Utc)
                    .to_rfc3339_opts(chrono::SecondsFormat::Secs, false),
            );
        }
    }
    for format in ["%a, %d %b %Y %H:%M:%S", "%d %b %Y %H:%M:%S"] {
        if let Ok(parsed) = chrono::NaiveDateTime::parse_from_str(raw, format) {
            return Some(
                parsed
                    .and_utc()
                    .to_rfc3339_opts(chrono::SecondsFormat::Secs, false),
            );
        }
    }
    None
}

fn map_employment_type(text: &str) -> Option<String> {
    let patterns: [(&str, EmploymentType); 20] = [
        ("intern", EmploymentType::Intern),
        ("internship", EmploymentType::Intern),
        ("apprentice", EmploymentType::Intern),
        ("trainee", EmploymentType::Intern),
        ("contract", EmploymentType::Contract),
        ("fixed-term", EmploymentType::Contract),
        ("fixed term", EmploymentType::Contract),
        ("freelance", EmploymentType::Contract),
        ("temporary", EmploymentType::Temporary),
        ("casual", EmploymentType::Temporary),
        ("seasonal", EmploymentType::Temporary),
        ("part-time", EmploymentType::PartTime),
        ("part time", EmploymentType::PartTime),
        ("parttime", EmploymentType::PartTime),
        ("full-time", EmploymentType::FullTime),
        ("full time", EmploymentType::FullTime),
        ("fulltime", EmploymentType::FullTime),
        ("permanent", EmploymentType::FullTime),
        ("regular", EmploymentType::FullTime),
        ("full time", EmploymentType::FullTime),
    ];
    let norm = text.to_lowercase();
    for (needle, mapped) in patterns {
        if norm.contains(needle) {
            return Some(mapped.as_str().to_string());
        }
    }
    None
}

fn parse_item(
    item: &HashMap<String, String>,
    company_base: &str,
    company_slug: &str,
) -> Option<Job> {
    let link = field(item, "link").unwrap_or("").trim().to_string();
    if link.is_empty() {
        return None;
    }

    let mut ats_id = field(item, "g:id").unwrap_or("").trim().to_string();
    if ats_id.is_empty() {
        let without_slash = link.trim_end_matches('/');
        let tail = without_slash.rsplit('/').next().unwrap_or(without_slash);
        let before_delim = tail
            .split(|ch| ch == '?' || ch == '#' || ch == '&')
            .next()
            .unwrap_or("");
        ats_id = if before_delim.is_empty() {
            link.clone()
        } else {
            before_delim.to_string()
        };
    }
    let guid = field(item, "guid").unwrap_or("").trim();
    if ats_id.is_empty() && !guid.is_empty() {
        ats_id = guid.to_string();
    }

    let title_raw = first_text(field(item, "title")).unwrap_or_else(|| "Untitled".to_string());
    let (title, mut location) = split_title_location(&title_raw);
    if location.is_none() {
        location = first_text(field(item, "g:location"));
    }

    let description = field(item, "description").and_then(|raw_desc| {
        if raw_desc.trim().is_empty() {
            return None;
        }
        let cleaned = truncate_chars(&strip_html(raw_desc), 25_000);
        if cleaned.is_empty() {
            None
        } else {
            Some(cleaned)
        }
    });

    let mut posted_at = parse_pubdate(field(item, "pubDate"));
    if posted_at.is_none() {
        for tag in ["postDate", "publishedDate", "pubdate", "date"] {
            if let Some(value) = field(item, tag) {
                if !value.is_empty() {
                    posted_at = parse_pubdate(Some(value));
                    if posted_at.is_some() {
                        break;
                    }
                }
            }
        }
    }

    let mut company = company_base.to_string();
    if let Some(employer) = first_text(field(item, "g:employer")) {
        company = employer;
    }
    let department = first_text(field(item, "g:job_function"));
    let job_type_text = first_text(field(item, "g:job_type"))
        .or_else(|| first_text(field(item, "g:employment_type")));
    let employment_type = job_type_text.and_then(|text| map_employment_type(&text));

    let country_iso = location
        .as_deref()
        .and_then(|value| crate::countries::infer_country_iso(Some(value)));
    let _ = company_slug;
    let mut job = Job::new(link, title, company, AtsType::Successfactors, Some(ats_id));
    job.location = location;
    job.country_iso = country_iso;
    job.description = description;
    job.department = department;
    job.employment_type = employment_type;
    job.posted_at = posted_at;
    if let Some(expiration) = field(item, "g:expiration_date") {
        if !expiration.trim().is_empty() {
            let mut raw = Map::new();
            raw.insert(
                "expiration_date".to_string(),
                Value::String(expiration.trim().to_string()),
            );
            job.raw = Some(Value::Object(raw));
        }
    }
    Some(job)
}
