//! Minecraft launcher subsystem: Java discovery, artifact downloading, Forge/NeoForge
//! processors, CLI argument construction, process spawning, and crash report detection.

pub mod args;
pub mod download;
pub mod jre;
pub mod library;
pub mod processors;
pub mod profile;

use anyhow::{Context, Result, bail};
use chrono::Utc;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant, SystemTime};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use tokio::sync::mpsc;

use crate::api::ModrinthClient;
use crate::api::meta::MetaClient;
use crate::api::models::Loader;
use crate::auth::{AuthSession, redact_command_args};
use crate::db::{Database, Instance, JavaVersionRecord, ProcessRecord};
use crate::launcher::args::{
    GameArgsParams, JvmArgsParams, build_classpath, build_game_args, build_jvm_args,
    filter_user_jvm_args, redact_launch_args, split_shell_args,
};
use crate::launcher::download::{DownloadUpdate, download_game_files};
use crate::launcher::jre::{
    JavaInstallation, detect_java_installations, install_azul_zulu, probe_java_executable,
    required_java_major,
};
use crate::launcher::library::{current_os_arch, current_os_name};
use crate::launcher::processors::run_processors;
use crate::launcher::profile::{ResolvedVersion, merge_partial_version};
use crate::paths::AppPaths;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
#[cfg(windows)]
pub mod process;
#[cfg(target_os = "linux")]
#[path = "linux_process.rs"]
pub mod process;

/// Lifecycle events emitted by [`prepare_and_launch_instance`].
#[derive(Debug, Clone)]
pub enum LaunchEvent {
    Status(String),
    Progress {
        label: String,
        done: u64,
        total: Option<u64>,
    },
    FileProgress {
        label: String,
        done: usize,
        total: usize,
    },
    LogLine(String),
    Started {
        pid: u32,
        start_time: i64,
    },
    Exited {
        code: Option<i32>,
        playtime_secs: i64,
        crash_report: Option<PathBuf>,
    },
    Failed(String),
}

async fn emit(tx: &mpsc::Sender<LaunchEvent>, event: LaunchEvent) {
    let _ = tx.send(event).await;
}

/// Finds the newest crash report (`crash-reports/*.txt`) created or modified at or after `started_at`.
pub fn find_latest_crash_report(game_dir: &Path, started_at: SystemTime) -> Option<PathBuf> {
    let crash_dir = game_dir.join("crash-reports");
    let entries = std::fs::read_dir(crash_dir).ok()?;
    let threshold = started_at
        .checked_sub(Duration::from_secs(1))
        .unwrap_or(started_at);

    let mut newest: Option<(SystemTime, PathBuf)> = None;
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let is_txt = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("txt"));
        if !is_txt {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        let Ok(modified) = meta.modified() else {
            continue;
        };
        if modified < threshold {
            continue;
        }
        if newest.as_ref().is_none_or(|(best, _)| modified > *best) {
            newest = Some((modified, path));
        }
    }

    newest.map(|(_, path)| path)
}

async fn run_hook(
    hook_cmd: &str,
    game_dir: &Path,
    label: &str,
    event_tx: &mpsc::Sender<LaunchEvent>,
) -> Result<()> {
    let trimmed = hook_cmd.trim();
    if trimmed.is_empty() {
        return Ok(());
    }
    emit(
        event_tx,
        LaunchEvent::Status(format!("Running {label} hook...")),
    )
    .await;

    let mut cmd = if cfg!(target_os = "windows") {
        let mut c = Command::new("cmd.exe");
        c.args(["/C", trimmed]);
        c
    } else {
        let mut c = Command::new("sh");
        c.args(["-c", trimmed]);
        c
    };

    cmd.current_dir(game_dir)
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    #[cfg(windows)]
    {
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let status = cmd
        .status()
        .await
        .with_context(|| format!("Failed to execute {label} hook: '{trimmed}'"))?;
    if !status.success() {
        bail!("{label} hook exited with status {status}");
    }
    Ok(())
}

async fn select_java_runtime(
    db: &Database,
    paths: &AppPaths,
    http: &reqwest::Client,
    instance: &Instance,
    required_major: u32,
    event_tx: &mpsc::Sender<LaunchEvent>,
) -> Result<JavaInstallation> {
    // 1. Per-instance override.
    if let Some(override_path) = instance
        .override_java_path
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let path = PathBuf::from(override_path);
        if let Some(info) = probe_java_executable(&path, "override") {
            return Ok(info);
        }
        emit(
            event_tx,
            LaunchEvent::LogLine(format!(
                "[warn] Configured Java override '{override_path}' could not be probed; falling back to auto-detection"
            )),
        )
        .await;
    }

    // 2. Cached runtime in SQLite.
    if let Ok(Some(record)) = db.get_java_version(i64::from(required_major)).await {
        let path = PathBuf::from(&record.path);
        if let Some(info) = probe_java_executable(&path, &record.source)
            && info.major_version == required_major
        {
            return Ok(info);
        }
    }

    // 3. System / managed discovery.
    let extra_dirs = vec![paths.java_versions_dir.clone()];
    let detected = tokio::task::spawn_blocking(move || detect_java_installations(&extra_dirs))
        .await
        .context("Java discovery task panicked")?;

    let selected = detected
        .iter()
        .find(|j| j.major_version == required_major)
        .cloned();

    if let Some(java) = selected {
        let _ = db
            .upsert_java_version(&JavaVersionRecord {
                major_version: i64::from(java.major_version),
                full_version: java.version.clone(),
                architecture: java.architecture.clone(),
                path: java.executable.to_string_lossy().to_string(),
                source: java.source.clone(),
            })
            .await;
        return Ok(java);
    }

    // 4. Auto-install Azul Zulu runtime matching required_major.
    emit(
        event_tx,
        LaunchEvent::Status(format!("Downloading Azul Zulu Java {required_major}...")),
    )
    .await;

    let tx_clone = event_tx.clone();
    let installed = install_azul_zulu(http, paths, required_major, move |done, total| {
        let _ = tx_clone.try_send(LaunchEvent::Progress {
            label: format!("Azul Zulu Java {required_major}"),
            done,
            total,
        });
    })
    .await
    .with_context(|| {
        format!(
            "No compatible Java {required_major} runtime found locally, and automatic Azul Zulu download failed. Install Java {required_major} manually or configure a Java override."
        )
    })?;

    let _ = db
        .upsert_java_version(&JavaVersionRecord {
            major_version: i64::from(installed.major_version),
            full_version: installed.version.clone(),
            architecture: installed.architecture.clone(),
            path: installed.executable.to_string_lossy().to_string(),
            source: installed.source.clone(),
        })
        .await;

    Ok(installed)
}

/// TTL for cached version manifests and loader profiles (24 hours).
const VERSION_CACHE_TTL_SECS: i64 = 86_400;

async fn resolve_version_manifest(
    db: &Database,
    meta: &MetaClient,
    instance: &Instance,
) -> Result<ResolvedVersion> {
    let now = Utc::now().timestamp();
    let vanilla = if let Ok(Some(cached)) = db
        .get_cache(&instance.mc_version, "version_manifest", now)
        .await
        && let Ok(parsed) = serde_json::from_str(&cached)
    {
        parsed
    } else {
        let fetched = meta
            .fetch_version_manifest(&instance.mc_version)
            .await
            .with_context(|| {
                format!("Failed to fetch Minecraft {} manifest", instance.mc_version)
            })?;
        if let Ok(json) = serde_json::to_string(&fetched) {
            let _ = db
                .set_cache(
                    &instance.mc_version,
                    "version_manifest",
                    &json,
                    now + VERSION_CACHE_TTL_SECS,
                )
                .await;
        }
        fetched
    };

    let loader = Loader::from_str_lossy(&instance.loader);
    if loader == Loader::Vanilla {
        return Ok(ResolvedVersion::from(vanilla));
    }

    let versions = meta
        .list_loader_versions_cached(db, loader, &instance.mc_version)
        .await
        .with_context(|| {
            format!(
                "Failed to resolve {} versions for Minecraft {}",
                loader.display_name(),
                instance.mc_version
            )
        })?;

    let requested = instance
        .loader_version
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("latest"));
    let entry = if let Some(req) = requested {
        versions.iter().find(|e| e.id == req)
    } else {
        versions
            .iter()
            .find(|e| e.stable)
            .or_else(|| versions.first())
    }
    .with_context(|| {
        format!(
            "Failed to resolve {} {:?} for Minecraft {}",
            loader.display_name(),
            instance.loader_version,
            instance.mc_version
        )
    })?;

    let profile_key = format!("{}:{}:{}", loader.as_str(), instance.mc_version, entry.id);
    let partial = if let Ok(Some(cached)) = db.get_cache(&profile_key, "partial_profile", now).await
        && let Ok(parsed) = serde_json::from_str(&cached)
    {
        parsed
    } else {
        let fetched = meta
            .fetch_partial_version(&entry.url)
            .await
            .with_context(|| format!("Failed to fetch {} profile JSON", loader.display_name()))?;
        if let Ok(json) = serde_json::to_string(&fetched) {
            let _ = db
                .set_cache(
                    &profile_key,
                    "partial_profile",
                    &json,
                    now + VERSION_CACHE_TTL_SECS,
                )
                .await;
        }
        fetched
    };

    Ok(merge_partial_version(
        vanilla,
        partial,
        &instance.mc_version,
    ))
}

fn build_log4j_arg(paths: &AppPaths, resolved: &ResolvedVersion) -> Option<String> {
    let client_log = resolved.logging.as_ref()?.client.as_ref()?;
    let id = client_log
        .file
        .as_ref()
        .map(|f| f.id.as_str())
        .or(client_log.id.as_deref())?;
    let template = client_log.argument.as_deref()?;
    let log_path = paths.log_configs_dir.join(id);
    if !log_path.is_file() {
        return None;
    }
    let resolved_path = dunce::canonicalize(&log_path)
        .unwrap_or(log_path)
        .to_string_lossy()
        .to_string();
    Some(template.replace("${path}", &resolved_path))
}

/// Orchestrates metadata resolution, Java selection/installation, verified downloads,
/// Forge/NeoForge processors, lifecycle hooks, process spawning, log redaction, playtime
/// tracking, and crash report detection.
#[allow(clippy::too_many_arguments)]
pub async fn prepare_and_launch_instance(
    db: Database,
    paths: AppPaths,
    api: ModrinthClient,
    meta: MetaClient,
    instance: Instance,
    session: AuthSession,
    close_on_launch: bool,
    event_tx: mpsc::Sender<LaunchEvent>,
) -> Result<()> {
    let result = prepare_and_launch_inner(
        &db,
        &paths,
        &api,
        &meta,
        &instance,
        &session,
        close_on_launch,
        &event_tx,
    )
    .await;

    if let Err(ref err) = result {
        emit(&event_tx, LaunchEvent::Failed(format!("{err:#}"))).await;
    }

    result
}

#[allow(clippy::too_many_arguments)]
async fn prepare_and_launch_inner(
    db: &Database,
    paths: &AppPaths,
    api: &ModrinthClient,
    meta: &MetaClient,
    instance: &Instance,
    session: &AuthSession,
    close_on_launch: bool,
    event_tx: &mpsc::Sender<LaunchEvent>,
) -> Result<()> {
    paths.ensure_dirs()?;
    let game_dir = PathBuf::from(&instance.path);
    tokio::fs::create_dir_all(&game_dir)
        .await
        .with_context(|| {
            format!(
                "Failed to create instance directory: {}",
                game_dir.display()
            )
        })?;

    // 1. Fetch & merge version metadata (cached in SQLite for 24h).
    emit(
        event_tx,
        LaunchEvent::Status("Resolving version metadata...".to_string()),
    )
    .await;
    let resolved = resolve_version_manifest(db, meta, instance).await?;

    // 2. Discover / install Java runtime.
    let declared_major = resolved.java_version.as_ref().map(|j| j.major_version);
    let required_major = required_java_major(&instance.mc_version, declared_major);
    emit(
        event_tx,
        LaunchEvent::Status(format!("Locating Java {required_major}...")),
    )
    .await;
    let java = select_java_runtime(
        db,
        paths,
        api.http_client(),
        instance,
        required_major,
        event_tx,
    )
    .await?;
    emit(
        event_tx,
        LaunchEvent::LogLine(format!(
            "[rustrinth] Using Java {} ({}, {}) at {}",
            java.version,
            java.architecture,
            java.source,
            java.executable.display()
        )),
    )
    .await;

    // 3. Check & download missing game artifacts with bounded concurrency (8).
    emit(
        event_tx,
        LaunchEvent::Status("Checking game files...".to_string()),
    )
    .await;
    let tx_dl = event_tx.clone();
    download_game_files(
        api.http_client(),
        paths,
        &resolved.manifest,
        move |update| {
            let event = match update {
                DownloadUpdate::Bytes { label, done, total } => {
                    LaunchEvent::Progress { label, done, total }
                }
                DownloadUpdate::Files { label, done, total } => {
                    LaunchEvent::FileProgress { label, done, total }
                }
            };
            let _ = tx_dl.try_send(event);
        },
    )
    .await?;

    let client_jar = paths
        .versions_dir
        .join(&resolved.id)
        .join(format!("{}.jar", resolved.id));

    // 4. Run Forge/NeoForge processors sequentially if declared.
    if resolved.processors.as_ref().is_some_and(|p| !p.is_empty()) {
        emit(
            event_tx,
            LaunchEvent::Status("Running loader processors...".to_string()),
        )
        .await;
        let tx_proc = event_tx.clone();
        run_processors(
            &java.executable,
            paths,
            &game_dir,
            &resolved,
            &client_jar,
            move |line| {
                let _ = tx_proc.try_send(LaunchEvent::LogLine(line));
            },
        )
        .await?;
    }

    // 5. Run pre-launch hook.
    if let Some(pre_hook) = instance.hook_pre_launch.as_deref() {
        run_hook(pre_hook, &game_dir, "pre-launch", event_tx).await?;
    }

    // 6. Build classpath, JVM args, and game args.
    emit(
        event_tx,
        LaunchEvent::Status("Preparing launch arguments...".to_string()),
    )
    .await;
    let settings = db.get_settings().await.unwrap_or_default();
    let max_memory_mb = instance
        .override_max_memory_mb
        .and_then(|m| u32::try_from(m).ok())
        .filter(|m| *m > 0)
        .unwrap_or(settings.default_max_memory_mb);

    let raw_custom_args = instance
        .override_jvm_args
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(&settings.custom_java_args);
    let (allowed_custom, rejected_custom) = filter_user_jvm_args(raw_custom_args);
    if !rejected_custom.is_empty() {
        emit(
            event_tx,
            LaunchEvent::LogLine(format!(
                "[warn] Ignored launcher-managed JVM arguments: {}",
                rejected_custom.join(" ")
            )),
        )
        .await;
    }

    let os_name = current_os_name();
    let os_arch = current_os_arch();
    let natives_dir = paths.natives_dir.join(&resolved.id);
    for sub in ["", "java", "jna", "lwjgl", "netty"] {
        let dir = if sub.is_empty() {
            natives_dir.clone()
        } else {
            natives_dir.join(sub)
        };
        let _ = tokio::fs::create_dir_all(&dir).await;
    }
    let classpath = build_classpath(paths, &resolved.manifest, &client_jar, os_name, os_arch)?;

    let mut jvm_args = build_jvm_args(&JvmArgsParams {
        manifest_jvm_args: resolved.arguments.as_ref().map(|a| a.jvm.as_slice()),
        natives_dir: &natives_dir,
        libraries_dir: &paths.libraries_dir,
        version_name: &resolved.id,
        classpath: &classpath,
        max_memory_mb,
        java_major_version: java.major_version,
        os_name,
        os_arch,
        custom_jvm_args: &allowed_custom,
    });

    if let Some(log4j_arg) = build_log4j_arg(paths, &resolved) {
        jvm_args.push(log4j_arg);
    }

    let asset_index_name = resolved
        .asset_index
        .as_ref()
        .map(|a| a.id.as_str())
        .or(resolved.assets.as_deref())
        .unwrap_or("legacy");

    let game_args = build_game_args(&GameArgsParams {
        manifest_game_args: resolved.arguments.as_ref().map(|a| a.game.as_slice()),
        legacy_minecraft_arguments: resolved.minecraft_arguments.as_deref(),
        username: &session.username,
        uuid: &session.uuid,
        access_token: &session.access_token,
        version_name: &resolved.id,
        game_dir: &game_dir,
        assets_dir: &paths.assets_dir,
        asset_index_name,
        version_type: if resolved.version_type.is_empty() {
            "release"
        } else {
            &resolved.version_type
        },
        resolution_width: settings.default_resolution_w,
        resolution_height: settings.default_resolution_h,
        os_name,
        os_arch,
    });

    let mut full_args = jvm_args;
    full_args.push(resolved.main_class.clone());
    full_args.extend(game_args);

    let redacted_preview = redact_launch_args(&full_args, &session.access_token);
    tracing::info!(
        instance_id = %instance.id,
        executable = %java.executable.display(),
        args = ?redacted_preview,
        "Launching Minecraft"
    );

    // 7. Build command (optionally wrapped by hook_wrapper).
    let wrapper_parts = instance
        .hook_wrapper
        .as_deref()
        .map(split_shell_args)
        .filter(|parts| !parts.is_empty());

    let mut cmd = if let Some(parts) = wrapper_parts {
        let mut c = Command::new(&parts[0]);
        c.args(&parts[1..]).arg(&java.executable);
        c
    } else {
        Command::new(&java.executable)
    };
    cmd.args(&full_args).current_dir(&game_dir);

    #[cfg(windows)]
    {
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let output = || {
        if close_on_launch {
            Stdio::null()
        } else {
            Stdio::piped()
        }
    };
    cmd.stdin(Stdio::null()).stdout(output()).stderr(output());

    let started_wall = SystemTime::now();
    let started_mono = Instant::now();

    let mut child = cmd.spawn().with_context(|| {
        format!(
            "Failed to spawn Minecraft via {}",
            java.executable.display()
        )
    })?;
    let pid = child.id().context("Minecraft has no process ID")?;
    let registration = async {
        #[cfg(any(windows, target_os = "linux"))]
        let start_time = process::identity(pid)?.context("Minecraft exited during startup")?;
        #[cfg(not(any(windows, target_os = "linux")))]
        let start_time = Utc::now().timestamp_micros();
        db.insert_process(&ProcessRecord {
            pid: i64::from(pid),
            instance_id: instance.id.clone(),
            start_time,
            executable: java.executable.to_string_lossy().to_string(),
        })
        .await?;
        Ok::<_, anyhow::Error>(start_time)
    }
    .await;
    let start_time = match registration {
        Ok(time) => time,
        Err(err) => {
            let _ = child.kill().await;
            return Err(err.context("Could not track Minecraft"));
        }
    };
    emit(event_tx, LaunchEvent::Started { pid, start_time }).await;
    if close_on_launch {
        return Ok(());
    }

    let mut stdout_lines = child.stdout.take().map(|s| BufReader::new(s).lines());
    let mut stderr_lines = child.stderr.take().map(|s| BufReader::new(s).lines());

    loop {
        tokio::select! {
            res = async {
                match stdout_lines.as_mut() {
                    Some(r) => r.next_line().await,
                    None => Ok(None),
                }
            }, if stdout_lines.is_some() => {
                match res {
                    Ok(Some(line)) => {
                        let safe = redact_command_args(&[line], &session.access_token);
                        emit(event_tx, LaunchEvent::LogLine(safe.into_iter().next().unwrap_or_default())).await;
                    }
                    Ok(None) | Err(_) => stdout_lines = None,
                }
            }
            res = async {
                match stderr_lines.as_mut() {
                    Some(r) => r.next_line().await,
                    None => Ok(None),
                }
            }, if stderr_lines.is_some() => {
                match res {
                    Ok(Some(line)) => {
                        let safe = redact_command_args(&[line], &session.access_token);
                        emit(event_tx, LaunchEvent::LogLine(safe.into_iter().next().unwrap_or_default())).await;
                    }
                    Ok(None) | Err(_) => stderr_lines = None,
                }
            }
            else => break,
        }
    }

    let wait_res = child.wait().await;
    let playtime_secs = started_mono.elapsed().as_secs() as i64;

    if pid > 0 {
        let _ = db.remove_process(i64::from(pid)).await;
    }

    let status = wait_res?;
    let code = status.code();

    let _ = db.record_playtime(&instance.id, playtime_secs, None).await;

    if let Some(post_hook) = instance.hook_post_exit.as_deref()
        && let Err(err) = run_hook(post_hook, &game_dir, "post-exit", event_tx).await
    {
        emit(
            event_tx,
            LaunchEvent::LogLine(format!("[warn] Post-exit hook failed: {err:#}")),
        )
        .await;
    }

    let crash_report = if !status.success() {
        find_latest_crash_report(&game_dir, started_wall)
    } else {
        None
    };

    emit(
        event_tx,
        LaunchEvent::Exited {
            code,
            playtime_secs,
            crash_report,
        },
    )
    .await;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn find_latest_crash_report_returns_newest_txt_after_start() {
        let temp = tempfile::tempdir().unwrap();
        let crash_dir = temp.path().join("crash-reports");
        std::fs::create_dir_all(&crash_dir).unwrap();

        let started_at = SystemTime::now();
        std::fs::write(crash_dir.join("ignore.log"), b"not txt").unwrap();
        let report_a = crash_dir.join("crash-a.txt");
        std::fs::write(&report_a, b"crash A").unwrap();
        std::thread::sleep(Duration::from_millis(20));
        let report_b = crash_dir.join("crash-b.txt");
        std::fs::write(&report_b, b"crash B").unwrap();

        let found = find_latest_crash_report(temp.path(), started_at);
        assert_eq!(found, Some(report_b));

        // Future start time should yield None.
        let future = SystemTime::now() + Duration::from_secs(60);
        assert_eq!(find_latest_crash_report(temp.path(), future), None);
    }

    #[test]
    fn fabric_profile_merge_replaces_game_version_for_26_4_1() {
        use crate::api::meta::{
            DUMMY_REPLACE_STRING, Library, PartialVersionInfo, VersionManifest,
        };

        let vanilla = VersionManifest {
            id: "26.4.1".to_string(),
            main_class: "net.minecraft.client.main.Main".to_string(),
            ..Default::default()
        };

        let partial = PartialVersionInfo {
            id: format!("fabric-loader-0.16.10-{DUMMY_REPLACE_STRING}"),
            inherits_from: DUMMY_REPLACE_STRING.to_string(),
            main_class: Some("net.fabricmc.loader.impl.launch.knot.KnotClient".to_string()),
            libraries: vec![Library {
                name: format!("net.fabricmc:intermediary:{DUMMY_REPLACE_STRING}"),
                downloads: None,
                extract: None,
                url: Some("https://maven.fabricmc.net/".to_string()),
                natives: None,
                rules: None,
                checksums: None,
                include_in_classpath: true,
                downloadable: true,
            }],
            ..Default::default()
        };

        let resolved = merge_partial_version(vanilla, partial, "26.4.1");
        assert_eq!(resolved.id, "fabric-loader-0.16.10-26.4.1");
        assert!(
            resolved
                .libraries
                .iter()
                .any(|lib| lib.name == "net.fabricmc:intermediary:26.4.1"),
            "expected intermediary coordinate to resolve to 26.4.1, got: {:?}",
            resolved
                .libraries
                .iter()
                .map(|l| l.name.as_str())
                .collect::<Vec<_>>()
        );
        assert!(
            resolved
                .libraries
                .iter()
                .all(|lib| !lib.name.contains(DUMMY_REPLACE_STRING)),
            "no library name should retain unreplaced {DUMMY_REPLACE_STRING}"
        );
    }
}
