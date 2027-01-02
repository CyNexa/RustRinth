//! Streaming file downloads with incremental SHA-1/SHA-512 verification.

use std::path::{Path, PathBuf};

use futures_util::StreamExt;
use reqwest::Client;
use sha1::Sha1;
use sha2::{Digest, Sha512};
use thiserror::Error;
use tokio::fs::{self, File};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use uuid::Uuid;

use crate::api::{DOWNLOAD_META_HEADER, DownloadMeta, download_meta_header};

/// Progress update emitted while streaming a download.
#[derive(Debug, Clone)]
pub struct DownloadProgress {
    pub label: String,
    pub downloaded_bytes: u64,
    pub total_bytes: Option<u64>,
}

/// Specification for a verified file download.
#[derive(Debug, Clone)]
pub struct DownloadSpec {
    pub url: String,
    pub fallback_urls: Vec<String>,
    pub dest: PathBuf,
    pub expected_sha1: Option<String>,
    pub expected_sha512: Option<String>,
    pub expected_size: Option<u64>,
    pub label: String,
    pub download_meta: Option<DownloadMeta>,
}

/// Typed errors returned by [`download_file_verified`] and [`hash_file_sha1_sha512`].
#[derive(Debug, Error)]
pub enum NetError {
    #[error("HTTP request failed: {0}")]
    Http(#[from] reqwest::Error),

    #[error("Filesystem error: {0}")]
    Io(#[from] std::io::Error),

    #[error("Download returned HTTP {status} for {url}")]
    UnexpectedStatus {
        status: reqwest::StatusCode,
        url: String,
    },

    #[error("Size mismatch for {label}: expected {expected} bytes, got {actual} bytes")]
    SizeMismatch {
        label: String,
        expected: u64,
        actual: u64,
    },

    #[error("{algorithm} mismatch for {label}: expected {expected}, got {actual}")]
    HashMismatch {
        label: String,
        algorithm: &'static str,
        expected: String,
        actual: String,
    },

    #[error("Invalid header value: {0}")]
    InvalidHeader(String),

    #[error("All download URLs failed for {label}: {last_error}")]
    AllUrlsFailed { label: String, last_error: String },
}

/// Computes lowercase hex `(sha1, sha512)` digests for an existing file.
/// Only computes algorithms that are requested, avoiding unnecessary CPU work.
async fn hash_file_needed(
    path: &Path,
    need_sha1: bool,
    need_sha512: bool,
) -> Result<(String, String), NetError> {
    let mut file = File::open(path).await?;
    let mut sha1 = need_sha1.then(Sha1::new);
    let mut sha512 = need_sha512.then(Sha512::new);
    let mut buf = vec![0u8; 64 * 1024];

    loop {
        let n = file.read(&mut buf).await?;
        if n == 0 {
            break;
        }
        if let Some(h) = &mut sha1 {
            h.update(&buf[..n]);
        }
        if let Some(h) = &mut sha512 {
            h.update(&buf[..n]);
        }
    }

    let s1 = sha1.map(|h| hex::encode(h.finalize())).unwrap_or_default();
    let s512 = sha512.map(|h| hex::encode(h.finalize())).unwrap_or_default();
    Ok((s1, s512))
}

fn verify_hashes(
    label: &str,
    actual_sha1: &str,
    actual_sha512: &str,
    expected_sha1: Option<&str>,
    expected_sha512: Option<&str>,
) -> Result<(), NetError> {
    if let Some(expected) = expected_sha1
        && !actual_sha1.eq_ignore_ascii_case(expected.trim())
    {
        return Err(NetError::HashMismatch {
            label: label.to_string(),
            algorithm: "SHA-1",
            expected: expected.trim().to_ascii_lowercase(),
            actual: actual_sha1.to_string(),
        });
    }

    if let Some(expected) = expected_sha512
        && !actual_sha512.eq_ignore_ascii_case(expected.trim())
    {
        return Err(NetError::HashMismatch {
            label: label.to_string(),
            algorithm: "SHA-512",
            expected: expected.trim().to_ascii_lowercase(),
            actual: actual_sha512.to_string(),
        });
    }

    Ok(())
}

async fn move_part_to_dest(part_path: &Path, dest: &Path) -> Result<(), std::io::Error> {
    match fs::rename(part_path, dest).await {
        Ok(()) => Ok(()),
        Err(rename_err) => {
            // Fall back to copy + remove for cross-device moves on Windows.
            tracing::debug!(
                error = %rename_err,
                from = %part_path.display(),
                to = %dest.display(),
                "Atomic rename failed; falling back to copy + remove"
            );
            if let Err(copy_err) = fs::copy(part_path, dest).await {
                let _ = fs::remove_file(part_path).await;
                return Err(copy_err);
            }
            let _ = fs::remove_file(part_path).await;
            Ok(())
        }
    }
}

async fn download_once<F>(
    client: &Client,
    staging_dir: &Path,
    url: &str,
    spec: &DownloadSpec,
    on_progress: &mut F,
) -> Result<(String, String), NetError>
where
    F: FnMut(DownloadProgress) + Send,
{
    let mut request = client.get(url);
    if let Some(meta) = &spec.download_meta {
        let header_value =
            download_meta_header(meta).map_err(|err| NetError::InvalidHeader(err.to_string()))?;
        request = request.header(DOWNLOAD_META_HEADER, header_value);
    }

    let response = request.send().await?;
    if !response.status().is_success() {
        return Err(NetError::UnexpectedStatus {
            status: response.status(),
            url: url.to_string(),
        });
    }

    let total_bytes = spec.expected_size.or_else(|| response.content_length());
    let part_path = staging_dir.join(format!("{}.part", Uuid::new_v4()));

    let result = async {
        let mut file = File::create(&part_path).await?;
        let mut sha1 = Sha1::new();
        let mut sha512 = Sha512::new();
        let mut downloaded_bytes: u64 = 0;
        let mut stream = response.bytes_stream();

        while let Some(chunk) = stream.next().await {
            let chunk = chunk?;
            file.write_all(&chunk).await?;
            sha1.update(&chunk);
            sha512.update(&chunk);
            downloaded_bytes = downloaded_bytes.saturating_add(chunk.len() as u64);
            on_progress(DownloadProgress {
                label: spec.label.clone(),
                downloaded_bytes,
                total_bytes,
            });
        }

        file.flush().await?;
        drop(file);

        if let Some(expected_size) = spec.expected_size
            && downloaded_bytes != expected_size
        {
            return Err(NetError::SizeMismatch {
                label: spec.label.clone(),
                expected: expected_size,
                actual: downloaded_bytes,
            });
        }

        let actual_sha1 = hex::encode(sha1.finalize());
        let actual_sha512 = hex::encode(sha512.finalize());
        verify_hashes(
            &spec.label,
            &actual_sha1,
            &actual_sha512,
            spec.expected_sha1.as_deref(),
            spec.expected_sha512.as_deref(),
        )?;

        move_part_to_dest(&part_path, &spec.dest).await?;
        Ok((actual_sha1, actual_sha512))
    }
    .await;

    if result.is_err() {
        let _ = fs::remove_file(&part_path).await;
    }

    result
}

/// Downloads a file into `staging_dir`, verifies size/hashes, and moves it atomically to `spec.dest`.
///
/// If `spec.dest` already exists and matches all expected hash/size constraints, returns the
/// existing `(sha1, sha512)` without performing any network request.
///
/// On any error or hash mismatch, the temporary `.part` file is removed and fallback URLs are
/// tried in order. An existing file at `spec.dest` is never overwritten until verification succeeds.
pub async fn download_file_verified<F>(
    client: &Client,
    staging_dir: &Path,
    spec: &DownloadSpec,
    mut on_progress: F,
) -> Result<(String, String), NetError>
where
    F: FnMut(DownloadProgress) + Send,
{
    let has_hash_expectation = spec.expected_sha1.is_some() || spec.expected_sha512.is_some();
    if spec.dest.exists()
        && let Ok(meta) = fs::metadata(&spec.dest).await
    {
        let size_ok = spec
            .expected_size
            .map(|expected| meta.len() == expected)
            .unwrap_or(meta.len() > 0);
        if size_ok && !has_hash_expectation {
            on_progress(DownloadProgress {
                label: spec.label.clone(),
                downloaded_bytes: meta.len(),
                total_bytes: Some(meta.len()),
            });
            return Ok((String::new(), String::new()));
        }
        if size_ok
            && has_hash_expectation
            && let Ok((sha1, sha512)) = hash_file_needed(
                &spec.dest,
                spec.expected_sha1.is_some(),
                spec.expected_sha512.is_some(),
            )
            .await
            && verify_hashes(
                &spec.label,
                &sha1,
                &sha512,
                spec.expected_sha1.as_deref(),
                spec.expected_sha512.as_deref(),
            )
            .is_ok()
        {
            on_progress(DownloadProgress {
                label: spec.label.clone(),
                downloaded_bytes: meta.len(),
                total_bytes: Some(meta.len()),
            });
            return Ok((sha1, sha512));
        }
    }

    fs::create_dir_all(staging_dir).await?;
    if let Some(parent) = spec.dest.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent).await?;
    }

    let mut last_err: Option<NetError> = None;
    for url in std::iter::once(&spec.url).chain(spec.fallback_urls.iter()) {
        match download_once(client, staging_dir, url, spec, &mut on_progress).await {
            Ok(hashes) => return Ok(hashes),
            Err(err) => {
                tracing::warn!(
                    label = %spec.label,
                    url = %url,
                    error = %err,
                    "Download attempt failed"
                );
                last_err = Some(err);
            }
        }
    }

    Err(last_err.unwrap_or_else(|| NetError::AllUrlsFailed {
        label: spec.label.clone(),
        last_error: "no URLs provided".to_string(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    async fn spawn_file_server(
        routes: HashMap<String, (u16, Vec<u8>)>,
    ) -> (String, Arc<AtomicUsize>, tokio::task::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_clone = hits.clone();

        let handle = tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                hits_clone.fetch_add(1, Ordering::SeqCst);
                let mut req_buf = vec![0u8; 4096];
                let n = match socket.read(&mut req_buf).await {
                    Ok(n) if n > 0 => n,
                    _ => continue,
                };
                let req = String::from_utf8_lossy(&req_buf[..n]);
                let path = req
                    .lines()
                    .next()
                    .and_then(|line| line.split_whitespace().nth(1))
                    .unwrap_or("/");
                let (status, body) = routes
                    .get(path)
                    .cloned()
                    .unwrap_or_else(|| (404, b"not found".to_vec()));
                let reason = match status {
                    200 => "OK",
                    500 => "Internal Server Error",
                    _ => "Not Found",
                };
                let header = format!(
                    "HTTP/1.1 {status} {reason}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = socket.write_all(header.as_bytes()).await;
                let _ = socket.write_all(&body).await;
                let _ = socket.shutdown().await;
            }
        });

        (format!("http://{addr}"), hits, handle)
    }

    fn expected_hashes(bytes: &[u8]) -> (String, String) {
        let sha1 = hex::encode(Sha1::digest(bytes));
        let sha512 = hex::encode(Sha512::digest(bytes));
        (sha1, sha512)
    }

    fn count_part_files(dir: &Path) -> usize {
        std::fs::read_dir(dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.path().extension().and_then(|s| s.to_str()) == Some("part"))
            .count()
    }

    #[tokio::test]
    async fn download_succeeds_and_verifies_hashes_then_cache_hits() {
        let payload = b"hello rustrinth verified download";
        let (sha1, sha512) = expected_hashes(payload);

        let mut routes = HashMap::new();
        routes.insert("/file.bin".to_string(), (200, payload.to_vec()));
        let (base_url, hits, handle) = spawn_file_server(routes).await;

        let temp = tempfile::tempdir().unwrap();
        let staging = temp.path().join("staging");
        let dest = temp.path().join("out").join("file.bin");
        let client = Client::new();

        let spec = DownloadSpec {
            url: format!("{base_url}/file.bin"),
            fallback_urls: vec![],
            dest: dest.clone(),
            expected_sha1: Some(sha1.to_ascii_uppercase()),
            expected_sha512: Some(sha512.clone()),
            expected_size: Some(payload.len() as u64),
            label: "file.bin".to_string(),
            download_meta: None,
        };

        let mut progress_events = 0usize;
        let (got_sha1, got_sha512) = download_file_verified(&client, &staging, &spec, |_| {
            progress_events += 1;
        })
        .await
        .expect("download should succeed");

        assert_eq!(got_sha1, sha1);
        assert_eq!(got_sha512, sha512);
        assert!(progress_events >= 1);
        assert_eq!(std::fs::read(&dest).unwrap(), payload);
        assert_eq!(hits.load(Ordering::SeqCst), 1);
        assert_eq!(count_part_files(&staging), 0);

        // Second call should be a cache hit without hitting the server.
        let (cached_sha1, cached_sha512) =
            download_file_verified(&client, &staging, &spec, |_| {})
                .await
                .expect("cache hit should succeed");
        assert_eq!(cached_sha1, sha1);
        assert_eq!(cached_sha512, sha512);
        assert_eq!(hits.load(Ordering::SeqCst), 1);

        handle.abort();
    }

    #[tokio::test]
    async fn sha1_mismatch_deletes_part_and_preserves_existing_dest() {
        let mut routes = HashMap::new();
        routes.insert("/bad.bin".to_string(), (200, b"corrupt bytes".to_vec()));
        let (base_url, _, handle) = spawn_file_server(routes).await;

        let temp = tempfile::tempdir().unwrap();
        let staging = temp.path().join("staging");
        let dest = temp.path().join("existing.bin");
        std::fs::write(&dest, b"good existing").unwrap();
        let client = Client::new();

        let spec = DownloadSpec {
            url: format!("{base_url}/bad.bin"),
            fallback_urls: vec![],
            dest: dest.clone(),
            expected_sha1: Some("0000000000000000000000000000000000000000".to_string()),
            expected_sha512: None,
            expected_size: None,
            label: "bad.bin".to_string(),
            download_meta: None,
        };

        let err = download_file_verified(&client, &staging, &spec, |_| {})
            .await
            .expect_err("SHA-1 mismatch should fail");
        assert!(matches!(err, NetError::HashMismatch { algorithm: "SHA-1", .. }));
        assert_eq!(std::fs::read(&dest).unwrap(), b"good existing");
        assert_eq!(count_part_files(&staging), 0);

        handle.abort();
    }

    #[tokio::test]
    async fn sha512_mismatch_fails_and_cleans_part() {
        let payload = b"some payload";
        let (sha1, _) = expected_hashes(payload);
        let mut routes = HashMap::new();
        routes.insert("/bad512.bin".to_string(), (200, payload.to_vec()));
        let (base_url, _, handle) = spawn_file_server(routes).await;

        let temp = tempfile::tempdir().unwrap();
        let staging = temp.path().join("staging");
        let dest = temp.path().join("bad512.bin");
        let client = Client::new();

        let spec = DownloadSpec {
            url: format!("{base_url}/bad512.bin"),
            fallback_urls: vec![],
            dest: dest.clone(),
            expected_sha1: Some(sha1),
            expected_sha512: Some("ffffffff".to_string()),
            expected_size: None,
            label: "bad512.bin".to_string(),
            download_meta: None,
        };

        let err = download_file_verified(&client, &staging, &spec, |_| {})
            .await
            .expect_err("SHA-512 mismatch should fail");
        assert!(matches!(err, NetError::HashMismatch { algorithm: "SHA-512", .. }));
        assert!(!dest.exists());
        assert_eq!(count_part_files(&staging), 0);

        handle.abort();
    }

    #[tokio::test]
    async fn fallback_url_succeeds_when_primary_fails() {
        let payload = b"served from fallback mirror";
        let (sha1, sha512) = expected_hashes(payload);
        let mut routes = HashMap::new();
        routes.insert("/primary.bin".to_string(), (500, b"boom".to_vec()));
        routes.insert("/mirror.bin".to_string(), (200, payload.to_vec()));
        let (base_url, _, handle) = spawn_file_server(routes).await;

        let temp = tempfile::tempdir().unwrap();
        let staging = temp.path().join("staging");
        let dest = temp.path().join("mirror.bin");
        let client = Client::new();

        let spec = DownloadSpec {
            url: format!("{base_url}/primary.bin"),
            fallback_urls: vec![format!("{base_url}/mirror.bin")],
            dest: dest.clone(),
            expected_sha1: Some(sha1.clone()),
            expected_sha512: Some(sha512.clone()),
            expected_size: Some(payload.len() as u64),
            label: "mirror.bin".to_string(),
            download_meta: None,
        };

        let (got_sha1, got_sha512) = download_file_verified(&client, &staging, &spec, |_| {})
            .await
            .expect("fallback URL should succeed");
        assert_eq!(got_sha1, sha1);
        assert_eq!(got_sha512, sha512);
        assert_eq!(std::fs::read(&dest).unwrap(), payload);
        assert_eq!(count_part_files(&staging), 0);

        handle.abort();
    }

    #[tokio::test]
    async fn unhashed_existing_file_skips_redownload() {
        let payload = b"fabric loader library bytes";
        let mut routes = HashMap::new();
        routes.insert("/lib.jar".to_string(), (200, payload.to_vec()));
        let (base_url, hits, handle) = spawn_file_server(routes).await;

        let temp = tempfile::tempdir().unwrap();
        let staging = temp.path().join("staging");
        let dest = temp.path().join("lib.jar");
        let client = Client::new();

        let spec = DownloadSpec {
            url: format!("{base_url}/lib.jar"),
            fallback_urls: vec![],
            dest: dest.clone(),
            expected_sha1: None,
            expected_sha512: None,
            expected_size: None,
            label: "lib.jar".to_string(),
            download_meta: None,
        };

        download_file_verified(&client, &staging, &spec, |_| {})
            .await
            .expect("first download should succeed");
        assert_eq!(hits.load(Ordering::SeqCst), 1);

        // Second call must skip the network because dest exists and is non-empty.
        download_file_verified(&client, &staging, &spec, |_| {})
            .await
            .expect("second call should hit local cache");
        assert_eq!(hits.load(Ordering::SeqCst), 1);
        assert_eq!(std::fs::read(&dest).unwrap(), payload);

        handle.abort();
    }
}
