use thiserror::Error;

#[derive(Debug, Error)]
pub enum AppError {
    #[error("network request failed: {0}")]
    Http(#[from] reqwest::Error),
    #[error("remote dataset returned HTTP {0}")]
    HttpStatus(reqwest::StatusCode),
    #[error("remote dataset exceeds the {0} byte limit")]
    TooLarge(usize),
    #[error("failed to read parquet data: {0}")]
    Parquet(#[from] parquet::errors::ParquetError),
    #[error("failed to read arrow data: {0}")]
    Arrow(#[from] arrow::error::ArrowError),
    #[error("filesystem error: {0}")]
    Io(#[from] std::io::Error),
    #[error("cache metadata error: {0}")]
    CacheJson(#[from] serde_json::Error),
    #[error("invalid dataset request: {0}")]
    InvalidDataset(String),
}
