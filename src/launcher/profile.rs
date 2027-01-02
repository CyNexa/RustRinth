//! Merging loader partial profiles (Fabric, Quilt, Forge, NeoForge) onto vanilla manifests.


use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::ops::{Deref, DerefMut};

use crate::api::meta::{
    Argument, ArgumentValue, DUMMY_REPLACE_STRING, DataEntry, Library, PartialVersionInfo,
    Processor, VersionManifest,
};
use crate::launcher::library::library_dedup_key;

/// Fully resolved version manifest combining vanilla metadata with optional loader
/// processor definitions and sided data tokens.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResolvedVersion {
    #[serde(flatten)]
    pub manifest: VersionManifest,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<HashMap<String, DataEntry>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub processors: Option<Vec<Processor>>,
}

impl From<VersionManifest> for ResolvedVersion {
    fn from(manifest: VersionManifest) -> Self {
        Self {
            manifest,
            data: None,
            processors: None,
        }
    }
}

impl Deref for ResolvedVersion {
    type Target = VersionManifest;

    fn deref(&self) -> &Self::Target {
        &self.manifest
    }
}

impl DerefMut for ResolvedVersion {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.manifest
    }
}

fn replace_game_version(value: &str, game_version: &str) -> String {
    value.replace(DUMMY_REPLACE_STRING, game_version)
}

fn replace_in_library(mut lib: Library, game_version: &str) -> Library {
    lib.name = replace_game_version(&lib.name, game_version);
    if let Some(url) = lib.url.as_mut() {
        *url = replace_game_version(url, game_version);
    }
    if let Some(downloads) = lib.downloads.as_mut() {
        if let Some(artifact) = downloads.artifact.as_mut() {
            if let Some(path) = artifact.path.as_mut() {
                *path = replace_game_version(path, game_version);
            }
            if let Some(url) = artifact.url.as_mut() {
                *url = replace_game_version(url, game_version);
            }
        }
        if let Some(classifiers) = downloads.classifiers.as_mut() {
            for artifact in classifiers.values_mut() {
                if let Some(path) = artifact.path.as_mut() {
                    *path = replace_game_version(path, game_version);
                }
                if let Some(url) = artifact.url.as_mut() {
                    *url = replace_game_version(url, game_version);
                }
            }
        }
    }
    lib
}

fn replace_in_argument(arg: Argument, game_version: &str) -> Argument {
    match arg {
        Argument::Simple(s) => Argument::Simple(replace_game_version(&s, game_version)),
        Argument::Ruled { rules, value } => Argument::Ruled {
            rules,
            value: match value {
                ArgumentValue::Single(s) => {
                    ArgumentValue::Single(replace_game_version(&s, game_version))
                }
                ArgumentValue::Many(items) => ArgumentValue::Many(
                    items
                        .into_iter()
                        .map(|s| replace_game_version(&s, game_version))
                        .collect(),
                ),
            },
        },
    }
}

fn replace_in_data(
    data: HashMap<String, DataEntry>,
    game_version: &str,
) -> HashMap<String, DataEntry> {
    data.into_iter()
        .map(|(k, mut v)| {
            v.client = replace_game_version(&v.client, game_version);
            v.server = replace_game_version(&v.server, game_version);
            (replace_game_version(&k, game_version), v)
        })
        .collect()
}

fn replace_in_processor(mut proc_def: Processor, game_version: &str) -> Processor {
    proc_def.jar = replace_game_version(&proc_def.jar, game_version);
    proc_def.classpath = proc_def
        .classpath
        .into_iter()
        .map(|c| replace_game_version(&c, game_version))
        .collect();
    proc_def.args = proc_def
        .args
        .into_iter()
        .map(|a| replace_game_version(&a, game_version))
        .collect();
    proc_def.outputs = proc_def.outputs.map(|outputs| {
        outputs
            .into_iter()
            .map(|(k, v)| {
                (
                    replace_game_version(&k, game_version),
                    replace_game_version(&v, game_version),
                )
            })
            .collect()
    });
    proc_def
}

/// Merges a mod loader's [`PartialVersionInfo`] into a vanilla [`VersionManifest`].
///
/// - Replaces `${modrinth.gameVersion}` (`DUMMY_REPLACE_STRING`) across `id`, `main_class`,
///   libraries, arguments, `data`, and `processors`.
/// - Removes vanilla libraries that share the same `group:artifact` key as an incoming loader
///   library where `include_in_classpath` is `true`, then appends loader libraries.
/// - Merges `arguments` (`game`, `jvm`, `default_user_jvm`), overrides `id`, `main_class`, and
///   `minecraft_arguments` when supplied, and preserves `data` and `processors`.
pub fn merge_partial_version(
    mut vanilla: VersionManifest,
    partial: PartialVersionInfo,
    game_version: &str,
) -> ResolvedVersion {
    let loader_libraries: Vec<Library> = partial
        .libraries
        .into_iter()
        .map(|lib| replace_in_library(lib, game_version))
        .collect();

    let override_keys: HashSet<String> = loader_libraries
        .iter()
        .filter(|lib| lib.include_in_classpath)
        .filter_map(|lib| library_dedup_key(&lib.name))
        .collect();

    vanilla.libraries.retain(|lib| {
        library_dedup_key(&lib.name)
            .map(|key| !override_keys.contains(&key))
            .unwrap_or(true)
    });
    vanilla.libraries.extend(loader_libraries);

    if let Some(partial_args) = partial.arguments {
        let target = vanilla.arguments.get_or_insert_with(Default::default);
        target.game.extend(
            partial_args
                .game
                .into_iter()
                .map(|a| replace_in_argument(a, game_version)),
        );
        target.jvm.extend(
            partial_args
                .jvm
                .into_iter()
                .map(|a| replace_in_argument(a, game_version)),
        );
        target.default_user_jvm.extend(
            partial_args
                .default_user_jvm
                .into_iter()
                .map(|a| replace_in_argument(a, game_version)),
        );
    }

    if !partial.id.is_empty() {
        vanilla.id = replace_game_version(&partial.id, game_version);
    }
    if let Some(main_class) = partial.main_class {
        vanilla.main_class = replace_game_version(&main_class, game_version);
    }
    if let Some(mc_args) = partial.minecraft_arguments {
        vanilla.minecraft_arguments = Some(replace_game_version(&mc_args, game_version));
    }
    if !partial.release_time.is_empty() {
        vanilla.release_time = partial.release_time;
    }
    if !partial.time.is_empty() {
        vanilla.time = partial.time;
    }
    if !partial.version_type.is_empty() {
        vanilla.version_type = partial.version_type;
    }

    let data = partial
        .data
        .map(|d| replace_in_data(d, game_version));
    let processors = partial.processors.map(|procs| {
        procs
            .into_iter()
            .map(|p| replace_in_processor(p, game_version))
            .collect()
    });

    ResolvedVersion {
        manifest: vanilla,
        data,
        processors,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::meta::Arguments;

    fn make_lib(name: &str, include_in_classpath: bool) -> Library {
        Library {
            name: name.to_string(),
            downloads: None,
            extract: None,
            url: None,
            natives: None,
            rules: None,
            checksums: None,
            include_in_classpath,
            downloadable: true,
        }
    }

    #[test]
    fn merge_partial_version_replaces_placeholders_dedups_and_preserves_processors() {
        let vanilla = VersionManifest {
            id: "1.21.4".to_string(),
            main_class: "net.minecraft.client.main.Main".to_string(),
            arguments: Some(Arguments {
                game: vec![Argument::Simple("--username".to_string())],
                jvm: vec![Argument::Simple("-Dvanilla=true".to_string())],
                default_user_jvm: vec![],
            }),
            libraries: vec![
                make_lib("org.ow2.asm:asm:9.6", true),
                make_lib("org.lwjgl:lwjgl:3.3.3", true),
                make_lib("org.lwjgl:lwjgl:3.3.3:natives-windows", true),
                make_lib("com.example:keep-me:1.0", true),
            ],
            ..Default::default()
        };

        let mut data = HashMap::new();
        data.insert(
            "MC_VERSION".to_string(),
            DataEntry {
                client: "'${modrinth.gameVersion}'".to_string(),
                server: "'${modrinth.gameVersion}'".to_string(),
            },
        );

        let partial = PartialVersionInfo {
            id: "fabric-loader-0.16.9-${modrinth.gameVersion}".to_string(),
            inherits_from: DUMMY_REPLACE_STRING.to_string(),
            main_class: Some("net.fabricmc.loader.impl.launch.knot.KnotClient".to_string()),
            arguments: Some(Arguments {
                game: vec![Argument::Simple("--fml.mcVersion".to_string()), Argument::Simple("${modrinth.gameVersion}".to_string())],
                jvm: vec![Argument::Simple("-Dfabric.gameVersion=${modrinth.gameVersion}".to_string())],
                default_user_jvm: vec![],
            }),
            libraries: vec![
                make_lib("org.ow2.asm:asm:9.7.1", true),
                make_lib("org.lwjgl:lwjgl:3.3.4", false), // include_in_classpath=false must NOT evict vanilla
                make_lib("net.fabricmc:intermediary:${modrinth.gameVersion}", true),
            ],
            data: Some(data),
            processors: Some(vec![Processor {
                jar: "net.neoforged:installertools:2.0".to_string(),
                classpath: vec!["net.neoforged:dep:${modrinth.gameVersion}".to_string()],
                args: vec!["--mc".to_string(), "${modrinth.gameVersion}".to_string()],
                outputs: None,
                sides: Some(vec!["client".to_string()]),
            }]),
            ..Default::default()
        };

        let resolved = merge_partial_version(vanilla, partial, "1.21.4");
        assert_eq!(resolved.id, "fabric-loader-0.16.9-1.21.4");
        assert_eq!(
            resolved.main_class,
            "net.fabricmc.loader.impl.launch.knot.KnotClient"
        );

        let lib_names: Vec<&str> = resolved.libraries.iter().map(|l| l.name.as_str()).collect();
        assert!(!lib_names.contains(&"org.ow2.asm:asm:9.6"), "old asm should be replaced");
        assert!(lib_names.contains(&"org.ow2.asm:asm:9.7.1"), "new asm should be added");
        assert!(
            lib_names.contains(&"org.lwjgl:lwjgl:3.3.3"),
            "vanilla lwjgl kept when loader lib has include_in_classpath=false"
        );
        assert!(
            lib_names.contains(&"org.lwjgl:lwjgl:3.3.3:natives-windows"),
            "native classifier must not be evicted"
        );
        assert!(lib_names.contains(&"net.fabricmc:intermediary:1.21.4"));
        assert!(lib_names.contains(&"com.example:keep-me:1.0"));

        let args = resolved.arguments.as_ref().unwrap();
        assert_eq!(args.game.len(), 3);
        assert_eq!(args.jvm.len(), 2);
        match &args.jvm[1] {
            Argument::Simple(s) => assert_eq!(s, "-Dfabric.gameVersion=1.21.4"),
            other => panic!("expected simple arg, got {other:?}"),
        }

        assert_eq!(resolved.data.as_ref().unwrap()["MC_VERSION"].client, "'1.21.4'");
        let proc0 = &resolved.processors.as_ref().unwrap()[0];
        assert_eq!(proc0.classpath, vec!["net.neoforged:dep:1.21.4"]);
        assert_eq!(proc0.args, vec!["--mc", "1.21.4"]);
    }
}
