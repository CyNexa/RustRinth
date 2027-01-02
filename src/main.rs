#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! RustRinth — native Rust Minecraft launcher and Modrinth mod manager.
//!
//! Startup flow:
//! 1. Resolve application data paths via [`AppPaths::resolve`] and ensure directories exist.
//! 2. Build a lean shared **2-worker** Tokio runtime, open SQLite, run migrations,
//!    prune expired cache, and load settings.
//! 3. Initialize structured tracing logs and perform best-effort cleanup of stale `.part`
//!    files older than 1 hour in the staging directory.
//! 4. Initialize Modrinth and Launcher-Meta HTTP clients and launch the `eframe` / `egui`
//!    OpenGL (`glow`) desktop UI while keeping the Tokio runtime alive for async tasks.

mod api;
mod auth;
mod db;
mod launcher;
mod net;
mod pack;
mod paths;
mod ui;

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use anyhow::{Context, Result};
use tracing_subscriber::EnvFilter;
use tracing_subscriber::fmt::MakeWriter;

use crate::api::ModrinthClient;
use crate::api::meta::MetaClient;
use crate::db::Database;
use crate::paths::AppPaths;

/// Maximum log file size on startup before truncating `rustrinth.log` (5 MiB).
const MAX_LOG_FILE_BYTES: u64 = 5 * 1024 * 1024;

/// Maximum age of leftover `.part` staging files before best-effort startup cleanup.
const STALE_PART_MAX_AGE: Duration = Duration::from_secs(60 * 60);

/// Best-effort startup cleanup removing `.part` files older than `max_age` from `staging_dir`.
fn cleanup_stale_part_files(staging_dir: &Path, max_age: Duration) {
    let Ok(entries) = std::fs::read_dir(staging_dir) else {
        return;
    };
    let now = SystemTime::now();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("part") {
            continue;
        }
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        if !metadata.is_file() {
            continue;
        }
        let Ok(modified) = metadata.modified() else {
            continue;
        };
        let Ok(age) = now.duration_since(modified) else {
            continue;
        };
        if age >= max_age && std::fs::remove_file(&path).is_ok() {
            tracing::debug!(path = %path.display(), "Removed stale staging .part file");
        }
    }
}

#[derive(Clone)]
struct SharedLogFile(Arc<Mutex<File>>);

impl SharedLogFile {
    fn open(path: &Path) -> std::io::Result<Self> {
        let should_truncate = std::fs::metadata(path)
            .map(|meta| meta.len() > MAX_LOG_FILE_BYTES)
            .unwrap_or(false);
        let file = OpenOptions::new()
            .create(true)
            .write(true)
            .append(!should_truncate)
            .truncate(should_truncate)
            .open(path)?;
        Ok(Self(Arc::new(Mutex::new(file))))
    }
}

struct LockedFileWriter<'a>(&'a Mutex<File>);

impl Write for LockedFileWriter<'_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let mut guard = self
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.write(buf)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        let mut guard = self
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.flush()
    }
}

impl<'a> MakeWriter<'a> for SharedLogFile {
    type Writer = LockedFileWriter<'a>;

    fn make_writer(&'a self) -> Self::Writer {
        LockedFileWriter(&self.0)
    }
}

fn init_logging(log_path: &Path) {
    let env_filter =
        EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("rustrinth=info,warn"));

    match SharedLogFile::open(log_path) {
        Ok(log_file) => {
            let _ = tracing_subscriber::fmt()
                .with_env_filter(env_filter)
                .with_target(false)
                .with_ansi(false)
                .with_writer(log_file)
                .try_init();
        }
        Err(err) => {
            let _ = tracing_subscriber::fmt()
                .with_env_filter(env_filter)
                .with_target(false)
                .try_init();
            tracing::warn!(
                path = %log_path.display(),
                error = %err,
                "Failed to open launcher log file; falling back to stderr"
            );
        }
    }

    tracing::info!(
        renderer = "eframe-glow",
        log_path = %log_path.display(),
        "Starting RustRinth"
    );
}

fn main() -> Result<()> {
    let paths = AppPaths::resolve().context("Could not resolve application paths")?;
    paths
        .ensure_dirs()
        .context("Failed to create application data directories")?;

    // Initialize structured logging early so startup work is captured.
    let log_path = paths.launcher_logs_dir.join("rustrinth.log");
    init_logging(&log_path);
    // A second launcher would have independent in-memory operation locks.
    let session = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(paths.data_dir.join("launcher.lock"))?;
    if let Err(err) = session.try_lock() {
        rfd::MessageDialog::new()
            .set_title("RustRinth")
            .set_description(format!(
                "Could not lock launcher data. Check whether RustRinth is already open.\n{err}"
            ))
            .show();
        return Ok(());
    }

    // Non-fatal best-effort cleanup of stale staging `.part` files (> 1 hour old).
    cleanup_stale_part_files(&paths.staging_dir, STALE_PART_MAX_AGE);

    // Build one lean shared 2-worker Tokio runtime for DB, API, downloads, and launching.
    // Kept alive in `main()` until the `eframe` window exits.
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .context("Failed to create Tokio runtime")?;

    let (db, settings, sessions) = runtime.block_on(async {
        let db = Database::connect(&paths.db_path).await?;
        #[cfg(not(any(windows, target_os = "linux")))]
        db.clear_stale_processes().await?;
        #[cfg(not(any(windows, target_os = "linux")))]
        let sessions = Vec::new();
        #[cfg(any(windows, target_os = "linux"))]
        let sessions = {
            let mut live = Vec::new();
            for record in db.list_processes().await? {
                let pid = u32::try_from(record.pid)?;
                match launcher::process::identity(pid) {
                    Ok(Some(time)) if time == record.start_time => live.push(record),
                    Ok(_) => db.remove_process(record.pid).await?,
                    // Keep the lock if the OS temporarily denies the query.
                    Err(_) => live.push(record),
                }
            }
            live
        };
        let _ = db.prune_expired_cache(chrono::Utc::now().timestamp()).await;
        let settings = db.get_settings().await?;
        Ok::<_, anyhow::Error>((db, settings, sessions))
    })?;

    let api = ModrinthClient::new().context("Failed to initialize Modrinth HTTP client")?;
    let meta = MetaClient::new().context("Failed to initialize launcher-meta HTTP client")?;

    ui::run(
        runtime.handle().clone(),
        db,
        paths,
        api,
        meta,
        settings,
        sessions,
    )
    .map_err(|err| anyhow::anyhow!("UI error: {err}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_log_file_appends_small_and_truncates_oversized() {
        let temp = tempfile::tempdir().unwrap();
        let log_path = temp.path().join("rustrinth.log");

        std::fs::write(&log_path, b"first\n").unwrap();
        {
            let writer_factory = SharedLogFile::open(&log_path).unwrap();
            let mut w = writer_factory.make_writer();
            w.write_all(b"second\n").unwrap();
            w.flush().unwrap();
        }
        assert_eq!(
            std::fs::read_to_string(&log_path).unwrap(),
            "first\nsecond\n"
        );

        // Oversized (> 5 MiB) log file must truncate on open.
        let file = File::create(&log_path).unwrap();
        file.set_len(MAX_LOG_FILE_BYTES + 1).unwrap();
        drop(file);

        {
            let writer_factory = SharedLogFile::open(&log_path).unwrap();
            let mut w = writer_factory.make_writer();
            w.write_all(b"fresh\n").unwrap();
            w.flush().unwrap();
        }
        assert_eq!(std::fs::read_to_string(&log_path).unwrap(), "fresh\n");
    }
}
