use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use futures_util::stream::{self, StreamExt};
use serde::{Deserialize, Serialize};
use tokio::sync::{mpsc, Mutex};
use tokio_util::sync::CancellationToken;

use crate::collectors::registry::get_collector;
use crate::collectors::{CollectorContext, CompanyTarget};
use crate::database::Database;
use crate::error::Result;
use crate::models::{AtsType, Job};
use crate::parquet_io::write_jobs_parquet;
use crate::utils::normalize_job;

pub const CONCURRENCY: usize = 8;
pub const REQUEST_RATE: f64 = 4.0;
pub const BATCH_SIZE: usize = 500;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JobToCollect {
    pub ats: AtsType,
    pub slug: String,
    pub name: String,
    pub url: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PipelineProgress {
    pub processed: usize,
    pub total: usize,
    pub jobs_collected: usize,
    pub jobs_persisted: usize,
    pub failures: usize,
    pub ats: Option<String>,
    pub slug: Option<String>,
    pub error: Option<String>,
    #[serde(default)]
    pub done: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PipelineSummary {
    pub total_companies: usize,
    pub total_jobs: usize,
    pub jobs_persisted: usize,
    pub failures: usize,
    pub cancelled: bool,
    pub duration_ms: u128,
}

pub type ProgressCallback = Arc<dyn Fn(PipelineProgress) + Send + Sync>;

fn lock_progress(
    state: &Arc<StdMutex<PipelineProgress>>,
) -> std::sync::MutexGuard<'_, PipelineProgress> {
    state.lock().unwrap_or_else(|error| error.into_inner())
}

fn emit_snapshot(callback: &Option<ProgressCallback>, state: &Arc<StdMutex<PipelineProgress>>) {
    if let Some(callback) = callback {
        callback(lock_progress(state).clone());
    }
}

struct TokenBucket {
    rate: f64,
    burst: f64,
    tokens: f64,
    last_refill: tokio::time::Instant,
}

impl TokenBucket {
    fn new(rate: f64) -> Self {
        let burst = rate.max(1.0);
        Self {
            rate,
            burst,
            tokens: burst,
            last_refill: tokio::time::Instant::now(),
        }
    }

    async fn acquire(&mut self) {
        let now = tokio::time::Instant::now();
        let elapsed = now.duration_since(self.last_refill).as_secs_f64();
        self.tokens = (self.tokens + elapsed * self.rate).min(self.burst);
        self.last_refill = now;
        if self.tokens >= 1.0 {
            self.tokens -= 1.0;
            return;
        }
        let wait = (1.0 - self.tokens) / self.rate;
        self.tokens = 0.0;
        self.last_refill = now + Duration::from_secs_f64(wait);
        tokio::time::sleep(Duration::from_secs_f64(wait.max(0.0))).await;
    }
}

async fn fetch_company(
    item: &JobToCollect,
    limiters: &Arc<Mutex<HashMap<AtsType, TokenBucket>>>,
    include_descriptions: bool,
) -> Result<Vec<Job>> {
    {
        let mut map = limiters.lock().await;
        let bucket = map
            .entry(item.ats)
            .or_insert_with(|| TokenBucket::new(REQUEST_RATE));
        bucket.acquire().await;
    }
    let collector = get_collector(item.ats).ok_or_else(|| {
        crate::error::AppError::collector(format!("no collector for {}", item.ats))
    })?;
    let mut ctx = CollectorContext::new(CompanyTarget {
        slug: item.slug.clone(),
        name: item.name.clone(),
        url: item.url.clone(),
    });
    ctx.include_descriptions = include_descriptions;
    let mut jobs = collector.fetch(&ctx).await?;
    if include_descriptions {
        collector.enrich_descriptions(&ctx, &mut jobs).await?;
    }
    for job in &mut jobs {
        normalize_job(job);
        job.compact_raw();
    }
    Ok(jobs)
}

pub async fn run_pipeline(
    items: Vec<JobToCollect>,
    db: &Database,
    parquet_dir: &PathBuf,
    concurrent: bool,
    include_descriptions: bool,
    cancel: CancellationToken,
    progress: Option<ProgressCallback>,
) -> Result<PipelineSummary> {
    let start = std::time::Instant::now();
    let total = items.len();
    let limiters = Arc::new(Mutex::new(HashMap::new()));
    let progress_state = Arc::new(StdMutex::new(PipelineProgress {
        total,
        ..Default::default()
    }));
    emit_snapshot(&progress, &progress_state);
    let (sender, mut receiver) = mpsc::channel::<Vec<Job>>(100);
    let db_clone = db.clone();
    let writer_state = progress_state.clone();
    let writer_progress = progress.clone();
    let writer = tokio::spawn(async move {
        let mut persisted = 0usize;
        while let Some(batch) = receiver.recv().await {
            if batch.is_empty() {
                continue;
            }
            let count = batch.len();
            match db_clone.insert_jobs(&batch) {
                Ok(()) => {
                    persisted += count;
                    lock_progress(&writer_state).jobs_persisted = persisted;
                    emit_snapshot(&writer_progress, &writer_state);
                }
                Err(error) => {
                    lock_progress(&writer_state).error = Some(error.to_string());
                    emit_snapshot(&writer_progress, &writer_state);
                }
            }
        }
        persisted
    });

    let mut processed = 0usize;
    let mut jobs_collected = 0usize;
    let mut failures = 0usize;
    let mut cancelled = false;
    let concurrency = if concurrent { CONCURRENCY } else { 1 };
    let report = |processed: usize,
                  jobs_collected: usize,
                  failures: usize,
                  item: &JobToCollect,
                  error: Option<String>| {
        {
            let mut state = lock_progress(&progress_state);
            state.processed = processed;
            state.total = total;
            state.jobs_collected = jobs_collected;
            state.failures = failures;
            state.ats = Some(item.ats.as_str().to_string());
            state.slug = Some(item.slug.clone());
            state.error = error;
        }
        emit_snapshot(&progress, &progress_state);
    };
    if concurrent {
        let mut stream = stream::iter(items.into_iter().map(|item| {
            let limiters = limiters.clone();
            async move {
                let result = fetch_company(&item, &limiters, include_descriptions).await;
                (item, result)
            }
        }))
        .buffer_unordered(concurrency);
        while let Some((item, result)) = stream.next().await {
            if cancel.is_cancelled() {
                cancelled = true;
                break;
            }
            let mut error = None;
            match result {
                Ok(jobs) => {
                    if !jobs.is_empty() {
                        jobs_collected += jobs.len();
                        let _ = sender.send(jobs).await;
                    }
                }
                Err(fetch_error) => {
                    failures += 1;
                    error = Some(fetch_error.to_string());
                }
            }
            processed += 1;
            report(processed, jobs_collected, failures, &item, error);
        }
    } else {
        for item in items {
            if cancel.is_cancelled() {
                cancelled = true;
                break;
            }
            let result = fetch_company(&item, &limiters, include_descriptions).await;
            let mut error = None;
            match result {
                Ok(jobs) => {
                    if !jobs.is_empty() {
                        jobs_collected += jobs.len();
                        let _ = sender.send(jobs).await;
                    }
                }
                Err(fetch_error) => {
                    failures += 1;
                    error = Some(fetch_error.to_string());
                }
            }
            processed += 1;
            report(processed, jobs_collected, failures, &item, error);
        }
    }
    drop(sender);
    let persisted = writer.await.unwrap_or(0);
    let recent = db.read_recent_jobs().unwrap_or_default();
    let _ = write_jobs_parquet(&parquet_dir.join("jobs_recent.parquet"), &recent);
    {
        let mut state = lock_progress(&progress_state);
        state.processed = processed;
        state.total = total;
        state.jobs_collected = jobs_collected;
        state.jobs_persisted = persisted;
        state.failures = failures;
        state.done = true;
    }
    emit_snapshot(&progress, &progress_state);
    Ok(PipelineSummary {
        total_companies: total,
        total_jobs: jobs_collected,
        jobs_persisted: persisted,
        failures,
        cancelled,
        duration_ms: start.elapsed().as_millis(),
    })
}

pub fn deduplicate_items(items: Vec<JobToCollect>) -> Vec<JobToCollect> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for item in items {
        if seen.insert((item.ats, item.slug.clone())) {
            out.push(item);
        }
    }
    out
}
