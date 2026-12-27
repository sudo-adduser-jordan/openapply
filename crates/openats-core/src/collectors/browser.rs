use crate::error::{AppError, Result};

pub const OPENATS_USE_BROWSERBASE: &str = "OPENATS_USE_BROWSERBASE";
pub const OPENATS_DISABLE_BROWSERBASE: &str = "OPENATS_DISABLE_BROWSERBASE";
pub const BROWSERBASE_API_KEY: &str = "BROWSERBASE_API_KEY";
pub const BROWSERBASE_PROJECT_ID: &str = "BROWSERBASE_PROJECT_ID";
pub const PROXY: &str = "PROXY";
pub const OPENATS_USE_CLOAKBROWSER: &str = "OPENATS_USE_CLOAKBROWSER";
pub const OPENATS_CDP_URL: &str = "OPENATS_CDP_URL";
pub const BROWSERBASE_CDP_URL: &str = "BROWSERBASE_CDP_URL";
pub const BROWSERBASE_CONNECT_URL: &str = "BROWSERBASE_CONNECT_URL";
pub const CDP_URL: &str = "CDP_URL";
pub const TRUTHY_VALUES: &[&str] = &["1", "true", "yes", "on"];
pub const TRUTHY: &[&str] = TRUTHY_VALUES;

pub fn is_truthy(value: &str) -> bool {
    let lowered = value.to_lowercase();
    TRUTHY_VALUES.iter().any(|candidate| lowered == *candidate)
}

fn env_nonempty(name: &str) -> Option<String> {
    let value = std::env::var(name).ok()?;
    if value.is_empty() {
        None
    } else {
        Some(value)
    }
}

fn env_is_truthy(name: &str) -> bool {
    std::env::var(name)
        .ok()
        .map(|value| is_truthy(&value))
        .unwrap_or(false)
}

pub fn browserbase_disabled() -> bool {
    env_is_truthy(OPENATS_DISABLE_BROWSERBASE)
}

pub fn browserbase_is_enabled() -> bool {
    if browserbase_disabled() {
        return false;
    }
    env_is_truthy(OPENATS_USE_BROWSERBASE)
}

pub fn browserbase_api_key() -> Option<String> {
    env_nonempty(BROWSERBASE_API_KEY)
}

pub fn browserbase_project_id() -> Option<String> {
    env_nonempty(BROWSERBASE_PROJECT_ID)
}

pub fn require_browserbase_creds() -> Result<(String, String)> {
    let api_key = browserbase_api_key();
    let project_id = browserbase_project_id();
    match (api_key, project_id) {
        (Some(api_key), Some(project_id)) => Ok((api_key, project_id)),
        _ => Err(AppError::collector(
            "OPENATS_USE_BROWSERBASE is set but BROWSERBASE_API_KEY / \
             BROWSERBASE_PROJECT_ID are missing. Either configure both \
             or unset OPENATS_USE_BROWSERBASE.",
        )),
    }
}

pub fn browserbase_warn_disabled(collector_name: &str) {
    openapply_logging::error_fields(
        "collector_warning",
        serde_json::json!({
            "collector": collector_name,
            "reason": "browserbase_disabled",
            "message": "browser required; set OPENATS_USE_BROWSERBASE=1 with BROWSERBASE_API_KEY and BROWSERBASE_PROJECT_ID configured to enable; skipping",
        }),
    );
}

pub fn cloak_is_enabled() -> bool {
    if browserbase_disabled() {
        return false;
    }
    if let Ok(value) = std::env::var(OPENATS_USE_CLOAKBROWSER) {
        return is_truthy(&value);
    }
    if browserbase_is_enabled() {
        return true;
    }
    cdp_endpoint_from_env().is_some()
}

pub fn cloak_warn_disabled(collector_name: &str) {
    openapply_logging::error_fields(
        "collector_warning",
        serde_json::json!({
            "collector": collector_name,
            "reason": "cloakbrowser_disabled",
            "message": "browser required; install cloakbrowser to enable; skipping",
        }),
    );
}

pub fn cdp_endpoint_from_env() -> Option<String> {
    for name in [
        OPENATS_CDP_URL,
        BROWSERBASE_CDP_URL,
        BROWSERBASE_CONNECT_URL,
        CDP_URL,
    ] {
        if let Some(value) = env_nonempty(name) {
            let trimmed = value.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

pub fn evomi_proxy_from_env() -> Option<(String, String, String, String)> {
    let raw = match std::env::var(PROXY) {
        Ok(raw) if !raw.is_empty() => raw,
        _ => return None,
    };
    let rest = raw.replace("http://", "").replace("https://", "");
    let parts: Vec<&str> = rest.split(':').collect();
    if parts.len() != 4 {
        openapply_logging::error_fields(
            "config_warning",
            serde_json::json!({
                "operation": "proxy_parse",
                "reason": "invalid_shape",
                "message": "PROXY env var does not match host:port:user:pass shape; ignoring",
            }),
        );
        return None;
    }
    Some((
        parts[0].to_string(),
        parts[1].to_string(),
        parts[2].to_string(),
        parts[3].to_string(),
    ))
}

pub fn evomi_proxy_url_from_env() -> Option<String> {
    let (host, port, _user, _password) = evomi_proxy_from_env()?;
    Some(format!("http://{host}:{port}"))
}

/// In-process CDP boundary for browser-backed collectors.
///
/// The Rust port has no embedded Chromium/Playwright runtime and no
/// WebSocket/CDP crate. When a browser-backed collector is enabled, this
/// checks for an optional external CDP endpoint and/or Browserbase
/// credentials, then reports a clear `Collector` error because this build
/// cannot drive the required browser session. It never falls back to
/// querying browser-protected ATS endpoints with plain HTTP.
pub fn require_browser_transport(collector_name: &str) -> Result<String> {
    if let Some(endpoint) = cdp_endpoint_from_env() {
        match url::Url::parse(&endpoint) {
            Ok(parsed) if matches!(parsed.scheme(), "ws" | "wss" | "http" | "https") => {}
            Ok(parsed) => {
                return Err(AppError::collector(format!(
                    "{collector_name}: external CDP endpoint uses unsupported scheme `{}`. \
                     Cannot collect {collector_name} without a browser transport.",
                    parsed.scheme()
                )));
            }
            Err(error) => {
                return Err(AppError::collector(format!(
                    "{collector_name}: invalid external CDP endpoint `{endpoint}` ({error}). \
                     Cannot collect {collector_name} without a browser transport."
                )));
            }
        }
        return Err(AppError::collector(format!(
            "{collector_name}: external CDP endpoint `{endpoint}` is configured, but the \
             in-process CDP browser transport is unavailable in this build. Cannot collect \
             {collector_name} without a browser session."
        )));
    }
    if browserbase_is_enabled() {
        let _ = require_browserbase_creds()?;
        return Err(AppError::collector(format!(
            "{collector_name}: Browserbase is enabled, but the in-process CDP browser \
             transport is unavailable in this build. Cannot collect {collector_name} without \
             a browser session."
        )));
    }
    Err(AppError::collector(format!(
        "{collector_name}: cloakbrowser is enabled but no external CDP/Browserbase endpoint \
         is configured. Cannot collect {collector_name} without a browser session."
    )))
}
