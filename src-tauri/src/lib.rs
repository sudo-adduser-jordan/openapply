use std::collections::{BTreeMap, HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex as StdMutex, OnceLock};

use openapply_core::models::{JobMarker, WatchlistCategory, WatchlistCompany};
use openats_core::database::Database;
use openats_core::error::AppError;
use openats_core::http::HttpClient;
use openats_core::models::Job;
use openats_core::operations;
use openats_core::pipeline::{PauseControl, PipelineProgress, PipelineSummary};
use openats_core::validate::{
    get_ats_status, validate_company_urls, validate_job_urls, AtsStatusSummary, ValidationSummary,
};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_opener::OpenerExt;
use tokio::sync::{oneshot, Mutex};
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
    key: String,
    kind: String,
    targets: Vec<String>,
    label: String,
    request: CollectionRequest,
    concurrent: bool,
    include_descriptions: bool,
}

struct ActiveCollection {
    id: u64,
    key: String,
    kind: String,
    targets: Vec<String>,
    label: String,
    cancel: CancellationToken,
    pause: PauseControl,
    progress: Arc<StdMutex<PipelineProgress>>,
}

#[derive(Debug, Clone, Serialize)]
struct QueueJobSnapshot {
    id: u64,
    key: String,
    kind: String,
    targets: Vec<String>,
    label: String,
}

#[derive(Debug, Clone, Serialize)]
struct ActiveCollectionSnapshot {
    #[serde(flatten)]
    job: QueueJobSnapshot,
    paused: bool,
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
struct QueueSnapshot {
    revision: u64,
    active: Option<ActiveCollectionSnapshot>,
    pending: Vec<QueueJobSnapshot>,
    last_finished: Option<FinishedCollectionSnapshot>,
}

struct QueueState {
    revision: u64,
    next_id: u64,
    pending: VecDeque<CollectionJobSpec>,
    active: Option<ActiveCollection>,
    waiters: HashMap<u64, oneshot::Sender<Result<PipelineSummary, String>>>,
    worker_running: bool,
    last_finished: Option<FinishedCollectionSnapshot>,
}

struct OpenatsState {
    queue: Arc<Mutex<QueueState>>,
}

impl Default for OpenatsState {
    fn default() -> Self {
        Self {
            queue: Arc::new(Mutex::new(QueueState {
                revision: 0,
                next_id: 1,
                pending: VecDeque::new(),
                active: None,
                waiters: HashMap::new(),
                worker_running: false,
                last_finished: None,
            })),
        }
    }
}

fn data_root(app: &AppHandle) -> Result<PathBuf, String> {
    let dir = app
        .path()
        .app_data_dir()
        .map_err(|error| error.to_string())?;
    std::fs::create_dir_all(&dir).map_err(|error| error.to_string())?;
    Ok(dir)
}

fn openats_db(app: &AppHandle) -> Result<Database, String> {
    let root = data_root(app)?;
    let db = Database::new(root.join("openats.db"));
    db.initialize().map_err(|error| error.to_string())?;
    Ok(db)
}

fn parquet_dir(app: &AppHandle) -> Result<PathBuf, String> {
    let dir = data_root(app)?.join("parquet");
    std::fs::create_dir_all(&dir).map_err(|error| error.to_string())?;
    Ok(dir)
}

const SEED_VERSION: &str = "2";
const LOCAL_COMPANIES_PARQUET: &[u8] = include_bytes!("../../data/companies.parquet");
const LOCAL_WATCHLIST_500_PARQUET: &[u8] = include_bytes!("../../data/watchlists/500.parquet");
const LOCAL_WATCHLIST_1000_PARQUET: &[u8] = include_bytes!("../../data/watchlists/1000.parquet");
const LOCAL_WATCHLIST_2000_PARQUET: &[u8] = include_bytes!("../../data/watchlists/2000.parquet");

fn seed_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

async fn seed_openats(app: &AppHandle, force: bool) -> Result<(usize, usize, usize), String> {
    let _guard = seed_lock().lock().await;
    let db = openats_db(app)?;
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

async fn ensure_seeded(app: &AppHandle) -> Result<(), String> {
    seed_openats(app, false).await.map(|_| ())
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
async fn load_jobs(app: AppHandle) -> Result<Vec<JobMarker>, String> {
    ensure_seeded(&app).await?;
    let db = openats_db(&app)?;
    let jobs = db.read_jobs().map_err(|error| error.to_string())?;
    Ok(jobs.into_iter().map(job_to_marker).collect())
}

#[tauri::command]
async fn load_watchlists(app: AppHandle) -> Result<Vec<WatchlistCategory>, String> {
    ensure_seeded(&app).await?;
    let db = openats_db(&app)?;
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
    Ok(categories)
}

#[tauri::command]
async fn load_companies(app: AppHandle) -> Result<Vec<HashMap<String, Option<String>>>, String> {
    ensure_seeded(&app).await?;
    let db = openats_db(&app)?;
    db.read_tables("companies")
        .map_err(|error| error.to_string())
}

#[tauri::command]
async fn load_ats(app: AppHandle) -> Result<Vec<HashMap<String, Option<String>>>, String> {
    ensure_seeded(&app).await?;
    let db = openats_db(&app)?;
    db.read_tables("ats").map_err(|error| error.to_string())
}

#[tauri::command]
async fn openats_status(app: AppHandle) -> Result<serde_json::Value, String> {
    ensure_seeded(&app).await?;
    let db = openats_db(&app)?;
    let parquet = parquet_dir(&app)?;
    let preview = operations::status_preview(&db, &parquet).map_err(|e| e.to_string())?;
    let status = get_ats_status(&[]);
    Ok(serde_json::json!({
        "preview": preview,
        "ats": status,
    }))
}

#[tauri::command]
fn openats_list_ats() -> AtsStatusSummary {
    get_ats_status(&[])
}

#[tauri::command]
fn openats_discoverers() -> Vec<String> {
    openats_core::discovery::registered_discoverers()
        .into_iter()
        .map(|ats| ats.as_str().to_string())
        .collect()
}

fn emit_progress(app: &AppHandle, progress: PipelineProgress) {
    let _ = app.emit("openats-progress", progress);
}

fn queue_job_snapshot(job: &CollectionJobSpec) -> QueueJobSnapshot {
    QueueJobSnapshot {
        id: job.id,
        key: job.key.clone(),
        kind: job.kind.clone(),
        targets: job.targets.clone(),
        label: job.label.clone(),
    }
}

fn active_job_snapshot(active: &ActiveCollection) -> ActiveCollectionSnapshot {
    ActiveCollectionSnapshot {
        job: QueueJobSnapshot {
            id: active.id,
            key: active.key.clone(),
            kind: active.kind.clone(),
            targets: active.targets.clone(),
            label: active.label.clone(),
        },
        paused: active.pause.is_paused(),
    }
}

fn queue_snapshot(state: &QueueState) -> QueueSnapshot {
    QueueSnapshot {
        revision: state.revision,
        active: state.active.as_ref().map(active_job_snapshot),
        pending: state.pending.iter().map(queue_job_snapshot).collect(),
        last_finished: state.last_finished.clone(),
    }
}

fn emit_queue_snapshot(app: &AppHandle, snapshot: &QueueSnapshot) {
    let _ = app.emit("openats-queue", snapshot.clone());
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

async fn enqueue_collection(
    app: &AppHandle,
    state: &OpenatsState,
    kind: &str,
    targets: Vec<String>,
    skip: Vec<String>,
    concurrent: bool,
    include_descriptions: bool,
    wait_for_result: bool,
) -> Result<
    (
        QueueSnapshot,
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
        let mut queue = state.queue.lock().await;
        let duplicate = queue
            .active
            .as_ref()
            .is_some_and(|active| active.key == key)
            || queue.pending.iter().any(|job| job.key == key);
        if duplicate {
            return Err("This collection job is already running or queued".to_string());
        }
        let id = queue.next_id;
        queue.next_id += 1;
        if let Some(sender) = sender {
            queue.waiters.insert(id, sender);
        }
        queue.pending.push_back(CollectionJobSpec {
            id,
            key,
            kind,
            targets,
            label,
            request,
            concurrent,
            include_descriptions,
        });
        queue.revision += 1;
        let snapshot = queue_snapshot(&queue);
        let start_worker = !queue.worker_running;
        if start_worker {
            queue.worker_running = true;
        }
        (snapshot, start_worker)
    };
    emit_queue_snapshot(app, &snapshot);
    if start_worker {
        let app_handle = app.clone();
        let queue = state.queue.clone();
        tauri::async_runtime::spawn(async move {
            run_queue_worker(app_handle, queue).await;
        });
    }
    Ok((snapshot, receiver))
}

async fn execute_collection_job(
    app: &AppHandle,
    job: &CollectionJobSpec,
    cancel: CancellationToken,
    pause: PauseControl,
    progress_state: Arc<StdMutex<PipelineProgress>>,
) -> Result<PipelineSummary, String> {
    let db = openats_db(app)?;
    let parquet = parquet_dir(app)?;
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
                job.concurrent,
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
                job.concurrent,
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
                job.concurrent,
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
                job.concurrent,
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

async fn run_queue_worker(app: AppHandle, queue: Arc<Mutex<QueueState>>) {
    loop {
        let next = {
            let mut guard = queue.lock().await;
            let Some(job) = guard.pending.pop_front() else {
                guard.worker_running = false;
                break;
            };
            let cancel = CancellationToken::new();
            let pause = PauseControl::new();
            let progress = Arc::new(StdMutex::new(PipelineProgress::default()));
            guard.active = Some(ActiveCollection {
                id: job.id,
                key: job.key.clone(),
                kind: job.kind.clone(),
                targets: job.targets.clone(),
                label: job.label.clone(),
                cancel: cancel.clone(),
                pause: pause.clone(),
                progress: progress.clone(),
            });
            guard.revision += 1;
            let snapshot = queue_snapshot(&guard);
            (job, cancel, pause, progress, snapshot)
        };
        emit_queue_snapshot(&app, &next.4);
        let (job, cancel, pause, progress, _) = next;
        let result = execute_collection_job(&app, &job, cancel, pause, progress).await;
        let snapshot = {
            let mut guard = queue.lock().await;
            if let Some(active) = guard.active.take() {
                let finished = match &result {
                    Ok(summary) => FinishedCollectionSnapshot {
                        id: active.id,
                        key: active.key.clone(),
                        label: active.label.clone(),
                        status: if summary.cancelled {
                            "cancelled".to_string()
                        } else {
                            "completed".to_string()
                        },
                        summary: Some(summary.clone()),
                        error: None,
                    },
                    Err(error) => FinishedCollectionSnapshot {
                        id: active.id,
                        key: active.key.clone(),
                        label: active.label.clone(),
                        status: "failed".to_string(),
                        summary: None,
                        error: Some(error.clone()),
                    },
                };
                guard.last_finished = Some(finished);
                if let Some(waiter) = guard.waiters.remove(&active.id) {
                    let _ = waiter.send(result);
                }
            }
            guard.revision += 1;
            queue_snapshot(&guard)
        };
        emit_queue_snapshot(&app, &snapshot);
    }
}

async fn enqueue_and_wait(
    app: &AppHandle,
    state: &OpenatsState,
    kind: &str,
    targets: Vec<String>,
    skip: Vec<String>,
    concurrent: bool,
    include_descriptions: bool,
) -> Result<PipelineSummary, String> {
    let (_, receiver) = enqueue_collection(
        app,
        state,
        kind,
        targets,
        skip,
        concurrent,
        include_descriptions,
        true,
    )
    .await?;
    match receiver {
        Some(receiver) => match receiver.await {
            Ok(result) => result,
            Err(_) => Err("Collection job was removed from the queue".to_string()),
        },
        None => Err("Collection job did not return a result".to_string()),
    }
}

#[tauri::command]
async fn openats_collect_all(
    app: AppHandle,
    state: State<'_, OpenatsState>,
    skip: Option<Vec<String>>,
    concurrent: Option<bool>,
    include_descriptions: Option<bool>,
) -> Result<PipelineSummary, String> {
    enqueue_and_wait(
        &app,
        state.inner(),
        "all",
        Vec::new(),
        skip.unwrap_or_default(),
        concurrent.unwrap_or(false),
        include_descriptions.unwrap_or(true),
    )
    .await
}

#[tauri::command]
async fn openats_collect_company(
    app: AppHandle,
    state: State<'_, OpenatsState>,
    companies: Vec<String>,
    concurrent: Option<bool>,
    include_descriptions: Option<bool>,
) -> Result<PipelineSummary, String> {
    enqueue_and_wait(
        &app,
        state.inner(),
        "company",
        companies,
        Vec::new(),
        concurrent.unwrap_or(false),
        include_descriptions.unwrap_or(true),
    )
    .await
}

#[tauri::command]
async fn openats_collect_ats(
    app: AppHandle,
    state: State<'_, OpenatsState>,
    ats: Vec<String>,
    skip: Option<Vec<String>>,
    concurrent: Option<bool>,
    include_descriptions: Option<bool>,
) -> Result<PipelineSummary, String> {
    enqueue_and_wait(
        &app,
        state.inner(),
        "ats",
        ats,
        skip.unwrap_or_default(),
        concurrent.unwrap_or(false),
        include_descriptions.unwrap_or(true),
    )
    .await
}

#[tauri::command]
async fn openats_collect_watchlist(
    app: AppHandle,
    state: State<'_, OpenatsState>,
    watchlist: Option<String>,
    skip_ats: Option<Vec<String>>,
    concurrent: Option<bool>,
    include_descriptions: Option<bool>,
) -> Result<PipelineSummary, String> {
    enqueue_and_wait(
        &app,
        state.inner(),
        "watchlist",
        watchlist.into_iter().collect(),
        skip_ats.unwrap_or_default(),
        concurrent.unwrap_or(false),
        include_descriptions.unwrap_or(true),
    )
    .await
}

#[tauri::command]
async fn openats_enqueue_collection(
    app: AppHandle,
    state: State<'_, OpenatsState>,
    kind: String,
    targets: Option<Vec<String>>,
    skip: Option<Vec<String>>,
    concurrent: Option<bool>,
    include_descriptions: Option<bool>,
) -> Result<QueueSnapshot, String> {
    let (snapshot, _) = enqueue_collection(
        &app,
        state.inner(),
        &kind,
        targets.unwrap_or_default(),
        skip.unwrap_or_default(),
        concurrent.unwrap_or(false),
        include_descriptions.unwrap_or(true),
        false,
    )
    .await?;
    Ok(snapshot)
}

#[tauri::command]
async fn openats_queue(state: State<'_, OpenatsState>) -> Result<QueueSnapshot, String> {
    let guard = state.queue.lock().await;
    Ok(queue_snapshot(&guard))
}

#[tauri::command]
async fn openats_remove_queued(
    app: AppHandle,
    state: State<'_, OpenatsState>,
    id: u64,
) -> Result<QueueSnapshot, String> {
    let snapshot = {
        let mut guard = state.queue.lock().await;
        let Some(index) = guard.pending.iter().position(|job| job.id == id) else {
            return Err("Queued collection job not found".to_string());
        };
        guard.pending.remove(index);
        guard.waiters.remove(&id);
        guard.revision += 1;
        queue_snapshot(&guard)
    };
    emit_queue_snapshot(&app, &snapshot);
    Ok(snapshot)
}

#[tauri::command]
async fn openats_progress(
    state: State<'_, OpenatsState>,
) -> Result<Option<PipelineProgress>, String> {
    let progress = {
        let guard = state.queue.lock().await;
        guard.active.as_ref().map(|active| active.progress.clone())
    };
    let Some(progress) = progress else {
        return Ok(None);
    };
    let snapshot = progress
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .clone();
    Ok(Some(snapshot))
}

#[tauri::command]
async fn openats_pause(app: AppHandle, state: State<'_, OpenatsState>) -> Result<bool, String> {
    let (progress, queue) = {
        let mut guard = state.queue.lock().await;
        let Some(active) = guard.active.as_ref() else {
            return Ok(false);
        };
        let pause = active.pause.clone();
        let progress = active.progress.clone();
        pause.pause();
        guard.revision += 1;
        let queue = queue_snapshot(&guard);
        (progress, queue)
    };
    let snapshot = {
        let mut latest = progress.lock().unwrap_or_else(|error| error.into_inner());
        latest.paused = true;
        latest.clone()
    };
    emit_progress(&app, snapshot);
    emit_queue_snapshot(&app, &queue);
    Ok(true)
}

#[tauri::command]
async fn openats_resume(app: AppHandle, state: State<'_, OpenatsState>) -> Result<bool, String> {
    let (progress, queue) = {
        let mut guard = state.queue.lock().await;
        let Some(active) = guard.active.as_ref() else {
            return Ok(false);
        };
        let pause = active.pause.clone();
        let progress = active.progress.clone();
        pause.resume();
        guard.revision += 1;
        let queue = queue_snapshot(&guard);
        (progress, queue)
    };
    let snapshot = {
        let mut latest = progress.lock().unwrap_or_else(|error| error.into_inner());
        latest.paused = false;
        latest.clone()
    };
    emit_progress(&app, snapshot);
    emit_queue_snapshot(&app, &queue);
    Ok(true)
}

#[tauri::command]
async fn openats_cancel(state: State<'_, OpenatsState>) -> Result<bool, String> {
    let cancel = {
        let guard = state.queue.lock().await;
        guard.active.as_ref().map(|active| active.cancel.clone())
    };
    if let Some(cancel) = cancel {
        cancel.cancel();
        Ok(true)
    } else {
        Ok(false)
    }
}

#[tauri::command]
async fn openats_discover_verify(
    offline: Option<bool>,
    verbose: Option<bool>,
) -> operations::DiscoverVerifySummary {
    operations::discover_verify(offline.unwrap_or(false), verbose.unwrap_or(false)).await
}

#[tauri::command]
async fn openats_validate_jobs(
    app: AppHandle,
    workers: Option<usize>,
    dry_run: Option<bool>,
) -> Result<ValidationSummary, String> {
    let db = openats_db(&app)?;
    let client = HttpClient::new().map_err(|error| error.to_string())?;
    validate_job_urls(
        &db,
        workers.unwrap_or(16).max(1),
        dry_run.unwrap_or(false),
        &client,
    )
    .await
    .map_err(|error| error.to_string())
}

#[tauri::command]
async fn openats_validate_companies(
    app: AppHandle,
    workers: Option<usize>,
    dry_run: Option<bool>,
) -> Result<ValidationSummary, String> {
    let db = openats_db(&app)?;
    let client = HttpClient::new().map_err(|error| error.to_string())?;
    validate_company_urls(
        &db,
        workers.unwrap_or(16).max(1),
        dry_run.unwrap_or(false),
        &client,
    )
    .await
    .map_err(|error| error.to_string())
}

#[tauri::command]
async fn openats_dump(
    app: AppHandle,
    kind: String,
    args: Option<Vec<String>>,
) -> Result<operations::DumpSummary, String> {
    let db = openats_db(&app)?;
    let parquet = parquet_dir(&app)?;
    let args = args.unwrap_or_default();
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

#[tauri::command]
async fn openats_load_database(app: AppHandle) -> Result<serde_json::Value, String> {
    let (companies, watchlists, ats) = seed_openats(&app, true).await?;
    Ok(serde_json::json!({
        "companies": companies,
        "watchlists": watchlists,
        "ats": ats,
    }))
}

#[tauri::command]
async fn openats_watchlist_titles(app: AppHandle) -> Result<Vec<String>, String> {
    ensure_seeded(&app).await?;
    let db = openats_db(&app)?;
    db.read_watchlist_sources()
        .map_err(|error| error.to_string())
}

#[tauri::command]
async fn openats_remove_unwatched(app: AppHandle, dry_run: Option<bool>) -> Result<usize, String> {
    let db = openats_db(&app)?;
    operations::remove_unwatched(&db, dry_run.unwrap_or(false)).map_err(|error| error.to_string())
}

#[tauri::command]
fn open_external(app: AppHandle, url: String) -> Result<(), String> {
    let parsed = url::Url::parse(&url).map_err(|error| format!("invalid URL: {error}"))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err("only http and https URLs can be opened externally".to_string());
    }
    app.opener()
        .open_url(parsed.as_str(), None::<&str>)
        .map_err(|error| error.to_string())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .manage(OpenatsState::default())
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
            openats_status,
            openats_list_ats,
            openats_discoverers,
            openats_collect_all,
            openats_collect_company,
            openats_collect_ats,
            openats_collect_watchlist,
            openats_enqueue_collection,
            openats_queue,
            openats_remove_queued,
            openats_progress,
            openats_pause,
            openats_resume,
            openats_cancel,
            openats_discover_verify,
            openats_validate_jobs,
            openats_validate_companies,
            openats_dump,
            openats_load_database,
            openats_watchlist_titles,
            openats_remove_unwatched,
            open_external
        ])
        .run(tauri::generate_context!())
        .expect("error while running OpenApply");
}
