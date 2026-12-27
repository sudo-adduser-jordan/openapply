pub mod amazon;
pub mod apple;
pub mod arbetsformedlingen;
pub mod ashby;
pub mod avature;
pub mod bamboohr;
pub mod breezy;
pub mod browser;
pub mod builtin;
pub mod bundesagentur;
pub mod comeet;
pub mod cornerstone;
pub mod eightfold;
pub mod eures;
pub mod gem;
pub mod getonbrd;
pub mod google;
pub mod greenhouse;
pub mod helpers;
pub mod hiringthing;
pub mod homerun;
pub mod icims;
pub mod infojobs_es;
pub mod jazzhr;
pub mod jobs_cz;
pub mod jobsch;
pub mod jobscore;
pub mod join_com;
pub mod lever;
pub mod manfred;
pub mod mercor;
pub mod meta;
pub mod oracle;
pub mod paylocity;
pub mod personio;
pub mod phenom;
pub mod pinpoint;
pub mod programathor;
pub mod recruitee;
pub mod recruiterbox;
pub mod recruiterflow;
pub mod registry;
pub mod remoteok;
pub mod rippling;
pub mod smartrecruiters;
pub mod stub;
pub mod successfactors;
pub mod taleo;
pub mod teamtailor;
pub mod tesla;
pub mod thehub;
pub mod tiktok;
pub mod uber;
pub mod usajobs;
pub mod wanted;
pub mod welcometothejungle;
pub mod wellfound;
pub mod weworkremotely;
pub mod workable;
pub mod workday;
pub mod ycombinator;

use std::sync::Arc;

use async_trait::async_trait;

use crate::error::{AppError, Result};
use crate::http::HttpClient;
use crate::models::{AtsType, Job};

#[derive(Debug, Clone)]
pub struct CompanyTarget {
    pub slug: String,
    pub name: String,
    pub url: Option<String>,
}

#[derive(Clone)]
pub struct CollectorContext {
    pub client: HttpClient,
    pub company: CompanyTarget,
    pub include_descriptions: bool,
    pub timeout: std::time::Duration,
    pub browser: Arc<browser::BrowserRuntime>,
}

impl CollectorContext {
    pub fn new(company: CompanyTarget) -> Self {
        Self {
            client: HttpClient::default(),
            company,
            include_descriptions: true,
            timeout: std::time::Duration::from_secs(30),
            browser: Arc::new(browser::BrowserRuntime::new()),
        }
    }

    pub fn with_browser(mut self, browser: Arc<browser::BrowserRuntime>) -> Self {
        self.browser = browser;
        self
    }
}

#[async_trait]
pub trait Collector: Send + Sync {
    fn ats(&self) -> AtsType;

    async fn fetch(&self, ctx: &CollectorContext) -> Result<Vec<Job>>;

    async fn enrich_descriptions(&self, ctx: &CollectorContext, jobs: &mut Vec<Job>) -> Result<()> {
        for job in jobs.iter_mut() {
            if job.description.is_some() {
                continue;
            }
            if let Some(description) = self.get_description(ctx, job).await? {
                job.description = Some(description.chars().take(25_000).collect());
            }
        }
        Ok(())
    }

    async fn get_description(&self, _ctx: &CollectorContext, job: &Job) -> Result<Option<String>> {
        Ok(job.description.clone())
    }
}

pub fn ensure_url(url: impl Into<String>) -> Result<String> {
    let url = url.into();
    if url.trim().is_empty() {
        return Err(AppError::InvalidUrl("empty url".to_string()));
    }
    Ok(url)
}
