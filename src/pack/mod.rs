//! Modpack (`.mrpack`) parsing and installation.

pub mod mrpack;

use thiserror::Error;

pub use mrpack::install_mrpack;

/// Progress events emitted while installing a `.mrpack` archive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PackProgress {
    Status(String),
    FileProgress {
        done: usize,
        total: usize,
        label: String,
    },
    Finished(String),
    Failed(String),
}

/// Typed errors returned by modpack parsing and installation.
#[derive(Debug, Error)]
pub enum PackError {
    #[error("Filesystem error: {0}")]
    Io(#[from] std::io::Error),

    #[error("ZIP archive error: {0}")]
    Zip(#[from] zip::result::ZipError),

    #[error("JSON serialization/deserialization error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("Network/download error: {0}")]
    Net(#[from] crate::net::NetError),

    #[error("Database error: {0}")]
    Database(#[from] anyhow::Error),

    #[error("Missing modrinth.index.json in .mrpack archive")]
    MissingIndex,

    #[error("Unsupported modpack formatVersion: {0} (expected 1)")]
    UnsupportedFormatVersion(u32),

    #[error("Unsafe relative path rejected: {0}")]
    UnsafePath(String),

    #[error("Modpack dependencies missing required 'minecraft' version")]
    MissingMinecraftVersion,

    #[error("Multiple conflicting mod loaders specified in dependencies: {0}")]
    ConflictingLoaders(String),

    #[error("Modpack file entry has no download URL: {0}")]
    NoDownloadUrl(String),

    #[error("Background task failed: {0}")]
    TaskJoin(String),
}
