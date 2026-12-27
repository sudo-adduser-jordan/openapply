use std::collections::HashMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex as StdMutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use futures_util::future::try_join_all;
use futures_util::StreamExt;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use tokio::fs;
use tokio::sync::Mutex as AsyncMutex;

use crate::error::AppError;
use crate::models::{JobMarker, WatchlistCategory};
use crate::parquet::{parse_jobs, parse_watchlist};

const PARQUET_BASE: &str =
    "https://github.com/sudo-adduser-jordan/openats/raw/refs/heads/main/data/parquet";
const CACHE_TTL_SECONDS: u64 = 15 * 60;
const MAX_DATASET_BYTES: usize = 128 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Dataset {
    Jobs,
    Companies,
    Ats,
    Watchlist500,
    Watchlist1000,
    Watchlist2000,
}

impl Dataset {
    fn key(self) -> &'static str {
        match self {
            Dataset::Jobs => "jobs_recent",
            Dataset::Companies => "companies",
            Dataset::Ats => "ats",
            Dataset::Watchlist500 => "watchlist_500",
            Dataset::Watchlist1000 => "watchlist_1000",
            Dataset::Watchlist2000 => "watchlist_2000",
        }
    }

    fn url(self) -> String {
        let path = match self {
            Dataset::Jobs => "jobs_recent.parquet",
            Dataset::Companies => "companies.parquet",
            Dataset::Ats => "ats.parquet",
            Dataset::Watchlist500 => "watchlists/500.parquet",
            Dataset::Watchlist1000 => "watchlists/1000.parquet",
            Dataset::Watchlist2000 => "watchlists/2000.parquet",
        };
        format!("{PARQUET_BASE}/{path}")
    }
}

struct WatchlistSource {
    id: &'static str,
    name: &'static str,
    description: &'static str,
    file: &'static str,
    dataset: Dataset,
}

const WATCHLIST_SOURCES: &[WatchlistSource] = &[
    WatchlistSource {
        id: "500",
        name: "500",
        description: "Top 500 companies",
        file: "watchlists/500.parquet",
        dataset: Dataset::Watchlist500,
    },
    WatchlistSource {
        id: "1000",
        name: "1000",
        description: "1000 companies",
        file: "watchlists/1000.parquet",
        dataset: Dataset::Watchlist1000,
    },
    WatchlistSource {
        id: "2000",
        name: "2000",
        description: "2000 companies",
        file: "watchlists/2000.parquet",
        dataset: Dataset::Watchlist2000,
    },
];

#[derive(Debug, Serialize, Deserialize)]
struct CacheMeta {
    fetched_at: u64,
}

struct CachePaths {
    dir: PathBuf,
    data: PathBuf,
    meta: PathBuf,
}

impl CachePaths {
    fn new(cache_dir: &Path, key: &str) -> Self {
        let dir = cache_dir.join("datasets");
        Self {
            data: dir.join(format!("{key}.parquet")),
            meta: dir.join(format!("{key}.json")),
            dir,
        }
    }
}

fn lock_for(dataset: Dataset) -> Arc<AsyncMutex<()>> {
    static LOCKS: OnceLock<StdMutex<HashMap<Dataset, Arc<AsyncMutex<()>>>>> = OnceLock::new();
    let locks = LOCKS.get_or_init(|| StdMutex::new(HashMap::new()));
    let mut guard = locks
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    guard
        .entry(dataset)
        .or_insert_with(|| Arc::new(AsyncMutex::new(())))
        .clone()
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or_default()
}

fn is_fresh(fetched_at: u64, now: u64, ttl_seconds: u64) -> bool {
    fetched_at <= now && now - fetched_at < ttl_seconds
}

fn build_client() -> Result<Client, AppError> {
    let client = Client::builder()
        .user_agent(format!("OpenApply/{}", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(90))
        .build()?;
    Ok(client)
}

async fn fetch_remote(client: &Client, url: &str) -> Result<Vec<u8>, AppError> {
    let response = client.get(url).send().await?;
    let status = response.status();
    if !status.is_success() {
        return Err(AppError::HttpStatus(status));
    }
    if response
        .content_length()
        .is_some_and(|length| length as usize > MAX_DATASET_BYTES)
    {
        return Err(AppError::TooLarge(MAX_DATASET_BYTES));
    }

    let mut data = Vec::new();
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk?;
        if data.len() + chunk.len() > MAX_DATASET_BYTES {
            return Err(AppError::TooLarge(MAX_DATASET_BYTES));
        }
        data.extend_from_slice(&chunk);
    }
    Ok(data)
}

async fn read_fetched_at(path: &Path) -> Option<u64> {
    let bytes = fs::read(path).await.ok()?;
    let meta: CacheMeta = serde_json::from_slice(&bytes).ok()?;
    Some(meta.fetched_at)
}

async fn write_cache(paths: &CachePaths, bytes: &[u8], fetched_at: u64) -> Result<(), AppError> {
    fs::create_dir_all(&paths.dir).await?;
    fs::write(&paths.data, bytes).await?;
    let meta = serde_json::to_vec(&CacheMeta { fetched_at })?;
    fs::write(&paths.meta, meta).await?;
    Ok(())
}

async fn load_bytes_with<F, Fut>(
    paths: &CachePaths,
    now: u64,
    fetch: F,
) -> Result<Vec<u8>, AppError>
where
    F: FnOnce() -> Fut,
    Fut: Future<Output = Result<Vec<u8>, AppError>>,
{
    let cached = fs::read(&paths.data).await.ok();
    if let Some(bytes) = cached.as_ref() {
        if let Some(fetched_at) = read_fetched_at(&paths.meta).await {
            if is_fresh(fetched_at, now, CACHE_TTL_SECONDS) {
                return Ok(bytes.clone());
            }
        }
    }

    match fetch().await {
        Ok(bytes) => {
            if let Err(error) = write_cache(paths, &bytes, now).await {
                openapply_logging::error_fields(
                    "dataset_cache_write_failed",
                    serde_json::json!({
                        "operation": "write_cache",
                        "error": error.to_string(),
                    }),
                );
            }
            Ok(bytes)
        }
        Err(error) => match cached {
            Some(bytes) => {
                openapply_logging::error_fields(
                    "dataset_refresh_failed",
                    serde_json::json!({
                        "operation": "dataset_fetch",
                        "outcome": "stale_cache",
                        "error": error.to_string(),
                    }),
                );
                Ok(bytes)
            }
            None => Err(error),
        },
    }
}

pub fn cache_parquet_path(cache_dir: &Path, key: &str) -> PathBuf {
    CachePaths::new(cache_dir, key).data
}

pub fn write_parquet_cache(cache_dir: &Path, key: &str, bytes: &[u8]) -> Result<PathBuf, AppError> {
    let paths = CachePaths::new(cache_dir, key);
    let now = now_unix();
    std::fs::create_dir_all(&paths.dir)?;
    std::fs::write(&paths.data, bytes)?;
    std::fs::write(
        &paths.meta,
        serde_json::to_vec(&CacheMeta { fetched_at: now })?,
    )?;
    Ok(paths.data)
}

async fn load_dataset_bytes(dataset: Dataset, cache_dir: &Path) -> Result<Vec<u8>, AppError> {
    let lock = lock_for(dataset);
    let _guard = lock.lock().await;
    let paths = CachePaths::new(cache_dir, dataset.key());
    let client = build_client()?;
    let url = dataset.url();
    load_bytes_with(&paths, now_unix(), || fetch_remote(&client, &url)).await
}

fn require_cache_dir(cache_dir: &Path) -> Result<&Path, AppError> {
    if cache_dir.as_os_str().is_empty() {
        return Err(AppError::InvalidDataset(
            "cache directory is unavailable".to_string(),
        ));
    }
    Ok(cache_dir)
}

pub async fn load_jobs(cache_dir: &Path) -> Result<Vec<JobMarker>, AppError> {
    let bytes = load_dataset_bytes(Dataset::Jobs, require_cache_dir(cache_dir)?).await?;
    parse_jobs(&bytes)
}

pub async fn load_companies_parquet(cache_dir: &Path) -> Result<Vec<u8>, AppError> {
    load_dataset_bytes(Dataset::Companies, require_cache_dir(cache_dir)?).await
}

pub async fn load_ats_parquet(cache_dir: &Path) -> Result<Vec<u8>, AppError> {
    load_dataset_bytes(Dataset::Ats, require_cache_dir(cache_dir)?).await
}

pub async fn load_watchlist_parquet(
    cache_dir: &Path,
    id: &str,
) -> Result<Option<Vec<u8>>, AppError> {
    let dataset = match id {
        "500" => Dataset::Watchlist500,
        "1000" => Dataset::Watchlist1000,
        "2000" => Dataset::Watchlist2000,
        _ => return Ok(None),
    };
    Ok(Some(
        load_dataset_bytes(dataset, require_cache_dir(cache_dir)?).await?,
    ))
}

pub async fn load_watchlists(cache_dir: &Path) -> Result<Vec<WatchlistCategory>, AppError> {
    let cache_dir = require_cache_dir(cache_dir)?;
    let loads = WATCHLIST_SOURCES.iter().map(|source| async move {
        let bytes = load_dataset_bytes(source.dataset, cache_dir).await?;
        let (companies, total_jobs) = parse_watchlist(&bytes)?;
        Ok::<WatchlistCategory, AppError>(WatchlistCategory {
            id: source.id.to_string(),
            name: source.name.to_string(),
            description: source.description.to_string(),
            source: source.file.to_string(),
            companies,
            total_jobs,
        })
    });
    try_join_all(loads).await
}

#[cfg(test)]
mod tests {
    use tempfile::tempdir;

    use super::*;

    #[test]
    fn freshness_uses_ttl() {
        assert!(is_fresh(100, 100, 60));
        assert!(is_fresh(100, 159, 60));
        assert!(!is_fresh(100, 160, 60));
        assert!(!is_fresh(500, 100, 60));
    }

    #[tokio::test]
    async fn fresh_cache_skips_network() {
        let dir = tempdir().unwrap();
        let paths = CachePaths::new(dir.path(), "jobs");
        write_cache(&paths, b"cached-data", 100).await.unwrap();

        let bytes = load_bytes_with(&paths, 100 + CACHE_TTL_SECONDS - 1, || async {
            Err::<Vec<u8>, AppError>(AppError::InvalidDataset(
                "network should not run".to_string(),
            ))
        })
        .await
        .unwrap();
        assert_eq!(bytes, b"cached-data");
    }

    #[tokio::test]
    async fn stale_cache_falls_back_when_network_fails() {
        let dir = tempdir().unwrap();
        let paths = CachePaths::new(dir.path(), "jobs");
        write_cache(&paths, b"old-data", 100).await.unwrap();

        let bytes = load_bytes_with(&paths, 100 + CACHE_TTL_SECONDS, || async {
            Err::<Vec<u8>, AppError>(AppError::InvalidDataset("offline".to_string()))
        })
        .await
        .unwrap();
        assert_eq!(bytes, b"old-data");
    }

    #[tokio::test]
    async fn stale_cache_is_replaced_by_network_data() {
        let dir = tempdir().unwrap();
        let paths = CachePaths::new(dir.path(), "jobs");
        write_cache(&paths, b"old-data", 100).await.unwrap();
        let now = 100 + CACHE_TTL_SECONDS + 10;

        let bytes = load_bytes_with(&paths, now, || async { Ok(b"new-data".to_vec()) })
            .await
            .unwrap();
        assert_eq!(bytes, b"new-data");
        assert_eq!(fs::read(&paths.data).await.unwrap(), b"new-data");
        assert_eq!(read_fetched_at(&paths.meta).await, Some(now));
    }
}
