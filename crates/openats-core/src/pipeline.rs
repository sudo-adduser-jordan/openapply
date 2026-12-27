use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex as StdMutex, OnceLock};
use std::time::Duration;

use rand::seq::SliceRandom;
use rand::Rng;
use serde::{Deserialize, Serialize};
use tokio::sync::{mpsc, watch, Mutex};
use tokio_util::sync::CancellationToken;

use crate::collectors::browser::BrowserRuntime;
use crate::collectors::registry::get_collector;
use crate::collectors::{CollectorContext, CompanyTarget};
use crate::database::Database;
use crate::error::Result;
use crate::models::{AtsType, Job};
use crate::parquet_io::write_jobs_parquet;
use crate::utils::normalize_job;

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
    #[serde(default)]
    pub paused: bool,
    #[serde(default)]
    pub job_id: Option<u64>,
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

#[derive(Debug, Clone)]
pub struct PauseControl {
    sender: watch::Sender<bool>,
}

impl Default for PauseControl {
    fn default() -> Self {
        let (sender, _) = watch::channel(false);
        Self { sender }
    }
}

impl PauseControl {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn pause(&self) {
        self.sender.send_replace(true);
    }

    pub fn resume(&self) {
        self.sender.send_replace(false);
    }

    pub fn is_paused(&self) -> bool {
        *self.sender.borrow()
    }

    pub async fn wait_if_paused(&self, cancel: &CancellationToken) {
        let mut receiver = self.sender.subscribe();
        loop {
            let paused = *receiver.borrow_and_update();
            if !paused || cancel.is_cancelled() {
                return;
            }
            tokio::select! {
                changed = receiver.changed() => {
                    if changed.is_err() {
                        return;
                    }
                }
                _ = cancel.cancelled() => return,
            }
        }
    }
}

fn recent_parquet_lock() -> &'static StdMutex<()> {
    static LOCK: OnceLock<StdMutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| StdMutex::new(()))
}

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
    browser: &Arc<BrowserRuntime>,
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
    })
    .with_browser(browser.clone());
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
    include_descriptions: bool,
    cancel: CancellationToken,
    pause: PauseControl,
    progress: Option<ProgressCallback>,
) -> Result<PipelineSummary> {
    let start = std::time::Instant::now();
    let items = interleave_by_ats(items, &mut rand::thread_rng());
    let total = items.len();
    let limiters = Arc::new(Mutex::new(HashMap::new()));
    let browser = Arc::new(BrowserRuntime::new());
    let progress_state = Arc::new(StdMutex::new(PipelineProgress {
        total,
        paused: pause.is_paused(),
        ..Default::default()
    }));
    emit_snapshot(&progress, &progress_state);
    let (sender, mut receiver) = mpsc::channel::<Vec<Job>>(100);
    let db_clone = db.clone();
    let writer_state = progress_state.clone();
    let writer_progress = progress.clone();
    let writer_pause = pause.clone();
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
                    {
                        let mut state = lock_progress(&writer_state);
                        state.jobs_persisted = persisted;
                        state.paused = writer_pause.is_paused();
                    }
                    emit_snapshot(&writer_progress, &writer_state);
                }
                Err(error) => {
                    {
                        let mut state = lock_progress(&writer_state);
                        state.error = Some(error.to_string());
                        state.paused = writer_pause.is_paused();
                    }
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
    let report_pause = pause.clone();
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
            state.paused = report_pause.is_paused();
        }
        emit_snapshot(&progress, &progress_state);
    };
    for item in items {
        pause.wait_if_paused(&cancel).await;
        if cancel.is_cancelled() {
            cancelled = true;
            break;
        }
        let result = fetch_company(&item, &limiters, include_descriptions, &browser).await;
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
    drop(sender);
    browser.shutdown().await;
    let persisted = writer.await.unwrap_or(0);
    {
        let _guard = recent_parquet_lock()
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let recent = db.read_recent_jobs().unwrap_or_default();
        let _ = write_jobs_parquet(&parquet_dir.join("jobs_recent.parquet"), &recent);
    }
    {
        let mut state = lock_progress(&progress_state);
        state.processed = processed;
        state.total = total;
        state.jobs_collected = jobs_collected;
        state.jobs_persisted = persisted;
        state.failures = failures;
        state.paused = false;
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

fn interleave_by_ats<R: Rng + ?Sized>(items: Vec<JobToCollect>, rng: &mut R) -> Vec<JobToCollect> {
    let items = deduplicate_items(items);
    let mut groups: Vec<(AtsType, Vec<JobToCollect>)> = Vec::new();
    for item in items {
        if let Some((_, group)) = groups.iter_mut().find(|(ats, _)| *ats == item.ats) {
            group.push(item);
        } else {
            groups.push((item.ats, vec![item]));
        }
    }
    groups.shuffle(rng);
    for (_, group) in &mut groups {
        group.shuffle(rng);
    }
    let mut out = Vec::new();
    loop {
        let mut any = false;
        for (_, group) in &mut groups {
            if let Some(item) = group.pop() {
                out.push(item);
                any = true;
            }
        }
        if !any {
            break;
        }
    }
    out
}

pub fn deduplicate_items(items: Vec<JobToCollect>) -> Vec<JobToCollect> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for item in items {
        if seen.insert((
            item.ats,
            item.slug.clone(),
            item.name.clone(),
            item.url.clone(),
        )) {
            out.push(item);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn company(ats: AtsType, slug: &str) -> JobToCollect {
        JobToCollect {
            ats,
            slug: slug.to_string(),
            name: slug.to_string(),
            url: None,
        }
    }

    #[test]
    fn interleave_rotates_ats_groups_in_a_fixed_random_order() {
        use rand::rngs::StdRng;
        use rand::SeedableRng;

        let items = vec![
            company(AtsType::Greenhouse, "g1"),
            company(AtsType::Greenhouse, "g2"),
            company(AtsType::Greenhouse, "g3"),
            company(AtsType::Lever, "l1"),
            company(AtsType::Lever, "l2"),
            company(AtsType::Lever, "l3"),
            company(AtsType::Ashby, "a1"),
            company(AtsType::Ashby, "a2"),
            company(AtsType::Ashby, "a3"),
        ];
        let ordered = interleave_by_ats(items, &mut StdRng::seed_from_u64(7));
        assert_eq!(ordered.len(), 9);
        let rounds: Vec<Vec<AtsType>> = ordered
            .chunks(3)
            .map(|round| round.iter().map(|item| item.ats).collect())
            .collect();
        let first = &rounds[0];
        for round in &rounds {
            let mut unique = round.clone();
            unique.sort_by_key(|ats| ats.as_str());
            unique.dedup();
            assert_eq!(unique.len(), 3);
            assert_eq!(round, first);
        }
        let mut slugs: Vec<&str> = ordered.iter().map(|item| item.slug.as_str()).collect();
        slugs.sort_unstable();
        assert_eq!(
            slugs,
            vec!["a1", "a2", "a3", "g1", "g2", "g3", "l1", "l2", "l3"]
        );
    }

    #[test]
    fn deduplicate_keeps_companies_sharing_a_slug() {
        let items = vec![
            JobToCollect {
                ats: AtsType::Successfactors,
                slug: "jobs".to_string(),
                name: "Acme".to_string(),
                url: Some("https://jobs.acme.test".to_string()),
            },
            JobToCollect {
                ats: AtsType::Successfactors,
                slug: "jobs".to_string(),
                name: "Globex".to_string(),
                url: Some("https://jobs.globex.test".to_string()),
            },
            JobToCollect {
                ats: AtsType::Successfactors,
                slug: "jobs".to_string(),
                name: "Acme".to_string(),
                url: Some("https://jobs.acme.test".to_string()),
            },
        ];
        let deduplicated = deduplicate_items(items);
        assert_eq!(deduplicated.len(), 2);
        assert!(deduplicated.iter().any(|item| item.name == "Globex"));
        assert!(deduplicated.iter().any(|item| item.name == "Acme"));
    }

    #[tokio::test]
    async fn pause_control_blocks_until_resumed() {
        let pause = PauseControl::new();
        pause.pause();
        let cancel = CancellationToken::new();
        let waiter = {
            let pause = pause.clone();
            let cancel = cancel.clone();
            tokio::spawn(async move {
                pause.wait_if_paused(&cancel).await;
                true
            })
        };
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert!(!waiter.is_finished());
        pause.resume();
        let result = tokio::time::timeout(Duration::from_secs(1), waiter)
            .await
            .unwrap()
            .unwrap();
        assert!(result);
    }

    #[tokio::test]
    async fn pause_control_exits_when_cancelled() {
        let pause = PauseControl::new();
        pause.pause();
        let cancel = CancellationToken::new();
        let waiter = {
            let pause = pause.clone();
            let cancel = cancel.clone();
            tokio::spawn(async move {
                pause.wait_if_paused(&cancel).await;
                true
            })
        };
        tokio::time::sleep(Duration::from_millis(20)).await;
        cancel.cancel();
        let result = tokio::time::timeout(Duration::from_secs(1), waiter)
            .await
            .unwrap()
            .unwrap();
        assert!(result);
    }
}
