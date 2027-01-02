//! OS integration, formatting, icon downscaling, and bounded GPU texture LRU cache.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};

use image::imageops::FilterType;
use sha1::{Digest, Sha1};

use crate::api::models::ProjectType;
use crate::db::InstanceProject;

/// Maximum number of remote project icons kept in GPU memory at once.
/// At 64×64 RGBA (16 KiB each), 96 entries consume at most 1.5 MiB total.
pub const ICON_CACHE_CAPACITY: usize = 96;

/// Downscaled RGBA image ready to upload as an `egui::TextureHandle`.
#[derive(Debug, Clone)]
pub struct DecodedRgba {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

/// Decodes raw image bytes (PNG/JPEG/WebP/ICO) and downscales proportionally so neither
/// dimension exceeds `max_px`. Keeps GPU texture RAM tiny even for 1024×1024 mod icons.
pub fn decode_icon_downscaled(bytes: &[u8], max_px: u32) -> Result<DecodedRgba, String> {
    if bytes.is_empty() {
        return Err("Empty image payload".to_string());
    }
    let img =
        image::load_from_memory(bytes).map_err(|err| format!("Failed to decode image: {err}"))?;
    let resized = if max_px > 0 && (img.width() > max_px || img.height() > max_px) {
        img.resize(max_px, max_px, FilterType::Triangle)
    } else {
        img
    };
    let rgba = resized.to_rgba8();
    let (width, height) = rgba.dimensions();
    Ok(DecodedRgba {
        width,
        height,
        pixels: rgba.into_raw(),
    })
}

/// Computes the deterministic on-disk cache path for a remote project icon URL.
pub fn icon_cache_path(icons_dir: &Path, url: &str) -> PathBuf {
    let mut hasher = Sha1::new();
    hasher.update(url.as_bytes());
    let digest = hex::encode(hasher.finalize());
    icons_dir.join(digest)
}

/// Inserts a texture into the bounded LRU cache, evicting the oldest entry if full.
pub fn insert_texture_lru(
    cache: &mut HashMap<String, egui::TextureHandle>,
    order: &mut VecDeque<String>,
    key: String,
    handle: egui::TextureHandle,
) {
    if cache.contains_key(&key) {
        order.retain(|u| u != &key);
    } else if cache.len() >= ICON_CACHE_CAPACITY
        && let Some(oldest) = order.pop_front()
    {
        cache.remove(&oldest);
    }
    cache.insert(key.clone(), handle);
    order.push_back(key);
}

/// Clears all cached textures and releases backing map/queue capacity.
pub fn clear_texture_cache(
    cache: &mut HashMap<String, egui::TextureHandle>,
    order: &mut VecDeque<String>,
) {
    cache.clear();
    cache.shrink_to_fit();
    order.clear();
    order.shrink_to_fit();
}

/// Formats a large count compactly (e.g., `1.2M`, `45.3K`, `820`).
pub fn format_compact_count(count: u64) -> String {
    if count >= 1_000_000 {
        format!("{:.1}M", count as f64 / 1_000_000.0)
    } else if count >= 1_000 {
        format!("{:.1}K", count as f64 / 1_000.0)
    } else {
        count.to_string()
    }
}

/// Returns a display label for a Modrinth project type identifier.
pub fn format_project_type(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "mod" => "Mod",
        "resourcepack" | "resource_pack" => "Resource Pack",
        "shader" | "shaderpack" => "Shader",
        "modpack" => "Modpack",
        _ => "Project",
    }
}

/// Converts Markdown text into readable plain-text preview prose capped at `max_chars`.
#[cfg(test)]
pub fn strip_markdown_preview(markdown: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }

    let no_html = strip_html_tags(markdown);

    let mut cleaned = String::with_capacity(no_html.len());
    for raw_line in no_html.lines() {
        let mut line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with("```")
            || line.starts_with("~~~")
            || (line.len() >= 3
                && (line.chars().all(|c| c == '-' || c == ' ')
                    || line.chars().all(|c| c == '*' || c == ' ')
                    || line.chars().all(|c| c == '_' || c == ' ')))
        {
            continue;
        }
        while let Some(rest) = line.strip_prefix('#') {
            line = rest.trim_start();
        }
        while let Some(rest) = line.strip_prefix('>') {
            line = rest.trim_start();
        }
        for prefix in ["- ", "* ", "+ "] {
            if let Some(rest) = line.strip_prefix(prefix) {
                line = rest.trim_start();
                break;
            }
        }
        let inline = strip_inline_markdown(line);
        if !inline.is_empty() {
            if !cleaned.is_empty() {
                cleaned.push(' ');
            }
            cleaned.push_str(&inline);
        }
    }

    let normalized = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    let total_chars = normalized.chars().count();
    if total_chars <= max_chars {
        normalized
    } else if max_chars <= 3 {
        normalized.chars().take(max_chars).collect()
    } else {
        let prefix: String = normalized.chars().take(max_chars - 3).collect();
        format!("{}...", prefix.trim_end())
    }
}

/// Strips HTML comments and tags cleanly while leaving normal text intact.
pub fn strip_html_tags(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let chars: Vec<char> = input.chars().collect();
    let mut i = 0;

    while i < chars.len() {
        if chars[i] == '<' {
            if i + 3 < chars.len()
                && chars[i + 1] == '!'
                && chars[i + 2] == '-'
                && chars[i + 3] == '-'
            {
                i += 4;
                while i + 2 < chars.len()
                    && !(chars[i] == '-' && chars[i + 1] == '-' && chars[i + 2] == '>')
                {
                    i += 1;
                }
                i = (i + 3).min(chars.len());
                out.push(' ');
                continue;
            }
            if let Some(rel_end) = chars[i + 1..].iter().position(|&c| c == '>') {
                let end = i + 1 + rel_end;
                let inner: String = chars[i + 1..end].iter().collect();
                let trimmed = inner.trim();
                let starts_like_tag = trimmed
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_ascii_alphabetic() || c == '/' || c == '!');
                if starts_like_tag {
                    i = end + 1;
                    out.push(' ');
                    continue;
                }
            }
        }
        out.push(chars[i]);
        i += 1;
    }

    out
}

/// Removes inline Markdown formatting markers while keeping link labels readable.
pub fn strip_inline_markdown(line: &str) -> String {
    let chars: Vec<char> = line.chars().collect();
    let mut out = String::with_capacity(line.len());
    let mut i = 0;

    while i < chars.len() {
        if chars[i] == '!'
            && i + 1 < chars.len()
            && chars[i + 1] == '['
            && let Some(rel_close) = chars[i + 2..].iter().position(|&c| c == ']')
        {
            let after_bracket = i + 2 + rel_close + 1;
            if after_bracket < chars.len()
                && chars[after_bracket] == '('
                && let Some(rel_paren) = chars[after_bracket + 1..].iter().position(|&c| c == ')')
            {
                i = after_bracket + 1 + rel_paren + 1;
                continue;
            }
            i = after_bracket;
            continue;
        }

        if chars[i] == '['
            && let Some(rel_close) = chars[i + 1..].iter().position(|&c| c == ']')
        {
            let close_bracket = i + 1 + rel_close;
            if close_bracket + 1 < chars.len()
                && chars[close_bracket + 1] == '('
                && let Some(rel_paren) = chars[close_bracket + 2..].iter().position(|&c| c == ')')
            {
                let label: String = chars[i + 1..close_bracket].iter().collect();
                out.push_str(&strip_inline_markdown(&label));
                i = close_bracket + 2 + rel_paren + 1;
                continue;
            }
        }

        let c = chars[i];
        if c == '*' || c == '`' || c == '~' {
            i += 1;
            continue;
        }
        if c == '_' {
            let prev_alnum = i > 0 && chars[i - 1].is_alphanumeric();
            let next_alnum = i + 1 < chars.len() && chars[i + 1].is_alphanumeric();
            if !(prev_alnum && next_alnum) {
                i += 1;
                continue;
            }
        }

        out.push(c);
        i += 1;
    }

    out
}

/// Opens a file or directory using the platform's default file manager / handler.
pub fn open_path_in_os(path: &Path) -> Result<(), String> {
    let mut cmd = if cfg!(target_os = "windows") {
        let mut c = std::process::Command::new("explorer.exe");
        c.arg(path);
        c
    } else if cfg!(target_os = "macos") {
        let mut c = std::process::Command::new("open");
        c.arg(path);
        c
    } else {
        let mut c = std::process::Command::new("xdg-open");
        c.arg(path);
        c
    };

    cmd.spawn()
        .map(|_| ())
        .map_err(|err| format!("Failed to open '{}': {err}", path.display()))
}

/// Validates that `url` uses `http://` or `https://` and opens it in the default browser.
pub fn open_url_in_browser(url: &str) -> Result<(), String> {
    let trimmed = url.trim();
    if !(trimmed.starts_with("https://") || trimmed.starts_with("http://")) {
        return Err(
            "Refusing to open URL: only http:// and https:// URLs are allowed.".to_string(),
        );
    }
    if trimmed.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err("Refusing to open URL containing invalid characters.".to_string());
    }

    #[cfg(windows)]
    let mut cmd = {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let mut c = std::process::Command::new("rundll32");
        c.args(["url.dll,FileProtocolHandler", trimmed])
            .creation_flags(CREATE_NO_WINDOW);
        c
    };

    #[cfg(target_os = "macos")]
    let mut cmd = {
        let mut c = std::process::Command::new("open");
        c.arg(trimmed);
        c
    };

    #[cfg(all(not(windows), not(target_os = "macos")))]
    let mut cmd = {
        let mut c = std::process::Command::new("xdg-open");
        c.arg(trimmed);
        c
    };

    cmd.spawn()
        .map(|_| ())
        .map_err(|err| format!("Failed to open URL '{trimmed}': {err}"))
}

/// Sends a termination signal to a running Minecraft process tree by PID.
pub fn stop_process_by_pid(pid: u32) -> Result<String, String> {
    if pid == 0 {
        return Err("Cannot stop process with invalid PID 0".to_string());
    }

    #[cfg(windows)]
    let status = {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        std::process::Command::new("taskkill")
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .creation_flags(CREATE_NO_WINDOW)
            .status()
            .map_err(|e| format!("Failed to run taskkill for PID {pid}: {e}"))?
    };

    #[cfg(not(windows))]
    let status = std::process::Command::new("kill")
        .args(["-TERM", &pid.to_string()])
        .status()
        .map_err(|e| format!("Failed to kill PID {pid}: {e}"))?;

    if status.success() {
        Ok(format!("Sent stop signal to Minecraft (PID {pid})."))
    } else {
        Err(format!(
            "Stop command exited with status {status} for PID {pid}."
        ))
    }
}

pub fn project_destination(
    root: &Path,
    dir: &Path,
    name: &str,
    enabled: bool,
) -> Result<PathBuf, String> {
    if name.contains('/')
        || name.ends_with(['.', ' '])
        || name.ends_with(".disabled")
        || crate::pack::mrpack::validate_safe_rel_path(name).is_err()
    {
        return Err(format!("Invalid project filename: {name}"));
    }
    let base = dir.join(name);
    let dest = disabled_toggle_paths(&base, enabled).1;
    check_project_path(root, &dest)?;
    Ok(dest)
}

fn check_project_path(root: &Path, path: &Path) -> Result<(), String> {
    let root = root.canonicalize().map_err(|e| e.to_string())?;
    let mut parent = path.parent().ok_or("Missing project directory")?;
    while !parent.try_exists().map_err(|e| e.to_string())? {
        parent = parent.parent().ok_or("Missing instance directory")?;
    }
    if !parent
        .canonicalize()
        .map_err(|e| e.to_string())?
        .starts_with(root)
        || path.is_symlink()
    {
        return Err("Refusing to modify a file outside the instance or a symbolic link.".into());
    }
    Ok(())
}

/// Resolve stored pack paths as relative paths, including legacy Windows separators.
pub fn resolve_project_disk_path(
    instance_path: &Path,
    project: &InstanceProject,
) -> Result<PathBuf, String> {
    let relative = if let Some(rel) = project.rel_path.as_deref().filter(|s| !s.is_empty()) {
        rel.replace('\\', "/")
    } else {
        let subdir = ProjectType::from_str_lossy(&project.project_type).install_subdir();
        Path::new(subdir)
            .join(&project.file_name)
            .to_string_lossy()
            .replace('\\', "/")
    };
    let path = instance_path
        .join(crate::pack::mrpack::validate_safe_rel_path(&relative).map_err(|e| e.to_string())?);
    check_project_path(instance_path, &path)?;
    Ok(path)
}

/// Returns `(source_path, dest_path)` for toggling a file's `.disabled` suffix.
pub fn disabled_toggle_paths(base_path: &Path, target_enabled: bool) -> (PathBuf, PathBuf) {
    let raw = base_path.to_string_lossy();
    let stripped = raw.strip_suffix(".disabled").unwrap_or(&raw);
    let enabled_path = PathBuf::from(stripped);
    let disabled_path = PathBuf::from(format!("{stripped}.disabled"));
    if target_enabled {
        (disabled_path, enabled_path)
    } else {
        (enabled_path, disabled_path)
    }
}

/// Builds an OS file picker pre-filtered to Java executables on Windows.
pub fn pick_java_file_dialog() -> rfd::AsyncFileDialog {
    let dialog = rfd::AsyncFileDialog::new();
    if cfg!(target_os = "windows") {
        dialog.add_filter("Java Executable", &["exe"])
    } else {
        dialog
    }
}

/// Builds an OS file picker filtered to common raster image formats.
pub fn pick_image_file_dialog() -> rfd::AsyncFileDialog {
    rfd::AsyncFileDialog::new().add_filter("Image", &["png", "jpg", "jpeg", "webp", "ico"])
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn project_updates_keep_disabled_files_disabled_and_inside_instance() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let dir = root.join("mods");
        for bad in [
            "../file",
            "a/b",
            "a\\b",
            ".",
            "..",
            "D:mod",
            "mod.disabled",
            "",
        ] {
            assert!(project_destination(root, &dir, bad, true).is_err());
        }
        assert_eq!(
            project_destination(root, &dir, "mod.jar", false).unwrap(),
            dir.join("mod.jar.disabled")
        );
        assert!(project_destination(root, root.parent().unwrap(), "mod.jar", true).is_err());
    }

    #[test]
    fn icon_cache_path_uses_sha1_hex_under_icons_dir() {
        let dir = Path::new("/cache/icons");
        let url = "https://cdn.modrinth.com/data/AANobbMI/icon.png";
        let path = icon_cache_path(dir, url);
        assert_eq!(path.parent(), Some(dir));
        let name = path.file_name().and_then(|s| s.to_str()).unwrap();
        assert_eq!(name.len(), 40);
        assert!(name.chars().all(|c| c.is_ascii_hexdigit()));
        assert_eq!(path, icon_cache_path(dir, url));
        assert_ne!(
            path,
            icon_cache_path(dir, "https://cdn.modrinth.com/other.png")
        );
    }

    #[test]
    fn decode_icon_downscaled_resizes_oversized_png() {
        let img = image::RgbaImage::from_pixel(200, 120, image::Rgba([27, 217, 106, 255]));
        let mut buf = Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut buf, image::ImageFormat::Png)
            .unwrap();
        let decoded = decode_icon_downscaled(buf.get_ref(), 64).unwrap();
        assert!(decoded.width <= 64 && decoded.height <= 64);
        assert_eq!(
            decoded.pixels.len(),
            (decoded.width * decoded.height * 4) as usize
        );
    }

    #[test]
    fn format_compact_count_formats_thresholds() {
        assert_eq!(format_compact_count(0), "0");
        assert_eq!(format_compact_count(820), "820");
        assert_eq!(format_compact_count(999), "999");
        assert_eq!(format_compact_count(1_000), "1.0K");
        assert_eq!(format_compact_count(45_300), "45.3K");
        assert_eq!(format_compact_count(1_200_000), "1.2M");
    }

    #[test]
    fn strip_markdown_preview_cleans_and_truncates() {
        let md = r#"
# **Sodium**
<!-- hidden comment -->
![banner](https://example.com/banner.png)
A *fast* and _lightweight_ rendering engine for [Minecraft](https://modrinth.com)!
<div>More **details** with `my_mod` here.</div>
"#;
        let preview = strip_markdown_preview(md, 200);
        assert_eq!(
            preview,
            "Sodium A fast and lightweight rendering engine for Minecraft! More details with my_mod here."
        );

        let truncated = strip_markdown_preview("One two three four five six", 15);
        assert!(truncated.ends_with("..."));
        assert!(truncated.chars().count() <= 15);
        assert_eq!(strip_markdown_preview("hello", 0), "");
    }

    #[test]
    fn open_url_in_browser_rejects_disallowed_schemes() {
        for bad in [
            "",
            "javascript:alert(1)",
            "file:///C:/Windows/System32/cmd.exe",
            "ftp://example.com/file",
            "data:text/html,<h1>hi</h1>",
            "mailto:test@example.com",
            "https://example.com/with space",
            "https://example.com/\nnewline",
        ] {
            assert!(
                open_url_in_browser(bad).is_err(),
                "expected scheme rejection for {bad:?}"
            );
        }
    }
}
