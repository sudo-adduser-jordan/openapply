use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::{Map, Value};

const MAX_STRING_LEN: usize = 2048;
const MAX_FIELD_DEPTH: usize = 4;

static LOGGER: OnceLock<Logger> = OnceLock::new();

#[derive(Debug, Clone)]
pub struct LoggerConfig {
    pub log_dir: PathBuf,
    pub max_bytes: u64,
    pub max_files: usize,
    pub mirror_stderr: bool,
}

#[derive(Clone)]
struct Logger {
    tx: Option<Sender<Map<String, Value>>>,
    base: Arc<Map<String, Value>>,
    mirror_stderr: bool,
}

impl Logger {
    fn emit(&self, mut record: Map<String, Value>) {
        record.insert(
            "timestamp".to_string(),
            Value::String(chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)),
        );
        for (key, value) in self.base.iter() {
            record.entry(key.clone()).or_insert_with(|| value.clone());
        }
        for value in record.values_mut() {
            sanitize_value(value, 0);
        }
        if self.mirror_stderr {
            match serde_json::to_string(&record) {
                Ok(line) => eprintln!("{line}"),
                Err(error) => {
                    eprintln!("{{\"event\":\"log_serialization_failed\",\"error\":\"{error}\"}}")
                }
            }
        }
        if let Some(tx) = &self.tx {
            let _ = tx.send(record);
        }
    }
}

pub fn init(config: LoggerConfig, base: Map<String, Value>) {
    if LOGGER.get().is_some() {
        return;
    }
    let base = Arc::new(base);
    let (tx, rx) = mpsc::channel::<Map<String, Value>>();
    match open_log_file(&config.log_dir) {
        Ok((file, size)) => {
            let logger = Logger {
                tx: Some(tx.clone()),
                base: base.clone(),
                mirror_stderr: config.mirror_stderr,
            };
            let _ = LOGGER.set(logger);
            let log_dir = config.log_dir.clone();
            let max_bytes = config.max_bytes.max(1024);
            let max_files = config.max_files.max(1);
            std::thread::Builder::new()
                .name("openapply-log-writer".to_string())
                .spawn(move || writer_loop(rx, file, size, log_dir, max_bytes, max_files))
                .ok();
        }
        Err(_) => {
            let _ = LOGGER.set(Logger {
                tx: None,
                base,
                mirror_stderr: true,
            });
        }
    }
}

fn open_log_file(dir: &Path) -> io::Result<(File, u64)> {
    fs::create_dir_all(dir)?;
    let path = dir.join("openapply.jsonl");
    let file = OpenOptions::new().create(true).append(true).open(&path)?;
    let size = file.metadata().map(|meta| meta.len()).unwrap_or(0);
    Ok((file, size))
}

fn writer_loop(
    rx: mpsc::Receiver<Map<String, Value>>,
    mut file: File,
    mut size: u64,
    log_dir: PathBuf,
    max_bytes: u64,
    max_files: usize,
) {
    while let Ok(record) = rx.recv() {
        let Ok(mut line) = serde_json::to_string(&record) else {
            continue;
        };
        line.push('\n');
        let line_bytes = line.len() as u64;
        if size > 0 && size.saturating_add(line_bytes) > max_bytes {
            rotate_logs(&log_dir, max_files);
            match open_log_file(&log_dir) {
                Ok((rotated, rotated_size)) => {
                    file = rotated;
                    size = rotated_size;
                }
                Err(_) => continue,
            }
        }
        if file.write_all(line.as_bytes()).is_err() {
            continue;
        }
        let _ = file.flush();
        size = size.saturating_add(line_bytes);
    }
}

fn rotate_logs(log_dir: &Path, max_files: usize) {
    let base = log_dir.join("openapply.jsonl");
    for index in (1..max_files).rev() {
        let from = log_dir.join(format!("openapply.{index}.jsonl"));
        let to = log_dir.join(format!("openapply.{}.jsonl", index + 1));
        if from.exists() {
            let _ = fs::rename(&from, &to);
        }
    }
    let first = log_dir.join("openapply.1.jsonl");
    if max_files > 1 {
        let _ = fs::rename(&base, &first);
    } else {
        let _ = fs::remove_file(&base);
    }
    let oldest = log_dir.join(format!("openapply.{max_files}.jsonl"));
    let _ = fs::remove_file(oldest);
}

pub fn emit_event(event: &str, outcome: &str, mut fields: Map<String, Value>) {
    let Some(logger) = LOGGER.get() else {
        return;
    };
    fields.insert("event".to_string(), Value::String(event.to_string()));
    fields.insert("outcome".to_string(), Value::String(outcome.to_string()));
    fields.insert(
        "level".to_string(),
        Value::String(if outcome == "error" { "error" } else { "info" }.to_string()),
    );
    logger.emit(fields);
}

pub fn info_event(event: &str, fields: Map<String, Value>) {
    emit_event(event, "success", fields);
}

pub fn error_event(event: &str, fields: Map<String, Value>) {
    emit_event(event, "error", fields);
}

pub fn info_fields(event: &str, fields: Value) {
    if let Value::Object(map) = fields {
        info_event(event, map);
    }
}

pub fn error_fields(event: &str, fields: Value) {
    if let Value::Object(map) = fields {
        error_event(event, map);
    }
}

pub struct WideEvent {
    event: String,
    fields: Map<String, Value>,
    started: Instant,
    emitted: bool,
}

impl WideEvent {
    pub fn start(event: &str) -> Self {
        Self::start_at(event, Instant::now())
    }

    pub fn start_at(event: &str, started: Instant) -> Self {
        Self {
            event: event.to_string(),
            fields: Map::new(),
            started,
            emitted: false,
        }
    }

    pub fn set(&mut self, key: &str, value: impl Into<Value>) -> &mut Self {
        self.fields.insert(key.to_string(), value.into());
        self
    }

    pub fn record<T: Serialize>(&mut self, key: &str, value: T) -> &mut Self {
        let value = serde_json::to_value(value).unwrap_or(Value::Null);
        self.fields.insert(key.to_string(), value);
        self
    }

    pub fn success(&mut self) -> &mut Self {
        self.fields
            .insert("outcome".to_string(), Value::String("success".to_string()));
        self
    }

    pub fn error(&mut self, error: impl AsRef<str>) -> &mut Self {
        self.fields
            .insert("outcome".to_string(), Value::String("error".to_string()));
        self.fields.insert(
            "error".to_string(),
            Value::String(error.as_ref().to_string()),
        );
        self
    }

    pub fn outcome(&mut self, outcome: &str) -> &mut Self {
        self.fields
            .insert("outcome".to_string(), Value::String(outcome.to_string()));
        self
    }

    pub fn emit(&mut self) {
        if self.emitted {
            return;
        }
        self.emitted = true;
        let outcome = self
            .fields
            .get("outcome")
            .and_then(Value::as_str)
            .unwrap_or("error")
            .to_string();
        if outcome == "error" && !self.fields.contains_key("error") {
            self.fields.insert(
                "error".to_string(),
                Value::String("operation did not complete".to_string()),
            );
        }
        self.fields.insert(
            "duration_ms".to_string(),
            Value::from(self.started.elapsed().as_millis() as u64),
        );
        emit_event(&self.event, &outcome, std::mem::take(&mut self.fields));
    }
}

impl Drop for WideEvent {
    fn drop(&mut self) {
        self.emit();
    }
}

fn sanitize_value(value: &mut Value, depth: usize) {
    if depth > MAX_FIELD_DEPTH {
        *value = Value::String("[truncated]".to_string());
        return;
    }
    match value {
        Value::String(text) => {
            if text.len() > MAX_STRING_LEN {
                let mut end = MAX_STRING_LEN;
                while end > 0 && !text.is_char_boundary(end) {
                    end -= 1;
                }
                text.truncate(end);
                text.push_str("…[truncated]");
            }
        }
        Value::Array(items) => {
            for item in items.iter_mut() {
                sanitize_value(item, depth + 1);
            }
        }
        Value::Object(map) => {
            for item in map.values_mut() {
                sanitize_value(item, depth + 1);
            }
        }
        _ => {}
    }
}

pub fn describe_error(error: &impl std::error::Error) -> Value {
    let mut map = Map::new();
    map.insert(
        "type".to_string(),
        Value::String(std::any::type_name_of_val(error).to_string()),
    );
    map.insert("message".to_string(), Value::String(error.to_string()));
    Value::Object(map)
}

pub fn duration_to_ms(duration: Duration) -> u64 {
    duration.as_millis() as u64
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn truncates_long_strings() {
        let mut value = Value::String("a".repeat(MAX_STRING_LEN + 100));
        sanitize_value(&mut value, 0);
        let text = value.as_str().unwrap();
        assert!(text.len() <= MAX_STRING_LEN + "…[truncated]".len());
        assert!(text.ends_with("…[truncated]"));
    }

    #[test]
    fn truncates_deep_objects() {
        let mut value = json!({"a": {"b": {"c": {"d": {"e": {"f": "deep"}}}}}});
        sanitize_value(&mut value, 0);
        assert_eq!(value["a"]["b"]["c"]["d"]["e"], json!("[truncated]"));
    }

    #[test]
    fn wide_event_records_error_and_emits_once() {
        let mut event = WideEvent::start("test_event");
        event.set("count", 3).error("boom");
        assert_eq!(event.fields["outcome"], json!("error"));
        assert_eq!(event.fields["error"], json!("boom"));
        event.emit();
        assert!(event.emitted);
        event.emit();
        assert!(event.fields.is_empty());
    }

    #[test]
    fn rotates_log_files_and_removes_oldest() {
        let dir = std::env::temp_dir().join(format!(
            "openapply-logging-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("openapply.jsonl"), "base").unwrap();
        fs::write(dir.join("openapply.1.jsonl"), "one").unwrap();
        fs::write(dir.join("openapply.2.jsonl"), "two").unwrap();

        rotate_logs(&dir, 3);

        assert!(!dir.join("openapply.jsonl").exists());
        assert_eq!(
            fs::read_to_string(dir.join("openapply.1.jsonl")).unwrap(),
            "base"
        );
        assert_eq!(
            fs::read_to_string(dir.join("openapply.2.jsonl")).unwrap(),
            "one"
        );
        assert!(!dir.join("openapply.3.jsonl").exists());
        let _ = fs::remove_dir_all(&dir);
    }
}
