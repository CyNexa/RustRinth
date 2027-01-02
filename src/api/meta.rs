//! Client and Serde models for Modrinth `launcher-meta` and Mojang `piston-meta`.
//!
//! Format versions mirror `reference/modrinth-code/packages/minecraft-meta-manifest/src/`:
//! - Minecraft: `v0` (`minecraft/v0/manifest.json`)
//! - Fabric: `v0` (`fabric/v0/manifest.json`)
//! - Forge: `v0` (`forge/v0/manifest.json`)
//! - Quilt: `v1` (`quilt/v1/manifest.json`)
//! - NeoForge: `v0` (`neo/v0/manifest.json`)

use std::collections::HashMap;
use std::time::Duration;

use reqwest::Client;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::api::USER_AGENT;
use crate::api::models::Loader;

/// Base URL for Modrinth's launcher metadata service.
pub const LAUNCHER_META_BASE: &str = "https://launcher-meta.modrinth.com";

/// Fallback URL for Mojang's official vanilla Minecraft version catalog.
pub const MOJANG_CATALOG_URL: &str =
    "https://piston-meta.mojang.com/mc/game/version_manifest_v2.json";

/// Launcher-meta format version for vanilla Minecraft.
pub const MINECRAFT_FORMAT_VERSION: usize = 0;

/// Placeholder replaced with the resolved Minecraft version ID in loader profiles.
pub const DUMMY_REPLACE_STRING: &str = "${modrinth.gameVersion}";

/// Cache TTL for launcher-meta catalogs stored in SQLite (15 minutes).
const CATALOG_CACHE_TTL_SECS: i64 = 900;

/// Extracts the loader version list for `mc_version` from a [`LoaderCatalog`].
///
/// Resolution order when `mc_version` is listed in `catalog.game_versions`:
/// 1. Non-empty inline `game.loaders`.
/// 2. Non-empty `catalog.version_groups` entry matching `game.version_group`.
/// 3. Non-empty placeholder entry with `id == DUMMY_REPLACE_STRING`.
///
/// When `mc_version` is not listed and `loader == Loader::Fabric`, falls back to the
/// non-empty `DUMMY_REPLACE_STRING` entry.
pub fn loader_versions_for_game(
    catalog: &LoaderCatalog,
    loader: Loader,
    mc_version: &str,
) -> Option<Vec<LoaderVersionEntry>> {
    let dummy_loaders = || {
        catalog
            .game_versions
            .iter()
            .find(|gv| gv.id == DUMMY_REPLACE_STRING && !gv.loaders.is_empty())
            .map(|gv| gv.loaders.clone())
    };

    if let Some(game) = catalog.game_versions.iter().find(|gv| gv.id == mc_version) {
        if !game.loaders.is_empty() {
            return Some(game.loaders.clone());
        }
        if let Some(group_id) = &game.version_group
            && let Some(group) = catalog
                .version_groups
                .iter()
                .find(|g| &g.id == group_id && !g.loaders.is_empty())
        {
            return Some(group.loaders.clone());
        }
        return dummy_loaders();
    }

    if loader == Loader::Fabric {
        return dummy_loaders();
    }

    None
}

/// Typed errors returned by [`MetaClient`].
#[derive(Debug, Error)]
pub enum MetaError {
    #[error("Meta HTTP request failed: {0}")]
    Http(#[from] reqwest::Error),

    #[error("Meta endpoint returned HTTP {status} for {url}")]
    UnexpectedStatus {
        status: reqwest::StatusCode,
        url: String,
    },

    #[error("Minecraft version '{version}' not found in catalog")]
    VersionNotFound { version: String },

    #[error("Loader '{loader}' version {loader_version:?} not found for Minecraft '{game_version}'")]
    LoaderNotFound {
        loader: String,
        game_version: String,
        loader_version: Option<String>,
    },

    #[error("Failed to parse meta JSON: {0}")]
    Json(#[from] serde_json::Error),
}

/// Top-level catalog of Minecraft game versions.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MinecraftCatalog {
    pub latest: LatestVersions,
    pub versions: Vec<MinecraftVersionSummary>,
}

/// Latest release and snapshot version IDs.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct LatestVersions {
    pub release: String,
    pub snapshot: String,
}

/// Summary entry for a single Minecraft version inside [`MinecraftCatalog`].
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MinecraftVersionSummary {
    pub id: String,
    #[serde(rename = "type")]
    pub version_type: String,
    pub url: String,
    pub time: String,
    pub release_time: String,
    pub sha1: Option<String>,
    pub compliance_level: u32,
}

/// Catalog of loader versions grouped by Minecraft game version.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct LoaderCatalog {
    pub game_versions: Vec<LoaderGameVersion>,
    pub version_groups: Vec<LoaderVersionGroup>,
}

/// Loader versions available for a specific Minecraft version.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct LoaderGameVersion {
    pub id: String,
    pub stable: bool,
    pub version_group: Option<String>,
    pub loaders: Vec<LoaderVersionEntry>,
}

/// Shared group of loader versions (used by Quilt v1 and newer Fabric-like manifests).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct LoaderVersionGroup {
    pub id: String,
    pub loaders: Vec<LoaderVersionEntry>,
}

/// Single loader version entry inside [`LoaderCatalog`].
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct LoaderVersionEntry {
    pub id: String,
    pub url: String,
    pub stable: bool,
}

/// Full vanilla Minecraft version manifest.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct VersionManifest {
    pub arguments: Option<Arguments>,
    pub asset_index: Option<AssetIndexRef>,
    pub assets: Option<String>,
    pub downloads: Option<Downloads>,
    pub id: String,
    pub java_version: Option<JavaVersionInfo>,
    pub libraries: Vec<Library>,
    pub logging: Option<Logging>,
    pub main_class: String,
    pub minecraft_arguments: Option<String>,
    pub minimum_launcher_version: u32,
    pub release_time: String,
    pub time: String,
    #[serde(rename = "type")]
    pub version_type: String,
}

/// Required Java component and major version metadata.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct JavaVersionInfo {
    pub component: String,
    pub major_version: u32,
}

/// Partial profile manifest returned for Fabric, Quilt, Forge, and NeoForge.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PartialVersionInfo {
    pub id: String,
    pub inherits_from: String,
    pub release_time: String,
    pub time: String,
    pub main_class: Option<String>,
    pub minecraft_arguments: Option<String>,
    pub arguments: Option<Arguments>,
    pub libraries: Vec<Library>,
    #[serde(rename = "type")]
    pub version_type: String,
    pub data: Option<HashMap<String, DataEntry>>,
    pub processors: Option<Vec<Processor>>,
}

/// Java library descriptor used in both vanilla and loader manifests.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Library {
    #[serde(default)]
    pub downloads: Option<LibraryDownloads>,
    #[serde(default)]
    pub extract: Option<LibraryExtract>,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub natives: Option<HashMap<String, String>>,
    #[serde(default)]
    pub rules: Option<Vec<Rule>>,
    #[serde(default)]
    pub checksums: Option<Vec<String>>,
    #[serde(default = "default_true")]
    pub include_in_classpath: bool,
    #[serde(default = "default_true")]
    pub downloadable: bool,
}

fn default_true() -> bool {
    true
}

/// Artifact and native classifier downloads for a [`Library`].
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct LibraryDownloads {
    pub artifact: Option<Artifact>,
    pub classifiers: Option<HashMap<String, Artifact>>,
}

/// Single library artifact descriptor.
///
/// Old Modrinth `daedalus` manifests represent an absent URL as `""`; we normalize
/// empty strings to `None` during deserialization.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Artifact {
    pub path: Option<String>,
    pub sha1: Option<String>,
    pub size: Option<u64>,
    #[serde(deserialize_with = "deserialize_optional_empty_string")]
    pub url: Option<String>,
}

fn deserialize_optional_empty_string<'de, D>(deserializer: D) -> Result<Option<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = Option::<String>::deserialize(deserializer)?;
    Ok(value.filter(|s| !s.is_empty()))
}

/// Extraction rules for native library archives.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct LibraryExtract {
    pub exclude: Vec<String>,
}

/// OS/feature applicability rule.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Rule {
    pub action: String,
    pub os: Option<OsRule>,
    #[serde(deserialize_with = "deserialize_optional_bool_map")]
    pub features: Option<HashMap<String, bool>>,
}

/// Newer Minecraft manifests (e.g. `26.4.1`) emit `null` values inside `rules[].features`
/// (such as `"is_quick_play_realms": null`). Ignore null entries rather than failing to parse.
fn deserialize_optional_bool_map<'de, D>(
    deserializer: D,
) -> Result<Option<HashMap<String, bool>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let raw = Option::<HashMap<String, Option<bool>>>::deserialize(deserializer)?;
    Ok(raw.and_then(|map| {
        let filtered: HashMap<String, bool> = map
            .into_iter()
            .filter_map(|(k, v)| v.map(|b| (k, b)))
            .collect();
        (!filtered.is_empty()).then_some(filtered)
    }))
}

/// OS matcher inside a [`Rule`].
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct OsRule {
    pub name: Option<String>,
    pub version: Option<String>,
    pub arch: Option<String>,
}

/// Structured game and JVM launch arguments (Minecraft 1.13+).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Arguments {
    pub game: Vec<Argument>,
    pub jvm: Vec<Argument>,
    #[serde(rename = "default-user-jvm")]
    pub default_user_jvm: Vec<Argument>,
}

/// Single launch argument entry (either a literal string or rule-guarded value).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Argument {
    Simple(String),
    Ruled {
        #[serde(default)]
        rules: Vec<Rule>,
        value: ArgumentValue,
    },
}

/// Value of a ruled [`Argument`].
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ArgumentValue {
    Single(String),
    Many(Vec<String>),
}

/// Pointer to a version's asset index JSON document.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AssetIndexRef {
    pub id: String,
    pub sha1: String,
    pub size: u64,
    pub total_size: u64,
    pub url: String,
}

/// Full asset index JSON mapping logical asset paths to SHA-1 hashes.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct AssetIndex {
    pub objects: HashMap<String, AssetObject>,
}

/// Single asset object entry inside [`AssetIndex`].
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct AssetObject {
    pub hash: String,
    pub size: u64,
}

/// Core game JAR and mapping download entries.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Downloads {
    pub client: Option<DownloadInfo>,
    pub client_mappings: Option<DownloadInfo>,
    pub server: Option<DownloadInfo>,
    pub server_mappings: Option<DownloadInfo>,
    pub windows_server: Option<DownloadInfo>,
}

/// Single download descriptor with SHA-1 hash and byte size.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct DownloadInfo {
    pub sha1: String,
    pub size: u64,
    pub url: String,
}

/// Logging configuration block inside a [`VersionManifest`].
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Logging {
    pub client: Option<LoggingFile>,
}

/// Log4j2 XML file descriptor.
///
/// Note: in Mojang manifests, `logging.client` wraps `{ argument, type, file: { id, sha1, size, url } }`.
/// We support both the nested `file` object and flat fields via optional `file`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct LoggingFile {
    pub argument: Option<String>,
    #[serde(rename = "type")]
    pub logging_type: Option<String>,
    pub file: Option<LoggingFileEntry>,
    pub id: Option<String>,
    pub sha1: Option<String>,
    pub size: Option<u64>,
    pub url: Option<String>,
}

/// Inner file descriptor inside Mojang's `logging.client.file`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct LoggingFileEntry {
    pub id: String,
    pub sha1: String,
    pub size: u64,
    pub url: String,
}

/// Forge/NeoForge post-download installer processor step.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Processor {
    pub jar: String,
    pub classpath: Vec<String>,
    pub args: Vec<String>,
    pub outputs: Option<HashMap<String, String>>,
    pub sides: Option<Vec<String>>,
}

/// Sided data substitution entry for Forge/NeoForge processors.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct DataEntry {
    pub client: String,
    pub server: String,
}

/// Async client for fetching Minecraft and mod-loader metadata manifests.
#[derive(Clone, Debug)]
pub struct MetaClient {
    http: Client,
    meta_base: String,
    mojang_catalog_url: String,
}

impl MetaClient {
    /// Creates a new client targeting Modrinth `launcher-meta` with Mojang fallback.
    pub fn new() -> Result<Self, MetaError> {
        let http = Client::builder()
            .user_agent(USER_AGENT)
            .connect_timeout(Duration::from_secs(15))
            .read_timeout(Duration::from_secs(30))
            .pool_idle_timeout(Duration::from_secs(60))
            .build()?;
        Ok(Self {
            http,
            meta_base: LAUNCHER_META_BASE.to_string(),
            mojang_catalog_url: MOJANG_CATALOG_URL.to_string(),
        })
    }

    #[cfg(test)]
    pub fn with_base_urls(meta_base: String, mojang_catalog_url: String) -> Result<Self, MetaError> {
        let http = Client::builder().user_agent(USER_AGENT).build()?;
        Ok(Self {
            http,
            meta_base: meta_base.trim_end_matches('/').to_string(),
            mojang_catalog_url,
        })
    }

    async fn get_json<T: serde::de::DeserializeOwned>(&self, url: &str) -> Result<T, MetaError> {
        let response = self.http.get(url).send().await?;
        if !response.status().is_success() {
            return Err(MetaError::UnexpectedStatus {
                status: response.status(),
                url: url.to_string(),
            });
        }
        let body = response.bytes().await?;
        let parsed = serde_json::from_slice(&body)?;
        Ok(parsed)
    }

    /// Fetches the vanilla Minecraft version catalog.
    ///
    /// Tries Modrinth `launcher-meta` (`minecraft/v0/manifest.json`) first and falls
    /// back to Mojang's official `piston-meta` URL if that request fails.
    pub async fn fetch_minecraft_catalog(&self) -> Result<MinecraftCatalog, MetaError> {
        let primary = format!(
            "{}/minecraft/v{}/manifest.json",
            self.meta_base, MINECRAFT_FORMAT_VERSION
        );
        match self.get_json::<MinecraftCatalog>(&primary).await {
            Ok(catalog) => Ok(catalog),
            Err(primary_err) => {
                tracing::warn!(
                    error = %primary_err,
                    url = %primary,
                    fallback = %self.mojang_catalog_url,
                    "Primary Minecraft catalog failed; trying Mojang fallback"
                );
                self.get_json::<MinecraftCatalog>(&self.mojang_catalog_url)
                    .await
            }
        }
    }

    /// Fetches the version catalog for a mod loader (`fabric`, `quilt`, `forge`, `neoforge`).
    pub async fn fetch_loader_catalog(&self, loader: Loader) -> Result<LoaderCatalog, MetaError> {
        if loader == Loader::Vanilla {
            return Err(MetaError::LoaderNotFound {
                loader: loader.as_str().to_string(),
                game_version: String::new(),
                loader_version: None,
            });
        }
        let url = format!(
            "{}/{}/v{}/manifest.json",
            self.meta_base,
            loader.meta_path(),
            loader.format_version()
        );
        self.get_json(&url).await
    }

    /// Fetches a full vanilla [`VersionManifest`] by direct URL or Minecraft version ID.
    pub async fn fetch_version_manifest(
        &self,
        url_or_id: &str,
    ) -> Result<VersionManifest, MetaError> {
        if url_or_id.starts_with("http://") || url_or_id.starts_with("https://") {
            return self.get_json(url_or_id).await;
        }
        let catalog = self.fetch_minecraft_catalog().await?;
        let summary = catalog
            .versions
            .iter()
            .find(|v| v.id == url_or_id)
            .ok_or_else(|| MetaError::VersionNotFound {
                version: url_or_id.to_string(),
            })?;
        self.get_json(&summary.url).await
    }

    /// Fetches a loader [`PartialVersionInfo`] profile from its URL.
    pub async fn fetch_partial_version(&self, url: &str) -> Result<PartialVersionInfo, MetaError> {
        self.get_json(url).await
    }

    /// Fetches the vanilla Minecraft catalog using SQLite caching (15-minute TTL).
    ///
    /// Cache read and write failures are logged and ignored.
    pub async fn fetch_minecraft_catalog_cached(
        &self,
        db: &crate::db::Database,
    ) -> Result<MinecraftCatalog, MetaError> {
        let now = chrono::Utc::now().timestamp();
        match db.get_cache("catalog", "meta_minecraft", now).await {
            Ok(Some(json)) => match serde_json::from_str::<MinecraftCatalog>(&json) {
                Ok(catalog) => return Ok(catalog),
                Err(err) => {
                    tracing::warn!(error = %err, "Failed to parse cached Minecraft catalog; refetching");
                }
            },
            Ok(None) => {}
            Err(err) => {
                tracing::warn!(error = %err, "Failed to read cached Minecraft catalog");
            }
        }

        let catalog = self.fetch_minecraft_catalog().await?;
        match serde_json::to_string(&catalog) {
            Ok(json) => {
                if let Err(err) = db
                    .set_cache(
                        "catalog",
                        "meta_minecraft",
                        &json,
                        now + CATALOG_CACHE_TTL_SECS,
                    )
                    .await
                {
                    tracing::warn!(error = %err, "Failed to write cached Minecraft catalog");
                }
            }
            Err(err) => {
                tracing::warn!(error = %err, "Failed to serialize Minecraft catalog for cache");
            }
        }
        Ok(catalog)
    }

    /// Lists available loader versions using SQLite caching of the raw loader catalog (15-minute TTL).
    ///
    /// Cache read and write failures are logged and ignored.
    pub async fn list_loader_versions_cached(
        &self,
        db: &crate::db::Database,
        loader: Loader,
        mc_version: &str,
    ) -> Result<Vec<LoaderVersionEntry>, MetaError> {
        if loader == Loader::Vanilla {
            return Err(MetaError::LoaderNotFound {
                loader: loader.as_str().to_string(),
                game_version: mc_version.to_string(),
                loader_version: None,
            });
        }

        let cache_type = format!("meta_loader_{}", loader.as_str());
        let now = chrono::Utc::now().timestamp();
        let cached_catalog = match db.get_cache("catalog", &cache_type, now).await {
            Ok(Some(json)) => match serde_json::from_str::<LoaderCatalog>(&json) {
                Ok(catalog) => Some(catalog),
                Err(err) => {
                    tracing::warn!(
                        error = %err,
                        loader = loader.as_str(),
                        "Failed to parse cached loader catalog; refetching"
                    );
                    None
                }
            },
            Ok(None) => None,
            Err(err) => {
                tracing::warn!(
                    error = %err,
                    loader = loader.as_str(),
                    "Failed to read cached loader catalog"
                );
                None
            }
        };

        let catalog = match cached_catalog {
            Some(catalog) => catalog,
            None => {
                let fetched = self.fetch_loader_catalog(loader).await?;
                match serde_json::to_string(&fetched) {
                    Ok(json) => {
                        if let Err(err) = db
                            .set_cache("catalog", &cache_type, &json, now + CATALOG_CACHE_TTL_SECS)
                            .await
                        {
                            tracing::warn!(
                                error = %err,
                                loader = loader.as_str(),
                                "Failed to write cached loader catalog"
                            );
                        }
                    }
                    Err(err) => {
                        tracing::warn!(
                            error = %err,
                            loader = loader.as_str(),
                            "Failed to serialize loader catalog for cache"
                        );
                    }
                }
                fetched
            }
        };

        loader_versions_for_game(&catalog, loader, mc_version).ok_or_else(|| {
            MetaError::LoaderNotFound {
                loader: loader.as_str().to_string(),
                game_version: mc_version.to_string(),
                loader_version: None,
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loader_neoforge_uses_neo_meta_path() {
        assert_eq!(Loader::NeoForge.meta_path(), "neo");
        assert_eq!(Loader::Fabric.meta_path(), "fabric");
        assert_eq!(Loader::Quilt.meta_path(), "quilt");
        assert_eq!(Loader::Quilt.format_version(), 1);
        assert_eq!(Loader::Forge.meta_path(), "forge");
        assert_eq!(Loader::Vanilla.meta_path(), "minecraft");
    }

    #[test]
    fn deserializes_minecraft_catalog_and_loader_catalog() {
        let mc_json = r#"{
            "latest": { "release": "1.21.4", "snapshot": "25w02a" },
            "versions": [
                {
                    "id": "1.21.4",
                    "type": "release",
                    "url": "https://piston-meta.mojang.com/v1/packages/abc/1.21.4.json",
                    "time": "2024-12-03T10:00:00+00:00",
                    "releaseTime": "2024-12-03T10:00:00+00:00",
                    "sha1": "0123456789abcdef0123456789abcdef01234567",
                    "complianceLevel": 1
                }
            ]
        }"#;
        let catalog: MinecraftCatalog = serde_json::from_str(mc_json).unwrap();
        assert_eq!(catalog.latest.release, "1.21.4");
        assert_eq!(catalog.versions[0].version_type, "release");

        let loader_json = r#"{
            "gameVersions": [
                {
                    "id": "1.21.4",
                    "stable": true,
                    "loaders": [
                        {
                            "id": "0.16.9",
                            "url": "https://launcher-meta.modrinth.com/fabric/v0/versions/loader/1.21.4/0.16.9/profile/json",
                            "stable": true
                        }
                    ]
                }
            ]
        }"#;
        let loader_cat: LoaderCatalog = serde_json::from_str(loader_json).unwrap();
        assert_eq!(loader_cat.game_versions[0].id, "1.21.4");
        assert_eq!(loader_cat.game_versions[0].loaders[0].id, "0.16.9");
    }

    #[test]
    fn deserializes_version_manifest_and_partial_profile() {
        let manifest_json = r#"{
            "id": "1.21.4",
            "type": "release",
            "mainClass": "net.minecraft.client.main.Main",
            "minimumLauncherVersion": 21,
            "releaseTime": "2024-12-03T10:00:00+00:00",
            "time": "2024-12-03T10:00:00+00:00",
            "assets": "19",
            "assetIndex": {
                "id": "19",
                "sha1": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                "size": 1000,
                "totalSize": 50000,
                "url": "https://piston-meta.mojang.com/19.json"
            },
            "javaVersion": { "component": "java-runtime-delta", "majorVersion": 21 },
            "arguments": {
                "game": ["--username", "${auth_player_name}", { "rules": [{ "action": "allow", "features": { "is_demo_user": true } }], "value": "--demo" }],
                "jvm": [{ "rules": [{ "action": "allow", "os": { "name": "windows" } }], "value": ["-XX:HeapDumpPath=MojangTricksIntelDriversForPerformance_javaw.exe_minecraft.exe.heapdump"] }]
            },
            "downloads": {
                "client": { "sha1": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb", "size": 25000000, "url": "https://piston-data.mojang.com/client.jar" }
            },
            "libraries": [
                {
                    "name": "org.example:lib:1.0",
                    "downloads": {
                        "artifact": { "path": "org/example/lib/1.0/lib-1.0.jar", "sha1": "cccccccccccccccccccccccccccccccccccccccc", "size": 123, "url": "" }
                    }
                }
            ]
        }"#;
        let manifest: VersionManifest = serde_json::from_str(manifest_json).unwrap();
        assert_eq!(manifest.id, "1.21.4");
        assert_eq!(manifest.java_version.unwrap().major_version, 21);
        assert!(manifest.libraries[0].downloads.as_ref().unwrap().artifact.as_ref().unwrap().url.is_none());
        assert!(manifest.libraries[0].include_in_classpath);

        let partial_json = r#"{
            "id": "fabric-loader-0.16.9-${modrinth.gameVersion}",
            "inheritsFrom": "${modrinth.gameVersion}",
            "type": "release",
            "releaseTime": "2024-12-03T10:00:00+00:00",
            "time": "2024-12-03T10:00:00+00:00",
            "mainClass": "net.fabricmc.loader.impl.launch.knot.KnotClient",
            "libraries": [{ "name": "net.fabricmc:fabric-loader:0.16.9", "url": "https://maven.fabricmc.net/" }],
            "data": { "BINPATCH": { "client": "[net.neoforged:binpatch:1.0]", "server": "[net.neoforged:binpatch:1.0:server]" } },
            "processors": [{ "jar": "net.neoforged:installertools:1.0", "classpath": ["a:b:1"], "args": ["--task", "MCP_DATA"], "outputs": { "out": "sha" }, "sides": ["client"] }]
        }"#;
        let partial: PartialVersionInfo = serde_json::from_str(partial_json).unwrap();
        assert_eq!(partial.inherits_from, DUMMY_REPLACE_STRING);
        assert_eq!(partial.processors.as_ref().unwrap().len(), 1);
        assert_eq!(partial.data.as_ref().unwrap()["BINPATCH"].client, "[net.neoforged:binpatch:1.0]");
    }

    #[tokio::test]
    async fn fetch_minecraft_catalog_falls_back_to_mojang_url() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let mut buf = vec![0u8; 4096];
                let n = match socket.read(&mut buf).await {
                    Ok(n) if n > 0 => n,
                    _ => continue,
                };
                let req = String::from_utf8_lossy(&buf[..n]);
                let path = req
                    .lines()
                    .next()
                    .and_then(|l| l.split_whitespace().nth(1))
                    .unwrap_or("/");
                let (status, reason, body) = if path == "/mojang.json" {
                    (
                        200,
                        "OK",
                        r#"{"latest":{"release":"1.21.4","snapshot":"25w02a"},"versions":[]}"#,
                    )
                } else {
                    (503, "Service Unavailable", "{}")
                };
                let resp = format!(
                    "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(resp.as_bytes()).await;
                let _ = socket.shutdown().await;
            }
        });

        let base = format!("http://{addr}");
        let client = MetaClient::with_base_urls(base.clone(), format!("{base}/mojang.json"))
            .unwrap();
        let catalog = client
            .fetch_minecraft_catalog()
            .await
            .expect("should fall back to mojang catalog");
        assert_eq!(catalog.latest.release, "1.21.4");
        handle.abort();
    }

    #[test]
    fn deserializes_manifest_with_null_feature_rules() {
        let sample = r#"{
            "id": "26.4.1",
            "type": "release",
            "mainClass": "net.minecraft.client.main.Main",
            "javaVersion": { "component": "java-runtime-epsilon", "majorVersion": 25 },
            "arguments": {
                "game": [
                    "--username", "${auth_player_name}",
                    "--clientId", "${clientid}",
                    {"rules":[{"action":"allow","features":{"is_demo_user":true,"is_quick_play_realms":null}}],"value":"--demo"},
                    {"rules":[{"action":"allow","features":{"is_quick_play_realms":true}}],"value":["--quickPlayRealms","${quickPlayRealms}"]}
                ],
                "jvm": [
                    {"rules":[{"action":"allow","os":{"name":"windows"}}],"value":"-XX:HeapDumpPath=MojangTricksIntelDriversForPerformance_javaw.exe_minecraft.exe.heapdump"}
                ]
            }
        }"#;

        let manifest: VersionManifest =
            serde_json::from_str(sample).expect("26.4.1 manifest with null feature must parse");
        assert_eq!(manifest.id, "26.4.1");
        assert_eq!(manifest.java_version.unwrap().major_version, 25);

        let args = manifest.arguments.unwrap();
        match &args.game[4] {
            Argument::Ruled { rules, .. } => {
                let feats = rules[0].features.as_ref().expect("is_demo_user preserved");
                assert_eq!(feats.get("is_demo_user"), Some(&true));
                assert!(!feats.contains_key("is_quick_play_realms"));
                assert!(
                    !crate::launcher::library::parse_rules(
                        rules,
                        "windows",
                        "x86_64",
                        &HashMap::new()
                    ),
                    "demo rule must not match empty features"
                );
            }
            _ => panic!("expected ruled game argument"),
        }
    }

    #[test]
    fn loader_versions_for_game_handles_fabric_dummy_and_quilt_version_group() {
        let fabric_catalog: LoaderCatalog = serde_json::from_str(
            r#"{
                "gameVersions": [
                    { "id": "26.4.1", "stable": true, "loaders": [] },
                    {
                        "id": "${modrinth.gameVersion}",
                        "stable": false,
                        "loaders": [
                            { "id": "0.18.0", "url": "https://example.test/0.18.0", "stable": false },
                            { "id": "0.17.2", "url": "https://example.test/0.17.2", "stable": true }
                        ]
                    }
                ]
            }"#,
        )
        .unwrap();

        // Listed Fabric version with empty inline loaders resolves via ${modrinth.gameVersion}.
        let listed = loader_versions_for_game(&fabric_catalog, Loader::Fabric, "26.4.1")
            .expect("26.4.1 should resolve via placeholder");
        assert_eq!(listed.len(), 2);
        assert_eq!(listed[1].id, "0.17.2");

        // Unlisted Fabric version also falls back to ${modrinth.gameVersion}.
        let unlisted = loader_versions_for_game(&fabric_catalog, Loader::Fabric, "26.9.9")
            .expect("unlisted Fabric version should fall back to placeholder");
        assert_eq!(unlisted.len(), 2);

        // Non-Fabric unlisted version must not fall back to ${modrinth.gameVersion}.
        assert!(loader_versions_for_game(&fabric_catalog, Loader::Forge, "26.9.9").is_none());

        // Quilt v1 resolves via versionGroup.
        let quilt_catalog: LoaderCatalog = serde_json::from_str(
            r#"{
                "gameVersions": [
                    { "id": "1.21.4", "stable": true, "versionGroup": "all", "loaders": [] },
                    { "id": "1.20.1", "stable": true, "versionGroup": "empty-group", "loaders": [] }
                ],
                "versionGroups": [
                    {
                        "id": "all",
                        "loaders": [
                            { "id": "0.28.0", "url": "https://example.test/quilt-0.28.0", "stable": true }
                        ]
                    },
                    {
                        "id": "empty-group",
                        "loaders": []
                    }
                ]
            }"#,
        )
        .unwrap();

        let quilt_versions = loader_versions_for_game(&quilt_catalog, Loader::Quilt, "1.21.4")
            .expect("Quilt should resolve via versionGroup");
        assert_eq!(quilt_versions.len(), 1);
        assert_eq!(quilt_versions[0].id, "0.28.0");
        assert!(loader_versions_for_game(&quilt_catalog, Loader::Quilt, "1.20.1").is_none());
        assert!(loader_versions_for_game(&quilt_catalog, Loader::Quilt, "1.19.4").is_none());
    }

    #[tokio::test]
    async fn cached_catalogs_hit_sqlite_and_refresh_after_expiry() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let mc_hits = Arc::new(AtomicUsize::new(0));
        let fabric_hits = Arc::new(AtomicUsize::new(0));
        let mc_hits_srv = Arc::clone(&mc_hits);
        let fabric_hits_srv = Arc::clone(&fabric_hits);

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let mut buf = vec![0u8; 4096];
                let n = match socket.read(&mut buf).await {
                    Ok(n) if n > 0 => n,
                    _ => continue,
                };
                let req = String::from_utf8_lossy(&buf[..n]);
                let path = req
                    .lines()
                    .next()
                    .and_then(|l| l.split_whitespace().nth(1))
                    .unwrap_or("/");
                let (status, reason, body) = if path == "/minecraft/v0/manifest.json" {
                    let count = mc_hits_srv.fetch_add(1, Ordering::SeqCst) + 1;
                    (
                        200,
                        "OK",
                        format!(
                            r#"{{"latest":{{"release":"1.21.{count}","snapshot":"25w01a"}},"versions":[]}}"#
                        ),
                    )
                } else if path == "/fabric/v0/manifest.json" {
                    let count = fabric_hits_srv.fetch_add(1, Ordering::SeqCst) + 1;
                    (
                        200,
                        "OK",
                        format!(
                            r#"{{"gameVersions":[{{"id":"26.4.1","stable":true,"loaders":[]}},{{"id":"${{modrinth.gameVersion}}","stable":false,"loaders":[{{"id":"0.17.{count}","url":"https://example.test/{count}","stable":true}}]}}]}}"#
                        ),
                    )
                } else {
                    (404, "Not Found", "{}".to_string())
                };
                let resp = format!(
                    "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(resp.as_bytes()).await;
                let _ = socket.shutdown().await;
            }
        });

        let db = crate::db::Database::connect_in_memory().await.unwrap();
        let base = format!("http://{addr}");
        let client = MetaClient::with_base_urls(base.clone(), format!("{base}/mojang.json"))
            .unwrap();

        // First call populates SQLite cache; second hits cache without HTTP request.
        let mc1 = client.fetch_minecraft_catalog_cached(&db).await.unwrap();
        let mc2 = client.fetch_minecraft_catalog_cached(&db).await.unwrap();
        assert_eq!(mc1.latest.release, "1.21.1");
        assert_eq!(mc2.latest.release, "1.21.1");
        assert_eq!(mc_hits.load(Ordering::SeqCst), 1);

        // Expire the Minecraft cache entry and verify it refreshes.
        db.set_cache("catalog", "meta_minecraft", r#"{"latest":{"release":"stale","snapshot":""},"versions":[]}"#, 0)
            .await
            .unwrap();
        let mc3 = client.fetch_minecraft_catalog_cached(&db).await.unwrap();
        assert_eq!(mc3.latest.release, "1.21.2");
        assert_eq!(mc_hits.load(Ordering::SeqCst), 2);

        // Loader catalog is cached per loader and reused across different MC versions.
        let f1 = client
            .list_loader_versions_cached(&db, Loader::Fabric, "26.4.1")
            .await
            .unwrap();
        let f2 = client
            .list_loader_versions_cached(&db, Loader::Fabric, "26.9.9")
            .await
            .unwrap();
        assert_eq!(f1[0].id, "0.17.1");
        assert_eq!(f2[0].id, "0.17.1");
        assert_eq!(fabric_hits.load(Ordering::SeqCst), 1);

        // Expire the loader cache entry and verify it refreshes.
        db.set_cache("catalog", "meta_loader_fabric", r#"{"gameVersions":[]}"#, 0)
            .await
            .unwrap();
        let f3 = client
            .list_loader_versions_cached(&db, Loader::Fabric, "26.4.1")
            .await
            .unwrap();
        assert_eq!(f3[0].id, "0.17.2");
        assert_eq!(fabric_hits.load(Ordering::SeqCst), 2);

        handle.abort();
    }
}
