use std::collections::{HashMap, HashSet};

use quick_xml::events::Event;
use quick_xml::Reader;
use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::database::Database;
use crate::discovery_sources::{
    sources, DiscoverySource, SourceKind, SourceStatus, SURVEY_DATE, SURVEY_USER_AGENT,
};
use crate::error::{AppError, Result};
use crate::http::{header_map, HttpClient, RequestOptions};
use crate::models::{AtsType, Company};

pub const JAZZHR_FEED_URLS: &[&str] = &[
    "https://app.jazz.co/feeds/google/xml/0",
    "https://app.jazz.co/feeds/google/xml/1",
    "https://app.jazz.co/feeds/google/xml/2",
    "https://app.jazz.co/feeds/google/xml/3",
    "https://app.jazz.co/feeds/google/xml/4",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProbeResult {
    pub source: DiscoverySource,
    pub http_status: Option<u16>,
    pub error: Option<String>,
}

impl ProbeResult {
    pub fn registered(&self) -> bool {
        self.source
            .ats
            .map(|ats| ats == AtsType::Jazzhr)
            .unwrap_or(false)
    }

    pub fn probed(&self) -> bool {
        self.http_status.is_some() || self.error.is_some()
    }

    pub fn reachable(&self) -> bool {
        self.http_status.is_some()
    }
}

pub fn registered_discoverers() -> Vec<AtsType> {
    vec![AtsType::Jazzhr]
}

pub fn parse_jazzhr_feed(xml: &str) -> Vec<Company> {
    let pattern = Regex::new(r"https?://([a-zA-Z0-9_-]+)\.applytojob\.com/apply/").unwrap();
    let urls = extract_feed_urls(xml);
    let mut seen = HashSet::new();
    let mut companies = Vec::new();
    for url in urls {
        if let Some(captures) = pattern.captures(&url) {
            let slug = captures[1].to_string();
            if seen.insert(slug.clone()) {
                companies.push(Company {
                    slug: slug.clone(),
                    name: slug,
                    ats: AtsType::Jazzhr,
                    careers_url: None,
                    website: None,
                });
            }
        }
    }
    companies
}

pub fn extract_feed_urls(xml: &str) -> Vec<String> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(true);
    let mut urls = Vec::new();
    let mut field_depth: Option<String> = None;
    let mut current = String::new();
    loop {
        match reader.read_event() {
            Ok(Event::Start(element)) => {
                let name = element
                    .name()
                    .as_ref()
                    .rsplit('}')
                    .next()
                    .unwrap_or_default()
                    .to_string();
                if matches!(name.as_str(), "loc" | "link" | "guid") {
                    field_depth = Some(name.clone());
                    current.clear();
                    for attr in element.attributes().flatten() {
                        if attr.key.as_ref() == "href" {
                            let value = attr.value.trim().to_string();
                            if !value.is_empty() {
                                urls.push(value);
                            }
                        }
                    }
                }
            }
            Ok(Event::Text(text)) => {
                if field_depth.is_some() {
                    current.push_str(text.as_ref());
                }
            }
            Ok(Event::End(_)) => {
                if let Some(_name) = field_depth.take() {
                    let value = current.trim().to_string();
                    if !value.is_empty() {
                        urls.push(value);
                    }
                    current.clear();
                }
            }
            Ok(Event::Eof) => break,
            Err(_) => break,
            _ => {}
        }
    }
    urls
}

pub fn is_sitemap_index(xml: &str) -> bool {
    xml.contains("<sitemapindex")
}

async fn parse_feed(
    client: &HttpClient,
    ats: AtsType,
    url: &str,
    depth: usize,
) -> Result<Vec<Company>> {
    let response = client.get(url).await?;
    let text = response.text().await?;
    if is_sitemap_index(&text) {
        if depth >= 1 {
            return Ok(Vec::new());
        }
        let mut companies = Vec::new();
        let mut seen = HashSet::new();
        let child_urls: Vec<String> = extract_feed_urls(&text)
            .into_iter()
            .filter(|value| value.starts_with("http"))
            .collect();
        for child in child_urls {
            if let Ok(nested) = Box::pin(parse_feed(client, ats, &child, depth + 1)).await {
                for company in nested {
                    if seen.insert(company.slug.clone()) {
                        companies.push(company);
                    }
                }
            }
        }
        return Ok(companies);
    }
    if ats == AtsType::Jazzhr {
        Ok(parse_jazzhr_feed(&text))
    } else {
        Ok(Vec::new())
    }
}

pub async fn discover_companies(
    db: &Database,
    client: &HttpClient,
    ats: Option<AtsType>,
    write: bool,
) -> Result<Vec<Company>> {
    if let Some(ats) = ats {
        if ats != AtsType::Jazzhr {
            return Err(AppError::collector(format!(
                "No discoverer registered for '{}'. Available: jazzhr",
                ats.as_str()
            )));
        }
    }
    let targets: Vec<AtsType> = match ats {
        Some(ats) => vec![ats],
        None => registered_discoverers(),
    };
    let mut discovered = Vec::new();
    for ats in targets {
        if ats == AtsType::Jazzhr {
            let mut seen = HashSet::new();
            for feed_url in JAZZHR_FEED_URLS {
                match parse_feed(client, ats, feed_url, 0).await {
                    Ok(companies) => {
                        for company in companies {
                            if seen.insert(company.slug.clone()) {
                                discovered.push(company);
                            }
                        }
                    }
                    Err(_) => continue,
                }
            }
        }
    }
    let existing: HashMap<String, HashSet<String>> = {
        let connection = db.connect()?;
        let mut statement = connection.prepare("SELECT ats, slug FROM companies")?;
        let rows = statement.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        let mut map: HashMap<String, HashSet<String>> = HashMap::new();
        for row in rows.flatten() {
            map.entry(row.0).or_default().insert(row.1);
        }
        map
    };
    let mut new_companies = Vec::new();
    let mut seen = HashSet::new();
    for company in discovered {
        let key = (company.ats.as_str().to_string(), company.slug.clone());
        if !seen.insert(key.clone()) {
            continue;
        }
        if existing
            .get(&key.0)
            .is_some_and(|slugs| slugs.contains(&key.1))
        {
            continue;
        }
        new_companies.push(company);
    }
    if write {
        for company in &new_companies {
            let urls = company.careers_url.clone().unwrap_or_default();
            let _ = db.insert_company(company.ats.as_str(), &company.name, &company.slug, &urls);
        }
    }
    Ok(new_companies)
}

pub async fn probe_sources(offline: bool, timeout_secs: u64) -> Vec<ProbeResult> {
    let all = sources();
    if offline {
        return all
            .into_iter()
            .map(|source| ProbeResult {
                source,
                http_status: None,
                error: None,
            })
            .collect();
    }
    let client = HttpClient::default();
    let mut results = Vec::new();
    for source in all {
        let options = RequestOptions {
            headers: header_map(&[("User-Agent", SURVEY_USER_AGENT), ("Accept", "*/*")]),
            max_retries: 1,
            allow_not_found: true,
            ..Default::default()
        };
        let _ = timeout_secs;
        match client
            .request(reqwest::Method::GET, &source.url, options)
            .await
        {
            Ok(response) => results.push(ProbeResult {
                source,
                http_status: Some(response.status().as_u16()),
                error: None,
            }),
            Err(error) => results.push(ProbeResult {
                source,
                http_status: None,
                error: Some(error.to_string()),
            }),
        }
    }
    results
}

pub fn format_report(results: &[ProbeResult], verbose: bool) -> String {
    let mut lines = vec![format!(
        "{:<11} {:<13} {:<20} {:<7} {:<12} SOURCE",
        "STATUS", "KIND", "ATS", "HTTP", "IN REGISTRY"
    )];
    let header_len = lines[0].len();
    lines.push("-".repeat(header_len));
    for result in results {
        let source = &result.source;
        let http = if let Some(status) = result.http_status {
            status.to_string()
        } else if let Some(error) = &result.error {
            error.chars().take(7).collect()
        } else {
            "skipped".to_string()
        };
        lines.push(format!(
            "{:<11} {:<13} {:<20} {:<7} {:<12} {}",
            source.status.as_str(),
            source.kind.as_str(),
            source.ats.map(|ats| ats.as_str()).unwrap_or("-"),
            http,
            if result.registered() { "yes" } else { "no" },
            source.label
        ));
        if verbose {
            lines.push(format!("{:<11} {}", "", source.url));
            lines.push(format!("{:<11} {}", "", source.notes));
        }
    }
    let counts = |status: SourceStatus| {
        results
            .iter()
            .filter(|result| result.source.status == status)
            .count()
    };
    let summary: Vec<String> = [
        SourceStatus::Live,
        SourceStatus::AuthRequired,
        SourceStatus::Dead,
        SourceStatus::Blocked,
        SourceStatus::Unverified,
    ]
    .into_iter()
    .filter_map(|status| {
        let count = counts(status);
        if count > 0 {
            Some(format!("{count} {}", status.as_str()))
        } else {
            None
        }
    })
    .collect();
    lines.push(String::new());
    lines.push(format!(
        "{} sources surveyed ({})",
        results.len(),
        summary.join(", ")
    ));
    lines.push(format!("Survey recorded {SURVEY_DATE}"));
    lines.join("\n")
}

pub fn unreachable_required(results: &[ProbeResult]) -> Vec<ProbeResult> {
    results
        .iter()
        .filter(|result| {
            matches!(
                result.source.status,
                SourceStatus::Live | SourceStatus::AuthRequired
            ) && result.probed()
                && !result.reachable()
        })
        .cloned()
        .collect()
}

pub fn source_kinds() -> [SourceKind; 5] {
    [
        SourceKind::Feed,
        SourceKind::Aggregator,
        SourceKind::Search,
        SourceKind::Directory,
        SourceKind::Enumeration,
    ]
}
