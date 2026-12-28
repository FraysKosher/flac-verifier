// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 FLAC VERIFIER Contributors
//! Cross-platform path normalization, canonical deduplication keys, portable
//! mode detection, UTC ISO-8601 timestamps, and recursive album discovery.
//!
//! Matches `library_db.py` character-for-character on Windows and POSIX so
//! existing v3.0.x SQLite libraries (16,000+ tracks) match every `folder_key`
//! and `file_key` without re-scanning.

use std::env;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use flac_verifier_core::alac_io::is_lossless_m4a_path;
use flac_verifier_core::audio_io::{is_supported_audio_filename, is_supported_audio_path};
use flac_verifier_core::batch::{is_appledouble_stub, natural_sort_key};

pub const APP_DATA_FOLDER: &str = "FLAC Verifier";
pub const DB_FILENAME: &str = "library.db";
pub const PORTABLE_FLAG_NAME: &str = "portable.flag";
pub const DATA_DIR_ENV_VAR: &str = "FLAC_VERIFIER_DATA_DIR";
pub const SETTINGS_FILENAME: &str = "settings.json";
pub const COVERS_SUBDIR: &str = "covers";
pub const SPECS_SUBDIR: &str = "specs";

const IGNORED_SCAN_DIRS: &[&str] = &[
    "_spectrograms",
    "__pycache__",
    "system volume information",
    "@eadir",
    "#recycle",
];

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct DiscoveredAlbum {
    pub folder_path: String,
    pub folder_key: String,
    pub flac_files: Vec<String>,
}

/// ISO-8601 UTC timestamp with second precision (`YYYY-MM-DDTHH:MM:SSZ`).
pub fn utc_now_iso() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    format_utc_iso(secs)
}

/// Formats Unix epoch seconds into `YYYY-MM-DDTHH:MM:SSZ` (Howard Hinnant's civil algorithm).
pub fn format_utc_iso(unix_secs: i64) -> String {
    let days = unix_secs.div_euclid(86_400);
    let rem = unix_secs.rem_euclid(86_400);
    let hour = rem / 3600;
    let minute = (rem % 3600) / 60;
    let second = rem % 60;

    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + if m <= 2 { 1 } else { 0 };
    format!("{year:04}-{m:02}-{d:02}T{hour:02}:{minute:02}:{second:02}Z")
}

/// Lexical path normalization matching Python's `os.path.normpath(os.path.abspath(clean))`.
///
/// Preserves readable casing while unifying separators, collapsing `.` and `..`,
/// stripping `\\?\` / `\\?\UNC\` extended prefixes, and uppercasing Windows
/// drive letters (`d:\Music` -> `D:\Music`).
pub fn normalize_path(raw: &str) -> String {
    let mut clean = raw.trim().trim_matches('"').to_string();
    if clean.is_empty() {
        return String::new();
    }

    // Compare as raw bytes before slicing `&str` at byte 8: `\\?\UNC\` is pure
    // ASCII, so a byte match guarantees index 8 is a valid UTF-8 char boundary
    // even when unrelated paths contain multi-byte characters (e.g. `’` U+2019)
    // straddling byte 8.
    if clean
        .as_bytes()
        .get(..8)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(br"\\?\UNC\"))
    {
        clean = format!(r"\\{}", &clean[8..]);
    } else if let Some(rest) = clean.strip_prefix(r"\\?\") {
        clean = rest.to_string();
    }

    #[cfg(windows)]
    let normalized = normalize_path_windows(&clean);

    #[cfg(not(windows))]
    let normalized = normalize_path_posix(&clean);

    normalized
}

#[cfg(windows)]
fn normalize_path_windows(raw: &str) -> String {
    let slash_fixed = raw.replace('/', r"\");
    let path = PathBuf::from(&slash_fixed);
    let abs = if path.is_absolute() || slash_fixed.starts_with(r"\\") {
        path
    } else if let Ok(cwd) = env::current_dir() {
        cwd.join(path)
    } else {
        path
    };

    let mut prefix: Option<String> = None;
    let mut has_root = false;
    let mut parts: Vec<String> = Vec::new();

    for comp in abs.components() {
        match comp {
            Component::Prefix(p) => {
                let mut s = p.as_os_str().to_string_lossy().into_owned();
                if s.len() == 2 && s.as_bytes()[1] == b':' {
                    let drv = (s.as_bytes()[0] as char).to_ascii_uppercase();
                    s = format!("{drv}:");
                }
                prefix = Some(s);
            }
            Component::RootDir => {
                has_root = true;
            }
            Component::CurDir => {}
            Component::ParentDir => {
                parts.pop();
            }
            Component::Normal(seg) => {
                let s = seg.to_string_lossy().into_owned();
                if !s.is_empty() {
                    parts.push(s);
                }
            }
        }
    }

    let mut out = String::new();
    let is_unc_prefix = prefix.as_deref().is_some_and(|p| p.starts_with(r"\\"));
    if let Some(p) = prefix {
        out.push_str(&p);
    }
    if has_root {
        // Match Python `os.path.normpath`: keep `D:\` for bare drive roots,
        // but omit trailing `\` on bare UNC share roots (`\\nas\audio`).
        if !(out.ends_with('\\') || is_unc_prefix && parts.is_empty()) {
            out.push('\\');
        }
    }
    if !parts.is_empty() {
        if !out.is_empty() && !out.ends_with('\\') {
            out.push('\\');
        }
        out.push_str(&parts.join(r"\"));
    }

    // Uppercase leading drive letter (`d:\foo` -> `D:\foo`).
    let bytes = out.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        let up = (bytes[0] as char).to_ascii_uppercase();
        out.replace_range(0..1, &up.to_string());
    }
    out
}

#[cfg(not(windows))]
fn normalize_path_posix(raw: &str) -> String {
    let path = PathBuf::from(raw);
    let abs = if path.is_absolute() {
        path
    } else if let Ok(cwd) = env::current_dir() {
        cwd.join(path)
    } else {
        path
    };
    let mut has_root = false;
    let mut parts: Vec<String> = Vec::new();
    for comp in abs.components() {
        match comp {
            Component::RootDir => has_root = true,
            Component::CurDir => {}
            Component::ParentDir => {
                parts.pop();
            }
            Component::Normal(seg) => parts.push(seg.to_string_lossy().into_owned()),
            Component::Prefix(_) => {}
        }
    }
    if has_root {
        format!("/{}", parts.join("/"))
    } else {
        parts.join("/")
    }
}

/// Canonical deduplication key matching `library_db.py::path_key`.
///
/// On Windows, drive letter and path casing are folded (`normcase(norm).lower()`)
/// so `D:\Music\Album` and `d:/music/album/` map to one row.
pub fn path_key(path: &str) -> String {
    let norm = normalize_path(path);
    if norm.is_empty() {
        return String::new();
    }
    #[cfg(windows)]
    {
        norm.to_lowercase()
    }
    #[cfg(not(windows))]
    {
        norm
    }
}

/// Returns the parent directory of the running executable (or current working directory).
pub fn app_base_dir(executable_path: Option<&Path>) -> PathBuf {
    if let Some(p) = executable_path {
        if let Some(parent) = p.parent() {
            return parent.to_path_buf();
        }
    }
    if let Ok(exe) = env::current_exe() {
        if let Some(parent) = exe.parent() {
            return parent.to_path_buf();
        }
    }
    env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

/// True when `portable.flag` sits beside the executable.
pub fn is_portable_mode(executable_path: Option<&Path>) -> bool {
    app_base_dir(executable_path).join(PORTABLE_FLAG_NAME).is_file()
}

/// Resolves the persistent data directory matching `library_db.py::resolve_data_dir`.
///
/// Precedence:
/// 1. Explicit `base_dir` argument.
/// 2. `FLAC_VERIFIER_DATA_DIR` environment variable.
/// 3. Portable `<exe_dir>/data` when `portable.flag` exists beside the executable.
/// 4. Per-user OS data folder (`%APPDATA%\FLAC Verifier` on Windows).
pub fn resolve_data_dir(base_dir: Option<&str>, executable_path: Option<&Path>) -> String {
    if let Some(dir) = base_dir {
        let trimmed = dir.trim();
        if !trimmed.is_empty() {
            return normalize_path(trimmed);
        }
    }
    if let Ok(env_override) = env::var(DATA_DIR_ENV_VAR) {
        let trimmed = env_override.trim();
        if !trimmed.is_empty() {
            return normalize_path(trimmed);
        }
    }
    if is_portable_mode(executable_path) {
        let p = app_base_dir(executable_path).join("data");
        return normalize_path(&p.to_string_lossy());
    }
    #[cfg(windows)]
    {
        let root = env::var("APPDATA")
            .or_else(|_| env::var("USERPROFILE"))
            .unwrap_or_else(|_| ".".to_string());
        let p = PathBuf::from(root).join(APP_DATA_FOLDER);
        normalize_path(&p.to_string_lossy())
    }
    #[cfg(target_os = "macos")]
    {
        let home = env::var("HOME")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "/tmp".to_string());
        let p = PathBuf::from(home)
            .join("Library")
            .join("Application Support")
            .join(APP_DATA_FOLDER);
        normalize_path(&p.to_string_lossy())
    }
    #[cfg(all(not(windows), not(target_os = "macos")))]
    {
        let xdg = env::var("XDG_DATA_HOME")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| {
                let home = env::var("HOME")
                    .ok()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| "/tmp".to_string());
                format!("{home}/.local/share")
            });
        let p = PathBuf::from(xdg).join("flac-verifier");
        normalize_path(&p.to_string_lossy())
    }
}

pub fn default_db_path(base_dir: Option<&str>) -> String {
    let p = PathBuf::from(resolve_data_dir(base_dir, None)).join(DB_FILENAME);
    normalize_path(&p.to_string_lossy())
}

pub fn default_covers_dir(base_dir: Option<&str>) -> String {
    let p = PathBuf::from(resolve_data_dir(base_dir, None)).join(COVERS_SUBDIR);
    normalize_path(&p.to_string_lossy())
}

pub fn default_specs_dir(base_dir: Option<&str>) -> String {
    let p = PathBuf::from(resolve_data_dir(base_dir, None)).join(SPECS_SUBDIR);
    normalize_path(&p.to_string_lossy())
}

pub fn settings_file_path(base_dir: Option<&str>) -> String {
    let p = PathBuf::from(resolve_data_dir(base_dir, None)).join(SETTINGS_FILENAME);
    normalize_path(&p.to_string_lossy())
}

pub fn basename_of(path: &str) -> String {
    let norm = normalize_path(path);
    Path::new(&norm)
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or(norm)
}

pub fn parent_dir_of(path: &str) -> String {
    let norm = normalize_path(path);
    Path::new(&norm)
        .parent()
        .map(|p| normalize_path(&p.to_string_lossy()))
        .unwrap_or_default()
}

fn is_m4a_filename(name: &str) -> bool {
    name.rsplit_once('.')
        .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("m4a"))
}

fn is_m4a_path(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("m4a"))
}

/// Recursively discovers album folders containing supported lossless audio files
/// (`.flac`, `.wav`, `.aif`, `.aiff`, ALAC `.m4a`, `.wv`) matching
/// `library_db.py::discover_albums`.
///
/// Lossy AAC / non-ALAC `.m4a` files are silently skipped so they are excluded
/// from library indexing just like `.mp3` files.
pub fn discover_albums(root_path: &str) -> Vec<DiscoveredAlbum> {
    discover_albums_with_options(root_path, true)
}

/// Recursively discovers album folders for Quick Drop one-off auditing.
///
/// Unlike `discover_albums`, this keeps `.m4a` files in dropped folders
/// (`skip_lossy_m4a = false`) so the forensic engine explicitly surfaces
/// `"Lossy AAC inside .m4a container (not ALAC lossless)"` in Quick Drop.
pub fn discover_albums_quick_drop(root_path: &str) -> Vec<DiscoveredAlbum> {
    discover_albums_with_options(root_path, false)
}

fn discover_albums_with_options(root_path: &str, skip_lossy_m4a: bool) -> Vec<DiscoveredAlbum> {
    let norm_root = normalize_path(root_path);
    if norm_root.is_empty() {
        return Vec::new();
    }
    let root = Path::new(&norm_root);
    let Ok(meta) = fs::metadata(root) else {
        return Vec::new();
    };
    if meta.is_file() {
        if !is_supported_audio_path(root) || is_appledouble_stub(root) {
            return Vec::new();
        }
        if skip_lossy_m4a && is_m4a_path(root) && !is_lossless_m4a_path(root) {
            return Vec::new();
        }
        let parent = parent_dir_of(&norm_root);
        let fkey = path_key(&parent);
        return vec![DiscoveredAlbum {
            folder_path: parent,
            folder_key: fkey,
            flac_files: vec![norm_root],
        }];
    }
    if !meta.is_dir() {
        return Vec::new();
    }

    let mut albums = Vec::new();
    walk_dir_albums(root, &mut albums, skip_lossy_m4a);
    albums
}

fn walk_dir_albums(dir: &Path, out: &mut Vec<DiscoveredAlbum>, skip_lossy_m4a: bool) {
    let Ok(rd) = fs::read_dir(dir) else {
        return;
    };
    let mut subdirs: Vec<(String, PathBuf)> = Vec::new();
    let mut flac_names: Vec<String> = Vec::new();

    for entry in rd.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        // Never follow symlinks (matches `followlinks=False`).
        if ft.is_symlink() {
            continue;
        }
        if ft.is_dir() {
            if name.starts_with('.') || name.starts_with('$') {
                continue;
            }
            let low = name.to_ascii_lowercase();
            if IGNORED_SCAN_DIRS.contains(&low.as_str()) {
                continue;
            }
            subdirs.push((name, entry.path()));
        } else if ft.is_file() && is_supported_audio_filename(&name) {
            let entry_path = entry.path();
            if is_appledouble_stub(&entry_path) {
                continue;
            }
            if skip_lossy_m4a && is_m4a_filename(&name) && !is_lossless_m4a_path(&entry_path) {
                continue;
            }
            flac_names.push(name);
        }
    }

    let folder_norm = normalize_path(&dir.to_string_lossy());
    if !flac_names.is_empty() {
        flac_names.sort_by_cached_key(|n| natural_sort_key(n));
        let flac_files: Vec<String> = flac_names
            .into_iter()
            .map(|n| normalize_path(&dir.join(n).to_string_lossy()))
            .filter(|full| !is_appledouble_stub(Path::new(full)))
            .collect();
        if !flac_files.is_empty() {
            out.push(DiscoveredAlbum {
                folder_key: path_key(&folder_norm),
                folder_path: folder_norm,
                flac_files,
            });
        }
    }

    subdirs.sort_by_cached_key(|(name, _)| natural_sort_key(name));
    for (_, sub) in subdirs {
        walk_dir_albums(&sub, out, skip_lossy_m4a);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_path_normalization_and_key_folding() {
        #[cfg(windows)]
        {
            assert_eq!(normalize_path(r"d:/Music/Album/../Album/"), r"D:\Music\Album");
            assert_eq!(
                normalize_path(r"\\?\D:\Music\Track 01.flac"),
                r"D:\Music\Track 01.flac"
            );
            assert_eq!(
                normalize_path(r"\\?\UNC\nas\audio\Album"),
                r"\\nas\audio\Album"
            );
            assert_eq!(
                normalize_path(r"\\?\unc\nas\audio\Album"),
                r"\\nas\audio\Album"
            );
            assert_eq!(normalize_path(r"\\NAS\Audio"), r"\\NAS\Audio");
            assert_eq!(path_key(r"D:\Music\Album"), path_key(r"d:/music/album/"));
        }
    }

    #[test]
    fn normalize_path_handles_multibyte_utf8_across_byte_8_boundary() {
        // Exact repro of multi-byte UTF-8 characters (3-byte `’` U+2019 at
        // bytes 6..9, CJK, and 4-byte emoji) straddling byte index 8.
        let samples = [
            "D:\\Bob\u{2019}s\\Album\\01.flac",
            "M:\\80s\u{2019} Hits\\Track.flac",
            "/mnt/a\u{2019}b/Album/01.flac",
            "D:\\\u{65e5}\u{672c}\u{8a9e}\\Track.flac",
            "D:\\ab\u{1f3b5}cd\\Track.flac",
            "\\\\?\\UNC\\nas\\Bob\u{2019}s\\Album",
        ];
        for s in samples {
            let norm = normalize_path(s);
            assert!(!norm.is_empty(), "normalize_path returned empty for {s:?}");
            let key = path_key(&norm);
            assert!(!key.is_empty(), "path_key returned empty for {s:?}");
        }
        #[cfg(windows)]
        {
            assert_eq!(
                normalize_path("D:\\Bob\u{2019}s\\Album\\01.flac"),
                "D:\\Bob\u{2019}s\\Album\\01.flac"
            );
            assert_eq!(
                normalize_path("\\\\?\\UNC\\nas\\Bob\u{2019}s\\Album"),
                "\\\\nas\\Bob\u{2019}s\\Album"
            );
        }
    }

    #[test]
    fn utc_iso_formats_known_epoch() {
        assert_eq!(format_utc_iso(0), "1970-01-01T00:00:00Z");
        assert_eq!(format_utc_iso(1_735_689_600), "2025-01-01T00:00:00Z");
    }
}
