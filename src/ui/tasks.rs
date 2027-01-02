//! Async background task helpers running on the shared 2-worker Tokio runtime.
//!
//! All tasks report completion and progress via [`UiSender`], which sends an
//! [`AsyncEvent`] and wakes `eframe` only when new data arrives (0% idle CPU).

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use tokio::runtime::Handle;
use tokio::sync::mpsc;
use uuid::Uuid;

use crate::api::ModrinthClient;
use crate::api::meta::MetaClient;
use crate::api::models::{
    DownloadMeta, DownloadReason, Loader, ProjectType, ProjectVersion, SearchSort,
};
use crate::auth::{AuthSession, create_offline_account, ensure_valid_session};
use crate::db::{Database, Instance, InstanceOverrides, InstanceProject, JavaVersionRecord};
use crate::launcher::jre::{detect_java_installations, install_azul_zulu, probe_java_path_or_dir};
use crate::launcher::{LaunchEvent, prepare_and_launch_instance};
use crate::net::{DownloadSpec, download_file_verified};
use crate::pack::{PackProgress, install_mrpack};
use crate::paths::{AppPaths, slugify_instance_name};

use super::helpers::{
    decode_icon_downscaled, disabled_toggle_paths, icon_cache_path, pick_image_file_dialog,
    pick_java_file_dialog, project_destination, resolve_project_disk_path, stop_process_by_pid,
};
use super::types::{AsyncEvent, InstallStreamEvent, JavaInstallEvent, LoaderChoice, UiSender};

/// Max pixel dimension for downscaled remote Discover/Project icons (`64×64` = 16 KiB RGBA).
pub const PROJECT_ICON_MAX_PX: u32 = 64;
/// Max pixel dimension for downscaled custom instance icons (`96×96` = 36 KiB RGBA).
pub const INSTANCE_ICON_MAX_PX: u32 = 96;
/// Disk cache TTL for remote Modrinth project icons (`1 day`).
pub const ICON_DISK_CACHE_TTL: Duration = Duration::from_secs(24 * 60 * 60);

/// Coalesces high-frequency download progress callbacks to at most one UI event per interval.
pub struct ProgressThrottle {
    last_emit: Option<Instant>,
    interval: Duration,
}

impl ProgressThrottle {
    pub fn new(interval: Duration) -> Self {
        Self {
            last_emit: None,
            interval,
        }
    }

    pub fn should_emit(&mut self, done: u64, total: Option<u64>) -> bool {
        let force = total.is_some_and(|t| done >= t);
        let now = Instant::now();
        let emit = force
            || self
                .last_emit
                .is_none_or(|prev| now.duration_since(prev) >= self.interval);
        if emit {
            self.last_emit = Some(now);
        }
        emit
    }
}

/// Resolves `(game_versions, loaders)` API filter lists for a project request.
pub fn resolve_version_filters(
    project_type: &str,
    target_instance: Option<&Instance>,
    fallback_mc: Option<&str>,
    fallback_loader: Option<LoaderChoice>,
) -> (Vec<String>, Vec<String>) {
    if project_type.eq_ignore_ascii_case("modpack") {
        return (Vec::new(), Vec::new());
    }

    let is_mod = project_type.eq_ignore_ascii_case("mod");
    if let Some(inst) = target_instance {
        let gv = vec![inst.mc_version.clone()];
        let ld = if is_mod {
            let parsed = Loader::from_str_lossy(&inst.loader);
            if parsed == Loader::Vanilla {
                Vec::new()
            } else {
                vec![parsed.as_str().to_string()]
            }
        } else {
            Vec::new()
        };
        (gv, ld)
    } else {
        let gv = fallback_mc.map(|s| s.to_string()).into_iter().collect();
        let ld = if is_mod {
            fallback_loader
                .filter(|l| *l != LoaderChoice::Vanilla)
                .map(|l| vec![l.to_loader().as_str().to_string()])
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        (gv, ld)
    }
}

pub fn spawn_boot_loads(rt: &Handle, db: Database, meta: MetaClient, tx: UiSender) {
    spawn_refresh_instances(rt, db.clone(), tx.clone());
    spawn_refresh_accounts(rt, db.clone(), tx.clone());
    spawn_refresh_java(rt, db.clone(), tx.clone());

    rt.spawn(async move {
        let res = meta
            .fetch_minecraft_catalog_cached(&db)
            .await
            .map(|catalog| {
                catalog
                    .versions
                    .into_iter()
                    .filter(|v| v.version_type == "release")
                    .map(|v| v.id)
                    .collect()
            })
            .map_err(|e| e.to_string());
        tx.send(AsyncEvent::McCatalogLoaded(res));
    });
}

pub fn spawn_refresh_instances(rt: &Handle, db: Database, tx: UiSender) {
    rt.spawn(async move {
        let res = db.list_instances().await.map_err(|e| e.to_string());
        tx.send(AsyncEvent::InstancesLoaded(res));
    });
}

pub fn spawn_refresh_accounts(rt: &Handle, db: Database, tx: UiSender) {
    rt.spawn(async move {
        let res = db.list_minecraft_users().await.map_err(|e| e.to_string());
        tx.send(AsyncEvent::AccountsLoaded(res));
    });
}

pub fn spawn_refresh_java(rt: &Handle, db: Database, tx: UiSender) {
    rt.spawn(async move {
        let res = db.list_java_versions().await.map_err(|e| e.to_string());
        tx.send(AsyncEvent::JavaVersionsLoaded(res));
    });
}

pub fn spawn_installed_metadata(
    rt: &Handle,
    api: ModrinthClient,
    project_ids: Vec<String>,
    version_ids: Vec<String>,
    tx: UiSender,
) {
    rt.spawn(async move {
        let (projects, versions) = tokio::join!(
            api.get_installed_projects(&project_ids),
            api.get_installed_version_numbers(&version_ids),
        );
        tx.send(AsyncEvent::InstalledMetadataLoaded(Box::new(
            super::types::InstalledMetadataBatch {
                project_ids,
                version_ids,
                projects: projects.map_err(|e| e.to_string()),
                versions: versions.map_err(|e| e.to_string()),
            },
        )));
    });
}

pub fn spawn_icon_download(
    rt: &Handle,
    api: ModrinthClient,
    icons_dir: PathBuf,
    url: String,
    tx: UiSender,
) {
    rt.spawn(async move {
        let cache_path = icon_cache_path(&icons_dir, &url);
        let cached_bytes = tokio::fs::read(&cache_path)
            .await
            .ok()
            .filter(|b| !b.is_empty());
        let is_fresh = if cached_bytes.is_some() {
            tokio::fs::metadata(&cache_path)
                .await
                .ok()
                .and_then(|m| m.modified().ok())
                .and_then(|mtime| mtime.elapsed().ok())
                .is_some_and(|age| age < ICON_DISK_CACHE_TTL)
        } else {
            false
        };

        let bytes_res = if is_fresh {
            Ok(cached_bytes.unwrap_or_default())
        } else {
            let fetched = api.fetch_icon_bytes(&url).await.map_err(|e| e.to_string());
            match fetched {
                Ok(bytes) if !bytes.is_empty() => {
                    let _ = tokio::fs::create_dir_all(&icons_dir).await;
                    let _ = tokio::fs::write(&cache_path, &bytes).await;
                    Ok(bytes)
                }
                Ok(_) | Err(_) => match cached_bytes {
                    Some(stale) => Ok(stale),
                    None => fetched.and_then(|b| {
                        if b.is_empty() {
                            Err("Empty icon response".to_string())
                        } else {
                            Ok(b)
                        }
                    }),
                },
            }
        };

        let decoded = match bytes_res {
            Ok(bytes) => tokio::task::spawn_blocking(move || {
                decode_icon_downscaled(&bytes, PROJECT_ICON_MAX_PX).map(Box::new)
            })
            .await
            .unwrap_or_else(|e| Err(e.to_string())),
            Err(err) => Err(err),
        };
        tx.send(AsyncEvent::IconDecoded {
            url,
            result: decoded,
        });
    });
}

pub fn spawn_instance_icon_load(
    rt: &Handle,
    instance_id: String,
    icon_path: PathBuf,
    tx: UiSender,
) {
    rt.spawn(async move {
        let decoded = match tokio::fs::read(&icon_path).await {
            Ok(bytes) => tokio::task::spawn_blocking(move || {
                decode_icon_downscaled(&bytes, INSTANCE_ICON_MAX_PX).map(Box::new)
            })
            .await
            .unwrap_or_else(|e| Err(e.to_string())),
            Err(err) => Err(err.to_string()),
        };
        tx.send(AsyncEvent::InstanceIconDecoded {
            instance_id,
            result: decoded,
        });
    });
}

pub fn spawn_loader_versions(
    rt: &Handle,
    meta: MetaClient,
    db: Database,
    loader: LoaderChoice,
    mc_version: String,
    for_edit: bool,
    tx: UiSender,
) {
    if loader == LoaderChoice::Vanilla {
        let ev = if for_edit {
            AsyncEvent::EditLoaderVersionsLoaded(Ok(Vec::new()))
        } else {
            AsyncEvent::LoaderVersionsLoaded(Ok(Vec::new()))
        };
        tx.send(ev);
        return;
    }

    rt.spawn(async move {
        let res = meta
            .list_loader_versions_cached(&db, loader.to_loader(), &mc_version)
            .await
            .map(|entries| entries.into_iter().map(|e| e.id).collect())
            .map_err(|e| e.to_string());
        let ev = if for_edit {
            AsyncEvent::EditLoaderVersionsLoaded(res)
        } else {
            AsyncEvent::LoaderVersionsLoaded(res)
        };
        tx.send(ev);
    });
}

#[allow(clippy::too_many_arguments)]
pub fn spawn_create_instance(
    rt: &Handle,
    db: Database,
    paths: AppPaths,
    name: String,
    mc_version: String,
    loader: Loader,
    loader_version: Option<String>,
    tx: UiSender,
) {
    rt.spawn(async move {
        let res = async {
            let base_slug = slugify_instance_name(&name);
            let mut slug = base_slug.clone();
            let mut suffix = 2u32;
            while paths.instance_dir(&slug).exists() {
                slug = format!("{base_slug}-{suffix}");
                suffix += 1;
            }
            let dir = paths.instance_dir(&slug);
            tokio::fs::create_dir_all(&dir)
                .await
                .map_err(|e| format!("Failed to create folder: {e}"))?;

            let instance = Instance {
                id: Uuid::new_v4().to_string(),
                name,
                mc_version,
                loader: loader.as_str().to_string(),
                loader_version,
                path: dir.to_string_lossy().to_string(),
                playtime_seconds: Some(0),
                last_played_at: None,
                created_at: None,
                icon_path: None,
                linked_project_id: None,
                linked_version_id: None,
                override_java_path: None,
                override_max_memory_mb: None,
                override_jvm_args: None,
                hook_pre_launch: None,
                hook_wrapper: None,
                hook_post_exit: None,
            };

            db.insert_instance(&instance)
                .await
                .map_err(|e| e.to_string())?;
            Ok(Box::new(instance))
        }
        .await;
        tx.send(AsyncEvent::InstanceCreated(res));
    });
}

pub fn spawn_delete_instance(
    rt: &Handle,
    db: Database,
    id: String,
    path: PathBuf,
    instances_root: PathBuf,
    tx: UiSender,
) {
    rt.spawn(async move {
        let res = async {
            if path.parent() != Some(instances_root.as_path()) || path.file_name().is_none() {
                return Err("Refusing to delete outside the instances folder.".into());
            }
            if let Err(err) = tokio::fs::remove_dir_all(&path).await
                && err.kind() != std::io::ErrorKind::NotFound
            {
                return Err(format!("Could not remove {}: {err}", path.display()));
            }
            db.delete_instance(&id).await.map_err(|e| e.to_string())?;
            Ok(id)
        }
        .await;
        tx.send(AsyncEvent::InstanceDeleted(res));
    });
}

pub fn spawn_launch_auth(rt: &Handle, db: Database, instance_id: String, tx: UiSender) {
    rt.spawn(async move {
        let result = ensure_valid_session(&db).await.map_err(|e| e.to_string());
        tx.send(AsyncEvent::LaunchAuthReady {
            instance_id,
            result,
        });
    });
}

#[allow(clippy::too_many_arguments)]
pub fn spawn_launch_instance(
    rt: &Handle,
    db: Database,
    paths: AppPaths,
    api: ModrinthClient,
    meta: MetaClient,
    instance: Instance,
    session: AuthSession,
    close_on_launch: bool,
    tx: UiSender,
) {
    let instance_id = instance.id.clone();
    rt.spawn(async move {
        let (ev_tx, mut ev_rx) = mpsc::channel::<LaunchEvent>(128);
        let fwd_id = instance_id.clone();
        let fwd_sender = tx.clone();
        let forwarder = tokio::spawn(async move {
            while let Some(event) = ev_rx.recv().await {
                fwd_sender.send(AsyncEvent::LaunchStreamEvent {
                    instance_id: fwd_id.clone(),
                    event,
                });
            }
        });

        let _ = prepare_and_launch_instance(
            db,
            paths,
            api,
            meta,
            instance,
            session,
            close_on_launch,
            ev_tx,
        )
        .await;
        let _ = forwarder.await;
    });
}

#[cfg(any(windows, target_os = "linux"))]
pub fn watch_restored_game(
    rt: &Handle,
    db: Database,
    record: crate::db::ProcessRecord,
    tx: UiSender,
) {
    rt.spawn(async move {
        let pid = record.pid as u32;
        loop {
            tokio::time::sleep(Duration::from_secs(2)).await;
            if let Ok(time) = crate::launcher::process::identity(pid)
                && time != Some(record.start_time)
            {
                let _ = db.remove_process(record.pid).await;
                tx.send(AsyncEvent::RestoredGameExited {
                    instance_id: record.instance_id,
                    pid,
                });
                break;
            }
        }
    });
}

pub fn spawn_stop_instance(rt: &Handle, name: String, pid: u32, _time: i64, tx: UiSender) {
    rt.spawn(async move {
        let res = tokio::task::spawn_blocking(move || {
            #[cfg(any(windows, target_os = "linux"))]
            if crate::launcher::process::identity(pid).ok().flatten() != Some(_time) {
                return Err("Cannot verify the running game. Stop it from Minecraft.".to_string());
            }
            stop_process_by_pid(pid).map(|msg| format!("{name}: {msg}"))
        })
        .await
        .unwrap_or_else(|e| Err(e.to_string()));
        tx.send(AsyncEvent::StopInstanceCompleted(res));
    });
}

pub fn spawn_instance_projects(rt: &Handle, db: Database, instance_id: String, tx: UiSender) {
    rt.spawn(async move {
        let result = db
            .list_instance_projects(&instance_id)
            .await
            .map_err(|e| e.to_string());
        tx.send(AsyncEvent::InstanceProjectsLoaded {
            instance_id,
            result,
        });
    });
}

pub fn spawn_target_installed(rt: &Handle, db: Database, instance_id: String, tx: UiSender) {
    rt.spawn(async move {
        let result = db
            .list_instance_projects(&instance_id)
            .await
            .map(|projects| {
                let project_ids: HashSet<String> = projects
                    .iter()
                    .map(|p| p.modrinth_project_id.clone())
                    .collect();
                let version_ids: HashSet<String> = projects
                    .iter()
                    .map(|p| p.modrinth_version_id.clone())
                    .collect();
                Box::new((project_ids, version_ids))
            })
            .map_err(|e| e.to_string());
        tx.send(AsyncEvent::TargetInstalledLoaded {
            instance_id,
            result,
        });
    });
}

pub fn spawn_toggle_project(
    rt: &Handle,
    db: Database,
    instance_path: PathBuf,
    project: InstanceProject,
    enabled: bool,
    tx: UiSender,
) {
    let project_row_id = project.id;
    rt.spawn(async move {
        let result = async {
            let base = resolve_project_disk_path(&instance_path, &project)?;
            let (src, dst) = disabled_toggle_paths(&base, enabled);
            if src.is_symlink() || dst.is_symlink() || (src.exists() && dst.exists()) {
                return Err("Conflicting project files. Check the instance folder.".into());
            }
            if !src.is_file() && !dst.is_file() {
                return Err(format!("Project file missing: {}", src.display()));
            }

            let did_rename = if src.exists() && src != dst {
                tokio::fs::rename(&src, &dst).await.map_err(|e| {
                    format!(
                        "Failed to rename '{}' -> '{}': {e}",
                        src.display(),
                        dst.display()
                    )
                })?;
                true
            } else {
                false
            };

            if let Err(db_err) = db.set_project_enabled(project_row_id, enabled).await {
                if did_rename {
                    let _ = tokio::fs::rename(&dst, &src).await;
                }
                return Err(format!(
                    "Database update failed (rename rolled back): {db_err}"
                ));
            }
            Ok(())
        }
        .await;
        tx.send(AsyncEvent::ProjectEnabledUpdated {
            project_row_id,
            enabled,
            result,
        });
    });
}

pub fn spawn_remove_project(
    rt: &Handle,
    db: Database,
    instance_id: String,
    instance_path: PathBuf,
    project: InstanceProject,
    tx: UiSender,
) {
    rt.spawn(async move {
        let result = async {
            let base = resolve_project_disk_path(&instance_path, &project)?;
            let (disabled_path, enabled_path) = disabled_toggle_paths(&base, true);
            for candidate in [base, enabled_path, disabled_path] {
                if let Err(err) = tokio::fs::remove_file(&candidate).await
                    && err.kind() != std::io::ErrorKind::NotFound
                {
                    return Err(format!("Could not delete {}: {err}", candidate.display()));
                }
            }
            db.remove_instance_project(project.id)
                .await
                .map_err(|e| e.to_string())?;
            Ok(format!("Removed '{}'.", project.file_name))
        }
        .await;
        tx.send(AsyncEvent::ProjectRemoved {
            instance_id,
            result,
        });
    });
}

pub fn spawn_check_updates(
    rt: &Handle,
    api: ModrinthClient,
    instance_id: String,
    hashes: Vec<String>,
    loaders: Vec<String>,
    game_versions: Vec<String>,
    tx: UiSender,
) {
    rt.spawn(async move {
        let res = api
            .check_updates_from_hashes(&hashes, &loaders, &game_versions)
            .await
            .map_err(|e| e.to_string());
        tx.send(AsyncEvent::ContentUpdatesLoaded {
            instance_id,
            result: res,
        });
    });
}

#[allow(clippy::too_many_arguments)]
pub fn spawn_search(
    rt: &Handle,
    api: ModrinthClient,
    query: String,
    project_type: ProjectType,
    loader: Option<Loader>,
    mc_version: Option<String>,
    category: Option<String>,
    sort: SearchSort,
    offset: u32,
    limit: u32,
    generation: u64,
    tx: UiSender,
) {
    rt.spawn(async move {
        let result = api
            .search_projects_with_options(
                &query,
                Some(project_type),
                loader,
                mc_version.as_deref(),
                category.as_deref(),
                sort,
                offset,
                limit,
            )
            .await
            .map_err(|e| e.to_string());
        tx.send(AsyncEvent::SearchCompleted { generation, result });
    });
}

pub fn spawn_project_detail(
    rt: &Handle,
    api: ModrinthClient,
    project_id: String,
    target_instance: Option<Instance>,
    fallback_mc: Option<String>,
    fallback_loader: Option<LoaderChoice>,
    tx: UiSender,
) {
    rt.spawn(async move {
        let res = async {
            let detail = api
                .get_project(&project_id)
                .await
                .map_err(|e| e.to_string())?;
            let (game_versions, loaders) = resolve_version_filters(
                &detail.project_type,
                target_instance.as_ref(),
                fallback_mc.as_deref(),
                fallback_loader,
            );
            let versions = api
                .get_project_versions_filtered(&project_id, &loaders, &game_versions)
                .await
                .map_err(|e| e.to_string())?;
            Ok((Box::new(detail), versions))
        }
        .await;
        tx.send(AsyncEvent::ProjectDetailLoaded {
            project_id,
            result: res,
        });
    });
}

#[allow(clippy::too_many_arguments)]
pub fn spawn_quick_install_fetch(
    rt: &Handle,
    api: ModrinthClient,
    project_id: String,
    title: String,
    project_type: String,
    target_instance: Option<Instance>,
    fallback_mc: Option<String>,
    fallback_loader: Option<LoaderChoice>,
    tx: UiSender,
) {
    rt.spawn(async move {
        let res = async {
            let (game_versions, loaders) = resolve_version_filters(
                &project_type,
                target_instance.as_ref(),
                fallback_mc.as_deref(),
                fallback_loader,
            );
            let versions = api
                .get_project_versions_filtered(&project_id, &loaders, &game_versions)
                .await
                .map_err(|e| e.to_string())?;
            versions
                .into_iter()
                .next()
                .map(Box::new)
                .ok_or_else(|| format!("No compatible version found for {title}."))
        }
        .await;
        tx.send(AsyncEvent::QuickInstallVersionFetched {
            project_type,
            title,
            result: res,
        });
    });
}

#[allow(clippy::too_many_arguments)]
pub fn spawn_install_version(
    rt: &Handle,
    api: ModrinthClient,
    db: Database,
    paths: AppPaths,
    project_type_str: String,
    version: ProjectVersion,
    target_instance: Option<Instance>,
    tx: UiSender,
) {
    let project_type = ProjectType::from_str_lossy(&project_type_str);
    let is_modpack = project_type == ProjectType::Modpack;

    rt.spawn(async move {
        if is_modpack {
            let Some(file) = version.primary_file().cloned() else {
                tx.send(AsyncEvent::InstallEvent(InstallStreamEvent::Failed(
                    "Modpack version has no primary .mrpack file.".to_string(),
                )));
                return;
            };

            let dest = paths.staging_dir.join(format!("{}.mrpack", Uuid::new_v4()));
            let spec = DownloadSpec {
                url: file.url.clone(),
                fallback_urls: Vec::new(),
                dest: dest.clone(),
                expected_sha1: file.hashes.sha1.clone(),
                expected_sha512: file.hashes.sha512.clone(),
                expected_size: Some(file.size),
                label: file.filename.clone(),
                download_meta: None,
            };

            tx.send(AsyncEvent::InstallEvent(InstallStreamEvent::Status(
                format!("Downloading modpack {}...", file.filename),
            )));

            let mut throttle = ProgressThrottle::new(Duration::from_millis(50));
            let tx_prog = tx.clone();
            let pack_label = file.filename.clone();
            let dl_res =
                download_file_verified(api.http_client(), &paths.staging_dir, &spec, move |prog| {
                    if throttle.should_emit(prog.downloaded_bytes, prog.total_bytes) {
                        tx_prog.send(AsyncEvent::InstallEvent(InstallStreamEvent::Progress {
                            label: pack_label.clone(),
                            done: prog.downloaded_bytes,
                            total: prog.total_bytes,
                        }));
                    }
                })
                .await;
            if let Err(err) = dl_res {
                tx.send(AsyncEvent::InstallEvent(InstallStreamEvent::Failed(
                    format!("Failed to download modpack: {err}"),
                )));
                return;
            }

            let (ptx, mut prx) = mpsc::channel::<PackProgress>(32);
            let tx_fwd = tx.clone();
            let fwd = tokio::spawn(async move {
                while let Some(ev) = prx.recv().await {
                    match ev {
                        PackProgress::Status(msg) => {
                            tx_fwd.send(AsyncEvent::InstallEvent(InstallStreamEvent::Status(msg)));
                        }
                        PackProgress::FileProgress { done, total, label } => {
                            tx_fwd.send(AsyncEvent::InstallEvent(InstallStreamEvent::Files {
                                label,
                                done,
                                total,
                            }));
                        }
                        PackProgress::Finished(_) | PackProgress::Failed(_) => {}
                    }
                }
            });

            let install_res = install_mrpack(
                api.http_client(),
                &db,
                &paths,
                &dest,
                None,
                Some(version.project_id.clone()),
                Some(version.id.clone()),
                ptx,
            )
            .await;
            let _ = fwd.await;
            let _ = tokio::fs::remove_file(&dest).await;

            match install_res {
                Ok(inst) => tx.send(AsyncEvent::InstallEvent(InstallStreamEvent::Finished(
                    format!("Installed modpack '{}'", inst.name),
                ))),
                Err(err) => tx.send(AsyncEvent::InstallEvent(InstallStreamEvent::Failed(
                    format!("Modpack install failed: {err}"),
                ))),
            }
            return;
        }

        let Some(instance) = target_instance else {
            tx.send(AsyncEvent::InstallEvent(InstallStreamEvent::Failed(
                "Select a target instance in Discover first.".to_string(),
            )));
            return;
        };

        let existing = db
            .list_instance_projects(&instance.id)
            .await
            .unwrap_or_default();
        let already_installed: HashSet<String> = existing
            .iter()
            .map(|p| p.modrinth_project_id.clone())
            .collect();

        let loader = Loader::from_str_lossy(&instance.loader);
        let deps = if project_type == ProjectType::Mod {
            tx.send(AsyncEvent::InstallEvent(InstallStreamEvent::Status(
                "Resolving required dependencies...".to_string(),
            )));
            match api
                .resolve_required_dependencies(
                    &version,
                    loader,
                    &instance.mc_version,
                    &already_installed,
                )
                .await
            {
                Ok(d) => d,
                Err(err) => {
                    tx.send(AsyncEvent::InstallEvent(InstallStreamEvent::Failed(
                        format!("Dependency resolution failed: {err}"),
                    )));
                    return;
                }
            }
        } else {
            Vec::new()
        };

        let mut queue: Vec<(ProjectVersion, bool)> = deps.into_iter().map(|d| (d, true)).collect();
        queue.push((version.clone(), false));

        let subdir = project_type.install_subdir();
        let target_dir = if subdir.is_empty() {
            PathBuf::from(&instance.path)
        } else {
            PathBuf::from(&instance.path).join(subdir)
        };
        if let Err(err) = tokio::fs::create_dir_all(&target_dir).await {
            tx.send(AsyncEvent::InstallEvent(InstallStreamEvent::Failed(
                format!("Failed to create folder '{}': {err}", target_dir.display()),
            )));
            return;
        }

        let total_files = queue.len();
        let mut installed_count = 0usize;
        for (ver, is_dep) in queue {
            let Some(file) = ver.primary_file().cloned() else {
                tx.send(AsyncEvent::InstallEvent(InstallStreamEvent::Failed(
                    format!("Version {} has no downloadable file.", ver.version_number),
                )));
                return;
            };
            let dest = match project_destination(
                Path::new(&instance.path),
                &target_dir,
                &file.filename,
                true,
            ) {
                Ok(path) => path,
                Err(err) => {
                    tx.send(AsyncEvent::InstallEvent(InstallStreamEvent::Failed(err)));
                    return;
                }
            };
            let rel_path = if subdir.is_empty() {
                file.filename.clone()
            } else {
                format!("{subdir}/{}", file.filename)
            };

            let spec = DownloadSpec {
                url: file.url.clone(),
                fallback_urls: Vec::new(),
                dest,
                expected_sha1: file.hashes.sha1.clone(),
                expected_sha512: file.hashes.sha512.clone(),
                expected_size: Some(file.size),
                label: file.filename.clone(),
                download_meta: Some(DownloadMeta {
                    reason: if is_dep {
                        DownloadReason::Dependency
                    } else {
                        DownloadReason::Standalone
                    },
                    game_version: instance.mc_version.clone(),
                    loader: loader.as_str().to_string(),
                    dependent_on: is_dep.then(|| version.project_id.clone()),
                }),
            };

            tx.send(AsyncEvent::InstallEvent(InstallStreamEvent::Status(
                format!(
                    "Downloading {} ({}/{total_files})...",
                    file.filename,
                    installed_count + 1
                ),
            )));

            let mut throttle = ProgressThrottle::new(Duration::from_millis(50));
            let tx_prog = tx.clone();
            let progress_label = file.filename.clone();
            let hashes = match download_file_verified(
                api.http_client(),
                &paths.staging_dir,
                &spec,
                move |prog| {
                    if throttle.should_emit(prog.downloaded_bytes, prog.total_bytes) {
                        tx_prog.send(AsyncEvent::InstallEvent(InstallStreamEvent::Progress {
                            label: progress_label.clone(),
                            done: prog.downloaded_bytes,
                            total: prog.total_bytes,
                        }));
                    }
                },
            )
            .await
            {
                Ok(h) => h,
                Err(err) => {
                    tx.send(AsyncEvent::InstallEvent(InstallStreamEvent::Failed(
                        format!("Failed to download {}: {err}", file.filename),
                    )));
                    return;
                }
            };

            let record = InstanceProject {
                id: 0,
                instance_id: instance.id.clone(),
                modrinth_project_id: ver.project_id.clone(),
                modrinth_version_id: ver.id.clone(),
                project_type: project_type.as_query_str().unwrap_or("mod").to_string(),
                file_name: file.filename.clone(),
                enabled: true,
                rel_path: Some(rel_path),
                sha1: Some(hashes.0),
                sha512: Some(hashes.1),
                file_size: Some(file.size as i64),
                is_dependency: is_dep,
                installed_at: None,
            };

            if let Err(err) = db.upsert_instance_project(&record).await {
                tx.send(AsyncEvent::InstallEvent(InstallStreamEvent::Failed(
                    format!("Failed to record {} in database: {err}", file.filename),
                )));
                return;
            }

            installed_count += 1;
        }

        tx.send(AsyncEvent::InstallEvent(InstallStreamEvent::Finished(
            format!(
                "Installed {installed_count} file(s) into '{}'.",
                instance.name
            ),
        )));
    });
}

pub fn spawn_update_all(
    rt: &Handle,
    api: ModrinthClient,
    db: Database,
    paths: AppPaths,
    instance: Instance,
    jobs: Vec<(InstanceProject, ProjectVersion)>,
    tx: UiSender,
) {
    rt.spawn(async move {
        let total = jobs.len();
        let loader = Loader::from_str_lossy(&instance.loader);
        let mut updated = 0usize;

        for (old, new_ver) in jobs {
            let Some(file) = new_ver.primary_file().cloned() else {
                tx.send(AsyncEvent::InstallEvent(InstallStreamEvent::Failed(
                    format!("No downloadable update for {}.", old.file_name),
                )));
                return;
            };
            let project_type = ProjectType::from_str_lossy(&old.project_type);
            let subdir = project_type.install_subdir();
            let target_dir = if subdir.is_empty() {
                PathBuf::from(&instance.path)
            } else {
                PathBuf::from(&instance.path).join(subdir)
            };
            if let Err(err) = tokio::fs::create_dir_all(&target_dir).await {
                tx.send(AsyncEvent::InstallEvent(InstallStreamEvent::Failed(
                    format!("Failed to create folder '{}': {err}", target_dir.display()),
                )));
                return;
            }

            let root = Path::new(&instance.path);
            let (base, dest) = match resolve_project_disk_path(root, &old).and_then(|base| {
                project_destination(root, &target_dir, &file.filename, old.enabled)
                    .map(|dest| (base, dest))
            }) {
                Ok(paths) => paths,
                Err(err) => {
                    tx.send(AsyncEvent::InstallEvent(InstallStreamEvent::Failed(err)));
                    return;
                }
            };
            let previous = disabled_toggle_paths(&base, old.enabled).1;
            if previous != dest && dest.exists() {
                tx.send(AsyncEvent::InstallEvent(InstallStreamEvent::Failed(
                    format!("Update destination already exists: {}", dest.display()),
                )));
                return;
            }
            let moved = previous != dest;
            let rel_path = if subdir.is_empty() {
                file.filename.clone()
            } else {
                format!("{subdir}/{}", file.filename)
            };

            let spec = DownloadSpec {
                url: file.url.clone(),
                fallback_urls: Vec::new(),
                dest,
                expected_sha1: file.hashes.sha1.clone(),
                expected_sha512: file.hashes.sha512.clone(),
                expected_size: Some(file.size),
                label: file.filename.clone(),
                download_meta: Some(DownloadMeta {
                    reason: DownloadReason::Update,
                    game_version: instance.mc_version.clone(),
                    loader: loader.as_str().to_string(),
                    dependent_on: None,
                }),
            };

            tx.send(AsyncEvent::InstallEvent(InstallStreamEvent::Status(
                format!("Updating {} ({}/{total})...", file.filename, updated + 1),
            )));

            let mut throttle = ProgressThrottle::new(Duration::from_millis(50));
            let tx_prog = tx.clone();
            let label = file.filename.clone();
            let hashes = match download_file_verified(
                api.http_client(),
                &paths.staging_dir,
                &spec,
                move |prog| {
                    if throttle.should_emit(prog.downloaded_bytes, prog.total_bytes) {
                        tx_prog.send(AsyncEvent::InstallEvent(InstallStreamEvent::Progress {
                            label: label.clone(),
                            done: prog.downloaded_bytes,
                            total: prog.total_bytes,
                        }));
                    }
                },
            )
            .await
            {
                Ok(h) => h,
                Err(err) => {
                    tx.send(AsyncEvent::InstallEvent(InstallStreamEvent::Failed(
                        format!("Failed to update {}: {err}", file.filename),
                    )));
                    return;
                }
            };

            let record = InstanceProject {
                id: 0,
                instance_id: instance.id.clone(),
                modrinth_project_id: new_ver.project_id.clone(),
                modrinth_version_id: new_ver.id.clone(),
                project_type: old.project_type.clone(),
                file_name: file.filename.clone(),
                enabled: old.enabled,
                rel_path: Some(rel_path),
                sha1: Some(hashes.0),
                sha512: Some(hashes.1),
                file_size: Some(file.size as i64),
                is_dependency: old.is_dependency,
                installed_at: None,
            };

            if let Err(err) = db.upsert_instance_project(&record).await {
                tx.send(AsyncEvent::InstallEvent(InstallStreamEvent::Failed(
                    format!("Failed to record update {}: {err}", file.filename),
                )));
                return;
            }

            if moved
                && let Err(err) = tokio::fs::remove_file(&previous).await
                && err.kind() != std::io::ErrorKind::NotFound
            {
                tx.send(AsyncEvent::InstallEvent(InstallStreamEvent::Failed(
                    format!("Could not remove {}: {err}", previous.display()),
                )));
                return;
            }
            if old.file_name != file.filename
                && let Err(err) = db.remove_instance_project(old.id).await
            {
                tx.send(AsyncEvent::InstallEvent(InstallStreamEvent::Failed(
                    format!("Could not remove old update record: {err}"),
                )));
                return;
            }

            updated += 1;
        }

        tx.send(AsyncEvent::InstallEvent(InstallStreamEvent::Finished(
            format!("Updated {updated} item(s) in '{}'.", instance.name),
        )));
    });
}

pub fn spawn_save_instance_name(
    rt: &Handle,
    db: Database,
    instance_id: String,
    new_name: String,
    tx: UiSender,
) {
    rt.spawn(async move {
        let res = db
            .rename_instance(&instance_id, &new_name)
            .await
            .map(|()| format!("Renamed instance to '{}'.", new_name.trim()))
            .map_err(|e| e.to_string());
        tx.send(AsyncEvent::InstanceNameSaved(res));
    });
}

pub fn spawn_save_instance_icon(
    rt: &Handle,
    db: Database,
    icons_dir: PathBuf,
    instance_id: String,
    src_path: Option<PathBuf>,
    tx: UiSender,
) {
    rt.spawn(async move {
        let res = async {
            match src_path {
                Some(src) => {
                    let ext = src.extension().and_then(|e| e.to_str()).unwrap_or("png");
                    let _ = tokio::fs::create_dir_all(&icons_dir).await;
                    let dst = icons_dir.join(format!("instance-{instance_id}.{ext}"));
                    tokio::fs::copy(&src, &dst)
                        .await
                        .map_err(|e| format!("Failed to copy icon: {e}"))?;
                    let dst_str = dst.to_string_lossy().to_string();
                    db.update_instance_icon(&instance_id, Some(&dst_str))
                        .await
                        .map_err(|e| e.to_string())?;
                    Ok("Updated instance icon.".to_string())
                }
                None => {
                    db.update_instance_icon(&instance_id, None)
                        .await
                        .map_err(|e| e.to_string())?;
                    Ok("Cleared instance icon.".to_string())
                }
            }
        }
        .await;
        tx.send(AsyncEvent::InstanceIconSaved {
            instance_id,
            result: res,
        });
    });
}

pub fn spawn_save_instance_version(
    rt: &Handle,
    db: Database,
    instance_id: String,
    mc_version: String,
    loader: Loader,
    loader_version: Option<String>,
    tx: UiSender,
) {
    rt.spawn(async move {
        let res = db
            .update_instance_version(
                &instance_id,
                &mc_version,
                loader.as_str(),
                loader_version.as_deref(),
            )
            .await
            .map(|()| {
                let label = match loader_version.as_deref() {
                    Some(v) if !v.is_empty() => format!("{} {v}", loader.display_name()),
                    _ => loader.display_name().to_string(),
                };
                format!("Updated instance to MC {mc_version} ({label}).")
            })
            .map_err(|e| e.to_string());
        tx.send(AsyncEvent::InstanceVersionSaved(res));
    });
}

pub fn spawn_save_overrides(
    rt: &Handle,
    db: Database,
    instance_id: String,
    overrides: InstanceOverrides,
    tx: UiSender,
) {
    rt.spawn(async move {
        let res = db
            .update_instance_overrides(&instance_id, &overrides)
            .await
            .map(|()| "Saved instance overrides.".to_string())
            .map_err(|e| e.to_string());
        tx.send(AsyncEvent::InstanceOverridesSaved(res));
    });
}

fn dir_matches_instance(
    dir_name: &str,
    mc_version: &str,
    loader: &str,
    loader_ver: Option<&str>,
) -> bool {
    if !dir_name.contains(mc_version) {
        return false;
    }
    let loader_lc = loader.trim().to_ascii_lowercase();
    let dir_lc = dir_name.to_ascii_lowercase();
    if loader_lc == "vanilla" || loader_lc.is_empty() {
        return dir_name == mc_version;
    }
    if let Some(lv) = loader_ver.filter(|s| !s.is_empty()) {
        dir_lc.contains(&lv.to_ascii_lowercase())
    } else {
        dir_lc.contains(&loader_lc)
    }
}

pub fn spawn_repair_instance(rt: &Handle, paths: AppPaths, instance: Instance, tx: UiSender) {
    rt.spawn(async move {
        let mut removed = 0usize;
        for (root, stamp_name) in [
            (&paths.versions_dir, ".verified"),
            (&paths.natives_dir, ".extracted"),
        ] {
            let Ok(mut entries) = tokio::fs::read_dir(root).await else {
                continue;
            };
            while let Ok(Some(entry)) = entries.next_entry().await {
                let name = entry.file_name().to_string_lossy().to_string();
                if dir_matches_instance(
                    &name,
                    &instance.mc_version,
                    &instance.loader,
                    instance.loader_version.as_deref(),
                ) {
                    let stamp = entry.path().join(stamp_name);
                    if tokio::fs::remove_file(&stamp).await.is_ok() {
                        removed += 1;
                    }
                }
            }
        }
        tx.send(AsyncEvent::InstanceRepaired(Ok(if removed > 0 {
            format!(
                "Cleared {removed} verification stamp(s). Next launch of '{}' will re-verify files.",
                instance.name
            )
        } else {
            format!(
                "No cached stamps found for '{}'. Next launch will verify all game files.",
                instance.name
            )
        })));
    });
}

pub fn spawn_create_offline_account(rt: &Handle, db: Database, username: String, tx: UiSender) {
    rt.spawn(async move {
        let res = create_offline_account(&db, &username)
            .await
            .map(Box::new)
            .map_err(|e| e.to_string());
        tx.send(AsyncEvent::OfflineAccountCreated(res));
    });
}

pub fn spawn_set_active_account(rt: &Handle, db: Database, uuid: String, tx: UiSender) {
    rt.spawn(async move {
        let res = db
            .set_active_minecraft_user(&uuid)
            .await
            .map(|()| "Active account updated.".to_string())
            .map_err(|e| e.to_string());
        tx.send(AsyncEvent::AccountActionCompleted(res));
    });
}

pub fn spawn_remove_account(rt: &Handle, db: Database, uuid: String, tx: UiSender) {
    rt.spawn(async move {
        let res = db
            .delete_minecraft_user(&uuid)
            .await
            .map(|()| "Account removed.".to_string())
            .map_err(|e| e.to_string());
        tx.send(AsyncEvent::AccountActionCompleted(res));
    });
}

pub fn spawn_detect_java(rt: &Handle, db: Database, java_versions_dir: PathBuf, tx: UiSender) {
    rt.spawn(async move {
        let res = async {
            let detected = tokio::task::spawn_blocking(move || {
                detect_java_installations(&[java_versions_dir])
            })
            .await
            .map_err(|e| e.to_string())?;
            for java in &detected {
                let rec = JavaVersionRecord {
                    major_version: i64::from(java.major_version),
                    full_version: java.version.clone(),
                    architecture: java.architecture.clone(),
                    path: java.executable.to_string_lossy().to_string(),
                    source: java.source.clone(),
                };
                db.upsert_java_version(&rec)
                    .await
                    .map_err(|e| e.to_string())?;
            }
            db.list_java_versions().await.map_err(|e| e.to_string())
        }
        .await;
        tx.send(AsyncEvent::JavaDetected(res));
    });
}

pub fn spawn_probe_custom_java(rt: &Handle, db: Database, raw_path: PathBuf, tx: UiSender) {
    rt.spawn(async move {
        let res = async {
            let display = raw_path.display().to_string();
            let found =
                tokio::task::spawn_blocking(move || probe_java_path_or_dir(&raw_path, "custom"))
                    .await
                    .map_err(|e| e.to_string())?;
            if found.is_empty() {
                return Err(format!("No valid Java runtime found at '{display}'."));
            }
            let count = found.len();
            for java in &found {
                let rec = JavaVersionRecord {
                    major_version: i64::from(java.major_version),
                    full_version: java.version.clone(),
                    architecture: java.architecture.clone(),
                    path: java.executable.to_string_lossy().to_string(),
                    source: java.source.clone(),
                };
                db.upsert_java_version(&rec)
                    .await
                    .map_err(|e| e.to_string())?;
            }
            let list = db.list_java_versions().await.map_err(|e| e.to_string())?;
            Ok((count, list))
        }
        .await;
        tx.send(AsyncEvent::CustomJavaAdded(res));
    });
}

pub fn spawn_remove_java(rt: &Handle, db: Database, major: i64, tx: UiSender) {
    rt.spawn(async move {
        let res = async {
            db.delete_java_version(major)
                .await
                .map_err(|e| e.to_string())?;
            db.list_java_versions().await.map_err(|e| e.to_string())
        }
        .await;
        tx.send(AsyncEvent::JavaRemoved(res));
    });
}

pub fn spawn_install_zulu(
    rt: &Handle,
    api: ModrinthClient,
    paths: AppPaths,
    db: Database,
    major: u32,
    tx: UiSender,
) {
    rt.spawn(async move {
        let tx_prog = tx.clone();
        let throttle = std::sync::Arc::new(std::sync::Mutex::new(ProgressThrottle::new(
            Duration::from_millis(50),
        )));
        let result = install_azul_zulu(api.http_client(), &paths, major, move |done, total| {
            let emit = throttle
                .lock()
                .map(|mut t| t.should_emit(done, total))
                .unwrap_or(false);
            if emit {
                tx_prog.send(AsyncEvent::JavaInstallStreamEvent(
                    JavaInstallEvent::Progress { major, done, total },
                ));
            }
        })
        .await;

        match result {
            Ok(java) => {
                let rec = JavaVersionRecord {
                    major_version: i64::from(java.major_version),
                    full_version: java.version,
                    architecture: java.architecture,
                    path: java.executable.to_string_lossy().to_string(),
                    source: java.source,
                };
                if let Err(err) = db.upsert_java_version(&rec).await {
                    tx.send(AsyncEvent::JavaInstallStreamEvent(
                        JavaInstallEvent::Failed(format!(
                            "Java installed but registration failed: {err}"
                        )),
                    ));
                    return;
                }
                tx.send(AsyncEvent::JavaInstallStreamEvent(
                    JavaInstallEvent::Finished(Box::new(rec)),
                ));
            }
            Err(err) => tx.send(AsyncEvent::JavaInstallStreamEvent(
                JavaInstallEvent::Failed(format!("Zulu Java {major} install failed: {err}")),
            )),
        }
    });
}

pub fn spawn_save_theme(rt: &Handle, db: Database, theme_key: String, label: String, tx: UiSender) {
    rt.spawn(async move {
        let res = db
            .set_theme(&theme_key)
            .await
            .map(|()| format!("Switched theme to {label}."))
            .map_err(|e| e.to_string());
        tx.send(AsyncEvent::SettingSaved(res));
    });
}

pub fn spawn_save_close_on_launch(rt: &Handle, db: Database, enabled: bool, tx: UiSender) {
    rt.spawn(async move {
        let res = db
            .set_close_on_launch(enabled)
            .await
            .map(|()| {
                if enabled {
                    "Launcher will close when Minecraft starts.".to_string()
                } else {
                    "Launcher will stay open while playing.".to_string()
                }
            })
            .map_err(|e| e.to_string());
        tx.send(AsyncEvent::SettingSaved(res));
    });
}

pub fn spawn_save_launch_defaults(
    rt: &Handle,
    db: Database,
    max_mb: u32,
    res_w: u32,
    res_h: u32,
    jvm_args: String,
    tx: UiSender,
) {
    rt.spawn(async move {
        let res = async {
            db.set_default_max_memory_mb(max_mb)
                .await
                .map_err(|e| e.to_string())?;
            db.set_default_resolution(res_w, res_h)
                .await
                .map_err(|e| e.to_string())?;
            db.set_custom_java_args(&jvm_args)
                .await
                .map_err(|e| e.to_string())?;
            Ok("Saved launch defaults.".to_string())
        }
        .await;
        tx.send(AsyncEvent::LaunchDefaultsSaved(res));
    });
}

pub fn spawn_clear_cache(
    rt: &Handle,
    db: Database,
    icons_dir: PathBuf,
    active_instance_icon_paths: HashSet<PathBuf>,
    tx: UiSender,
) {
    rt.spawn(async move {
        let res = async {
            let db_rows = db.clear_cache().await.map_err(|e| e.to_string())?;
            let mut removed_files = 0u64;
            if let Ok(mut entries) = tokio::fs::read_dir(&icons_dir).await {
                while let Ok(Some(entry)) = entries.next_entry().await {
                    let path = entry.path();
                    let name = entry.file_name().to_string_lossy().to_string();
                    if active_instance_icon_paths.contains(&path) || name.starts_with("instance-") {
                        continue;
                    }
                    if path.is_file() && tokio::fs::remove_file(&path).await.is_ok() {
                        removed_files += 1;
                    }
                }
            }
            Ok(format!(
                "Cleared {db_rows} metadata entr(ies) and {removed_files} cached icon(s)."
            ))
        }
        .await;
        tx.send(AsyncEvent::AppCacheCleared(res));
    });
}

// ---------------------------------------------------------------------------
// Native OS file / folder pickers (non-blocking via rfd::AsyncFileDialog)
// ---------------------------------------------------------------------------

pub fn spawn_pick_instance_icon(rt: &Handle, instance_id: String, tx: UiSender) {
    rt.spawn(async move {
        let path = pick_image_file_dialog()
            .pick_file()
            .await
            .map(|h| h.path().to_path_buf());
        tx.send(AsyncEvent::InstanceIconPicked { instance_id, path });
    });
}

pub fn spawn_pick_override_java(rt: &Handle, tx: UiSender) {
    rt.spawn(async move {
        let path = pick_java_file_dialog()
            .pick_file()
            .await
            .map(|h| h.path().to_path_buf());
        tx.send(AsyncEvent::OverrideJavaFilePicked(path));
    });
}

pub fn spawn_pick_custom_java_file(rt: &Handle, tx: UiSender) {
    rt.spawn(async move {
        let path = pick_java_file_dialog()
            .pick_file()
            .await
            .map(|h| h.path().to_path_buf());
        tx.send(AsyncEvent::CustomJavaFilePicked(path));
    });
}

pub fn spawn_pick_custom_java_folder(rt: &Handle, tx: UiSender) {
    rt.spawn(async move {
        let path = rfd::AsyncFileDialog::new()
            .pick_folder()
            .await
            .map(|h| h.path().to_path_buf());
        tx.send(AsyncEvent::CustomJavaFolderPicked(path));
    });
}
