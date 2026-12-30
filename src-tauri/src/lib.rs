use std::collections::{BTreeMap, HashMap};
use std::panic::AssertUnwindSafe;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex as StdMutex, OnceLock};
use std::time::{Duration, Instant as StdInstant};

use futures_util::FutureExt;
use openapply_core::models::{JobMarker, WatchlistCategory, WatchlistCompany};
use openapply_logging::{LoggerConfig, WideEvent};
use openats_core::database::Database;
use openats_core::error::AppError;
use openats_core::http::HttpClient;
use openats_core::models::Job;
use openats_core::operations;
use openats_core::pipeline::{PauseControl, PipelineProgress, PipelineSummary};
use openats_core::validate::{validate_job_urls, ValidationSummary};
use serde::Serialize;
use serde_json::{Map, Value};
#[cfg(desktop)]
use tauri::RunEvent;
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_opener::OpenerExt;
use tokio::sync::{oneshot, Mutex};
use tokio::time::{sleep, Instant};
use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone)]
enum CollectionRequest {
    All {
        skip: Vec<String>,
    },
    Company {
        companies: Vec<String>,
    },
    Ats {
        ats: Vec<String>,
        skip: Vec<String>,
    },
    Watchlist {
        watchlist: Option<String>,
        skip_ats: Vec<String>,
    },
}

#[derive(Debug, Clone)]
struct CollectionJobSpec {
    id: u64,
    request: CollectionRequest,
    include_descriptions: bool,
}

struct QueuedCollection {
    id: u64,
    key: String,
    kind: String,
    targets: Vec<String>,
    label: String,
    request: CollectionRequest,
    include_descriptions: bool,
    cancel: CancellationToken,
    pause: PauseControl,
    progress: Arc<StdMutex<PipelineProgress>>,
}

struct ActiveCollection {
    job: QueuedCollection,
    started: StdInstant,
}

#[derive(Debug, Clone, Serialize)]
struct CollectionJobSnapshot {
    id: u64,
    key: String,
    kind: String,
    targets: Vec<String>,
    label: String,
}

#[derive(Debug, Clone, Serialize)]
struct ActiveCollectionSnapshot {
    #[serde(flatten)]
    job: CollectionJobSnapshot,
    paused: bool,
    progress: PipelineProgress,
}

#[derive(Debug, Clone, Serialize)]
struct FinishedCollectionSnapshot {
    id: u64,
    key: String,
    label: String,
    status: String,
    summary: Option<PipelineSummary>,
    error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
struct CollectionsSnapshot {
    revision: u64,
    active: Vec<ActiveCollectionSnapshot>,
    queued: Vec<CollectionJobSnapshot>,
    last_finished: Option<FinishedCollectionSnapshot>,
}

struct CollectionsState {
    revision: u64,
    next_id: u64,
    active: Option<ActiveCollection>,
    queued: Vec<QueuedCollection>,
    worker_running: bool,
    waiters: HashMap<u64, oneshot::Sender<Result<PipelineSummary, String>>>,
    last_finished: Option<FinishedCollectionSnapshot>,
    background_paused: Vec<u64>,
}

struct OpenatsState {
    collections: Arc<Mutex<CollectionsState>>,
    mutation_active: Arc<AtomicBool>,
    shutting_down: Arc<AtomicBool>,
}

impl Default for OpenatsState {
    fn default() -> Self {
        Self {
            collections: Arc::new(Mutex::new(CollectionsState {
                revision: 0,
                next_id: 1,
                active: None,
                queued: Vec::new(),
                worker_running: false,
                waiters: HashMap::new(),
                last_finished: None,
                background_paused: Vec::new(),
            })),
            mutation_active: Arc::new(AtomicBool::new(false)),
            shutting_down: Arc::new(AtomicBool::new(false)),
        }
    }
}

struct MutationGuard {
    flag: Arc<AtomicBool>,
}

impl Drop for MutationGuard {
    fn drop(&mut self) {
        self.flag.store(false, Ordering::Release);
    }
}

async fn begin_mutation(state: &OpenatsState) -> Result<MutationGuard, String> {
    if state
        .mutation_active
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return Err("A database operation is already running".to_string());
    }
    let guard = MutationGuard {
        flag: state.mutation_active.clone(),
    };
    let collections = state.collections.lock().await;
    if collections.active.is_some() || !collections.queued.is_empty() {
        return Err("Wait for active collections to finish or cancel them first".to_string());
    }
    drop(collections);
    Ok(guard)
}

const DATA_DIR: &str = "data";
const LOG_DIR: &str = "logs";

fn data_root() -> Result<PathBuf, String> {
    let dir = PathBuf::from(DATA_DIR);
    std::fs::create_dir_all(&dir).map_err(|error| error.to_string())?;
    Ok(dir)
}

fn openats_db() -> Result<Database, String> {
    let root = data_root()?;
    let db = Database::new(root.join("openats.db"));
    db.initialize().map_err(|error| error.to_string())?;
    Ok(db)
}

fn parquet_dir() -> Result<PathBuf, String> {
    let dir = data_root()?.join("parquet");
    std::fs::create_dir_all(&dir).map_err(|error| error.to_string())?;
    Ok(dir)
}

const SEED_VERSION: &str = "3";
const LOCAL_COMPANIES_PARQUET: &[u8] = include_bytes!("../../data/companies.parquet");
const LOCAL_WATCHLIST_500_PARQUET: &[u8] = include_bytes!("../../data/watchlists/500.parquet");
const LOCAL_WATCHLIST_1000_PARQUET: &[u8] = include_bytes!("../../data/watchlists/1000.parquet");
const LOCAL_WATCHLIST_2000_PARQUET: &[u8] = include_bytes!("../../data/watchlists/2000.parquet");

fn seed_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

async fn open_database() -> Result<Database, String> {
    tauri::async_runtime::spawn_blocking(openats_db)
        .await
        .map_err(|error| error.to_string())?
}

fn seed_openats_blocking(db: &Database, force: bool) -> Result<(usize, usize, usize), String> {
    if !force
        && db
            .get_meta("seed_version")
            .map_err(|error| error.to_string())?
            .as_deref()
            == Some(SEED_VERSION)
    {
        let companies = db.company_count().map_err(|error| error.to_string())?;
        let watchlists = db.watchlist_count().map_err(|error| error.to_string())?;
        let ats = db.ats_count().map_err(|error| error.to_string())?;
        return Ok((companies, watchlists, ats));
    }
    let watchlist_sources = vec![
        ("500".to_string(), LOCAL_WATCHLIST_500_PARQUET.to_vec()),
        ("1000".to_string(), LOCAL_WATCHLIST_1000_PARQUET.to_vec()),
        ("2000".to_string(), LOCAL_WATCHLIST_2000_PARQUET.to_vec()),
    ];
    db.load_companies_bytes(LOCAL_COMPANIES_PARQUET)
        .map_err(|error| error.to_string())?;
    db.load_watchlists_bytes(&watchlist_sources)
        .map_err(|error| error.to_string())?;
    db.load_ats_from_companies()
        .map_err(|error| error.to_string())?;
    db.set_meta("seed_version", SEED_VERSION)
        .map_err(|error| error.to_string())?;
    let companies = db.company_count().map_err(|error| error.to_string())?;
    let watchlists = db.watchlist_count().map_err(|error| error.to_string())?;
    let ats = db.ats_count().map_err(|error| error.to_string())?;
    Ok((companies, watchlists, ats))
}

async fn seed_openats(force: bool) -> Result<(usize, usize, usize), String> {
    let _guard = seed_lock().lock().await;
    let db = open_database().await?;
    tauri::async_runtime::spawn_blocking(move || seed_openats_blocking(&db, force))
        .await
        .map_err(|error| error.to_string())?
}

async fn ensure_seeded() -> Result<(), String> {
    seed_openats(false).await.map(|_| ())
}

fn job_to_marker(job: Job) -> JobMarker {
    JobMarker {
        url: job.url,
        title: job.title,
        location: job.location.unwrap_or_default(),
        company: job.company,
        ats_id: job.ats_id.unwrap_or_default(),
        id: job.global_id.clone(),
        salary_currency: job.salary_currency,
        salary_period: job.salary_period,
        salary_summary: job.salary_summary,
        experience: None,
        posted_at: job.posted_at,
        fetched_at: job.fetched_at,
        ats_type: Some(job.ats_type.as_str().to_string()),
        global_id: Some(job.global_id),
        is_remote: job.is_remote,
        salary_min: job.salary_min,
        salary_max: job.salary_max,
        department: job.department,
        team: None,
        employment_type: job.employment_type,
        requisition_id: job.requisition_id,
        apply_url: None,
        commitment: None,
        country_iso: job.country_iso,
        region: job.region,
        lat: None,
        lon: None,
    }
}

#[tauri::command]
async fn load_jobs() -> Result<Vec<JobMarker>, String> {
    let mut event = WideEvent::start("load_jobs");
    let result = async {
        ensure_seeded().await?;
        let db = open_database().await?;
        tauri::async_runtime::spawn_blocking(move || {
            let jobs = db.read_job_summaries().map_err(|error| error.to_string())?;
            Ok::<Vec<JobMarker>, String>(jobs.into_iter().map(job_to_marker).collect())
        })
        .await
        .map_err(|error| error.to_string())?
    }
    .await;
    match &result {
        Ok(jobs) => {
            event.set("rows", jobs.len() as u64).success();
        }
        Err(error) => {
            event.error(error);
        }
    }
    event.emit();
    result
}

#[tauri::command]
async fn load_watchlists() -> Result<Vec<WatchlistCategory>, String> {
    let mut event = WideEvent::start("load_watchlists");
    let result = async {
        ensure_seeded().await?;
        let db = open_database().await?;
        tauri::async_runtime::spawn_blocking(move || {
            let rows = db
                .read_watchlists(None)
                .map_err(|error| error.to_string())?;
            let mut by_source: BTreeMap<String, Vec<WatchlistCompany>> = BTreeMap::new();
            for row in rows {
                let source = row.get("watchlist").cloned().unwrap_or_default();
                by_source.entry(source).or_default().push(WatchlistCompany {
                    name: row.get("company_name").cloned().unwrap_or_default(),
                    slug: row.get("company_slug").cloned().unwrap_or_default(),
                    ats: row.get("ats").cloned().unwrap_or_default(),
                });
            }
            let categories = by_source
                .into_iter()
                .filter(|(_, companies)| !companies.is_empty())
                .map(|(id, companies)| {
                    let total_jobs = companies.len();
                    WatchlistCategory {
                        description: format!("{id} companies"),
                        source: format!("watchlists/{id}.parquet"),
                        name: id.clone(),
                        id,
                        companies,
                        total_jobs,
                    }
                })
                .collect();
            Ok::<Vec<WatchlistCategory>, String>(categories)
        })
        .await
        .map_err(|error| error.to_string())?
    }
    .await;
    match &result {
        Ok(categories) => {
            event.set("rows", categories.len() as u64).success();
        }
        Err(error) => {
            event.error(error);
        }
    }
    event.emit();
    result
}

#[tauri::command]
async fn load_companies() -> Result<Vec<HashMap<String, Option<String>>>, String> {
    let mut event = WideEvent::start("load_companies");
    let result = async {
        ensure_seeded().await?;
        let db = open_database().await?;
        tauri::async_runtime::spawn_blocking(move || {
            db.read_tables("companies")
                .map_err(|error| error.to_string())
        })
        .await
        .map_err(|error| error.to_string())?
    }
    .await;
    match &result {
        Ok(rows) => {
            event.set("rows", rows.len() as u64).success();
        }
        Err(error) => {
            event.error(error);
        }
    }
    event.emit();
    result
}

#[tauri::command]
async fn load_ats() -> Result<Vec<HashMap<String, Option<String>>>, String> {
    let mut event = WideEvent::start("load_ats");
    let result = async {
        ensure_seeded().await?;
        let db = open_database().await?;
        tauri::async_runtime::spawn_blocking(move || {
            db.read_tables("ats").map_err(|error| error.to_string())
        })
        .await
        .map_err(|error| error.to_string())?
    }
    .await;
    match &result {
        Ok(rows) => {
            event.set("rows", rows.len() as u64).success();
        }
        Err(error) => {
            event.error(error);
        }
    }
    event.emit();
    result
}

fn emit_progress(app: &AppHandle, progress: PipelineProgress) {
    let _ = app.emit("openats-progress", progress);
}

fn clone_progress(progress: &Arc<StdMutex<PipelineProgress>>) -> PipelineProgress {
    progress
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .clone()
}

fn collection_job_snapshot(job: &QueuedCollection) -> CollectionJobSnapshot {
    CollectionJobSnapshot {
        id: job.id,
        key: job.key.clone(),
        kind: job.kind.clone(),
        targets: job.targets.clone(),
        label: job.label.clone(),
    }
}

fn active_collection_snapshot(active: &ActiveCollection) -> ActiveCollectionSnapshot {
    ActiveCollectionSnapshot {
        job: collection_job_snapshot(&active.job),
        paused: active.job.pause.is_paused(),
        progress: clone_progress(&active.job.progress),
    }
}

fn collections_snapshot(state: &CollectionsState) -> CollectionsSnapshot {
    CollectionsSnapshot {
        revision: state.revision,
        active: state
            .active
            .iter()
            .map(active_collection_snapshot)
            .collect(),
        queued: state.queued.iter().map(collection_job_snapshot).collect(),
        last_finished: state.last_finished.clone(),
    }
}

fn emit_collections_snapshot(app: &AppHandle, snapshot: &CollectionsSnapshot) {
    let _ = app.emit("openats-collections", snapshot.clone());
}

fn normalize_collection_values(values: &[String]) -> Vec<String> {
    let mut cleaned: Vec<String> = values
        .iter()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .collect();
    cleaned.sort_by_key(|value| value.to_ascii_lowercase());
    cleaned.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    cleaned
}

fn lists_overlap(left: &[String], right: &[String]) -> bool {
    left.iter().any(|left_value| {
        right
            .iter()
            .any(|right_value| left_value.eq_ignore_ascii_case(right_value))
    })
}

fn requests_overlap(left: &CollectionRequest, right: &CollectionRequest) -> bool {
    use CollectionRequest::*;
    match (left, right) {
        (All { .. }, _) | (_, All { .. }) => true,
        (Company { companies: left }, Company { companies: right }) => lists_overlap(left, right),
        (Ats { ats: left, .. }, Ats { ats: right, .. }) => lists_overlap(left, right),
        (
            Watchlist {
                watchlist: left, ..
            },
            Watchlist {
                watchlist: right, ..
            },
        ) => match (left, right) {
            (Some(left), Some(right)) => left.eq_ignore_ascii_case(right),
            _ => true,
        },
        (Watchlist { .. }, Company { .. })
        | (Company { .. }, Watchlist { .. })
        | (Watchlist { .. }, Ats { .. })
        | (Ats { .. }, Watchlist { .. })
        | (Company { .. }, Ats { .. })
        | (Ats { .. }, Company { .. }) => true,
    }
}

fn build_collection_spec(
    kind: &str,
    targets: &[String],
    skip: &[String],
) -> Result<(String, String, String, Vec<String>, CollectionRequest), String> {
    let kind = kind.trim().to_ascii_lowercase();
    let skip = normalize_collection_values(skip);
    match kind.as_str() {
        "all" => Ok((
            "all".to_string(),
            "all".to_string(),
            "All companies".to_string(),
            Vec::new(),
            CollectionRequest::All { skip },
        )),
        "company" => {
            let companies = normalize_collection_values(targets);
            if companies.is_empty() {
                return Err("At least one company is required".to_string());
            }
            let key_values: Vec<String> = companies
                .iter()
                .map(|company| company.to_ascii_lowercase())
                .collect();
            let key = format!("company:{}", key_values.join(","));
            let label = if companies.len() == 1 {
                format!("Company: {}", companies[0])
            } else {
                format!("Companies: {}", companies.join(", "))
            };
            Ok((
                key,
                "company".to_string(),
                label,
                companies.clone(),
                CollectionRequest::Company { companies },
            ))
        }
        "ats" => {
            let ats = normalize_collection_values(targets);
            if ats.is_empty() {
                return Err("At least one ATS type is required".to_string());
            }
            let key_values: Vec<String> =
                ats.iter().map(|value| value.to_ascii_lowercase()).collect();
            let key = format!("ats:{}", key_values.join(","));
            let label = format!("ATS: {}", ats.join(", "));
            Ok((
                key,
                "ats".to_string(),
                label,
                ats.clone(),
                CollectionRequest::Ats { ats, skip },
            ))
        }
        "watchlist" => {
            let values = normalize_collection_values(targets);
            if values.len() > 1 {
                return Err("Select one watchlist per collection job".to_string());
            }
            let watchlist = values.first().cloned();
            let key_value = watchlist.as_deref().unwrap_or("*").to_ascii_lowercase();
            let key = format!("watchlist:{key_value}");
            let label = match &watchlist {
                Some(value) => format!("Watchlist: {value}"),
                None => "All watchlists".to_string(),
            };
            Ok((
                key,
                "watchlist".to_string(),
                label,
                values,
                CollectionRequest::Watchlist {
                    watchlist,
                    skip_ats: skip,
                },
            ))
        }
        _ => Err(format!("unknown collection kind: {kind}")),
    }
}

fn collection_conflict(
    state: &CollectionsState,
    key: &str,
    request: &CollectionRequest,
) -> Option<(String, String, bool)> {
    if let Some(active) = state.active.as_ref() {
        let job = &active.job;
        if job.key == key || requests_overlap(&job.request, request) {
            return Some((job.key.clone(), job.label.clone(), true));
        }
    }
    state
        .queued
        .iter()
        .find(|job| job.key == key || requests_overlap(&job.request, request))
        .map(|job| (job.key.clone(), job.label.clone(), false))
}

async fn start_collection(
    app: &AppHandle,
    state: &OpenatsState,
    kind: &str,
    targets: Vec<String>,
    skip: Vec<String>,
    include_descriptions: bool,
    wait_for_result: bool,
) -> Result<
    (
        CollectionsSnapshot,
        Option<oneshot::Receiver<Result<PipelineSummary, String>>>,
    ),
    String,
> {
    let (key, kind, label, targets, request) = build_collection_spec(kind, &targets, &skip)?;
    let (sender, receiver) = if wait_for_result {
        let (sender, receiver) = oneshot::channel();
        (Some(sender), Some(receiver))
    } else {
        (None, None)
    };
    let (snapshot, start_worker) = {
        let mut collections = state.collections.lock().await;
        if state.mutation_active.load(Ordering::Acquire) {
            return Err("A database maintenance operation is in progress".to_string());
        }
        if let Some((conflict_key, conflict_label, is_running)) =
            collection_conflict(&collections, &key, &request)
        {
            if conflict_key == key {
                return Err(if is_running {
                    "This collection is already running".to_string()
                } else {
                    "This collection is already queued".to_string()
                });
            }
            return Err(format!(
                "This collection overlaps with the {} job: {}",
                if is_running { "running" } else { "queued" },
                conflict_label
            ));
        }
        let id = collections.next_id;
        collections.next_id += 1;
        if let Some(sender) = sender {
            collections.waiters.insert(id, sender);
        }
        collections.queued.push(QueuedCollection {
            id,
            key,
            kind,
            targets,
            label,
            request,
            include_descriptions,
            cancel: CancellationToken::new(),
            pause: PauseControl::new(),
            progress: Arc::new(StdMutex::new(PipelineProgress {
                job_id: Some(id),
                paused: false,
                ..PipelineProgress::default()
            })),
        });
        collections.revision += 1;
        let start_worker = !collections.worker_running;
        if start_worker {
            collections.worker_running = true;
        }
        (collections_snapshot(&collections), start_worker)
    };
    emit_collections_snapshot(app, &snapshot);
    if start_worker {
        let app_handle = app.clone();
        let collections = state.collections.clone();
        tauri::async_runtime::spawn(async move {
            run_collection_queue(app_handle, collections).await;
        });
    }
    Ok((snapshot, receiver))
}

async fn run_collection_queue(app: AppHandle, collections: Arc<Mutex<CollectionsState>>) {
    loop {
        let next = {
            let mut state = collections.lock().await;
            if state.queued.is_empty() {
                state.worker_running = false;
                break;
            }
            let queued = state.queued.remove(0);
            let job = CollectionJobSpec {
                id: queued.id,
                request: queued.request.clone(),
                include_descriptions: queued.include_descriptions,
            };
            let cancel = queued.cancel.clone();
            let pause = queued.pause.clone();
            let progress = queued.progress.clone();
            state.active = Some(ActiveCollection {
                job: queued,
                started: StdInstant::now(),
            });
            state.revision += 1;
            let snapshot = collections_snapshot(&state);
            (job, cancel, pause, progress, snapshot)
        };
        let (job, cancel, pause, progress, snapshot) = next;
        emit_collections_snapshot(&app, &snapshot);
        let result = AssertUnwindSafe(execute_collection_job(&app, &job, cancel, pause, progress))
            .catch_unwind()
            .await
            .unwrap_or_else(|_| Err("Collection job panicked".to_string()));
        finish_collection(&app, collections.clone(), job.id, result).await;
    }
}

async fn execute_collection_job(
    app: &AppHandle,
    job: &CollectionJobSpec,
    cancel: CancellationToken,
    pause: PauseControl,
    progress_state: Arc<StdMutex<PipelineProgress>>,
) -> Result<PipelineSummary, String> {
    let db = open_database().await?;
    let parquet = parquet_dir()?;
    let app_handle = app.clone();
    let job_id = job.id;
    let progress: openats_core::pipeline::ProgressCallback = Arc::new(move |event| {
        let event = PipelineProgress {
            job_id: Some(job_id),
            ..event
        };
        if let Ok(mut snapshot) = progress_state.lock() {
            *snapshot = event.clone();
        }
        emit_progress(&app_handle, event);
    });
    let result = match &job.request {
        CollectionRequest::All { skip } => {
            operations::collect_all(
                &db,
                &parquet,
                skip,
                job.include_descriptions,
                cancel,
                pause,
                Some(progress),
            )
            .await
        }
        CollectionRequest::Company { companies } => {
            operations::collect_company(
                &db,
                &parquet,
                companies,
                job.include_descriptions,
                cancel,
                pause,
                Some(progress),
            )
            .await
        }
        CollectionRequest::Ats { ats, skip } => {
            operations::collect_ats(
                &db,
                &parquet,
                ats,
                skip,
                job.include_descriptions,
                cancel,
                pause,
                Some(progress),
            )
            .await
        }
        CollectionRequest::Watchlist {
            watchlist,
            skip_ats,
        } => {
            operations::collect_watchlist(
                &db,
                &parquet,
                watchlist.as_deref(),
                skip_ats,
                job.include_descriptions,
                cancel,
                pause,
                Some(progress),
            )
            .await
        }
    };
    result.map_err(|error| error.to_string())
}

async fn finish_collection(
    app: &AppHandle,
    collections: Arc<Mutex<CollectionsState>>,
    id: u64,
    result: Result<PipelineSummary, String>,
) {
    let snapshot = {
        let mut state = collections.lock().await;
        let Some(active) = state.active.take() else {
            return;
        };
        if active.job.id != id {
            state.active = Some(active);
            return;
        }
        let ActiveCollection { job, started } = active;
        let mut event = WideEvent::start_at("collection_job", started);
        event
            .set("job_id", job.id)
            .set("key", job.key.clone())
            .set("kind", job.kind.clone())
            .set("targets_count", job.targets.len() as u64);
        match &result {
            Ok(summary) => {
                let status = if summary.cancelled {
                    "cancelled"
                } else {
                    "completed"
                };
                event
                    .set("status", status)
                    .set("total_companies", summary.total_companies as u64)
                    .set("total_jobs", summary.total_jobs as u64)
                    .set("jobs_persisted", summary.jobs_persisted as u64)
                    .set("failures", summary.failures as u64)
                    .set("cancelled", summary.cancelled)
                    .success();
            }
            Err(error) => {
                event.set("status", "failed").error(error);
            }
        }
        event.emit();
        let finished = match &result {
            Ok(summary) => FinishedCollectionSnapshot {
                id: job.id,
                key: job.key.clone(),
                label: job.label.clone(),
                status: if summary.cancelled {
                    "cancelled".to_string()
                } else {
                    "completed".to_string()
                },
                summary: Some(summary.clone()),
                error: None,
            },
            Err(error) => FinishedCollectionSnapshot {
                id: job.id,
                key: job.key.clone(),
                label: job.label.clone(),
                status: "failed".to_string(),
                summary: None,
                error: Some(error.clone()),
            },
        };
        state.last_finished = Some(finished);
        if let Some(waiter) = state.waiters.remove(&job.id) {
            let _ = waiter.send(result);
        }
        state.revision += 1;
        collections_snapshot(&state)
    };
    emit_collections_snapshot(app, &snapshot);
}

async fn start_and_wait(
    app: &AppHandle,
    state: &OpenatsState,
    kind: &str,
    targets: Vec<String>,
    skip: Vec<String>,
    include_descriptions: bool,
) -> Result<PipelineSummary, String> {
    let (_, receiver) =
        start_collection(app, state, kind, targets, skip, include_descriptions, true).await?;
    match receiver {
        Some(receiver) => match receiver.await {
            Ok(result) => result,
            Err(_) => Err("Collection job did not return a result".to_string()),
        },
        None => Err("Collection job did not return a result".to_string()),
    }
}

#[tauri::command]
async fn openats_collect_all(
    app: AppHandle,
    state: State<'_, OpenatsState>,
    skip: Option<Vec<String>>,
    include_descriptions: Option<bool>,
) -> Result<PipelineSummary, String> {
    let skip_values = skip.unwrap_or_default();
    let include_descriptions = include_descriptions.unwrap_or(true);
    let mut event = WideEvent::start("openats_collect_all");
    event
        .set("skip_count", skip_values.len() as u64)
        .set("include_descriptions", include_descriptions);
    let result = start_and_wait(
        &app,
        state.inner(),
        "all",
        Vec::new(),
        skip_values,
        include_descriptions,
    )
    .await;
    match &result {
        Ok(summary) => {
            event
                .set("total_companies", summary.total_companies as u64)
                .set("total_jobs", summary.total_jobs as u64)
                .set("jobs_persisted", summary.jobs_persisted as u64)
                .set("failures", summary.failures as u64)
                .set("cancelled", summary.cancelled)
                .success();
        }
        Err(error) => {
            event.error(error);
        }
    }
    event.emit();
    result
}

#[tauri::command]
async fn openats_start_collection(
    app: AppHandle,
    state: State<'_, OpenatsState>,
    kind: String,
    targets: Option<Vec<String>>,
    skip: Option<Vec<String>>,
    include_descriptions: Option<bool>,
) -> Result<CollectionsSnapshot, String> {
    let targets = targets.unwrap_or_default();
    let skip = skip.unwrap_or_default();
    let include_descriptions = include_descriptions.unwrap_or(true);
    let mut event = WideEvent::start("openats_start_collection");
    event
        .set("kind", kind.clone())
        .set("targets_count", targets.len() as u64)
        .set("skip_count", skip.len() as u64)
        .set("include_descriptions", include_descriptions);
    let result = async {
        let (snapshot, _) = start_collection(
            &app,
            state.inner(),
            &kind,
            targets,
            skip,
            include_descriptions,
            false,
        )
        .await?;
        Ok::<CollectionsSnapshot, String>(snapshot)
    }
    .await;
    match &result {
        Ok(snapshot) => {
            event
                .set("active_count", snapshot.active.len() as u64)
                .set("queued_count", snapshot.queued.len() as u64)
                .success();
        }
        Err(error) => {
            event.error(error);
        }
    }
    event.emit();
    result
}

#[tauri::command]
async fn openats_collections(
    state: State<'_, OpenatsState>,
) -> Result<CollectionsSnapshot, String> {
    let mut event = WideEvent::start("openats_collections");
    let guard = state.collections.lock().await;
    let snapshot = collections_snapshot(&guard);
    event
        .set("active_count", snapshot.active.len() as u64)
        .set("queued_count", snapshot.queued.len() as u64)
        .success()
        .emit();
    Ok(snapshot)
}

#[tauri::command]
async fn openats_progress(
    state: State<'_, OpenatsState>,
) -> Result<Option<PipelineProgress>, String> {
    let guard = state.collections.lock().await;
    let Some(active) = guard.active.as_ref() else {
        return Ok(None);
    };
    Ok(Some(clone_progress(&active.job.progress)))
}

async fn set_collections_paused(
    app: AppHandle,
    state: &OpenatsState,
    job_id: Option<u64>,
    paused: bool,
) -> Result<bool, String> {
    let (progress_updates, snapshot) = {
        let mut state = state.collections.lock().await;
        let mut progress_updates = Vec::new();
        if let Some(active) = state.active.as_ref() {
            let job = &active.job;
            if !job_id.is_some_and(|id| job.id != id) {
                if paused {
                    job.pause.pause();
                } else {
                    job.pause.resume();
                }
                let mut latest = job
                    .progress
                    .lock()
                    .unwrap_or_else(|error| error.into_inner());
                latest.paused = paused;
                progress_updates.push(latest.clone());
            }
        }
        if progress_updates.is_empty() {
            return Ok(false);
        }
        state.revision += 1;
        (progress_updates, collections_snapshot(&state))
    };
    for progress in progress_updates {
        emit_progress(&app, progress);
    }
    emit_collections_snapshot(&app, &snapshot);
    Ok(true)
}

#[tauri::command]
async fn openats_pause(
    app: AppHandle,
    state: State<'_, OpenatsState>,
    job_id: Option<u64>,
) -> Result<bool, String> {
    let mut event = WideEvent::start("openats_pause");
    if let Some(job_id) = job_id {
        event.set("job_id", job_id);
    }
    let result = set_collections_paused(app, state.inner(), job_id, true).await;
    match &result {
        Ok(changed) => {
            event.set("changed", *changed).success();
        }
        Err(error) => {
            event.error(error);
        }
    }
    event.emit();
    result
}

#[tauri::command]
async fn openats_resume(
    app: AppHandle,
    state: State<'_, OpenatsState>,
    job_id: Option<u64>,
) -> Result<bool, String> {
    let mut event = WideEvent::start("openats_resume");
    if let Some(job_id) = job_id {
        event.set("job_id", job_id);
    }
    let result = set_collections_paused(app, state.inner(), job_id, false).await;
    match &result {
        Ok(changed) => {
            event.set("changed", *changed).success();
        }
        Err(error) => {
            event.error(error);
        }
    }
    event.emit();
    result
}

fn pause_collections_for_background(
    collections: &mut CollectionsState,
) -> (Vec<u64>, Vec<PipelineProgress>) {
    let mut paused_ids = Vec::new();
    let mut progress_updates = Vec::new();
    if let Some(active) = collections.active.as_ref() {
        let job = &active.job;
        let mut latest = job
            .progress
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if !latest.paused && !latest.done {
            job.pause.pause();
            latest.paused = true;
            paused_ids.push(job.id);
            progress_updates.push(latest.clone());
        }
    }
    if !paused_ids.is_empty() {
        collections.background_paused = paused_ids.clone();
        collections.revision += 1;
    }
    (paused_ids, progress_updates)
}

fn resume_collections_from_background(collections: &mut CollectionsState) -> Vec<PipelineProgress> {
    let paused_ids = std::mem::take(&mut collections.background_paused);
    if paused_ids.is_empty() {
        return Vec::new();
    }
    let mut progress_updates = Vec::new();
    if let Some(active) = collections.active.as_ref() {
        let job = &active.job;
        if paused_ids.contains(&job.id) {
            let mut latest = job
                .progress
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            if !latest.done {
                job.pause.resume();
                latest.paused = false;
                progress_updates.push(latest.clone());
            }
        }
    }
    if !progress_updates.is_empty() {
        collections.revision += 1;
    }
    progress_updates
}

#[tauri::command]
async fn openats_pause_for_background(
    app: AppHandle,
    state: State<'_, OpenatsState>,
) -> Result<Vec<u64>, String> {
    let (paused_ids, progress_updates, snapshot) = {
        let mut collections = state.collections.lock().await;
        let (paused_ids, progress_updates) = pause_collections_for_background(&mut collections);
        if paused_ids.is_empty() {
            return Ok(Vec::new());
        }
        (
            paused_ids,
            progress_updates,
            collections_snapshot(&collections),
        )
    };
    for progress in progress_updates {
        emit_progress(&app, progress);
    }
    emit_collections_snapshot(&app, &snapshot);
    Ok(paused_ids)
}

#[tauri::command]
async fn openats_resume_from_background(
    app: AppHandle,
    state: State<'_, OpenatsState>,
) -> Result<bool, String> {
    let (progress_updates, snapshot) = {
        let mut collections = state.collections.lock().await;
        let progress_updates = resume_collections_from_background(&mut collections);
        if progress_updates.is_empty() {
            return Ok(false);
        }
        (progress_updates, collections_snapshot(&collections))
    };
    for progress in progress_updates {
        emit_progress(&app, progress);
    }
    emit_collections_snapshot(&app, &snapshot);
    Ok(true)
}

fn cancelled_summary() -> PipelineSummary {
    PipelineSummary {
        cancelled: true,
        ..PipelineSummary::default()
    }
}

async fn cancel_collections(app: &AppHandle, state: &OpenatsState, job_id: Option<u64>) -> bool {
    let (cancelled, snapshot, queued_waiters) = {
        let mut collections = state.collections.lock().await;
        let mut cancelled = false;
        let mut snapshot = None;
        let mut queued_waiters = Vec::new();
        match job_id {
            None => {
                if let Some(active) = collections.active.as_ref() {
                    active.job.cancel.cancel();
                    cancelled = true;
                }
                if !collections.queued.is_empty() {
                    cancelled = true;
                    for job in std::mem::take(&mut collections.queued) {
                        if let Some(waiter) = collections.waiters.remove(&job.id) {
                            queued_waiters.push(waiter);
                        }
                    }
                    collections.revision += 1;
                    snapshot = Some(collections_snapshot(&collections));
                }
            }
            Some(id) => {
                if collections
                    .active
                    .as_ref()
                    .is_some_and(|active| active.job.id == id)
                {
                    if let Some(active) = collections.active.as_ref() {
                        active.job.cancel.cancel();
                    }
                    cancelled = true;
                } else if let Some(index) = collections.queued.iter().position(|job| job.id == id) {
                    let job = collections.queued.remove(index);
                    if let Some(waiter) = collections.waiters.remove(&job.id) {
                        queued_waiters.push(waiter);
                    }
                    collections.revision += 1;
                    snapshot = Some(collections_snapshot(&collections));
                    cancelled = true;
                }
            }
        }
        (cancelled, snapshot, queued_waiters)
    };
    for waiter in queued_waiters {
        let _ = waiter.send(Ok(cancelled_summary()));
    }
    if let Some(snapshot) = snapshot {
        emit_collections_snapshot(app, &snapshot);
    }
    cancelled
}

#[tauri::command]
async fn openats_cancel(
    app: AppHandle,
    state: State<'_, OpenatsState>,
    job_id: Option<u64>,
) -> Result<bool, String> {
    let mut event = WideEvent::start("openats_cancel");
    if let Some(job_id) = job_id {
        event.set("job_id", job_id);
    }
    let cancelled = cancel_collections(&app, state.inner(), job_id).await;
    event.set("cancelled", cancelled).success().emit();
    Ok(cancelled)
}

#[tauri::command]
async fn openats_discover_verify(
    offline: Option<bool>,
    verbose: Option<bool>,
) -> operations::DiscoverVerifySummary {
    let offline = offline.unwrap_or(false);
    let verbose = verbose.unwrap_or(false);
    let mut event = WideEvent::start("openats_discover_verify");
    event.set("offline", offline).set("verbose", verbose);
    let result = operations::discover_verify(offline, verbose).await;
    event
        .set("unreachable_count", result.unreachable.len() as u64)
        .set("report_length", result.report.len() as u64)
        .success()
        .emit();
    result
}

#[tauri::command]
async fn openats_validate_jobs(
    state: State<'_, OpenatsState>,
    workers: Option<usize>,
    dry_run: Option<bool>,
) -> Result<ValidationSummary, String> {
    let workers = workers.unwrap_or(16).clamp(1, 64);
    let dry_run = dry_run.unwrap_or(false);
    let mut event = WideEvent::start("openats_validate_jobs");
    event.set("workers", workers as u64).set("dry_run", dry_run);
    let result = async {
        let _guard = begin_mutation(state.inner()).await?;
        let db = open_database().await?;
        let client = tauri::async_runtime::spawn_blocking(HttpClient::new)
            .await
            .map_err(|error| error.to_string())?
            .map_err(|error| error.to_string())?;
        validate_job_urls(&db, workers, dry_run, &client)
            .await
            .map_err(|error| error.to_string())
    }
    .await;
    match &result {
        Ok(summary) => {
            event
                .set("passed", summary.passed as u64)
                .set("failed", summary.failed as u64)
                .set("skipped", summary.skipped as u64)
                .set("total", summary.total as u64)
                .set("removed", summary.removed as u64)
                .success();
        }
        Err(error) => {
            event.error(error);
        }
    }
    event.emit();
    result
}

#[tauri::command]
async fn openats_drop_jobs(state: State<'_, OpenatsState>) -> Result<usize, String> {
    let mut event = WideEvent::start("openats_drop_jobs");
    let result = async {
        let _guard = begin_mutation(state.inner()).await?;
        let db = open_database().await?;
        tauri::async_runtime::spawn_blocking(move || {
            operations::drop_jobs(&db).map_err(|error| error.to_string())
        })
        .await
        .map_err(|error| error.to_string())?
    }
    .await;
    match &result {
        Ok(rows) => {
            event.set("rows", *rows as u64).success();
        }
        Err(error) => {
            event.error(error);
        }
    }
    event.emit();
    result
}

#[tauri::command]
async fn openats_dump(
    state: State<'_, OpenatsState>,
    kind: String,
    args: Option<Vec<String>>,
) -> Result<operations::DumpSummary, String> {
    let mut event = WideEvent::start("openats_dump");
    event.set("kind", kind.clone());
    let result = async {
        let _guard = begin_mutation(state.inner()).await?;
        let db = open_database().await?;
        let parquet = parquet_dir()?;
        let args = args.unwrap_or_default();
        event.set("args_count", args.len() as u64);
        tauri::async_runtime::spawn_blocking(move || {
            let result = match kind.as_str() {
                "recent" => operations::dump_recent(&db, &parquet),
                "ats" => operations::dump_ats(
                    &db,
                    &parquet,
                    if args.is_empty() {
                        None
                    } else {
                        Some(args.as_slice())
                    },
                ),
                "company" => operations::dump_company(
                    &db,
                    &parquet,
                    if args.is_empty() {
                        None
                    } else {
                        Some(args.as_slice())
                    },
                ),
                "companies-table" => operations::dump_companies_table(&db, &parquet),
                "watchlist-table" => operations::dump_watchlist_table(&db, &parquet),
                "watchlist" => {
                    operations::dump_watchlist(&db, &parquet, args.first().map(String::as_str))
                }
                _ => Err(AppError::InvalidInput(format!("unknown dump kind: {kind}"))),
            };
            result.map_err(|error| error.to_string())
        })
        .await
        .map_err(|error| error.to_string())?
    }
    .await;
    match &result {
        Ok(summary) => {
            event.set("rows", summary.rows as u64).success();
        }
        Err(error) => {
            event.error(error);
        }
    }
    event.emit();
    result
}

#[tauri::command]
fn open_external(app: AppHandle, url: String) -> Result<(), String> {
    let mut event = WideEvent::start("open_external");
    let result = (|| {
        let parsed = url::Url::parse(&url).map_err(|error| format!("invalid URL: {error}"))?;
        event
            .set("scheme", parsed.scheme())
            .set("host", parsed.host_str().unwrap_or(""));
        if !matches!(parsed.scheme(), "http" | "https") {
            return Err("only http and https URLs can be opened externally".to_string());
        }
        app.opener()
            .open_url(parsed.as_str(), None::<&str>)
            .map_err(|error| error.to_string())
    })();
    match &result {
        Ok(()) => {
            event.success();
        }
        Err(error) => {
            event.error(error);
        }
    }
    event.emit();
    result
}

#[tauri::command]
fn log_frontend_event(
    event: String,
    outcome: Option<String>,
    fields: Option<Map<String, Value>>,
) -> Result<(), String> {
    if event.is_empty()
        || event.len() > 100
        || !event.chars().all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '_' | '-' | '.')
        })
    {
        return Err("invalid log event name".to_string());
    }
    let mut fields = fields.unwrap_or_default();
    if serde_json::to_string(&fields)
        .map(|serialized| serialized.len() > 65536)
        .unwrap_or(true)
    {
        return Err("log event fields are too large".to_string());
    }
    fields.insert("source".to_string(), Value::String("frontend".to_string()));
    let outcome = match outcome.as_deref() {
        Some("error") => "error",
        _ => "success",
    };
    openapply_logging::emit_event(&event, outcome, fields);
    Ok(())
}

fn wait_for_active_collections(state: &OpenatsState) -> bool {
    match state.collections.try_lock() {
        Ok(collections) => collections.active.is_some() || !collections.queued.is_empty(),
        Err(_) => true,
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let builder = tauri::Builder::default()
        .manage(OpenatsState::default())
        .setup(|_app| {
            let log_dir = PathBuf::from(LOG_DIR);
            let mut base = Map::new();
            base.insert(
                "app_version".to_string(),
                Value::String(env!("CARGO_PKG_VERSION").to_string()),
            );
            base.insert(
                "commit_hash".to_string(),
                Value::String(env!("OPENAPPLY_COMMIT").to_string()),
            );
            base.insert(
                "platform".to_string(),
                Value::String(std::env::consts::OS.to_string()),
            );
            base.insert(
                "arch".to_string(),
                Value::String(std::env::consts::ARCH.to_string()),
            );
            base.insert(
                "service".to_string(),
                Value::String("openapply".to_string()),
            );
            openapply_logging::init(
                LoggerConfig {
                    log_dir,
                    max_bytes: 5 * 1024 * 1024,
                    max_files: 3,
                    mirror_stderr: cfg!(debug_assertions),
                },
                base,
            );
            let mut event = WideEvent::start("app_started");
            event.success().emit();
            Ok(())
        });
    #[cfg(desktop)]
    let builder = builder.plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
        let mut event = WideEvent::start("single_instance_focus");
        if let Some(window) = app.get_webview_window("main") {
            let _ = window.show();
            let _ = window.set_focus();
            event.success().emit();
        } else {
            event.error("main window not found");
        }
    }));
    let app = builder
        .plugin(
            tauri_plugin_opener::Builder::new()
                .open_js_links_on_click(false)
                .build(),
        )
        .invoke_handler(tauri::generate_handler![
            load_jobs,
            load_watchlists,
            load_companies,
            load_ats,
            openats_collect_all,
            openats_start_collection,
            openats_collections,
            openats_progress,
            openats_pause,
            openats_resume,
            openats_pause_for_background,
            openats_resume_from_background,
            openats_cancel,
            openats_discover_verify,
            openats_validate_jobs,
            openats_drop_jobs,
            openats_dump,
            open_external,
            log_frontend_event
        ])
        .build(tauri::generate_context!())
        .expect("error while building OpenApply");

    app.run(|app_handle, event| {
        #[cfg(desktop)]
        if let RunEvent::ExitRequested { api, code, .. } = event {
            if code.is_some() {
                return;
            }
            let state = app_handle.state::<OpenatsState>();
            if state.shutting_down.swap(true, Ordering::AcqRel) {
                api.prevent_exit();
                return;
            }
            if !wait_for_active_collections(&state) {
                WideEvent::start("app_exit").success().emit();
                return;
            }
            api.prevent_exit();
            let app_handle = app_handle.clone();
            tauri::async_runtime::spawn(async move {
                let mut shutdown_event = WideEvent::start("app_shutdown");
                let (active_count, queued_count) = {
                    let state = app_handle.state::<OpenatsState>();
                    let collections = state.collections.lock().await;
                    (
                        collections.active.is_some() as u64,
                        collections.queued.len() as u64,
                    )
                };
                shutdown_event
                    .set("active_collections", active_count)
                    .set("queued_collections", queued_count);
                {
                    let state = app_handle.state::<OpenatsState>();
                    cancel_collections(&app_handle, state.inner(), None).await;
                }
                let deadline = Instant::now() + Duration::from_secs(10);
                let mut timed_out = false;
                loop {
                    let active = {
                        let state = app_handle.state::<OpenatsState>();
                        let collections = state.collections.lock().await;
                        collections.active.is_some()
                    };
                    if !active {
                        break;
                    }
                    if Instant::now() >= deadline {
                        timed_out = true;
                        break;
                    }
                    sleep(Duration::from_millis(50)).await;
                }
                shutdown_event.set("timed_out", timed_out).success().emit();
                WideEvent::start("app_exit")
                    .set("timed_out", timed_out)
                    .success()
                    .emit();
                app_handle.exit(0);
            });
        }
        #[cfg(not(desktop))]
        let _ = (app_handle, event);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn queued_collection(id: u64, paused: bool) -> QueuedCollection {
        let pause = PauseControl::new();
        if paused {
            pause.pause();
        }
        QueuedCollection {
            id,
            key: format!("company:{id}"),
            kind: "company".to_string(),
            targets: vec![format!("company-{id}")],
            label: format!("Company {id}"),
            request: CollectionRequest::Company {
                companies: vec![format!("company-{id}")],
            },
            include_descriptions: true,
            cancel: CancellationToken::new(),
            pause,
            progress: Arc::new(StdMutex::new(PipelineProgress {
                processed: 0,
                total: 10,
                jobs_collected: 0,
                jobs_persisted: 0,
                failures: 0,
                ats: None,
                slug: None,
                error: None,
                done: false,
                paused,
                job_id: Some(id),
            })),
        }
    }

    fn active_collection(id: u64, paused: bool) -> ActiveCollection {
        ActiveCollection {
            job: queued_collection(id, paused),
            started: StdInstant::now(),
        }
    }

    fn collections_with(
        active: Option<ActiveCollection>,
        queued: Vec<QueuedCollection>,
    ) -> CollectionsState {
        CollectionsState {
            revision: 0,
            next_id: 3,
            active,
            queued,
            worker_running: false,
            waiters: HashMap::new(),
            last_finished: None,
            background_paused: Vec::new(),
        }
    }

    #[test]
    fn background_pause_then_resume_only_touches_the_active_job() {
        let mut collections = collections_with(
            Some(active_collection(1, false)),
            vec![queued_collection(2, false)],
        );

        let (paused_ids, updates) = pause_collections_for_background(&mut collections);
        assert_eq!(paused_ids, vec![1]);
        assert_eq!(updates.len(), 1);
        let active = collections.active.as_ref().expect("active collection");
        assert!(active.job.pause.is_paused());
        assert!(!collections.queued[0].pause.is_paused());
        assert_eq!(collections.revision, 1);

        let resumed = resume_collections_from_background(&mut collections);
        assert_eq!(resumed.len(), 1);
        assert_eq!(resumed[0].job_id, Some(1));
        let active = collections.active.as_ref().expect("active collection");
        assert!(!active.job.pause.is_paused());
        assert!(!collections.queued[0].pause.is_paused());
        assert!(collections.background_paused.is_empty());
        assert_eq!(collections.revision, 2);

        assert!(resume_collections_from_background(&mut collections).is_empty());
        assert_eq!(collections.revision, 2);
    }

    #[test]
    fn background_pause_ignores_finished_and_already_paused_jobs() {
        let finished = active_collection(3, false);
        finished
            .job
            .progress
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .done = true;
        let mut collections = collections_with(Some(finished), Vec::new());

        let (paused_ids, updates) = pause_collections_for_background(&mut collections);
        assert!(paused_ids.is_empty());
        assert!(updates.is_empty());
        assert_eq!(collections.revision, 0);
        assert!(collections.background_paused.is_empty());

        let paused = active_collection(2, true);
        let mut collections = collections_with(Some(paused), Vec::new());
        let (paused_ids, updates) = pause_collections_for_background(&mut collections);
        assert!(paused_ids.is_empty());
        assert!(updates.is_empty());
    }

    #[test]
    fn collection_conflicts_include_running_and_queued_jobs() {
        let collections = collections_with(
            Some(active_collection(1, false)),
            vec![queued_collection(2, false)],
        );
        let company_request = |id: u64| CollectionRequest::Company {
            companies: vec![format!("company-{id}")],
        };

        let active = collection_conflict(&collections, "company:1", &company_request(1))
            .expect("active conflict");
        assert!(active.2);

        let queued = collection_conflict(&collections, "company:2", &company_request(2))
            .expect("queued conflict");
        assert_eq!(queued.0, "company:2");
        assert!(!queued.2);

        assert!(collection_conflict(&collections, "company:3", &company_request(3)).is_none());
    }

    #[test]
    fn snapshot_exposes_running_and_queued_jobs_separately() {
        let collections = collections_with(
            Some(active_collection(1, false)),
            vec![queued_collection(2, false)],
        );
        let snapshot = collections_snapshot(&collections);
        assert_eq!(snapshot.active.len(), 1);
        assert_eq!(snapshot.active[0].job.id, 1);
        assert_eq!(snapshot.queued.len(), 1);
        assert_eq!(snapshot.queued[0].id, 2);
    }
}
