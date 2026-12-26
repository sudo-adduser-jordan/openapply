use std::collections::{BTreeMap, HashMap};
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
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_opener::OpenerExt;
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

struct ActiveCollection {
    cancel: CancellationToken,
    pause: PauseControl,
    progress: Arc<StdMutex<PipelineProgress>>,
}

struct OpenatsState {
    active: Arc<Mutex<Option<ActiveCollection>>>,
}

impl Default for OpenatsState {
    fn default() -> Self {
        Self {
            active: Arc::new(Mutex::new(None)),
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

async fn start_collect<F, Fut>(
    app: AppHandle,
    state: State<'_, OpenatsState>,
    operation: F,
) -> Result<PipelineSummary, String>
where
    F: FnOnce(CancellationToken, PauseControl, openats_core::pipeline::ProgressCallback) -> Fut,
    Fut: std::future::Future<Output = Result<PipelineSummary, AppError>>,
{
    let cancel = CancellationToken::new();
    let pause = PauseControl::new();
    let progress_state = Arc::new(StdMutex::new(PipelineProgress::default()));
    {
        let mut active = state.active.lock().await;
        if active.is_some() {
            return Err("A collection is already running".to_string());
        }
        *active = Some(ActiveCollection {
            cancel: cancel.clone(),
            pause: pause.clone(),
            progress: progress_state.clone(),
        });
    }
    let app_handle = app.clone();
    let latest_progress = progress_state.clone();
    let progress: openats_core::pipeline::ProgressCallback = Arc::new(move |event| {
        if let Ok(mut snapshot) = latest_progress.lock() {
            *snapshot = event.clone();
        }
        emit_progress(&app_handle, event);
    });
    let result = operation(cancel, pause, progress).await;
    let mut active = state.active.lock().await;
    *active = None;
    result.map_err(|error| error.to_string())
}

#[tauri::command]
async fn openats_collect_all(
    app: AppHandle,
    state: State<'_, OpenatsState>,
    skip: Option<Vec<String>>,
    concurrent: Option<bool>,
    include_descriptions: Option<bool>,
) -> Result<PipelineSummary, String> {
    let db = openats_db(&app)?;
    let parquet = parquet_dir(&app)?;
    let skip = skip.unwrap_or_default();
    let concurrent = concurrent.unwrap_or(false);
    let include_descriptions = include_descriptions.unwrap_or(true);
    start_collect(
        app.clone(),
        state,
        move |cancel, pause, progress| async move {
            operations::collect_all(
                &db,
                &parquet,
                &skip,
                concurrent,
                include_descriptions,
                cancel,
                pause,
                Some(progress),
            )
            .await
        },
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
    if companies.is_empty() {
        return Err("At least one company is required".to_string());
    }
    let db = openats_db(&app)?;
    let parquet = parquet_dir(&app)?;
    let concurrent = concurrent.unwrap_or(false);
    let include_descriptions = include_descriptions.unwrap_or(true);
    start_collect(
        app.clone(),
        state,
        move |cancel, pause, progress| async move {
            operations::collect_company(
                &db,
                &parquet,
                &companies,
                concurrent,
                include_descriptions,
                cancel,
                pause,
                Some(progress),
            )
            .await
        },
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
    if ats.is_empty() {
        return Err("At least one ATS type is required".to_string());
    }
    let db = openats_db(&app)?;
    let parquet = parquet_dir(&app)?;
    let skip = skip.unwrap_or_default();
    let concurrent = concurrent.unwrap_or(false);
    let include_descriptions = include_descriptions.unwrap_or(true);
    start_collect(
        app.clone(),
        state,
        move |cancel, pause, progress| async move {
            operations::collect_ats(
                &db,
                &parquet,
                &ats,
                &skip,
                concurrent,
                include_descriptions,
                cancel,
                pause,
                Some(progress),
            )
            .await
        },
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
    let db = openats_db(&app)?;
    let parquet = parquet_dir(&app)?;
    let skip_ats = skip_ats.unwrap_or_default();
    let concurrent = concurrent.unwrap_or(false);
    let include_descriptions = include_descriptions.unwrap_or(true);
    start_collect(
        app.clone(),
        state,
        move |cancel, pause, progress| async move {
            operations::collect_watchlist(
                &db,
                &parquet,
                watchlist.as_deref(),
                &skip_ats,
                concurrent,
                include_descriptions,
                cancel,
                pause,
                Some(progress),
            )
            .await
        },
    )
    .await
}

#[tauri::command]
async fn openats_progress(
    state: State<'_, OpenatsState>,
) -> Result<Option<PipelineProgress>, String> {
    let progress = {
        let guard = state.active.lock().await;
        guard.as_ref().map(|active| active.progress.clone())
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
    let active = {
        let guard = state.active.lock().await;
        guard
            .as_ref()
            .map(|active| (active.pause.clone(), active.progress.clone()))
    };
    let Some((pause, progress)) = active else {
        return Ok(false);
    };
    pause.pause();
    let snapshot = {
        let mut latest = progress.lock().unwrap_or_else(|error| error.into_inner());
        latest.paused = true;
        latest.clone()
    };
    emit_progress(&app, snapshot);
    Ok(true)
}

#[tauri::command]
async fn openats_resume(app: AppHandle, state: State<'_, OpenatsState>) -> Result<bool, String> {
    let active = {
        let guard = state.active.lock().await;
        guard
            .as_ref()
            .map(|active| (active.pause.clone(), active.progress.clone()))
    };
    let Some((pause, progress)) = active else {
        return Ok(false);
    };
    pause.resume();
    let snapshot = {
        let mut latest = progress.lock().unwrap_or_else(|error| error.into_inner());
        latest.paused = false;
        latest.clone()
    };
    emit_progress(&app, snapshot);
    Ok(true)
}

#[tauri::command]
async fn openats_cancel(state: State<'_, OpenatsState>) -> Result<bool, String> {
    let active = state.active.lock().await;
    if let Some(active) = active.as_ref() {
        active.cancel.cancel();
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
