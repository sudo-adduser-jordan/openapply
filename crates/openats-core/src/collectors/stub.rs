use async_trait::async_trait;

use crate::collectors::{Collector, CollectorContext};
use crate::error::Result;
use crate::models::{AtsType, Job};

#[derive(Debug, Clone, Copy)]
pub struct UnsupportedCollector(pub AtsType);

#[async_trait]
impl Collector for UnsupportedCollector {
    fn ats(&self) -> AtsType {
        self.0
    }

    async fn fetch(&self, _ctx: &CollectorContext) -> Result<Vec<Job>> {
        Err(crate::error::AppError::Collector(format!(
            "collector for {} is not available",
            self.0
        )))
    }
}
