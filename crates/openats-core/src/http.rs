use std::time::Duration;

use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use reqwest::{Method, Response};
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::error::{AppError, Result};

const RETRYABLE_STATUSES: &[u16] = &[403, 429, 502, 503, 504];
const USER_AGENT: &str = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/143.0.0.0 Safari/537.36";

#[derive(Debug, Clone)]
pub struct RequestOptions {
    pub headers: HeaderMap,
    pub json: Option<Value>,
    pub params: Vec<(String, String)>,
    pub max_retries: u32,
    pub retry_base_delay: f64,
    pub retryable_statuses: Vec<u16>,
    pub allow_not_found: bool,
}

impl Default for RequestOptions {
    fn default() -> Self {
        Self {
            headers: HeaderMap::new(),
            json: None,
            params: Vec::new(),
            max_retries: 3,
            retry_base_delay: 1.5,
            retryable_statuses: RETRYABLE_STATUSES.to_vec(),
            allow_not_found: false,
        }
    }
}

#[derive(Clone)]
pub struct HttpClient {
    client: reqwest::Client,
}

impl Default for HttpClient {
    fn default() -> Self {
        Self::new().expect("failed to build HTTP client")
    }
}

impl HttpClient {
    pub fn new() -> Result<Self> {
        let mut builder = reqwest::Client::builder()
            .user_agent(USER_AGENT)
            .cookie_store(true)
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(60))
            .redirect(reqwest::redirect::Policy::limited(10));
        if let Some(proxy_url) = configured_proxy_url() {
            if let Ok(proxy) = reqwest::Proxy::all(&proxy_url) {
                builder = builder.proxy(proxy);
            }
        }
        let client = builder.build()?;
        Ok(Self { client })
    }

    pub fn inner(&self) -> &reqwest::Client {
        &self.client
    }

    pub async fn request(
        &self,
        method: Method,
        url: &str,
        options: RequestOptions,
    ) -> Result<Response> {
        let mut last_status = None;
        let max_retries = options.max_retries.max(1);
        let request_url = if options.params.is_empty() {
            url.to_string()
        } else {
            match url::Url::parse(url) {
                Ok(mut parsed) => {
                    {
                        let mut pairs = parsed.query_pairs_mut();
                        for (key, value) in &options.params {
                            pairs.append_pair(key, value);
                        }
                    }
                    parsed.to_string()
                }
                Err(_) => url.to_string(),
            }
        };
        for attempt in 1..=max_retries {
            let mut request = self.client.request(method.clone(), &request_url);
            request = request.headers(options.headers.clone());
            if let Some(body) = &options.json {
                request = request.json(body);
            }
            let response = match request.send().await {
                Ok(response) => response,
                Err(error) => {
                    if attempt == max_retries {
                        return Err(AppError::Collector(format!("Request failed: {error}")));
                    }
                    tokio::time::sleep(Duration::from_secs_f64(
                        options.retry_base_delay * attempt as f64,
                    ))
                    .await;
                    continue;
                }
            };
            let status = response.status().as_u16();
            if status == 200 {
                return Ok(response);
            }
            if status == 404 {
                if options.allow_not_found {
                    return Ok(response);
                }
                return Err(AppError::CompanyNotFound(format!(
                    "Resource not found for {url}"
                )));
            }
            let retryable =
                options.retryable_statuses.contains(&status) || (500..600).contains(&status);
            if retryable {
                last_status = Some(status);
                if attempt == max_retries {
                    return Err(AppError::Collector(format!(
                        "{url} returned {status} after {max_retries} retries"
                    )));
                }
                let default_delay = options.retry_base_delay * 2_f64.powi(attempt as i32);
                let delay = response
                    .headers()
                    .get("Retry-After")
                    .and_then(|value| value.to_str().ok())
                    .and_then(|value| parse_retry_after(value, default_delay))
                    .unwrap_or(default_delay);
                tokio::time::sleep(Duration::from_secs_f64(delay.max(0.0))).await;
                continue;
            }
            return Err(AppError::Status(status));
        }
        Err(AppError::Collector(match last_status {
            Some(status) => format!("{url} exhausted retries: HTTP {status}"),
            None => format!("{url} exhausted retries"),
        }))
    }

    pub async fn get(&self, url: &str) -> Result<Response> {
        self.request(Method::GET, url, RequestOptions::default())
            .await
    }

    pub async fn get_with_headers(&self, url: &str, headers: HeaderMap) -> Result<Response> {
        self.request(
            Method::GET,
            url,
            RequestOptions {
                headers,
                ..Default::default()
            },
        )
        .await
    }

    pub async fn get_text(&self, url: &str) -> Result<String> {
        Ok(self.get(url).await?.text().await?)
    }

    pub async fn get_json<T: DeserializeOwned>(&self, url: &str) -> Result<T> {
        Ok(self.get(url).await?.json::<T>().await?)
    }

    pub async fn post_json(&self, url: &str, body: Value) -> Result<Response> {
        self.request(
            Method::POST,
            url,
            RequestOptions {
                json: Some(body),
                ..Default::default()
            },
        )
        .await
    }

    pub async fn post_json_with_headers(
        &self,
        url: &str,
        body: Value,
        headers: HeaderMap,
    ) -> Result<Response> {
        self.request(
            Method::POST,
            url,
            RequestOptions {
                headers,
                json: Some(body),
                ..Default::default()
            },
        )
        .await
    }

    pub async fn head(&self, url: &str) -> Result<Response> {
        self.request(Method::HEAD, url, RequestOptions::default())
            .await
    }
}

fn configured_proxy_url() -> Option<String> {
    if let Some(value) = raw_proxy_env() {
        return Some(value);
    }
    for name in [
        "HTTPS_PROXY",
        "https_proxy",
        "ALL_PROXY",
        "all_proxy",
        "HTTP_PROXY",
        "http_proxy",
    ] {
        if let Ok(value) = std::env::var(name) {
            let trimmed = value.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

fn raw_proxy_env() -> Option<String> {
    let value = std::env::var("PROXY").ok()?;
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.contains("://") {
        return Some(trimmed.to_string());
    }
    let parts: Vec<&str> = trimmed.split(':').collect();
    if parts.len() == 4 {
        return Some(format!(
            "http://{}:{}@{}:{}",
            parts[2], parts[3], parts[0], parts[1]
        ));
    }
    Some(format!("http://{trimmed}"))
}

fn parse_retry_after(value: &str, _default: f64) -> Option<f64> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.chars().all(|ch| ch.is_ascii_digit() || ch == '.') {
        return trimmed.parse::<f64>().ok();
    }
    let parsed = chrono::DateTime::parse_from_rfc2822(trimmed).ok()?;
    let now = chrono::Utc::now();
    let delay = (parsed.with_timezone(&chrono::Utc) - now).num_milliseconds() as f64 / 1000.0;
    Some(delay.max(0.0))
}

pub fn header_map(pairs: &[(&str, &str)]) -> HeaderMap {
    let mut map = HeaderMap::new();
    for (name, value) in pairs {
        if let (Ok(name), Ok(value)) = (
            HeaderName::from_bytes(name.as_bytes()),
            HeaderValue::from_str(value),
        ) {
            map.insert(name, value);
        }
    }
    map
}

pub fn form_params(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
    pairs
        .iter()
        .map(|(key, value)| (key.to_string(), value.to_string()))
        .collect()
}
