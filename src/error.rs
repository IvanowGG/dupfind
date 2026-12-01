//! Error types for dupfind.

use std::path::PathBuf;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum DupError {
    #[error("invalid size '{0}' (examples: 100, 10K, 1.5MiB, 2G)")]
    InvalidSize(String),
    #[error("invalid exclude pattern '{pattern}': {source}")]
    InvalidGlob {
        pattern: String,
        #[source]
        source: globset::Error,
    },
    #[error("path does not exist: {0}")]
    MissingPath(PathBuf),
    #[error("{path} changed since it was scanned; skipped")]
    Changed { path: PathBuf },
}
