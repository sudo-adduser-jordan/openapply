use std::collections::HashSet;

use crate::database::Database;
use crate::error::{AppError, Result};
use crate::models::AtsType;

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ValidationSummary {
    pub passed: usize,
    pub failed: usize,
    pub skipped: usize,
    pub total: usize,
    pub removed: usize,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct AtsStatusSummary {
    pub missing_ats: Vec<String>,
    pub disabled_ats: Vec<String>,
    pub enabled_ats: Vec<String>,
}

pub fn get_ats_status(skipped: &[String]) -> AtsStatusSummary {
    let registered: HashSet<&str> = crate::collectors::registry::registered_ats()
        .iter()
        .map(|ats| ats.as_str())
        .collect();
    let known: HashSet<&str> = AtsType::ALL.iter().map(|ats| ats.as_str()).collect();
    let excluded: HashSet<&str> = AtsType::ALL
        .iter()
        .filter(|ats| ats.is_disabled())
        .map(|ats| ats.as_str())
        .chain(skipped.iter().map(String::as_str))
        .collect();
    let mut missing = Vec::new();
    let mut disabled = Vec::new();
    let mut enabled = Vec::new();
    for ats in known {
        if !registered.contains(ats) {
            missing.push(ats.to_string());
        } else if excluded.contains(ats) {
            disabled.push(ats.to_string());
        } else {
            enabled.push(ats.to_string());
        }
    }
    missing.sort();
    disabled.sort();
    enabled.sort();
    AtsStatusSummary {
        missing_ats: missing,
        disabled_ats: disabled,
        enabled_ats: enabled,
    }
}

fn load_job_validation_rows(db: &Database) -> Result<Vec<(String, String, String)>> {
    let connection = db.connect()?;
    let mut statement = connection.prepare(crate::schema::SELECT_JOBS_FOR_VALIDATION)?;
    let rows = statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
        .filter_map(std::result::Result::ok)
        .collect();
    Ok(rows)
}

fn load_company_validation_rows(db: &Database) -> Result<Vec<(i64, String, String, String)>> {
    let connection = db.connect()?;
    let mut statement = connection.prepare(crate::schema::SELECT_COMPANIES_FOR_VALIDATION)?;
    let rows = statement
        .query_map([], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })?
        .filter_map(std::result::Result::ok)
        .collect();
    Ok(rows)
}

fn delete_company_rows(db: &Database, rowids: &[i64]) -> Result<()> {
    let connection = db.connect()?;
    for rowid in rowids {
        connection.execute("DELETE FROM companies WHERE rowid = ?1", [rowid])?;
    }
    Ok(())
}

async fn blocking_db_task<T, F>(task: F) -> Result<T>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T> + Send + 'static,
{
    tokio::task::spawn_blocking(task)
        .await
        .map_err(|error| AppError::Other(format!("database task failed: {error}")))?
}

pub async fn validate_job_urls(
    db: &Database,
    max_workers: usize,
    dry_run: bool,
    client: &crate::http::HttpClient,
) -> Result<ValidationSummary> {
    let db_for_load = db.clone();
    let rows = blocking_db_task(move || load_job_validation_rows(&db_for_load)).await?;
    let total = rows.len();
    let semaphore = std::sync::Arc::new(tokio::sync::Semaphore::new(max_workers.max(1)));
    let mut tasks = Vec::new();
    for (global_id, url, _title) in rows {
        let semaphore = semaphore.clone();
        let client = client.clone();
        tasks.push(tokio::spawn(async move {
            let _permit = semaphore.acquire().await.ok();
            match client.get(&url).await {
                Ok(response) => {
                    let status = response.status().as_u16();
                    if status == 404 || status == 410 {
                        ("delete", Some(global_id))
                    } else if response.status().is_success() {
                        ("ok", None)
                    } else {
                        ("skip", None)
                    }
                }
                Err(_) => ("skip", None),
            }
        }));
    }
    let mut passed = 0;
    let mut failed = 0;
    let mut skipped = 0;
    let mut failed_ids = Vec::new();
    for task in tasks {
        if let Ok((status, id)) = task.await {
            match status {
                "ok" => passed += 1,
                "delete" => {
                    if dry_run {
                        skipped += 1;
                    } else {
                        failed += 1;
                        if let Some(id) = id {
                            failed_ids.push(id);
                        }
                    }
                }
                _ => skipped += 1,
            }
        } else {
            skipped += 1;
        }
    }
    if !failed_ids.is_empty() && !dry_run {
        let db_for_delete = db.clone();
        blocking_db_task(move || db_for_delete.delete_jobs(&failed_ids)).await?;
    }
    Ok(ValidationSummary {
        passed,
        failed,
        skipped,
        total,
        removed: if dry_run { 0 } else { failed },
    })
}

pub async fn validate_company_urls(
    db: &Database,
    max_workers: usize,
    dry_run: bool,
    client: &crate::http::HttpClient,
) -> Result<ValidationSummary> {
    let db_for_load = db.clone();
    let rows = blocking_db_task(move || load_company_validation_rows(&db_for_load)).await?;
    let total = rows.len();
    let semaphore = std::sync::Arc::new(tokio::sync::Semaphore::new(max_workers.max(1)));
    let mut tasks = Vec::new();
    for (rowid, _name, _slug, url) in rows {
        let semaphore = semaphore.clone();
        let client = client.clone();
        tasks.push(tokio::spawn(async move {
            let _permit = semaphore.acquire().await.ok();
            match client.get(&url).await {
                Ok(response) => {
                    let status = response.status().as_u16();
                    if status == 404 || status == 410 {
                        ("delete", Some(rowid))
                    } else if response.status().is_success() {
                        ("ok", None)
                    } else {
                        ("skip", None)
                    }
                }
                Err(_) => ("skip", None),
            }
        }));
    }
    let mut passed = 0;
    let mut failed = 0;
    let mut skipped = 0;
    let mut failed_ids = Vec::new();
    for task in tasks {
        if let Ok((status, id)) = task.await {
            match status {
                "ok" => passed += 1,
                "delete" => {
                    if dry_run {
                        skipped += 1;
                    } else {
                        failed += 1;
                        if let Some(id) = id {
                            failed_ids.push(id);
                        }
                    }
                }
                _ => skipped += 1,
            }
        } else {
            skipped += 1;
        }
    }
    if !failed_ids.is_empty() && !dry_run {
        let db_for_delete = db.clone();
        blocking_db_task(move || delete_company_rows(&db_for_delete, &failed_ids)).await?;
    }
    Ok(ValidationSummary {
        passed,
        failed,
        skipped,
        total,
        removed: if dry_run { 0 } else { failed },
    })
}

pub fn ensure_known_ats(value: &str) -> Result<AtsType> {
    AtsType::parse(value)
        .ok_or_else(|| AppError::InvalidInput(format!("unknown ATS type: {value}")))
}
