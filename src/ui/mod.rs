//! Root `eframe` / `egui` (`glow`) application state, event loop, and desktop shell.
//!
//! Architecture:
//! - Strictly event-driven: background Tokio tasks send [`AsyncEvent`]s over an
//!   `std::sync::mpsc` channel and call `egui::Context::request_repaint()`.
//! - Shimmer animation ticks ONLY while a load/install/launch is active (**0% idle CPU**).
//! - Remote project icons are downscaled to `64×64` RGBA before upload and held in a
//!   bounded GPU texture cache.

mod accounts;
mod components;
mod downloads;
mod helpers;
mod icons;
mod instance_detail;
mod instances;
mod locks;
mod overlays;
mod project_detail;
mod search;
mod settings;
mod shell;
mod tasks;
mod theme;
mod types;

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use egui::{
    ColorImage, CornerRadius, Frame, Key, Margin, Panel, Stroke, TextureHandle, TextureOptions,
};
use tokio::runtime::Handle;

use crate::api::ModrinthClient;
use crate::api::meta::MetaClient;
use crate::api::models::{Loader, ProjectDetail, ProjectVersion, SearchResponse};
use crate::db::{AppSettings, Database};
use crate::launcher::LaunchEvent;
use crate::paths::AppPaths;

use helpers::{
    DecodedRgba, clear_texture_cache, insert_texture_lru, open_path_in_os, open_url_in_browser,
};
use overlays::{Notifications, Overlay};
use theme::{AppTheme, Palette};
use types::InstalledMetadata;
use types::Removal;
pub use types::{
    AsyncEvent, InstallStreamEvent, InstanceChoice, JavaInstallEvent, LoaderChoice,
    ProjectTypeChoice, Tab, UiAction, UiSender,
};

const NAV_HISTORY_CAP: usize = 32;
const TOAST_TTL: Duration = Duration::from_secs(5);
/// In-memory TTL for Modrinth search & project detail responses (`3 minutes`).
const DATA_CACHE_TTL: Duration = Duration::from_secs(180);
/// Bounded LRU caps to keep RAM usage minimal.
const SEARCH_CACHE_CAP: usize = 16;
const PROJECT_CACHE_CAP: usize = 16;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct SearchCacheKey {
    query: String,
    project_type: &'static str,
    loader: Option<&'static str>,
    mc_version: Option<String>,
    category: Option<String>,
    sort: &'static str,
    offset: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct ProjectCacheKey {
    project_id: String,
    mc_version: Option<String>,
    loader: Option<&'static str>,
}

fn cache_insert_bounded<K: Eq + std::hash::Hash + Clone, V>(
    map: &mut HashMap<K, V>,
    order: &mut VecDeque<K>,
    cap: usize,
    key: K,
    val: V,
) {
    if let Some(pos) = order.iter().position(|k| k == &key) {
        order.remove(pos);
    }
    order.push_back(key.clone());
    map.insert(key, val);
    while order.len() > cap {
        if let Some(evicted) = order.pop_front() {
            map.remove(&evicted);
        }
    }
}

/// Launches the native `eframe` (`glow` OpenGL) desktop window.
pub fn run(
    rt: Handle,
    db: Database,
    paths: AppPaths,
    api: ModrinthClient,
    meta: MetaClient,
    initial_settings: AppSettings,
    sessions: Vec<crate::db::ProcessRecord>,
) -> eframe::Result<()> {
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("RustRinth — Native Minecraft Launcher")
        .with_inner_size([1260.0, 800.0])
        .with_min_inner_size([960.0, 620.0])
        .with_decorations(false);

    if let Some(icon) = icons::window_icon_data() {
        viewport = viewport.with_icon(icon);
    }

    let options = eframe::NativeOptions {
        renderer: eframe::Renderer::Glow,
        viewport,
        ..Default::default()
    };

    eframe::run_native(
        "rustrinth",
        options,
        Box::new(move |cc| {
            let has_fluent_icons = theme::install_fonts(&cc.egui_ctx);
            let active_theme = AppTheme::from_str_lossy(&initial_settings.theme);
            theme::apply_theme(&cc.egui_ctx, active_theme);

            Ok(Box::new(RustRinthApp::new(
                cc.egui_ctx.clone(),
                rt,
                db,
                paths,
                api,
                meta,
                initial_settings,
                sessions,
                has_fluent_icons,
            )))
        }),
    )
}

pub struct RustRinthApp {
    rt: Handle,
    db: Database,
    paths: AppPaths,
    api: ModrinthClient,
    meta: MetaClient,
    sender: UiSender,
    rx: mpsc::Receiver<AsyncEvent>,
    has_fluent_icons: bool,

    active_tab: Tab,
    nav_back: Vec<Tab>,
    nav_forward: Vec<Tab>,
    sidebar_open: bool,

    instances: instances::InstancesState,
    instance_detail: instance_detail::InstanceDetailState,
    search: search::SearchState,
    project_detail: project_detail::ProjectDetailState,
    accounts: accounts::AccountsState,
    settings: settings::SettingsState,
    download_job: downloads::DownloadJobState,
    install_target: Option<String>,
    writing: bool,
    process_times: HashMap<u32, i64>,

    /// Per-instance retained stdout/stderr logs for running instances (capped at `MAX_LOG_LINES`).
    instance_logs: HashMap<String, VecDeque<String>>,
    /// Bounded 32-entry GPU texture LRU for `64×64` remote project icons.
    icon_cache: HashMap<String, TextureHandle>,
    icon_order: VecDeque<String>,
    icon_failures: HashMap<String, Instant>,
    installed_metadata: InstalledMetadata,
    installed_metadata_pending: bool,
    installed_metadata_retry_after: Option<Instant>,
    /// Dedicated GPU textures for `96×96` local custom instance icons.
    instance_icons: HashMap<String, TextureHandle>,
    icon_inflight: HashSet<String>,
    /// Bounded 3-minute in-memory cache for Discover search responses.
    search_cache: HashMap<SearchCacheKey, (Instant, SearchResponse)>,
    search_cache_order: VecDeque<SearchCacheKey>,
    pending_search_key: Option<(u64, SearchCacheKey)>,
    /// Bounded 3-minute in-memory cache for Project Detail & version lists.
    project_cache: HashMap<ProjectCacheKey, (Instant, ProjectDetail, Vec<ProjectVersion>)>,
    project_cache_order: VecDeque<ProjectCacheKey>,
    pending_project_key: Option<ProjectCacheKey>,

    search_generation: u64,
    toast: Option<(String, Instant)>,
    history: Notifications,
    overlay: Overlay,
    shimmer_phase: f32,
}

impl RustRinthApp {
    #[allow(clippy::too_many_arguments)]
    fn new(
        ctx: egui::Context,
        rt: Handle,
        db: Database,
        paths: AppPaths,
        api: ModrinthClient,
        meta: MetaClient,
        initial_settings: AppSettings,
        sessions: Vec<crate::db::ProcessRecord>,
        has_fluent_icons: bool,
    ) -> Self {
        let (tx, rx) = mpsc::channel();
        let sender = UiSender::new(tx, ctx);
        let data_dir_str = paths.data_dir.to_string_lossy().to_string();

        tasks::spawn_boot_loads(&rt, db.clone(), meta.clone(), sender.clone());
        let mut instances = instances::InstancesState::default();
        let mut process_times = HashMap::new();
        for record in sessions {
            let pid = record.pid as u32;
            instances
                .running_pids
                .insert(record.instance_id.clone(), pid);
            process_times.insert(pid, record.start_time);
            #[cfg(any(windows, target_os = "linux"))]
            tasks::watch_restored_game(&rt, db.clone(), record, sender.clone());
        }

        Self {
            rt,
            db,
            paths,
            api,
            meta,
            sender,
            rx,
            has_fluent_icons,
            active_tab: Tab::Instances,
            nav_back: Vec::new(),
            nav_forward: Vec::new(),
            sidebar_open: true,
            instances,
            process_times,
            instance_detail: instance_detail::InstanceDetailState::default(),
            search: search::SearchState::default(),
            project_detail: project_detail::ProjectDetailState::default(),
            accounts: accounts::AccountsState::default(),
            settings: settings::SettingsState::new(initial_settings, data_dir_str),
            download_job: downloads::DownloadJobState::default(),
            install_target: None,
            writing: false,
            instance_logs: HashMap::new(),
            icon_cache: HashMap::new(),
            icon_order: VecDeque::new(),
            icon_failures: HashMap::new(),
            installed_metadata: InstalledMetadata::default(),
            installed_metadata_pending: false,
            installed_metadata_retry_after: None,
            instance_icons: HashMap::new(),
            icon_inflight: HashSet::new(),
            search_cache: HashMap::new(),
            search_cache_order: VecDeque::new(),
            pending_search_key: None,
            project_cache: HashMap::new(),
            project_cache_order: VecDeque::new(),
            pending_project_key: None,
            search_generation: 0,
            toast: None,
            history: Notifications::default(),
            overlay: Overlay::Closed,
            shimmer_phase: 0.0,
        }
    }

    fn set_toast(&mut self, msg: impl Into<String>) {
        let message = msg.into();
        let now = Instant::now();
        self.history.record(&message, now);
        self.toast = Some((message, now));
    }

    fn needs_shimmer(&self) -> bool {
        self.search.is_loading
            || self.search.installing_project_id.is_some()
            || self.project_detail.is_loading
            || self.accounts.detecting_java
            || self.accounts.installing_java_major.is_some()
            || self.instances.loading_loader_versions
            || self.instances.is_creating
            || !self.instances.launching_ids.is_empty()
            || self.instance_detail.checking_updates
            || self.download_job.active
    }

    fn navigate_to(&mut self, target: Tab) {
        if self.active_tab != target {
            let prev = std::mem::replace(&mut self.active_tab, target);
            self.nav_back.push(prev);
            if self.nav_back.len() > NAV_HISTORY_CAP {
                let excess = self.nav_back.len() - NAV_HISTORY_CAP;
                self.nav_back.drain(0..excess);
            }
            self.nav_forward.clear();
        }
        self.sync_tab_side_effects();
    }

    fn sync_tab_side_effects(&mut self) {
        match self.active_tab.clone() {
            Tab::Search => {
                self.sidebar_open = true;
                if self.search.results.is_empty() && !self.search.is_loading {
                    self.trigger_search(true, false);
                }
            }
            Tab::InstanceDetail(id) => {
                self.open_instance_detail_state(&id);
            }
            Tab::ProjectDetail(pid)
                if self.project_detail.project_id != pid
                    || self.project_detail.detail.is_none() =>
            {
                self.trigger_project_detail(pid, false);
            }
            _ => {}
        }
    }

    fn open_instance_detail_state(&mut self, id: &str) {
        let Some(inst) = self.instances.items.iter().find(|i| i.id == id).cloned() else {
            self.active_tab = Tab::Instances;
            return;
        };

        let prev_id = self.instance_detail.instance_id.clone();
        if prev_id != id {
            if !prev_id.is_empty()
                && !self.instances.running_pids.contains_key(&prev_id)
                && !self.instances.launching_ids.contains(&prev_id)
            {
                self.instance_logs.remove(&prev_id);
            }
            let hydrated = self.instance_logs.get(id).cloned().unwrap_or_default();
            self.instance_detail.set_logs(hydrated);
            self.instance_detail.crash_report = None;
            self.instance_detail.sub_tab = types::DetailSubTab::Content;
            self.instance_detail.projects.clear();
            self.instance_detail.loading_projects = true;
            self.instance_detail.checking_updates = false;
            self.instance_detail.updates_by_hash.clear();
            self.instance_detail.content_filter.clear();
            self.instance_detail.content_type_filter = types::ContentTypeFilter::All;
        }

        self.instance_detail.instance_id = id.to_string();
        self.instance_detail.load_overrides_from(&inst);
        tasks::spawn_instance_projects(
            &self.rt,
            self.db.clone(),
            id.to_string(),
            self.sender.clone(),
        );
        if self.instance_detail.edit_loader != LoaderChoice::Vanilla {
            self.instance_detail.loading_edit_loader_versions = true;
            tasks::spawn_loader_versions(
                &self.rt,
                self.meta.clone(),
                self.db.clone(),
                self.instance_detail.edit_loader,
                inst.mc_version,
                true,
                self.sender.clone(),
            );
        }
    }

    fn trigger_search(&mut self, reset_offset: bool, force_refresh: bool) {
        self.search.query_due = None;
        if reset_offset {
            self.search.offset = 0;
        }
        let query = self.search.query.trim().to_string();
        let loader = match self.search.project_type {
            ProjectTypeChoice::Mod | ProjectTypeChoice::Modpack => self
                .search
                .loader
                .filter(|l| *l != LoaderChoice::Vanilla)
                .map(LoaderChoice::to_loader),
            _ => None,
        };
        let key = SearchCacheKey {
            query: query.to_ascii_lowercase(),
            project_type: self
                .search
                .project_type
                .to_project_type()
                .as_query_str()
                .unwrap_or("all"),
            loader: loader.as_ref().map(Loader::as_str),
            mc_version: self.search.mc_version.clone(),
            category: self.search.category.clone(),
            sort: self.search.sort.as_api_index(),
            offset: self.search.offset,
        };

        self.search.reset_scroll = true;
        self.search_generation = self.search_generation.wrapping_add(1);
        if !force_refresh
            && let Some((fetched_at, cached)) = self.search_cache.get(&key)
            && fetched_at.elapsed() < DATA_CACHE_TTL
        {
            let response = cached.clone();
            let urls: Vec<String> = response
                .hits
                .iter()
                .filter_map(|h| h.icon_url.clone())
                .collect();
            self.search.is_loading = false;
            self.search.results = response.hits;
            self.search.total_hits = response.total_hits;
            self.search.error = None;
            self.pending_search_key = None;
            self.queue_icons(urls);
            return;
        }

        if force_refresh {
            self.search_cache.remove(&key);
        }

        let generation = self.search_generation;
        self.pending_search_key = Some((generation, key));
        self.search.is_loading = true;
        self.search.error = None;

        tasks::spawn_search(
            &self.rt,
            self.api.clone(),
            query,
            self.search.project_type.to_project_type(),
            loader,
            self.search.mc_version.clone(),
            self.search.category.clone(),
            self.search.sort,
            self.search.offset,
            search::SEARCH_PAGE_SIZE,
            generation,
            self.sender.clone(),
        );
    }

    fn trigger_project_detail(&mut self, project_id: String, force_refresh: bool) {
        self.project_detail.project_id = project_id.clone();
        self.project_detail.detail = None;
        self.project_detail.versions.clear();
        self.project_detail.error = None;
        self.project_detail.sub_tab = types::ProjectDetailSubTab::Overview;
        self.project_detail.version_channel = types::VersionChannelFilter::All;

        let target_inst = self
            .search
            .target_instance_id
            .as_deref()
            .and_then(|id| self.instances.items.iter().find(|i| i.id == id))
            .cloned();

        let eff_mc = target_inst
            .as_ref()
            .map(|i| i.mc_version.clone())
            .or_else(|| self.search.mc_version.clone());
        let eff_loader = target_inst
            .as_ref()
            .map(|i| i.loader.as_str())
            .or_else(|| self.search.loader.map(|l| l.to_loader().as_str()));
        let key = ProjectCacheKey {
            project_id: project_id.clone(),
            mc_version: eff_mc,
            loader: eff_loader.and_then(|s| match s.to_ascii_lowercase().as_str() {
                "fabric" => Some("fabric"),
                "quilt" => Some("quilt"),
                "forge" => Some("forge"),
                "neoforge" => Some("neoforge"),
                _ => None,
            }),
        };

        if !force_refresh
            && let Some((fetched_at, detail, versions)) = self.project_cache.get(&key)
            && fetched_at.elapsed() < DATA_CACHE_TTL
        {
            let detail = detail.clone();
            let versions = versions.clone();
            let icon_url = detail.icon_url.clone();
            self.project_detail.is_loading = false;
            self.project_detail.detail = Some(detail);
            self.project_detail.versions = versions;
            self.project_detail.error = None;
            self.pending_project_key = None;
            if let Some(url) = icon_url {
                self.queue_icons([url]);
            }
            return;
        }

        if force_refresh {
            self.project_cache.remove(&key);
        }

        self.pending_project_key = Some(key);
        self.project_detail.is_loading = true;

        tasks::spawn_project_detail(
            &self.rt,
            self.api.clone(),
            project_id,
            target_inst,
            self.search.mc_version.clone(),
            self.search.loader,
            self.sender.clone(),
        );
    }

    fn queue_icons(&mut self, urls: impl IntoIterator<Item = String>) {
        let now = Instant::now();
        self.icon_failures
            .retain(|_, retry_after| *retry_after > now);
        for url in urls {
            if url.is_empty()
                || self.icon_cache.contains_key(&url)
                || self.icon_inflight.contains(&url)
                || self.icon_failures.contains_key(&url)
            {
                continue;
            }
            self.icon_inflight.insert(url.clone());
            tasks::spawn_icon_download(
                &self.rt,
                self.api.clone(),
                self.paths.icons_dir.clone(),
                url,
                self.sender.clone(),
            );
        }
    }

    fn queue_content_icons(&mut self, ids: Vec<String>) {
        let mut urls = Vec::new();
        for id in ids {
            if let Some(Some(project)) = self.installed_metadata.projects.get(&id) {
                urls.extend(project.icon_url.iter().cloned());
                if let Some(creator) = &project.creator {
                    urls.extend(creator.avatar_url.iter().cloned());
                }
            }
        }
        self.queue_icons(urls);
    }

    fn request_installed_metadata(&mut self) {
        if self.installed_metadata_pending
            || self
                .installed_metadata_retry_after
                .is_some_and(|time| time > Instant::now())
            || !matches!(self.active_tab, Tab::InstanceDetail(_))
        {
            return;
        }
        fn missing<'a, T>(
            ids: impl Iterator<Item = &'a str>,
            cache: &HashMap<String, Option<T>>,
        ) -> Vec<String> {
            let mut seen = HashSet::new();
            ids.filter(|&id| !id.trim().is_empty() && !cache.contains_key(id) && seen.insert(id))
                .take(30)
                .map(str::to_owned)
                .collect()
        }
        let rows = &self.instance_detail.projects;
        let project_ids = missing(
            rows.iter().map(|row| row.modrinth_project_id.as_str()),
            &self.installed_metadata.projects,
        );
        let version_ids = missing(
            rows.iter().map(|row| row.modrinth_version_id.as_str()),
            &self.installed_metadata.versions,
        );
        if !project_ids.is_empty() || !version_ids.is_empty() {
            self.installed_metadata_pending = true;
            tasks::spawn_installed_metadata(
                &self.rt,
                self.api.clone(),
                project_ids,
                version_ids,
                self.sender.clone(),
            );
        }
    }

    fn sync_instance_icons(&mut self) {
        let valid_ids: HashSet<&str> = self
            .instances
            .items
            .iter()
            .filter(|i| i.icon_path.as_deref().is_some_and(|p| !p.trim().is_empty()))
            .map(|i| i.id.as_str())
            .collect();
        self.instance_icons
            .retain(|id, _| valid_ids.contains(id.as_str()));

        for inst in &self.instances.items {
            let Some(path) = inst
                .icon_path
                .as_deref()
                .filter(|p| !p.trim().is_empty())
                .map(PathBuf::from)
            else {
                continue;
            };
            if self.instance_icons.contains_key(&inst.id) {
                continue;
            }
            let inflight_key = format!("inst://{}", inst.id);
            if !self.icon_inflight.insert(inflight_key) {
                continue;
            }
            tasks::spawn_instance_icon_load(&self.rt, inst.id.clone(), path, self.sender.clone());
        }
    }

    fn handle_keyboard_shortcuts(&mut self, ctx: &egui::Context) {
        if self.instances.create_modal_open
            || self.instances.confirm_delete_id.is_some()
            || !matches!(self.overlay, Overlay::Closed)
        {
            return;
        }
        let shortcut = |key| ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, key));
        if shortcut(Key::K) {
            self.overlay = Overlay::Quick(Default::default());
        } else if shortcut(Key::J) {
            self.overlay = Overlay::History;
            self.toast = None;
        } else if shortcut(Key::N) {
            self.instances.create_modal_open = true;
        } else if shortcut(Key::Num1) {
            self.navigate_to(Tab::Instances);
        } else if shortcut(Key::Comma) {
            self.navigate_to(Tab::Settings);
        } else if shortcut(Key::F) {
            self.navigate_to(Tab::Search);
            self.search.focus_query = true;
        } else if shortcut(Key::B) {
            self.sidebar_open = !self.sidebar_open;
        } else if self.toast.is_some()
            && !ctx.egui_wants_keyboard_input()
            && ctx.input(|i| i.key_pressed(Key::Escape))
        {
            self.toast = None;
        }

        let go_back = ctx.input(|i| i.modifiers.alt && i.key_pressed(Key::ArrowLeft));
        if go_back && !self.nav_back.is_empty() {
            let prev = self.nav_back.pop().unwrap();
            let cur = std::mem::replace(&mut self.active_tab, prev);
            self.nav_forward.push(cur);
            self.sync_tab_side_effects();
        }

        let go_forward = ctx.input(|i| i.modifiers.alt && i.key_pressed(Key::ArrowRight));
        if go_forward && !self.nav_forward.is_empty() {
            let next = self.nav_forward.pop().unwrap();
            let cur = std::mem::replace(&mut self.active_tab, next);
            self.nav_back.push(cur);
            self.sync_tab_side_effects();
        }
    }

    fn drain_async_events(&mut self, ctx: &egui::Context) {
        while let Ok(event) = self.rx.try_recv() {
            self.handle_async_event(ctx, event);
        }
    }

    fn upload_texture(ctx: &egui::Context, name: String, decoded: DecodedRgba) -> TextureHandle {
        let img = ColorImage::from_rgba_unmultiplied(
            [decoded.width as usize, decoded.height as usize],
            &decoded.pixels,
        );
        ctx.load_texture(name, img, TextureOptions::LINEAR)
    }

    fn handle_async_event(&mut self, ctx: &egui::Context, event: AsyncEvent) {
        if locks::write_finished(&event) {
            self.writing = false;
        }
        match event {
            AsyncEvent::InstancesLoaded(res) => match res {
                Ok(list) => {
                    if self.search.target_instance_id.is_none()
                        && let Some(first) = list.first()
                    {
                        self.search.target_instance_id = Some(first.id.clone());
                    }
                    self.instances.items = list;
                    self.sync_instance_icons();
                    if let Some(target_id) = self.search.target_instance_id.clone() {
                        tasks::spawn_target_installed(
                            &self.rt,
                            self.db.clone(),
                            target_id,
                            self.sender.clone(),
                        );
                    }
                }
                Err(err) => self.set_toast(format!("Failed to load instances: {err}")),
            },
            AsyncEvent::AccountsLoaded(res) => match res {
                Ok(users) => self.accounts.users = users,
                Err(err) => self.set_toast(format!("Failed to load accounts: {err}")),
            },
            AsyncEvent::JavaVersionsLoaded(res) => match res {
                Ok(list) => self.accounts.java_versions = list,
                Err(err) => self.set_toast(format!("Failed to load Java runtimes: {err}")),
            },
            AsyncEvent::McCatalogLoaded(res) => match res {
                Ok(versions) => {
                    if self.instances.new_mc_version.is_none()
                        && let Some(first) = versions.first()
                    {
                        self.instances.new_mc_version = Some(first.clone());
                    }
                    self.instances.mc_versions = versions;
                }
                Err(err) => self.set_toast(format!("Failed to load Minecraft versions: {err}")),
            },
            AsyncEvent::IconDecoded { url, result } => {
                self.icon_inflight.remove(&url);
                if self.icon_inflight.is_empty() {
                    self.icon_inflight.shrink_to_fit();
                }
                if let Ok(decoded) = result {
                    let handle = Self::upload_texture(ctx, format!("icon:{url}"), *decoded);
                    insert_texture_lru(&mut self.icon_cache, &mut self.icon_order, url, handle);
                } else {
                    self.icon_failures
                        .insert(url, Instant::now() + Duration::from_secs(30));
                }
            }
            AsyncEvent::InstalledMetadataLoaded(batch) => {
                self.installed_metadata_pending = false;
                fn merge<T>(
                    cache: &mut HashMap<String, Option<T>>,
                    ids: Vec<String>,
                    result: Result<HashMap<String, T>, String>,
                ) -> bool {
                    match result {
                        Ok(mut entries) => {
                            for id in ids {
                                let value = entries.remove(&id);
                                cache.insert(id, value);
                            }
                            true
                        }
                        Err(err) => {
                            tracing::debug!(%err, "Could not load installed content metadata");
                            false
                        }
                    }
                }
                let projects_ok = merge(
                    &mut self.installed_metadata.projects,
                    batch.project_ids,
                    batch.projects,
                );
                let versions_ok = merge(
                    &mut self.installed_metadata.versions,
                    batch.version_ids,
                    batch.versions,
                );
                self.installed_metadata_retry_after = (!(projects_ok && versions_ok))
                    .then(|| Instant::now() + Duration::from_secs(30));
                self.request_installed_metadata();
            }
            AsyncEvent::InstanceIconDecoded {
                instance_id,
                result,
            } => {
                self.icon_inflight.remove(&format!("inst://{instance_id}"));
                if let Ok(decoded) = result {
                    let handle =
                        Self::upload_texture(ctx, format!("inst-icon:{instance_id}"), *decoded);
                    self.instance_icons.insert(instance_id, handle);
                }
            }

            AsyncEvent::LoaderVersionsLoaded(res) => {
                self.instances.loading_loader_versions = false;
                match res {
                    Ok(list) => {
                        self.instances.new_loader_version = list.first().cloned();
                        self.instances.new_loader_versions = list;
                    }
                    Err(err) => self.set_toast(format!("Failed to fetch loader versions: {err}")),
                }
            }
            AsyncEvent::EditLoaderVersionsLoaded(res) => {
                self.instance_detail.loading_edit_loader_versions = false;
                match res {
                    Ok(list) => {
                        let keep = self
                            .instance_detail
                            .edit_loader_version
                            .as_ref()
                            .is_some_and(|c| list.contains(c));
                        if !keep {
                            self.instance_detail.edit_loader_version = list.first().cloned();
                        }
                        self.instance_detail.edit_loader_versions = list;
                    }
                    Err(err) => self.set_toast(format!("Failed to fetch loader versions: {err}")),
                }
            }
            AsyncEvent::InstanceCreated(res) => {
                self.instances.is_creating = false;
                match res {
                    Ok(inst) => {
                        self.set_toast(format!("Created instance '{}'.", inst.name));
                        self.instances.new_name.clear();
                        self.instances.create_modal_open = false;
                        self.search.target_instance_id = Some(inst.id);
                        self.search.installed_project_ids.clear();
                        self.search.installed_version_ids.clear();
                        tasks::spawn_refresh_instances(
                            &self.rt,
                            self.db.clone(),
                            self.sender.clone(),
                        );
                    }
                    Err(err) => self.set_toast(format!("Failed to create instance: {err}")),
                }
            }
            AsyncEvent::InstanceDeleted(res) => match res {
                Ok(deleted_id) => {
                    self.instances.items.retain(|inst| inst.id != deleted_id);
                    self.instance_logs.remove(&deleted_id);
                    self.instance_icons.remove(&deleted_id);
                    if self.search.target_instance_id.as_deref() == Some(deleted_id.as_str()) {
                        self.search.target_instance_id = None;
                        self.search.installed_project_ids.clear();
                        self.search.installed_version_ids.clear();
                    }
                    self.nav_back
                        .retain(|t| !matches!(t, Tab::InstanceDetail(id) if id == &deleted_id));
                    self.nav_forward
                        .retain(|t| !matches!(t, Tab::InstanceDetail(id) if id == &deleted_id));
                    if matches!(&self.active_tab, Tab::InstanceDetail(id) if id == &deleted_id) {
                        self.active_tab = Tab::Instances;
                    }
                    self.set_toast("Instance deleted.");
                    tasks::spawn_refresh_instances(&self.rt, self.db.clone(), self.sender.clone());
                }
                Err(err) => self.set_toast(format!("Delete failed: {err}")),
            },

            AsyncEvent::LaunchAuthReady {
                instance_id,
                result,
            } => {
                if !self.instances.launching_ids.contains(&instance_id) {
                    return;
                }
                let session = match result {
                    Ok(s) => s,
                    Err(err) => {
                        self.instances.launching_ids.remove(&instance_id);
                        self.download_job.finish(false, &err);
                        self.set_toast(format!("Cannot launch: {err}"));
                        self.navigate_to(Tab::Accounts);
                        return;
                    }
                };
                let Some(instance) = self
                    .instances
                    .items
                    .iter()
                    .find(|i| i.id == instance_id)
                    .cloned()
                else {
                    self.instances.launching_ids.remove(&instance_id);
                    self.download_job
                        .finish(false, "Instance no longer exists.");
                    self.set_toast("Instance no longer exists.");
                    return;
                };

                self.instance_logs
                    .insert(instance_id.clone(), VecDeque::new());
                if self.instance_detail.instance_id == instance_id {
                    self.instance_detail.clear_logs();
                }
                self.download_job
                    .start(format!("Launching {}", instance.name), "Starting...");

                tasks::spawn_launch_instance(
                    &self.rt,
                    self.db.clone(),
                    self.paths.clone(),
                    self.api.clone(),
                    self.meta.clone(),
                    instance,
                    session,
                    self.settings.close_on_launch,
                    self.sender.clone(),
                );
            }
            AsyncEvent::LaunchStreamEvent { instance_id, event } => {
                let is_active = self.instance_detail.instance_id == instance_id;
                let launching = self.instances.launching_ids.contains(&instance_id);
                match event {
                    LaunchEvent::Status(msg) => {
                        if launching {
                            self.download_job.set_status(msg.clone());
                        }
                        let line = format!("[status] {msg}");
                        let buf = self.instance_logs.entry(instance_id).or_default();
                        if buf.len() >= instance_detail::MAX_LOG_LINES {
                            buf.pop_front();
                        }
                        buf.push_back(line.clone());
                        if is_active {
                            self.instance_detail.push_log(line);
                        }
                    }
                    LaunchEvent::Progress { label, done, total } => {
                        if launching {
                            self.download_job.set_bytes(label, done, total);
                        }
                    }
                    LaunchEvent::FileProgress { label, done, total } => {
                        if launching {
                            self.download_job.set_files(label, done, total);
                        }
                    }
                    LaunchEvent::LogLine(line) => {
                        let buf = self.instance_logs.entry(instance_id).or_default();
                        if buf.len() >= instance_detail::MAX_LOG_LINES {
                            buf.pop_front();
                        }
                        buf.push_back(line.clone());
                        if is_active {
                            self.instance_detail.push_log(line);
                        }
                    }
                    LaunchEvent::Started { pid, start_time } => {
                        if !launching {
                            return;
                        }
                        self.download_job.finish(true, "Minecraft started.");
                        self.instances.launching_ids.remove(&instance_id);
                        self.instances.running_pids.insert(instance_id, pid);
                        self.process_times.insert(pid, start_time);
                        self.set_toast(format!("Minecraft started (PID {pid})."));
                        if self.settings.close_on_launch {
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                    }
                    LaunchEvent::Exited {
                        code,
                        playtime_secs,
                        crash_report,
                    } => {
                        if launching {
                            self.download_job
                                .finish(false, "Minecraft exited before starting.");
                        }
                        self.instances.launching_ids.remove(&instance_id);
                        if let Some(pid) = self.instances.running_pids.remove(&instance_id) {
                            self.process_times.remove(&pid);
                        }
                        if !is_active {
                            self.instance_logs.remove(&instance_id);
                        }
                        if let Some(path) = crash_report {
                            if is_active {
                                self.instance_detail.crash_report = Some(path.clone());
                                self.instance_detail.sub_tab = types::DetailSubTab::Logs;
                            }
                            self.set_toast(format!(
                                "Minecraft exited ({code:?}) with crash report: {}",
                                path.display()
                            ));
                        } else {
                            self.set_toast(format!(
                                "Minecraft exited ({code:?}). Session: {}.",
                                instances::format_playtime(playtime_secs)
                            ));
                        }
                        tasks::spawn_refresh_instances(
                            &self.rt,
                            self.db.clone(),
                            self.sender.clone(),
                        );
                    }
                    LaunchEvent::Failed(err) => {
                        if launching {
                            self.download_job.finish(false, &err);
                        }
                        self.instances.launching_ids.remove(&instance_id);
                        if let Some(pid) = self.instances.running_pids.remove(&instance_id) {
                            self.process_times.remove(&pid);
                        }
                        let line = format!("[error] {err}");
                        if is_active {
                            self.instance_detail.push_log(line);
                        }
                        self.set_toast(format!("Launch failed: {err}"));
                    }
                }
            }
            #[cfg(any(windows, target_os = "linux"))]
            AsyncEvent::RestoredGameExited { instance_id, pid } => {
                if self.instances.running_pids.get(&instance_id) == Some(&pid) {
                    self.instances.running_pids.remove(&instance_id);
                    self.process_times.remove(&pid);
                    self.set_toast("Minecraft closed.");
                }
            }
            AsyncEvent::StopInstanceCompleted(res) => match res {
                Ok(msg) | Err(msg) => self.set_toast(msg),
            },

            AsyncEvent::InstanceProjectsLoaded {
                instance_id,
                result,
            } => {
                if self.instance_detail.instance_id == instance_id {
                    self.instance_detail.loading_projects = false;
                    match result {
                        Ok(projects) => {
                            self.instance_detail.projects = projects;
                            self.request_installed_metadata();
                        }
                        Err(err) => self.set_toast(format!("Failed to load content: {err}")),
                    }
                }
            }
            AsyncEvent::ProjectEnabledUpdated {
                project_row_id,
                enabled,
                result,
            } => match result {
                Ok(()) => {
                    if let Some(p) = self
                        .instance_detail
                        .projects
                        .iter_mut()
                        .find(|p| p.id == project_row_id)
                    {
                        p.enabled = enabled;
                    }
                }
                Err(err) => self.set_toast(err),
            },
            AsyncEvent::ProjectRemoved {
                instance_id,
                result,
            } => match result {
                Ok(msg) => {
                    self.set_toast(msg);
                    tasks::spawn_instance_projects(
                        &self.rt,
                        self.db.clone(),
                        instance_id.clone(),
                        self.sender.clone(),
                    );
                    if self.search.target_instance_id.as_deref() == Some(instance_id.as_str()) {
                        tasks::spawn_target_installed(
                            &self.rt,
                            self.db.clone(),
                            instance_id,
                            self.sender.clone(),
                        );
                    }
                }
                Err(err) => self.set_toast(format!("Remove failed: {err}")),
            },
            AsyncEvent::ContentUpdatesLoaded {
                instance_id,
                result,
            } => {
                if self.instance_detail.instance_id != instance_id {
                    return;
                }
                self.instance_detail.checking_updates = false;
                match result {
                    Ok(updates) => {
                        let count = updates.len();
                        self.instance_detail.updates_by_hash = updates
                            .into_iter()
                            .map(|(k, v)| (k.to_ascii_lowercase(), v))
                            .collect();
                        self.set_toast(if count == 0 {
                            "Everything is up to date.".to_string()
                        } else {
                            format!("{count} update(s) available.")
                        });
                    }
                    Err(err) => self.set_toast(format!("Update check failed: {err}")),
                }
            }
            AsyncEvent::InstanceNameSaved(res) => match res {
                Ok(msg) => {
                    self.set_toast(msg);
                    tasks::spawn_refresh_instances(&self.rt, self.db.clone(), self.sender.clone());
                }
                Err(err) => self.set_toast(format!("Rename failed: {err}")),
            },
            AsyncEvent::InstanceIconPicked { instance_id, path } => {
                if let Some(src) = path {
                    tasks::spawn_save_instance_icon(
                        &self.rt,
                        self.db.clone(),
                        self.paths.icons_dir.clone(),
                        instance_id,
                        Some(src),
                        self.sender.clone(),
                    );
                }
            }
            AsyncEvent::InstanceIconSaved {
                instance_id,
                result,
            } => match result {
                Ok(msg) => {
                    self.instance_icons.remove(&instance_id);
                    self.set_toast(msg);
                    tasks::spawn_refresh_instances(&self.rt, self.db.clone(), self.sender.clone());
                }
                Err(err) => self.set_toast(format!("Icon update failed: {err}")),
            },
            AsyncEvent::InstanceRepaired(res) => match res {
                Ok(msg) | Err(msg) => self.set_toast(msg),
            },
            AsyncEvent::InstanceVersionSaved(res) => match res {
                Ok(msg) => {
                    self.set_toast(msg);
                    tasks::spawn_refresh_instances(&self.rt, self.db.clone(), self.sender.clone());
                }
                Err(err) => self.set_toast(format!("Failed to save version: {err}")),
            },
            AsyncEvent::OverrideJavaFilePicked(path) => {
                if let Some(p) = path {
                    self.instance_detail.override_java_path = p.to_string_lossy().to_string();
                }
            }
            AsyncEvent::InstanceOverridesSaved(res) => match res {
                Ok(msg) => {
                    self.set_toast(msg);
                    tasks::spawn_refresh_instances(&self.rt, self.db.clone(), self.sender.clone());
                }
                Err(err) => self.set_toast(format!("Failed to save overrides: {err}")),
            },

            AsyncEvent::SearchCompleted { generation, result } => {
                if generation != self.search_generation {
                    return;
                }
                self.search.is_loading = false;
                let pending_key = self
                    .pending_search_key
                    .take()
                    .and_then(|(g, k)| (g == generation).then_some(k));
                match result {
                    Ok(response) => {
                        if let Some(key) = pending_key {
                            cache_insert_bounded(
                                &mut self.search_cache,
                                &mut self.search_cache_order,
                                SEARCH_CACHE_CAP,
                                key,
                                (Instant::now(), response.clone()),
                            );
                        }
                        let urls: Vec<String> = response
                            .hits
                            .iter()
                            .filter_map(|h| h.icon_url.clone())
                            .collect();
                        self.search.results = response.hits;
                        self.search.total_hits = response.total_hits;
                        self.search.error = None;
                        self.queue_icons(urls);
                    }
                    Err(err) => self.search.error = Some(err),
                }
            }
            AsyncEvent::TargetInstalledLoaded {
                instance_id,
                result,
            } => {
                if self.search.target_instance_id.as_deref() == Some(instance_id.as_str())
                    && let Ok(sets) = result
                {
                    self.search.installed_project_ids = sets.0;
                    self.search.installed_version_ids = sets.1;
                }
            }
            AsyncEvent::QuickInstallVersionFetched {
                project_type,
                title,
                result,
            } => match result {
                Ok(version) => {
                    let target = self.install_target.take();
                    self.start_install(project_type, *version, target);
                }
                Err(err) => {
                    self.search.installing_project_id = None;
                    self.install_target = None;
                    self.download_job.finish(false, &err);
                    self.set_toast(format!("Failed to install {title}: {err}"));
                }
            },
            AsyncEvent::ProjectDetailLoaded { project_id, result } => {
                if !project_id.is_empty() && project_id != self.project_detail.project_id {
                    return;
                }
                self.project_detail.is_loading = false;
                let pending_key = self.pending_project_key.take();
                match result {
                    Ok((detail, versions)) => {
                        if let Some(key) = pending_key
                            && key.project_id == project_id
                        {
                            cache_insert_bounded(
                                &mut self.project_cache,
                                &mut self.project_cache_order,
                                PROJECT_CACHE_CAP,
                                key,
                                (Instant::now(), (*detail).clone(), versions.clone()),
                            );
                        }
                        let icon_url = detail.icon_url.clone();
                        self.project_detail.project_id = project_id;
                        self.project_detail.detail = Some(*detail);
                        self.project_detail.versions = versions;
                        self.project_detail.error = None;
                        if let Some(url) = icon_url {
                            self.queue_icons([url]);
                        }
                    }
                    Err(err) => self.project_detail.error = Some(err),
                }
            }
            AsyncEvent::InstallEvent(ev) => match ev {
                InstallStreamEvent::Files { label, done, total } => {
                    self.download_job.set_files(label, done, total)
                }
                InstallStreamEvent::Status(msg) => self.download_job.set_status(msg),
                InstallStreamEvent::Progress { label, done, total } => {
                    self.download_job.set_bytes(label, done, total);
                }
                // A failed batch may still have installed some dependencies.
                result @ (InstallStreamEvent::Finished(_) | InstallStreamEvent::Failed(_)) => {
                    let (success, msg) = match result {
                        InstallStreamEvent::Finished(msg) => (true, msg),
                        InstallStreamEvent::Failed(msg) => (false, msg),
                        _ => unreachable!(),
                    };
                    self.project_detail.installing_version_id = None;
                    self.search.installing_project_id = None;
                    self.download_job.finish(success, &msg);
                    self.set_toast(msg);
                    tasks::spawn_refresh_instances(&self.rt, self.db.clone(), self.sender.clone());
                    if !self.instance_detail.instance_id.is_empty() {
                        tasks::spawn_instance_projects(
                            &self.rt,
                            self.db.clone(),
                            self.instance_detail.instance_id.clone(),
                            self.sender.clone(),
                        );
                    }
                    if let Some(target_id) = self.search.target_instance_id.clone() {
                        tasks::spawn_target_installed(
                            &self.rt,
                            self.db.clone(),
                            target_id,
                            self.sender.clone(),
                        );
                    }
                }
            },

            AsyncEvent::OfflineAccountCreated(res) => match res {
                Ok(user) => {
                    self.accounts.offline_username_input.clear();
                    self.set_toast(format!("Added offline account '{}'.", user.username));
                    tasks::spawn_refresh_accounts(&self.rt, self.db.clone(), self.sender.clone());
                }
                Err(err) => self.set_toast(format!("Offline account error: {err}")),
            },
            AsyncEvent::AccountActionCompleted(res) => match res {
                Ok(msg) => {
                    self.set_toast(msg);
                    tasks::spawn_refresh_accounts(&self.rt, self.db.clone(), self.sender.clone());
                }
                Err(err) => self.set_toast(format!("Account action failed: {err}")),
            },
            AsyncEvent::JavaDetected(res) => {
                self.accounts.detecting_java = false;
                match res {
                    Ok(list) => {
                        self.set_toast(format!("Recorded {} Java runtime(s).", list.len()));
                        self.accounts.java_versions = list;
                    }
                    Err(err) => self.set_toast(format!("Java detection failed: {err}")),
                }
            }
            AsyncEvent::CustomJavaFilePicked(path) | AsyncEvent::CustomJavaFolderPicked(path) => {
                if let Some(p) = path {
                    self.accounts.custom_java_path_input = p.to_string_lossy().to_string();
                    tasks::spawn_probe_custom_java(
                        &self.rt,
                        self.db.clone(),
                        p,
                        self.sender.clone(),
                    );
                }
            }
            AsyncEvent::CustomJavaAdded(res) => match res {
                Ok((count, list)) => {
                    self.accounts.java_versions = list;
                    self.set_toast(format!("Added/updated {count} Java runtime(s)."));
                }
                Err(err) => self.set_toast(err),
            },
            AsyncEvent::JavaRemoved(res) => match res {
                Ok(list) => {
                    self.accounts.java_versions = list;
                    self.set_toast("Removed Java runtime.");
                }
                Err(err) => self.set_toast(format!("Failed to remove Java runtime: {err}")),
            },
            AsyncEvent::JavaInstallStreamEvent(ev) => match ev {
                JavaInstallEvent::Progress { major, done, total } => {
                    self.download_job
                        .set_bytes(format!("Azul Zulu Java {major}"), done, total);
                }
                JavaInstallEvent::Finished(rec) => {
                    self.accounts.installing_java_major = None;
                    self.download_job.finish(
                        true,
                        format!("Installed Azul Zulu Java {}.", rec.full_version),
                    );
                    self.set_toast(format!(
                        "Installed Azul Zulu Java {} ({}).",
                        rec.major_version, rec.full_version
                    ));
                    tasks::spawn_refresh_java(&self.rt, self.db.clone(), self.sender.clone());
                }
                JavaInstallEvent::Failed(err) => {
                    self.accounts.installing_java_major = None;
                    self.download_job.finish(false, &err);
                    self.set_toast(err);
                }
            },

            AsyncEvent::LaunchDefaultsSaved(res) => {
                if let Some(snapshot) = self.settings.saving.take()
                    && res.is_ok()
                {
                    self.settings.saved = snapshot;
                }
                self.set_toast(res.unwrap_or_else(|err| format!("Save failed: {err}")));
            }
            AsyncEvent::SettingSaved(res) => {
                self.set_toast(res.unwrap_or_else(|err| format!("Save failed: {err}")))
            }
            AsyncEvent::AppCacheCleared(res) => {
                self.settings.clearing_cache = false;
                self.set_toast(res.unwrap_or_else(|err| format!("Failed to clear cache: {err}")));
            }
        }
    }

    fn start_install(
        &mut self,
        project_type: String,
        version: crate::api::models::ProjectVersion,
        target: Option<String>,
    ) {
        let is_modpack = project_type.eq_ignore_ascii_case("modpack");
        let target_inst = if is_modpack {
            None
        } else {
            target
                .as_deref()
                .and_then(|id| self.instances.items.iter().find(|i| i.id == id))
                .cloned()
        };
        if !is_modpack
            && target_inst
                .as_ref()
                .is_none_or(|inst| self.instances.running_pids.contains_key(&inst.id))
        {
            let msg = "Choose an idle target instance in Discover.";
            self.search.installing_project_id = None;
            self.download_job.finish(false, msg);
            self.set_toast(msg);
            return;
        }
        self.project_detail.installing_version_id = Some(version.id.clone());
        self.search.installing_project_id = Some(version.project_id.clone());
        self.download_job.start(
            format!("Installing {}", version.version_number),
            "Preparing...",
        );

        tasks::spawn_install_version(
            &self.rt,
            self.api.clone(),
            self.db.clone(),
            self.paths.clone(),
            project_type,
            version,
            target_inst,
            self.sender.clone(),
        );
    }

    fn handle_actions(&mut self, ctx: &egui::Context, actions: Vec<UiAction>) {
        for action in actions {
            if let Some(reason) = self.locks().blocked(&action) {
                self.set_toast(reason);
                continue;
            }
            match action {
                UiAction::LoadContentIcons(ids) => self.queue_content_icons(ids),
                UiAction::QuickOpen => self.overlay = Overlay::Quick(Default::default()),
                UiAction::Notifications => {
                    self.toast = None;
                    self.overlay = Overlay::History;
                }
                UiAction::ConfirmRemoval(target) => {
                    let description = match &target {
                        Removal::Account(id) => self.accounts.users.iter().find(|u| &u.uuid == id)
                            .map(|u| format!("Remove {} from this launcher? Your instances and worlds will stay on this PC.", u.username)),
                        Removal::Runtime(major) => self.accounts.java_versions.iter().find(|j| j.major_version == *major)
                            .map(|j| format!("Remove Java {} from the launcher’s list? The runtime will stay on disk.", j.full_version)),
                        Removal::Project(id) => self.instance_detail.projects.iter().find(|row| row.id == *id)
                            .map(|row| format!("Delete {} from this instance? Other instances won’t be affected.", row.file_name)),
                    };
                    if let Some(text) = description {
                        self.overlay = Overlay::Confirm(target, text);
                    }
                }
                UiAction::Navigate(tab) => self.navigate_to(tab),
                UiAction::NavigateBack => {
                    if let Some(prev) = self.nav_back.pop() {
                        let cur = std::mem::replace(&mut self.active_tab, prev);
                        self.nav_forward.push(cur);
                        self.sync_tab_side_effects();
                    }
                }
                UiAction::NavigateForward => {
                    if let Some(next) = self.nav_forward.pop() {
                        let cur = std::mem::replace(&mut self.active_tab, next);
                        self.nav_back.push(cur);
                        self.sync_tab_side_effects();
                    }
                }
                UiAction::OpenInstanceDetail(id) => {
                    self.navigate_to(Tab::InstanceDetail(id));
                }
                UiAction::BrowseForInstance(id) => {
                    self.search.target_instance_id = Some(id.clone());
                    if let Some(inst) = self.instances.items.iter().find(|i| i.id == id) {
                        self.search.mc_version = Some(inst.mc_version.clone());
                        let parsed =
                            LoaderChoice::from_loader(Loader::from_str_lossy(&inst.loader));
                        self.search.loader = (parsed != LoaderChoice::Vanilla).then_some(parsed);
                        self.search.project_type = ProjectTypeChoice::Mod;
                    }
                    self.navigate_to(Tab::Search);
                    tasks::spawn_target_installed(
                        &self.rt,
                        self.db.clone(),
                        id,
                        self.sender.clone(),
                    );
                    self.trigger_search(true, false);
                }
                UiAction::OpenProjectDetail(pid) => {
                    self.navigate_to(Tab::ProjectDetail(pid));
                }
                UiAction::OpenCreateModal => {
                    self.instances.create_modal_open = true;
                }
                UiAction::ConfirmDeleteModal(id) => {
                    self.instances.confirm_delete_id = Some(id);
                }
                UiAction::DeleteInstance(id) => {
                    if let Some(inst) = self.instances.items.iter().find(|i| i.id == id) {
                        self.writing = true;
                        tasks::spawn_delete_instance(
                            &self.rt,
                            self.db.clone(),
                            id,
                            PathBuf::from(&inst.path),
                            self.paths.instances_dir.clone(),
                            self.sender.clone(),
                        );
                    }
                }
                UiAction::LaunchInstance(id) => {
                    if !self.instances.running_pids.contains_key(&id)
                        && !self.instances.launching_ids.contains(&id)
                        && let Some(inst) = self.instances.items.iter().find(|i| i.id == id)
                    {
                        self.instances.launching_ids.insert(id.clone());
                        self.download_job
                            .start(format!("Launching {}", inst.name), "Checking account…");
                        tasks::spawn_launch_auth(
                            &self.rt,
                            self.db.clone(),
                            id,
                            self.sender.clone(),
                        );
                    }
                }
                UiAction::StopInstance { instance_id, pid } => {
                    if self.instances.running_pids.get(&instance_id) != Some(&pid) {
                        continue;
                    }
                    let Some(&time) = self.process_times.get(&pid) else {
                        continue;
                    };
                    let name = self
                        .instances
                        .items
                        .iter()
                        .find(|i| i.id == instance_id)
                        .map(|i| i.name.clone())
                        .unwrap_or(instance_id);
                    tasks::spawn_stop_instance(&self.rt, name, pid, time, self.sender.clone());
                }
                UiAction::CreateInstance => {
                    let name = self.instances.new_name.trim().to_string();
                    if let Some(mc_ver) = self.instances.new_mc_version.clone()
                        && !name.is_empty()
                    {
                        let loader = self.instances.new_loader.to_loader();
                        let lv = (loader != Loader::Vanilla)
                            .then(|| self.instances.new_loader_version.clone())
                            .flatten();
                        self.instances.is_creating = true;
                        tasks::spawn_create_instance(
                            &self.rt,
                            self.db.clone(),
                            self.paths.clone(),
                            name,
                            mc_ver,
                            loader,
                            lv,
                            self.sender.clone(),
                        );
                    }
                }
                UiAction::FetchCreateLoaderVersions => {
                    if let Some(mc_ver) = self.instances.new_mc_version.clone() {
                        self.instances.loading_loader_versions = true;
                        tasks::spawn_loader_versions(
                            &self.rt,
                            self.meta.clone(),
                            self.db.clone(),
                            self.instances.new_loader,
                            mc_ver,
                            false,
                            self.sender.clone(),
                        );
                    }
                }
                UiAction::FetchEditLoaderVersions => {
                    if let Some(mc_ver) = self.instance_detail.edit_mc_version.clone() {
                        self.instance_detail.loading_edit_loader_versions = true;
                        tasks::spawn_loader_versions(
                            &self.rt,
                            self.meta.clone(),
                            self.db.clone(),
                            self.instance_detail.edit_loader,
                            mc_ver,
                            true,
                            self.sender.clone(),
                        );
                    }
                }
                UiAction::SubmitSearch => self.trigger_search(true, false),
                UiAction::RefreshSearch => {
                    self.search_cache.clear();
                    self.search_cache_order.clear();
                    self.trigger_search(false, true);
                }
                UiAction::SearchPrevPage => {
                    self.search.offset =
                        self.search.offset.saturating_sub(search::SEARCH_PAGE_SIZE);
                    self.trigger_search(false, false);
                }
                UiAction::SearchNextPage => {
                    self.search.offset =
                        self.search.offset.saturating_add(search::SEARCH_PAGE_SIZE);
                    self.trigger_search(false, false);
                }
                UiAction::SelectTargetInstance(id) => {
                    self.search.target_instance_id = Some(id.clone());
                    self.search.installed_project_ids.clear();
                    self.search.installed_version_ids.clear();
                    tasks::spawn_target_installed(
                        &self.rt,
                        self.db.clone(),
                        id,
                        self.sender.clone(),
                    );
                }
                UiAction::QuickInstallProject {
                    project_id,
                    title,
                    project_type,
                } => {
                    let is_modpack = project_type.eq_ignore_ascii_case("modpack");
                    if (!is_modpack && self.search.installed_project_ids.contains(&project_id))
                        || self.search.installing_project_id.is_some()
                    {
                        continue;
                    }
                    let target_inst = if is_modpack {
                        None
                    } else {
                        self.search
                            .target_instance_id
                            .as_deref()
                            .and_then(|id| self.instances.items.iter().find(|i| i.id == id))
                            .cloned()
                    };
                    if !is_modpack && target_inst.is_none() {
                        self.set_toast("Select a target instance first.");
                        continue;
                    }
                    self.search.installing_project_id = Some(project_id.clone());
                    self.install_target = target_inst.as_ref().map(|inst| inst.id.clone());
                    self.download_job.start(
                        format!("Installing {title}"),
                        "Resolving latest compatible version...",
                    );
                    tasks::spawn_quick_install_fetch(
                        &self.rt,
                        self.api.clone(),
                        project_id,
                        title,
                        project_type,
                        target_inst,
                        self.search.mc_version.clone(),
                        self.search.loader,
                        self.sender.clone(),
                    );
                }
                UiAction::InstallProjectVersion {
                    project_type,
                    version,
                } => self.start_install(
                    project_type,
                    *version,
                    self.search.target_instance_id.clone(),
                ),
                UiAction::ToggleProjectEnabled {
                    project_row_id,
                    enabled,
                } => {
                    if let Some(inst) = self
                        .instances
                        .items
                        .iter()
                        .find(|i| i.id == self.instance_detail.instance_id)
                        .cloned()
                        && let Some(proj) = self
                            .instance_detail
                            .projects
                            .iter()
                            .find(|p| p.id == project_row_id)
                            .cloned()
                    {
                        self.writing = true;
                        tasks::spawn_toggle_project(
                            &self.rt,
                            self.db.clone(),
                            PathBuf::from(inst.path),
                            proj,
                            enabled,
                            self.sender.clone(),
                        );
                    }
                }
                UiAction::RemoveInstalledProject(row_id) => {
                    if let Some(inst) = self
                        .instances
                        .items
                        .iter()
                        .find(|i| i.id == self.instance_detail.instance_id)
                        .cloned()
                        && let Some(proj) = self
                            .instance_detail
                            .projects
                            .iter()
                            .find(|p| p.id == row_id)
                            .cloned()
                    {
                        self.writing = true;
                        tasks::spawn_remove_project(
                            &self.rt,
                            self.db.clone(),
                            inst.id,
                            PathBuf::from(inst.path),
                            proj,
                            self.sender.clone(),
                        );
                    }
                }
                UiAction::CheckContentUpdates => {
                    if let Some(inst) = self
                        .instances
                        .items
                        .iter()
                        .find(|i| i.id == self.instance_detail.instance_id)
                        .cloned()
                    {
                        let hashes: Vec<String> = self
                            .instance_detail
                            .projects
                            .iter()
                            .filter_map(|p| p.sha1.as_deref().map(str::to_ascii_lowercase))
                            .collect();
                        if hashes.is_empty() {
                            self.set_toast("No tracked SHA-1 hashes available to check updates.");
                        } else {
                            self.instance_detail.checking_updates = true;
                            let loader = Loader::from_str_lossy(&inst.loader);
                            let loaders = if loader == Loader::Vanilla {
                                Vec::new()
                            } else {
                                vec![loader.as_str().to_string()]
                            };
                            tasks::spawn_check_updates(
                                &self.rt,
                                self.api.clone(),
                                inst.id,
                                hashes,
                                loaders,
                                vec![inst.mc_version],
                                self.sender.clone(),
                            );
                        }
                    }
                }
                UiAction::UpdateAllInstalledProjects => {
                    if let Some(inst) = self
                        .instances
                        .items
                        .iter()
                        .find(|i| i.id == self.instance_detail.instance_id)
                        .cloned()
                    {
                        let jobs: Vec<_> = self
                            .instance_detail
                            .projects
                            .iter()
                            .filter_map(|p| {
                                let h = p.sha1.as_deref()?.to_ascii_lowercase();
                                let v = self.instance_detail.updates_by_hash.get(&h)?.clone();
                                Some((p.clone(), v))
                            })
                            .collect();
                        if !jobs.is_empty() {
                            self.instance_detail.updates_by_hash.clear();
                            self.download_job.start(
                                format!("Updating {} item(s)", jobs.len()),
                                "Preparing updates...",
                            );
                            tasks::spawn_update_all(
                                &self.rt,
                                self.api.clone(),
                                self.db.clone(),
                                self.paths.clone(),
                                inst,
                                jobs,
                                self.sender.clone(),
                            );
                        }
                    }
                }
                UiAction::SaveInstanceName => {
                    self.writing = true;
                    tasks::spawn_save_instance_name(
                        &self.rt,
                        self.db.clone(),
                        self.instance_detail.instance_id.clone(),
                        self.instance_detail.edit_name.clone(),
                        self.sender.clone(),
                    );
                }
                UiAction::PickInstanceIcon => {
                    self.writing = true;
                    tasks::spawn_pick_instance_icon(
                        &self.rt,
                        self.instance_detail.instance_id.clone(),
                        self.sender.clone(),
                    );
                }
                UiAction::ClearInstanceIcon => {
                    self.writing = true;
                    tasks::spawn_save_instance_icon(
                        &self.rt,
                        self.db.clone(),
                        self.paths.icons_dir.clone(),
                        self.instance_detail.instance_id.clone(),
                        None,
                        self.sender.clone(),
                    );
                }
                UiAction::RepairInstance => {
                    if let Some(inst) = self
                        .instances
                        .items
                        .iter()
                        .find(|i| i.id == self.instance_detail.instance_id)
                        .cloned()
                    {
                        self.writing = true;
                        tasks::spawn_repair_instance(
                            &self.rt,
                            self.paths.clone(),
                            inst,
                            self.sender.clone(),
                        );
                    }
                }
                UiAction::SaveInstanceVersion => {
                    if let Some(mc_ver) = self.instance_detail.edit_mc_version.clone() {
                        let loader = self.instance_detail.edit_loader.to_loader();
                        let lv = (loader != Loader::Vanilla)
                            .then(|| self.instance_detail.edit_loader_version.clone())
                            .flatten();
                        self.writing = true;
                        tasks::spawn_save_instance_version(
                            &self.rt,
                            self.db.clone(),
                            self.instance_detail.instance_id.clone(),
                            mc_ver,
                            loader,
                            lv,
                            self.sender.clone(),
                        );
                    }
                }
                UiAction::PickOverrideJavaFile => {
                    tasks::spawn_pick_override_java(&self.rt, self.sender.clone());
                }
                UiAction::SaveInstanceOverrides => {
                    self.writing = true;
                    let non_empty = |s: &str| {
                        let t = s.trim();
                        (!t.is_empty()).then(|| t.to_string())
                    };
                    let overrides = crate::db::InstanceOverrides {
                        override_java_path: non_empty(&self.instance_detail.override_java_path),
                        override_max_memory_mb: self
                            .instance_detail
                            .override_max_memory_mb
                            .map(i64::from),
                        override_jvm_args: non_empty(&self.instance_detail.override_jvm_args),
                        hook_pre_launch: non_empty(&self.instance_detail.hook_pre_launch),
                        hook_wrapper: non_empty(&self.instance_detail.hook_wrapper),
                        hook_post_exit: non_empty(&self.instance_detail.hook_post_exit),
                    };
                    tasks::spawn_save_overrides(
                        &self.rt,
                        self.db.clone(),
                        self.instance_detail.instance_id.clone(),
                        overrides,
                        self.sender.clone(),
                    );
                }
                UiAction::CreateOfflineAccount => {
                    self.writing = true;
                    let username = self.accounts.offline_username_input.trim().to_string();
                    tasks::spawn_create_offline_account(
                        &self.rt,
                        self.db.clone(),
                        username,
                        self.sender.clone(),
                    );
                }
                UiAction::SetActiveAccount(uuid) => {
                    self.writing = true;
                    tasks::spawn_set_active_account(
                        &self.rt,
                        self.db.clone(),
                        uuid,
                        self.sender.clone(),
                    );
                }
                UiAction::RemoveAccount(uuid) => {
                    self.writing = true;
                    tasks::spawn_remove_account(
                        &self.rt,
                        self.db.clone(),
                        uuid,
                        self.sender.clone(),
                    );
                }
                UiAction::DetectJava => {
                    self.accounts.detecting_java = true;
                    tasks::spawn_detect_java(
                        &self.rt,
                        self.db.clone(),
                        self.paths.java_versions_dir.clone(),
                        self.sender.clone(),
                    );
                }
                UiAction::PickCustomJavaFile => {
                    self.writing = true;
                    tasks::spawn_pick_custom_java_file(&self.rt, self.sender.clone());
                }
                UiAction::PickCustomJavaFolder => {
                    self.writing = true;
                    tasks::spawn_pick_custom_java_folder(&self.rt, self.sender.clone());
                }
                UiAction::AddCustomJavaPath => {
                    let trimmed = self.accounts.custom_java_path_input.trim();
                    if !trimmed.is_empty() {
                        self.writing = true;
                        tasks::spawn_probe_custom_java(
                            &self.rt,
                            self.db.clone(),
                            PathBuf::from(trimmed),
                            self.sender.clone(),
                        );
                    }
                }
                UiAction::RemoveJavaVersion(major) => {
                    self.writing = true;
                    tasks::spawn_remove_java(&self.rt, self.db.clone(), major, self.sender.clone());
                }
                UiAction::InstallZuluJava(major) => {
                    self.accounts.installing_java_major = Some(major);
                    self.download_job.start(
                        format!("Installing Azul Zulu Java {major}"),
                        "Fetching metadata...",
                    );
                    tasks::spawn_install_zulu(
                        &self.rt,
                        self.api.clone(),
                        self.paths.clone(),
                        self.db.clone(),
                        major,
                        self.sender.clone(),
                    );
                }
                UiAction::ThemeSelected(t) => {
                    theme::apply_theme(ctx, t);
                    tasks::spawn_save_theme(
                        &self.rt,
                        self.db.clone(),
                        t.as_str().to_string(),
                        t.display_name().to_string(),
                        self.sender.clone(),
                    );
                }
                UiAction::CloseOnLaunchToggled(enabled) => {
                    tasks::spawn_save_close_on_launch(
                        &self.rt,
                        self.db.clone(),
                        enabled,
                        self.sender.clone(),
                    );
                }
                UiAction::SaveLaunchDefaults => {
                    let draft = &self.settings.draft;
                    let Some((res_w, res_h)) = draft.resolution() else {
                        continue;
                    };
                    if self.settings.saving.is_some() || *draft == self.settings.saved {
                        continue;
                    }
                    self.settings.saving = Some(draft.clone());
                    tasks::spawn_save_launch_defaults(
                        &self.rt,
                        self.db.clone(),
                        draft.memory,
                        res_w,
                        res_h,
                        draft.args.clone(),
                        self.sender.clone(),
                    );
                }
                UiAction::ClearAppCache => {
                    self.settings.clearing_cache = true;
                    clear_texture_cache(&mut self.icon_cache, &mut self.icon_order);
                    self.icon_failures.clear();
                    self.installed_metadata = InstalledMetadata::default();
                    self.installed_metadata_retry_after = None;
                    self.search_cache.clear();
                    self.search_cache_order.clear();
                    self.project_cache.clear();
                    self.project_cache_order.clear();
                    let keep_paths: HashSet<PathBuf> = self
                        .instances
                        .items
                        .iter()
                        .filter_map(|i| i.icon_path.as_deref().map(PathBuf::from))
                        .collect();
                    tasks::spawn_clear_cache(
                        &self.rt,
                        self.db.clone(),
                        self.paths.icons_dir.clone(),
                        keep_paths,
                        self.sender.clone(),
                    );
                }
                UiAction::OpenPath(path) => {
                    if let Err(err) = open_path_in_os(&path) {
                        self.set_toast(err);
                    }
                }
                UiAction::OpenUrl(url) => {
                    if let Err(err) = open_url_in_browser(&url) {
                        self.set_toast(err);
                    }
                }
                UiAction::Toast(msg) => self.set_toast(msg),
            }
        }
    }
}

impl eframe::App for RustRinthApp {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        Palette::for_theme(self.settings.theme)
            .bg_chrome
            .to_normalized_gamma_f32()
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();

        // 1. Drain completed background Tokio events.
        self.drain_async_events(&ctx);
        let locks = self.locks();
        self.instances.busy = locks.busy;
        self.instance_detail.locks = locks;
        self.search.locks = locks;
        self.project_detail.locks = locks;
        if locks.busy && ctx.input(|i| i.viewport().close_requested()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.set_toast("Wait for the current operation to finish before closing RustRinth.");
        }

        // 2. Expire toast notifications automatically after 5s.
        if let Some((_, shown_at)) = &self.toast {
            let elapsed = shown_at.elapsed();
            if elapsed >= TOAST_TTL {
                self.toast = None;
            } else {
                ctx.request_repaint_after(TOAST_TTL - elapsed);
            }
        }

        // 3. Keyboard shortcuts.
        self.handle_keyboard_shortcuts(&ctx);

        // 4. Conditional shimmer animation (0% CPU when idle!).
        if self.needs_shimmer() {
            let dt = ctx.input(|i| i.stable_dt).min(0.05);
            self.shimmer_phase = (self.shimmer_phase + dt * 0.75) % 1.0;
            ctx.request_repaint_after(Duration::from_millis(33));
        }

        let p = Palette::for_theme(self.settings.theme);
        let has_icons = self.has_fluent_icons;
        let active_account = self
            .accounts
            .users
            .iter()
            .find(|user| user.active)
            .map(|user| user.username.as_str());
        let mut actions: Vec<UiAction> = Vec::new();

        // 5. Top bar (`48px`).
        Panel::top("top_bar")
            .exact_size(48.0)
            .show_separator_line(false)
            .frame(
                Frame::new()
                    .fill(p.bg_chrome)
                    .inner_margin(Margin::symmetric(14, 0)),
            )
            .show(ui, |ui| {
                let project_title = self
                    .project_detail
                    .detail
                    .as_ref()
                    .map(|d| d.title.as_str());
                shell::show_top_bar(
                    ui,
                    &self.active_tab,
                    &self.instances.items,
                    project_title,
                    !self.nav_back.is_empty(),
                    !self.nav_forward.is_empty(),
                    &mut self.sidebar_open,
                    self.history.unread,
                    &self.download_job,
                    self.shimmer_phase,
                    self.instances.running_pids.len(),
                    &p,
                    has_icons,
                    &mut actions,
                );
            });

        // Left icon rail.
        Panel::left("left_rail")
            .exact_size(64.0)
            .resizable(false)
            .show_separator_line(false)
            .frame(
                Frame::new()
                    .fill(p.bg_chrome)
                    .inner_margin(Margin::symmetric(8, 4)),
            )
            .show(ui, |ui| {
                shell::show_left_rail(
                    ui,
                    &self.active_tab,
                    &self.instances.items,
                    &self.instances.running_pids,
                    &self.instance_icons,
                    self.sidebar_open,
                    &p,
                    has_icons,
                    &mut actions,
                );
            });

        if self.sidebar_open {
            let width = (ui.available_width() * 0.23).clamp(218.0, 280.0);
            Panel::right("right_sidebar")
                .exact_size(width)
                .resizable(false)
                .show_separator_line(false)
                .frame(
                    Frame::new()
                        .fill(p.bg_sidebar)
                        .stroke(Stroke::new(1.0, p.border_subtle))
                        .inner_margin(Margin::symmetric(12, 16)),
                )
                .show(ui, |ui| {
                    if matches!(self.active_tab, Tab::Search) {
                        search::show_filter_panel(
                            ui,
                            &mut self.search,
                            &self.instances.mc_versions,
                            &p,
                            has_icons,
                            &mut actions,
                        );
                    } else {
                        shell::show_right_sidebar(
                            ui,
                            &self.instances,
                            active_account,
                            &p,
                            has_icons,
                            &mut actions,
                        );
                    }
                });
        }

        // Central rounded viewport.
        let central_frame = Frame::new()
            .fill(p.bg_canvas)
            .corner_radius(CornerRadius {
                nw: 16,
                ne: 0,
                sw: 0,
                se: 0,
            })
            .stroke(Stroke::new(1.0, p.border_subtle))
            .inner_margin(Margin::same(20));

        egui::CentralPanel::default()
            .frame(central_frame)
            .show(ui, |ui| match self.active_tab.clone() {
                Tab::Instances => {
                    instances::show(
                        ui,
                        &mut self.instances,
                        &self.instance_icons,
                        &p,
                        has_icons,
                        &mut actions,
                    );
                }
                Tab::InstanceDetail(id) => {
                    let inst = self.instances.items.iter().find(|i| i.id == id);
                    let tex = self.instance_icons.get(&id);
                    let pid = self.instances.running_pids.get(&id).copied();
                    let launching = self.instances.launching_ids.contains(&id);
                    instance_detail::show(
                        ui,
                        &mut self.instance_detail,
                        inst,
                        tex,
                        &self.installed_metadata,
                        &self.icon_cache,
                        pid,
                        launching,
                        &self.instances.mc_versions,
                        self.settings.saved.memory,
                        &p,
                        has_icons,
                        &mut actions,
                    );
                }
                Tab::Search => {
                    let choices: Vec<InstanceChoice> = self
                        .instances
                        .items
                        .iter()
                        .map(|i| InstanceChoice {
                            id: i.id.clone(),
                            label: format!("{} ({})", i.name, i.mc_version),
                        })
                        .collect();
                    search::show(
                        ui,
                        &mut self.search,
                        &choices,
                        &self.icon_cache,
                        self.shimmer_phase,
                        &p,
                        has_icons,
                        &mut actions,
                    );
                }
                Tab::ProjectDetail(pid) => {
                    let target_name = self
                        .search
                        .target_instance_id
                        .as_deref()
                        .and_then(|id| self.instances.items.iter().find(|i| i.id == id))
                        .map(|i| i.name.as_str());
                    let is_installed = self
                        .project_detail
                        .detail
                        .as_ref()
                        .is_some_and(|d| !d.project_type.eq_ignore_ascii_case("modpack"))
                        && self.search.installed_project_ids.contains(&pid);
                    project_detail::show(
                        ui,
                        &mut self.project_detail,
                        target_name,
                        &self.icon_cache,
                        &self.search.installed_version_ids,
                        is_installed,
                        self.shimmer_phase,
                        &p,
                        has_icons,
                        &mut actions,
                    );
                }
                Tab::Accounts => {
                    accounts::show(ui, &mut self.accounts, locks, &p, has_icons, &mut actions);
                }
                Tab::Settings => {
                    settings::show(ui, &mut self.settings, locks, &p, has_icons, &mut actions);
                }
            });

        shell::show_window_resize_handles(&ctx);

        // 9. Floating modals & toast overlay.
        let mut create_open = self.instances.create_modal_open;
        shell::show_create_instance_modal(
            &ctx,
            &mut create_open,
            &mut self.instances,
            &p,
            has_icons,
            &mut actions,
        );
        self.instances.create_modal_open = create_open && self.instances.create_modal_open;

        if let Some(delete_id) = shell::show_delete_confirm_modal(
            &ctx,
            &mut self.instances.confirm_delete_id,
            &self.instances.items,
            &p,
            has_icons,
        ) {
            actions.push(UiAction::DeleteInstance(delete_id));
        }

        if let Some(action) = self
            .overlay
            .show(&ctx, &self.instances.items, &mut self.history, &p)
        {
            actions.push(action);
        }
        if matches!(self.overlay, Overlay::Closed)
            && !self.instances.create_modal_open
            && self.instances.confirm_delete_id.is_none()
        {
            shell::show_toast_overlay(&ctx, &mut self.toast, &p, has_icons);
        }

        // 10. Execute queued UI actions cleanly after releasing widget borrows.
        if !actions.is_empty() {
            self.handle_actions(&ctx, actions);
        }
    }
}
