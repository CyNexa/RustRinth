//! Sequential execution of Forge / NeoForge installer processors.


use anyhow::{Context, Result, bail};
use sha1::{Digest, Sha1};
use std::collections::HashMap;
use std::io::Read;
use std::path::Path;
use std::process::Stdio;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;

use crate::launcher::library::{classpath_separator, current_os_name, maven_coordinate_to_path};
use crate::launcher::profile::ResolvedVersion;
use crate::paths::AppPaths;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

fn canonical_string(path: &Path) -> String {
    dunce::canonicalize(path)
        .unwrap_or_else(|_| path.to_path_buf())
        .to_string_lossy()
        .to_string()
}

fn strip_single_quotes(value: &str) -> &str {
    value
        .strip_prefix('\'')
        .and_then(|s| s.strip_suffix('\''))
        .unwrap_or(value)
}

/// Resolves a single processor argument or data value.
///
/// - `[group:artifact:version[:classifier][@ext]]` resolves to the library path under `libraries_dir`.
/// - `'literal'` unwraps single quotes.
/// - `{KEY}` placeholders are substituted from `data`.
pub fn substitute_processor_arg(
    arg: &str,
    libraries_dir: &Path,
    data: &HashMap<String, String>,
) -> Result<String> {
    if let Some(coord) = arg.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
        let rel = maven_coordinate_to_path(coord)?;
        return Ok(canonical_string(&libraries_dir.join(rel)));
    }

    let mut out = strip_single_quotes(arg).to_string();
    for (key, value) in data {
        let replacement = if let Some(coord) = value.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            let rel = maven_coordinate_to_path(coord)?;
            canonical_string(&libraries_dir.join(rel))
        } else {
            strip_single_quotes(value).to_string()
        };
        out = out.replace(&format!("{{{key}}}"), &replacement);
    }

    Ok(out)
}

/// Reads the `Main-Class` attribute from a processor JAR's `META-INF/MANIFEST.MF`.
pub fn read_jar_main_class(jar_path: &Path) -> Result<Option<String>> {
    let file = std::fs::File::open(jar_path)
        .with_context(|| format!("Failed to open processor JAR: {}", jar_path.display()))?;
    let mut archive = zip::ZipArchive::new(file)
        .with_context(|| format!("Failed to read processor JAR zip: {}", jar_path.display()))?;
    let mut manifest_entry = archive
        .by_name("META-INF/MANIFEST.MF")
        .with_context(|| format!("Missing META-INF/MANIFEST.MF in {}", jar_path.display()))?;

    let mut text = String::new();
    manifest_entry.read_to_string(&mut text)?;

    // Unfold RFC-style manifest continuation lines (lines starting with a single space).
    let mut unfolded: Vec<String> = Vec::new();
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix(' ') {
            if let Some(last) = unfolded.last_mut() {
                last.push_str(rest.trim_end());
            }
        } else {
            unfolded.push(line.trim_end().to_string());
        }
    }

    for line in unfolded {
        if let Some(value) = line.strip_prefix("Main-Class:") {
            let main_class = value.trim();
            if !main_class.is_empty() {
                return Ok(Some(main_class.to_string()));
            }
        }
    }

    Ok(None)
}

fn file_matches_sha1(path: &Path, expected_hex: &str) -> bool {
    let Ok(bytes) = std::fs::read(path) else {
        return false;
    };
    let actual = hex::encode(Sha1::digest(&bytes));
    actual.eq_ignore_ascii_case(expected_hex.trim())
}

/// Runs Forge/NeoForge `processors` strictly sequentially for the `"client"` side.
///
/// Skips any processor whose declared `outputs` all exist and match their expected SHA-1.
pub async fn run_processors<F>(
    java_exe: &Path,
    paths: &AppPaths,
    game_dir: &Path,
    resolved: &ResolvedVersion,
    client_jar: &Path,
    mut on_log: F,
) -> Result<()>
where
    F: FnMut(String) + Send,
{
    let Some(processors) = resolved.processors.as_deref() else {
        return Ok(());
    };
    if processors.is_empty() {
        return Ok(());
    }

    let mut data: HashMap<String, String> = HashMap::new();
    data.insert("SIDE".to_string(), "client".to_string());
    data.insert("ROOT".to_string(), canonical_string(&paths.meta_dir));
    data.insert("MINECRAFT_JAR".to_string(), canonical_string(client_jar));
    data.insert(
        "LIBRARY_DIR".to_string(),
        canonical_string(&paths.libraries_dir),
    );
    data.insert("INSTALLER".to_string(), canonical_string(client_jar));

    if let Some(manifest_data) = &resolved.data {
        for (key, entry) in manifest_data {
            data.insert(key.clone(), entry.client.clone());
        }
    }

    let sep = classpath_separator(current_os_name());

    for (idx, proc_def) in processors.iter().enumerate() {
        if let Some(sides) = &proc_def.sides
            && !sides.iter().any(|s| s.eq_ignore_ascii_case("client"))
        {
            continue;
        }

        // Skip if all declared outputs exist and match expected SHA-1 hashes.
        if let Some(outputs) = &proc_def.outputs
            && !outputs.is_empty()
        {
            let mut all_valid = true;
            for (out_key, out_sha) in outputs {
                let out_path_str =
                    substitute_processor_arg(out_key, &paths.libraries_dir, &data)?;
                let expected_sha =
                    substitute_processor_arg(out_sha, &paths.libraries_dir, &data)?;
                if !file_matches_sha1(Path::new(&out_path_str), &expected_sha) {
                    all_valid = false;
                    break;
                }
            }
            if all_valid {
                on_log(format!(
                    "[processor {}/{}] Skipping {} (outputs up to date)",
                    idx + 1,
                    processors.len(),
                    proc_def.jar
                ));
                continue;
            }
        }

        let jar_rel = maven_coordinate_to_path(&proc_def.jar)
            .with_context(|| format!("Invalid processor JAR coordinate: {}", proc_def.jar))?;
        let jar_path = paths.libraries_dir.join(jar_rel);
        if !jar_path.is_file() {
            bail!("Processor JAR missing: {}", jar_path.display());
        }

        let jar_path_clone = jar_path.clone();
        let main_class = tokio::task::spawn_blocking(move || read_jar_main_class(&jar_path_clone))
            .await
            .context("Processor manifest read task panicked")??
            .with_context(|| format!("No Main-Class in processor JAR: {}", jar_path.display()))?;

        let mut cp_entries = vec![canonical_string(&jar_path)];
        for dep in &proc_def.classpath {
            let dep_rel = maven_coordinate_to_path(dep)
                .with_context(|| format!("Invalid processor classpath coordinate: {dep}"))?;
            cp_entries.push(canonical_string(&paths.libraries_dir.join(dep_rel)));
        }
        let classpath = cp_entries.join(sep);

        let mut args = Vec::with_capacity(proc_def.args.len());
        for raw_arg in &proc_def.args {
            args.push(substitute_processor_arg(raw_arg, &paths.libraries_dir, &data)?);
        }

        on_log(format!(
            "[processor {}/{}] Running {} ({})",
            idx + 1,
            processors.len(),
            proc_def.jar,
            main_class
        ));

        let mut cmd = Command::new(java_exe);
        cmd.arg("-cp")
            .arg(&classpath)
            .arg(&main_class)
            .args(&args)
            .current_dir(game_dir)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        #[cfg(windows)]
        {
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        let mut child = cmd
            .spawn()
            .with_context(|| format!("Failed to spawn processor {}", proc_def.jar))?;

        let mut stdout_lines = child
            .stdout
            .take()
            .map(|s| BufReader::new(s).lines());
        let mut stderr_lines = child
            .stderr
            .take()
            .map(|s| BufReader::new(s).lines());
        let mut stderr_tail = Vec::new();

        loop {
            tokio::select! {
                res = async {
                    match stdout_lines.as_mut() {
                        Some(r) => r.next_line().await,
                        None => Ok(None),
                    }
                }, if stdout_lines.is_some() => {
                    match res? {
                        Some(line) => on_log(line),
                        None => stdout_lines = None,
                    }
                }
                res = async {
                    match stderr_lines.as_mut() {
                        Some(r) => r.next_line().await,
                        None => Ok(None),
                    }
                }, if stderr_lines.is_some() => {
                    match res? {
                        Some(line) => {
                            if stderr_tail.len() >= 20 {
                                stderr_tail.remove(0);
                            }
                            stderr_tail.push(line.clone());
                            on_log(line);
                        }
                        None => stderr_lines = None,
                    }
                }
                else => break,
            }
        }

        let status = child
            .wait()
            .await
            .with_context(|| format!("Failed waiting for processor {}", proc_def.jar))?;
        if !status.success() {
            bail!(
                "Processor {} failed with status {status}: {}",
                proc_def.jar,
                stderr_tail.join(" | ")
            );
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn substitute_processor_arg_resolves_maven_literal_and_data_tokens() {
        let libs = Path::new("/meta/libraries");
        let mut data = HashMap::new();
        data.insert("SIDE".to_string(), "client".to_string());
        data.insert("ROOT".to_string(), "/meta".to_string());
        data.insert(
            "BINPATCH".to_string(),
            "[net.neoforged:binpatch:1.0:client@lzma]".to_string(),
        );

        let literal = substitute_processor_arg("'hello'", libs, &data).unwrap();
        assert_eq!(literal, "hello");

        let side = substitute_processor_arg("{SIDE}", libs, &data).unwrap();
        assert_eq!(side, "client");

        let root_sub = substitute_processor_arg("{ROOT}/libraries/out.jar", libs, &data).unwrap();
        assert_eq!(root_sub, "/meta/libraries/out.jar");

        let maven = substitute_processor_arg("[com.example:tool:2.0]", libs, &data).unwrap();
        assert!(maven.replace('\\', "/").ends_with("/meta/libraries/com/example/tool/2.0/tool-2.0.jar"));

        let nested = substitute_processor_arg("{BINPATCH}", libs, &data).unwrap();
        assert!(
            nested
                .replace('\\', "/")
                .ends_with("/meta/libraries/net/neoforged/binpatch/1.0/binpatch-1.0-client.lzma")
        );
    }

    #[test]
    fn read_jar_main_class_handles_continuation_lines() {
        let temp = tempfile::tempdir().unwrap();
        let jar_path = temp.path().join("proc.jar");
        {
            let file = std::fs::File::create(&jar_path).unwrap();
            let mut zip = zip::ZipWriter::new(file);
            let opts = zip::write::SimpleFileOptions::default();
            zip.start_file("META-INF/MANIFEST.MF", opts).unwrap();
            zip.write_all(
                b"Manifest-Version: 1.0\r\nMain-Class: net.neoforged.installer\r\n tools.ConsoleTool\r\n",
            )
            .unwrap();
            zip.finish().unwrap();
        }
        let mc = read_jar_main_class(&jar_path).unwrap();
        assert_eq!(mc.as_deref(), Some("net.neoforged.installertools.ConsoleTool"));
    }
}
