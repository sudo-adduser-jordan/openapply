use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio::sync::{broadcast, mpsc, oneshot, Mutex as AsyncMutex, OwnedSemaphorePermit, Semaphore};
use tokio_tungstenite::tungstenite::Message;

use crate::error::{AppError, Result};

pub const OPENATS_USE_BROWSERBASE: &str = "OPENATS_USE_BROWSERBASE";
pub const OPENATS_DISABLE_BROWSERBASE: &str = "OPENATS_DISABLE_BROWSERBASE";
pub const OPENATS_DISABLE_BROWSER: &str = "OPENATS_DISABLE_BROWSER";
pub const OPENATS_CHROMIUM_BIN: &str = "OPENATS_CHROMIUM_BIN";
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

const BROWSER_COMMAND_TIMEOUT: Duration = Duration::from_secs(15);
const BROWSER_LAUNCH_TIMEOUT: Duration = Duration::from_secs(20);
const BROWSER_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_BROWSER_PAGES: usize = 4;
const LOCAL_CHROMIUM_CANDIDATES: &[&str] = &[
    "/usr/bin/chromium",
    "/usr/bin/chromium-browser",
    "/snap/bin/chromium",
];

pub fn is_truthy(value: &str) -> bool {
    let lowered = value.to_lowercase();
    TRUTHY_VALUES.iter().any(|candidate| lowered == *candidate)
}

fn env_nonempty(name: &str) -> Option<String> {
    let value = std::env::var(name).ok()?;
    let trimmed = value.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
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

pub fn browser_disabled() -> bool {
    env_is_truthy(OPENATS_DISABLE_BROWSER)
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
        json!({
            "collector": collector_name,
            "reason": "browserbase_disabled",
            "message": "browser required; set OPENATS_USE_BROWSERBASE=1 with BROWSERBASE_API_KEY and BROWSERBASE_PROJECT_ID configured to enable; skipping",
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
            return Some(value);
        }
    }
    None
}

fn find_in_path(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    for directory in std::env::split_paths(&path) {
        let candidate = directory.join(name);
        if is_executable_file(&candidate) {
            return Some(candidate);
        }
    }
    None
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(metadata) = std::fs::metadata(path) else {
        return false;
    };
    if !metadata.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

pub fn chromium_binary() -> Option<PathBuf> {
    if let Some(explicit) = env_nonempty(OPENATS_CHROMIUM_BIN) {
        let candidate = PathBuf::from(explicit);
        if is_executable_file(&candidate) {
            return Some(candidate);
        }
        return None;
    }
    for candidate in LOCAL_CHROMIUM_CANDIDATES {
        let path = Path::new(candidate);
        if is_executable_file(path) {
            return Some(path.to_path_buf());
        }
    }
    find_in_path("chromium").or_else(|| find_in_path("chromium-browser"))
}

pub fn browser_is_enabled() -> bool {
    if browser_disabled() {
        return false;
    }
    if cdp_endpoint_from_env().is_some() {
        return true;
    }
    if browserbase_is_enabled() {
        return true;
    }
    chromium_binary().is_some()
}

pub fn cloak_is_enabled() -> bool {
    browser_is_enabled()
}

pub fn browser_warn_disabled(collector_name: &str) {
    let reason = if browser_disabled() {
        "browser_disabled"
    } else if env_nonempty(OPENATS_CHROMIUM_BIN).is_some() {
        "chromium_binary_missing"
    } else {
        "chromium_not_installed"
    };
    openapply_logging::error_fields(
        "collector_warning",
        json!({
            "collector": collector_name,
            "reason": reason,
            "message": "browser required; install chromium or set OPENATS_CDP_URL / OPENATS_CHROMIUM_BIN to enable; skipping",
        }),
    );
}

pub fn cloak_warn_disabled(collector_name: &str) {
    browser_warn_disabled(collector_name);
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
            json!({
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

pub fn require_browser_transport(collector_name: &str) -> Result<()> {
    if browser_disabled() {
        return Err(AppError::collector(format!(
            "{collector_name}: browser transport is disabled by {OPENATS_DISABLE_BROWSER}."
        )));
    }
    if cdp_endpoint_from_env().is_some() || browserbase_is_enabled() || chromium_binary().is_some()
    {
        return Ok(());
    }
    Err(AppError::collector(format!(
        "{collector_name}: no browser runtime is available. Install chromium or set \
         {OPENATS_CDP_URL} or {OPENATS_CHROMIUM_BIN}."
    )))
}

enum BrowserTarget {
    External { endpoint: String },
    Local { binary: PathBuf },
}

fn resolve_browser_target() -> Result<BrowserTarget> {
    if browser_disabled() {
        return Err(AppError::collector(format!(
            "browser transport is disabled by {OPENATS_DISABLE_BROWSER}"
        )));
    }
    if let Some(endpoint) = cdp_endpoint_from_env() {
        return Ok(BrowserTarget::External { endpoint });
    }
    if browserbase_is_enabled() {
        let _ = require_browserbase_creds()?;
        return Err(AppError::collector(
            "Browserbase is enabled but no CDP endpoint is configured. Set OPENATS_CDP_URL or BROWSERBASE_CDP_URL to a browser WebSocket/HTTP endpoint.",
        ));
    }
    if let Some(explicit) = env_nonempty(OPENATS_CHROMIUM_BIN) {
        let path = PathBuf::from(&explicit);
        if !is_executable_file(&path) {
            return Err(AppError::collector(format!(
                "{OPENATS_CHROMIUM_BIN} points to `{explicit}`, which is not an executable file."
            )));
        }
        return Ok(BrowserTarget::Local { binary: path });
    }
    chromium_binary()
        .map(|binary| BrowserTarget::Local { binary })
        .ok_or_else(|| {
            AppError::collector(format!(
                "no Chromium binary found. Install chromium or set {OPENATS_CHROMIUM_BIN} \
                 or {OPENATS_CDP_URL}."
            ))
        })
}

pub fn parse_devtools_active_port(raw: &str) -> Option<String> {
    let mut lines = raw.lines().map(str::trim).filter(|line| !line.is_empty());
    let port: u16 = lines.next()?.parse().ok()?;
    let path = lines.next()?;
    if !path.starts_with('/') {
        return None;
    }
    Some(format!("ws://127.0.0.1:{port}{path}"))
}

struct LocalChromium {
    child: Child,
    profile_dir: PathBuf,
}

impl LocalChromium {
    fn launch(binary: &Path) -> std::result::Result<Self, String> {
        let profile_dir =
            std::env::temp_dir().join(format!("openats-chromium-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&profile_dir)
            .map_err(|err| format!("failed to create Chromium profile dir: {err}"))?;
        let mut command = Command::new(binary);
        command
            .arg("--headless=new")
            .arg("--remote-debugging-address=127.0.0.1")
            .arg("--remote-debugging-port=0")
            .arg(format!("--user-data-dir={}", profile_dir.display()))
            .arg("--disable-gpu")
            .arg("--no-first-run")
            .arg("--no-default-browser-check")
            .arg("--disable-extensions")
            .arg("--disable-background-networking")
            .arg("--disable-sync")
            .arg("--disable-blink-features=AutomationControlled")
            .arg("--mute-audio")
            .arg("--hide-scrollbars")
            .arg("--window-size=1366,900")
            .arg("--user-agent=Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/159.0.0.0 Safari/537.36")
            .arg("about:blank")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let child = command
            .spawn()
            .map_err(|err| format!("failed to start Chromium `{}`: {err}", binary.display()))?;
        Ok(Self { child, profile_dir })
    }

    fn active_port_path(&self) -> PathBuf {
        self.profile_dir.join("DevToolsActivePort")
    }

    fn shutdown(mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.profile_dir);
    }
}

impl Drop for LocalChromium {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.profile_dir);
    }
}

async fn launch_local_chromium(binary: &Path, collector: &str) -> Result<(String, LocalChromium)> {
    let start = Instant::now();
    let mut local = LocalChromium::launch(binary).map_err(|message| {
        openapply_logging::error_fields(
            "browser_launch",
            json!({
                "operation": "browser_launch",
                "collector": collector,
                "mode": "local",
                "executable": binary.display().to_string(),
                "reason": message,
                "duration_ms": start.elapsed().as_millis(),
            }),
        );
        AppError::collector(format!("{collector}: {message}"))
    })?;
    let active_port_path = local.active_port_path();
    let deadline = Instant::now() + BROWSER_LAUNCH_TIMEOUT;
    loop {
        if active_port_path.exists() {
            if let Ok(raw) = std::fs::read_to_string(&active_port_path) {
                if let Some(ws_url) = parse_devtools_active_port(&raw) {
                    openapply_logging::info_fields(
                        "browser_launch",
                        json!({
                            "operation": "browser_launch",
                            "collector": collector,
                            "mode": "local",
                            "executable": binary.display().to_string(),
                            "duration_ms": start.elapsed().as_millis(),
                        }),
                    );
                    return Ok((ws_url, local));
                }
            }
        }
        if let Ok(Some(status)) = local.child.try_wait() {
            let message = format!("Chromium exited before opening DevTools (status {status})");
            openapply_logging::error_fields(
                "browser_launch",
                json!({
                    "operation": "browser_launch",
                    "collector": collector,
                    "mode": "local",
                    "executable": binary.display().to_string(),
                    "reason": message,
                    "duration_ms": start.elapsed().as_millis(),
                }),
            );
            local.shutdown();
            return Err(AppError::collector(format!("{collector}: {message}")));
        }
        if Instant::now() >= deadline {
            let message = format!(
                "Chromium did not expose a DevTools endpoint within {}s",
                BROWSER_LAUNCH_TIMEOUT.as_secs()
            );
            openapply_logging::error_fields(
                "browser_launch",
                json!({
                    "operation": "browser_launch",
                    "collector": collector,
                    "mode": "local",
                    "executable": binary.display().to_string(),
                    "reason": message,
                    "duration_ms": start.elapsed().as_millis(),
                }),
            );
            local.shutdown();
            return Err(AppError::collector(format!("{collector}: {message}")));
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

async fn resolve_browser_ws(endpoint: &str) -> Result<String> {
    let parsed = url::Url::parse(endpoint).map_err(|error| {
        AppError::collector(format!("invalid CDP endpoint `{endpoint}`: {error}"))
    })?;
    match parsed.scheme() {
        "ws" | "wss" => Ok(endpoint.to_string()),
        "http" | "https" => {
            let version_url = format!("{}/json/version", endpoint.trim_end_matches('/'));
            let client = reqwest::Client::builder()
                .timeout(BROWSER_CONNECT_TIMEOUT)
                .build()
                .map_err(|error| {
                    AppError::collector(format!("failed to build CDP HTTP client: {error}"))
                })?;
            let response = client.get(&version_url).send().await.map_err(|error| {
                AppError::collector(format!(
                    "failed to query CDP endpoint `{version_url}`: {error}"
                ))
            })?;
            if !response.status().is_success() {
                return Err(AppError::collector(format!(
                    "CDP endpoint `{version_url}` returned HTTP {}",
                    response.status().as_u16()
                )));
            }
            let payload: Value = response.json().await.map_err(|error| {
                AppError::collector(format!(
                    "CDP endpoint `{version_url}` returned invalid JSON: {error}"
                ))
            })?;
            payload
                .get("webSocketDebuggerUrl")
                .and_then(Value::as_str)
                .filter(|value| !value.is_empty())
                .map(|value| value.to_string())
                .ok_or_else(|| {
                    AppError::collector(format!(
                        "CDP endpoint `{version_url}` did not expose webSocketDebuggerUrl"
                    ))
                })
        }
        scheme => Err(AppError::collector(format!(
            "unsupported CDP endpoint scheme `{scheme}` in `{endpoint}`"
        ))),
    }
}

type CdpReply = std::result::Result<Value, String>;

struct CdpShared {
    next_id: AtomicU64,
    pending: StdMutex<HashMap<u64, oneshot::Sender<CdpReply>>>,
    events: broadcast::Sender<Value>,
    closed: AtomicBool,
}

struct CdpConnection {
    shared: Arc<CdpShared>,
    write_tx: mpsc::UnboundedSender<Message>,
}

impl CdpConnection {
    async fn connect(ws_url: &str) -> Result<Arc<Self>> {
        let (stream, _response) = tokio::time::timeout(
            BROWSER_CONNECT_TIMEOUT,
            tokio_tungstenite::connect_async(ws_url.to_string()),
        )
        .await
        .map_err(|_| {
            AppError::collector(format!("timed out connecting to CDP endpoint `{ws_url}`"))
        })?
        .map_err(|error| {
            AppError::collector(format!(
                "failed to connect to CDP endpoint `{ws_url}`: {error}"
            ))
        })?;
        let (mut sink, mut stream) = stream.split();
        let (write_tx, mut write_rx) = mpsc::unbounded_channel::<Message>();
        let (events, _) = broadcast::channel::<Value>(2048);
        let shared = Arc::new(CdpShared {
            next_id: AtomicU64::new(1),
            pending: StdMutex::new(HashMap::new()),
            events,
            closed: AtomicBool::new(false),
        });

        let writer_shared = shared.clone();
        tokio::spawn(async move {
            while let Some(message) = write_rx.recv().await {
                if sink.send(message).await.is_err() {
                    writer_shared.closed.store(true, Ordering::SeqCst);
                    break;
                }
            }
            let _ = sink.close().await;
        });

        let reader_shared = shared.clone();
        tokio::spawn(async move {
            while let Some(message) = stream.next().await {
                let message = match message {
                    Ok(message) => message,
                    Err(_) => break,
                };
                match message {
                    Message::Text(text) => {
                        if let Ok(payload) = serde_json::from_str::<Value>(&text) {
                            route_cdp_message(&reader_shared, payload);
                        }
                    }
                    Message::Close(_) => break,
                    _ => {}
                }
            }
            reader_shared.closed.store(true, Ordering::SeqCst);
            let mut pending = reader_shared
                .pending
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            for (_, sender) in pending.drain() {
                let _ = sender.send(Err("CDP connection closed".to_string()));
            }
        });

        Ok(Arc::new(Self { shared, write_tx }))
    }

    fn subscribe(&self) -> broadcast::Receiver<Value> {
        self.shared.events.subscribe()
    }

    async fn command(
        &self,
        session_id: Option<&str>,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value> {
        if self.shared.closed.load(Ordering::SeqCst) {
            return Err(AppError::collector("CDP connection is closed"));
        }
        let id = self.shared.next_id.fetch_add(1, Ordering::SeqCst);
        let mut message = json!({
            "id": id,
            "method": method,
            "params": params,
        });
        if let Some(session_id) = session_id {
            message["sessionId"] = Value::String(session_id.to_string());
        }
        let (sender, receiver) = oneshot::channel();
        self.shared
            .pending
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .insert(id, sender);
        let text = message.to_string();
        if self.write_tx.send(Message::Text(text.into())).is_err() {
            self.shared
                .pending
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .remove(&id);
            return Err(AppError::collector("failed to write CDP command"));
        }
        match tokio::time::timeout(timeout, receiver).await {
            Ok(Ok(Ok(value))) => Ok(value),
            Ok(Ok(Err(message))) => Err(AppError::collector(format!(
                "CDP {method} failed: {message}"
            ))),
            Ok(Err(_)) => Err(AppError::collector(format!(
                "CDP {method} response channel closed"
            ))),
            Err(_) => {
                self.shared
                    .pending
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .remove(&id);
                Err(AppError::collector(format!(
                    "CDP {method} timed out after {}s",
                    timeout.as_secs_f64()
                )))
            }
        }
    }

    fn send_without_response(&self, method: &str, params: Value) {
        if self.shared.closed.load(Ordering::SeqCst) {
            return;
        }
        let id = self.shared.next_id.fetch_add(1, Ordering::SeqCst);
        let message = json!({
            "id": id,
            "method": method,
            "params": params,
        });
        let _ = self
            .write_tx
            .send(Message::Text(message.to_string().into()));
    }
}

fn route_cdp_message(shared: &CdpShared, payload: Value) {
    if let Some(id) = payload.get("id").and_then(Value::as_u64) {
        let sender = shared
            .pending
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(&id);
        if let Some(sender) = sender {
            let reply = if let Some(error) = payload.get("error") {
                let message = error
                    .get("message")
                    .and_then(Value::as_str)
                    .map(|value| value.to_string())
                    .unwrap_or_else(|| error.to_string());
                Err(message)
            } else {
                Ok(payload.get("result").cloned().unwrap_or(Value::Null))
            };
            let _ = sender.send(reply);
        }
    } else if payload.get("method").is_some() {
        let _ = shared.events.send(payload);
    }
}

pub struct BrowserRuntime {
    connection: AsyncMutex<Option<Arc<CdpConnection>>>,
    local: StdMutex<Option<LocalChromium>>,
    page_slots: Arc<Semaphore>,
}

impl Default for BrowserRuntime {
    fn default() -> Self {
        Self::new()
    }
}

impl BrowserRuntime {
    pub fn new() -> Self {
        Self {
            connection: AsyncMutex::new(None),
            local: StdMutex::new(None),
            page_slots: Arc::new(Semaphore::new(MAX_BROWSER_PAGES)),
        }
    }

    async fn connection(&self, collector: &str) -> Result<Arc<CdpConnection>> {
        let mut guard = self.connection.lock().await;
        if let Some(connection) = guard.as_ref() {
            if !connection.shared.closed.load(Ordering::SeqCst) {
                return Ok(connection.clone());
            }
            *guard = None;
        }
        let start = Instant::now();
        let target = resolve_browser_target().map_err(|error| {
            openapply_logging::error_fields(
                "browser_launch",
                json!({
                    "operation": "browser_launch",
                    "collector": collector,
                    "reason": error.to_string(),
                    "duration_ms": start.elapsed().as_millis(),
                }),
            );
            error
        })?;
        let (ws_url, local) = match target {
            BrowserTarget::External { endpoint } => {
                let ws_url = resolve_browser_ws(&endpoint).await.map_err(|error| {
                    openapply_logging::error_fields(
                        "browser_launch",
                        json!({
                            "operation": "browser_launch",
                            "collector": collector,
                            "mode": "external",
                            "endpoint": endpoint,
                            "reason": error.to_string(),
                            "duration_ms": start.elapsed().as_millis(),
                        }),
                    );
                    error
                })?;
                (ws_url, None)
            }
            BrowserTarget::Local { binary } => {
                let (ws_url, local) = launch_local_chromium(&binary, collector).await?;
                (ws_url, Some(local))
            }
        };
        let ws_host = url::Url::parse(&ws_url)
            .ok()
            .and_then(|url| url.host_str().map(|host| host.to_string()))
            .unwrap_or_default();
        let connection = match CdpConnection::connect(&ws_url).await {
            Ok(connection) => connection,
            Err(error) => {
                if let Some(local) = local {
                    local.shutdown();
                }
                openapply_logging::error_fields(
                    "browser_launch",
                    json!({
                        "operation": "browser_launch",
                        "collector": collector,
                        "ws_host": ws_host,
                        "reason": error.to_string(),
                        "duration_ms": start.elapsed().as_millis(),
                    }),
                );
                return Err(error);
            }
        };
        if let Some(local) = local {
            *self.local.lock().unwrap_or_else(|error| error.into_inner()) = Some(local);
        } else {
            openapply_logging::info_fields(
                "browser_launch",
                json!({
                    "operation": "browser_launch",
                    "collector": collector,
                    "mode": "external",
                    "ws_host": ws_host,
                    "duration_ms": start.elapsed().as_millis(),
                }),
            );
        }
        *guard = Some(connection.clone());
        Ok(connection)
    }

    pub async fn open_page(&self, collector: &str) -> Result<BrowserPage> {
        let permit = self
            .page_slots
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| AppError::collector("browser page pool is closed"))?;
        let connection = self.connection(collector).await?;
        let target = connection
            .command(
                None,
                "Target.createTarget",
                json!({ "url": "about:blank" }),
                BROWSER_COMMAND_TIMEOUT,
            )
            .await?;
        let target_id = target
            .get("targetId")
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| AppError::collector("CDP did not return a target id"))?
            .to_string();
        let attached = connection
            .command(
                None,
                "Target.attachToTarget",
                json!({ "targetId": target_id, "flatten": true }),
                BROWSER_COMMAND_TIMEOUT,
            )
            .await;
        let session_id = match attached {
            Ok(value) => value
                .get("sessionId")
                .and_then(Value::as_str)
                .filter(|value| !value.is_empty())
                .map(|value| value.to_string())
                .ok_or_else(|| AppError::collector("CDP did not return an attached session id"))?,
            Err(error) => {
                connection
                    .send_without_response("Target.closeTarget", json!({ "targetId": target_id }));
                return Err(error);
            }
        };
        Ok(BrowserPage {
            connection,
            session_id,
            target_id,
            _permit: permit,
            closed: AtomicBool::new(false),
        })
    }

    pub async fn shutdown(&self) {
        let mut guard = self.connection.lock().await;
        if let Some(connection) = guard.take() {
            if connection.shared.closed.load(Ordering::SeqCst) {
                drop(connection);
            }
        }
        let local = self
            .local
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .take();
        if let Some(local) = local {
            local.shutdown();
        }
    }
}

pub struct CapturedResponse {
    pub url: String,
    pub status: u16,
    pub mime_type: String,
    pub body: String,
}

#[derive(Clone)]
struct ResponseCandidate {
    request_id: String,
    url: String,
    status: u16,
    mime_type: String,
}

pub struct BrowserPage {
    connection: Arc<CdpConnection>,
    session_id: String,
    target_id: String,
    _permit: OwnedSemaphorePermit,
    closed: AtomicBool,
}

impl BrowserPage {
    async fn command(&self, method: &str, params: Value, timeout: Duration) -> Result<Value> {
        self.connection
            .command(Some(&self.session_id), method, params, timeout)
            .await
    }

    fn event_matches(&self, event: &Value) -> bool {
        event.get("sessionId").and_then(Value::as_str) == Some(self.session_id.as_str())
    }

    pub async fn navigate(&self, url: &str, timeout: Duration) -> Result<()> {
        let deadline = Instant::now() + timeout;
        let mut events = self.connection.subscribe();
        self.command("Page.enable", json!({}), timeout).await?;
        self.command("Network.enable", json!({}), timeout).await?;
        let result = self
            .command("Page.navigate", json!({ "url": url }), timeout)
            .await?;
        if let Some(error_text) = result
            .get("errorText")
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
        {
            return Err(AppError::collector(format!(
                "browser navigation to `{url}` failed: {error_text}"
            )));
        }
        self.wait_for_load(&mut events, deadline, url).await
    }

    async fn wait_for_load(
        &self,
        events: &mut broadcast::Receiver<Value>,
        deadline: Instant,
        url: &str,
    ) -> Result<()> {
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(AppError::collector(format!(
                    "browser navigation to `{url}` timed out waiting for load"
                )));
            }
            match tokio::time::timeout(remaining, events.recv()).await {
                Ok(Ok(event)) => {
                    if self.event_matches(&event)
                        && event.get("method").and_then(Value::as_str)
                            == Some("Page.loadEventFired")
                    {
                        return Ok(());
                    }
                }
                Ok(Err(broadcast::error::RecvError::Lagged(_))) => continue,
                Ok(Err(broadcast::error::RecvError::Closed)) => {
                    return Err(AppError::collector("browser event stream closed"));
                }
                Err(_) => {
                    return Err(AppError::collector(format!(
                        "browser navigation to `{url}` timed out waiting for load"
                    )));
                }
            }
        }
    }

    pub async fn evaluate(&self, expression: &str, timeout: Duration) -> Result<Value> {
        let result = self
            .command(
                "Runtime.evaluate",
                json!({
                    "expression": expression,
                    "awaitPromise": true,
                    "returnByValue": true,
                    "userGesture": true,
                }),
                timeout,
            )
            .await?;
        if let Some(exception) = result.get("exceptionDetails") {
            let message = exception
                .get("exception")
                .and_then(|value| value.get("description"))
                .and_then(Value::as_str)
                .or_else(|| exception.get("text").and_then(Value::as_str))
                .unwrap_or("JavaScript evaluation failed");
            return Err(AppError::collector(format!(
                "browser evaluation failed: {message}"
            )));
        }
        let remote = result.get("result").cloned().unwrap_or(Value::Null);
        if let Some(value) = remote.get("value") {
            return Ok(value.clone());
        }
        Ok(remote)
    }

    pub async fn navigate_and_capture_json(
        &self,
        url: &str,
        timeout: Duration,
        settle: Duration,
    ) -> Result<Vec<CapturedResponse>> {
        let overall_deadline = Instant::now() + timeout;
        let mut events = self.connection.subscribe();
        self.command("Page.enable", json!({}), timeout).await?;
        self.command("Network.enable", json!({}), timeout).await?;
        let result = self
            .command("Page.navigate", json!({ "url": url }), timeout)
            .await?;
        if let Some(error_text) = result
            .get("errorText")
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
        {
            return Err(AppError::collector(format!(
                "browser navigation to `{url}` failed: {error_text}"
            )));
        }
        let mut loaded = false;
        let mut settle_deadline: Option<Instant> = None;
        let mut candidates: Vec<ResponseCandidate> = Vec::new();
        let mut seen_requests: HashSet<String> = HashSet::new();
        loop {
            let deadline = match settle_deadline {
                Some(deadline) => deadline.min(overall_deadline),
                None => overall_deadline,
            };
            if Instant::now() >= deadline {
                if loaded {
                    break;
                }
                return Err(AppError::collector(format!(
                    "browser navigation to `{url}` timed out waiting for load"
                )));
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            match tokio::time::timeout(remaining, events.recv()).await {
                Ok(Ok(event)) => {
                    if !self.event_matches(&event) {
                        continue;
                    }
                    match event.get("method").and_then(Value::as_str) {
                        Some("Network.responseReceived") => {
                            let Some(params) = event.get("params") else {
                                continue;
                            };
                            let Some(request_id) = params.get("requestId").and_then(Value::as_str)
                            else {
                                continue;
                            };
                            if !seen_requests.insert(request_id.to_string()) {
                                continue;
                            }
                            let Some(response) = params.get("response") else {
                                continue;
                            };
                            let response_url = response
                                .get("url")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_string();
                            let mime_type = response
                                .get("mimeType")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_lowercase();
                            let resource_type =
                                params.get("type").and_then(Value::as_str).unwrap_or("");
                            let is_json = mime_type.contains("json")
                                || response_url.contains("graphql")
                                || resource_type.eq_ignore_ascii_case("XHR")
                                || resource_type.eq_ignore_ascii_case("Fetch");
                            if !is_json {
                                continue;
                            }
                            let status =
                                response.get("status").and_then(Value::as_u64).unwrap_or(0) as u16;
                            candidates.push(ResponseCandidate {
                                request_id: request_id.to_string(),
                                url: response_url,
                                status,
                                mime_type,
                            });
                        }
                        Some("Page.loadEventFired") => {
                            loaded = true;
                            if settle.is_zero() {
                                break;
                            }
                            settle_deadline = Some(Instant::now() + settle);
                        }
                        _ => {}
                    }
                }
                Ok(Err(broadcast::error::RecvError::Lagged(_))) => continue,
                Ok(Err(broadcast::error::RecvError::Closed)) => {
                    return Err(AppError::collector("browser event stream closed"));
                }
                Err(_) => {
                    if loaded {
                        break;
                    }
                    return Err(AppError::collector(format!(
                        "browser navigation to `{url}` timed out waiting for load"
                    )));
                }
            }
        }
        let mut responses = Vec::new();
        for candidate in candidates {
            let body = self
                .command(
                    "Network.getResponseBody",
                    json!({ "requestId": candidate.request_id }),
                    BROWSER_COMMAND_TIMEOUT,
                )
                .await
                .ok()
                .and_then(|value| {
                    value
                        .get("body")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                });
            if let Some(body) = body {
                responses.push(CapturedResponse {
                    url: candidate.url,
                    status: candidate.status,
                    mime_type: candidate.mime_type,
                    body,
                });
            }
        }
        Ok(responses)
    }

    pub async fn fetch_text(&self, url: &str, timeout: Duration) -> Result<String> {
        let url_literal = serde_json::to_string(url)?;
        let expression = format!(
            r#"(async () => {{
                try {{
                    const response = await fetch({url_literal}, {{
                        credentials: "include",
                        headers: {{ "Accept": "application/json, text/plain, */*" }}
                    }});
                    const text = await response.text();
                    return {{ status: response.status, ok: response.ok, text }};
                }} catch (error) {{
                    return {{ error: String(error) }};
                }}
            }})()"#
        );
        let value = self.evaluate(&expression, timeout).await?;
        if let Some(error) = value.get("error").and_then(Value::as_str) {
            return Err(AppError::collector(format!(
                "browser fetch of `{url}` failed: {error}"
            )));
        }
        let status = value.get("status").and_then(Value::as_u64).unwrap_or(0) as u16;
        let text = value
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        if !(200..300).contains(&status) {
            return Err(AppError::collector(format!(
                "browser fetch of `{url}` returned HTTP {status}"
            )));
        }
        Ok(text)
    }

    pub async fn fetch_json(&self, url: &str, timeout: Duration) -> Result<Value> {
        let text = self.fetch_text(url, timeout).await?;
        serde_json::from_str(&text).map_err(|error| {
            AppError::collector(format!(
                "browser fetch of `{url}` returned invalid JSON: {error}"
            ))
        })
    }

    pub async fn html(&self, timeout: Duration) -> Result<String> {
        let value = self
            .evaluate(
                "document.documentElement ? document.documentElement.outerHTML : ''",
                timeout,
            )
            .await?;
        Ok(value.as_str().unwrap_or("").to_string())
    }

    pub async fn close(&self) {
        if !self.closed.swap(true, Ordering::SeqCst) {
            let _ = self
                .connection
                .command(
                    None,
                    "Target.closeTarget",
                    json!({ "targetId": self.target_id }),
                    Duration::from_secs(5),
                )
                .await;
        }
    }
}

impl Drop for BrowserPage {
    fn drop(&mut self) {
        if !self.closed.swap(true, Ordering::SeqCst) {
            self.connection
                .send_without_response("Target.closeTarget", json!({ "targetId": self.target_id }));
        }
    }
}

pub async fn fetch_page_html(
    runtime: &Arc<BrowserRuntime>,
    collector: &str,
    url: &str,
    timeout: Duration,
) -> Result<String> {
    let page = runtime.open_page(collector).await?;
    page.navigate(url, timeout).await?;
    let html = page.html(timeout).await;
    page.close().await;
    html
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_devtools_active_port() {
        let raw = "9222\n/devtools/browser/abc-123\n";
        assert_eq!(
            parse_devtools_active_port(raw).as_deref(),
            Some("ws://127.0.0.1:9222/devtools/browser/abc-123")
        );
        assert!(parse_devtools_active_port("not-a-port\n/devtools").is_none());
        assert!(parse_devtools_active_port("9222\nrelative").is_none());
    }

    #[test]
    fn truthy_values_are_normalized() {
        assert!(is_truthy("YES"));
        assert!(is_truthy("1"));
        assert!(!is_truthy("0"));
    }

    #[tokio::test]
    async fn local_chromium_roundtrip() {
        if browser_disabled() || chromium_binary().is_none() {
            return;
        }
        let runtime = Arc::new(BrowserRuntime::new());
        let page = runtime.open_page("browser_test").await.unwrap();
        page.navigate(
            "data:text/html,<html><body><h1 id='title'>ready</h1></body></html>",
            Duration::from_secs(10),
        )
        .await
        .unwrap();
        let title = page
            .evaluate(
                "document.getElementById('title').textContent",
                Duration::from_secs(5),
            )
            .await
            .unwrap();
        assert_eq!(title.as_str(), Some("ready"));
        page.close().await;
        runtime.shutdown().await;
    }
}
