use std::collections::HashSet;
use std::sync::OnceLock;
use std::time::Duration;

use async_trait::async_trait;
use futures_util::stream::{self, StreamExt};
use regex::Regex;
use reqwest::Method;

use crate::collectors::browser;
use crate::collectors::helpers::{html_unescape, normalize_whitespace, truncate_chars};
use crate::collectors::{Collector, CollectorContext};
use crate::error::{AppError, Result};
use crate::http::{header_map, HttpClient, RequestOptions};
use crate::models::{AtsType, EmploymentType, Job};

const PAGE_SIZE: usize = 12;
const MAP_PAGE_SIZE: usize = 30;
const MAX_PAGES: usize = 200;
const MAX_RETRIES: u32 = 3;
const RETRY_BASE_DELAY: f64 = 1.5;
const DETAIL_CONCURRENCY: usize = 6;

const LOCALE_PREFIXES: &[&str] = &[
    "en_US", "en_GB", "en_CA", "en_AU", "en_IN", "en_SG", "fr_FR", "fr_CA", "es_ES", "es_MX",
    "de_DE", "it_IT", "pt_BR", "pt_PT", "zh_CN", "zh_TW", "ja_JP", "ko_KR", "nl_NL",
];

const PSEUDO_TITLES: &[&str] = &[
    "apply",
    "apply now",
    "apply online",
    "learn more",
    "view job",
    "view all",
    "see job",
    "more info",
    "details",
];

const DEPARTMENT_LABELS: &[&str] = &[
    "career area",
    "function/business area",
    "function",
    "business unit",
    "department",
    "category",
    "occupational area",
    "job category",
    "team",
    "discipline",
];

const EMPLOYMENT_TYPE_LABELS: &[&str] = &[
    "employment class",
    "employment type",
    "work type",
    "working time",
    "employment status",
    "type of employment",
    "contract type",
    "schedule",
];

const LOCATION_LABELS: &[&str] = &[
    "location",
    "work location(s)",
    "work location",
    "office",
    "primary location",
    "city",
    "country",
];

const REMOTE_LABELS: &[&str] = &["remote?", "remote", "work mode", "workplace type"];

const REQ_ID_LABELS: &[&str] = &[
    "ref #",
    "ref. #",
    "ref no.",
    "reference number",
    "requisition id",
    "req id",
    "job id",
    "job ref",
];

const POSTED_LABELS: &[&str] = &[
    "date published",
    "posted date",
    "publication date",
    "post date",
    "date posted",
];

const BROWSER_UA: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/143.0.0.0 Safari/537.36";
const BROWSER_ACCEPT: &str = "text/html,application/xhtml+xml,application/xml;q=0.9,image/avif,image/webp,image/apng,*/*;q=0.8";

#[derive(Debug, Clone, Copy)]
pub struct AvatureCollector;

#[async_trait]
impl Collector for AvatureCollector {
    fn ats(&self) -> AtsType {
        AtsType::Avature
    }

    async fn fetch(&self, ctx: &CollectorContext) -> Result<Vec<Job>> {
        let base = resolve_base_url(ctx);
        let company = company_from_base(&base).unwrap_or_else(|| ctx.company.slug.clone());

        match fetch_direct(ctx, &base, &company).await {
            Ok(jobs) => return Ok(jobs),
            Err(AvatureFetchError::Blocked) => {}
            Err(AvatureFetchError::NotFound(message)) => {
                return Err(AppError::not_found(message));
            }
            Err(AvatureFetchError::Other(err)) => return Err(err),
        }

        match fetch_via_fallback(ctx, &base, &company).await {
            Ok(jobs) => return Ok(jobs),
            Err(AvatureFetchError::Blocked) => {}
            Err(AvatureFetchError::NotFound(message)) => {
                return Err(AppError::not_found(message));
            }
            Err(AvatureFetchError::Other(err)) => return Err(err),
        }

        fetch_via_browser_optional(ctx, &base, &company).await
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
            let (fields, description) = parse_detail(&html);
            apply_detail_to_job(&mut copy, &fields, description);
        }
        if copy
            .description
            .as_deref()
            .map(|description| description.is_empty())
            .unwrap_or(true)
        {
            if let Some(html) = fetch_detail_html(&ctx.client, &job.url).await {
                let (fields, description) = parse_detail(&html);
                apply_detail_to_job(&mut copy, &fields, description);
            }
        }
        Ok(copy.description)
    }
}

pub fn create() -> Box<dyn Collector> {
    Box::new(AvatureCollector)
}

enum AvatureFetchError {
    Blocked,
    NotFound(String),
    Other(AppError),
}

fn browser_headers() -> reqwest::header::HeaderMap {
    header_map(&[
        ("User-Agent", BROWSER_UA),
        ("Accept", BROWSER_ACCEPT),
        ("Accept-Language", "en-US,en;q=0.9"),
        ("Sec-Fetch-Dest", "document"),
        ("Sec-Fetch-Mode", "navigate"),
        ("Sec-Fetch-Site", "same-origin"),
    ])
}

fn resolve_base_url(ctx: &CollectorContext) -> String {
    let slug = if !ctx.company.slug.trim().is_empty() {
        ctx.company.slug.clone()
    } else {
        ctx.company.url.clone().unwrap_or_default()
    };
    if slug.starts_with("http://") || slug.starts_with("https://") {
        slug.trim_end_matches('/').to_string()
    } else {
        format!("https://{slug}.avature.net")
    }
}

fn title_case(text: &str) -> String {
    text.split_whitespace()
        .map(|word| {
            let mut chars = word.chars();
            match chars.next() {
                Some(first) => {
                    let mut out = String::new();
                    out.extend(first.to_uppercase());
                    out.push_str(&chars.as_str().to_lowercase());
                    out
                }
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn company_from_base(base: &str) -> Option<String> {
    let host = url::Url::parse(base)
        .ok()
        .and_then(|url| url.host_str().map(|host| host.to_lowercase()))
        .unwrap_or_default();
    let parts: Vec<&str> = host.split('.').filter(|part| !part.is_empty()).collect();
    if parts.is_empty() {
        return None;
    }
    let mut name = parts[0];
    if (name == "careers" || name == "jobs") && parts.len() > 1 {
        name = parts[1];
    }
    Some(title_case(&name.replace('-', " ")))
}

fn search_url(base: &str) -> String {
    let Ok(mut parsed) = url::Url::parse(base) else {
        return base.to_string();
    };
    let path = parsed.path().trim_end_matches('/').to_string();
    let lowered = path.to_lowercase();
    let search_path = if lowered.ends_with("/searchjobs") || lowered.ends_with("/searchjobsmaps") {
        format!("{path}/")
    } else if path.is_empty() || LOCALE_PREFIXES.contains(&path.trim_start_matches('/')) {
        format!("{path}/careers/SearchJobs/")
    } else {
        format!("{path}/SearchJobs/")
    };
    parsed.set_path(&search_path);
    parsed.to_string()
}

fn is_map_search(base: &str) -> bool {
    let url = search_url(base);
    let Ok(parsed) = url::Url::parse(&url) else {
        return false;
    };
    let path = parsed.path().trim_end_matches('/').to_lowercase();
    path.ends_with("/searchjobsmaps")
}

fn page_size(base: &str) -> usize {
    if is_map_search(base) {
        MAP_PAGE_SIZE
    } else {
        PAGE_SIZE
    }
}

fn pagination_params(base: &str, offset: usize) -> Vec<(String, String)> {
    if is_map_search(base) {
        vec![("pipelineOffset".to_string(), offset.to_string())]
    } else {
        vec![
            ("jobOffset".to_string(), offset.to_string()),
            ("jobRecordsPerPage".to_string(), PAGE_SIZE.to_string()),
        ]
    }
}

fn paginated_search_url(base: &str, offset: usize) -> String {
    let Ok(mut parsed) = url::Url::parse(&search_url(base)) else {
        return search_url(base);
    };
    let page_params = pagination_params(base, offset);
    let page_keys: HashSet<String> = page_params.iter().map(|(key, _)| key.clone()).collect();
    let existing: Vec<(String, String)> = parsed
        .query_pairs()
        .map(|(key, value)| (key.into_owned(), value.into_owned()))
        .collect();
    let mut items: Vec<(String, String)> = existing
        .into_iter()
        .filter(|(key, _)| !page_keys.contains(key))
        .collect();
    items.extend(page_params);
    let mut serializer = url::form_urlencoded::Serializer::new(String::new());
    for (key, value) in &items {
        serializer.append_pair(key, value);
    }
    let query = serializer.finish();
    if query.is_empty() {
        parsed.set_query(None);
    } else {
        parsed.set_query(Some(&query));
    }
    parsed.to_string()
}

fn link_base(base: &str) -> String {
    let trimmed = base.trim_end_matches('/');
    let Ok(mut parsed) = url::Url::parse(trimmed) else {
        return trimmed.to_string();
    };
    let mut path = parsed.path().trim_end_matches('/').to_string();
    let lowered = path.to_lowercase();
    if lowered.ends_with("/searchjobs") || lowered.ends_with("/searchjobsmaps") {
        path = path
            .rsplit_once('/')
            .map(|(left, _)| left.to_string())
            .unwrap_or_default();
    }
    parsed.set_path(&path);
    parsed.set_query(None);
    parsed.to_string()
}

fn join_avature_url(base: &str, href: &str) -> String {
    if href.starts_with("http://") || href.starts_with("https://") {
        return href.to_string();
    }
    let base_link = link_base(base);
    if !href.starts_with('/') {
        return format!("{}/{}", base_link.trim_end_matches('/'), href);
    }
    if let Ok(parsed) = url::Url::parse(&base_link) {
        let port = parsed
            .port()
            .map(|port| format!(":{port}"))
            .unwrap_or_default();
        let origin = format!(
            "{}://{}{}",
            parsed.scheme(),
            parsed.host_str().unwrap_or(""),
            port
        );
        let base_path = parsed.path().trim_end_matches('/').to_string();
        if !base_path.is_empty()
            && (href == base_path.as_str() || href.starts_with(&format!("{base_path}/")))
        {
            return format!("{origin}{href}");
        }
    }
    format!("{}{}", base_link.trim_end_matches('/'), href)
}

fn is_detail_href(href: &str) -> bool {
    href.contains("/JobDetail/")
        || href.contains("/ProjectDetail/")
        || href.contains("/PipelineDetail")
}

fn query_param(href: &str, key: &str) -> Option<String> {
    let query = href.split_once('?').map(|(_, query)| query).unwrap_or("");
    let query = query.split('#').next().unwrap_or("");
    for (name, value) in url::form_urlencoded::parse(query.as_bytes()) {
        if name.as_ref() == key && !value.is_empty() {
            return Some(value.into_owned());
        }
    }
    None
}

async fn fetch_page(
    ctx: &CollectorContext,
    base: &str,
    offset: usize,
) -> std::result::Result<String, AvatureFetchError> {
    let list_url = paginated_search_url(base, offset);
    for attempt in 1..=MAX_RETRIES {
        let options = RequestOptions {
            headers: browser_headers(),
            max_retries: MAX_RETRIES,
            retry_base_delay: RETRY_BASE_DELAY,
            ..Default::default()
        };
        match ctx.client.request(Method::GET, &list_url, options).await {
            Ok(response) => {
                return response.text().await.map_err(|err| {
                    AvatureFetchError::Other(AppError::collector(format!(
                        "Avature fetch failed for {base} at offset={offset}: {err}"
                    )))
                });
            }
            Err(AppError::Status(406)) => {
                if attempt == MAX_RETRIES {
                    if offset == 0 {
                        return Err(AvatureFetchError::Blocked);
                    }
                    return Err(AvatureFetchError::Other(AppError::collector(format!(
                        "Avature ({base}) returned 406 at offset={offset} after {MAX_RETRIES} retries"
                    ))));
                }
                tokio::time::sleep(Duration::from_secs_f64(
                    RETRY_BASE_DELAY * 2f64.powi(attempt as i32),
                ))
                .await;
            }
            Err(AppError::CompanyNotFound(_)) => {
                return Err(AvatureFetchError::NotFound(format!(
                    "Avature site not found: {base}"
                )));
            }
            Err(other) => {
                return Err(AvatureFetchError::Other(AppError::collector(format!(
                    "Avature fetch failed for {base} at offset={offset}: {other}"
                ))));
            }
        }
    }
    Err(AvatureFetchError::Other(AppError::collector(format!(
        "Avature ({base}) exhausted retries at offset={offset}"
    ))))
}

async fn fetch_page_fallback(
    ctx: &CollectorContext,
    base: &str,
    offset: usize,
) -> std::result::Result<String, AvatureFetchError> {
    let list_url = paginated_search_url(base, offset);
    let options = RequestOptions {
        headers: browser_headers(),
        max_retries: 1,
        retryable_statuses: Vec::new(),
        allow_not_found: true,
        ..Default::default()
    };
    let response = ctx
        .client
        .request(Method::GET, &list_url, options)
        .await
        .map_err(|err| match err {
            AppError::Status(406) => AvatureFetchError::Blocked,
            AppError::CompanyNotFound(_) => {
                AvatureFetchError::NotFound(format!("Avature tenant not found: {base}"))
            }
            other => AvatureFetchError::Other(AppError::collector(format!(
                "Avature ({base}) httpcloak fetch failed at offset={offset}: {other}"
            ))),
        })?;
    let status = response.status().as_u16();
    if status == 406 {
        return Err(AvatureFetchError::Blocked);
    }
    if status == 404 {
        return Err(AvatureFetchError::NotFound(format!(
            "Avature tenant not found: {base}"
        )));
    }
    if status != 200 {
        return Err(AvatureFetchError::Other(AppError::collector(format!(
            "Avature ({base}) httpcloak returned {status} at offset={offset}"
        ))));
    }
    response.text().await.map_err(|err| {
        AvatureFetchError::Other(AppError::collector(format!(
            "Avature ({base}) httpcloak fetch failed at offset={offset}: {err}"
        )))
    })
}

async fn fetch_direct(
    ctx: &CollectorContext,
    base: &str,
    company: &str,
) -> std::result::Result<Vec<Job>, AvatureFetchError> {
    let mut seen: HashSet<String> = HashSet::new();
    let mut all_jobs = Vec::new();
    let page_size = page_size(base);
    for page_num in 0..MAX_PAGES {
        let offset = page_num * page_size;
        let html_text = fetch_page(ctx, base, offset).await?;
        let page_jobs = parse_page(&html_text, base, company);
        let page_count = page_jobs.len();
        let new_jobs: Vec<Job> = page_jobs
            .into_iter()
            .filter(|job| {
                !job.ats_id
                    .as_ref()
                    .map(|id| seen.contains(id))
                    .unwrap_or(false)
            })
            .collect();
        if new_jobs.is_empty() {
            break;
        }
        for job in &new_jobs {
            if let Some(id) = &job.ats_id {
                seen.insert(id.clone());
            }
        }
        all_jobs.extend(new_jobs);
        if page_count < page_size {
            break;
        }
    }
    enrich_jobs(ctx, &mut all_jobs).await;
    Ok(all_jobs)
}

async fn fetch_via_fallback(
    ctx: &CollectorContext,
    base: &str,
    company: &str,
) -> std::result::Result<Vec<Job>, AvatureFetchError> {
    let mut seen: HashSet<String> = HashSet::new();
    let mut all_jobs = Vec::new();
    let page_size = page_size(base);
    for page_num in 0..MAX_PAGES {
        let offset = page_num * page_size;
        let html_text = match fetch_page_fallback(ctx, base, offset).await {
            Ok(html) => html,
            Err(AvatureFetchError::Blocked) => {
                if page_num == 0 {
                    return Err(AvatureFetchError::Blocked);
                }
                break;
            }
            Err(err) => return Err(err),
        };
        let page_jobs = parse_page(&html_text, base, company);
        let page_count = page_jobs.len();
        let new_jobs: Vec<Job> = page_jobs
            .into_iter()
            .filter(|job| {
                !job.ats_id
                    .as_ref()
                    .map(|id| seen.contains(id))
                    .unwrap_or(false)
            })
            .collect();
        if new_jobs.is_empty() {
            break;
        }
        for job in &new_jobs {
            if let Some(id) = &job.ats_id {
                seen.insert(id.clone());
            }
        }
        all_jobs.extend(new_jobs);
        if page_count < page_size {
            break;
        }
    }
    if ctx.include_descriptions {
        enrich_jobs(ctx, &mut all_jobs).await;
    }
    Ok(all_jobs)
}

async fn fetch_via_browser_optional(
    ctx: &CollectorContext,
    base: &str,
    company: &str,
) -> Result<Vec<Job>> {
    if !browser::browser_is_enabled() {
        openapply_logging::error_fields(
            "collector_warning",
            serde_json::json!({
                "collector": "avature",
                "base": base,
                "reason": "browser_unavailable",
                "message": "406-blocked and no browser runtime is configured; skipping tenant",
            }),
        );
        return Ok(Vec::new());
    }
    let mut seen: HashSet<String> = HashSet::new();
    let mut all_jobs = Vec::new();
    let page_size = page_size(base);
    for page_num in 0..MAX_PAGES {
        let offset = page_num * page_size;
        let list_url = paginated_search_url(base, offset);
        let html_text =
            match browser::fetch_page_html(&ctx.browser, "Avature", &list_url, ctx.timeout).await {
                Ok(html) => html,
                Err(error) => {
                    if page_num == 0 {
                        return Err(error);
                    }
                    break;
                }
            };
        let page_jobs = parse_page(&html_text, base, company);
        let page_count = page_jobs.len();
        let new_jobs: Vec<Job> = page_jobs
            .into_iter()
            .filter(|job| {
                !job.ats_id
                    .as_ref()
                    .map(|id| seen.contains(id))
                    .unwrap_or(false)
            })
            .collect();
        if new_jobs.is_empty() {
            break;
        }
        for job in &new_jobs {
            if let Some(id) = &job.ats_id {
                seen.insert(id.clone());
            }
        }
        all_jobs.extend(new_jobs);
        if page_count < page_size {
            break;
        }
    }
    if ctx.include_descriptions {
        enrich_jobs(ctx, &mut all_jobs).await;
    }
    Ok(all_jobs)
}

async fn fetch_detail_html(client: &HttpClient, url: &str) -> Option<String> {
    let response = client
        .request(
            Method::GET,
            url,
            RequestOptions {
                headers: browser_headers(),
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

async fn enrich_jobs(ctx: &CollectorContext, jobs: &mut Vec<Job>) {
    if jobs.is_empty() {
        return;
    }
    let urls: Vec<String> = jobs.iter().map(|job| job.url.clone()).collect();
    let client = ctx.client.clone();
    let results: Vec<(usize, Option<(Vec<(String, String)>, Option<String>)>)> =
        stream::iter(urls.into_iter().enumerate())
            .map(|(index, url)| {
                let client = client.clone();
                async move {
                    let detail = match fetch_detail_html(&client, &url).await {
                        Some(html) => {
                            let (fields, description) = parse_detail(&html);
                            Some((fields, description))
                        }
                        None => None,
                    };
                    (index, detail)
                }
            })
            .buffer_unordered(DETAIL_CONCURRENCY)
            .collect()
            .await;
    for (index, detail) in results {
        if let Some((fields, description)) = detail {
            apply_detail_to_job(&mut jobs[index], &fields, description);
        }
    }
}

struct HtmlNode {
    tag: Option<String>,
    attrs: Vec<(String, String)>,
    text: String,
    parent: Option<usize>,
    children: Vec<usize>,
}

struct HtmlDocument {
    nodes: Vec<HtmlNode>,
}

impl HtmlDocument {
    fn is_element(&self, id: usize) -> bool {
        self.nodes[id].tag.is_some()
    }

    fn tag(&self, id: usize) -> &str {
        self.nodes[id].tag.as_deref().unwrap_or("")
    }

    fn attr(&self, id: usize, name: &str) -> Option<&str> {
        self.nodes[id]
            .attrs
            .iter()
            .find(|(key, _)| key.as_str() == name)
            .map(|(_, value)| value.as_str())
    }

    fn class_attr(&self, id: usize) -> String {
        self.attr(id, "class").unwrap_or("").to_string()
    }

    fn has_class(&self, id: usize, class_name: &str) -> bool {
        self.class_attr(id)
            .split_whitespace()
            .any(|part| part == class_name)
    }

    fn class_contains(&self, id: usize, needle: &str) -> bool {
        let class = self.class_attr(id);
        !class.trim().is_empty() && class.to_lowercase().contains(needle)
    }

    fn add_text(&mut self, parent: usize, text: &str) {
        if text.is_empty() {
            return;
        }
        let id = self.nodes.len();
        self.nodes.push(HtmlNode {
            tag: None,
            attrs: Vec::new(),
            text: html_unescape(text),
            parent: Some(parent),
            children: Vec::new(),
        });
        self.nodes[parent].children.push(id);
    }

    fn add_element(&mut self, parent: usize, tag: String, attrs: Vec<(String, String)>) -> usize {
        let id = self.nodes.len();
        self.nodes.push(HtmlNode {
            tag: Some(tag),
            attrs,
            text: String::new(),
            parent: Some(parent),
            children: Vec::new(),
        });
        self.nodes[parent].children.push(id);
        id
    }

    fn collect_texts(&self, id: usize, out: &mut Vec<String>) {
        if let Some(tag) = &self.nodes[id].tag {
            if tag == "script" || tag == "style" {
                return;
            }
        } else {
            out.push(self.nodes[id].text.clone());
            return;
        }
        for &child in &self.nodes[id].children {
            self.collect_texts(child, out);
        }
    }

    fn get_text_raw(&self, id: usize) -> String {
        let mut texts = Vec::new();
        self.collect_texts(id, &mut texts);
        let mut out = String::new();
        for text in texts {
            out.push_str(&text);
        }
        out
    }

    fn get_text(&self, id: usize) -> String {
        normalize_whitespace(&self.get_text_raw(id))
    }

    fn get_text_space(&self, id: usize) -> String {
        let mut texts = Vec::new();
        self.collect_texts(id, &mut texts);
        let joined = texts
            .into_iter()
            .map(|text| text.trim().to_string())
            .filter(|text| !text.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        normalize_whitespace(&joined)
    }

    fn get_text_lines(&self, id: usize) -> String {
        let mut texts = Vec::new();
        self.collect_texts(id, &mut texts);
        texts
            .into_iter()
            .map(|text| text.trim().to_string())
            .filter(|text| !text.is_empty())
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn find_descendant<F>(&self, id: usize, predicate: &F) -> Option<usize>
    where
        F: Fn(&HtmlDocument, usize) -> bool,
    {
        for &child in &self.nodes[id].children {
            if self.is_element(child) {
                if predicate(self, child) {
                    return Some(child);
                }
                if let Some(found) = self.find_descendant(child, predicate) {
                    return Some(found);
                }
            }
        }
        None
    }

    fn find_all_descendants<F>(&self, id: usize, predicate: &F, out: &mut Vec<usize>)
    where
        F: Fn(&HtmlDocument, usize) -> bool,
    {
        for &child in &self.nodes[id].children {
            if self.is_element(child) {
                if predicate(self, child) {
                    out.push(child);
                }
                self.find_all_descendants(child, predicate, out);
            }
        }
    }
}

fn attr_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r#"(?s)([a-zA-Z_:][a-zA-Z0-9_:.\-]*)(?:\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s"'=<>`]+)))?"#,
        )
        .unwrap()
    })
}

fn find_tag_end(html: &str, start: usize) -> Option<usize> {
    let mut quote: Option<char> = None;
    for (offset, ch) in html[start + 1..].char_indices() {
        let index = start + 1 + offset;
        if let Some(active) = quote {
            if ch == active {
                quote = None;
            }
        } else if ch == '"' || ch == '\'' {
            quote = Some(ch);
        } else if ch == '>' {
            return Some(index);
        }
    }
    None
}

fn is_void_tag(tag: &str) -> bool {
    matches!(
        tag,
        "area"
            | "base"
            | "br"
            | "col"
            | "embed"
            | "hr"
            | "img"
            | "input"
            | "link"
            | "meta"
            | "param"
            | "source"
            | "track"
            | "wbr"
    )
}

fn parse_html(html: &str) -> HtmlDocument {
    let mut doc = HtmlDocument {
        nodes: vec![HtmlNode {
            tag: Some("#document".to_string()),
            attrs: Vec::new(),
            text: String::new(),
            parent: None,
            children: Vec::new(),
        }],
    };
    let mut stack: Vec<usize> = vec![0];
    let mut pos = 0;
    while pos < html.len() {
        let Some(rel) = html[pos..].find('<') else {
            let parent = *stack.last().unwrap();
            doc.add_text(parent, &html[pos..]);
            break;
        };
        let start = pos + rel;
        if start > pos {
            let parent = *stack.last().unwrap();
            doc.add_text(parent, &html[pos..start]);
        }
        if html[start..].starts_with("<!--") {
            if let Some(close) = html[start + 4..].find("-->") {
                pos = start + 4 + close + 3;
                continue;
            }
            break;
        }
        let Some(end) = find_tag_end(html, start) else {
            let parent = *stack.last().unwrap();
            doc.add_text(parent, &html[start..]);
            break;
        };
        let token = &html[start..=end];
        pos = end + 1;
        if token.len() < 3 {
            continue;
        }
        if token.starts_with("</") {
            let inner = token[2..token.len() - 1].trim();
            let name = inner.split_whitespace().next().unwrap_or("").to_lowercase();
            if let Some(position) = stack
                .iter()
                .rposition(|id| doc.tag(*id).eq_ignore_ascii_case(&name))
            {
                stack.truncate(position);
            }
            continue;
        }
        if token.starts_with("<!") || token.starts_with("<?") {
            continue;
        }
        let raw_inner = &token[1..token.len() - 1];
        let self_closing = raw_inner.trim_end().ends_with('/');
        let mut content = raw_inner;
        if self_closing {
            let trimmed = content.trim_end();
            content = &trimmed[..trimmed.len().saturating_sub(1)];
        }
        let content = content.trim_start();
        let (name, rest) = match content.find(|ch: char| ch.is_whitespace()) {
            Some(index) => (&content[..index], &content[index..]),
            None => (content, ""),
        };
        let tag = name.to_lowercase();
        if tag.is_empty() {
            continue;
        }
        if tag == "script" || tag == "style" {
            if !self_closing {
                let lower = html[pos..].to_ascii_lowercase();
                let needle = format!("</{tag}");
                if let Some(close_rel) = lower.find(&needle) {
                    let close_start = pos + close_rel;
                    if let Some(close_end) = html[close_start..].find('>') {
                        pos = close_start + close_end + 1;
                    } else {
                        pos = html.len();
                    }
                } else {
                    pos = html.len();
                }
            }
            continue;
        }
        let mut attrs = Vec::new();
        for caps in attr_regex().captures_iter(rest.trim_end_matches('/')) {
            let key = caps
                .get(1)
                .map(|m| m.as_str().to_lowercase())
                .unwrap_or_default();
            let value = caps
                .get(2)
                .or_else(|| caps.get(3))
                .or_else(|| caps.get(4))
                .map(|m| html_unescape(m.as_str()))
                .unwrap_or_default();
            if !key.is_empty() {
                attrs.push((key, value));
            }
        }
        let parent = *stack.last().unwrap();
        let element = doc.add_element(parent, tag.clone(), attrs);
        if !self_closing && !is_void_tag(&tag) {
            stack.push(element);
        }
    }
    doc
}

fn parse_page(html_text: &str, base: &str, company: &str) -> Vec<Job> {
    let doc = parse_html(html_text);
    let mut anchors = Vec::new();
    doc.find_all_descendants(
        0,
        &|doc, id| {
            doc.tag(id) == "a"
                && doc
                    .attr(id, "href")
                    .map(|href| is_detail_href(href.trim()))
                    .unwrap_or(false)
        },
        &mut anchors,
    );
    let mut seen: HashSet<String> = HashSet::new();
    let mut jobs = Vec::new();
    for anchor in anchors {
        let container = find_container(&doc, anchor).unwrap_or(anchor);
        let Some(job) = parse_job_element(&doc, container, anchor, base, company) else {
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
    jobs
}

fn find_container(doc: &HtmlDocument, anchor: usize) -> Option<usize> {
    let mut current = doc.nodes[anchor].parent;
    while let Some(id) = current {
        if matches!(doc.tag(id), "article" | "li" | "tr") {
            return Some(id);
        }
        current = doc.nodes[id].parent;
    }
    let mut current = doc.nodes[anchor].parent;
    while let Some(id) = current {
        if doc.tag(id) == "div"
            && ["job", "result", "listing", "article"]
                .iter()
                .any(|needle| doc.class_contains(id, needle))
        {
            return Some(id);
        }
        current = doc.nodes[id].parent;
    }
    None
}

fn parse_job_element(
    doc: &HtmlDocument,
    element: usize,
    anchor: usize,
    base: &str,
    company: &str,
) -> Option<Job> {
    let href = doc.attr(anchor, "href")?.trim();
    if href.is_empty() || !is_detail_href(href) {
        return None;
    }
    let url = if href.starts_with("http://") || href.starts_with("https://") {
        href.to_string()
    } else {
        join_avature_url(base, href)
    };

    let mut ats_id = query_param(href, "pipelineId").unwrap_or_default();
    if ats_id.is_empty() {
        let before_query = href.split('?').next().unwrap_or(href);
        ats_id = before_query
            .trim_end_matches('/')
            .rsplit('/')
            .next()
            .unwrap_or("")
            .to_string();
    }
    if ats_id.is_empty() {
        return None;
    }

    let title_el = doc
        .find_descendant(element, &|doc, id| matches!(doc.tag(id), "h2" | "h3"))
        .or_else(|| doc.find_descendant(element, &|doc, id| doc.class_contains(id, "title")));
    let mut title = match title_el {
        Some(id) => doc.get_text(id),
        None => String::new(),
    };
    if title.is_empty() {
        let anchor_text = doc.get_text(anchor);
        if PSEUDO_TITLES.contains(&anchor_text.to_lowercase().as_str()) {
            return None;
        }
        title = anchor_text;
    }
    title = normalize_whitespace(&title);
    if title.is_empty() || PSEUDO_TITLES.contains(&title.to_lowercase().as_str()) {
        return None;
    }

    let location = doc
        .find_descendant(element, &|doc, id| doc.class_contains(id, "location"))
        .map(|id| doc.get_text(id))
        .filter(|text| !text.is_empty());

    let department = doc
        .find_descendant(element, &|doc, id| {
            doc.class_contains(id, "department") || doc.class_contains(id, "category")
        })
        .map(|id| doc.get_text(id))
        .filter(|text| !text.is_empty());

    let mut job = Job::new(
        url,
        title,
        company.to_string(),
        AtsType::Avature,
        Some(ats_id),
    );
    job.location = location;
    job.department = department;
    Some(job)
}

fn line_break_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\n{3,}").unwrap())
}

fn parse_detail(html: &str) -> (Vec<(String, String)>, Option<String>) {
    let doc = parse_html(html);
    let mut blocks = Vec::new();
    doc.find_all_descendants(
        0,
        &|doc, id| doc.has_class(id, "article--details"),
        &mut blocks,
    );
    let mut fields: Vec<(String, String)> = Vec::new();
    let mut description_parts: Vec<String> = Vec::new();

    for blk in blocks {
        let mut field_rows = Vec::new();
        doc.find_all_descendants(
            blk,
            &|doc, id| doc.tag(id) == "div" && doc.has_class(id, "article__content__view__field"),
            &mut field_rows,
        );
        let mut labeled_count = 0;
        for &fr in &field_rows {
            let label_el = doc.find_descendant(fr, &|doc, id| {
                doc.tag(id) == "div" && doc.has_class(id, "article__content__view__field__label")
            });
            let value_el = doc.find_descendant(fr, &|doc, id| {
                doc.tag(id) == "div" && doc.has_class(id, "article__content__view__field__value")
            });
            let label_text = label_el.map(|id| doc.get_text(id)).unwrap_or_default();
            if !label_text.is_empty() {
                labeled_count += 1;
                if let Some(value_id) = value_el {
                    let value_text = doc.get_text_space(value_id);
                    if !value_text.is_empty() {
                        if let Some(existing) = fields
                            .iter_mut()
                            .find(|(label, _)| label.as_str() == label_text.as_str())
                        {
                            existing.1 = value_text;
                        } else {
                            fields.push((label_text.clone(), value_text));
                        }
                    }
                }
            }
        }
        if labeled_count >= 2 {
            continue;
        }

        let mut body_added = false;
        for &fr in &field_rows {
            let label_el = doc.find_descendant(fr, &|doc, id| {
                doc.tag(id) == "div" && doc.has_class(id, "article__content__view__field__label")
            });
            if let Some(label_id) = label_el {
                if !doc.get_text(label_id).is_empty() {
                    continue;
                }
            }
            let value_el = doc
                .find_descendant(fr, &|doc, id| {
                    doc.tag(id) == "div"
                        && doc.has_class(id, "article__content__view__field__value")
                })
                .unwrap_or(fr);
            let text = doc.get_text_lines(value_el);
            if !text.is_empty() {
                description_parts.push(text);
                body_added = true;
            }
        }
        if field_rows.is_empty() && !body_added {
            let content = doc
                .find_descendant(blk, &|doc, id| {
                    doc.tag(id) == "div" && doc.has_class(id, "article__content")
                })
                .unwrap_or(blk);
            let text = doc.get_text_lines(content);
            if !text.is_empty() && text.chars().count() > 100 {
                description_parts.push(text);
            }
        }
    }

    let mut description = description_parts.join("\n\n").trim().to_string();
    description = line_break_regex()
        .replace_all(&description, "\n\n")
        .to_string();
    let description = if description.is_empty() {
        None
    } else {
        Some(description)
    };
    (fields, description)
}

fn apply_detail_to_job(job: &mut Job, fields: &[(String, String)], description: Option<String>) {
    let mut flat: Vec<(String, String)> = Vec::new();
    for (label, value) in fields {
        if value.is_empty() {
            continue;
        }
        let key = label
            .trim()
            .to_lowercase()
            .trim_end_matches(':')
            .to_string();
        if let Some(existing) = flat
            .iter_mut()
            .find(|(existing_key, _)| existing_key.as_str() == key.as_str())
        {
            existing.1 = value.clone();
        } else {
            flat.push((key, value.clone()));
        }
    }
    let first = |labels: &[&str]| -> Option<String> {
        for (label, value) in &flat {
            if labels.contains(&label.as_str()) {
                return Some(value.clone());
            }
        }
        None
    };

    if job
        .department
        .as_deref()
        .map(|department| department.is_empty())
        .unwrap_or(true)
    {
        if let Some(department) = first(DEPARTMENT_LABELS) {
            job.department = Some(department);
        }
    }

    if let Some(detail_location) = first(LOCATION_LABELS) {
        let replace = match job.location.as_deref() {
            None => true,
            Some(current) => {
                current.is_empty() || detail_location.chars().count() > current.chars().count()
            }
        };
        if replace {
            job.location = Some(detail_location);
        }
    }

    if let Some(emp_raw) = first(EMPLOYMENT_TYPE_LABELS) {
        let norm = emp_raw.trim().to_lowercase();
        let mapped: [(&str, EmploymentType); 15] = [
            ("permanent", EmploymentType::FullTime),
            ("regular", EmploymentType::FullTime),
            ("full time", EmploymentType::FullTime),
            ("fulltime", EmploymentType::FullTime),
            ("full-time", EmploymentType::FullTime),
            ("part time", EmploymentType::PartTime),
            ("parttime", EmploymentType::PartTime),
            ("part-time", EmploymentType::PartTime),
            ("internship", EmploymentType::Intern),
            ("intern", EmploymentType::Intern),
            ("contract", EmploymentType::Contract),
            ("fixed term", EmploymentType::Contract),
            ("fixed-term", EmploymentType::Contract),
            ("temporary", EmploymentType::Temporary),
            ("temp", EmploymentType::Temporary),
        ];
        for (key, value) in mapped {
            if norm.contains(key) {
                job.employment_type = Some(value.as_str().to_string());
                break;
            }
        }
    }

    if let Some(requisition_id) = first(REQ_ID_LABELS) {
        if job
            .requisition_id
            .as_deref()
            .map(|id| id.is_empty())
            .unwrap_or(true)
        {
            job.requisition_id = Some(requisition_id);
        }
    }

    if job.posted_at.is_none() {
        if let Some(posted_raw) = first(POSTED_LABELS) {
            let trimmed = posted_raw.trim();
            for format in [
                "%A, %B %d, %Y",
                "%B %d, %Y",
                "%d %B %Y",
                "%Y-%m-%d",
                "%m-%d-%y",
                "%d/%m/%Y",
            ] {
                if let Ok(date) = chrono::NaiveDate::parse_from_str(trimmed, format) {
                    if let Some(midnight) = date.and_hms_opt(0, 0, 0) {
                        job.posted_at = Some(
                            midnight
                                .and_utc()
                                .to_rfc3339_opts(chrono::SecondsFormat::Secs, false),
                        );
                    }
                    break;
                }
            }
        }
    }

    if let Some(remote_raw) = first(REMOTE_LABELS) {
        if job.is_remote.is_none() {
            let norm = remote_raw.trim().to_lowercase();
            if matches!(
                norm.as_str(),
                "yes" | "remote" | "fully remote" | "true" | "y"
            ) {
                job.is_remote = Some(true);
            } else if matches!(
                norm.as_str(),
                "no" | "on-site" | "onsite" | "in office" | "in-office" | "false" | "n"
            ) {
                job.is_remote = Some(false);
            }
        }
    }

    if let Some(description) = description {
        if !description.is_empty()
            && job
                .description
                .as_deref()
                .map(|existing| existing.is_empty())
                .unwrap_or(true)
        {
            job.description = Some(truncate_chars(&description, 25_000));
        }
    }
}
