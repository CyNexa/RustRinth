//! Java runtime detection, version parsing, and Azul Zulu auto-installation.


use anyhow::{Context, Result, bail};
use reqwest::Client;
use serde::Deserialize;
use std::collections::HashSet;
use std::env;
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use tokio::sync::Mutex;

use crate::net::download::{DownloadSpec, download_file_verified};
use crate::paths::AppPaths;

/// Marker file placed inside an Azul Zulu extraction directory while installation is in progress.
pub const INCOMPLETE_INSTALL_MARKER: &str = ".rustrinth-incomplete";

/// Windows process creation flag suppressing console window flashes during headless probing.
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Serializes concurrent Azul Zulu installs so two tasks never collide on the same target directory.
static JAVA_INSTALL_LOCK: Mutex<()> = Mutex::const_new(());

/// Executable name used when probing runtimes (`java.exe` on Windows — never `javaw.exe`).
const JAVA_PROBE_BIN: &str = if cfg!(target_os = "windows") {
    "java.exe"
} else {
    "java"
};

/// Represents a discovered or managed local Java runtime installation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JavaInstallation {
    /// Path to the `java` / `java.exe` executable.
    pub executable: PathBuf,
    /// Full version string reported by `java.version` (e.g. `"21.0.5"` or `"1.8.0_412"`).
    pub version: String,
    /// Parsed major version number (e.g. `21`, `17`, `8`).
    pub major_version: u32,
    /// JVM architecture string reported by `os.arch` (e.g. `"amd64"`, `"aarch64"`).
    pub architecture: String,
    /// Origin label (e.g. `"managed"`, `"JAVA_HOME"`, `"PATH"`, `"registry"`, `"system"`).
    pub source: String,
}

/// Returns the required Java major version for a Minecraft version.
///
/// Prefers `declared_major` from the version manifest when present and non-zero, otherwise
/// falls back to Mojang's historical thresholds:
/// - `>= 1.20.5` -> Java 21
/// - `1.18 ..= 1.20.4` -> Java 17
/// - `1.17` -> Java 16
/// - older -> Java 8
pub fn required_java_major(mc_version: &str, declared_major: Option<u32>) -> u32 {
    if let Some(major) = declared_major
        && major > 0
    {
        return major;
    }

    let cleaned = mc_version
        .trim()
        .split(['-', ' ', '+'])
        .next()
        .unwrap_or(mc_version);
    let mut parts = cleaned.split('.').filter_map(|p| p.parse::<u32>().ok());
    let (Some(major), Some(minor)) = (parts.next(), parts.next()) else {
        return 8;
    };
    let patch = parts.next().unwrap_or(0);

    if major > 1 {
        return 21;
    }

    match (minor, patch) {
        (m, _) if m >= 21 => 21,
        (20, p) if p >= 5 => 21,
        (18..=20, _) => 17,
        (17, _) => 16,
        _ => 8,
    }
}

/// Parses the major version number from a `java.version` property value.
///
/// Handles legacy (`"1.8.0_412"` -> `8`) and modern (`"21.0.5"` -> `21`, `"17-ea"` -> `17`) forms.
pub fn parse_java_major(version: &str) -> Option<u32> {
    let trimmed = version.trim();
    if trimmed.is_empty() {
        return None;
    }

    let mut parts = trimmed.split('.');
    let first_raw = parts.next()?;
    let first_digits = first_raw
        .split(['-', '_', '+'])
        .next()
        .unwrap_or(first_raw);
    let first = first_digits.parse::<u32>().ok()?;
    if first == 1 {
        let second_raw = parts.next()?;
        let second_digits = second_raw
            .split(['-', '_', '+'])
            .next()
            .unwrap_or(second_raw);
        second_digits.parse::<u32>().ok()
    } else {
        Some(first)
    }
}

/// Parses `java -XshowSettings:properties -version` output into `(full_version, major, os_arch)`.
pub fn parse_java_properties(stderr: &str) -> Option<(String, u32, String)> {
    let mut java_version: Option<String> = None;
    let mut os_arch: Option<String> = None;

    for line in stderr.lines() {
        let trimmed = line.trim();
        if let Some((key, value)) = trimmed.split_once('=') {
            let key = key.trim();
            let value = value.trim();
            match key {
                "java.version" if !value.is_empty() => {
                    java_version = Some(value.to_string());
                }
                "os.arch" if !value.is_empty() => {
                    os_arch = Some(value.to_string());
                }
                _ => {}
            }
        }
    }

    let full_version = java_version?;
    let major = parse_java_major(&full_version)?;
    let arch = os_arch?;
    Some((full_version, major, arch))
}

/// Resolves a candidate file or directory path to the probe executable (`java.exe` on Windows).
fn resolve_probe_executable(path: &Path) -> Option<PathBuf> {
    let candidate = if path.is_file() {
        let file_name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if cfg!(target_os = "windows") && file_name.eq_ignore_ascii_case("javaw.exe") {
            path.with_file_name(JAVA_PROBE_BIN)
        } else {
            path.to_path_buf()
        }
    } else if path.is_dir() {
        let direct = path.join(JAVA_PROBE_BIN);
        if direct.is_file() {
            direct
        } else {
            let bin = path.join("bin").join(JAVA_PROBE_BIN);
            if bin.is_file() {
                bin
            } else {
                let mac_home = path.join("Contents").join("Home").join("bin").join(JAVA_PROBE_BIN);
                if mac_home.is_file() {
                    mac_home
                } else {
                    return None;
                }
            }
        }
    } else {
        return None;
    };

    if candidate.is_file() {
        Some(candidate)
    } else {
        None
    }
}

/// Probes a single Java binary or home directory using `java -XshowSettings:properties -version`.
///
/// On Windows this ALWAYS runs `java.exe` (never `javaw.exe`) with `CREATE_NO_WINDOW`.
pub fn probe_java_executable(path: &Path, source: &str) -> Option<JavaInstallation> {
    let exe = resolve_probe_executable(path)?;
    let canonical = dunce::canonicalize(&exe).unwrap_or(exe);

    let mut cmd = Command::new(&canonical);
    cmd.arg("-XshowSettings:properties")
        .arg("-version")
        .env_remove("_JAVA_OPTIONS");

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let output = cmd.output().ok()?;
    let stderr = String::from_utf8_lossy(&output.stderr);
    let parsed = parse_java_properties(&stderr).or_else(|| {
        let stdout = String::from_utf8_lossy(&output.stdout);
        parse_java_properties(&stdout)
    })?;

    Some(JavaInstallation {
        executable: canonical,
        version: parsed.0,
        major_version: parsed.1,
        architecture: parsed.2,
        source: source.to_string(),
    })
}

/// Probes a single Java executable/home directly, OR scans a directory (including one extra
/// nested subdirectory level, such as Modrinth App's `meta/java_versions`) for all valid runtimes.
pub fn probe_java_path_or_dir(path: &Path, source: &str) -> Vec<JavaInstallation> {
    if let Some(info) = probe_java_executable(path, source) {
        return vec![info];
    }
    if !path.is_dir() {
        return Vec::new();
    }

    let mut candidates = Vec::new();
    collect_candidates_in_dir(path, source, &mut candidates);

    let mut seen: HashSet<PathBuf> = HashSet::new();
    let mut found = Vec::new();
    for (candidate, src) in candidates {
        let canonical = dunce::canonicalize(&candidate).unwrap_or(candidate);
        if !seen.insert(canonical.clone()) {
            continue;
        }
        if let Some(info) = probe_java_executable(&canonical, &src) {
            found.push(info);
        }
    }

    found.sort_by(|a, b| {
        b.major_version
            .cmp(&a.major_version)
            .then_with(|| b.version.cmp(&a.version))
            .then_with(|| a.executable.cmp(&b.executable))
    });
    found
}

fn collect_candidates_in_dir(dir: &Path, source: &str, out: &mut Vec<(PathBuf, String)>) {
    if !dir.is_dir() {
        return;
    }

    // Check dir itself in case it is already a JAVA_HOME or bin folder.
    if let Some(exe) = resolve_probe_executable(dir) {
        out.push((exe, source.to_string()));
    }

    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };

    for entry in entries.flatten() {
        let child = entry.path();
        if !child.is_dir() {
            continue;
        }
        if child.join(INCOMPLETE_INSTALL_MARKER).exists() {
            continue;
        }
        if let Some(exe) = resolve_probe_executable(&child) {
            out.push((exe, source.to_string()));
            continue;
        }
        // Check one extra nested subdirectory level (e.g. `<root>/<pkg>/<jdk>/bin/java.exe`
        // or macOS `*.jre/Contents/Home/bin/java`).
        if let Ok(inner_entries) = std::fs::read_dir(&child) {
            for inner in inner_entries.flatten() {
                let inner_path = inner.path();
                if inner_path.is_dir()
                    && !inner_path.join(INCOMPLETE_INSTALL_MARKER).exists()
                    && let Some(exe) = resolve_probe_executable(&inner_path)
                {
                    out.push((exe, source.to_string()));
                }
            }
        }
    }
}

fn modrinth_app_java_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    #[cfg(windows)]
    if let Some(appdata) = env::var_os("APPDATA") {
        let base = PathBuf::from(appdata);
        dirs.push(base.join("ModrinthApp").join("meta").join("java_versions"));
        dirs.push(
            base.join("com.modrinth.theseus")
                .join("meta")
                .join("java_versions"),
        );
    }
    #[cfg(target_os = "macos")]
    if let Some(home) = env::var_os("HOME") {
        let base = PathBuf::from(home).join("Library").join("Application Support");
        dirs.push(base.join("ModrinthApp").join("meta").join("java_versions"));
        dirs.push(
            base.join("com.modrinth.theseus")
                .join("meta")
                .join("java_versions"),
        );
    }
    #[cfg(target_os = "linux")]
    if let Some(home) = env::var_os("HOME") {
        let base = PathBuf::from(home);
        dirs.push(
            base.join(".local")
                .join("share")
                .join("ModrinthApp")
                .join("meta")
                .join("java_versions"),
        );
        dirs.push(
            base.join(".config")
                .join("ModrinthApp")
                .join("meta")
                .join("java_versions"),
        );
        dirs.push(
            base.join(".local")
                .join("share")
                .join("com.modrinth.theseus")
                .join("meta")
                .join("java_versions"),
        );
    }
    dirs
}

#[cfg(windows)]
fn collect_windows_registry_candidates(out: &mut Vec<(PathBuf, String)>) {
    use winreg::RegKey;
    use winreg::enums::{HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_32KEY, KEY_WOW64_64KEY};

    let key_paths = [
        r"SOFTWARE\JavaSoft\Java Runtime Environment",
        r"SOFTWARE\JavaSoft\Java Development Kit",
        r"SOFTWARE\JavaSoft\JRE",
        r"SOFTWARE\JavaSoft\JDK",
        r"SOFTWARE\Eclipse Foundation\JDK",
        r"SOFTWARE\Eclipse Adoptium\JRE",
        r"SOFTWARE\Eclipse Adoptium\JDK",
        r"SOFTWARE\Microsoft\JDK",
    ];

    let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
    for key_path in key_paths {
        for view in [KEY_WOW64_64KEY, KEY_WOW64_32KEY] {
            let Ok(root) = hklm.open_subkey_with_flags(key_path, KEY_READ | view) else {
                continue;
            };
            for subkey_name in root.enum_keys().flatten() {
                let Ok(subkey) = root.open_subkey_with_flags(&subkey_name, KEY_READ | view) else {
                    continue;
                };
                for value_name in ["JavaHome", "InstallationPath"] {
                    if let Ok(home) = subkey.get_value::<String, _>(value_name)
                        && let Some(exe) = resolve_probe_executable(Path::new(&home))
                    {
                        out.push((exe, "registry".to_string()));
                    }
                }
                if let Ok(msi) = subkey.open_subkey_with_flags(r"hotspot\MSI", KEY_READ | view)
                    && let Ok(path) = msi.get_value::<String, _>("Path")
                    && let Some(exe) = resolve_probe_executable(Path::new(&path))
                {
                    out.push((exe, "registry".to_string()));
                }
            }
        }
    }
}

/// Discovers local Java runtimes across `extra_dirs`, `JAVA_HOME`, `PATH`, standard OS
/// install directories, and (on Windows) the Registry (`KEY_WOW64_64KEY` and `KEY_WOW64_32KEY`).
///
/// Candidates are deduplicated by `dunce::canonicalize` and probed via `java.exe` (never `javaw.exe`).
pub fn detect_java_installations(extra_dirs: &[PathBuf]) -> Vec<JavaInstallation> {
    let mut candidates: Vec<(PathBuf, String)> = Vec::new();

    for dir in extra_dirs {
        collect_candidates_in_dir(dir, "managed", &mut candidates);
    }

    for dir in modrinth_app_java_dirs() {
        collect_candidates_in_dir(&dir, "modrinth-app", &mut candidates);
    }

    if let Some(java_home) = env::var_os("JAVA_HOME")
        && let Some(exe) = resolve_probe_executable(Path::new(&java_home))
    {
        candidates.push((exe, "JAVA_HOME".to_string()));
    }

    if let Some(path_var) = env::var_os("PATH") {
        for dir in env::split_paths(&path_var) {
            let direct = dir.join(JAVA_PROBE_BIN);
            if direct.is_file() {
                candidates.push((direct, "PATH".to_string()));
            }
        }
    }

    #[cfg(windows)]
    {
        let system_dirs = [
            r"C:\Program Files\Java",
            r"C:\Program Files (x86)\Java",
            r"C:\Program Files\Eclipse Adoptium",
            r"C:\Program Files (x86)\Eclipse Adoptium",
            r"C:\Program Files\Microsoft",
            r"C:\Program Files\Zulu",
            r"C:\Program Files\Amazon Corretto",
            r"C:\Program Files\BellSoft",
        ];
        for dir in system_dirs {
            collect_candidates_in_dir(Path::new(dir), "system", &mut candidates);
        }
        collect_windows_registry_candidates(&mut candidates);
    }

    #[cfg(target_os = "macos")]
    {
        let system_dirs = [
            "/Library/Java/JavaVirtualMachines",
            "/Library/Internet Plug-Ins/JavaAppletPlugin.plugin/Contents/Home",
            "/System/Library/Frameworks/JavaVM.framework/Versions/Current/Commands",
        ];
        for dir in system_dirs {
            collect_candidates_in_dir(Path::new(dir), "system", &mut candidates);
        }
    }

    #[cfg(target_os = "linux")]
    {
        let system_dirs = [
            "/usr/lib/jvm",
            "/usr/lib64/jvm",
            "/usr/java",
            "/opt/jdk",
            "/opt/jdks",
        ];
        for dir in system_dirs {
            collect_candidates_in_dir(Path::new(dir), "system", &mut candidates);
        }
    }

    let mut seen: HashSet<PathBuf> = HashSet::new();
    let mut found: Vec<JavaInstallation> = Vec::new();

    for (candidate, source) in candidates {
        let canonical = dunce::canonicalize(&candidate).unwrap_or(candidate);
        if !seen.insert(canonical.clone()) {
            continue;
        }
        if let Some(info) = probe_java_executable(&canonical, &source) {
            found.push(info);
        }
    }

    found.sort_by(|a, b| {
        b.major_version
            .cmp(&a.major_version)
            .then_with(|| b.version.cmp(&a.version))
            .then_with(|| a.executable.cmp(&b.executable))
    });

    found
}

#[derive(Debug, PartialEq, Eq)]
struct AzulPackageQuery {
    os: &'static str,
    arch: &'static str,
    archive_type: &'static str,
    package_type: &'static str,
}

impl AzulPackageQuery {
    fn for_platform(os: &str, arch: &str, major_version: u32) -> Self {
        match (os, arch) {
            ("linux", "aarch64") => Self {
                os: "linux-glibc",
                arch: "aarch64",
                archive_type: "tar.gz",
                package_type: "jre",
            },
            ("linux", _) => Self {
                os: "linux",
                arch: "x86_64",
                archive_type: "tar.gz",
                package_type: "jre",
            },
            // Older Java has no native Windows ARM64 build; run x86_64 under emulation.
            ("windows", "aarch64") if major_version < 17 => Self {
                os: "windows",
                arch: "x86_64",
                archive_type: "zip",
                package_type: "jre",
            },
            // Azul publishes a Windows ARM64 JDK for Java 17, but no JRE.
            ("windows", "aarch64") if major_version == 17 => Self {
                os: "windows",
                arch: "aarch64",
                archive_type: "zip",
                package_type: "jdk",
            },
            ("windows", "aarch64") => Self {
                os: "windows",
                arch: "aarch64",
                archive_type: "zip",
                package_type: "jre",
            },
            ("windows", _) => Self {
                os: "windows",
                arch: "x86_64",
                archive_type: "zip",
                package_type: "jre",
            },
            ("macos", "aarch64") => Self {
                os: "macos",
                arch: "aarch64",
                archive_type: "zip",
                package_type: "jre",
            },
            ("macos", _) => Self {
                os: "macos",
                arch: "x86_64",
                archive_type: "zip",
                package_type: "jre",
            },
            _ => Self {
                os: "linux",
                arch: "x86_64",
                archive_type: "tar.gz",
                package_type: "jre",
            },
        }
    }
}

#[derive(Debug, Deserialize)]
struct AzulPackage {
    download_url: String,
    name: String,
}

fn ensure_entry_in_package(path: &Path, directory_name: &str) -> Result<()> {
    let mut components = path
        .components()
        .filter(|c| !matches!(c, Component::CurDir));
    match components.next() {
        None => Ok(()),
        Some(Component::Normal(first)) if first == directory_name => {
            if components.any(|c| matches!(c, Component::ParentDir | Component::RootDir | Component::Prefix(_))) {
                bail!("Java archive entry escapes package directory: {}", path.display());
            }
            Ok(())
        }
        _ => bail!(
            "Java archive entry {} is outside the '{directory_name}' package",
            path.display()
        ),
    }
}

fn extract_java_archive(
    archive_path: &Path,
    archive_type: &str,
    directory_name: &str,
    java_versions_dir: &Path,
) -> Result<()> {
    let file = std::fs::File::open(archive_path)
        .with_context(|| format!("Failed to open Java archive: {}", archive_path.display()))?;

    if archive_type == "tar.gz" {
        let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(file));
        for entry in archive.entries().context("Failed to read Java tar.gz entries")? {
            let entry = entry.context("Failed to read Java tar.gz entry")?;
            let kind = entry.header().entry_type();
            if kind.is_pax_global_extensions() || kind.is_pax_local_extensions() {
                continue;
            }
            if kind.is_symlink() || kind.is_hard_link() {
                bail!("Java tar.gz contains disallowed link entry");
            }
            let path = entry.path().context("Invalid path in Java tar.gz")?;
            ensure_entry_in_package(&path, directory_name)?;
        }

        let file = std::fs::File::open(archive_path)?;
        let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(file));
        archive
            .unpack(java_versions_dir)
            .context("Failed to extract Java tar.gz archive")?;
    } else {
        let mut archive = zip::ZipArchive::new(file).context("Failed to open Java zip archive")?;
        for idx in 0..archive.len() {
            let entry = archive
                .by_index_raw(idx)
                .context("Failed to read Java zip entry")?;
            let enclosed = entry
                .enclosed_name()
                .context("Java zip archive contains an entry with an unsafe path")?;
            ensure_entry_in_package(&enclosed, directory_name)?;
        }
        archive
            .extract(java_versions_dir)
            .context("Failed to extract Java zip archive")?;
    }

    Ok(())
}

fn find_extracted_java_exe(install_dir: &Path) -> Option<PathBuf> {
    if let Some(exe) = resolve_probe_executable(install_dir) {
        return Some(exe);
    }
    #[cfg(target_os = "macos")]
    if let Ok(entries) = std::fs::read_dir(install_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().is_some_and(|e| e == "jre")
                && let Some(exe) = resolve_probe_executable(&path)
            {
                return Some(exe);
            }
        }
    }
    None
}

/// Downloads, extracts, and verifies an Azul Zulu Java runtime matching `major_version`.
///
/// Uses an `.rustrinth-incomplete` marker file inside the target directory that is removed
/// only after both extraction and `java.exe -XshowSettings:properties -version` succeed.
pub async fn install_azul_zulu<F>(
    client: &Client,
    paths: &AppPaths,
    major_version: u32,
    mut on_progress: F,
) -> Result<JavaInstallation>
where
    F: FnMut(u64, Option<u64>) + Send,
{
    let query = AzulPackageQuery::for_platform(
        std::env::consts::OS,
        std::env::consts::ARCH,
        major_version,
    );
    let metadata_url = format!(
        "https://api.azul.com/metadata/v1/zulu/packages?arch={}&java_version={major_version}&os={}&archive_type={}&javafx_bundled=false&java_package_type={}&crac_supported=false&release_status=ga&availability_types=CA&page_size=1",
        query.arch, query.os, query.archive_type, query.package_type
    );

    let packages: Vec<AzulPackage> = client
        .get(&metadata_url)
        .send()
        .await
        .context("Failed to query Azul Zulu metadata API")?
        .error_for_status()
        .context("Azul Zulu metadata API returned error status")?
        .json()
        .await
        .context("Failed to parse Azul Zulu metadata response")?;

    let package = packages.into_iter().next().with_context(|| {
        format!(
            "No Azul Zulu package found for Java {major_version} ({}/{})",
            query.os, query.arch
        )
    })?;

    let suffix = format!(".{}", query.archive_type);
    let file_name = Path::new(&package.name)
        .file_name()
        .and_then(|n| n.to_str())
        .context("Invalid Java archive filename from Azul API")?;
    let directory_name = file_name
        .strip_suffix(&suffix)
        .filter(|dir| {
            !dir.is_empty()
                && !dir.contains(['\\', '/', ':'])
                && matches!(
                    Path::new(dir).components().next(),
                    Some(Component::Normal(_))
                )
        })
        .context("Unsafe Java archive directory name from Azul API")?
        .to_string();

    let _guard = JAVA_INSTALL_LOCK.lock().await;
    tokio::fs::create_dir_all(&paths.java_versions_dir).await?;
    tokio::fs::create_dir_all(&paths.staging_dir).await?;

    let install_dir = paths.java_versions_dir.join(&directory_name);
    let marker = install_dir.join(INCOMPLETE_INSTALL_MARKER);

    if !marker.exists()
        && let Some(exe) = find_extracted_java_exe(&install_dir)
        && let Some(info) = probe_java_executable(&exe, "managed")
    {
        return Ok(info);
    }

    let archive_dest = paths.staging_dir.join(file_name);
    let spec = DownloadSpec {
        url: package.download_url,
        fallback_urls: Vec::new(),
        dest: archive_dest.clone(),
        expected_sha1: None,
        expected_sha512: None,
        expected_size: None,
        label: format!("Azul Zulu Java {major_version}"),
        download_meta: None,
    };

    download_file_verified(client, &paths.staging_dir, &spec, |progress| {
        on_progress(progress.downloaded_bytes, progress.total_bytes);
    })
    .await
    .context("Failed to download Azul Zulu runtime")?;

    if install_dir.exists() {
        tokio::fs::remove_dir_all(&install_dir).await.ok();
    }
    tokio::fs::create_dir_all(&install_dir).await?;
    tokio::fs::write(&marker, b"").await?;

    let archive_type = query.archive_type.to_string();
    let dir_name_clone = directory_name.clone();
    let versions_dir = paths.java_versions_dir.clone();
    let archive_clone = archive_dest.clone();

    let extract_res = tokio::task::spawn_blocking(move || {
        extract_java_archive(&archive_clone, &archive_type, &dir_name_clone, &versions_dir)
    })
    .await
    .context("Java extraction task panicked")?;

    let _ = tokio::fs::remove_file(&archive_dest).await;

    if let Err(err) = extract_res {
        let _ = tokio::fs::remove_dir_all(&install_dir).await;
        return Err(err);
    }

    let exe = match find_extracted_java_exe(&install_dir) {
        Some(exe) => exe,
        None => {
            let _ = tokio::fs::remove_dir_all(&install_dir).await;
            bail!("Extracted Azul Zulu archive does not contain '{JAVA_PROBE_BIN}'");
        }
    };

    let info = match probe_java_executable(&exe, "managed") {
        Some(info) => info,
        None => {
            let _ = tokio::fs::remove_dir_all(&install_dir).await;
            bail!(
                "Failed to verify extracted Azul Zulu runtime at {}",
                exe.display()
            );
        }
    };

    tokio::fs::remove_file(&marker).await?;
    Ok(info)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn required_java_major_prefers_declared_and_uses_version_thresholds() {
        assert_eq!(required_java_major("1.12.2", Some(17)), 17);
        assert_eq!(required_java_major("1.21.4", None), 21);
        assert_eq!(required_java_major("1.20.5", None), 21);
        assert_eq!(required_java_major("1.20.6", None), 21);
        assert_eq!(required_java_major("1.20.4", None), 17);
        assert_eq!(required_java_major("1.19.2", None), 17);
        assert_eq!(required_java_major("1.18", None), 17);
        assert_eq!(required_java_major("1.17.1", None), 16);
        assert_eq!(required_java_major("1.16.5", None), 8);
        assert_eq!(required_java_major("1.12.2", None), 8);
        assert_eq!(required_java_major("1.8.9", None), 8);
    }

    #[test]
    fn parse_java_properties_handles_java_8_17_and_21_vendors() {
        let java8 = r#"
Property settings:
    java.runtime.name = OpenJDK Runtime Environment
    java.version = 1.8.0_412
    os.arch = amd64
openjdk version "1.8.0_412"
"#;
        assert_eq!(
            parse_java_properties(java8),
            Some(("1.8.0_412".to_string(), 8, "amd64".to_string()))
        );

        let java17_adoptium = r#"
Property settings:
    java.vendor = Eclipse Adoptium
    java.version = 17.0.13
    os.arch = aarch64
"#;
        assert_eq!(
            parse_java_properties(java17_adoptium),
            Some(("17.0.13".to_string(), 17, "aarch64".to_string()))
        );

        let java21_zulu = r#"
Property settings:
    java.vendor = Azul Systems, Inc.
    java.version = 21.0.5
    os.arch = amd64
"#;
        assert_eq!(
            parse_java_properties(java21_zulu),
            Some(("21.0.5".to_string(), 21, "amd64".to_string()))
        );

        let java21_ms = r#"
Property settings:
    java.vendor = Microsoft
    java.version = 21.0.4-lts
    os.arch = x86_64
"#;
        assert_eq!(
            parse_java_properties(java21_ms),
            Some(("21.0.4-lts".to_string(), 21, "x86_64".to_string()))
        );

        assert_eq!(parse_java_properties("no properties here"), None);
        assert_eq!(parse_java_properties("java.version = 21.0.5\n"), None);
    }

    #[test]
    fn azul_query_handles_windows_arm64_rules() {
        assert_eq!(
            AzulPackageQuery::for_platform("windows", "aarch64", 8),
            AzulPackageQuery {
                os: "windows",
                arch: "x86_64",
                archive_type: "zip",
                package_type: "jre",
            }
        );
        assert_eq!(
            AzulPackageQuery::for_platform("windows", "aarch64", 16),
            AzulPackageQuery {
                os: "windows",
                arch: "x86_64",
                archive_type: "zip",
                package_type: "jre",
            }
        );
        assert_eq!(
            AzulPackageQuery::for_platform("windows", "aarch64", 17),
            AzulPackageQuery {
                os: "windows",
                arch: "aarch64",
                archive_type: "zip",
                package_type: "jdk",
            }
        );
        assert_eq!(
            AzulPackageQuery::for_platform("windows", "aarch64", 21),
            AzulPackageQuery {
                os: "windows",
                arch: "aarch64",
                archive_type: "zip",
                package_type: "jre",
            }
        );
    }

    #[test]
    fn ensure_entry_in_package_blocks_zip_slip() {
        assert!(ensure_entry_in_package(Path::new("zulu21/bin/java.exe"), "zulu21").is_ok());
        assert!(ensure_entry_in_package(Path::new("./zulu21/lib/rt.jar"), "zulu21").is_ok());
        assert!(ensure_entry_in_package(Path::new("other/bin/java"), "zulu21").is_err());
        assert!(ensure_entry_in_package(Path::new("zulu21/../../evil"), "zulu21").is_err());
        assert!(ensure_entry_in_package(Path::new("../evil"), "zulu21").is_err());
    }

    #[test]
    fn collect_candidates_finds_nested_wrapper_layout() {
        let temp = tempfile::tempdir().unwrap();
        let nested_bin = temp.path().join("zulu21-pkg").join("zulu21.38").join("bin");
        std::fs::create_dir_all(&nested_bin).unwrap();
        let exe = nested_bin.join(JAVA_PROBE_BIN);
        std::fs::write(&exe, b"stub").unwrap();

        let mut out = Vec::new();
        collect_candidates_in_dir(temp.path(), "modrinth-app", &mut out);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].0, exe);
        assert_eq!(out[0].1, "modrinth-app");
    }
}
