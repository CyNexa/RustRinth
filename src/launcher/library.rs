//! Maven coordinate parsing, OS/feature rule evaluation, and library URL resolution.


use anyhow::{Result, bail};
use std::collections::HashMap;

use crate::api::meta::{Library, Rule};

/// Returns the Mojang-compatible OS identifier for the current platform.
pub fn current_os_name() -> &'static str {
    if cfg!(target_os = "windows") {
        "windows"
    } else if cfg!(target_os = "macos") {
        "osx"
    } else {
        "linux"
    }
}

/// Returns the normalized CPU architecture name for the current platform.
pub fn current_os_arch() -> &'static str {
    normalize_arch(std::env::consts::ARCH)
}

/// Normalizes architecture aliases (e.g. `amd64` -> `x86_64`, `aarch64` -> `arm64`).
pub fn normalize_arch(arch: &str) -> &'static str {
    match arch.trim().to_ascii_lowercase().as_str() {
        "x86_64" | "amd64" | "x64" => "x86_64",
        "aarch64" | "arm64" => "arm64",
        "x86" | "i386" | "i486" | "i586" | "i686" => "x86",
        "arm" | "armv7l" => "arm",
        _ => "unknown",
    }
}

/// Returns the OS-specific Java classpath separator (`;` on Windows, `:` on Unix).
pub fn classpath_separator(os_name: &str) -> &'static str {
    if os_name.eq_ignore_ascii_case("windows") {
        ";"
    } else {
        ":"
    }
}

/// Parses a Maven coordinate (`group:artifact:version[:classifier][@ext]`) into its
/// relative repository path (`group/path/artifact/version/artifact-version[-classifier].ext`).
pub fn maven_coordinate_to_path(coord: &str) -> Result<String> {
    let trimmed = coord.trim();
    if trimmed.is_empty() {
        bail!("Maven coordinate must not be empty");
    }

    let (base, ext) = match trimmed.split_once('@') {
        Some((b, e)) => {
            if e.is_empty() || e.contains('/') || e.contains('\\') || e.contains("..") {
                bail!("Invalid extension in Maven coordinate: '{coord}'");
            }
            (b, e)
        }
        None => (trimmed, "jar"),
    };

    let parts: Vec<&str> = base.split(':').collect();
    let (group, artifact, version, classifier) = match parts.as_slice() {
        [g, a, v] => (*g, *a, *v, None),
        [g, a, v, c] => (*g, *a, *v, Some(*c)),
        _ => bail!("Invalid Maven coordinate format (expected group:artifact:version[:classifier][@ext]): '{coord}'"),
    };

    for segment in [group, artifact, version].into_iter().chain(classifier) {
        if segment.is_empty()
            || segment.contains('/')
            || segment.contains('\\')
            || segment.contains("..")
            || segment.chars().any(char::is_whitespace)
        {
            bail!("Unsafe or empty segment '{segment}' in Maven coordinate: '{coord}'");
        }
    }

    let group_path = group.replace('.', "/");
    let filename = match classifier {
        Some(c) => format!("{artifact}-{version}-{c}.{ext}"),
        None => format!("{artifact}-{version}.{ext}"),
    };

    Ok(format!("{group_path}/{artifact}/{version}/{filename}"))
}

/// Returns a version-independent deduplication key for a Maven coordinate.
///
/// Matches `group:artifact` for plain libraries and distinguishes classifiers and extensions
/// so e.g. `org.lwjgl:lwjgl:3.3.3` does not collide with `org.lwjgl:lwjgl:3.3.3:natives-windows`.
pub fn library_dedup_key(coord: &str) -> Option<String> {
    let trimmed = coord.trim();
    let (base, ext) = match trimmed.split_once('@') {
        Some((b, e)) => (b, e),
        None => (trimmed, "jar"),
    };
    let parts: Vec<&str> = base.split(':').collect();
    match parts.as_slice() {
        [g, a, _v] => Some(format!("{g}:{a}@{ext}")),
        [g, a, _v, c] => Some(format!("{g}:{a}:{c}@{ext}")),
        _ => None,
    }
}

fn os_name_matches(rule_os: &str, os_name: &str) -> bool {
    let norm = |s: &str| match s.trim().to_ascii_lowercase().as_str() {
        "macos" | "osx" | "darwin" => "osx",
        "win" | "windows" => "windows",
        "linux" => "linux",
        _ => "",
    };
    let a = norm(rule_os);
    let b = norm(os_name);
    !a.is_empty() && a == b
}

fn os_arch_matches(rule_arch: &str, os_arch: &str) -> bool {
    let a = normalize_arch(rule_arch);
    let b = normalize_arch(os_arch);
    a != "unknown" && a == b
}

fn rule_matches(
    rule: &Rule,
    os_name: &str,
    os_arch: &str,
    features: &HashMap<String, bool>,
) -> bool {
    if let Some(os) = &rule.os {
        if let Some(name) = &os.name
            && !os_name_matches(name, os_name)
        {
            return false;
        }
        if let Some(arch) = &os.arch
            && !os_arch_matches(arch, os_arch)
        {
            return false;
        }
    }

    if let Some(rule_features) = &rule.features {
        for (key, expected) in rule_features {
            let actual = features.get(key).copied().unwrap_or(false);
            if actual != *expected {
                return false;
            }
        }
    }

    true
}

/// Evaluates a Mojang rule list using `allow`/`disallow` semantics where the last
/// matching rule wins.
///
/// - Empty `rules` returns `true`.
/// - If all rules are `disallow` and none match, returns `true`.
/// - Otherwise starts disallowed (`false`) and updates on each matching rule.
pub fn parse_rules(
    rules: &[Rule],
    os_name: &str,
    os_arch: &str,
    features: &HashMap<String, bool>,
) -> bool {
    if rules.is_empty() {
        return true;
    }

    let all_disallow = rules
        .iter()
        .all(|r| r.action.eq_ignore_ascii_case("disallow"));
    let mut allowed = all_disallow;

    for rule in rules {
        if rule_matches(rule, os_name, os_arch, features) {
            if rule.action.eq_ignore_ascii_case("allow") {
                allowed = true;
            } else if rule.action.eq_ignore_ascii_case("disallow") {
                allowed = false;
            }
        }
    }

    allowed
}

/// Returns `true` if the library declares platform-specific native classifiers.
pub fn is_native_library(lib: &Library) -> bool {
    lib.natives.as_ref().is_some_and(|n| !n.is_empty())
}

/// Resolves the native classifier string for `lib` on the given OS and architecture.
pub fn native_classifier(lib: &Library, os_name: &str, os_arch: &str) -> Option<String> {
    let natives = lib.natives.as_ref()?;
    let key = if os_name.eq_ignore_ascii_case("macos") {
        "osx"
    } else {
        os_name
    };
    let template = natives.get(key)?;
    let width = if normalize_arch(os_arch) == "x86" || normalize_arch(os_arch) == "arm" {
        "32"
    } else {
        "64"
    };
    Some(template.replace("${arch}", width))
}

/// Resolves the download URL for a library artifact.
///
/// Uses `downloads.artifact.url` when present, falling back to `lib.url` or
/// `https://libraries.minecraft.net/{maven_path}`.
pub fn library_download_url(lib: &Library) -> Option<String> {
    if let Some(url) = lib
        .downloads
        .as_ref()
        .and_then(|d| d.artifact.as_ref())
        .and_then(|a| a.url.as_deref())
        .filter(|u| !u.is_empty())
    {
        return Some(url.to_string());
    }

    if !lib.downloadable {
        return None;
    }

    let path = lib
        .downloads
        .as_ref()
        .and_then(|d| d.artifact.as_ref())
        .and_then(|a| a.path.as_deref())
        .filter(|p| !p.is_empty())
        .map(ToOwned::to_owned)
        .or_else(|| maven_coordinate_to_path(&lib.name).ok())?;

    let base = lib
        .url
        .as_deref()
        .filter(|u| !u.is_empty())
        .unwrap_or("https://libraries.minecraft.net/");

    Some(format!("{}/{}", base.trim_end_matches('/'), path))
}

/// Resolved download metadata for a library's native classifier JAR.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeDownload {
    pub maven_path: String,
    pub url: String,
    pub sha1: Option<String>,
    pub size: Option<u64>,
}

/// Resolves native classifier download info for the given OS and architecture.
pub fn library_native_download(
    lib: &Library,
    os_name: &str,
    os_arch: &str,
) -> Option<NativeDownload> {
    let classifier = native_classifier(lib, os_name, os_arch)?;
    let explicit = lib
        .downloads
        .as_ref()
        .and_then(|d| d.classifiers.as_ref())
        .and_then(|c| c.get(&classifier));

    let maven_path = explicit
        .and_then(|a| a.path.clone())
        .filter(|p| !p.is_empty())
        .or_else(|| {
            let coord = format!("{}:{classifier}", lib.name);
            maven_coordinate_to_path(&coord).ok()
        })?;

    let url = explicit
        .and_then(|a| a.url.clone())
        .filter(|u| !u.is_empty())
        .or_else(|| {
            let base = lib
                .url
                .as_deref()
                .filter(|u| !u.is_empty())
                .unwrap_or("https://libraries.minecraft.net/");
            Some(format!("{}/{}", base.trim_end_matches('/'), maven_path))
        })?;

    Some(NativeDownload {
        maven_path,
        url,
        sha1: explicit.and_then(|a| a.sha1.clone()).filter(|s| !s.is_empty()),
        size: explicit.and_then(|a| a.size),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::meta::OsRule;

    fn rule(
        action: &str,
        os_name: Option<&str>,
        os_arch: Option<&str>,
        features: Option<Vec<(&str, bool)>>,
    ) -> Rule {
        Rule {
            action: action.to_string(),
            os: if os_name.is_some() || os_arch.is_some() {
                Some(OsRule {
                    name: os_name.map(ToOwned::to_owned),
                    version: None,
                    arch: os_arch.map(ToOwned::to_owned),
                })
            } else {
                None
            },
            features: features.map(|items| {
                items
                    .into_iter()
                    .map(|(k, v)| (k.to_string(), v))
                    .collect()
            }),
        }
    }

    #[test]
    fn maven_coordinate_to_path_handles_classifiers_and_extensions() {
        assert_eq!(
            maven_coordinate_to_path("org.lwjgl:lwjgl:3.3.3").unwrap(),
            "org/lwjgl/lwjgl/3.3.3/lwjgl-3.3.3.jar"
        );
        assert_eq!(
            maven_coordinate_to_path("org.lwjgl:lwjgl:3.3.3:natives-windows").unwrap(),
            "org/lwjgl/lwjgl/3.3.3/lwjgl-3.3.3-natives-windows.jar"
        );
        assert_eq!(
            maven_coordinate_to_path("net.neoforged:neoform:1.21.4:mappings@tsrg.lzma").unwrap(),
            "net/neoforged/neoform/1.21.4/neoform-1.21.4-mappings.tsrg.lzma"
        );
        assert_eq!(
            maven_coordinate_to_path("com.example:data:1.0@zip").unwrap(),
            "com/example/data/1.0/data-1.0.zip"
        );

        assert!(maven_coordinate_to_path("").is_err());
        assert!(maven_coordinate_to_path("only:two").is_err());
        assert!(maven_coordinate_to_path("a:b:c:d:e").is_err());
        assert!(maven_coordinate_to_path("com.evil:..:1.0").is_err());
        assert!(maven_coordinate_to_path("com.evil:pkg:1.0@jar/../../evil").is_err());
    }

    #[test]
    fn parse_rules_truth_table_and_last_match_wins() {
        let empty = HashMap::new();

        // Empty rules always allow.
        assert!(parse_rules(&[], "windows", "x86_64", &empty));

        // Single OS allow.
        let win_only = [rule("allow", Some("windows"), None, None)];
        assert!(parse_rules(&win_only, "windows", "x86_64", &empty));
        assert!(!parse_rules(&win_only, "linux", "x86_64", &empty));

        // Allow all, disallow osx, re-allow osx on arm64 (last matching wins).
        let layered = [
            rule("allow", None, None, None),
            rule("disallow", Some("osx"), None, None),
            rule("allow", Some("osx"), Some("arm64"), None),
        ];
        assert!(parse_rules(&layered, "windows", "x86_64", &empty));
        assert!(parse_rules(&layered, "linux", "x86_64", &empty));
        assert!(!parse_rules(&layered, "osx", "x86_64", &empty));
        assert!(parse_rules(&layered, "osx", "aarch64", &empty));

        // Disallow-only rule allows non-matching platforms.
        let no_osx = [rule("disallow", Some("osx"), None, None)];
        assert!(parse_rules(&no_osx, "windows", "x86_64", &empty));
        assert!(!parse_rules(&no_osx, "macos", "arm64", &empty));

        // Arch alias matching.
        let x64_only = [rule("allow", Some("windows"), Some("amd64"), None)];
        assert!(parse_rules(&x64_only, "windows", "x86_64", &empty));
        assert!(!parse_rules(&x64_only, "windows", "arm64", &empty));

        // Feature flags.
        let demo_only = [rule("allow", None, None, Some(vec![("is_demo_user", true)]))];
        assert!(!parse_rules(&demo_only, "windows", "x86_64", &empty));
        let mut demo_features = HashMap::new();
        demo_features.insert("is_demo_user".to_string(), true);
        assert!(parse_rules(&demo_only, "windows", "x86_64", &demo_features));
    }

    #[test]
    fn library_download_url_uses_explicit_or_fallback() {
        use crate::api::meta::{Artifact, LibraryDownloads};

        let explicit = Library {
            name: "org.example:lib:1.0".to_string(),
            downloads: Some(LibraryDownloads {
                artifact: Some(Artifact {
                    path: Some("org/example/lib/1.0/lib-1.0.jar".to_string()),
                    sha1: None,
                    size: None,
                    url: Some("https://cdn.example.com/lib-1.0.jar".to_string()),
                }),
                classifiers: None,
            }),
            extract: None,
            url: None,
            natives: None,
            rules: None,
            checksums: None,
            include_in_classpath: true,
            downloadable: true,
        };
        assert_eq!(
            library_download_url(&explicit).as_deref(),
            Some("https://cdn.example.com/lib-1.0.jar")
        );

        let fallback = Library {
            name: "org.example:lib:2.0".to_string(),
            downloads: None,
            extract: None,
            url: None,
            natives: None,
            rules: None,
            checksums: None,
            include_in_classpath: true,
            downloadable: true,
        };
        assert_eq!(
            library_download_url(&fallback).as_deref(),
            Some("https://libraries.minecraft.net/org/example/lib/2.0/lib-2.0.jar")
        );

        let custom_repo = Library {
            url: Some("https://maven.fabricmc.net/".to_string()),
            ..fallback
        };
        assert_eq!(
            library_download_url(&custom_repo).as_deref(),
            Some("https://maven.fabricmc.net/org/example/lib/2.0/lib-2.0.jar")
        );
    }
}
