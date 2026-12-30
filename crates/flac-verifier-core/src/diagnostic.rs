// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 FLAC VERIFIER Contributors
//! Privacy-sanitized forensic diagnostic JSON builders and GitHub Issue Form URL helpers.
//!
//! Shared across native Desktop, CLI, and `wasm32` Web builds so every surface emits
//! the exact same `flac-verifier-diagnostic-v1` schema with zero local drive paths,
//! usernames, parent folders, UNC shares, or audio payloads.

use serde_json::{json, Map, Value};

use crate::ENGINE_VERSION;

pub const DIAGNOSTIC_SCHEMA: &str = "flac-verifier-diagnostic-v1";
pub const VERDICT_ISSUE_BASE_URL: &str =
    "https://github.com/FraysKosher/flac-verifier/issues/new";
pub const VERDICT_ISSUE_TEMPLATE: &str = "verdict-report.yml";
pub const MAX_ISSUE_URL_LEN: usize = 6500;
pub const DIAGNOSTIC_FILE_SUFFIX: &str = " - Diagnostic.json";
pub const PRIVATE_REPORT_EMAIL: &str = "flac-verifier@pm.me";
const MAX_STEM_CHARS: usize = 72;

/// Context metadata embedded in a diagnostic JSON payload.
#[derive(Debug, Clone)]
pub struct DiagnosticContext {
    pub app_version: String,
    pub engine_version: String,
    pub platform: String,
    pub album_title: Option<String>,
    pub include_folder_names: bool,
}

impl DiagnosticContext {
    pub fn new(app_version: impl Into<String>, platform: impl Into<String>) -> Self {
        Self {
            app_version: app_version.into(),
            engine_version: ENGINE_VERSION.to_string(),
            platform: platform.into(),
            album_title: None,
            include_folder_names: true,
        }
    }
}

/// Output of `build_verdict_issue_url`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerdictIssueUrl {
    pub url: String,
    pub json_prefilled: bool,
    pub suggested_filename: String,
}

fn is_drive_or_prefix_segment(seg: &str) -> bool {
    let b = seg.as_bytes();
    (b.len() == 2 && b[0].is_ascii_alphabetic() && b[1] == b':')
        || seg == "?"
        || seg.eq_ignore_ascii_case("UNC")
}

/// Extracts strictly the final filename segment from any Windows, POSIX, or UNC path.
/// Never returns drive letters, parent folders, user home paths, or UNC hostnames.
pub fn sanitize_diagnostic_filename(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return "track.flac".to_string();
    }
    let mut segs: Vec<&str> = trimmed
        .split(['/', '\\'])
        .filter(|s| !s.is_empty())
        .collect();
    while let Some(&first) = segs.first() {
        if is_drive_or_prefix_segment(first) {
            segs.remove(0);
        } else {
            break;
        }
    }
    let candidate = segs.last().copied().unwrap_or("track.flac").trim();
    if candidate.is_empty() || is_drive_or_prefix_segment(candidate) {
        return "track.flac".to_string();
    }
    // Strip control characters.
    let cleaned: String = candidate
        .chars()
        .filter(|&c| !c.is_control())
        .collect();
    if cleaned.is_empty() {
        "track.flac".to_string()
    } else {
        cleaned
    }
}

/// Sanitizes an optional album label so it never contains drive prefixes, path
/// separators, home directories, or UNC segments.
pub fn sanitize_album_label(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut segs: Vec<&str> = trimmed
        .split(['/', '\\'])
        .filter(|s| !s.is_empty())
        .collect();
    while let Some(&first) = segs.first() {
        if is_drive_or_prefix_segment(first) {
            segs.remove(0);
        } else {
            break;
        }
    }
    let last = segs.last()?.trim();
    if last.is_empty()
        || is_drive_or_prefix_segment(last)
        || last.eq_ignore_ascii_case("unknown album")
    {
        return None;
    }
    let cleaned: String = last.chars().filter(|&c| !c.is_control()).collect();
    if cleaned.is_empty() {
        None
    } else {
        Some(cleaned)
    }
}

fn is_windows_reserved_device_name(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    matches!(
        upper.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

/// Builds a safe cross-platform save filename (`<Album> - Diagnostic.json`).
pub fn clean_diagnostic_filename(label: Option<&str>) -> String {
    let raw_stem = label
        .and_then(sanitize_album_label)
        .unwrap_or_else(|| "FLAC_Verifier".to_string());
    let mut safe = String::with_capacity(raw_stem.len());
    for ch in raw_stem.chars() {
        if ch.is_control()
            || matches!(ch, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')
        {
            safe.push('_');
        } else {
            safe.push(ch);
        }
    }
    let mut collapsed = String::with_capacity(safe.len());
    let mut prev_space = false;
    for ch in safe.chars() {
        if ch.is_whitespace() {
            if !prev_space {
                collapsed.push(' ');
                prev_space = true;
            }
        } else {
            collapsed.push(ch);
            prev_space = false;
        }
    }
    let trimmed = collapsed.trim().trim_matches('.');
    let truncated: String = trimmed.chars().take(MAX_STEM_CHARS).collect();
    let stem = truncated.trim().trim_matches('.');
    let final_stem = if stem.is_empty() || is_windows_reserved_device_name(stem) {
        "FLAC_Verifier"
    } else {
        stem
    };
    format!("{final_stem}{DIAGNOSTIC_FILE_SUFFIX}")
}

/// Scrubs accidental absolute Windows, POSIX home, or UNC paths from free-text
/// error strings so diagnostic JSON never leaks local directories or usernames.
pub fn scrub_local_paths_in_text(text: &str) -> String {
    if !text.contains('\\')
        && !text.contains("/Users/")
        && !text.contains("/home/")
        && !text.contains("/Volumes/")
        && !text.contains("/mnt/")
        && !text.contains("/media/")
        && !text.contains(":/")
    {
        return text.to_string();
    }
    let mut out_tokens = Vec::new();
    for token in text.split_whitespace() {
        let stripped = token.trim_matches(|c| matches!(c, '"' | '\'' | '(' | ')' | ',' | ';'));
        let looks_like_drive = {
            let b = stripped.as_bytes();
            b.len() >= 3
                && b[0].is_ascii_alphabetic()
                && b[1] == b':'
                && (b[2] == b'\\' || b[2] == b'/')
        };
        let looks_like_unc = stripped.starts_with("\\\\");
        let looks_like_posix_home = stripped.starts_with("/Users/")
            || stripped.starts_with("/home/")
            || stripped.starts_with("/Volumes/")
            || stripped.starts_with("/mnt/")
            || stripped.starts_with("/media/");
        if looks_like_drive || looks_like_unc || looks_like_posix_home {
            let base = sanitize_diagnostic_filename(stripped);
            out_tokens.push(token.replace(stripped, &base));
        } else {
            out_tokens.push(token.to_string());
        }
    }
    out_tokens.join(" ")
}

const MAX_VENDOR_CHARS: usize = 128;

fn sanitize_vendor_string(raw: &str) -> Option<String> {
    let scrubbed = scrub_local_paths_in_text(raw);
    let mut cleaned = String::with_capacity(scrubbed.len().min(MAX_VENDOR_CHARS));
    let mut prev_ws = false;
    let mut count = 0usize;
    for ch in scrubbed.chars() {
        if ch.is_whitespace() {
            if !cleaned.is_empty() && !prev_ws && count < MAX_VENDOR_CHARS {
                cleaned.push(' ');
                prev_ws = true;
                count += 1;
            }
        } else if ch.is_control() {
            continue;
        } else if count < MAX_VENDOR_CHARS {
            cleaned.push(ch);
            prev_ws = false;
            count += 1;
        }
    }
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn sanitize_meta(meta: &Map<String, Value>, include_folder_names: bool) -> Value {
    let mut out = Map::new();
    for key in [
        "sample_rate",
        "bits_per_sample",
        "canales",
        "duracion",
        "tamano_bytes",
        "total_samples",
        "codec",
        "encoder",
        "format",
        "is_float_pcm",
    ] {
        if let Some(v) = meta.get(key) {
            if !v.is_null() {
                out.insert(key.to_string(), v.clone());
            }
        }
    }
    if let Some(vendor) = meta.get("vendor").and_then(|v| v.as_str()) {
        if let Some(clean) = sanitize_vendor_string(vendor) {
            out.insert("vendor".to_string(), json!(clean));
        }
    }
    if let Some(tag) = meta.get("album_tag").and_then(|v| v.as_str()) {
        if include_folder_names {
            if let Some(clean) = sanitize_album_label(tag) {
                out.insert("album_tag".to_string(), json!(clean));
            }
        }
    }
    Value::Object(out)
}

fn sanitize_md5(md5: &Map<String, Value>) -> Value {
    let mut out = Map::new();
    for key in ["estado", "calculado", "almacenado", "detalle"] {
        if let Some(v) = md5.get(key) {
            if !v.is_null() {
                if let Some(s) = v.as_str() {
                    out.insert(key.to_string(), json!(scrub_local_paths_in_text(s)));
                } else {
                    out.insert(key.to_string(), v.clone());
                }
            }
        }
    }
    Value::Object(out)
}

fn sanitize_esp(esp: &Map<String, Value>) -> Value {
    let mut out = Map::new();
    for (k, v) in esp {
        // Never include local spectrogram PNG paths or raw pixel blobs.
        if k == "espectrograma" || k.contains("ruta") || k.contains("path") {
            continue;
        }
        if let Some(s) = v.as_str() {
            out.insert(k.clone(), json!(scrub_local_paths_in_text(s)));
        } else {
            out.insert(k.clone(), v.clone());
        }
    }
    Value::Object(out)
}

fn sanitize_string_array(val: Option<&Value>) -> Value {
    let items: Vec<Value> = val
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|item| item.as_str())
                .map(|s| json!(scrub_local_paths_in_text(s)))
                .collect()
        })
        .unwrap_or_default();
    Value::Array(items)
}

/// Sanitizes a single track analysis result JSON using a strict forensic key allowlist.
pub fn sanitize_track_for_diagnostic(track: &Value, include_folder_names: bool) -> Value {
    let Some(obj) = track.as_object() else {
        return json!({ "archivo": "track.flac" });
    };
    let raw_name = obj
        .get("archivo")
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .or_else(|| obj.get("ruta").and_then(|v| v.as_str()))
        .unwrap_or("track.flac");
    let filename = sanitize_diagnostic_filename(raw_name);

    let mut out = Map::new();
    out.insert("archivo".to_string(), json!(filename));

    if let Some(v) = obj.get("veredicto").filter(|v| !v.is_null()) {
        out.insert("veredicto".to_string(), v.clone());
    }
    if let Some(v) = obj.get("score").filter(|v| !v.is_null()) {
        out.insert("score".to_string(), v.clone());
    }
    if let Some(err) = obj.get("error").and_then(|v| v.as_str()) {
        out.insert("error".to_string(), json!(scrub_local_paths_in_text(err)));
    }
    if let Some(meta) = obj.get("meta").and_then(|v| v.as_object()) {
        out.insert("meta".to_string(), sanitize_meta(meta, include_folder_names));
    }
    if let Some(md5) = obj.get("md5").and_then(|v| v.as_object()) {
        out.insert("md5".to_string(), sanitize_md5(md5));
    }
    if let Some(ar) = obj.get("accuraterip").filter(|v| v.is_object()) {
        out.insert("accuraterip".to_string(), ar.clone());
    }
    if let Some(clip) = obj.get("clip").filter(|v| v.is_object()) {
        out.insert("clip".to_string(), clip.clone());
    }
    if let Some(dr) = obj.get("dr").filter(|v| v.is_object()) {
        out.insert("dr".to_string(), dr.clone());
    }
    if let Some(bdi) = obj.get("bdi").filter(|v| v.is_object()) {
        out.insert("bdi".to_string(), bdi.clone());
    }
    if let Some(esp) = obj.get("esp").and_then(|v| v.as_object()) {
        out.insert("esp".to_string(), sanitize_esp(esp));
    }
    out.insert(
        "problemas".to_string(),
        sanitize_string_array(obj.get("problemas")),
    );
    out.insert("notes".to_string(), sanitize_string_array(obj.get("notes")));
    out.insert(
        "evidencias_forenses".to_string(),
        sanitize_string_array(obj.get("evidencias_forenses")),
    );
    if let Some(v) = obj.get("coherencia_album").filter(|v| v.is_boolean()) {
        out.insert("coherencia_album".to_string(), v.clone());
    }
    if let Some(v) = obj.get("album_coherence_action").filter(|v| v.is_string()) {
        out.insert("album_coherence_action".to_string(), v.clone());
    }
    if let Some(s) = obj.get("album_coherence_note").and_then(|v| v.as_str()) {
        out.insert(
            "album_coherence_note".to_string(),
            json!(scrub_local_paths_in_text(s)),
        );
    }

    Value::Object(out)
}

fn summarize_album_context(tracks: &[Value], ctx: &DiagnosticContext) -> Value {
    let mut genuine = 0usize;
    let mut probably = 0usize;
    let mut suspicious = 0usize;
    let mut upscale = 0usize;
    let mut indeterminate = 0usize;
    let mut errors = 0usize;
    let mut tag_album: Option<String> = None;

    for t in tracks {
        let Some(obj) = t.as_object() else {
            continue;
        };
        if tag_album.is_none() {
            if let Some(raw_tag) = obj
                .get("meta")
                .and_then(|m| m.get("album_tag"))
                .and_then(|v| v.as_str())
                .or_else(|| obj.get("album_tag").and_then(|v| v.as_str()))
            {
                tag_album = sanitize_album_label(raw_tag);
            }
        }
        if obj.get("error").is_some_and(|v| !v.is_null() && v != "") {
            errors += 1;
            continue;
        }
        match obj.get("veredicto").and_then(|v| v.as_str()) {
            Some("GENUINE LOSSLESS") => genuine += 1,
            Some("PROBABLY LOSSLESS") => probably += 1,
            Some("SUSPICIOUS") => suspicious += 1,
            Some("PROBABLE UPSCALE") => upscale += 1,
            _ => indeterminate += 1,
        }
    }

    let album_label = if ctx.include_folder_names {
        ctx.album_title
            .as_deref()
            .and_then(sanitize_album_label)
            .or(tag_album)
    } else {
        tag_album
    };

    let mut map = Map::new();
    if let Some(lbl) = album_label {
        map.insert("album_label".to_string(), json!(lbl));
    }
    map.insert("track_count".to_string(), json!(tracks.len()));
    map.insert(
        "verdict_counts".to_string(),
        json!({
            "GENUINE LOSSLESS": genuine,
            "PROBABLY LOSSLESS": probably,
            "SUSPICIOUS": suspicious,
            "PROBABLE UPSCALE": upscale,
            "indeterminate": indeterminate,
            "error": errors,
        }),
    );
    Value::Object(map)
}

/// Builds a sanitized single-track diagnostic payload (`schema: "flac-verifier-diagnostic-v1"`).
pub fn build_track_diagnostic(
    track: &Value,
    album_tracks: Option<&[Value]>,
    ctx: &DiagnosticContext,
) -> Value {
    let single_slice = [track.clone()];
    let context_slice = album_tracks.filter(|s| !s.is_empty()).unwrap_or(&single_slice);
    let album_context = summarize_album_context(context_slice, ctx);
    let sanitized_track = sanitize_track_for_diagnostic(track, ctx.include_folder_names);

    json!({
        "schema": DIAGNOSTIC_SCHEMA,
        "scope": "track",
        "app_version": ctx.app_version,
        "engine_version": ctx.engine_version,
        "platform": ctx.platform,
        "privacy": {
            "local_paths_stripped": true,
            "folder_names_included": ctx.include_folder_names,
            "audio_included": false
        },
        "album_context": album_context,
        "track": sanitized_track,
    })
}

/// Builds a sanitized full-album diagnostic payload (`schema: "flac-verifier-diagnostic-v1"`).
pub fn build_album_diagnostic(tracks: &[Value], ctx: &DiagnosticContext) -> Value {
    let album_context = summarize_album_context(tracks, ctx);
    let sanitized_tracks: Vec<Value> = tracks
        .iter()
        .map(|t| sanitize_track_for_diagnostic(t, ctx.include_folder_names))
        .collect();

    json!({
        "schema": DIAGNOSTIC_SCHEMA,
        "scope": "album",
        "app_version": ctx.app_version,
        "engine_version": ctx.engine_version,
        "platform": ctx.platform,
        "privacy": {
            "local_paths_stripped": true,
            "folder_names_included": ctx.include_folder_names,
            "audio_included": false
        },
        "album_context": album_context,
        "tracks": sanitized_tracks,
    })
}

/// RFC 3986 percent-encoding for URL query parameter values (zero external crates).
pub fn percent_encode_query_value(input: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(input.len() + 16);
    for &b in input.as_bytes() {
        let is_unreserved =
            b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~');
        if is_unreserved {
            out.push(b as char);
        } else {
            out.push('%');
            out.push(HEX[(b >> 4) as usize] as char);
            out.push(HEX[(b & 0x0F) as usize] as char);
        }
    }
    out
}

fn format_query(params: &[(&str, &str)]) -> String {
    let mut out = String::from(VERDICT_ISSUE_BASE_URL);
    for (idx, &(k, v)) in params.iter().enumerate() {
        out.push(if idx == 0 { '?' } else { '&' });
        out.push_str(k);
        out.push('=');
        out.push_str(&percent_encode_query_value(v));
    }
    out
}

/// Builds a pre-filled GitHub Issue Form URL for `verdict-report.yml`.
///
/// - Always pre-fills `template`, `title`, `app_version`, `engine_version`, and `os`.
/// - For single-track payloads (`scope == "track"`), automatically embeds compact
///   `diagnostic_json` in the URL whenever the full URL stays `<= MAX_ISSUE_URL_LEN`
///   (6,500 chars) to avoid HTTP 414 URI Too Long errors.
/// - For album payloads (or oversized single-track payloads), omits the JSON from the
///   URL and inserts a short guide note referencing `<Album> - Diagnostic.json`.
pub fn build_verdict_issue_url(diagnostic_payload: &Value) -> VerdictIssueUrl {
    let scope = diagnostic_payload
        .get("scope")
        .and_then(|v| v.as_str())
        .unwrap_or("track");
    let app_version = diagnostic_payload
        .get("app_version")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let engine_version = diagnostic_payload
        .get("engine_version")
        .and_then(|v| v.as_str())
        .unwrap_or(ENGINE_VERSION);
    let platform = diagnostic_payload
        .get("platform")
        .and_then(|v| v.as_str())
        .unwrap_or("Other");

    let album_label = diagnostic_payload
        .get("album_context")
        .and_then(|c| c.get("album_label"))
        .and_then(|v| v.as_str());
    let track_name = diagnostic_payload
        .get("track")
        .and_then(|t| t.get("archivo"))
        .and_then(|v| v.as_str());
    let track_verdict = diagnostic_payload
        .get("track")
        .and_then(|t| t.get("veredicto"))
        .and_then(|v| v.as_str());
    let track_count = diagnostic_payload
        .get("album_context")
        .and_then(|c| c.get("track_count"))
        .and_then(|v| v.as_u64())
        .unwrap_or(0);

    let suggested_filename = if scope == "album" {
        clean_diagnostic_filename(album_label)
    } else {
        clean_diagnostic_filename(
            track_name
                .map(crate::audio_io::strip_supported_audio_extension)
                .or(album_label),
        )
    };

    let raw_title = if scope == "album" {
        match album_label {
            Some(lbl) => format!("Verdict report: {lbl} ({track_count} tracks)"),
            None => format!("Verdict report: Album ({track_count} tracks)"),
        }
    } else {
        let name = track_name.unwrap_or("track.flac");
        match track_verdict {
            Some(v) => format!("Verdict report: {v} ({name})"),
            None => format!("Verdict report: {name}"),
        }
    };
    let title: String = raw_title.chars().take(120).collect();

    if scope == "track" {
        if let Ok(compact_json) = serde_json::to_string(diagnostic_payload) {
            let candidate = format_query(&[
                ("template", VERDICT_ISSUE_TEMPLATE),
                ("title", &title),
                ("app_version", app_version),
                ("engine_version", engine_version),
                ("os", platform),
                ("diagnostic_json", &compact_json),
            ]);
            if candidate.len() <= MAX_ISSUE_URL_LEN {
                return VerdictIssueUrl {
                    url: candidate,
                    json_prefilled: true,
                    suggested_filename,
                };
            }
        }
    }

    let guide_note = if scope == "album" {
        format!(
            "Please drag and drop your saved '{suggested_filename}' file into this issue comment (or paste the diagnostic JSON here)."
        )
    } else {
        format!(
            "Diagnostic JSON was copied to your clipboard (too large for URL prefill). Please paste it here or attach '{suggested_filename}'."
        )
    };

    let fallback_url = format_query(&[
        ("template", VERDICT_ISSUE_TEMPLATE),
        ("title", &title),
        ("app_version", app_version),
        ("engine_version", engine_version),
        ("os", platform),
        ("diagnostic_json", &guide_note),
    ]);

    VerdictIssueUrl {
        url: fallback_url,
        json_prefilled: false,
        suggested_filename,
    }
}

/// Validates that a URL strictly points to the official GitHub verdict-report Issue Form.
pub fn validate_verdict_issue_url(url: &str) -> Result<String, String> {
    let trimmed = url.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_ISSUE_URL_LEN {
        return Err("Issue form URL is empty or exceeds maximum safe length".to_string());
    }
    if trimmed.bytes().any(|b| b < 0x21 || b == 0x7F) {
        return Err("Issue form URL contains control characters or whitespace".to_string());
    }
    let expected_prefix = format!("{VERDICT_ISSUE_BASE_URL}?");
    if trimmed != VERDICT_ISSUE_BASE_URL && !trimmed.starts_with(&expected_prefix) {
        return Err(
            "Issue form URL must point strictly to official GitHub repository issues/new"
                .to_string(),
        );
    }
    Ok(trimmed.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_track_with_sensitive_paths(name: &str, path: &str, verdict: &str) -> Value {
        json!({
            "archivo": name,
            "ruta": path,
            "veredicto": verdict,
            "score": 0.54,
            "meta": {
                "sample_rate": 44100,
                "bits_per_sample": 24,
                "canales": 2,
                "duracion": 182.8,
                "tamano_bytes": 28311552,
                "album_tag": "Disco 2 (Pubis Angelical)",
                "local_root": "C:\\Users\\Alice\\PrivateMusic"
            },
            "md5": {
                "estado": "match",
                "calculado": "0123456789abcdef0123456789abcdef",
                "almacenado": "0123456789abcdef0123456789abcdef"
            },
            "accuraterip": { "aplica": false },
            "clip": { "clipped": false, "runs": 0 },
            "dr": { "dr_est": 14.4 },
            "bdi": {
                "aplica": true,
                "lsbs": "active",
                "resolucion_efectiva_bits": 24
            },
            "esp": {
                "techo_hz": 9604,
                "techo_rel_nyquist": 0.4356,
                "clase_corte": "no_cutoff",
                "ratio": 0.89956,
                "var_alta_db": 0.3,
                "native_24bit_analog_floor": true,
                "espectrograma": "C:\\Users\\Alice\\AppData\\Local\\Temp\\_spectrograms\\01.png",
                "finding_codes": []
            },
            "problemas": [],
            "notes": ["Acoustic or low-brightness mix: low spectral ceiling at 9.6 kHz"],
            "evidencias_forenses": ["Spectral ceiling 9.6 kHz (44% of Nyquist)"],
            "coherencia_album": false,
            "cover_path": "\\\\nas-server\\share\\Alice\\folder.jpg"
        })
    }

    #[test]
    fn diagnostic_payload_strips_all_windows_macos_linux_and_unc_paths() {
        let hostile_paths = [
            (
                "C:\\Users\\Alice\\Music\\Private\\01 - Song.flac",
                "01 - Song.flac",
            ),
            (
                "/Users/bob/Desktop/SecretAlbum/02 - Track.flac",
                "02 - Track.flac",
            ),
            (
                "/home/carol/Downloads/Rips/03 - Demo.flac",
                "03 - Demo.flac",
            ),
            (
                "\\\\nas-server\\music\\SecretUser\\Album\\04 - Live.flac",
                "04 - Live.flac",
            ),
            (
                "\\\\?\\D:\\Vault\\05 - Extended.flac",
                "05 - Extended.flac",
            ),
        ];

        let mut tracks = Vec::new();
        for (raw_path, expected_file) in hostile_paths {
            assert_eq!(sanitize_diagnostic_filename(raw_path), expected_file);
            tracks.push(sample_track_with_sensitive_paths(
                raw_path,
                raw_path,
                "SUSPICIOUS",
            ));
        }

        let mut ctx = DiagnosticContext::new("4.1.4", "Windows");
        ctx.album_title = Some("C:\\Users\\Alice\\Music\\Disco 2 (Pubis Angelical)".to_string());
        ctx.include_folder_names = true;

        // 1. Single-track payload
        let track_diag = build_track_diagnostic(&tracks[0], Some(&tracks), &ctx);
        let track_json = serde_json::to_string(&track_diag).unwrap();
        assert_eq!(track_diag["schema"], DIAGNOSTIC_SCHEMA);
        assert_eq!(track_diag["scope"], "track");
        assert_eq!(track_diag["track"]["archivo"], "01 - Song.flac");
        assert_eq!(
            track_diag["album_context"]["album_label"],
            "Disco 2 (Pubis Angelical)"
        );
        for forbidden in [
            "Alice",
            "bob",
            "carol",
            "nas-server",
            "C:\\",
            "D:\\",
            "/Users/",
            "/home/",
            "AppData",
            "PrivateMusic",
            "cover_path",
            "espectrograma",
            "\"ruta\"",
        ] {
            assert!(
                !track_json.contains(forbidden),
                "track diagnostic leaked `{forbidden}` in: {track_json}"
            );
        }

        // 2. Full-album payload
        let album_diag = build_album_diagnostic(&tracks, &ctx);
        let album_json = serde_json::to_string(&album_diag).unwrap();
        assert_eq!(album_diag["schema"], DIAGNOSTIC_SCHEMA);
        assert_eq!(album_diag["scope"], "album");
        assert_eq!(album_diag["tracks"].as_array().unwrap().len(), 5);
        for forbidden in [
            "Alice",
            "bob",
            "carol",
            "nas-server",
            "C:\\",
            "D:\\",
            "/Users/",
            "/home/",
            "AppData",
            "\"ruta\"",
        ] {
            assert!(
                !album_json.contains(forbidden),
                "album diagnostic leaked `{forbidden}` in: {album_json}"
            );
        }

        // 3. Respects #24 include_folder_names = false
        let mut hidden_ctx = ctx.clone();
        hidden_ctx.include_folder_names = false;
        let hidden_track = build_track_diagnostic(&tracks[0], Some(&tracks), &hidden_ctx);
        assert!(hidden_track["track"]["meta"].get("album_tag").is_none());
    }

    #[test]
    fn issue_url_prefills_single_track_under_6500_and_never_exceeds_cap() {
        let track = sample_track_with_sensitive_paths(
            "15 - Sereno Fantastico.flac",
            "C:\\Users\\Alice\\Music\\15 - Sereno Fantastico.flac",
            "PROBABLY LOSSLESS",
        );
        let mut ctx = DiagnosticContext::new("4.1.4", "Windows");
        ctx.album_title = Some("Disco 2 (Pubis Angelical)".to_string());

        // Single track: compact JSON fits well below 6,500 chars and MUST be pre-filled
        let single_diag = build_track_diagnostic(&track, Some(std::slice::from_ref(&track)), &ctx);
        let single_url = build_verdict_issue_url(&single_diag);
        assert!(single_url.json_prefilled, "single track should prefill URL");
        assert!(
            single_url.url.len() <= MAX_ISSUE_URL_LEN,
            "URL len {} exceeded {MAX_ISSUE_URL_LEN}",
            single_url.url.len()
        );
        assert!(single_url.url.starts_with("https://github.com/FraysKosher/flac-verifier/issues/new?template=verdict-report.yml"));
        assert!(single_url.url.contains("app_version=4.1.4"));
        assert!(single_url.url.contains(&format!("engine_version={ENGINE_VERSION}")));
        assert!(single_url.url.contains("os=Windows"));
        assert!(single_url.url.contains("diagnostic_json="));
        assert!(validate_verdict_issue_url(&single_url.url).is_ok());

        // Oversized single track (> 6,500 chars): MUST fall back cleanly without 414
        let mut huge_track = track.clone();
        huge_track["notes"] = json!(vec!["x".repeat(400); 20]);
        let huge_diag = build_track_diagnostic(&huge_track, None, &ctx);
        let huge_url = build_verdict_issue_url(&huge_diag);
        assert!(!huge_url.json_prefilled);
        assert!(huge_url.url.len() <= MAX_ISSUE_URL_LEN);
        assert!(validate_verdict_issue_url(&huge_url.url).is_ok());

        // Album payload: MUST NEVER embed JSON in URL, always suggests <Album> - Diagnostic.json
        let album_tracks = vec![track.clone(); 15];
        let album_diag = build_album_diagnostic(&album_tracks, &ctx);
        let album_url = build_verdict_issue_url(&album_diag);
        assert!(!album_url.json_prefilled);
        assert_eq!(
            album_url.suggested_filename,
            "Disco 2 (Pubis Angelical) - Diagnostic.json"
        );
        assert!(album_url.url.len() <= MAX_ISSUE_URL_LEN);
        assert!(validate_verdict_issue_url(&album_url.url).is_ok());

        // Strict allowlist rejects untrusted hosts/paths
        assert!(validate_verdict_issue_url("https://evil.example/issues/new?x=1").is_err());
        assert!(validate_verdict_issue_url("https://github.com/Other/repo/issues/new").is_err());
    }

    #[test]
    fn sanitize_meta_preserves_format_and_is_float_pcm_fields() {
        let mut track = sample_track_with_sensitive_paths(
            "01 - Float Master.wav",
            "C:\\Users\\Alice\\Music\\01 - Float Master.wav",
            "GENUINE LOSSLESS",
        );
        track["meta"]["format"] = json!("WAV");
        track["meta"]["is_float_pcm"] = json!(true);
        track["meta"]["bits_per_sample"] = json!(32);
        let ctx = DiagnosticContext::new("4.4.0", "Windows");
        let diag = build_track_diagnostic(&track, Some(std::slice::from_ref(&track)), &ctx);
        assert_eq!(diag["track"]["meta"]["format"], json!("WAV"));
        assert_eq!(diag["track"]["meta"]["is_float_pcm"], json!(true));
        assert_eq!(diag["track"]["meta"]["bits_per_sample"], json!(32));
    }

    #[test]
    fn sanitize_meta_preserves_and_scrubs_vendor_field() {
        let mut track = sample_track_with_sensitive_paths(
            "01 - Clean.flac",
            "C:\\Users\\Alice\\Music\\01 - Clean.flac",
            "GENUINE LOSSLESS",
        );
        track["meta"]["vendor"] = json!("  reference libFLAC 1.4.3\t20230623\n");
        let ctx = DiagnosticContext::new("4.4.0", "Windows");
        let diag = build_track_diagnostic(&track, Some(std::slice::from_ref(&track)), &ctx);
        assert_eq!(
            diag["track"]["meta"]["vendor"],
            json!("reference libFLAC 1.4.3 20230623")
        );

        let mut path_track = track.clone();
        path_track["meta"]["vendor"] = json!("Built at C:\\Users\\Alice\\bin\\flac.exe");
        let diag2 = build_track_diagnostic(&path_track, Some(std::slice::from_ref(&path_track)), &ctx);
        let v2 = diag2["track"]["meta"]["vendor"].as_str().unwrap();
        assert!(!v2.contains("Alice"));
        assert!(v2.contains("flac.exe"));
    }
}
