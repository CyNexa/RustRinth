//! Networking utilities for streaming downloads and hash verification.

pub mod download;

pub use download::{DownloadSpec, NetError, download_file_verified};
