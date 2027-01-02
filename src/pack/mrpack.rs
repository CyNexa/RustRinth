//! Parsing, validation, and installation of Modrinth `.mrpack` modpacks.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{BufReader, Read};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use futures_util::stream::{self, StreamExt};
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;
use uuid::Uuid;
use zip::ZipArchive;

use crate::api::{DownloadMeta, DownloadReason, Loader};
use crate::db::{Database, Instance, InstanceProject};
use crate::net::{DownloadSpec, download_file_verified};
use crate::paths::{AppPaths, slugify_instance_name};

use super::{PackError, PackProgress};

/// Marker file placed inside an instance directory while a modpack install is in progress.
pub const INCOMPLETE_MARKER_FILE: &str = ".rustrinth-incomplete";

/// Maximum concurrent modpack content downloads (matches Modrinth App).
const MODPACK_DOWNLOAD_CONCURRENCY: usize = 4;

/// Supported `.mrpack` index format version.
pub const MRPACK_FORMAT_VERSION: u32 = 1;

/// Standard subdirectories created for every installed instance.
const INSTANCE_SUBDIRS: &[&str] = &[
    "mods",
    "resourcepacks",
    "shaderpacks",
    "saves",
    "config",
    "logs",
];

/// Parsed `modrinth.index.json` manifest inside a `.mrpack` archive.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MrpackIndex {
    pub format_version: u32,
    pub game: String,
    pub version_id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    #[serde(default)]
    pub files: Vec<MrpackFile>,
    #[serde(default)]
    pub dependencies: HashMap<String, String>,
}

/// Single downloadable file entry inside [`MrpackIndex::files`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MrpackFile {
    pub path: String,
    pub hashes: MrpackHashes,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub env: Option<MrpackEnv>,
    #[serde(default)]
    pub downloads: Vec<String>,
    pub file_size: u64,
}

/// Cryptographic digest map inside [`MrpackFile`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MrpackHashes {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha1: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha512: Option<String>,
}

fn default_env_side() -> String {
    "required".to_string()
}

/// Optional client/server environment compatibility specification.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MrpackEnv {
    #[serde(default = "default_env_side")]
    pub client: String,
    #[serde(default = "default_env_side")]
    pub server: String,
}

/// Strictly validates a ZIP-relative POSIX path against Zip Slip attacks.
///
/// Only non-empty forward-slash-separated normal segments are permitted. Rejects:
/// - empty strings
/// - null bytes (`\0`)
/// - backslashes (`\`)
/// - leading slashes (`/etc/passwd`)
/// - Windows drive prefixes (`C:/...`, `C:\...`) and colons
/// - `.` or `..` segments
/// - duplicate/empty segments (`foo//bar`)
/// - trailing slashes
pub fn validate_safe_rel_path(raw: &str) -> Result<PathBuf, PackError> {
    if raw.is_empty()
        || raw.contains('\0')
        || raw.contains('\\')
        || raw.starts_with('/')
        || raw.ends_with('/')
    {
        return Err(PackError::UnsafePath(raw.to_string()));
    }

    // Reject Windows drive prefixes such as `C:...` on all platforms.
    let bytes = raw.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return Err(PackError::UnsafePath(raw.to_string()));
    }

    let mut result = PathBuf::new();
    for segment in raw.split('/') {
        if segment.is_empty() || segment == "." || segment == ".." || segment.contains(':') {
            return Err(PackError::UnsafePath(raw.to_string()));
        }

        let mut components = Path::new(segment).components();
        match (components.next(), components.next()) {
            (Some(Component::Normal(normal)), None) => {
                result.push(normal);
            }
            _ => {
                return Err(PackError::UnsafePath(raw.to_string()));
            }
        }
    }

    if result.as_os_str().is_empty()
        || result
            .components()
            .any(|c| !matches!(c, Component::Normal(_)))
    {
        return Err(PackError::UnsafePath(raw.to_string()));
    }

    Ok(result)
}

/// Returns `true` if the modpack file should be installed on the client.
///
/// Files without an `env` block default to supported; files with
/// `env.client == "unsupported"` (case-insensitive) are excluded.
pub fn is_client_supported(file: &MrpackFile) -> bool {
    file.env
        .as_ref()
        .map(|env| !env.client.eq_ignore_ascii_case("unsupported"))
        .unwrap_or(true)
}

/// Filters a slice of [`MrpackFile`] entries down to those supported on the client.
pub fn filter_client_files(files: &[MrpackFile]) -> Vec<&MrpackFile> {
    files.iter().filter(|f| is_client_supported(f)).collect()
}

/// Extracts `(mc_version, loader, loader_version)` from `modrinth.index.json` dependencies.
pub fn extract_loader_from_dependencies(
    deps: &HashMap<String, String>,
) -> Result<(String, Loader, Option<String>), PackError> {
    let mc_version = deps
        .get("minecraft")
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .ok_or(PackError::MissingMinecraftVersion)?
        .to_string();

    let candidates = [
        ("fabric-loader", Loader::Fabric),
        ("quilt-loader", Loader::Quilt),
        ("neoforge", Loader::NeoForge),
        ("neo-forge", Loader::NeoForge),
        ("forge", Loader::Forge),
    ];

    let mut matched: Vec<(&str, Loader, String)> = Vec::new();
    for (key, loader) in candidates {
        if let Some(version) = deps.get(key).map(|s| s.trim()).filter(|s| !s.is_empty()) {
            matched.push((key, loader, version.to_string()));
        }
    }

    match matched.len() {
        0 => Ok((mc_version, Loader::Vanilla, None)),
        1 => {
            let (_, loader, version) = matched.remove(0);
            Ok((mc_version, loader, Some(version)))
        }
        _ => {
            let names = matched
                .iter()
                .map(|(k, _, _)| *k)
                .collect::<Vec<_>>()
                .join(", ");
            Err(PackError::ConflictingLoaders(names))
        }
    }
}

/// Attempts to extract `(project_id, version_id)` from a Modrinth CDN download URL.
///
/// Matches `https://cdn.modrinth.com/data/<project_id>/versions/<version_id>/...`.
pub fn parse_modrinth_ids_from_url(raw_url: &str) -> Option<(String, String)> {
    let parsed = url::Url::parse(raw_url).ok()?;
    let host = parsed.host_str()?;
    if !host.eq_ignore_ascii_case("cdn.modrinth.com") {
        return None;
    }
    let mut segments = parsed.path_segments()?;
    if segments.next()? != "data" {
        return None;
    }
    let project_id = segments.next()?.trim();
    if segments.next()? != "versions" {
        return None;
    }
    let version_id = segments.next()?.trim();
    let _file_name = segments.next()?;
    if project_id.is_empty() || version_id.is_empty() {
        return None;
    }
    Some((project_id.to_string(), version_id.to_string()))
}

/// Reads and parses `modrinth.index.json` from a `.mrpack` ZIP archive.
pub fn read_mrpack_index(mrpack_path: &Path) -> Result<MrpackIndex, PackError> {
    let file = File::open(mrpack_path)?;
    let mut archive = ZipArchive::new(BufReader::new(file))?;
    let mut index_entry = match archive.by_name("modrinth.index.json") {
        Ok(entry) => entry,
        Err(zip::result::ZipError::FileNotFound) => return Err(PackError::MissingIndex),
        Err(err) => return Err(err.into()),
    };

    let mut raw = String::new();
    index_entry.read_to_string(&mut raw)?;
    let index: MrpackIndex = serde_json::from_str(&raw)?;
    Ok(index)
}

fn classify_override_entry(entry_name: &str) -> Option<(&'static str, &str)> {
    if let Some(rest) = entry_name.strip_prefix("overrides/") {
        Some(("overrides/", rest))
    } else if let Some(rest) = entry_name.strip_prefix("client-overrides/") {
        Some(("client-overrides/", rest))
    } else {
        None
    }
}

fn is_zip_symlink(entry: &zip::read::ZipFile<'_, BufReader<File>>) -> bool {
    entry
        .unix_mode()
        .is_some_and(|mode| (mode & 0o170000) == 0o120000)
}

fn validate_all_override_entries(mrpack_path: &Path) -> Result<(), PackError> {
    let file = File::open(mrpack_path)?;
    let mut archive = ZipArchive::new(BufReader::new(file))?;
    for i in 0..archive.len() {
        let entry = archive.by_index(i)?;
        let name = entry.name().to_string();
        let Some((_, rest)) = classify_override_entry(&name) else {
            continue;
        };
        if rest.is_empty() {
            continue;
        }
        if is_zip_symlink(&entry) {
            return Err(PackError::UnsafePath(format!("symlink entry: {name}")));
        }
        let check_target = if entry.is_dir() {
            rest.strip_suffix('/').unwrap_or(rest)
        } else {
            rest
        };
        if check_target.is_empty() {
            continue;
        }
        let _ = validate_safe_rel_path(check_target)?;
    }
    Ok(())
}

fn extract_overrides_for_prefix(
    archive: &mut ZipArchive<BufReader<File>>,
    prefix: &str,
    instance_dir: &Path,
) -> Result<(), PackError> {
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i)?;
        let name = entry.name().to_string();
        let Some(rest) = name.strip_prefix(prefix) else {
            continue;
        };
        if rest.is_empty() {
            continue;
        }
        if is_zip_symlink(&entry) {
            return Err(PackError::UnsafePath(format!("symlink entry: {name}")));
        }
        if entry.is_dir() {
            let dir_rel = rest.strip_suffix('/').unwrap_or(rest);
            if dir_rel.is_empty() {
                continue;
            }
            let safe_rel = validate_safe_rel_path(dir_rel)?;
            let dest_dir = instance_dir.join(&safe_rel);
            if !dest_dir.starts_with(instance_dir) {
                return Err(PackError::UnsafePath(name));
            }
            fs::create_dir_all(&dest_dir)?;
            continue;
        }

        let safe_rel = validate_safe_rel_path(rest)?;
        let dest = instance_dir.join(&safe_rel);
        if !dest.starts_with(instance_dir) {
            return Err(PackError::UnsafePath(name));
        }
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut out_file = File::create(&dest)?;
        std::io::copy(&mut entry, &mut out_file)?;
    }
    Ok(())
}

fn allocate_unique_instance_dir(paths: &AppPaths, instance_name: &str) -> PathBuf {
    let base_slug = slugify_instance_name(instance_name);
    let initial = paths.instance_dir(&base_slug);
    if !initial.exists() {
        return initial;
    }
    for suffix in 2..10_000u32 {
        let candidate = paths.instance_dir(&format!("{base_slug}-{suffix}"));
        if !candidate.exists() {
            return candidate;
        }
    }
    paths.instance_dir(&format!("{base_slug}-{}", Uuid::new_v4().simple()))
}

fn infer_project_type(rel_path_posix: &str) -> &'static str {
    let top = rel_path_posix.split('/').next().unwrap_or("");
    match top {
        "mods" => "mod",
        "resourcepacks" => "resourcepack",
        "shaderpacks" => "shader",
        "datapacks" => "datapack",
        _ => "other",
    }
}

fn emit_progress(tx: &mpsc::Sender<PackProgress>, event: PackProgress) {
    let _ = tx.try_send(event);
}

async fn emit_progress_async(tx: &mpsc::Sender<PackProgress>, event: PackProgress) {
    let _ = tx.send(event).await;
}

/// Installs a `.mrpack` modpack into a new instance directory and records it in SQLite.
///
/// Validates all manifest file paths and override ZIP entries up front against Zip Slip
/// before creating the instance directory or writing any files. Places a
/// `.rustrinth-incomplete` marker inside the instance directory until installation completes.
#[allow(clippy::too_many_arguments)]
pub async fn install_mrpack(
    client: &reqwest::Client,
    db: &Database,
    paths: &AppPaths,
    mrpack_path: &Path,
    instance_name_override: Option<String>,
    linked_project_id: Option<String>,
    linked_version_id: Option<String>,
    tx: mpsc::Sender<PackProgress>,
) -> Result<Instance, PackError> {
    let result = install_mrpack_inner(
        client,
        db,
        paths,
        mrpack_path,
        instance_name_override,
        linked_project_id,
        linked_version_id,
        &tx,
    )
    .await;

    if let Err(ref err) = result {
        emit_progress_async(&tx, PackProgress::Failed(err.to_string())).await;
    }

    result
}

#[allow(clippy::too_many_arguments)]
async fn install_mrpack_inner(
    client: &reqwest::Client,
    db: &Database,
    paths: &AppPaths,
    mrpack_path: &Path,
    instance_name_override: Option<String>,
    linked_project_id: Option<String>,
    linked_version_id: Option<String>,
    tx: &mpsc::Sender<PackProgress>,
) -> Result<Instance, PackError> {
    emit_progress_async(tx, PackProgress::Status("Reading modpack manifest...".into())).await;

    let archive_path = mrpack_path.to_path_buf();
    let index = tokio::task::spawn_blocking(move || read_mrpack_index(&archive_path))
        .await
        .map_err(|e| PackError::TaskJoin(e.to_string()))??;

    if index.format_version != MRPACK_FORMAT_VERSION {
        return Err(PackError::UnsupportedFormatVersion(index.format_version));
    }

    let (mc_version, loader, loader_version) =
        extract_loader_from_dependencies(&index.dependencies)?;

    // Validate all client-supported file entries up front.
    let client_files = filter_client_files(&index.files);
    let mut validated_files: Vec<(&MrpackFile, PathBuf)> = Vec::with_capacity(client_files.len());
    for file in client_files {
        let safe_rel = validate_safe_rel_path(&file.path)?;
        if file.downloads.is_empty() {
            return Err(PackError::NoDownloadUrl(file.path.clone()));
        }
        validated_files.push((file, safe_rel));
    }

    // Validate every override entry up front before touching the target filesystem.
    let archive_path_validate = mrpack_path.to_path_buf();
    tokio::task::spawn_blocking(move || validate_all_override_entries(&archive_path_validate))
        .await
        .map_err(|e| PackError::TaskJoin(e.to_string()))??;

    let instance_name = instance_name_override
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| index.name.clone());

    tokio::fs::create_dir_all(&paths.instances_dir).await?;
    tokio::fs::create_dir_all(&paths.staging_dir).await?;

    let instance_dir = allocate_unique_instance_dir(paths, &instance_name);
    tokio::fs::create_dir_all(&instance_dir).await?;

    // Write incomplete marker until the entire install succeeds.
    let marker_path = instance_dir.join(INCOMPLETE_MARKER_FILE);
    tokio::fs::write(&marker_path, b"installing").await?;

    for subdir in INSTANCE_SUBDIRS {
        tokio::fs::create_dir_all(instance_dir.join(subdir)).await?;
    }

    let total_files = validated_files.len();
    let done_counter = Arc::new(AtomicUsize::new(0));
    let instance_id = Uuid::new_v4().to_string();

    if total_files > 0 {
        emit_progress_async(
            tx,
            PackProgress::Status(format!("Downloading {total_files} pack files...")),
        )
        .await;
    }

    let download_tasks: Vec<_> = validated_files
        .into_iter()
        .map(|(file, safe_rel)| {
            let client = client.clone();
            let staging_dir = paths.staging_dir.clone();
            let dest = instance_dir.join(&safe_rel);
            let rel_posix = file.path.clone();
            let file_name = safe_rel
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| file.path.clone());
            let primary_url = file.downloads[0].clone();
            let fallback_urls = file.downloads[1..].to_vec();
            let expected_sha1 = file.hashes.sha1.clone();
            let expected_sha512 = file.hashes.sha512.clone();
            let expected_size = Some(file.file_size);
            let download_meta = Some(DownloadMeta {
                reason: DownloadReason::Modpack,
                game_version: mc_version.clone(),
                loader: loader.as_str().to_string(),
                dependent_on: linked_project_id.clone(),
            });
            let (modrinth_project_id, modrinth_version_id) =
                file.downloads
                    .iter()
                    .find_map(|u| parse_modrinth_ids_from_url(u))
                    .unwrap_or_default();
            let project_type = infer_project_type(&rel_posix).to_string();
            let enabled = !file_name.ends_with(".disabled");
            let done_counter = Arc::clone(&done_counter);
            let tx = tx.clone();
            let instance_id = instance_id.clone();

            async move {
                let spec = DownloadSpec {
                    url: primary_url,
                    fallback_urls,
                    dest,
                    expected_sha1,
                    expected_sha512,
                    expected_size,
                    label: file_name.clone(),
                    download_meta,
                };

                let (actual_sha1, actual_sha512) =
                    download_file_verified(&client, &staging_dir, &spec, |_| {}).await?;

                let done = done_counter.fetch_add(1, Ordering::Relaxed) + 1;
                emit_progress(
                    &tx,
                    PackProgress::FileProgress {
                        done,
                        total: total_files,
                        label: file_name.clone(),
                    },
                );

                Ok::<InstanceProject, PackError>(InstanceProject {
                    id: 0,
                    instance_id,
                    modrinth_project_id,
                    modrinth_version_id,
                    project_type,
                    file_name,
                    enabled,
                    rel_path: Some(rel_posix),
                    sha1: Some(actual_sha1),
                    sha512: Some(actual_sha512),
                    file_size: expected_size.map(|s| s as i64),
                    is_dependency: false,
                    installed_at: None,
                })
            }
        })
        .collect();

    let results: Vec<Result<InstanceProject, PackError>> = stream::iter(download_tasks)
        .buffer_unordered(MODPACK_DOWNLOAD_CONCURRENCY)
        .collect()
        .await;

    let mut installed_projects = Vec::with_capacity(results.len());
    for res in results {
        installed_projects.push(res?);
    }

    // Extract overrides/ first, then client-overrides/ so client overrides win.
    emit_progress_async(tx, PackProgress::Status("Extracting overrides...".into())).await;
    let archive_path_extract = mrpack_path.to_path_buf();
    let instance_dir_extract = instance_dir.clone();
    tokio::task::spawn_blocking(move || -> Result<(), PackError> {
        let file = File::open(&archive_path_extract)?;
        let mut archive = ZipArchive::new(BufReader::new(file))?;
        extract_overrides_for_prefix(&mut archive, "overrides/", &instance_dir_extract)?;
        extract_overrides_for_prefix(&mut archive, "client-overrides/", &instance_dir_extract)?;
        Ok(())
    })
    .await
    .map_err(|e| PackError::TaskJoin(e.to_string()))??;

    // Persist instance and installed projects in SQLite.
    emit_progress_async(tx, PackProgress::Status("Saving instance metadata...".into())).await;
    let instance = Instance {
        id: instance_id,
        name: instance_name.clone(),
        mc_version,
        loader: loader.as_str().to_string(),
        loader_version,
        path: dunce::simplified(&instance_dir)
            .to_string_lossy()
            .into_owned(),
        playtime_seconds: Some(0),
        last_played_at: None,
        created_at: None,
        icon_path: None,
        linked_project_id,
        linked_version_id,
        override_java_path: None,
        override_max_memory_mb: None,
        override_jvm_args: None,
        hook_pre_launch: None,
        hook_wrapper: None,
        hook_post_exit: None,
    };

    db.insert_instance(&instance).await?;
    for project in &installed_projects {
        db.upsert_instance_project(project).await?;
    }

    // Remove the incomplete marker only after everything succeeds.
    if marker_path.exists() {
        tokio::fs::remove_file(&marker_path).await?;
    }

    emit_progress_async(tx, PackProgress::Finished(instance_name)).await;
    Ok(instance)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha1::{Digest as _, Sha1};
    use sha2::Sha512;
    use std::io::Write;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    use zip::write::SimpleFileOptions;
    use zip::{CompressionMethod, ZipWriter};

    fn write_zip(path: &Path, entries: &[(&str, &[u8])]) {
        let file = File::create(path).unwrap();
        let mut writer = ZipWriter::new(file);
        let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        for (name, data) in entries {
            writer.start_file(*name, opts).unwrap();
            writer.write_all(data).unwrap();
        }
        writer.finish().unwrap();
    }

    async fn spawn_local_file_server(
        routes: HashMap<String, Vec<u8>>,
    ) -> (String, tokio::task::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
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
                if let Some(body) = routes.get(path) {
                    let header = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = socket.write_all(header.as_bytes()).await;
                    let _ = socket.write_all(body).await;
                } else {
                    let body = b"not found";
                    let header = format!(
                        "HTTP/1.1 404 Not Found\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = socket.write_all(header.as_bytes()).await;
                    let _ = socket.write_all(body).await;
                }
                let _ = socket.shutdown().await;
            }
        });
        (format!("http://{addr}"), handle)
    }

    #[test]
    fn deserializes_mrpack_index_and_extracts_loaders() {
        let raw = r#"{
            "formatVersion": 1,
            "game": "minecraft",
            "versionId": "1.2.3",
            "name": "Example Pack",
            "summary": "Fast client pack",
            "files": [
                {
                    "path": "mods/sodium.jar",
                    "hashes": { "sha1": "abc123", "sha512": "def456" },
                    "env": { "client": "required", "server": "unsupported" },
                    "downloads": ["https://cdn.modrinth.com/data/AANobbMI/versions/v1/sodium.jar"],
                    "fileSize": 1024
                }
            ],
            "dependencies": {
                "minecraft": "1.21.4",
                "fabric-loader": "0.16.9"
            }
        }"#;

        let index: MrpackIndex = serde_json::from_str(raw).unwrap();
        assert_eq!(index.format_version, 1);
        assert_eq!(index.game, "minecraft");
        assert_eq!(index.version_id, "1.2.3");
        assert_eq!(index.name, "Example Pack");
        assert_eq!(index.summary.as_deref(), Some("Fast client pack"));
        assert_eq!(index.files.len(), 1);
        assert_eq!(index.files[0].file_size, 1024);

        let (mc, loader, lver) = extract_loader_from_dependencies(&index.dependencies).unwrap();
        assert_eq!(mc, "1.21.4");
        assert_eq!(loader, Loader::Fabric);
        assert_eq!(lver.as_deref(), Some("0.16.9"));

        // NeoForge
        let mut deps = HashMap::new();
        deps.insert("minecraft".into(), "1.21.1".into());
        deps.insert("neoforge".into(), "21.1.72".into());
        let (_, loader, lver) = extract_loader_from_dependencies(&deps).unwrap();
        assert_eq!(loader, Loader::NeoForge);
        assert_eq!(lver.as_deref(), Some("21.1.72"));

        // Quilt
        let mut deps = HashMap::new();
        deps.insert("minecraft".into(), "1.20.4".into());
        deps.insert("quilt-loader".into(), "0.26.0".into());
        let (_, loader, lver) = extract_loader_from_dependencies(&deps).unwrap();
        assert_eq!(loader, Loader::Quilt);
        assert_eq!(lver.as_deref(), Some("0.26.0"));

        // Forge
        let mut deps = HashMap::new();
        deps.insert("minecraft".into(), "1.20.1".into());
        deps.insert("forge".into(), "47.3.0".into());
        let (_, loader, lver) = extract_loader_from_dependencies(&deps).unwrap();
        assert_eq!(loader, Loader::Forge);
        assert_eq!(lver.as_deref(), Some("47.3.0"));

        // Vanilla
        let mut deps = HashMap::new();
        deps.insert("minecraft".into(), "1.21.4".into());
        let (_, loader, lver) = extract_loader_from_dependencies(&deps).unwrap();
        assert_eq!(loader, Loader::Vanilla);
        assert_eq!(lver, None);

        // Missing minecraft version
        let deps = HashMap::new();
        assert!(matches!(
            extract_loader_from_dependencies(&deps),
            Err(PackError::MissingMinecraftVersion)
        ));

        // Conflicting loaders
        let mut deps = HashMap::new();
        deps.insert("minecraft".into(), "1.21.4".into());
        deps.insert("fabric-loader".into(), "0.16.9".into());
        deps.insert("forge".into(), "50.0.0".into());
        assert!(matches!(
            extract_loader_from_dependencies(&deps),
            Err(PackError::ConflictingLoaders(_))
        ));
    }

    #[test]
    fn validate_safe_rel_path_enforces_strict_zip_slip_rules() {
        let valid = validate_safe_rel_path("mods/sodium.jar").unwrap();
        assert_eq!(valid, PathBuf::from("mods").join("sodium.jar"));
        assert!(validate_safe_rel_path("config/nested/test.json").is_ok());

        for bad in [
            "../../evil.dll",
            "mods/../../evil.dll",
            "C:\\Windows\\evil.dll",
            "C:/Windows/evil.dll",
            "/etc/passwd",
            "foo\\bar.jar",
            "",
            "mods/./sodium.jar",
            "mods//sodium.jar",
            "mods/",
            "mods/foo\0bar.jar",
            "mods/stream:evil.jar",
        ] {
            assert!(
                matches!(validate_safe_rel_path(bad), Err(PackError::UnsafePath(_))),
                "expected UnsafePath for {bad:?}"
            );
        }
    }

    #[test]
    fn filters_out_client_unsupported_files() {
        let make = |path: &str, env: Option<MrpackEnv>| MrpackFile {
            path: path.to_string(),
            hashes: MrpackHashes {
                sha1: Some("aa".into()),
                sha512: None,
            },
            env,
            downloads: vec!["https://example.com/file.jar".into()],
            file_size: 10,
        };

        let files = vec![
            make("mods/no-env.jar", None),
            make(
                "mods/client-req.jar",
                Some(MrpackEnv {
                    client: "required".into(),
                    server: "unsupported".into(),
                }),
            ),
            make(
                "mods/server-only.jar",
                Some(MrpackEnv {
                    client: "unsupported".into(),
                    server: "required".into(),
                }),
            ),
            make(
                "mods/optional.jar",
                Some(MrpackEnv {
                    client: "optional".into(),
                    server: "optional".into(),
                }),
            ),
        ];

        let kept: Vec<&str> = filter_client_files(&files)
            .into_iter()
            .map(|f| f.path.as_str())
            .collect();
        assert_eq!(
            kept,
            vec!["mods/no-env.jar", "mods/client-req.jar", "mods/optional.jar"]
        );
    }

    #[test]
    fn parses_modrinth_ids_from_cdn_url() {
        assert_eq!(
            parse_modrinth_ids_from_url(
                "https://cdn.modrinth.com/data/AANobbMI/versions/v123456/sodium.jar"
            ),
            Some(("AANobbMI".to_string(), "v123456".to_string()))
        );
        assert_eq!(
            parse_modrinth_ids_from_url("https://example.com/data/foo/versions/bar/mod.jar"),
            None
        );
    }

    #[tokio::test]
    async fn install_mrpack_rejects_zip_slip_override_without_writing_outside() {
        let temp = tempfile::tempdir().unwrap();
        let data_root = temp.path().join("data");
        let paths = AppPaths::from_root(data_root.clone());
        let db = Database::connect_in_memory().await.unwrap();
        let mrpack_path = temp.path().join("malicious.mrpack");
        let escaped_target = temp.path().join("evil.dll");

        let index_json = serde_json::json!({
            "formatVersion": 1,
            "game": "minecraft",
            "versionId": "1.0.0",
            "name": "Evil Pack",
            "files": [],
            "dependencies": { "minecraft": "1.21.4", "fabric-loader": "0.16.9" }
        })
        .to_string();

        write_zip(
            &mrpack_path,
            &[
                ("modrinth.index.json", index_json.as_bytes()),
                ("overrides/../../evil.dll", b"pwned"),
            ],
        );

        let (tx, mut rx) = mpsc::channel(16);
        let client = reqwest::Client::new();
        let err = install_mrpack(&client, &db, &paths, &mrpack_path, None, None, None, tx)
            .await
            .expect_err("zip slip override should be rejected");

        assert!(matches!(err, PackError::UnsafePath(_)));
        assert!(!escaped_target.exists());
        assert!(!paths.instances_dir.exists());
        assert!(db.list_instances().await.unwrap().is_empty());

        let mut saw_failed = false;
        while let Ok(ev) = rx.try_recv() {
            if matches!(ev, PackProgress::Failed(_)) {
                saw_failed = true;
            }
        }
        assert!(saw_failed);
    }

    #[tokio::test]
    async fn install_mrpack_downloads_and_layers_client_overrides() {
        let mod_bytes = b"fake sodium jar payload";
        let sha1 = hex::encode(Sha1::digest(mod_bytes));
        let sha512 = hex::encode(Sha512::digest(mod_bytes));

        let mut routes = HashMap::new();
        routes.insert("/sodium.jar".to_string(), mod_bytes.to_vec());
        let (base_url, server_handle) = spawn_local_file_server(routes).await;

        let temp = tempfile::tempdir().unwrap();
        let paths = AppPaths::from_root(temp.path().join("data"));
        let db = Database::connect_in_memory().await.unwrap();
        let mrpack_path = temp.path().join("good.mrpack");

        let index_json = serde_json::json!({
            "formatVersion": 1,
            "game": "minecraft",
            "versionId": "2.0.0",
            "name": "Good Pack",
            "files": [
                {
                    "path": "mods/sodium.jar",
                    "hashes": { "sha1": sha1, "sha512": sha512 },
                    "env": { "client": "required", "server": "unsupported" },
                    "downloads": [format!("{base_url}/sodium.jar")],
                    "fileSize": mod_bytes.len()
                },
                {
                    "path": "mods/server-only.jar",
                    "hashes": { "sha1": "deadbeef" },
                    "env": { "client": "unsupported", "server": "required" },
                    "downloads": [format!("{base_url}/missing.jar")],
                    "fileSize": 10
                }
            ],
            "dependencies": {
                "minecraft": "1.21.4",
                "fabric-loader": "0.16.9"
            }
        })
        .to_string();

        write_zip(
            &mrpack_path,
            &[
                ("modrinth.index.json", index_json.as_bytes()),
                ("overrides/config/shared.json", br#"{"source":"overrides"}"#),
                ("overrides/config/only-base.txt", b"base"),
                (
                    "client-overrides/config/shared.json",
                    br#"{"source":"client-overrides"}"#,
                ),
            ],
        );

        let (tx, mut rx) = mpsc::channel(32);
        let client = reqwest::Client::new();
        let instance = install_mrpack(
            &client,
            &db,
            &paths,
            &mrpack_path,
            Some("My Fabric Pack".into()),
            Some("proj123".into()),
            Some("ver456".into()),
            tx,
        )
        .await
        .expect("install should succeed");

        let inst_dir = PathBuf::from(&instance.path);
        assert_eq!(instance.name, "My Fabric Pack");
        assert_eq!(instance.mc_version, "1.21.4");
        assert_eq!(instance.loader, "fabric");
        assert_eq!(instance.loader_version.as_deref(), Some("0.16.9"));
        assert!(!inst_dir.join(INCOMPLETE_MARKER_FILE).exists());
        assert_eq!(std::fs::read(inst_dir.join("mods/sodium.jar")).unwrap(), mod_bytes);
        assert!(!inst_dir.join("mods/server-only.jar").exists());
        assert_eq!(
            std::fs::read_to_string(inst_dir.join("config/shared.json")).unwrap(),
            r#"{"source":"client-overrides"}"#
        );
        assert_eq!(
            std::fs::read_to_string(inst_dir.join("config/only-base.txt")).unwrap(),
            "base"
        );

        let projects = db.list_instance_projects(&instance.id).await.unwrap();
        assert_eq!(projects.len(), 1);
        assert_eq!(projects[0].file_name, "sodium.jar");
        assert_eq!(projects[0].rel_path.as_deref(), Some("mods/sodium.jar"));

        let mut saw_finished = false;
        while let Ok(ev) = rx.try_recv() {
            if matches!(ev, PackProgress::Finished(_)) {
                saw_finished = true;
            }
        }
        assert!(saw_finished);

        server_handle.abort();
    }
}
