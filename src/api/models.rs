//! Serde models for the Modrinth v2 REST API.
//!
//! Structs use `#[serde(default)]` generously so future Modrinth schema additions
//! never break deserialization.

use std::fmt;

use serde::{Deserialize, Serialize};

/// Modrinth project type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ProjectType {
    Mod,
    ResourcePack,
    Shader,
    Modpack,
    #[default]
    #[serde(other)]
    Unknown,
}

impl ProjectType {
    /// Returns the Modrinth search facet value for `project_type:<value>`.
    pub fn as_facet_value(&self) -> Option<&'static str> {
        self.as_query_str()
    }

    /// Returns the canonical Modrinth query string for this project type.
    pub fn as_query_str(&self) -> Option<&'static str> {
        match self {
            Self::Mod => Some("mod"),
            Self::ResourcePack => Some("resourcepack"),
            Self::Shader => Some("shader"),
            Self::Modpack => Some("modpack"),
            Self::Unknown => None,
        }
    }

    /// Returns the instance subdirectory where files of this type are installed.
    pub fn install_subdir(&self) -> &'static str {
        match self {
            Self::Mod => "mods",
            Self::ResourcePack => "resourcepacks",
            Self::Shader => "shaderpacks",
            Self::Modpack | Self::Unknown => "",
        }
    }

    /// Parses a project type string loosely (case-insensitive).
    pub fn from_str_lossy(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "mod" => Self::Mod,
            "resourcepack" | "resource_pack" | "resource pack" => Self::ResourcePack,
            "shader" | "shaderpack" => Self::Shader,
            "modpack" => Self::Modpack,
            _ => Self::Unknown,
        }
    }
}

/// Supported Minecraft mod loaders.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Loader {
    #[default]
    Vanilla,
    Fabric,
    Quilt,
    Forge,
    NeoForge,
}

impl Loader {
    /// Canonical lowercase loader identifier used by Modrinth search/version APIs.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Vanilla => "vanilla",
            Self::Fabric => "fabric",
            Self::Quilt => "quilt",
            Self::Forge => "forge",
            Self::NeoForge => "neoforge",
        }
    }

    /// Canonical path segment used on `https://launcher-meta.modrinth.com/`.
    ///
    /// Note that NeoForge uses `"neo"` on launcher-meta.
    pub fn meta_path(&self) -> &'static str {
        match self {
            Self::Vanilla => "minecraft",
            Self::Fabric => "fabric",
            Self::Quilt => "quilt",
            Self::Forge => "forge",
            Self::NeoForge => "neo",
        }
    }

    /// Current launcher-meta manifest format version for this loader.
    pub fn format_version(&self) -> usize {
        match self {
            Self::Vanilla => 0,
            Self::Fabric => 0,
            Self::Quilt => 1,
            Self::Forge => 0,
            Self::NeoForge => 0,
        }
    }

    /// Human-readable loader display name.
    pub fn display_name(&self) -> &'static str {
        match self {
            Self::Vanilla => "Vanilla",
            Self::Fabric => "Fabric",
            Self::Quilt => "Quilt",
            Self::Forge => "Forge",
            Self::NeoForge => "NeoForge",
        }
    }

    /// Parses a loader string loosely (case-insensitive; accepts `"neo"` for NeoForge).
    pub fn from_str_lossy(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "fabric" => Self::Fabric,
            "quilt" => Self::Quilt,
            "forge" => Self::Forge,
            "neoforge" | "neo" => Self::NeoForge,
            _ => Self::Vanilla,
        }
    }
}

/// Sort order (`index`) parameter supported by `GET /v2/search`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SearchSort {
    #[default]
    Relevance,
    Downloads,
    Follows,
    Newest,
    Updated,
}

impl SearchSort {
    pub const ALL: &'static [Self] = &[
        Self::Relevance,
        Self::Downloads,
        Self::Follows,
        Self::Newest,
        Self::Updated,
    ];

    /// Returns the Modrinth API `index` query parameter value.
    pub fn as_api_index(self) -> &'static str {
        match self {
            Self::Relevance => "relevance",
            Self::Downloads => "downloads",
            Self::Follows => "follows",
            Self::Newest => "newest",
            Self::Updated => "updated",
        }
    }

    /// Human-readable sort label.
    pub fn display_name(self) -> &'static str {
        match self {
            Self::Relevance => "Relevance",
            Self::Downloads => "Downloads",
            Self::Follows => "Follows",
            Self::Newest => "Newest",
            Self::Updated => "Updated",
        }
    }
}

impl fmt::Display for SearchSort {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.display_name())
    }
}

/// Top-level response returned by `GET /v2/search`.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct SearchResponse {
    pub hits: Vec<ProjectHit>,
    pub offset: u32,
    pub limit: u32,
    pub total_hits: u32,
}

/// Summary card for a single project returned by `GET /v2/search`.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct ProjectHit {
    pub project_id: String,
    pub slug: String,
    pub title: String,
    pub description: String,
    pub author: String,
    pub downloads: u64,
    pub follows: u64,
    pub icon_url: Option<String>,
    pub project_type: String,
    pub categories: Vec<String>,
    pub display_categories: Vec<String>,
    pub versions: Vec<String>,
    pub client_side: Option<String>,
    pub server_side: Option<String>,
    pub latest_version: Option<String>,
    pub license: Option<String>,
    pub date_created: Option<String>,
    pub date_modified: Option<String>,
}

/// Full project metadata returned by `GET /v2/project/{id}` and `GET /v2/projects`.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct ProjectDetail {
    pub id: String,
    pub slug: String,
    pub project_type: String,
    pub team: String,
    pub title: String,
    pub description: String,
    pub body: String,
    pub categories: Vec<String>,
    pub additional_categories: Vec<String>,
    pub loaders: Vec<String>,
    pub game_versions: Vec<String>,
    pub versions: Vec<String>,
    pub downloads: u64,
    pub followers: u64,
    pub icon_url: Option<String>,
    pub source_url: Option<String>,
    pub issues_url: Option<String>,
    pub wiki_url: Option<String>,
    pub discord_url: Option<String>,
    pub client_side: Option<String>,
    pub server_side: Option<String>,
    pub published: Option<String>,
    pub updated: Option<String>,
    pub license: Option<ProjectLicense>,
    pub gallery: Vec<ProjectGalleryImage>,
}

/// License metadata embedded in [`ProjectDetail`].
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct ProjectLicense {
    pub id: String,
    pub name: String,
    pub url: Option<String>,
}

/// Gallery image embedded in [`ProjectDetail`].
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct ProjectGalleryImage {
    pub url: String,
    pub featured: bool,
    pub title: Option<String>,
    pub description: Option<String>,
    pub created: Option<String>,
    pub ordering: Option<i64>,
}

/// Detailed release/version entry returned by `/v2/project/{id}/version` or `/v2/version/{id}`.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct ProjectVersion {
    pub id: String,
    pub project_id: String,
    pub author_id: Option<String>,
    pub name: String,
    pub version_number: String,
    pub changelog: Option<String>,
    pub version_type: String,
    pub game_versions: Vec<String>,
    pub loaders: Vec<String>,
    pub date_published: String,
    pub downloads: u64,
    pub featured: bool,
    pub status: Option<String>,
    pub dependencies: Vec<VersionDependency>,
    pub files: Vec<VersionFile>,
}

impl ProjectVersion {
    /// Returns the primary file, or the first available file if none is marked primary.
    pub fn primary_file(&self) -> Option<&VersionFile> {
        self.files
            .iter()
            .find(|f| f.primary)
            .or_else(|| self.files.first())
    }
}

/// Cryptographic hashes for a [`VersionFile`].
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct FileHashes {
    pub sha1: Option<String>,
    pub sha512: Option<String>,
}

/// Dependency relation attached to a [`ProjectVersion`].
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct VersionDependency {
    pub version_id: Option<String>,
    pub project_id: Option<String>,
    pub file_name: Option<String>,
    pub dependency_type: String,
}

impl VersionDependency {
    /// Returns `true` when this dependency is required for the version to run.
    pub fn is_required(&self) -> bool {
        self.dependency_type.eq_ignore_ascii_case("required")
    }
}

/// Downloadable file attached to a [`ProjectVersion`].
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct VersionFile {
    pub url: String,
    pub filename: String,
    pub primary: bool,
    pub size: u64,
    pub hashes: FileHashes,
    pub file_type: Option<String>,
}

/// Reason attached to the `modrinth-download-meta` request header.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DownloadReason {
    Standalone,
    Dependency,
    Modpack,
    Update,
}

/// Structured metadata serialized as JSON for the `modrinth-download-meta` header.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DownloadMeta {
    pub reason: DownloadReason,
    pub game_version: String,
    pub loader: String,
    pub dependent_on: Option<String>,
}

impl DownloadMeta {
    /// Serializes this metadata to its JSON header representation.
    pub fn to_header_value(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string(self)
    }
}

/// Request body for `POST /v2/version_files/update`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HashUpdateRequest {
    pub hashes: Vec<String>,
    pub algorithm: String,
    pub loaders: Vec<String>,
    pub game_versions: Vec<String>,
}
/// Lightweight display data for the installed-content table.
#[derive(Debug, Clone)]
pub struct InstalledProject {
    pub title: String,
    pub icon_url: Option<String>,
    pub creator: Option<ProjectCreator>,
}

#[derive(Debug, Clone, serde::Deserialize)]
pub struct ProjectCreator {
    pub username: String,
    pub avatar_url: Option<String>,
}
