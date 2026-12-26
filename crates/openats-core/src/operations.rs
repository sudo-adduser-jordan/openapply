use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use crate::database::Database;
use crate::discovery::{discover_companies, format_report, probe_sources, unreachable_required};
use crate::error::{AppError, Result};
use crate::http::HttpClient;
use crate::models::{AtsType, Company};
use crate::pipeline::{
    deduplicate_items, run_pipeline, JobToCollect, PauseControl, PipelineSummary, ProgressCallback,
};
use crate::validate::{
    ensure_known_ats, validate_company_urls, validate_job_urls, ValidationSummary,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DumpSummary {
    pub rows: usize,
    pub path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiscoverSummary {
    pub companies: Vec<Company>,
    pub count: usize,
    pub dry_run: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiscoverVerifySummary {
    pub report: String,
    pub unreachable: Vec<String>,
}

pub fn all_company_items(db: &Database, skip_ats: &[String]) -> Result<Vec<JobToCollect>> {
    let grouped = db.read_companies_by_ats()?;
    let skip: HashSet<&str> = skip_ats.iter().map(String::as_str).collect();
    let mut items = Vec::new();
    for (ats, companies) in grouped {
        if ats.is_disabled() || skip.contains(ats.as_str()) || ats == AtsType::Custom {
            continue;
        }
        for company in companies {
            items.push(JobToCollect {
                ats,
                slug: company.get("slug").cloned().unwrap_or_default(),
                name: company.get("name").cloned().unwrap_or_default(),
                url: company.get("url").cloned(),
            });
        }
    }
    Ok(deduplicate_items(items))
}

pub fn parse_ats_list(values: &[String]) -> Result<Vec<AtsType>> {
    let mut result = Vec::new();
    for value in values {
        let ats = ensure_known_ats(value)?;
        if !result.contains(&ats) {
            result.push(ats);
        }
    }
    Ok(result)
}

pub async fn collect_ats(
    db: &Database,
    parquet_dir: &Path,
    ats_values: &[String],
    skip_slugs: &[String],
    concurrent: bool,
    include_descriptions: bool,
    cancel: CancellationToken,
    pause: PauseControl,
    progress: Option<ProgressCallback>,
) -> Result<PipelineSummary> {
    let ats_types = parse_ats_list(ats_values)?;
    let skip: HashSet<&str> = skip_slugs.iter().map(String::as_str).collect();
    let grouped = db.read_companies_by_ats()?;
    let mut items = Vec::new();
    for ats in ats_types {
        if let Some(companies) = grouped.get(&ats) {
            for company in companies {
                let slug = company.get("slug").cloned().unwrap_or_default();
                if skip.contains(slug.as_str()) {
                    continue;
                }
                items.push(JobToCollect {
                    ats,
                    slug,
                    name: company.get("name").cloned().unwrap_or_default(),
                    url: company.get("url").cloned(),
                });
            }
        }
    }
    run_pipeline(
        deduplicate_items(items),
        db,
        &parquet_dir.to_path_buf(),
        concurrent,
        include_descriptions,
        cancel,
        pause,
        progress,
    )
    .await
}

pub async fn collect_company(
    db: &Database,
    parquet_dir: &Path,
    companies: &[String],
    concurrent: bool,
    include_descriptions: bool,
    cancel: CancellationToken,
    pause: PauseControl,
    progress: Option<ProgressCallback>,
) -> Result<PipelineSummary> {
    let all = all_company_items(db, &[])?;
    let mut items = Vec::new();
    for name in companies {
        for item in &all {
            if item.slug == *name || item.name == *name {
                items.push(item.clone());
            }
        }
    }
    if items.is_empty() {
        return Err(AppError::InvalidInput(format!(
            "Companies not found: {}",
            companies.join(", ")
        )));
    }
    run_pipeline(
        deduplicate_items(items),
        db,
        &parquet_dir.to_path_buf(),
        concurrent,
        include_descriptions,
        cancel,
        pause,
        progress,
    )
    .await
}

pub async fn collect_watchlist(
    db: &Database,
    parquet_dir: &Path,
    watchlist: Option<&str>,
    skip_ats: &[String],
    concurrent: bool,
    include_descriptions: bool,
    cancel: CancellationToken,
    pause: PauseControl,
    progress: Option<ProgressCallback>,
) -> Result<PipelineSummary> {
    let entries = db.read_watchlist_entries(watchlist)?;
    let skip: HashSet<&str> = skip_ats.iter().map(String::as_str).collect();
    let mut items = Vec::new();
    for entry in entries {
        let Some(ats) = AtsType::parse(&entry.ats) else {
            continue;
        };
        if ats.is_disabled() || skip.contains(ats.as_str()) {
            continue;
        }
        items.push(JobToCollect {
            ats,
            slug: entry.company_slug,
            name: entry.company_name,
            url: None,
        });
    }
    run_pipeline(
        deduplicate_items(items),
        db,
        &parquet_dir.to_path_buf(),
        concurrent,
        include_descriptions,
        cancel,
        pause,
        progress,
    )
    .await
}

pub async fn collect_all(
    db: &Database,
    parquet_dir: &Path,
    skip_ats: &[String],
    concurrent: bool,
    include_descriptions: bool,
    cancel: CancellationToken,
    pause: PauseControl,
    progress: Option<ProgressCallback>,
) -> Result<PipelineSummary> {
    let items = all_company_items(db, skip_ats)?;
    run_pipeline(
        items,
        db,
        &parquet_dir.to_path_buf(),
        concurrent,
        include_descriptions,
        cancel,
        pause,
        progress,
    )
    .await
}

pub async fn discover(db: &Database, ats: Option<&str>, dry_run: bool) -> Result<DiscoverSummary> {
    let ats_filter = match ats {
        Some(value) => Some(ensure_known_ats(value)?),
        None => None,
    };
    let client = HttpClient::default();
    let companies = discover_companies(db, &client, ats_filter, !dry_run).await?;
    Ok(DiscoverSummary {
        count: companies.len(),
        companies,
        dry_run,
    })
}

pub async fn discover_verify(offline: bool, verbose: bool) -> DiscoverVerifySummary {
    let results = probe_sources(offline, 15).await;
    let report = format_report(&results, verbose);
    let unreachable = unreachable_required(&results)
        .into_iter()
        .map(|result| {
            format!(
                "{}: {}",
                result.source.label,
                result.error.unwrap_or_default()
            )
        })
        .collect();
    DiscoverVerifySummary {
        report,
        unreachable,
    }
}

pub async fn validate_jobs(
    db: &Database,
    workers: usize,
    dry_run: bool,
) -> Result<ValidationSummary> {
    let client = HttpClient::default();
    validate_job_urls(db, workers, dry_run, &client).await
}

pub async fn validate_companies(
    db: &Database,
    workers: usize,
    dry_run: bool,
) -> Result<ValidationSummary> {
    let client = HttpClient::default();
    validate_company_urls(db, workers, dry_run, &client).await
}

pub fn dump_recent(db: &Database, parquet_dir: &Path) -> Result<DumpSummary> {
    let rows = db.dump_jobs_recent(parquet_dir)?;
    Ok(DumpSummary {
        rows,
        path: Some(
            parquet_dir
                .join("jobs_recent.parquet")
                .to_string_lossy()
                .to_string(),
        ),
    })
}

pub fn dump_ats(db: &Database, parquet_dir: &Path, ats: Option<&[String]>) -> Result<DumpSummary> {
    let rows = db.dump_jobs_by_ats(parquet_dir, ats)?;
    Ok(DumpSummary {
        rows,
        path: Some(
            parquet_dir
                .join("jobs_by_ats")
                .to_string_lossy()
                .to_string(),
        ),
    })
}

pub fn dump_company(
    db: &Database,
    parquet_dir: &Path,
    companies: Option<&[String]>,
) -> Result<DumpSummary> {
    let rows = db.dump_jobs_by_company(parquet_dir, companies)?;
    Ok(DumpSummary {
        rows,
        path: Some(
            parquet_dir
                .join("jobs_by_company")
                .to_string_lossy()
                .to_string(),
        ),
    })
}

pub fn dump_companies_table(db: &Database, parquet_dir: &Path) -> Result<DumpSummary> {
    let rows = db.dump_companies(parquet_dir)?;
    Ok(DumpSummary {
        rows,
        path: Some(
            parquet_dir
                .join("companies.parquet")
                .to_string_lossy()
                .to_string(),
        ),
    })
}

pub fn dump_watchlist_table(db: &Database, parquet_dir: &Path) -> Result<DumpSummary> {
    let rows = db.dump_watchlists(parquet_dir)?;
    Ok(DumpSummary {
        rows,
        path: Some(
            parquet_dir
                .join("watchlists.parquet")
                .to_string_lossy()
                .to_string(),
        ),
    })
}

pub fn dump_watchlist(
    db: &Database,
    parquet_dir: &Path,
    watchlist: Option<&str>,
) -> Result<DumpSummary> {
    let sources = match watchlist {
        Some(source) => vec![source.to_string()],
        None => db.read_watchlist_sources()?,
    };
    let mut rows = 0;
    for source in sources {
        rows += db.dump_watchlist_jobs(parquet_dir, &source)?;
    }
    Ok(DumpSummary {
        rows,
        path: Some(
            parquet_dir
                .join("jobs_by_watchlist")
                .to_string_lossy()
                .to_string(),
        ),
    })
}

pub fn load_watchlists_dir(db: &Database, directory: &Path) -> Result<usize> {
    db.load_watchlists_dir(directory)
}

pub fn load_database(
    db: &Database,
    companies_parquet: &Path,
    watchlists_dir: &Path,
) -> Result<(usize, usize)> {
    let companies = db.load_companies_from_parquet(companies_parquet)?;
    let watchlists = if watchlists_dir.exists() {
        db.load_watchlists_dir(watchlists_dir)?
    } else {
        0
    };
    Ok((companies, watchlists))
}

pub fn list_watchlist_titles(parquet_dir: &Path) -> Result<Vec<String>> {
    let dir = parquet_dir.join("watchlists");
    if !dir.exists() {
        return Ok(Vec::new());
    }
    let mut titles: Vec<String> = std::fs::read_dir(&dir)?
        .filter_map(std::result::Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.extension().and_then(|ext| ext.to_str()) == Some("parquet"))
        .filter_map(|path| {
            path.file_stem()
                .and_then(|stem| stem.to_str())
                .map(str::to_string)
        })
        .collect();
    titles.sort();
    Ok(titles)
}

pub fn remove_unwatched(db: &Database, dry_run: bool) -> Result<usize> {
    db.prune_unwatched_companies(dry_run)
}

pub fn watchlist_sources(db: &Database) -> Result<Vec<String>> {
    db.read_watchlist_sources()
}

pub fn status_preview(
    db: &Database,
    parquet_dir: &Path,
) -> Result<HashMap<String, serde_json::Value>> {
    let mut map = HashMap::new();
    map.insert(
        "companyCount".to_string(),
        serde_json::json!(db.company_count()?),
    );
    map.insert("atsCount".to_string(), serde_json::json!(db.ats_count()?));
    map.insert("jobCount".to_string(), serde_json::json!(db.job_count()?));
    map.insert(
        "recentJobCount".to_string(),
        serde_json::json!(db.recent_job_count()?),
    );
    map.insert(
        "parquetDir".to_string(),
        serde_json::json!(parquet_dir.to_string_lossy()),
    );
    map.insert(
        "watchlists".to_string(),
        serde_json::json!(db.read_watchlist_sources()?),
    );
    Ok(map)
}

pub fn parquet_dir_for(base: &Path) -> PathBuf {
    base.join("parquet")
}
