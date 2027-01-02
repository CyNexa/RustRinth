//! Concurrent game artifact downloader (client JAR, assets, libraries, log4j, natives).


use anyhow::{Context, Result, bail};
use futures_util::stream::{self, StreamExt};
use reqwest::Client;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::api::meta::{AssetIndex, VersionManifest};
use crate::launcher::library::{
    current_os_arch, current_os_name, is_native_library, library_download_url,
    library_native_download, maven_coordinate_to_path, parse_rules,
};
use crate::net::download::{DownloadSpec, download_file_verified};
use crate::paths::AppPaths;

/// Maximum concurrent artifact downloads per launch.
pub const DOWNLOAD_CONCURRENCY: usize = 8;

/// Base URL for Mojang asset object downloads.
const RESOURCES_BASE_URL: &str = "https://resources.download.minecraft.net";

/// Minimum interval between non-terminal download progress callbacks.
const PROGRESS_THROTTLE_INTERVAL: Duration = Duration::from_millis(50);

fn should_emit_progress(last_emit: &Mutex<Instant>, force: bool) -> bool {
    let mut last = match last_emit.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    if force || last.elapsed() >= PROGRESS_THROTTLE_INTERVAL {
        *last = Instant::now();
        true
    } else {
        false
    }
}

/// Progress update emitted by [`download_game_files`].
///
/// Separates byte-level progress (for individual artifacts such as the client JAR
/// and asset index) from file-count progress (for the concurrent asset/library batch).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DownloadUpdate {
    Bytes {
        label: String,
        done: u64,
        total: Option<u64>,
    },
    Files {
        label: String,
        done: usize,
        total: usize,
    },
}

/// Marker files indicating a version's artifacts/natives were already verified.
const VERIFIED_STAMP_FILE: &str = ".verified";
const NATIVES_STAMP_FILE: &str = ".extracted";

fn manifest_fingerprint(manifest: &VersionManifest) -> String {
    let client_sha1 = manifest
        .downloads
        .as_ref()
        .and_then(|d| d.client.as_ref())
        .map(|c| c.sha1.as_str())
        .unwrap_or("");
    let index_sha1 = manifest
        .asset_index
        .as_ref()
        .map(|i| i.sha1.as_str())
        .unwrap_or("");
    let lib_count = manifest.libraries.len();
    format!("v1:{}:{client_sha1}:{index_sha1}:{lib_count}", manifest.id)
}

fn is_file_present_with_size(path: &Path, expected_size: Option<u64>) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    match expected_size {
        Some(expected) if expected > 0 => meta.len() == expected,
        _ => meta.len() > 0,
    }
}

fn is_spec_cached_fast(spec: &DownloadSpec, is_version_verified: bool) -> bool {
    if !is_file_present_with_size(&spec.dest, spec.expected_size) {
        return false;
    }
    let has_hash = spec.expected_sha1.is_some() || spec.expected_sha512.is_some();
    is_version_verified || !has_hash
}

/// Downloads and verifies all files required to launch `manifest`.
///
/// Uses a `.verified` stamp per version so repeat launches skip re-hashing thousands of
/// already-verified assets/libraries and only fetch genuinely missing files.
pub async fn download_game_files<F>(
    client: &Client,
    paths: &AppPaths,
    manifest: &VersionManifest,
    on_progress: F,
) -> Result<()>
where
    F: Fn(DownloadUpdate) + Send + Sync + 'static,
{
    let progress_cb = Arc::new(on_progress);
    let version_dir = paths.versions_dir.join(&manifest.id);
    let natives_dir = paths.natives_dir.join(&manifest.id);
    let indexes_dir = paths.assets_dir.join("indexes");
    let objects_dir = paths.assets_dir.join("objects");
    let verified_stamp = version_dir.join(VERIFIED_STAMP_FILE);
    let natives_stamp = natives_dir.join(NATIVES_STAMP_FILE);

    for dir in [
        &version_dir,
        &natives_dir,
        &indexes_dir,
        &objects_dir,
        &paths.libraries_dir,
        &paths.log_configs_dir,
        &paths.staging_dir,
    ] {
        tokio::fs::create_dir_all(dir)
            .await
            .with_context(|| format!("Failed to create directory: {}", dir.display()))?;
    }

    let expected_fp = manifest_fingerprint(manifest);
    let is_version_verified = tokio::fs::read_to_string(&verified_stamp)
        .await
        .ok()
        .is_some_and(|s| s.trim() == expected_fp);

    // 1. Client JAR.
    if let Some(client_dl) = manifest
        .downloads
        .as_ref()
        .and_then(|d| d.client.as_ref())
    {
        let dest = version_dir.join(format!("{}.jar", manifest.id));
        let expected_size = (client_dl.size > 0).then_some(client_dl.size);
        let skip = is_version_verified && is_file_present_with_size(&dest, expected_size);
        if !skip {
            let spec = DownloadSpec {
                url: client_dl.url.clone(),
                fallback_urls: Vec::new(),
                dest,
                expected_sha1: (!client_dl.sha1.is_empty()).then(|| client_dl.sha1.clone()),
                expected_sha512: None,
                expected_size,
                label: format!("Minecraft {} client JAR", manifest.id),
                download_meta: None,
            };
            let cb = progress_cb.clone();
            let last_emit = Arc::new(Mutex::new(Instant::now()));
            download_file_verified(client, &paths.staging_dir, &spec, move |p| {
                let is_final = p.total_bytes.is_some_and(|t| p.downloaded_bytes >= t);
                if should_emit_progress(&last_emit, is_final) {
                    cb(DownloadUpdate::Bytes {
                        label: p.label,
                        done: p.downloaded_bytes,
                        total: p.total_bytes,
                    });
                }
            })
            .await
            .context("Failed to download Minecraft client JAR")?;
        }
    }

    // 2. Asset index JSON.
    let mut specs: Vec<DownloadSpec> = Vec::new();
    let mut seen_dests: HashSet<PathBuf> = HashSet::new();

    if let Some(index_ref) = &manifest.asset_index {
        let index_path = indexes_dir.join(format!("{}.json", index_ref.id));
        let expected_size = (index_ref.size > 0).then_some(index_ref.size);
        let skip_index =
            is_version_verified && is_file_present_with_size(&index_path, expected_size);
        if !skip_index {
            let spec = DownloadSpec {
                url: index_ref.url.clone(),
                fallback_urls: Vec::new(),
                dest: index_path.clone(),
                expected_sha1: (!index_ref.sha1.is_empty()).then(|| index_ref.sha1.clone()),
                expected_sha512: None,
                expected_size,
                label: format!("Asset index {}", index_ref.id),
                download_meta: None,
            };
            let cb = progress_cb.clone();
            let last_emit = Arc::new(Mutex::new(Instant::now()));
            download_file_verified(client, &paths.staging_dir, &spec, move |p| {
                let is_final = p.total_bytes.is_some_and(|t| p.downloaded_bytes >= t);
                if should_emit_progress(&last_emit, is_final) {
                    cb(DownloadUpdate::Bytes {
                        label: p.label,
                        done: p.downloaded_bytes,
                        total: p.total_bytes,
                    });
                }
            })
            .await
            .context("Failed to download asset index")?;
        }

        // 3. Asset objects.
        let index_bytes = tokio::fs::read(&index_path)
            .await
            .with_context(|| format!("Failed to read asset index: {}", index_path.display()))?;
        let index: AssetIndex =
            serde_json::from_slice(&index_bytes).context("Failed to parse asset index JSON")?;

        for (name, obj) in index.objects {
            if obj.hash.len() < 2 {
                continue;
            }
            let prefix = &obj.hash[..2];
            let dest = objects_dir.join(prefix).join(&obj.hash);
            if !seen_dests.insert(dest.clone()) {
                continue;
            }
            specs.push(DownloadSpec {
                url: format!("{RESOURCES_BASE_URL}/{prefix}/{}", obj.hash),
                fallback_urls: Vec::new(),
                dest,
                expected_sha1: Some(obj.hash),
                expected_sha512: None,
                expected_size: (obj.size > 0).then_some(obj.size),
                label: format!("Asset {name}"),
                download_meta: None,
            });
        }
    }

    // 4. Filtered libraries and native JARs.
    let os_name = current_os_name();
    let os_arch = current_os_arch();
    let features = HashMap::new();
    let mut natives_to_extract: Vec<(PathBuf, Vec<String>)> = Vec::new();

    for lib in &manifest.libraries {
        if let Some(rules) = &lib.rules
            && !parse_rules(rules, os_name, os_arch, &features)
        {
            continue;
        }

        if let Some(native_dl) = library_native_download(lib, os_name, os_arch) {
            let dest = paths.libraries_dir.join(&native_dl.maven_path);
            let exclude = lib
                .extract
                .as_ref()
                .map(|e| e.exclude.clone())
                .unwrap_or_default();
            natives_to_extract.push((dest.clone(), exclude));
            if seen_dests.insert(dest.clone()) {
                specs.push(DownloadSpec {
                    url: native_dl.url,
                    fallback_urls: Vec::new(),
                    dest,
                    expected_sha1: native_dl.sha1,
                    expected_sha512: None,
                    expected_size: native_dl.size,
                    label: format!("Native {}", lib.name),
                    download_meta: None,
                });
            }
        }

        // Skip plain artifact download if it is purely a natives container without an artifact entry.
        let has_artifact = lib
            .downloads
            .as_ref()
            .and_then(|d| d.artifact.as_ref())
            .is_some();
        if is_native_library(lib) && !has_artifact {
            continue;
        }

        if let Some(url) = library_download_url(lib) {
            let artifact = lib.downloads.as_ref().and_then(|d| d.artifact.as_ref());
            let rel_path = artifact
                .and_then(|a| a.path.as_deref())
                .filter(|p| !p.is_empty())
                .map(ToOwned::to_owned)
                .map(Ok)
                .unwrap_or_else(|| maven_coordinate_to_path(&lib.name))?;
            let dest = paths.libraries_dir.join(rel_path);
            if seen_dests.insert(dest.clone()) {
                specs.push(DownloadSpec {
                    url,
                    fallback_urls: Vec::new(),
                    dest,
                    expected_sha1: artifact
                        .and_then(|a| a.sha1.clone())
                        .filter(|s| !s.is_empty()),
                    expected_sha512: None,
                    expected_size: artifact.and_then(|a| a.size).filter(|s| *s > 0),
                    label: format!("Library {}", lib.name),
                    download_meta: None,
                });
            }
        }
    }

    // 5. Log4j config.
    if let Some(logging_file) = manifest
        .logging
        .as_ref()
        .and_then(|l| l.client.as_ref())
    {
        let (id, url, sha1, size) = if let Some(entry) = &logging_file.file {
            (
                Some(entry.id.as_str()),
                Some(entry.url.as_str()),
                (!entry.sha1.is_empty()).then_some(entry.sha1.as_str()),
                (entry.size > 0).then_some(entry.size),
            )
        } else {
            (
                logging_file.id.as_deref(),
                logging_file.url.as_deref(),
                logging_file.sha1.as_deref().filter(|s| !s.is_empty()),
                logging_file.size.filter(|s| *s > 0),
            )
        };

        if let (Some(id), Some(url)) = (id, url)
            && !id.is_empty()
            && !url.is_empty()
        {
            let dest = paths.log_configs_dir.join(id);
            if seen_dests.insert(dest.clone()) {
                specs.push(DownloadSpec {
                    url: url.to_string(),
                    fallback_urls: Vec::new(),
                    dest,
                    expected_sha1: sha1.map(ToOwned::to_owned),
                    expected_sha512: None,
                    expected_size: size,
                    label: format!("Log config {id}"),
                    download_meta: None,
                });
            }
        }
    }

    // Pre-filter specs so already-installed files are skipped instantly without re-hashing.
    let native_paths: HashSet<PathBuf> =
        natives_to_extract.iter().map(|(p, _)| p.clone()).collect();
    let missing_specs: Vec<DownloadSpec> = specs
        .into_iter()
        .filter(|spec| !is_spec_cached_fast(spec, is_version_verified))
        .collect();
    let downloaded_any_native = missing_specs
        .iter()
        .any(|spec| native_paths.contains(&spec.dest));

    let total_files = missing_specs.len();
    if total_files > 0 {
        let completed = Arc::new(AtomicUsize::new(0));
        let last_file_emit = Arc::new(Mutex::new(Instant::now()));
        let staging = paths.staging_dir.clone();

        progress_cb(DownloadUpdate::Files {
            label: format!("Downloading game files (0/{total_files})"),
            done: 0,
            total: total_files,
        });

        let results: Vec<Result<()>> = stream::iter(missing_specs)
            .map(|spec| {
                let client = client.clone();
                let staging = staging.clone();
                let cb = progress_cb.clone();
                let completed = completed.clone();
                let last_file_emit = last_file_emit.clone();
                async move {
                    download_file_verified(&client, &staging, &spec, |_| {})
                        .await
                        .with_context(|| format!("Failed to download {}", spec.label))?;
                    let done = completed.fetch_add(1, Ordering::Relaxed) + 1;
                    let force = done == 1 || done == total_files;
                    if should_emit_progress(&last_file_emit, force) {
                        cb(DownloadUpdate::Files {
                            label: format!("Downloading game files ({done}/{total_files})"),
                            done,
                            total: total_files,
                        });
                    }
                    Ok(())
                }
            })
            .buffer_unordered(DOWNLOAD_CONCURRENCY)
            .collect()
            .await;

        for res in results {
            res?;
        }
    }

    // 6. Extract native JARs into meta/natives/<id>/ only when needed.
    if !natives_to_extract.is_empty() && (downloaded_any_native || !natives_stamp.is_file()) {
        progress_cb(DownloadUpdate::Bytes {
            label: "Extracting native libraries".to_string(),
            done: 0,
            total: None,
        });
        let dest = natives_dir.clone();
        tokio::task::spawn_blocking(move || {
            for (jar_path, exclude) in natives_to_extract {
                if jar_path.is_file() {
                    extract_native_jar(&jar_path, &dest, &exclude)?;
                }
            }
            Ok::<(), anyhow::Error>(())
        })
        .await
        .context("Native extraction task panicked")??;
        let _ = tokio::fs::write(&natives_stamp, expected_fp.as_bytes()).await;
    }

    if !is_version_verified || total_files > 0 {
        let _ = tokio::fs::write(&verified_stamp, expected_fp.as_bytes()).await;
    }

    Ok(())
}

/// Extracts a native library JAR into `dest_dir`, skipping entries matching `exclude`
/// and enforcing Zip Slip path safety.
pub fn extract_native_jar(jar_path: &Path, dest_dir: &Path, exclude: &[String]) -> Result<()> {
    std::fs::create_dir_all(dest_dir)
        .with_context(|| format!("Failed to create natives dir: {}", dest_dir.display()))?;
    let file = std::fs::File::open(jar_path)
        .with_context(|| format!("Failed to open native JAR: {}", jar_path.display()))?;
    let mut archive = zip::ZipArchive::new(file)
        .with_context(|| format!("Invalid native JAR archive: {}", jar_path.display()))?;

    for idx in 0..archive.len() {
        let mut entry = archive
            .by_index(idx)
            .with_context(|| format!("Failed to read entry {idx} in {}", jar_path.display()))?;
        let Some(rel_path) = entry.enclosed_name() else {
            bail!(
                "Native JAR {} contains unsafe path entry: {}",
                jar_path.display(),
                entry.name()
            );
        };

        let rel_str = rel_path.to_string_lossy().replace('\\', "/");
        if exclude
            .iter()
            .any(|prefix| rel_str.starts_with(prefix.trim_end_matches('/')))
        {
            continue;
        }

        let target = dest_dir.join(&rel_path);
        if entry.is_dir() {
            std::fs::create_dir_all(&target)?;
            continue;
        }
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut out_file = std::fs::File::create(&target)?;
        std::io::copy(&mut entry, &mut out_file)?;
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn extract_native_jar_respects_exclude_and_blocks_zip_slip() {
        let temp = tempfile::tempdir().unwrap();
        let jar_path = temp.path().join("natives.jar");
        let dest = temp.path().join("out");

        {
            let file = std::fs::File::create(&jar_path).unwrap();
            let mut zip = zip::ZipWriter::new(file);
            let opts = zip::write::SimpleFileOptions::default();
            zip.start_file("META-INF/MANIFEST.MF", opts).unwrap();
            zip.write_all(b"Manifest-Version: 1.0\n").unwrap();
            zip.start_file("lwjgl.dll", opts).unwrap();
            zip.write_all(b"dll-bytes").unwrap();
            zip.finish().unwrap();
        }

        extract_native_jar(&jar_path, &dest, &["META-INF/".to_string()]).unwrap();
        assert!(dest.join("lwjgl.dll").is_file());
        assert!(!dest.join("META-INF/MANIFEST.MF").exists());

        // Zip Slip archive must be rejected.
        let evil_jar = temp.path().join("evil.jar");
        {
            let file = std::fs::File::create(&evil_jar).unwrap();
            let mut zip = zip::ZipWriter::new(file);
            let opts = zip::write::SimpleFileOptions::default();
            zip.start_file("../escape.dll", opts).unwrap();
            zip.write_all(b"evil").unwrap();
            zip.finish().unwrap();
        }
        assert!(extract_native_jar(&evil_jar, &dest, &[]).is_err());
        assert!(!temp.path().join("escape.dll").exists());
    }

    #[test]
    fn should_emit_progress_throttles_and_respects_force() {
        let last = Mutex::new(Instant::now());
        // Within throttle window, non-forced updates are suppressed.
        assert!(!should_emit_progress(&last, false));
        // Forced updates always emit even within the window.
        assert!(should_emit_progress(&last, true));
        assert!(!should_emit_progress(&last, false));
        // After the throttle interval elapses, non-forced updates emit again.
        std::thread::sleep(PROGRESS_THROTTLE_INTERVAL + Duration::from_millis(10));
        assert!(should_emit_progress(&last, false));
        assert!(!should_emit_progress(&last, false));
    }

    #[test]
    fn is_spec_cached_fast_respects_size_and_verified_flag() {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("asset.bin");
        std::fs::write(&file, b"12345").unwrap();

        let hashed_spec = DownloadSpec {
            url: String::new(),
            fallback_urls: vec![],
            dest: file.clone(),
            expected_sha1: Some("abc".to_string()),
            expected_sha512: None,
            expected_size: Some(5),
            label: "asset".to_string(),
            download_meta: None,
        };
        assert!(!is_spec_cached_fast(&hashed_spec, false));
        assert!(is_spec_cached_fast(&hashed_spec, true));

        let wrong_size = DownloadSpec {
            expected_size: Some(99),
            ..hashed_spec.clone()
        };
        assert!(!is_spec_cached_fast(&wrong_size, true));

        let unhashed_spec = DownloadSpec {
            expected_sha1: None,
            expected_size: None,
            ..hashed_spec
        };
        assert!(is_spec_cached_fast(&unhashed_spec, false));
    }
}
