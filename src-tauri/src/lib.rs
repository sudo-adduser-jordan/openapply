use std::path::PathBuf;

use openapply_core::datasets::{
    load_jobs as load_jobs_from_cache, load_watchlists as load_watchlists_from_cache,
};
use openapply_core::models::{JobMarker, WatchlistCategory};
use tauri::{AppHandle, Manager};
use tauri_plugin_opener::OpenerExt;

fn cache_dir(app: &AppHandle) -> Result<PathBuf, String> {
    app.path()
        .app_cache_dir()
        .map_err(|error| error.to_string())
}

#[tauri::command]
async fn load_jobs(app: AppHandle) -> Result<Vec<JobMarker>, String> {
    let cache_dir = cache_dir(&app)?;
    load_jobs_from_cache(&cache_dir)
        .await
        .map_err(|error| error.to_string())
}

#[tauri::command]
async fn load_watchlists(app: AppHandle) -> Result<Vec<WatchlistCategory>, String> {
    let cache_dir = cache_dir(&app)?;
    load_watchlists_from_cache(&cache_dir)
        .await
        .map_err(|error| error.to_string())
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
        .plugin(
            tauri_plugin_opener::Builder::new()
                .open_js_links_on_click(false)
                .build(),
        )
        .invoke_handler(tauri::generate_handler![
            load_jobs,
            load_watchlists,
            open_external
        ])
        .run(tauri::generate_context!())
        .expect("error while running OpenApply");
}
