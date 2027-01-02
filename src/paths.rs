//! Application directory layout and safe instance slugification.

use anyhow::{Context, Result};
use directories::ProjectDirs;
use std::path::PathBuf;

/// Maximum length of a generated instance directory slug.
const MAX_SLUG_LEN: usize = 64;

/// Windows reserved device filenames that cannot be used as directory names.
const WINDOWS_RESERVED_NAMES: &[&str] = &[
    "con", "prn", "aux", "nul", "com1", "com2", "com3", "com4", "com5", "com6", "com7", "com8",
    "com9", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9",
];

/// Resolved on-disk directory layout for RustRinth.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppPaths {
    pub data_dir: PathBuf,
    pub db_path: PathBuf,
    pub instances_dir: PathBuf,
    pub meta_dir: PathBuf,
    pub versions_dir: PathBuf,
    pub libraries_dir: PathBuf,
    pub assets_dir: PathBuf,
    pub log_configs_dir: PathBuf,
    pub natives_dir: PathBuf,
    pub java_versions_dir: PathBuf,
    pub icons_dir: PathBuf,
    pub staging_dir: PathBuf,
    pub launcher_logs_dir: PathBuf,
}

impl AppPaths {
    /// Resolves OS-standard data paths using `directories::ProjectDirs`.
    pub fn resolve() -> Result<Self> {
        let proj_dirs = ProjectDirs::from("io", "rustrinth", "RustRinth")
            .context("Could not determine OS application data directory")?;
        Ok(Self::from_root(proj_dirs.data_dir().to_path_buf()))
    }

    /// Derives the complete directory layout from an explicit root directory.
    pub fn from_root(root: PathBuf) -> Self {
        let data_dir = root;
        let meta_dir = data_dir.join("meta");

        Self {
            db_path: data_dir.join("rustrinth.db"),
            instances_dir: data_dir.join("instances"),
            versions_dir: meta_dir.join("versions"),
            libraries_dir: meta_dir.join("libraries"),
            assets_dir: meta_dir.join("assets"),
            log_configs_dir: meta_dir.join("log_configs"),
            natives_dir: meta_dir.join("natives"),
            java_versions_dir: meta_dir.join("java_versions"),
            icons_dir: data_dir.join("icons"),
            staging_dir: data_dir.join("store").join("staging"),
            launcher_logs_dir: data_dir.join("launcher_logs"),
            meta_dir,
            data_dir,
        }
    }

    /// Ensures all managed directories exist on disk.
    pub fn ensure_dirs(&self) -> Result<()> {
        let dirs = [
            &self.data_dir,
            &self.instances_dir,
            &self.meta_dir,
            &self.versions_dir,
            &self.libraries_dir,
            &self.assets_dir,
            &self.log_configs_dir,
            &self.natives_dir,
            &self.java_versions_dir,
            &self.icons_dir,
            &self.staging_dir,
            &self.launcher_logs_dir,
        ];

        for dir in dirs {
            std::fs::create_dir_all(dir)
                .with_context(|| format!("Failed to create directory: {}", dir.display()))?;
        }

        for sub in ["indexes", "objects"] {
            let path = self.assets_dir.join(sub);
            std::fs::create_dir_all(&path)
                .with_context(|| format!("Failed to create directory: {}", path.display()))?;
        }

        Ok(())
    }

    /// Returns the root game directory for an instance slug.
    pub fn instance_dir(&self, slug: &str) -> PathBuf {
        self.instances_dir.join(slug)
    }
}

/// Converts an arbitrary instance name into a filesystem-safe directory slug.
///
/// The result contains only lowercase ASCII letters, digits, and single `-` separators,
/// never starts or ends with `-`, avoids Windows reserved device names, and falls back
/// to `"instance"` if no usable characters remain.
pub fn slugify_instance_name(name: &str) -> String {
    let mut slug = String::new();
    let mut prev_dash = false;

    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !slug.is_empty() && !prev_dash {
            slug.push('-');
            prev_dash = true;
        }
    }

    while slug.ends_with('-') {
        slug.pop();
    }

    if slug.len() > MAX_SLUG_LEN {
        slug.truncate(MAX_SLUG_LEN);
        while slug.ends_with('-') {
            slug.pop();
        }
    }

    if slug.is_empty() {
        return "instance".to_string();
    }

    if WINDOWS_RESERVED_NAMES.contains(&slug.as_str()) {
        slug.push_str("-instance");
    }

    slug
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn from_root_builds_expected_layout() {
        let root = PathBuf::from("test-root");
        let paths = AppPaths::from_root(root.clone());

        assert_eq!(paths.data_dir, root);
        assert_eq!(paths.db_path, root.join("rustrinth.db"));
        assert_eq!(paths.instances_dir, root.join("instances"));
        assert_eq!(paths.meta_dir, root.join("meta"));
        assert_eq!(paths.versions_dir, root.join("meta").join("versions"));
        assert_eq!(paths.libraries_dir, root.join("meta").join("libraries"));
        assert_eq!(paths.assets_dir, root.join("meta").join("assets"));
        assert_eq!(paths.log_configs_dir, root.join("meta").join("log_configs"));
        assert_eq!(paths.natives_dir, root.join("meta").join("natives"));
        assert_eq!(
            paths.java_versions_dir,
            root.join("meta").join("java_versions")
        );
        assert_eq!(paths.icons_dir, root.join("icons"));
        assert_eq!(paths.staging_dir, root.join("store").join("staging"));
        assert_eq!(paths.launcher_logs_dir, root.join("launcher_logs"));
        assert_eq!(
            paths.instance_dir("fabric-1-21-4"),
            root.join("instances").join("fabric-1-21-4")
        );
    }

    #[test]
    fn ensure_dirs_creates_all_directories() -> Result<()> {
        let temp = TempDir::new()?;
        let paths = AppPaths::from_root(temp.path().join("rustrinth-data"));

        paths.ensure_dirs()?;

        for dir in [
            &paths.data_dir,
            &paths.instances_dir,
            &paths.meta_dir,
            &paths.versions_dir,
            &paths.libraries_dir,
            &paths.assets_dir,
            &paths.log_configs_dir,
            &paths.natives_dir,
            &paths.java_versions_dir,
            &paths.icons_dir,
            &paths.staging_dir,
            &paths.launcher_logs_dir,
        ] {
            assert!(dir.is_dir(), "expected directory to exist: {}", dir.display());
        }
        assert!(paths.assets_dir.join("indexes").is_dir());
        assert!(paths.assets_dir.join("objects").is_dir());
        Ok(())
    }

    #[test]
    fn slugify_instance_name_handles_edge_cases() {
        assert_eq!(slugify_instance_name("Fabric 1.21.4!"), "fabric-1-21-4");
        assert_eq!(
            slugify_instance_name("  ../../My: Cool *Pack*  "),
            "my-cool-pack"
        );
        assert_eq!(slugify_instance_name("CON"), "con-instance");
        assert_eq!(slugify_instance_name("nul"), "nul-instance");
        assert_eq!(slugify_instance_name("LPT1"), "lpt1-instance");
        assert_eq!(slugify_instance_name("!!!"), "instance");
        assert_eq!(slugify_instance_name(""), "instance");

        let long = "a".repeat(100);
        let slug = slugify_instance_name(&long);
        assert_eq!(slug.len(), MAX_SLUG_LEN);
    }
}
