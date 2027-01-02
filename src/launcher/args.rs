//! Classpath, JVM, and game CLI argument construction with CVE mitigations and redaction.


use anyhow::{Context, Result};
use std::collections::{HashMap, HashSet};
use std::path::Path;

use crate::api::meta::{Argument, ArgumentValue, VersionManifest};
use crate::auth::redact_command_args;
use crate::launcher::library::{
    classpath_separator, is_native_library, maven_coordinate_to_path, parse_rules,
};
use crate::paths::AppPaths;

/// JVM flag mitigating CVE-2026-114938 on Java 17+.
pub const DISABLE_BASE64_INTRINSICS: &str = "-XX:-UseBASE64Intrinsics";

/// Minimum Java major version where [`DISABLE_BASE64_INTRINSICS`] must be applied.
pub const MIN_JAVA_FOR_BASE64_INTRINSICS: u32 = 17;

/// Flags managed exclusively by RustRinth that users must not override via custom JVM args.
const BLOCKED_VALUE_FLAGS: &[&str] = &["-cp", "-classpath", "--class-path"];
const BLOCKED_PREFIX_FLAGS: &[&str] = &[
    "-Djava.library.path",
    "-Dmodrinth.internal.ipc.host",
    "-Dmodrinth.internal.ipc.port",
];

fn canonical_string(path: &Path) -> String {
    dunce::canonicalize(path)
        .unwrap_or_else(|_| path.to_path_buf())
        .to_string_lossy()
        .to_string()
}

/// Builds the OS-delimited Java classpath from applicable non-native libraries and `client_jar`.
///
/// Paths are normalized with `dunce::canonicalize` when present on disk and deduplicated
/// while preserving manifest order.
pub fn build_classpath(
    paths: &AppPaths,
    manifest: &VersionManifest,
    client_jar: &Path,
    os_name: &str,
    os_arch: &str,
) -> Result<String> {
    let features = HashMap::new();
    let mut seen = HashSet::new();
    let mut entries = Vec::new();

    for lib in &manifest.libraries {
        if let Some(rules) = &lib.rules
            && !parse_rules(rules, os_name, os_arch, &features)
        {
            continue;
        }
        if !lib.include_in_classpath || is_native_library(lib) {
            continue;
        }

        let rel = maven_coordinate_to_path(&lib.name)
            .with_context(|| format!("Invalid library coordinate in manifest: '{}'", lib.name))?;
        let full = paths.libraries_dir.join(rel);
        let entry = canonical_string(&full);
        if seen.insert(entry.clone()) {
            entries.push(entry);
        }
    }

    let client_entry = canonical_string(client_jar);
    if seen.insert(client_entry.clone()) {
        entries.push(client_entry);
    }

    Ok(entries.join(classpath_separator(os_name)))
}

/// Splits a raw JVM argument string honoring single and double quotes.
pub fn split_shell_args(raw: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let chars = raw.chars();

    for ch in chars {
        match quote {
            Some(q) if ch == q => quote = None,
            Some(_) => current.push(ch),
            None => match ch {
                '"' | '\'' => quote = Some(ch),
                c if c.is_whitespace() => {
                    if !current.is_empty() {
                        args.push(std::mem::take(&mut current));
                    }
                }
                _ => current.push(ch),
            },
        }
    }

    if !current.is_empty() {
        args.push(current);
    }

    args
}

fn is_blocked_value_flag(arg: &str) -> bool {
    BLOCKED_VALUE_FLAGS.contains(&arg)
}

fn is_blocked_jvm_arg(arg: &str) -> bool {
    let name = arg
        .find(['=', ':'])
        .map_or(arg, |idx| &arg[..idx]);

    BLOCKED_VALUE_FLAGS.contains(&name)
        || BLOCKED_PREFIX_FLAGS.contains(&name)
        || arg.contains("${classpath}")
        || arg.contains("${natives_directory}")
        || arg.contains("${library_directory}")
}

/// Parses and filters user-supplied JVM arguments into `(allowed, rejected)`.
///
/// Blocks launcher-managed flags such as `-cp`, `-classpath`, `--class-path`
/// (including their immediately following value token), and `-Djava.library.path=...`.
pub fn filter_user_jvm_args(raw: &str) -> (Vec<String>, Vec<String>) {
    let tokens = split_shell_args(raw);
    let mut allowed = Vec::new();
    let mut rejected = Vec::new();
    let mut skip_next_value = false;

    for token in tokens {
        if skip_next_value {
            rejected.push(token);
            skip_next_value = false;
            continue;
        }

        if is_blocked_value_flag(&token) {
            rejected.push(token);
            skip_next_value = true;
            continue;
        }

        if is_blocked_jvm_arg(&token) {
            rejected.push(token);
            continue;
        }

        allowed.push(token);
    }

    (allowed, rejected)
}

fn evaluate_arguments(
    args: &[Argument],
    os_name: &str,
    os_arch: &str,
    features: &HashMap<String, bool>,
) -> Vec<String> {
    let mut out = Vec::new();
    for arg in args {
        match arg {
            Argument::Simple(s) => out.push(s.clone()),
            Argument::Ruled { rules, value } => {
                if parse_rules(rules, os_name, os_arch, features) {
                    match value {
                        ArgumentValue::Single(s) => out.push(s.clone()),
                        ArgumentValue::Many(items) => out.extend(items.iter().cloned()),
                    }
                }
            }
        }
    }
    out
}

/// Input parameters for [`build_jvm_args`].
pub struct JvmArgsParams<'a> {
    pub manifest_jvm_args: Option<&'a [Argument]>,
    pub natives_dir: &'a Path,
    pub libraries_dir: &'a Path,
    pub version_name: &'a str,
    pub classpath: &'a str,
    pub max_memory_mb: u32,
    pub java_major_version: u32,
    pub os_name: &'a str,
    pub os_arch: &'a str,
    pub custom_jvm_args: &'a [String],
}

/// Constructs the JVM argument list preceding the main class name.
///
/// Always appends `-XX:-UseBASE64Intrinsics` when `java_major_version >= 17`
/// (mitigating CVE-2026-114938), and guarantees `-Xmx{max_memory_mb}M` and `-cp <classpath>`.
pub fn build_jvm_args(params: &JvmArgsParams<'_>) -> Vec<String> {
    let natives_str = canonical_string(params.natives_dir);
    let libraries_str = canonical_string(params.libraries_dir);
    let cp_sep = classpath_separator(params.os_name);
    let launcher_version = env!("CARGO_PKG_VERSION");
    let features = HashMap::new();

    let mut out = Vec::new();
    let mut has_classpath_flag = false;

    if let Some(manifest_args) = params.manifest_jvm_args {
        for raw in evaluate_arguments(manifest_args, params.os_name, params.os_arch, &features) {
            if raw.contains("${classpath}") {
                has_classpath_flag = true;
            }
            let resolved = raw
                .replace("${natives_directory}", &natives_str)
                .replace("${library_directory}", &libraries_str)
                .replace("${classpath_separator}", cp_sep)
                .replace("${launcher_name}", "RustRinth")
                .replace("${launcher_version}", launcher_version)
                .replace("${version_name}", params.version_name)
                .replace("${classpath}", params.classpath);

            if params.java_major_version < MIN_JAVA_FOR_BASE64_INTRINSICS
                && resolved == DISABLE_BASE64_INTRINSICS
            {
                continue;
            }
            out.push(resolved);
        }
    }

    if !has_classpath_flag {
        out.push(format!("-Djava.library.path={natives_str}"));
    }

    out.push(format!("-Xmx{}M", params.max_memory_mb));

    if params.java_major_version >= MIN_JAVA_FOR_BASE64_INTRINSICS
        && !out.iter().any(|a| a == DISABLE_BASE64_INTRINSICS)
    {
        out.push(DISABLE_BASE64_INTRINSICS.to_string());
    }

    let mut skip_next = false;
    for arg in params.custom_jvm_args {
        if skip_next {
            skip_next = false;
            continue;
        }
        if arg.is_empty() {
            continue;
        }
        if is_blocked_value_flag(arg) {
            skip_next = true;
            continue;
        }
        if is_blocked_jvm_arg(arg) {
            continue;
        }
        out.push(arg.clone());
    }

    if !has_classpath_flag {
        out.push("-cp".to_string());
        out.push(params.classpath.to_string());
    }

    out
}

/// Input parameters for [`build_game_args`].
pub struct GameArgsParams<'a> {
    pub manifest_game_args: Option<&'a [Argument]>,
    pub legacy_minecraft_arguments: Option<&'a str>,
    pub username: &'a str,
    pub uuid: &'a str,
    pub access_token: &'a str,
    pub version_name: &'a str,
    pub game_dir: &'a Path,
    pub assets_dir: &'a Path,
    pub asset_index_name: &'a str,
    pub version_type: &'a str,
    pub resolution_width: u32,
    pub resolution_height: u32,
    pub os_name: &'a str,
    pub os_arch: &'a str,
}

fn substitute_game_arg(raw: &str, params: &GameArgsParams<'_>) -> String {
    let clean_uuid = params.uuid.replace('-', "");
    raw.replace("${auth_player_name}", params.username)
        .replace("${auth_uuid}", &clean_uuid)
        .replace("${uuid}", &clean_uuid)
        .replace("${auth_access_token}", params.access_token)
        .replace("${accessToken}", params.access_token)
        .replace("${auth_session}", params.access_token)
        .replace("${auth_xuid}", "0")
        .replace("${clientid}", "0")
        .replace("${user_properties}", "{}")
        .replace("${user_type}", "msa")
        .replace("${version_name}", params.version_name)
        .replace("${game_directory}", &params.game_dir.to_string_lossy())
        .replace("${assets_root}", &params.assets_dir.to_string_lossy())
        .replace("${game_assets}", &params.assets_dir.to_string_lossy())
        .replace("${assets_index_name}", params.asset_index_name)
        .replace("${version_type}", params.version_type)
        .replace(
            "${resolution_width}",
            &params.resolution_width.to_string(),
        )
        .replace(
            "${resolution_height}",
            &params.resolution_height.to_string(),
        )
        .replace("${clientid}", "0")
}

/// Constructs Minecraft game arguments from modern `arguments.game` or legacy
/// `minecraftArguments` fallback.
pub fn build_game_args(params: &GameArgsParams<'_>) -> Vec<String> {
    let mut features = HashMap::new();
    if params.resolution_width > 0 && params.resolution_height > 0 {
        features.insert("has_custom_resolution".to_string(), true);
    }

    let mut out = Vec::new();
    if let Some(modern) = params.manifest_game_args {
        for raw in evaluate_arguments(modern, params.os_name, params.os_arch, &features) {
            out.push(substitute_game_arg(&raw, params));
        }
    } else if let Some(legacy) = params.legacy_minecraft_arguments {
        for token in legacy.split_whitespace() {
            out.push(substitute_game_arg(token, params));
        }
    }

    out
}

/// Redacts every occurrence of `access_token` in a command argument list.
pub fn redact_launch_args(args: &[String], access_token: &str) -> Vec<String> {
    redact_command_args(args, access_token)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::meta::{Library, OsRule, Rule};

    #[test]
    fn build_classpath_deduplicates_and_uses_os_separator() {
        let temp = tempfile::tempdir().unwrap();
        let paths = AppPaths::from_root(temp.path().to_path_buf());
        paths.ensure_dirs().unwrap();

        let lib_a_rel = maven_coordinate_to_path("org.example:a:1.0").unwrap();
        let lib_a_path = paths.libraries_dir.join(&lib_a_rel);
        std::fs::create_dir_all(lib_a_path.parent().unwrap()).unwrap();
        std::fs::write(&lib_a_path, b"a").unwrap();

        let client_jar = paths.versions_dir.join("1.21.4").join("1.21.4.jar");
        std::fs::create_dir_all(client_jar.parent().unwrap()).unwrap();
        std::fs::write(&client_jar, b"client").unwrap();

        let make_lib = |name: &str, include: bool, native: bool| Library {
            name: name.to_string(),
            downloads: None,
            extract: None,
            url: None,
            natives: if native {
                Some(HashMap::from([("windows".to_string(), "natives-windows".to_string())]))
            } else {
                None
            },
            rules: None,
            checksums: None,
            include_in_classpath: include,
            downloadable: true,
        };

        let manifest = VersionManifest {
            libraries: vec![
                make_lib("org.example:a:1.0", true, false),
                make_lib("org.example:a:1.0", true, false), // duplicate
                make_lib("org.example:excluded:1.0", false, false),
                make_lib("org.example:native:1.0", true, true),
            ],
            ..Default::default()
        };

        let win_cp = build_classpath(&paths, &manifest, &client_jar, "windows", "x86_64").unwrap();
        let win_parts: Vec<&str> = win_cp.split(';').collect();
        assert_eq!(win_parts.len(), 2, "expected lib_a + client_jar only: {win_cp}");
        assert!(win_parts[0].contains("a-1.0.jar"));
        assert!(win_parts[1].contains("1.21.4.jar"));

        let unix_cp = build_classpath(&paths, &manifest, &client_jar, "linux", "x86_64").unwrap();
        let expected_unix = format!("{}:{}", win_parts[0], win_parts[1]);
        assert_eq!(unix_cp, expected_unix);
    }

    #[test]
    fn filter_user_jvm_args_blocks_managed_flags() {
        let (allowed, rejected) = filter_user_jvm_args(
            "-XX:+UseG1GC -cp /evil.jar --class-path /other.jar -classpath /third.jar -Djava.library.path=/hack -Dfoo=bar \"-Dmsg=hello world\"",
        );
        assert_eq!(allowed, vec!["-XX:+UseG1GC", "-Dfoo=bar", "-Dmsg=hello world"]);
        assert!(rejected.contains(&"-cp".to_string()));
        assert!(rejected.contains(&"/evil.jar".to_string()));
        assert!(rejected.contains(&"--class-path".to_string()));
        assert!(rejected.contains(&"/other.jar".to_string()));
        assert!(rejected.contains(&"-classpath".to_string()));
        assert!(rejected.contains(&"/third.jar".to_string()));
        assert!(rejected.contains(&"-Djava.library.path=/hack".to_string()));
    }

    #[test]
    fn build_jvm_args_handles_cve_flag_by_java_major_version() {
        let temp = tempfile::tempdir().unwrap();
        let natives = temp.path().join("natives");
        let libs = temp.path().join("libraries");
        std::fs::create_dir_all(&natives).unwrap();
        std::fs::create_dir_all(&libs).unwrap();

        let manifest_args = vec![
            Argument::Simple("-Djava.library.path=${natives_directory}".to_string()),
            Argument::Simple("-cp".to_string()),
            Argument::Simple("${classpath}".to_string()),
        ];

        for major in [17, 21, 25] {
            let args = build_jvm_args(&JvmArgsParams {
                manifest_jvm_args: Some(&manifest_args),
                natives_dir: &natives,
                libraries_dir: &libs,
                version_name: "1.21.4",
                classpath: "a.jar;b.jar",
                max_memory_mb: 4096,
                java_major_version: major,
                os_name: "windows",
                os_arch: "x86_64",
                custom_jvm_args: &["-XX:+UseG1GC".to_string(), "-Djava.library.path=bad".to_string()],
            });
            assert!(args.contains(&DISABLE_BASE64_INTRINSICS.to_string()), "Java {major} must include CVE flag");
            assert!(args.contains(&"-Xmx4096M".to_string()));
            assert!(args.contains(&"-XX:+UseG1GC".to_string()));
            assert!(!args.iter().any(|a| a == "-Djava.library.path=bad"));
        }

        for major in [8, 11, 16] {
            let args = build_jvm_args(&JvmArgsParams {
                manifest_jvm_args: Some(&[Argument::Simple(DISABLE_BASE64_INTRINSICS.to_string())]),
                natives_dir: &natives,
                libraries_dir: &libs,
                version_name: "1.16.5",
                classpath: "a.jar",
                max_memory_mb: 2048,
                java_major_version: major,
                os_name: "windows",
                os_arch: "x86_64",
                custom_jvm_args: &[],
            });
            assert!(!args.contains(&DISABLE_BASE64_INTRINSICS.to_string()), "Java {major} must NOT include CVE flag");
            assert!(args.contains(&"-cp".to_string()));
            assert!(args.contains(&"a.jar".to_string()));
        }
    }

    #[test]
    fn build_game_args_modern_legacy_and_redaction() {
        let game_dir = Path::new("/mc/instance");
        let assets_dir = Path::new("/mc/assets");
        let token = "SECRET_TOKEN_XYZ_987";

        let modern = vec![
            Argument::Simple("--username".to_string()),
            Argument::Simple("${auth_player_name}".to_string()),
            Argument::Simple("--uuid".to_string()),
            Argument::Simple("${auth_uuid}".to_string()),
            Argument::Simple("--accessToken".to_string()),
            Argument::Simple("${auth_access_token}".to_string()),
            Argument::Simple("--gameDir".to_string()),
            Argument::Simple("${game_directory}".to_string()),
            Argument::Simple("--assetsDir".to_string()),
            Argument::Simple("${assets_root}".to_string()),
            Argument::Simple("--assetIndex".to_string()),
            Argument::Simple("${assets_index_name}".to_string()),
            Argument::Simple("--userType".to_string()),
            Argument::Simple("${user_type}".to_string()),
            Argument::Simple("--versionType".to_string()),
            Argument::Simple("${version_type}".to_string()),
            Argument::Ruled {
                rules: vec![Rule {
                    action: "allow".to_string(),
                    os: None::<OsRule>,
                    features: Some(HashMap::from([("has_custom_resolution".to_string(), true)])),
                }],
                value: ArgumentValue::Many(vec![
                    "--width".to_string(),
                    "${resolution_width}".to_string(),
                    "--height".to_string(),
                    "${resolution_height}".to_string(),
                ]),
            },
        ];

        let modern_out = build_game_args(&GameArgsParams {
            manifest_game_args: Some(&modern),
            legacy_minecraft_arguments: None,
            username: "Steve",
            uuid: "01234567-89ab-cdef-0123-456789abcdef",
            access_token: token,
            version_name: "1.21.4",
            game_dir,
            assets_dir,
            asset_index_name: "19",
            version_type: "release",
            resolution_width: 1280,
            resolution_height: 720,
            os_name: "windows",
            os_arch: "x86_64",
        });

        assert!(modern_out.contains(&"Steve".to_string()));
        assert!(modern_out.contains(&"0123456789abcdef0123456789abcdef".to_string()));
        assert!(modern_out.contains(&"19".to_string()));
        assert!(modern_out.contains(&"msa".to_string()));
        assert!(modern_out.contains(&"1280".to_string()));
        assert!(modern_out.contains(&"720".to_string()));

        let redacted = redact_launch_args(&modern_out, token);
        assert!(redacted.iter().all(|a| !a.contains(token)));
        assert!(redacted.contains(&"[REDACTED]".to_string()));

        let legacy_out = build_game_args(&GameArgsParams {
            manifest_game_args: None,
            legacy_minecraft_arguments: Some(
                "--username ${auth_player_name} --version ${version_name} --accessToken ${auth_access_token} --uuid ${auth_uuid}",
            ),
            username: "Alex",
            uuid: "aaaabbbb-cccc-dddd-eeee-ffff00001111",
            access_token: token,
            version_name: "1.8.9",
            game_dir,
            assets_dir,
            asset_index_name: "1.8",
            version_type: "release",
            resolution_width: 854,
            resolution_height: 480,
            os_name: "windows",
            os_arch: "x86_64",
        });
        assert_eq!(
            legacy_out,
            vec![
                "--username",
                "Alex",
                "--version",
                "1.8.9",
                "--accessToken",
                token,
                "--uuid",
                "aaaabbbbccccddddeeeeffff00001111",
            ]
        );
    }
}
