//! Shared UI picker types, navigation state, and compact async event channel.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::path::PathBuf;
use std::sync::mpsc;

use crate::api::SearchResponse;
use crate::api::models::{InstalledProject, Loader, ProjectDetail, ProjectType, ProjectVersion};
use crate::auth::AuthSession;
use crate::db::{Instance, InstanceProject, JavaVersionRecord, MinecraftUser};
use crate::launcher::LaunchEvent;
use crate::ui::helpers::DecodedRgba;

/// Result payload returned when loading a project's metadata and compatible versions.
pub type ProjectDetailLoadResult = Result<(Box<ProjectDetail>, Vec<ProjectVersion>), String>;

/// Installed `(project_ids, version_ids)` sets for the active Discover target instance.
pub type TargetInstalledSets = (HashSet<String>, HashSet<String>);

/// Picker wrapper for [`Loader`] with `Display`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LoaderChoice {
    #[default]
    Vanilla,
    Fabric,
    Quilt,
    NeoForge,
    Forge,
}

impl LoaderChoice {
    pub const ALL: &'static [Self] = &[
        Self::Vanilla,
        Self::Fabric,
        Self::Quilt,
        Self::NeoForge,
        Self::Forge,
    ];

    pub const MODDED: &'static [Self] = &[Self::Fabric, Self::Quilt, Self::NeoForge, Self::Forge];

    pub fn to_loader(self) -> Loader {
        match self {
            Self::Vanilla => Loader::Vanilla,
            Self::Fabric => Loader::Fabric,
            Self::Quilt => Loader::Quilt,
            Self::NeoForge => Loader::NeoForge,
            Self::Forge => Loader::Forge,
        }
    }

    pub fn from_loader(loader: Loader) -> Self {
        match loader {
            Loader::Vanilla => Self::Vanilla,
            Loader::Fabric => Self::Fabric,
            Loader::Quilt => Self::Quilt,
            Loader::NeoForge => Self::NeoForge,
            Loader::Forge => Self::Forge,
        }
    }
}

impl fmt::Display for LoaderChoice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.to_loader().display_name())
    }
}

/// Picker wrapper for [`ProjectType`] with `Display`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ProjectTypeChoice {
    #[default]
    Mod,
    ResourcePack,
    Shader,
    Modpack,
}

impl ProjectTypeChoice {
    pub const ALL: &'static [Self] = &[Self::Mod, Self::ResourcePack, Self::Shader, Self::Modpack];

    pub fn to_project_type(self) -> ProjectType {
        match self {
            Self::Mod => ProjectType::Mod,
            Self::ResourcePack => ProjectType::ResourcePack,
            Self::Shader => ProjectType::Shader,
            Self::Modpack => ProjectType::Modpack,
        }
    }

    pub fn plural_label(self) -> &'static str {
        match self {
            Self::Mod => "Mods",
            Self::ResourcePack => "Resource Packs",
            Self::Shader => "Shaders",
            Self::Modpack => "Modpacks",
        }
    }
}

impl fmt::Display for ProjectTypeChoice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let label = match self {
            Self::Mod => "Mod",
            Self::Shader => "Shader",
            Self::ResourcePack => "Resource Pack",
            Self::Modpack => "Modpack",
        };
        f.write_str(label)
    }
}

/// Picker entry representing a target local instance in Discover.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstanceChoice {
    pub id: String,
    pub label: String,
}

impl fmt::Display for InstanceChoice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.label)
    }
}

/// Sort order for the instances library grid.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum InstanceSort {
    #[default]
    Recent,
    Name,
    Playtime,
    McVersion,
}

impl InstanceSort {
    pub const ALL: &'static [Self] = &[Self::Recent, Self::Name, Self::Playtime, Self::McVersion];
}

impl fmt::Display for InstanceSort {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let label = match self {
            Self::Recent => "Recently played",
            Self::Name => "Name (A–Z)",
            Self::Playtime => "Playtime",
            Self::McVersion => "Game version",
        };
        f.write_str(label)
    }
}

/// Content type filter for installed projects in Instance Detail.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ContentTypeFilter {
    #[default]
    All,
    Mod,
    ResourcePack,
    Shader,
}

impl ContentTypeFilter {
    pub const ALL: &'static [Self] = &[Self::All, Self::Mod, Self::ResourcePack, Self::Shader];
}

impl fmt::Display for ContentTypeFilter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let label = match self {
            Self::All => "All",
            Self::Mod => "Mods",
            Self::ResourcePack => "Resource Packs",
            Self::Shader => "Shaders",
        };
        f.write_str(label)
    }
}

/// Log severity filter for the Instance Detail live console.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LogLevelFilter {
    #[default]
    All,
    Info,
    Warn,
    Error,
}

impl LogLevelFilter {
    pub const ALL: &'static [Self] = &[Self::All, Self::Info, Self::Warn, Self::Error];
}

impl fmt::Display for LogLevelFilter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let label = match self {
            Self::All => "All",
            Self::Info => "Info",
            Self::Warn => "Warn",
            Self::Error => "Error",
        };
        f.write_str(label)
    }
}

/// Active sub-tab inside the Instance Detail view.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DetailSubTab {
    #[default]
    Content,
    Logs,
    Settings,
}

/// Sub-tab inside the Project Detail view.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ProjectDetailSubTab {
    #[default]
    Overview,
    Versions,
}

/// Release channel filter for versions in Project Detail.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum VersionChannelFilter {
    #[default]
    All,
    Release,
    Beta,
    Alpha,
}

impl VersionChannelFilter {
    pub const ALL: &'static [Self] = &[Self::All, Self::Release, Self::Beta, Self::Alpha];
}

impl fmt::Display for VersionChannelFilter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let label = match self {
            Self::All => "All",
            Self::Release => "Release",
            Self::Beta => "Beta",
            Self::Alpha => "Alpha",
        };
        f.write_str(label)
    }
}

/// Active top-level navigation page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Tab {
    Instances,
    InstanceDetail(String),
    Search,
    ProjectDetail(String),
    Accounts,
    Settings,
}

/// Streaming progress/completion events for mod/version/modpack installation.
#[derive(Debug, Clone)]
pub enum InstallStreamEvent {
    Files {
        label: String,
        done: usize,
        total: usize,
    },
    Status(String),
    Progress {
        label: String,
        done: u64,
        total: Option<u64>,
    },
    Finished(String),
    Failed(String),
}

/// Streaming progress/completion events for Azul Zulu installation.
#[derive(Debug, Clone)]
pub enum JavaInstallEvent {
    Progress {
        major: u32,
        done: u64,
        total: Option<u64>,
    },
    Finished(Box<JavaVersionRecord>),
    Failed(String),
}

#[derive(Debug, Default)]
pub struct InstalledMetadata {
    pub projects: HashMap<String, Option<InstalledProject>>,
    pub versions: HashMap<String, Option<String>>,
}

#[derive(Debug)]
pub struct InstalledMetadataBatch {
    pub project_ids: Vec<String>,
    pub version_ids: Vec<String>,
    pub projects: Result<HashMap<String, InstalledProject>, String>,
    pub versions: Result<HashMap<String, String>, String>,
}

/// Thread-safe handle used by Tokio background tasks to send results back to `eframe`
/// and wake the event loop only when new data arrives (0% idle CPU).
#[derive(Clone)]
pub struct UiSender {
    tx: mpsc::Sender<AsyncEvent>,
    ctx: egui::Context,
}

impl UiSender {
    pub fn new(tx: mpsc::Sender<AsyncEvent>, ctx: egui::Context) -> Self {
        Self { tx, ctx }
    }

    pub fn send(&self, event: AsyncEvent) {
        let _ = self.tx.send(event);
        self.ctx.request_repaint();
    }
}

/// Background-task completion and stream events delivered to the root app.
///
/// Large payloads are boxed to keep the enum compact (`<= 176` bytes).
#[derive(Debug)]
pub enum AsyncEvent {
    // Initial & refresh loads
    InstancesLoaded(Result<Vec<Instance>, String>),
    AccountsLoaded(Result<Vec<MinecraftUser>, String>),
    JavaVersionsLoaded(Result<Vec<JavaVersionRecord>, String>),
    McCatalogLoaded(Result<Vec<String>, String>),
    IconDecoded {
        url: String,
        result: Result<Box<DecodedRgba>, String>,
    },
    InstalledMetadataLoaded(Box<InstalledMetadataBatch>),
    InstanceIconDecoded {
        instance_id: String,
        result: Result<Box<DecodedRgba>, String>,
    },

    // Instances
    LoaderVersionsLoaded(Result<Vec<String>, String>),
    EditLoaderVersionsLoaded(Result<Vec<String>, String>),
    InstanceCreated(Result<Box<Instance>, String>),
    InstanceDeleted(Result<String, String>),

    // Launching & stop
    LaunchAuthReady {
        instance_id: String,
        result: Result<AuthSession, String>,
    },
    LaunchStreamEvent {
        instance_id: String,
        event: LaunchEvent,
    },
    StopInstanceCompleted(Result<String, String>),
    #[cfg(any(windows, target_os = "linux"))]
    RestoredGameExited {
        instance_id: String,
        pid: u32,
    },

    // Instance detail
    InstanceProjectsLoaded {
        instance_id: String,
        result: Result<Vec<InstanceProject>, String>,
    },
    ProjectEnabledUpdated {
        project_row_id: i64,
        enabled: bool,
        result: Result<(), String>,
    },
    ProjectRemoved {
        instance_id: String,
        result: Result<String, String>,
    },
    ContentUpdatesLoaded {
        instance_id: String,
        result: Result<HashMap<String, ProjectVersion>, String>,
    },
    InstanceNameSaved(Result<String, String>),
    InstanceIconPicked {
        instance_id: String,
        path: Option<PathBuf>,
    },
    InstanceIconSaved {
        instance_id: String,
        result: Result<String, String>,
    },
    InstanceRepaired(Result<String, String>),
    InstanceVersionSaved(Result<String, String>),
    OverrideJavaFilePicked(Option<PathBuf>),
    InstanceOverridesSaved(Result<String, String>),

    // Discover & project detail
    SearchCompleted {
        generation: u64,
        result: Result<SearchResponse, String>,
    },
    TargetInstalledLoaded {
        instance_id: String,
        result: Result<Box<TargetInstalledSets>, String>,
    },
    QuickInstallVersionFetched {
        project_type: String,
        title: String,
        result: Result<Box<ProjectVersion>, String>,
    },
    ProjectDetailLoaded {
        project_id: String,
        result: ProjectDetailLoadResult,
    },
    InstallEvent(InstallStreamEvent),

    // Accounts & Java
    OfflineAccountCreated(Result<Box<MinecraftUser>, String>),
    AccountActionCompleted(Result<String, String>),
    JavaDetected(Result<Vec<JavaVersionRecord>, String>),
    CustomJavaFilePicked(Option<PathBuf>),
    CustomJavaFolderPicked(Option<PathBuf>),
    CustomJavaAdded(Result<(usize, Vec<JavaVersionRecord>), String>),
    JavaRemoved(Result<Vec<JavaVersionRecord>, String>),
    JavaInstallStreamEvent(JavaInstallEvent),

    // Settings & cache
    SettingSaved(Result<String, String>),
    LaunchDefaultsSaved(Result<String, String>),
    AppCacheCleared(Result<String, String>),
}

#[derive(Debug, Clone)]
pub enum Removal {
    Account(String),
    Runtime(i64),
    Project(i64),
}

/// High-level actions emitted by child views and handled centrally by `RustRinthApp`.
#[derive(Debug, Clone)]
pub enum UiAction {
    QuickOpen,
    Notifications,
    ConfirmRemoval(Removal),
    Navigate(Tab),
    NavigateBack,
    NavigateForward,
    OpenInstanceDetail(String),
    BrowseForInstance(String),
    OpenProjectDetail(String),
    OpenCreateModal,
    ConfirmDeleteModal(String),
    DeleteInstance(String),
    LaunchInstance(String),
    StopInstance {
        instance_id: String,
        pid: u32,
    },
    CreateInstance,
    FetchCreateLoaderVersions,
    FetchEditLoaderVersions,
    SubmitSearch,
    RefreshSearch,
    SearchPrevPage,
    SearchNextPage,
    SelectTargetInstance(String),
    QuickInstallProject {
        project_id: String,
        title: String,
        project_type: String,
    },
    InstallProjectVersion {
        project_type: String,
        version: Box<ProjectVersion>,
    },
    ToggleProjectEnabled {
        project_row_id: i64,
        enabled: bool,
    },
    RemoveInstalledProject(i64),
    LoadContentIcons(Vec<String>),
    CheckContentUpdates,
    UpdateAllInstalledProjects,
    SaveInstanceName,
    PickInstanceIcon,
    ClearInstanceIcon,
    RepairInstance,
    SaveInstanceVersion,
    PickOverrideJavaFile,
    SaveInstanceOverrides,
    CreateOfflineAccount,
    SetActiveAccount(String),
    RemoveAccount(String),
    DetectJava,
    PickCustomJavaFile,
    PickCustomJavaFolder,
    AddCustomJavaPath,
    RemoveJavaVersion(i64),
    InstallZuluJava(u32),
    ThemeSelected(crate::ui::theme::AppTheme),
    CloseOnLaunchToggled(bool),
    SaveLaunchDefaults,
    ClearAppCache,
    OpenPath(PathBuf),
    OpenUrl(String),
    Toast(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn async_event_stays_compact() {
        let size = std::mem::size_of::<AsyncEvent>();
        println!("std::mem::size_of::<AsyncEvent>() = {size}");
        assert!(size <= 176, "AsyncEvent size = {size}");
    }
}
