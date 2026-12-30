// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 FLAC VERIFIER Contributors
//! Lightweight pure-Rust PDF 1.4 forensic album report generator.
//!
//! Produces crisp A4 reports using direct PDF 1.4 objects, standard Type1
//! Base-14 fonts (`Helvetica`, `Helvetica-Bold` with WinAnsi
//! encoding - zero embedded font bloat), `/FlateDecode` page content streams,
//! and `/FlateDecode` RGB `/Image` XObjects for Magma spectrograms.
//!
//! Structure matches `informe_pdf.py`:
//!   1. Cover page: brand header, album metadata, executive verdict summary.
//!   2. One forensic detail page per track: verdict badge, 4-column technical
//!      table, detected issues / technical notes, and framed Magma spectrogram.
//!   3. Final summary table across all tracks (with automatic pagination).

use std::collections::{HashMap, VecDeque};
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};

use flate2::write::ZlibEncoder;
use flate2::Compression;
use serde_json::Value;

use crate::audio_io::{
    is_supported_audio_filename, is_supported_audio_path, strip_supported_audio_extension,
};
use crate::flac_io::normalize_path_fs;
use crate::report_png::{render_spectrogram_rgb, RenderedSpectrogram};
use crate::spectrogram::{
    compute_spectrogram_grid_file, SpectrogramGrid, DEFAULT_GRID_HEIGHT, DEFAULT_GRID_WIDTH,
};
use crate::ENGINE_VERSION;

/// Legacy report filename kept for backward-compatible detection of older reports.
pub const REPORT_NAME: &str = "flac_verifier_report.pdf";
/// Clean human-readable report filename suffix (`<Album or Track> - FLAC Verifier.pdf`).
pub const REPORT_SUFFIX: &str = " - FLAC Verifier.pdf";
const MAX_REPORT_STEM_CHARS: usize = 80;

const MM: f64 = 72.0 / 25.4;
const PAGE_W: f64 = 210.0 * MM; // 595.276 pt (A4)
const PAGE_H: f64 = 297.0 * MM; // 841.890 pt (A4)
const MARGIN_L: f64 = 18.0 * MM;
const MARGIN_R: f64 = 18.0 * MM;
const MARGIN_T: f64 = 18.0 * MM;
const MARGIN_B: f64 = 16.0 * MM;
const CONTENT_W: f64 = PAGE_W - MARGIN_L - MARGIN_R; // 174 mm

// Quiet editorial print palette (pure white A4 paper, Obsidian Ink type, hairline rules,
// muted pastel status pills, and ultra-sparing Signal Orange precision accents).
const INK: [f64; 3] = [0.063, 0.067, 0.075]; // Obsidian Ink (#101113)
const INK_MUTED_1: [f64; 3] = [0.251, 0.271, 0.298]; // Editorial charcoal gray (#40454C, 9.5:1)
const INK_MUTED_2: [f64; 3] = [0.333, 0.357, 0.388]; // Medium slate gray (#555B63, 6.8:1)
const INK_MUTED_3: [f64; 3] = [0.408, 0.431, 0.463]; // Crisp graphite gray (#686E76, 5.1:1 AA)
const RULE_STRONG: [f64; 3] = [0.067, 0.067, 0.067]; // #111111
const RULE_MID: [f64; 3] = [0.200, 0.200, 0.200]; // #333333
const RULE_SOFT: [f64; 3] = [0.898, 0.906, 0.922]; // #E5E7EB
const SURFACE_TAG: [f64; 3] = [0.941, 0.941, 0.941]; // #F0F0F0
const ACCENT: [f64; 3] = [0.945, 0.353, 0.141]; // Signal Orange (#F15A24)

// Geometric vector wordmark for "FLAC" (normalized to origin 0..276 x 0..48 Y-down space).
const FLAC_WORDMARK_PDF_PATH: &str = "\
0 0 m 62 0 l 62 10 l 13 10 l 13 22 l 50 22 l 50 32 l 13 32 l 13 48 l 0 48 l h \
74 0 m 87 0 l 87 38 l 128 38 l 128 48 l 74 48 l h \
170 0 m 206 48 l 191 48 l 170 18 l 149 48 l 134 48 l h \
218 12 m 218 4 222.67 0 232 0 c 276 0 l 276 10 l 234 10 l 232 10 231 11.33 231 14 c 231 34 l 231 36.67 232 38 234 38 c 276 38 l 276 48 l 232 48 l 222.67 48 218 44 218 36 c h";

// Pure PDF 1.4 vector geometry for the Falcon Precision mark (normalized 512x512
// Y-down SVG viewBox; mapped into PDF's Y-up coordinate space via a negative Y scale
// transform inside `PageBuilder::draw_falcon_mark`). Zero raster/PNG overhead.
const FALCON_BODY_PDF_PATHS: &[&str] = &[
    "428.35 168.79 m 436.93 185.11 436.61 203.41 428.77 215.85 c 413.61 203.41 389.87 197.55 363.62 197.55 c 305.29 197.55 253.92 231.85 236.03 261.77 c 207.69 236.26 l 224.84 212.1 265.83 191.39 288.13 184.93 c 251.32 169.87 204.35 168.83 167.88 176.99 c 187.34 166.11 217.05 160.04 242.44 160.04 c 268.9 160.04 295.68 166.95 315.24 173.75 c 330.4 179.08 345.35 183.16 358.63 183.16 c 382.79 183.58 404.85 171.34 416.48 155.34 c 387.51 109.22 331.33 85.05 270.89 85.05 c 219.12 85.05 172.61 105.85 151.04 125.41 c 178.86 115.37 212.51 110.67 240.35 114.96 c 183.44 118.3 133.68 142.98 106.92 168.29 c 113.09 166.62 119.26 165.15 124.9 164.73 c 84.96 190.98 57.01 231.99 57.01 276.84 c 57.01 348.56 120.88 398.75 167.85 398.75 c 390.49 398.75 l 375.43 378.57 357.24 360.58 340.49 346.55 c 314.87 324.9 297.61 307.02 297.61 283.07 c 297.61 271.36 301.59 261.52 307.03 256.3 c 306.08 268.85 308.7 279.41 315.5 290.49 c 324.7 305.55 337.46 321.87 345.93 331.59 c 346.24 331.59 l 335.16 313.08 327.21 293.84 327.21 276.49 c 327.21 241.36 359.62 217.33 393.19 217.33 c 416.72 217.33 441.6 227.47 440.77 248.07 c 448.4 238.24 452.38 227.26 452.38 215.13 c 452.38 195.68 441.08 177.7 428.32 168.8 c h",
    "409.23 169.28 m 407.25 171.06 409.13 177.02 413.63 177.13 c 416.76 177.23 419.17 178.38 420.74 180.06 c 420.53 171.69 413.94 168.13 409.23 169.29 c h",
];

const FALCON_ACCENT_PDF_PATHS: &[&str] = &[
    "362.81 151.64 m 360.62 155.19 356.64 157.6 351.94 157.6 c 343.78 157.6 338.45 150.17 340.54 142.33 c 310.84 131.56 l 322.66 141.39 l 319.83 155.61 333.74 170.88 349.95 170.88 c 359.47 170.88 367.94 166.07 371.91 159.48 c 378.19 158.96 l 362.81 151.64 l h",
    "105.12 251.0 m 101.25 251.0 98.22 253.93 98.22 257.59 c 98.22 281.33 l 98.22 284.99 101.35 288.13 105.12 288.13 c 108.88 288.13 112.12 285.2 112.12 281.33 c 112.12 257.59 l 112.12 253.93 108.99 251.0 105.12 251.0 c h",
    "130.31 229.87 m 126.45 229.87 123.52 232.8 123.52 236.46 c 123.52 302.78 l 123.52 306.44 126.55 309.58 130.31 309.58 c 134.18 309.58 137.43 306.66 137.43 302.78 c 137.43 236.46 l 137.43 232.8 134.19 229.87 130.31 229.87 c h",
    "155.56 204.43 m 151.69 204.43 148.87 207.46 148.87 211.02 c 148.87 327.39 l 148.87 331.16 151.8 334.29 155.56 334.29 c 159.43 334.29 162.78 331.37 162.78 327.39 c 162.78 211.02 l 162.78 207.46 159.43 204.43 155.56 204.43 c h",
    "180.85 229.97 m 176.98 229.97 174.05 232.9 174.05 236.56 c 174.05 302.64 l 174.05 306.3 177.09 309.44 180.85 309.44 c 184.62 309.44 187.86 306.51 187.86 302.64 c 187.86 236.56 l 187.86 232.9 184.72 229.97 180.85 229.97 c h",
    "206.15 251.1 m 202.28 251.1 199.25 254.03 199.25 257.69 c 199.25 281.22 l 199.25 284.77 202.28 287.8 206.15 287.8 c 209.91 287.8 212.84 284.98 212.84 281.22 c 212.84 257.69 l 212.84 254.03 209.81 251.1 206.15 251.1 c h",
];

// 360-degree precision ring (cx=256, cy=256, r=234, kappa=0.55228475*r=129.23).
const FALCON_RING_PDF_PATH: &str = "490.00 256.00 m 490.00 385.23 385.23 490.00 256.00 490.00 c 126.77 490.00 22.00 385.23 22.00 256.00 c 22.00 126.77 126.77 22.00 256.00 22.00 c 385.23 22.00 490.00 126.77 490.00 256.00 c h";

#[derive(Clone, Copy)]
struct VerdictTone {
    label: &'static str,
    text: [f64; 3],
    bg: [f64; 3],
}

// Quiet, restrained pastel status pills matching the editorial print system.
const TONE_OK: VerdictTone = VerdictTone {
    label: "GENUINE LOSSLESS",
    text: [0.271, 0.392, 0.286], // #456449
    bg: [0.910, 0.957, 0.910],   // #E8F4E8
};
const TONE_PROB: VerdictTone = VerdictTone {
    label: "PROBABLY LOSSLESS",
    text: [0.235, 0.380, 0.365], // #3C615D
    bg: [0.918, 0.953, 0.949],   // #EAF3F2
};
const TONE_WARN: VerdictTone = VerdictTone {
    label: "SUSPICIOUS",
    text: [0.549, 0.333, 0.333], // #8C5555
    bg: [0.992, 0.941, 0.941],   // #FDF0F0
};
const TONE_BAD: VerdictTone = VerdictTone {
    label: "PROBABLE UPSCALE",
    text: [0.384, 0.341, 0.529], // #625787
    bg: [0.953, 0.941, 0.980],   // #F3F0FA
};
const TONE_UNK: VerdictTone = VerdictTone {
    label: "INDETERMINATE",
    text: [0.420, 0.440, 0.470],
    bg: [0.945, 0.950, 0.955],
};
const TONE_ERR: VerdictTone = VerdictTone {
    label: "NO VERDICT (ERROR)",
    text: [0.580, 0.260, 0.280],
    bg: [0.988, 0.933, 0.937],
};

#[derive(Debug, Clone)]
pub struct PdfReportOutcome {
    pub ok: bool,
    pub ruta: Option<String>,
    pub paginas: usize,
    pub error: Option<String>,
}

/// Controls how local drive paths and folder names appear in generated PDF
/// reports and exported library logs.
///
/// Privacy-first default (`include_drive_path: false, include_folder_names: true`)
/// omits local drive letters, mount roots, and usernames while keeping the album
/// folder name or track filename readable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PathPrivacyOptions {
    /// Include full local drive/root path (e.g. `C:\Users\...\Album`).
    pub include_drive_path: bool,
    /// Include folder names (e.g. album/parent folder name). When `false`,
    /// all folder names and drive prefixes are omitted.
    pub include_folder_names: bool,
}

impl Default for PathPrivacyOptions {
    fn default() -> Self {
        Self {
            include_drive_path: false,
            include_folder_names: true,
        }
    }
}

fn is_drive_or_prefix_segment(seg: &str) -> bool {
    let b = seg.as_bytes();
    (b.len() == 2 && b[0].is_ascii_alphabetic() && b[1] == b':')
        || seg == "?"
        || seg.eq_ignore_ascii_case("UNC")
}

/// Splits a raw OS path (Windows or POSIX) into non-empty path segments,
/// stripping leading drive/UNC prefix markers without unsafe UTF-8 indexing.
fn non_prefix_segments(raw_path: &str) -> Vec<&str> {
    let mut parts: Vec<&str> = raw_path
        .split(['/', '\\'])
        .filter(|s| !s.is_empty())
        .collect();
    // Strip leading `\\?\`, `\\?\UNC\server\share` markers or `C:` drive prefix.
    while let Some(&first) = parts.first() {
        if is_drive_or_prefix_segment(first) {
            parts.remove(0);
        } else {
            break;
        }
    }
    parts
}

/// Sanitizes a track file path for CSV/JSON/text log exports according to
/// `PathPrivacyOptions`.
///
/// - `include_drive_path: true, include_folder_names: true` -> original full path
/// - `include_drive_path: false, include_folder_names: true` -> `<parent_folder>/<filename>`
/// - `include_folder_names: false` -> `<filename>` only
pub fn format_export_path(raw_path: &str, privacy: PathPrivacyOptions) -> String {
    let trimmed = raw_path.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if privacy.include_drive_path && privacy.include_folder_names {
        return trimmed.to_string();
    }
    let segs = non_prefix_segments(trimmed);
    let Some(&file_name) = segs.last() else {
        return String::new();
    };
    if !privacy.include_folder_names {
        return file_name.to_string();
    }
    if segs.len() >= 2 {
        format!("{}/{file_name}", segs[segs.len() - 2])
    } else {
        file_name.to_string()
    }
}

/// Computes `(cover_label, footer_label)` for a PDF report from the analyzed
/// path, track results, and `PathPrivacyOptions`.
pub fn format_pdf_target_labels(
    analyzed_path: &Path,
    results: &[Value],
    privacy: PathPrivacyOptions,
) -> (String, String) {
    let raw = analyzed_path.to_string_lossy();
    let is_single_file = is_supported_audio_filename(&raw);
    let segs = non_prefix_segments(&raw);
    let basename = segs
        .last()
        .map(|s| (*s).to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| if is_single_file { "track.flac".to_string() } else { "Album".to_string() });
    let display_basename = if is_single_file {
        clean_track_display_title(&basename).to_string()
    } else {
        basename.clone()
    };

    let tag_album = results.iter().find_map(|r| {
        let raw_tag = r
            .get("meta")
            .and_then(|m| m.get("album_tag"))
            .and_then(|v| v.as_str())
            .or_else(|| r.get("album_tag").and_then(|v| v.as_str()))?;
        let t = raw_tag.trim();
        if t.is_empty() || t.eq_ignore_ascii_case("unknown album") {
            None
        } else {
            Some(t.to_string())
        }
    });

    if !privacy.include_folder_names {
        if is_single_file {
            return (display_basename.clone(), display_basename);
        }
        if let Some(title) = tag_album {
            return (title.clone(), title);
        }
        let (all_flac, _) = batch_format_profile(results);
        return (
            "Omitted (folder names hidden)".to_string(),
            if all_flac {
                "FLAC verification report".to_string()
            } else {
                "Lossless audio verification report".to_string()
            },
        );
    }

    if privacy.include_drive_path {
        (raw.into_owned(), display_basename)
    } else {
        (display_basename.clone(), display_basename)
    }
}

// ─── Path sanitization & clean report naming ─────────────────────────────────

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

fn sanitize_label_with_cap(text: &str, max_chars: usize) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        if (ch as u32) < 32 || matches!(ch, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') {
            out.push('_');
        } else {
            out.push(ch);
        }
    }
    let collapsed = out.split_whitespace().collect::<Vec<_>>().join(" ");
    let truncated: String = collapsed.chars().take(max_chars).collect();
    let trimmed = truncated.trim_matches(|c| c == ' ' || c == '.');
    if trimmed.is_empty() {
        "album".to_string()
    } else if is_windows_reserved_device_name(trimmed) {
        format!("_{trimmed}")
    } else {
        trimmed.to_string()
    }
}

fn sanitize_label(text: &str) -> String {
    sanitize_label_with_cap(text, MAX_REPORT_STEM_CHARS)
}

/// Computes the PDF destination path using a clean, human-readable filename:
/// `<Album or Track> - FLAC Verifier.pdf`.
///
/// Inside the analyzed album/track folder (`output_dir == None`), the path is
/// deterministic so regenerating overwrites the existing report cleanly. In a
/// custom `output_dir`, collisions disambiguate with parent folder or `(2)..`.
pub fn report_path(analyzed_path: &Path, output_dir: Option<&Path>) -> PathBuf {
    let abs = if analyzed_path.is_absolute() {
        analyzed_path.to_path_buf()
    } else {
        std::env::current_dir()
            .map(|c| c.join(analyzed_path))
            .unwrap_or_else(|_| analyzed_path.to_path_buf())
    };
    let raw_name = if abs.is_dir() || !is_supported_audio_path(&abs) {
        abs.file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "album".to_string())
    } else {
        abs.file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "track".to_string())
    };
    let safe_name = sanitize_label(&raw_name);

    let Some(out_dir) = output_dir.filter(|p| !p.as_os_str().is_empty()) else {
        let base = if abs.is_dir() {
            abs
        } else {
            abs.parent().unwrap_or_else(|| Path::new(".")).to_path_buf()
        };
        return base.join(format!("{safe_name}{REPORT_SUFFIX}"));
    };

    let out_base = if out_dir.is_absolute() {
        out_dir.to_path_buf()
    } else {
        std::env::current_dir()
            .map(|c| c.join(out_dir))
            .unwrap_or_else(|_| out_dir.to_path_buf())
    };

    let primary = out_base.join(format!("{safe_name}{REPORT_SUFFIX}"));
    if !primary.exists() {
        return primary;
    }

    if let Some(parent_raw) = abs.parent().and_then(|p| p.file_name()) {
        let parent_clean = sanitize_label_with_cap(&parent_raw.to_string_lossy(), 40);
        let with_parent = out_base.join(format!("{parent_clean} - {safe_name}{REPORT_SUFFIX}"));
        if !with_parent.exists() {
            return with_parent;
        }
    }

    for suffix in 2usize..10_000 {
        let cand = out_base.join(format!("{safe_name} ({suffix}){REPORT_SUFFIX}"));
        if !cand.exists() {
            return cand;
        }
    }
    out_base.join(format!("{safe_name} (copy){REPORT_SUFFIX}"))
}

// ─── Minimal PDF 1.4 Writer ──────────────────────────────────────────────────

#[derive(Clone, Copy)]
enum Font {
    Regular,
    Bold,
}

impl Font {
    fn tag(self) -> &'static str {
        match self {
            Font::Regular => "/F1",
            Font::Bold => "/F2",
        }
    }
}

/// Converts a UTF-8 string into WinAnsi bytes escaped for a PDF `(...)` literal.
fn push_pdf_escaped_winansi_bytes(out: &mut Vec<u8>, s: &str) {
    out.reserve(s.len() + 8);
    if s.is_ascii() {
        for &b in s.as_bytes() {
            match b {
                b'\\' => out.extend_from_slice(b"\\\\"),
                b'(' => out.extend_from_slice(b"\\("),
                b')' => out.extend_from_slice(b"\\)"),
                b'\r' | b'\n' | b'\t' => out.push(b' '),
                b' '..=b'~' => out.push(b),
                _ => out.push(b'?'),
            }
        }
        return;
    }
    for ch in s.chars() {
        match ch {
            '\\' => out.extend_from_slice(b"\\\\"),
            '(' => out.extend_from_slice(b"\\("),
            ')' => out.extend_from_slice(b"\\)"),
            '\r' | '\n' | '\t' => out.push(b' '),
            ' '..='~' => out.push(ch as u8),
            // Useful typography mapped directly into WinAnsiEncoding bytes:
            '€' => out.extend_from_slice(b"\\200"),
            '…' => out.extend_from_slice(b"\\205"),
            'Š' => out.extend_from_slice(b"\\212"),
            'Œ' => out.extend_from_slice(b"\\214"),
            'Ž' => out.extend_from_slice(b"\\216"),
            '‘' => out.extend_from_slice(b"\\221"),
            '’' => out.extend_from_slice(b"\\222"),
            '“' => out.extend_from_slice(b"\\223"),
            '”' => out.extend_from_slice(b"\\224"),
            '•' => out.extend_from_slice(b"\\225"),
            '–' => out.extend_from_slice(b"\\226"),
            '—' => out.extend_from_slice(b"\\227"),
            '™' => out.extend_from_slice(b"\\231"),
            'š' => out.extend_from_slice(b"\\232"),
            'œ' => out.extend_from_slice(b"\\234"),
            'ž' => out.extend_from_slice(b"\\236"),
            'Ÿ' => out.extend_from_slice(b"\\237"),
            '·' => out.extend_from_slice(b"\\267"),
            '²' => out.extend_from_slice(b"\\262"),
            '±' => out.extend_from_slice(b"\\261"),
            '°' => out.extend_from_slice(b"\\260"),
            '×' => out.extend_from_slice(b"\\327"),
            '≤' => out.extend_from_slice(b"<="),
            '≥' => out.extend_from_slice(b">="),
            'σ' => out.extend_from_slice(b"sigma"),
            'Δ' => out.push(b'd'),
            c if (0xA0..=0xFF).contains(&(c as u32)) => {
                let v = c as u32;
                out.push(b'\\');
                out.push(b'0' + ((v >> 6) & 7) as u8);
                out.push(b'0' + ((v >> 3) & 7) as u8);
                out.push(b'0' + (v & 7) as u8);
            }
            _ => out.push(b'?'),
        }
    }
}

#[cfg(test)]
fn pdf_escape_winansi(s: &str) -> String {
    let mut out = Vec::with_capacity(s.len() + 16);
    push_pdf_escaped_winansi_bytes(&mut out, s);
    // All emitted bytes are ASCII.
    String::from_utf8(out).unwrap_or_default()
}

#[inline]
fn char_width_units(ch: char) -> f64 {
    match ch {
        'σ' => 2.65, // rendered as "sigma"
        '≤' | '≥' => 1.16, // rendered as "<=" / ">="
        ' ' | 'i' | 'l' | 'I' | '!' | '|' | '.' | ',' | ':' | ';' | '\'' | '·' => 0.28,
        'f' | 'j' | 'r' | 't' | '(' | ')' | '[' | ']' | '-' | '/' => 0.34,
        'W' => 0.95,
        'M' | 'm' | 'w' | '%' | '@' | '—' => 0.85,
        'G' | 'O' | 'Q' | 'D' | 'H' | 'N' | 'U' => 0.74,
        'A'..='Z' => 0.68,
        '0'..='9' => 0.56,
        _ => 0.55,
    }
}

/// Approximate width of text in points for Helvetica, accounting for WinAnsi expansions
/// (`σ` -> `sigma`, `≤` -> `<=`, `≥` -> `>=`) and wide uppercase glyphs (`W`, `M`, `G`, `O`, `Q`).
fn approx_text_width(text: &str, font: Font, size: f64) -> f64 {
    let scale = if matches!(font, Font::Bold) { 1.03 } else { 1.0 };
    let mut units = 0.0;
    for ch in text.chars() {
        units += char_width_units(ch);
    }
    units * size * scale
}

/// Exact Adobe AFM Helvetica-Bold width in points for uppercase status pills,
/// keeping rounded verdict badges visually centered with symmetric padding.
fn approx_pill_text_width(label: &str, size: f64, char_space: f64) -> f64 {
    let mut units = 0.0;
    let mut count = 0usize;
    for ch in label.chars() {
        count += 1;
        let w = match ch {
            ' ' | 'I' => 0.278,
            'J' => 0.556,
            'F' | 'L' | 'T' | 'Z' => 0.611,
            'E' | 'P' | 'S' | 'V' | 'X' | 'Y' => 0.667,
            'A' | 'B' | 'C' | 'D' | 'H' | 'K' | 'N' | 'R' | 'U' => 0.722,
            'G' | 'O' | 'Q' => 0.778,
            'M' => 0.833,
            'W' => 0.944,
            '-' => 0.333,
            _ => 0.611,
        };
        units += w;
    }
    units * size + (count.saturating_sub(1) as f64) * char_space
}

#[inline]
fn push_u64_ascii(out: &mut Vec<u8>, mut v: u64) {
    let mut buf = [0u8; 20];
    let mut idx = 20usize;
    loop {
        idx -= 1;
        buf[idx] = b'0' + (v % 10) as u8;
        v /= 10;
        if v == 0 {
            break;
        }
    }
    out.extend_from_slice(&buf[idx..]);
}

#[inline]
fn push_usize_ascii(out: &mut Vec<u8>, v: usize) {
    push_u64_ascii(out, v as u64);
}

#[inline]
fn push_f64_fixed(out: &mut Vec<u8>, x: f64, scale: f64, decimals: usize) {
    if x.is_finite() && x.abs() <= 1.0e7 {
        let scaled = (x * scale).round_ties_even();
        let neg = scaled < 0.0 || (scaled == 0.0 && x.is_sign_negative());
        if neg {
            out.push(b'-');
        }
        let abs_scaled = scaled.abs() as u64;
        let div = scale as u64;
        let whole = abs_scaled / div;
        let frac = abs_scaled % div;
        push_u64_ascii(out, whole);
        out.push(b'.');
        let mut buf = [b'0'; 6];
        let mut f = frac;
        for slot in buf[..decimals].iter_mut().rev() {
            *slot = b'0' + (f % 10) as u8;
            f /= 10;
        }
        out.extend_from_slice(&buf[..decimals]);
    } else {
        use std::io::Write;
        let _ = write!(out, "{x:.decimals$}");
    }
}

#[inline]
fn push_f2(out: &mut Vec<u8>, x: f64) {
    push_f64_fixed(out, x, 100.0, 2);
}

#[inline]
fn push_f3(out: &mut Vec<u8>, x: f64) {
    push_f64_fixed(out, x, 1000.0, 3);
}

#[inline]
fn push_f6(out: &mut Vec<u8>, x: f64) {
    push_f64_fixed(out, x, 1_000_000.0, 6);
}

fn wrap_text(text: &str, font: Font, size: f64, max_w: f64) -> Vec<String> {
    let scale = if matches!(font, Font::Bold) { 1.03 } else { 1.0 };
    let scale_size = size * scale;
    let mut words = text.split_whitespace().peekable();
    if words.peek().is_none() {
        return vec![String::new()];
    }
    let mut lines: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut cur_units = 0.0f64;
    for word in words {
        let mut word_units = 0.0f64;
        for ch in word.chars() {
            word_units += char_width_units(ch);
        }
        if word_units * scale_size > max_w {
            if !cur.is_empty() {
                lines.push(std::mem::take(&mut cur));
                cur_units = 0.0;
            }
            // Split long space-less paths/tokens cleanly at separators or width boundary.
            let mut piece = String::with_capacity(word.len().min(64));
            let mut piece_units = 0.0f64;
            for ch in word.chars() {
                let cw = char_width_units(ch);
                let next_units = piece_units + cw;
                if next_units * scale_size > max_w && !piece.is_empty() {
                    lines.push(std::mem::take(&mut piece));
                    piece.push(ch);
                    piece_units = cw;
                } else {
                    piece.push(ch);
                    piece_units = next_units;
                }
            }
            if !piece.is_empty() {
                cur = piece;
                cur_units = piece_units;
            }
            continue;
        }
        if cur.is_empty() {
            cur.push_str(word);
            cur_units = word_units;
        } else {
            let mut cand_units = cur_units + char_width_units(' ');
            for ch in word.chars() {
                cand_units += char_width_units(ch);
            }
            if cand_units * scale_size <= max_w {
                cur.push(' ');
                cur.push_str(word);
                cur_units = cand_units;
            } else {
                lines.push(std::mem::take(&mut cur));
                cur.push_str(word);
                cur_units = word_units;
            }
        }
    }
    if !cur.is_empty() {
        lines.push(cur);
    }
    lines
}

fn truncate_to_width(text: &str, font: Font, size: f64, max_w: f64) -> String {
    if approx_text_width(text, font, size) <= max_w {
        return text.to_string();
    }
    let scale = if matches!(font, Font::Bold) { 1.03 } else { 1.0 };
    let scale_size = size * scale;
    let dot_u = char_width_units('.');
    let mut out = String::with_capacity(text.len().min(64) + 3);
    let mut units = 0.0f64;
    for ch in text.chars() {
        let next_units = units + char_width_units(ch);
        let with_ellipsis = ((next_units + dot_u) + dot_u) + dot_u;
        if with_ellipsis * scale_size > max_w {
            break;
        }
        out.push(ch);
        units = next_units;
    }
    out.push_str("...");
    out
}

struct PageBuilder {
    ops: Vec<u8>,
    images: Vec<(String, usize)>, // (resource_name, image_obj_id)
}

impl PageBuilder {
    fn new() -> Self {
        Self {
            ops: Vec::with_capacity(8192),
            images: Vec::new(),
        }
    }

    #[inline]
    fn py(y_top: f64) -> f64 {
        PAGE_H - y_top
    }

    fn set_fill(&mut self, c: [f64; 3]) {
        push_f3(&mut self.ops, c[0]);
        self.ops.push(b' ');
        push_f3(&mut self.ops, c[1]);
        self.ops.push(b' ');
        push_f3(&mut self.ops, c[2]);
        self.ops.extend_from_slice(b" rg\n");
    }

    fn set_stroke(&mut self, c: [f64; 3]) {
        push_f3(&mut self.ops, c[0]);
        self.ops.push(b' ');
        push_f3(&mut self.ops, c[1]);
        self.ops.push(b' ');
        push_f3(&mut self.ops, c[2]);
        self.ops.extend_from_slice(b" RG\n");
    }

    fn fill_rect(&mut self, x: f64, y_top: f64, w: f64, h: f64, c: [f64; 3]) {
        self.set_fill(c);
        let y_bot = Self::py(y_top + h);
        push_f2(&mut self.ops, x);
        self.ops.push(b' ');
        push_f2(&mut self.ops, y_bot);
        self.ops.push(b' ');
        push_f2(&mut self.ops, w);
        self.ops.push(b' ');
        push_f2(&mut self.ops, h);
        self.ops.extend_from_slice(b" re f\n");
    }

    fn stroke_rect(&mut self, x: f64, y_top: f64, w: f64, h: f64, lw: f64, c: [f64; 3]) {
        self.set_stroke(c);
        let y_bot = Self::py(y_top + h);
        push_f2(&mut self.ops, lw);
        self.ops.extend_from_slice(b" w ");
        push_f2(&mut self.ops, x);
        self.ops.push(b' ');
        push_f2(&mut self.ops, y_bot);
        self.ops.push(b' ');
        push_f2(&mut self.ops, w);
        self.ops.push(b' ');
        push_f2(&mut self.ops, h);
        self.ops.extend_from_slice(b" re S\n");
    }

    #[inline]
    fn push_pair2(&mut self, a: f64, b: f64) {
        push_f2(&mut self.ops, a);
        self.ops.push(b' ');
        push_f2(&mut self.ops, b);
    }

    fn round_rect_path(&mut self, x: f64, y_top: f64, w: f64, h: f64, r: f64) {
        let r = r.min(w * 0.5).min(h * 0.5).max(0.0);
        let k = r * 0.552_284_75;
        let x0 = x;
        let x1 = x + w;
        let yt = Self::py(y_top);
        let yb = Self::py(y_top + h);
        self.push_pair2(x0 + r, yt);
        self.ops.extend_from_slice(b" m ");
        self.push_pair2(x1 - r, yt);
        self.ops.extend_from_slice(b" l ");
        self.push_pair2(x1 - r + k, yt);
        self.ops.push(b' ');
        self.push_pair2(x1, yt - r + k);
        self.ops.push(b' ');
        self.push_pair2(x1, yt - r);
        self.ops.extend_from_slice(b" c ");
        self.push_pair2(x1, yb + r);
        self.ops.extend_from_slice(b" l ");
        self.push_pair2(x1, yb + r - k);
        self.ops.push(b' ');
        self.push_pair2(x1 - r + k, yb);
        self.ops.push(b' ');
        self.push_pair2(x1 - r, yb);
        self.ops.extend_from_slice(b" c ");
        self.push_pair2(x0 + r, yb);
        self.ops.extend_from_slice(b" l ");
        self.push_pair2(x0 + r - k, yb);
        self.ops.push(b' ');
        self.push_pair2(x0, yb + r - k);
        self.ops.push(b' ');
        self.push_pair2(x0, yb + r);
        self.ops.extend_from_slice(b" c ");
        self.push_pair2(x0, yt - r);
        self.ops.extend_from_slice(b" l ");
        self.push_pair2(x0, yt - r + k);
        self.ops.push(b' ');
        self.push_pair2(x0 + r - k, yt);
        self.ops.push(b' ');
        self.push_pair2(x0 + r, yt);
        self.ops.extend_from_slice(b" c h\n");
    }

    fn fill_round_rect(&mut self, x: f64, y_top: f64, w: f64, h: f64, r: f64, c: [f64; 3]) {
        self.set_fill(c);
        self.round_rect_path(x, y_top, w, h, r);
        self.ops.extend_from_slice(b"f\n");
    }

    fn fill_circle(&mut self, cx: f64, cy_top: f64, r: f64, c: [f64; 3]) {
        self.set_fill(c);
        let cy = Self::py(cy_top);
        let k = r * 0.552_284_75;
        self.push_pair2(cx + r, cy);
        self.ops.extend_from_slice(b" m ");
        self.push_pair2(cx + r, cy + k);
        self.ops.push(b' ');
        self.push_pair2(cx + k, cy + r);
        self.ops.push(b' ');
        self.push_pair2(cx, cy + r);
        self.ops.extend_from_slice(b" c ");
        self.push_pair2(cx - k, cy + r);
        self.ops.push(b' ');
        self.push_pair2(cx - r, cy + k);
        self.ops.push(b' ');
        self.push_pair2(cx - r, cy);
        self.ops.extend_from_slice(b" c ");
        self.push_pair2(cx - r, cy - k);
        self.ops.push(b' ');
        self.push_pair2(cx - k, cy - r);
        self.ops.push(b' ');
        self.push_pair2(cx, cy - r);
        self.ops.extend_from_slice(b" c ");
        self.push_pair2(cx + k, cy - r);
        self.ops.push(b' ');
        self.push_pair2(cx + r, cy - k);
        self.ops.push(b' ');
        self.push_pair2(cx + r, cy);
        self.ops.extend_from_slice(b" c h f\n");
    }

    fn line(&mut self, x1: f64, y1_top: f64, x2: f64, y2_top: f64, lw: f64, c: [f64; 3]) {
        self.set_stroke(c);
        push_f2(&mut self.ops, lw);
        self.ops.extend_from_slice(b" w ");
        self.push_pair2(x1, Self::py(y1_top));
        self.ops.extend_from_slice(b" m ");
        self.push_pair2(x2, Self::py(y2_top));
        self.ops.extend_from_slice(b" l S\n");
    }

    fn text(&mut self, x: f64, y_top: f64, font: Font, size: f64, c: [f64; 3], s: &str) {
        self.set_fill(c);
        let baseline = Self::py(y_top + size * 0.80);
        self.ops.extend_from_slice(b"BT ");
        self.ops.extend_from_slice(font.tag().as_bytes());
        self.ops.push(b' ');
        push_f2(&mut self.ops, size);
        self.ops.extend_from_slice(b" Tf 1 0 0 1 ");
        self.push_pair2(x, baseline);
        self.ops.extend_from_slice(b" Tm (");
        push_pdf_escaped_winansi_bytes(&mut self.ops, s);
        self.ops.extend_from_slice(b") Tj ET\n");
    }

    #[allow(clippy::too_many_arguments)]
    fn text_tracked(
        &mut self,
        x: f64,
        y_top: f64,
        font: Font,
        size: f64,
        char_space: f64,
        c: [f64; 3],
        s: &str,
    ) {
        self.set_fill(c);
        let baseline = Self::py(y_top + size * 0.80);
        self.ops.extend_from_slice(b"BT ");
        push_f2(&mut self.ops, char_space);
        self.ops.extend_from_slice(b" Tc ");
        self.ops.extend_from_slice(font.tag().as_bytes());
        self.ops.push(b' ');
        push_f2(&mut self.ops, size);
        self.ops.extend_from_slice(b" Tf 1 0 0 1 ");
        self.push_pair2(x, baseline);
        self.ops.extend_from_slice(b" Tm (");
        push_pdf_escaped_winansi_bytes(&mut self.ops, s);
        self.ops.extend_from_slice(b") Tj 0 Tc ET\n");
    }

    fn text_right(&mut self, right_x: f64, y_top: f64, font: Font, size: f64, c: [f64; 3], s: &str) {
        let w = approx_text_width(s, font, size);
        self.text(right_x - w, y_top, font, size, c, s);
    }

    #[allow(clippy::too_many_arguments)]
    fn text_right_tracked(
        &mut self,
        right_x: f64,
        y_top: f64,
        font: Font,
        size: f64,
        char_space: f64,
        c: [f64; 3],
        s: &str,
    ) {
        let chars = s.chars().count();
        let w = approx_text_width(s, font, size) + (chars.saturating_sub(1) as f64) * char_space;
        self.text_tracked(right_x - w, y_top, font, size, char_space, c, s);
    }

    fn text_center(&mut self, center_x: f64, y_top: f64, font: Font, size: f64, c: [f64; 3], s: &str) {
        let w = approx_text_width(s, font, size);
        self.text(center_x - w * 0.5, y_top, font, size, c, s);
    }

    fn draw_image(&mut self, img_name: &str, img_obj_id: usize, x: f64, y_top: f64, w: f64, h: f64) {
        self.images.push((img_name.to_string(), img_obj_id));
        let y_bot = Self::py(y_top + h);
        self.ops.extend_from_slice(b"q ");
        push_f2(&mut self.ops, w);
        self.ops.extend_from_slice(b" 0 0 ");
        push_f2(&mut self.ops, h);
        self.ops.push(b' ');
        self.push_pair2(x, y_bot);
        self.ops.extend_from_slice(b" cm /");
        self.ops.extend_from_slice(img_name.as_bytes());
        self.ops.extend_from_slice(b" Do Q\n");
    }

    fn draw_falcon_mark(&mut self, x: f64, y_top: f64, size: f64) {
        let s = size / 512.0;
        let y_pdf_top = Self::py(y_top);
        self.ops.extend_from_slice(b"q ");
        push_f6(&mut self.ops, s);
        self.ops.extend_from_slice(b" 0 0 -");
        push_f6(&mut self.ops, s);
        self.ops.push(b' ');
        self.push_pair2(x, y_pdf_top);
        self.ops.extend_from_slice(b" cm\n");
        // Paint 360-degree Signal Orange precision ring first, then Obsidian Ink body and orange accents.
        self.set_stroke(ACCENT);
        self.ops.extend_from_slice(b"20.00 w ");
        self.ops.extend_from_slice(FALCON_RING_PDF_PATH.as_bytes());
        self.ops.extend_from_slice(b" S\n");
        self.set_fill(INK);
        for path in FALCON_BODY_PDF_PATHS {
            self.ops.extend_from_slice(path.as_bytes());
            self.ops.extend_from_slice(b" f\n");
        }
        self.set_fill(ACCENT);
        for path in FALCON_ACCENT_PDF_PATHS {
            self.ops.extend_from_slice(path.as_bytes());
            self.ops.extend_from_slice(b" f\n");
        }
        self.ops.extend_from_slice(b"Q\n");
    }

    fn draw_flac_wordmark(&mut self, x: f64, y_top: f64, height: f64, c: [f64; 3]) {
        let s = height / 48.0;
        let y_pdf_top = Self::py(y_top);
        self.ops.extend_from_slice(b"q ");
        push_f6(&mut self.ops, s);
        self.ops.extend_from_slice(b" 0 0 -");
        push_f6(&mut self.ops, s);
        self.ops.push(b' ');
        self.push_pair2(x, y_pdf_top);
        self.ops.extend_from_slice(b" cm\n");
        self.set_fill(c);
        self.ops.extend_from_slice(FLAC_WORDMARK_PDF_PATH.as_bytes());
        self.ops.extend_from_slice(b" f\nQ\n");
    }

    fn draw_pill(&mut self, x: f64, y_top: f64, label: &str, tone: VerdictTone) -> f64 {
        let size = 7.0;
        let char_space = 0.35;
        let text_w = approx_pill_text_width(label, size, char_space);
        let pad_x = 8.5;
        let pill_w = text_w + pad_x * 2.0;
        let pill_h = 15.0;
        self.fill_round_rect(x, y_top, pill_w, pill_h, pill_h * 0.5, tone.bg);
        self.text_tracked(x + pad_x, y_top + 4.3, Font::Bold, size, char_space, tone.text, label);
        pill_w
    }

    fn draw_pill_right(&mut self, right_x: f64, y_top: f64, label: &str, tone: VerdictTone) -> f64 {
        let size = 7.0;
        let char_space = 0.35;
        let text_w = approx_pill_text_width(label, size, char_space);
        let pad_x = 8.5;
        let pill_w = text_w + pad_x * 2.0;
        self.draw_pill(right_x - pill_w, y_top, label, tone)
    }

    fn draw_running_header(&mut self, left_label: &str, right_label: &str) -> f64 {
        let y = MARGIN_T - 2.0;
        let mark_s = 16.0;
        self.draw_falcon_mark(MARGIN_L, y, mark_s);
        let left_trunc = truncate_to_width(left_label, Font::Bold, 7.2, CONTENT_W * 0.56);
        self.text_tracked(
            MARGIN_L + mark_s + 7.5,
            y + 4.8,
            Font::Bold,
            7.2,
            0.55,
            INK,
            &left_trunc,
        );
        let right_trunc = truncate_to_width(right_label, Font::Regular, 7.0, CONTENT_W * 0.38);
        self.text_right_tracked(
            PAGE_W - MARGIN_R,
            y + 4.9,
            Font::Regular,
            7.0,
            0.45,
            INK_MUTED_3,
            &right_trunc,
        );
        let line_y = y + mark_s + 9.0;
        self.line(MARGIN_L, line_y, PAGE_W - MARGIN_R, line_y, 0.75, RULE_STRONG);
        line_y + 16.0
    }

    fn draw_footer(&mut self, album_label: &str, page_num: usize, total_pages: usize) {
        let line_y = PAGE_H - MARGIN_B - 14.0;
        self.line(MARGIN_L, line_y, PAGE_W - MARGIN_R, line_y, 0.75, RULE_STRONG);
        let ty = line_y + 6.5;

        let brand_lbl = "FLAC VERIFIER";
        self.text_tracked(MARGIN_L, ty, Font::Bold, 7.0, 0.45, INK, brand_lbl);
        let bw = approx_text_width(brand_lbl, Font::Bold, 7.0)
            + (brand_lbl.chars().count().saturating_sub(1) as f64) * 0.45;
        let eng_lbl = format!("  ·  ENGINE {ENGINE_VERSION}  ·  PURE RUST");
        self.text_tracked(MARGIN_L + bw + 2.0, ty, Font::Regular, 7.0, 0.4, INK_MUTED_3, &eng_lbl);
        let ew = approx_text_width(&eng_lbl, Font::Regular, 7.0)
            + (eng_lbl.chars().count().saturating_sub(1) as f64) * 0.4;

        let tag_x = MARGIN_L + bw + ew + 8.0;
        self.fill_rect(tag_x, ty - 1.5, 22.0, 10.5, SURFACE_TAG);
        self.text_center(tag_x + 11.0, ty + 0.5, Font::Bold, 6.5, INK, "PDF");

        let right = format!("PAGE {page_num:02} / {total_pages:02}");
        let right_w = approx_text_width(&right, Font::Bold, 7.0)
            + (right.chars().count().saturating_sub(1) as f64) * 0.45;
        let album_x = tag_x + 22.0 + 12.0;
        let max_album_w = (PAGE_W - MARGIN_R - right_w - 14.0 - album_x).max(0.0);
        if max_album_w > 24.0 {
            let album_disp = truncate_to_width(album_label, Font::Regular, 7.0, max_album_w);
            self.text(album_x, ty, Font::Regular, 7.0, INK_MUTED_3, &album_disp);
        }

        self.text_right_tracked(PAGE_W - MARGIN_R, ty, Font::Bold, 7.0, 0.45, INK, &right);
    }
}

/// Balanced Zlib level for embedded 24-bit RGB spectrogram XObjects:
/// `Compression::fast()` (level 1) grows raw RGB streams by ~18% vs
/// `Compression::default()` (level 6), whereas level 2 delivers ~7x faster
/// compression while keeping PDF size growth well below 15%.
const PDF_IMAGE_ZLIB_COMPRESSION: Compression = Compression::new(2);

struct CompressedPdfImage {
    width: usize,
    height: usize,
    compressed: Vec<u8>,
}

fn compress_rgb_image(img: &RenderedSpectrogram) -> Result<CompressedPdfImage, String> {
    let mut enc = ZlibEncoder::new(
        Vec::with_capacity(img.rgb.len() / 3),
        PDF_IMAGE_ZLIB_COMPRESSION,
    );
    enc.write_all(&img.rgb)
        .map_err(|e| format!("PDF image deflate error: {e}"))?;
    let compressed = enc
        .finish()
        .map_err(|e| format!("PDF image deflate finish error: {e}"))?;
    Ok(CompressedPdfImage {
        width: img.width,
        height: img.height,
        compressed,
    })
}

fn prepare_track_pdf_image(
    res: &Value,
    supplied: Option<SpectrogramGrid>,
    cancel: Option<&AtomicBool>,
) -> Option<CompressedPdfImage> {
    let is_cancelled = || cancel.is_some_and(|c| c.load(Ordering::Acquire));
    if is_cancelled() {
        return None;
    }
    let grid_opt = supplied.or_else(|| {
        let p = res.get("ruta").and_then(|v| v.as_str())?;
        let path = Path::new(p);
        let norm_fs = normalize_path_fs(path);
        if !norm_fs.is_file() {
            return None;
        }
        compute_spectrogram_grid_file(path, DEFAULT_GRID_WIDTH, DEFAULT_GRID_HEIGHT, cancel)
            .ok()
            .flatten()
    });
    if is_cancelled() {
        return None;
    }
    let grid = grid_opt?;
    let rendered = render_spectrogram_rgb(&grid, Some(res));
    drop(grid);
    if is_cancelled() {
        return None;
    }
    compress_rgb_image(&rendered).ok()
}

struct PdfDoc {
    objects: Vec<Vec<u8>>, // 1-indexed via obj_id - 1
}

impl PdfDoc {
    fn new() -> Self {
        Self { objects: Vec::new() }
    }

    fn alloc_id(&mut self) -> usize {
        self.objects.push(Vec::new());
        self.objects.len()
    }

    fn set_object(&mut self, id: usize, body: Vec<u8>) {
        self.objects[id - 1] = body;
    }

    fn add_object(&mut self, body: Vec<u8>) -> usize {
        let id = self.alloc_id();
        self.set_object(id, body);
        id
    }

    fn add_precompressed_rgb_image(&mut self, img: CompressedPdfImage) -> usize {
        let mut body = Vec::with_capacity(140 + img.compressed.len() + 12);
        body.extend_from_slice(b"<< /Type /XObject /Subtype /Image /Width ");
        push_usize_ascii(&mut body, img.width);
        body.extend_from_slice(b" /Height ");
        push_usize_ascii(&mut body, img.height);
        body.extend_from_slice(
            b" /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /FlateDecode /Length ",
        );
        push_usize_ascii(&mut body, img.compressed.len());
        body.extend_from_slice(b" >>\nstream\n");
        body.extend_from_slice(&img.compressed);
        body.extend_from_slice(b"\nendstream");
        self.add_object(body)
    }

    fn add_content_stream(&mut self, ops: &[u8]) -> Result<usize, String> {
        let mut enc = ZlibEncoder::new(Vec::with_capacity(ops.len() / 2), Compression::default());
        enc.write_all(ops)
            .map_err(|e| format!("PDF stream deflate error: {e}"))?;
        let compressed = enc
            .finish()
            .map_err(|e| format!("PDF stream deflate finish error: {e}"))?;

        let mut body = Vec::with_capacity(64 + compressed.len() + 12);
        body.extend_from_slice(b"<< /Filter /FlateDecode /Length ");
        push_usize_ascii(&mut body, compressed.len());
        body.extend_from_slice(b" >>\nstream\n");
        body.extend_from_slice(&compressed);
        body.extend_from_slice(b"\nendstream");
        Ok(self.add_object(body))
    }

    fn serialize(&self, catalog_id: usize, info_id: usize) -> Vec<u8> {
        let est_bytes: usize = self
            .objects
            .iter()
            .map(|b| b.len() + 24)
            .sum::<usize>()
            + self.objects.len() * 20
            + 256;
        let mut out = Vec::with_capacity(est_bytes);
        out.extend_from_slice(b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n");

        let mut offsets = Vec::with_capacity(self.objects.len() + 1);
        offsets.push(0usize);
        for (i, body) in self.objects.iter().enumerate() {
            offsets.push(out.len());
            let obj_num = i + 1;
            push_usize_ascii(&mut out, obj_num);
            out.extend_from_slice(b" 0 obj\n");
            out.extend_from_slice(body);
            out.extend_from_slice(b"\nendobj\n");
        }

        let xref_offset = out.len();
        out.extend_from_slice(b"xref\n0 ");
        push_usize_ascii(&mut out, self.objects.len() + 1);
        out.push(b'\n');
        // PDF 1.4 §3.4.3 requires each xref entry to be EXACTLY 20 bytes (`nnnnnnnnnn ggggg n\r\n`).
        out.extend_from_slice(b"0000000000 65535 f\r\n");
        for &off in &offsets[1..] {
            if off <= 9_999_999_999 {
                let mut entry = *b"0000000000 00000 n\r\n";
                let mut v = off;
                for slot in entry[..10].iter_mut().rev() {
                    *slot = b'0' + (v % 10) as u8;
                    v /= 10;
                    if v == 0 {
                        break;
                    }
                }
                out.extend_from_slice(&entry);
            } else {
                let _ = write!(out, "{off:010} 00000 n\r\n");
            }
        }
        out.extend_from_slice(b"trailer\n<< /Size ");
        push_usize_ascii(&mut out, self.objects.len() + 1);
        out.extend_from_slice(b" /Root ");
        push_usize_ascii(&mut out, catalog_id);
        out.extend_from_slice(b" 0 R /Info ");
        push_usize_ascii(&mut out, info_id);
        out.extend_from_slice(b" 0 R >>\nstartxref\n");
        push_usize_ascii(&mut out, xref_offset);
        out.extend_from_slice(b"\n%%EOF\n");
        out
    }
}

// ─── Formatting helpers (matching `informe_pdf.py`) ──────────────────────────

fn has_error_message(res: &Value) -> bool {
    res.get("error")
        .and_then(|v| v.as_str())
        .is_some_and(|s| !s.trim().is_empty())
}

fn verdict_tone(res: &Value) -> VerdictTone {
    if has_error_message(res) {
        return TONE_ERR;
    }
    match res.get("veredicto").and_then(|v| v.as_str()).unwrap_or("") {
        "GENUINE LOSSLESS" => TONE_OK,
        "PROBABLY LOSSLESS" => TONE_PROB,
        "SUSPICIOUS" => TONE_WARN,
        "PROBABLE UPSCALE" => TONE_BAD,
        _ => TONE_UNK,
    }
}

fn fmt_spaced_int(n: i64) -> String {
    let neg = n < 0;
    let digits = n.unsigned_abs().to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3 + 1);
    if neg {
        out.push('-');
    }
    let len = digits.len();
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (len - i).is_multiple_of(3) {
            out.push(' ');
        }
        out.push(ch);
    }
    out
}

fn fmt_num(val: Option<&Value>, unit: &str, decimals: usize) -> String {
    let Some(v) = val else {
        return "-".to_string();
    };
    if let Some(i) = v.as_i64() {
        if decimals == 0 {
            return format!("{}{unit}", fmt_spaced_int(i));
        }
        return format!("{:.prec$}{unit}", i as f64, prec = decimals);
    }
    if let Some(f) = v.as_f64() {
        if !f.is_finite() {
            return "-".to_string();
        }
        if decimals == 0 {
            return format!("{}{unit}", fmt_spaced_int(f.round() as i64));
        }
        return format!("{f:.prec$}{unit}", prec = decimals);
    }
    "-".to_string()
}

fn fmt_pct(val: Option<&Value>) -> String {
    match val.and_then(|v| v.as_f64()) {
        Some(f) if f.is_finite() => format!("{:.0} %", f * 100.0),
        _ => "-".to_string(),
    }
}

fn is_indeterminate_verdict(res: &Value) -> bool {
    res.get("veredicto")
        .and_then(|v| v.as_str())
        .is_some_and(|s| s.eq_ignore_ascii_case("indeterminate"))
}

fn cutoff_class_label(meta: Option<&Value>, esp: Option<&Value>) -> String {
    let cat = esp
        .and_then(|s| s.get("clase_corte"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    if cat != "far_cutoff" {
        return match cat {
            "no_cutoff" => "no cut-off detected".to_string(),
            "near_nyquist_cutoff" => "inconclusive (anti-alias filter or high-rate codec)".to_string(),
            other => other.to_string(),
        };
    }
    let Some(esp_map) = esp.and_then(|v| v.as_object()) else {
        return "lossy codec signature".to_string();
    };
    let b = |k: &str| esp_map.get(k).and_then(|v| v.as_bool()).unwrap_or(false);
    if b("es_transferencia_dsd") {
        return "DSD/SACD passband".to_string();
    }
    if b("rolloff_analogico_genuino") {
        return "natural analogue roll-off".to_string();
    }
    let sr = meta
        .and_then(|m| m.get("sample_rate"))
        .and_then(|v| v.as_i64())
        .unwrap_or(0);
    if crate::verdict::is_hires_source_nyquist_cutoff(sr, esp_map) {
        return "source Nyquist limit (44.1/48 kHz)".to_string();
    }
    if sr >= 88_200 && b("muro_brickwall_nyquist") {
        return "upscaled lower-rate source boundary".to_string();
    }
    "lossy codec signature".to_string()
}

fn format_utc_datetime() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let hh = rem / 3600;
    let mm = (rem % 3600) / 60;
    let ss = rem % 60;
    // Howard Hinnant civil_from_days algorithm (UTC).
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let yr = if m <= 2 { y + 1 } else { y };
    format!("{yr:04}-{m:02}-{d:02} {hh:02}:{mm:02}:{ss:02} UTC")
}

fn sort_results_by_original_index(results: &[Value]) -> Vec<Value> {
    let mut indexed: Vec<(usize, Value)> = results.iter().cloned().enumerate().collect();
    indexed.sort_by_key(|(pos, item)| {
        if let Some(orig) = item.get("indice_original").and_then(|v| v.as_i64()) {
            (0u8, orig, *pos)
        } else {
            (1u8, *pos as i64, *pos)
        }
    });
    indexed.into_iter().map(|(_, v)| v).collect()
}

// ─── Page Builders ───────────────────────────────────────────────────────────

fn fmt_track_format_compact(meta: Option<&Value>) -> String {
    let Some(m) = meta.filter(|v| v.is_object()) else {
        return "-".to_string();
    };
    let bits = m
        .get("bits_per_sample")
        .and_then(|v| v.as_i64())
        .map(|b| format!("{b}-bit"))
        .unwrap_or_else(|| "?".into());
    let sr = m
        .get("sample_rate")
        .and_then(|v| v.as_f64())
        .map(|hz| {
            let khz = hz / 1000.0;
            if (khz - khz.round()).abs() < 0.05 {
                format!("{:.0} kHz", khz)
            } else {
                format!("{khz:.1} kHz")
            }
        })
        .unwrap_or_else(|| "?".into());
    format!("{bits} / {sr}")
}

fn batch_format_profile(results: &[Value]) -> (bool, bool) {
    if results.is_empty() {
        return (true, false);
    }
    let mut all_flac = true;
    let mut all_wavpack = true;
    for r in results {
        let fmt = r
            .get("meta")
            .and_then(|m| m.get("format"))
            .and_then(|v| v.as_str())
            .unwrap_or("FLAC");
        if !fmt.eq_ignore_ascii_case("FLAC") {
            all_flac = false;
        }
        if !fmt.eq_ignore_ascii_case("WavPack") {
            all_wavpack = false;
        }
    }
    (all_flac, all_wavpack)
}

fn modal_album_format_line(results: &[Value]) -> String {
    let (all_flac, _) = batch_format_profile(results);
    let mut freq: HashMap<String, usize> = HashMap::new();
    for r in results {
        let Some(m) = r.get("meta").filter(|v| v.is_object()) else {
            continue;
        };
        let ch_lbl = match m.get("canales").and_then(|v| v.as_i64()) {
            Some(1) => "Mono PCM",
            Some(2) => "Stereo PCM",
            Some(c) if c > 2 => "Multichannel PCM",
            _ => "PCM",
        };
        let key = format!("{} {ch_lbl}", fmt_track_format_compact(Some(m)));
        *freq.entry(key).or_insert(0) += 1;
    }
    if let Some((best, _)) = freq.into_iter().max_by_key(|(_, n)| *n) {
        if all_flac {
            format!("{best}  ·  FLAC Authenticity Verification")
        } else {
            format!("{best}  ·  Lossless Audio Authenticity Verification")
        }
    } else if all_flac {
        "FLAC Authenticity & Lossless Verification".to_string()
    } else {
        "Lossless Audio Authenticity Verification".to_string()
    }
}

fn build_cover_page(
    target_label: &str,
    is_single_track: bool,
    results: &[Value],
) -> PageBuilder {
    let mut page = PageBuilder::new();
    let date_utc = format_utc_datetime();
    let right_x = PAGE_W - MARGIN_R;
    let footer_limit = PAGE_H - MARGIN_B - 24.0;

    let mut y = MARGIN_T;

    // 1. Quiet Editorial Header: Falcon 360° + Geometric Vector FLAC VERIFIER lockup | Document Stamp.
    let mark_size = 38.0;
    page.draw_falcon_mark(MARGIN_L, y, mark_size);
    let wx = MARGIN_L + mark_size + 11.0;
    page.draw_flac_wordmark(wx, y + 1.5, 15.0, INK);
    page.text_tracked(wx + 0.5, y + 19.5, Font::Bold, 6.6, 3.65, INK, "VERIFIER");
    page.text_tracked(
        wx + 0.5,
        y + 29.5,
        Font::Regular,
        5.5,
        1.4,
        INK_MUTED_2,
        "ANALYZE. VERIFY. TRUST.",
    );

    page.text_right(
        right_x,
        y + 5.0,
        Font::Bold,
        10.5,
        INK,
        "Forensic Audio Verification Report",
    );
    page.text_right_tracked(
        right_x,
        y + 20.5,
        Font::Regular,
        7.0,
        0.55,
        INK_MUTED_3,
        &format!("ENGINE {ENGINE_VERSION}  ·  PURE RUST"),
    );

    y += mark_size + 14.0;
    page.line(MARGIN_L, y, right_x, y, 0.75, RULE_STRONG);
    y += 22.0;

    // 2. Cover Title Block (generous whitespace, single surgical orange dot beside kicker).
    let dossier_kicker = if is_single_track {
        "TRACK AUDIT DOSSIER"
    } else {
        "ALBUM AUDIT DOSSIER"
    };
    page.fill_circle(MARGIN_L + 3.0, y + 3.4, 2.8, ACCENT);
    page.text_tracked(MARGIN_L + 10.5, y, Font::Regular, 7.2, 0.85, INK_MUTED_3, dossier_kicker);
    y += 14.0;

    let title_size = if target_label.chars().count() > 48 { 14.0 } else { 22.0 };
    let title_lead = if title_size < 18.0 { 17.5 } else { 26.0 };
    let max_title_lines = if title_size < 18.0 { 4 } else { 3 };
    let mut title_lines = wrap_text(target_label, Font::Bold, title_size, CONTENT_W);
    if title_lines.len() > max_title_lines {
        title_lines.truncate(max_title_lines);
        if let Some(last) = title_lines.last_mut() {
            *last = truncate_to_width(&format!("{last}..."), Font::Bold, title_size, CONTENT_W);
        }
    }
    for line in &title_lines {
        page.text(MARGIN_L, y, Font::Bold, title_size, INK, line);
        y += title_lead;
    }
    y += 2.0;
    let format_sub = modal_album_format_line(results);
    page.text(MARGIN_L, y, Font::Regular, 10.5, INK_MUTED_1, &format_sub);
    y += 24.0;
    page.line(MARGIN_L, y, right_x, y, 0.5, RULE_SOFT);
    y += 16.0;

    // 3. 4-Column Open Metadata Ledger (pure white, crisp black rule below).
    let total = results.len();
    let (all_flac, all_wavpack) = batch_format_profile(results);
    let target_key = if is_single_track {
        "Track analyzed:"
    } else {
        "Album analyzed:"
    };
    let track_kind = if all_flac { "FLAC" } else { "Audio" };
    let meta_cols = [
        ("ANALYSIS DATE", date_utc.as_str()),
        ("ENGINE BUILD", &format!("{ENGINE_VERSION} (Pure Rust)")),
        (
            "FILES ANALYZED",
            &format!("{total} {track_kind} {}", if total == 1 { "Track" } else { "Tracks" }),
        ),
        ("EXECUTION MODE", "Offline Local Audit"),
    ];
    let col_step = CONTENT_W / 4.0;
    for (i, (k, v)) in meta_cols.iter().enumerate() {
        let cx = MARGIN_L + (i as f64) * col_step;
        page.text_tracked(cx, y, Font::Regular, 6.8, 0.45, INK_MUTED_3, k);
        let val_disp = truncate_to_width(v, Font::Bold, 8.8, col_step - 10.0);
        page.text(cx, y + 12.5, Font::Bold, 8.8, INK, &val_disp);
    }
    y += 34.0;
    page.line(MARGIN_L, y, right_x, y, 0.75, RULE_STRONG);
    y += 20.0;

    // 4. Two-Column Executive Summary (Left: Quiet Verdict Ledger | Right: Editorial Conclusion).
    let mut counts: HashMap<&'static str, usize> = HashMap::new();
    let mut errors = 0usize;
    let mut md5_matches = 0usize;
    let mut md5_mismatches = 0usize;
    for r in results {
        if has_error_message(r) || r.get("veredicto").is_none() {
            errors += 1;
        } else {
            let tone = verdict_tone(r);
            *counts.entry(tone.label).or_insert(0) += 1;
        }
        match r.get("md5").and_then(|m| m.get("estado")).and_then(|v| v.as_str()) {
            Some("match") => md5_matches += 1,
            Some("mismatch") => md5_mismatches += 1,
            _ => {}
        }
    }
    let ok_n = counts.get(TONE_OK.label).copied().unwrap_or(0);
    let prob_n = counts.get(TONE_PROB.label).copied().unwrap_or(0);
    let pass_n = ok_n + prob_n;
    let warn_n = counts.get(TONE_WARN.label).copied().unwrap_or(0);
    let bad_n = counts.get(TONE_BAD.label).copied().unwrap_or(0);
    let unk_n = counts.get(TONE_UNK.label).copied().unwrap_or(0);

    let left_w = CONTENT_W * 0.42;
    let gutter = 24.0;
    let right_col_x = MARGIN_L + left_w + gutter;
    let right_col_w = CONTENT_W - left_w - gutter;

    page.text_tracked(MARGIN_L, y, Font::Regular, 7.0, 0.7, INK_MUTED_3, "EXECUTIVE SUMMARY VERDICTS");
    page.text_tracked(right_col_x, y, Font::Regular, 7.0, 0.7, INK_MUTED_3, "AUDIT CONCLUSION");
    y += 16.0;

    let mut ly = y;
    let ordered_tones = [TONE_OK, TONE_PROB, TONE_WARN, TONE_BAD, TONE_UNK];
    let mut rows_drawn = 0usize;
    let mut active_buckets: Vec<(VerdictTone, usize)> = Vec::new();
    for tone in ordered_tones {
        let c = counts.get(tone.label).copied().unwrap_or(0);
        if c > 0 {
            active_buckets.push((tone, c));
        }
    }
    if errors > 0 {
        active_buckets.push((TONE_ERR, errors));
    }

    for (idx, (tone, count)) in active_buckets.iter().enumerate() {
        page.draw_pill(MARGIN_L, ly, tone.label, *tone);
        let denom = format!("/ {total:02} {}", if total == 1 { "file" } else { "files" });
        let denom_w = approx_text_width(&denom, Font::Regular, 7.8);
        page.text_right(MARGIN_L + left_w, ly + 4.0, Font::Regular, 7.8, INK_MUTED_3, &denom);
        page.text_right(
            MARGIN_L + left_w - denom_w - 4.0,
            ly + 3.4,
            Font::Bold,
            9.2,
            INK,
            &format!("{count:02}"),
        );
        ly += 21.0;
        if idx + 1 < active_buckets.len() {
            page.line(MARGIN_L, ly - 3.5, MARGIN_L + left_w, ly - 3.5, 0.45, RULE_SOFT);
        }
        rows_drawn += 1;
    }
    if rows_drawn == 0 {
        page.text(MARGIN_L, ly + 2.0, Font::Regular, 8.8, INK_MUTED_1, "No evaluated verdicts.");
        ly += 20.0;
    }

    // Right column: Calm editorial Audit Conclusion prose
    let mut ry = y;
    let lead_para = if errors == 0 && bad_n == 0 && warn_n == 0 && pass_n == total && total > 0 {
        if total == 1 {
            "The submitted track passes bit-exact stream integrity and spectral origin checks with zero lossy codec artifacts detected.".to_string()
        } else {
            format!("All {total} submitted tracks pass bit-exact stream integrity and spectral origin checks with zero lossy codec artifacts detected.")
        }
    } else if unk_n == total && total > 0 {
        "Submitted audio does not contain sufficient active signal to issue a definitive lossless or lossy provenance verdict.".to_string()
    } else {
        format!(
            "{pass_n} of {total} submitted {} pass lossless provenance verification. {warn_n} flagged suspicious and {} flagged as probable upscale or decode error.",
            if total == 1 { "track" } else { "tracks" },
            bad_n + errors,
        )
    };
    for line in wrap_text(&lead_para, Font::Regular, 9.6, right_col_w) {
        page.text(right_col_x, ry, Font::Regular, 9.6, INK, &line);
        ry += 14.2;
    }
    ry += 6.0;
    let md5_label = if all_flac {
        "STREAMINFO MD5"
    } else if all_wavpack {
        "WAVPACK MD5"
    } else {
        "Container MD5"
    };
    let detail_para = if md5_mismatches > 0 {
        format!(
            "{md5_label} verification detected {md5_mismatches} stream corruption mismatch(es). Re-acquisition from verified archival source media is strongly recommended."
        )
    } else if md5_matches == total && total > 0 {
        format!(
            "All embedded {md5_label} signatures match decoded PCM streams with zero frame corruption. Detailed per-track telemetry and Magma spectrograms follow."
        )
    } else if all_flac {
        "Each track was audited deterministically across STREAMINFO MD5 integrity, codec transform lattices, ultrasonic morphology, and bit-depth LSB utilization.".to_string()
    } else {
        "Each track was audited deterministically across container MD5 integrity (where supported), codec transform lattices, ultrasonic morphology, and bit-depth LSB utilization.".to_string()
    };
    for line in wrap_text(&detail_para, Font::Regular, 8.6, right_col_w) {
        page.text(right_col_x, ry, Font::Regular, 8.6, INK_MUTED_1, &line);
        ry += 12.8;
    }

    y = ly.max(ry) + 16.0;
    page.line(MARGIN_L, y, right_x, y, 0.5, RULE_SOFT);
    y += 18.0;

    // 5. Three-Column Methodology Note (Column 1 carries the single surgical Signal Orange accent rule).
    page.text_tracked(MARGIN_L, y, Font::Regular, 7.0, 0.7, INK_MUTED_3, "METHODOLOGY NOTE");
    y += 14.0;

    let m_gap = 18.0;
    let m_w = (CONTENT_W - m_gap * 2.0) / 3.0;
    let (md5_col_title, md5_col_desc) = if all_flac {
        (
            "STREAMINFO MD5",
            "Full RFC 9639 PCM decoding verifies every uncompressed audio stream against its embedded 128-bit STREAMINFO MD5 digest and 24/32-bit algebraic LSB audits.",
        )
    } else if all_wavpack {
        (
            "WAVPACK MD5",
            "Full lossless WavPack PCM decoding verifies every uncompressed audio stream against its embedded 128-bit WavPack MD5 digest (when recorded) and 24/32-bit algebraic LSB audits.",
        )
    } else {
        (
            "CONTAINER INTEGRITY (MD5)",
            "Full lossless PCM decoding verifies every uncompressed audio stream against embedded 128-bit container MD5 digests (where supported by FLAC/WavPack) and 24/32-bit algebraic LSB audits.",
        )
    };
    let method_cols = [
        (true, md5_col_title, md5_col_desc),
        (
            false,
            "Codec Lattice Inversion",
            "Deterministic checks invert lapped-transform codec lattices (MDCT, PQMF, CELT, WMA, HE-AAC SBR), AI/neural vocoders, and Hi-Res/DSD morphology. A track with a confirmed blocking defect never receives the top verdict.",
        ),
        (
            false,
            "Offline AccurateRip CRCs",
            "Offline AccurateRip CRCs are reported separately for CDDA tracks and do not affect the verdict. All analysis executes locally with zero network transmission.",
        ),
    ];
    let mut m_bottom = y;
    for (i, (is_orange, title, desc)) in method_cols.iter().enumerate() {
        let mx = MARGIN_L + (i as f64) * (m_w + m_gap);
        if *is_orange {
            page.line(mx, y, mx + m_w, y, 1.6, ACCENT);
        } else {
            page.line(mx, y, mx + m_w, y, 0.75, RULE_MID);
        }
        page.text(mx, y + 9.0, Font::Bold, 9.0, INK, title);
        let mut cy = y + 23.0;
        for line in wrap_text(desc, Font::Regular, 7.8, m_w) {
            if cy + 10.8 > footer_limit {
                break;
            }
            page.text(mx, cy, Font::Regular, 7.8, INK_MUTED_1, &line);
            cy += 10.8;
        }
        if cy > m_bottom {
            m_bottom = cy;
        }
    }

    y = m_bottom + 8.0;
    let axes_note = if all_flac {
        "Two verification axes: Stream Integrity (MD5) proves uncorrupted FLAC storage rather than lossless provenance; Origin Analysis checks spectral/codec evidence (no detected artifacts does not rule out every transparent lossy master). Dynamic Range reports a windowed mono peak-to-RMS crest factor (loudest 20% of 3 s blocks; informational, differs from TT-DR / EBU R128 LRA)."
    } else {
        "Two verification axes: Stream Integrity (MD5, where supported) proves uncorrupted container storage rather than lossless provenance; Origin Analysis checks spectral/codec evidence (no detected artifacts does not rule out every transparent lossy master). Dynamic Range reports a windowed mono peak-to-RMS crest factor (loudest 20% of 3 s blocks; informational, differs from TT-DR / EBU R128 LRA)."
    };
    for line in wrap_text(axes_note, Font::Regular, 7.6, CONTENT_W) {
        if y + 10.4 > footer_limit {
            break;
        }
        page.text(MARGIN_L, y, Font::Regular, 7.6, INK_MUTED_2, &line);
        y += 10.4;
    }
    y += 8.0;

    // 6. Plain-Language Verdict Guide on Cover (zero track-count confusion for any album size).
    let min_guide_h = 96.0;
    if y + min_guide_h <= footer_limit {
        page.line(MARGIN_L, y, right_x, y, 0.5, RULE_SOFT);
        y += 16.0;
        page.text_tracked(MARGIN_L, y, Font::Regular, 7.0, 0.7, INK_MUTED_3, "VERDICT GUIDE");
        y += 14.0;

        let c_meaning = MARGIN_L + 124.0;
        page.text_tracked(MARGIN_L, y, Font::Regular, 6.6, 0.5, INK_MUTED_3, "VERDICT");
        page.text_tracked(c_meaning, y, Font::Regular, 6.6, 0.5, INK_MUTED_3, "WHAT IT MEANS");
        y += 12.0;
        page.line(MARGIN_L, y, right_x, y, 0.75, RULE_STRONG);
        y += 5.0;

        let guide_rows = [
            (
                TONE_OK,
                "Confirmed authentic lossless audio with intact spectrum and no lossy transcode markers.",
            ),
            (
                TONE_PROB,
                "Consistent with a lossless master; minor acoustic or mastering traits noted without lossy proof.",
            ),
            (
                TONE_WARN,
                "Anomalies detected (such as an unexplained frequency cut-off or codec traces) needing review.",
            ),
            (
                TONE_BAD,
                "Strong evidence of a lossy transcode (MP3, AAC, Opus), padded bit depth, or upsampling.",
            ),
        ];
        let row_h = 22.0;
        for (tone, desc) in &guide_rows {
            if y + row_h > footer_limit - 14.0 {
                break;
            }
            page.draw_pill(MARGIN_L, y + 2.0, tone.label, *tone);
            page.text(
                c_meaning,
                y + 5.2,
                Font::Regular,
                8.0,
                INK_MUTED_1,
                &truncate_to_width(desc, Font::Regular, 8.0, right_x - c_meaning),
            );
            y += row_h;
            page.line(MARGIN_L, y - 1.5, right_x, y - 1.5, 0.45, RULE_SOFT);
        }

        let nav_hint = if total > 1 {
            format!(
                "Per-track spectrograms start on Page 02 · Complete {total}-track summary on the final page."
            )
        } else {
            "Detailed spectrogram and forensic telemetry follow on Page 02.".to_string()
        };
        if y + 12.0 <= footer_limit {
            page.text(MARGIN_L, y + 6.0, Font::Regular, 7.4, INK_MUTED_3, &nav_hint);
            let target_caption = truncate_to_width(
                &format!("{target_key} {target_label}"),
                Font::Regular,
                7.4,
                CONTENT_W * 0.36,
            );
            page.text_right(right_x, y + 6.0, Font::Regular, 7.4, INK_MUTED_3, &target_caption);
        } else {
            let target_caption = truncate_to_width(
                &format!("{target_key} {target_label}"),
                Font::Regular,
                7.4,
                CONTENT_W,
            );
            page.text(MARGIN_L, footer_limit - 10.0, Font::Regular, 7.4, INK_MUTED_3, &target_caption);
        }
    } else {
        let target_caption = truncate_to_width(
            &format!("{target_key} {target_label}"),
            Font::Regular,
            7.4,
            CONTENT_W,
        );
        page.text(MARGIN_L, y + 4.0, Font::Regular, 7.4, INK_MUTED_3, &target_caption);
    }

    page
}

/// Strip supported audio extensions (`.flac`, `.wav`, `.aif`, `.aiff`, `.m4a`, `.wv`) and
/// common leading disc/track numbering prefixes
/// (`01-01 `, `1-02 - `, `01. `, `01 - `, `01_`, zero-padded `01 `) for clean
/// display titles while preserving numeric song titles (`1989`, `7 Rings`, `24K Magic`, `2-Step`).
fn clean_track_display_title(filename: &str) -> &str {
    let stem = strip_supported_audio_extension(filename);
    let trimmed = stem.trim_start();
    let d1_len = trimmed.bytes().take_while(|b| b.is_ascii_digit()).count();

    // 1. Disc-track prefix: `01-01 Song`, `1-02 - Song`, `02.07. Song`, `01-03_Song`.
    if (1..=2).contains(&d1_len) {
        let after_d1 = trimmed[d1_len..].trim_start();
        if let Some(sep1) = after_d1.chars().next().filter(|c| matches!(c, '-' | '.')) {
            let after_sep1 = after_d1[sep1.len_utf8()..].trim_start();
            let d2_len = after_sep1.bytes().take_while(|b| b.is_ascii_digit()).count();
            if (1..=3).contains(&d2_len) {
                let after_d2 = &after_sep1[d2_len..];
                if let Some(next_ch) = after_d2.chars().next() {
                    if next_ch.is_whitespace() || matches!(next_ch, '-' | '.' | '_' | ')' | '–' | '—') {
                        let cleaned = after_d2.trim_start_matches(|c: char| {
                            c.is_whitespace() || matches!(c, '-' | '.' | '_' | ')' | '–' | '—')
                        });
                        if !cleaned.is_empty() && !cleaned.bytes().all(|b| b.is_ascii_digit()) {
                            return cleaned;
                        }
                    }
                }
            }
        }
    }

    // 2. Track number with explicit separator: `01 - Song`, `01. Song`, `01_Song`, `1) Song`.
    if (1..=3).contains(&d1_len) {
        let raw_after_d1 = &trimmed[d1_len..];
        let had_ws_before = raw_after_d1.starts_with(char::is_whitespace);
        let after_d1 = raw_after_d1.trim_start();
        if let Some(sep) = after_d1
            .chars()
            .next()
            .filter(|c| matches!(c, '-' | '.' | '_' | ')' | '–' | '—'))
        {
            let rest_after_sep = &after_d1[sep.len_utf8()..];
            let had_ws_after = rest_after_sep.starts_with(char::is_whitespace);
            let is_hyphen_compound =
                sep == '-' && d1_len == 1 && !had_ws_before && !had_ws_after;
            if !is_hyphen_compound {
                let cleaned = rest_after_sep.trim_start_matches(|c: char| {
                    c.is_whitespace() || matches!(c, '-' | '.' | '_' | '–' | '—')
                });
                if !cleaned.is_empty() && !cleaned.bytes().all(|b| b.is_ascii_digit()) {
                    return cleaned;
                }
            }
        }
        // 3. Zero-padded track number + space: `01 Song` (preserves `7 Rings`, `21 Guns`, `1989`).
        if d1_len == 2 && trimmed.starts_with('0') {
            if let Some(rest) = trimmed[2..].strip_prefix(' ') {
                let cleaned = rest.trim_start();
                if !cleaned.is_empty() && !cleaned.bytes().all(|b| b.is_ascii_digit()) {
                    return cleaned;
                }
            }
        }
    }

    stem
}

fn build_track_pages(
    index: usize,
    total_tracks: usize,
    res: &Value,
    spec_image: Option<(usize, usize, usize)>, // (obj_id, px_w, px_h)
) -> Vec<PageBuilder> {
    let mut pages: Vec<PageBuilder> = Vec::new();
    let mut page = PageBuilder::new();
    let footer_limit = PAGE_H - MARGIN_B - 24.0;
    let right_x = PAGE_W - MARGIN_R;
    let date_utc = format_utc_datetime();

    let filename = res
        .get("archivo")
        .and_then(|v| v.as_str())
        .unwrap_or("?");
    let track_title = clean_track_display_title(filename);
    let cont_heading = truncate_to_width(
        &format!("TRACK {index:02} OF {total_tracks:02}  ·  {track_title} (continued)"),
        Font::Bold,
        9.5,
        CONTENT_W,
    );

    // 1. Minimal Running Header matching Juice Sheet 02.
    let mut y = page.draw_running_header(
        &format!("FLAC VERIFIER  ·  TRACK {index:02} - FORENSIC TELEMETRY"),
        &format!("ENGINE {ENGINE_VERSION}  ·  {date_utc}"),
    );

    // 2. Quiet Editorial Track Header (Left: kicker + title + filename | Right: VERDICT + muted pastel pill + score).
    let tone = verdict_tone(res);
    let meta = res.get("meta");
    let esp = res.get("esp");
    let bdi = res.get("bdi");
    let md5 = res.get("md5");
    let clip = res.get("clip");
    let md5_state = md5.and_then(|m| m.get("estado")).and_then(|v| v.as_str());

    page.text_tracked(
        MARGIN_L,
        y,
        Font::Regular,
        7.2,
        0.75,
        INK_MUTED_3,
        &format!("TRACK {index:02} OF {total_tracks:02}"),
    );
    page.text_right_tracked(
        right_x,
        y,
        Font::Regular,
        7.0,
        0.7,
        INK_MUTED_3,
        "ORIGIN ANALYSIS - VERDICT",
    );
    y += 13.0;

    let title_disp = truncate_to_width(track_title, Font::Bold, 16.5, CONTENT_W - 145.0);
    page.text(MARGIN_L, y, Font::Bold, 16.5, INK, &title_disp);
    page.draw_pill_right(right_x, y + 1.5, tone.label, tone);
    y += 22.0;

    let track_sub = if let Some(m) = meta.filter(|v| v.is_object()) {
        let ch_lbl = match m.get("canales").and_then(|v| v.as_i64()) {
            Some(1) => "Mono",
            Some(2) => "Stereo",
            Some(n) if n > 2 => "Multi-channel",
            _ => "PCM",
        };
        let container = m
            .get("format")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("FLAC");
        let float_suffix = if m.get("is_float_pcm").and_then(|v| v.as_bool()).unwrap_or(false) {
            " float"
        } else {
            ""
        };
        format!(
            "{}{} {ch_lbl}  ·  {container}",
            fmt_track_format_compact(Some(m)),
            float_suffix
        )
    } else {
        "Audio Stream".to_string()
    };
    let sub_disp = truncate_to_width(&track_sub, Font::Regular, 8.2, CONTENT_W - 135.0);
    page.text(MARGIN_L, y, Font::Regular, 8.2, INK_MUTED_2, &sub_disp);
    if !has_error_message(res) && !is_indeterminate_verdict(res) {
        let score_lbl = format!("FORENSIC SCORE {}", fmt_pct(res.get("score")));
        page.text_right_tracked(right_x, y + 0.5, Font::Regular, 7.0, 0.5, INK_MUTED_2, &score_lbl);
    } else if is_indeterminate_verdict(res) {
        page.text_right_tracked(right_x, y + 0.5, Font::Regular, 7.0, 0.5, INK_MUTED_2, "SCORE -");
    }
    y += 16.0;
    page.line(MARGIN_L, y, right_x, y, 0.5, RULE_SOFT);
    y += 14.0;

    if let Some(err_str) = res.get("error").and_then(|v| v.as_str()).filter(|s| !s.trim().is_empty()) {
        let mut err_lines = wrap_text(&format!("Could not analyze: {err_str}"), Font::Regular, 8.8, CONTENT_W);
        if err_lines.len() > 5 {
            err_lines.truncate(5);
            if let Some(last) = err_lines.last_mut() {
                *last = truncate_to_width(&format!("{last}..."), Font::Regular, 8.8, CONTENT_W);
            }
        }
        for line in err_lines {
            page.text(MARGIN_L, y, Font::Regular, 8.8, TONE_ERR.text, &line);
            y += 11.8;
        }
        y += 8.0;
    }

    // 3. Quiet Framed Magma Spectrogram positioned near top (matching Juice Sheet 02 hierarchy).
    if let Some((img_obj_id, px_w, px_h)) = spec_image {
        let nyq_str = fmt_num(esp.and_then(|e| e.get("nyquist")), " HZ", 0);
        page.text_tracked(
            MARGIN_L,
            y,
            Font::Regular,
            7.0,
            0.6,
            INK_MUTED_3,
            "MAGMA STFT SPECTROGRAM",
        );
        page.text_right_tracked(
            right_x,
            y,
            Font::Regular,
            7.0,
            0.55,
            INK_MUTED_3,
            &format!("NYQUIST {nyq_str}"),
        );
        y += 12.0;

        let max_w = CONTENT_W - 2.0;
        let max_h = 96.0 * MM;
        let aspect = (px_w as f64) / (px_h.max(1) as f64);
        let mut draw_w = max_w;
        let mut draw_h = draw_w / aspect;
        if draw_h > max_h {
            draw_h = max_h;
            draw_w = draw_h * aspect;
        }
        let img_x = MARGIN_L + (CONTENT_W - draw_w) * 0.5;
        page.stroke_rect(img_x - 0.5, y - 0.5, draw_w + 1.0, draw_h + 1.0, 0.5, RULE_SOFT);
        page.draw_image("ImSpec", img_obj_id, img_x, y, draw_w, draw_h);
        y += draw_h + 16.0;
    }

    // 4. Open Two-Column Forensic Telemetry Parameters (zero shaded boxes, pure Swiss hairlines).
    page.text_tracked(
        MARGIN_L,
        y,
        Font::Regular,
        7.0,
        0.7,
        INK_MUTED_3,
        "FORENSIC TELEMETRY PARAMETERS",
    );
    y += 12.0;
    page.line(MARGIN_L, y, right_x, y, 0.75, RULE_STRONG);
    y += 2.0;

    let mut pairs: Vec<(&'static str, String)> = Vec::with_capacity(14);
    let fmt_str = if let Some(m) = meta.filter(|v| v.is_object()) {
        format!(
            "{} · {} bits · {} ch",
            fmt_num(m.get("sample_rate"), " Hz", 0),
            m.get("bits_per_sample").and_then(|v| v.as_i64()).map(|b| b.to_string()).unwrap_or_else(|| "?".into()),
            m.get("canales").and_then(|v| v.as_i64()).map(|c| c.to_string()).unwrap_or_else(|| "?".into()),
        )
    } else {
        "-".to_string()
    };
    pairs.push(("FORMAT", fmt_str));
    pairs.push(("DURATION", fmt_num(meta.and_then(|m| m.get("duracion")), " s", 1)));

    let size_str = res
        .get("ruta")
        .and_then(|v| v.as_str())
        .and_then(|p| fs::metadata(normalize_path_fs(Path::new(p))).ok())
        .map(|m| format!("{:.1} MB", (m.len() as f64) / (1024.0 * 1024.0)))
        .unwrap_or_else(|| "-".to_string());
    pairs.push(("SIZE", size_str));

    let md5_str = match md5_state {
        Some("match") => "Verified (MD5 match)".to_string(),
        Some("mismatch") => "Corrupt (MD5 mismatch)".to_string(),
        Some("absent") => "Not embedded (no MD5)".to_string(),
        Some("unverifiable") => "Not verifiable at bit depth".to_string(),
        Some("not_supported") => {
            let fmt = meta
                .and_then(|m| m.get("format"))
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .unwrap_or("PCM");
            format!("Not supported by container ({fmt})")
        }
        _ => "-".to_string(),
    };
    pairs.push(("STREAM INTEGRITY (MD5)", md5_str));

    let verdict_raw = res.get("veredicto").and_then(|v| v.as_str()).unwrap_or("");
    let origin_evidence_str = if has_error_message(res) {
        "Inconclusive"
    } else {
        match verdict_raw {
            "GENUINE LOSSLESS" | "PROBABLY LOSSLESS" => "No lossy evidence detected",
            "PROBABLE UPSCALE" => "Lossy or upscale evidence detected",
            "SUSPICIOUS" => "Review recommended",
            _ => "Inconclusive",
        }
    };
    pairs.push(("ORIGIN EVIDENCE", origin_evidence_str.to_string()));

    let clip_str = if let Some(c) = clip.filter(|v| v.is_object()) {
        if c.get("hay_clipping").and_then(|v| v.as_bool()).unwrap_or(false) {
            let runs = c.get("runs_clip").and_then(|v| v.as_i64()).unwrap_or(0);
            format!("{runs} clipping run(s) at 0 dBFS")
        } else {
            "no clipping".to_string()
        }
    } else {
        "-".to_string()
    };
    pairs.push(("CLIPPING", clip_str));
    pairs.push(("DYNAMIC RANGE", fmt_num(res.get("dr"), " dB (peak/RMS)", 1)));

    let lsb_str = if bdi.filter(|v| v.is_object()).is_none() {
        "not evaluated".to_string()
    } else if bdi.and_then(|b| b.get("aplica")).and_then(|v| v.as_bool()).unwrap_or(false) {
        let raw_lsbs = bdi.and_then(|b| b.get("lsbs")).and_then(|v| v.as_str());
        if raw_lsbs == Some("indeterminate") {
            "indeterminate (insufficient signal)".to_string()
        } else {
            let lsbs = match raw_lsbs {
                Some("active") => "active",
                Some("partial") => "partially inactive",
                Some("empty") => "empty (bit-depth upscale)",
                _ => "-",
            };
            let eff = bdi
                .and_then(|b| b.get("resolucion_efectiva_bits"))
                .and_then(|v| v.as_i64())
                .map(|n| n.to_string())
                .unwrap_or_else(|| "?".into());
            let tot = meta
                .and_then(|m| m.get("bits_per_sample"))
                .and_then(|v| v.as_i64())
                .map(|n| n.to_string())
                .unwrap_or_else(|| "?".into());
            format!("{lsbs} · {eff}/{tot} effective bits")
        }
    } else if meta
        .and_then(|m| m.get("is_float_pcm"))
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
    {
        "not applicable (32-bit float PCM)".to_string()
    } else {
        "not applicable (<= 16 bits)".to_string()
    };
    pairs.push(("LSB UTILIZATION", lsb_str));

    if esp.filter(|v| v.is_object()).is_none() {
        pairs.push(("SPECTRUM", "not evaluated".to_string()));
    } else if let Some(err) = esp
        .and_then(|e| e.get("error"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
    {
        pairs.push(("SPECTRUM", format!("not analyzed ({err})")));
    } else {
        pairs.push((
            "SPECTRAL CEILING",
            format!(
                "{} ({} Nyq)",
                fmt_num(esp.and_then(|e| e.get("techo_hz")), " Hz", 0),
                fmt_pct(esp.and_then(|e| e.get("techo_rel_nyquist")))
            ),
        ));
        let cut_str = if esp.and_then(|e| e.get("corte_detectado")).and_then(|v| v.as_bool()).unwrap_or(false) {
            format!(
                "{} · {}",
                fmt_num(esp.and_then(|e| e.get("frecuencia_corte")), " Hz", 0),
                cutoff_class_label(meta, esp)
            )
        } else {
            "no cut-off detected".to_string()
        };
        pairs.push(("SPECTRAL CUT-OFF", cut_str));
        let ratio_str = if esp.and_then(|e| e.get("ratio_aplica")).and_then(|v| v.as_bool()).unwrap_or(false) {
            fmt_num(esp.and_then(|e| e.get("ratio")), "", 5)
        } else {
            "not applicable".to_string()
        };
        pairs.push(("HIGH / MID RATIO", ratio_str));
        pairs.push(("HIGH-BAND VAR.", fmt_num(esp.and_then(|e| e.get("var_alta_db")), " dB²", 1)));
        pairs.push(("L-R SEPARATION", fmt_num(esp.and_then(|e| e.get("separacion_stereo")), "", 4)));
        pairs.push(("NYQUIST", fmt_num(esp.and_then(|e| e.get("nyquist")), " Hz", 0)));
    }
    if let Some(vendor) = meta
        .and_then(|m| m.get("vendor"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        pairs.push(("ENCODER", vendor.to_string()));
    }

    let col_gap = 22.0;
    let col_w = (CONTENT_W - col_gap) * 0.5;
    let row_h = 19.0;
    for chunk in pairs.chunks(2) {
        let left_x = MARGIN_L;
        let right_col_x = MARGIN_L + col_w + col_gap;

        let draw_cell = |page: &mut PageBuilder, cx: f64, k: &str, v: &str, y_row: f64| {
            page.text_tracked(cx, y_row + 5.5, Font::Regular, 6.8, 0.4, INK_MUTED_3, k);
            let k_w = approx_text_width(k, Font::Regular, 6.8)
                + (k.chars().count().saturating_sub(1) as f64) * 0.4;
            let max_vw = (col_w - k_w - 10.0).max(40.0);
            let v_col = if k == "STREAM INTEGRITY (MD5)" && md5_state == Some("match") {
                TONE_OK.text
            } else if k == "STREAM INTEGRITY (MD5)" && md5_state == Some("mismatch") {
                TONE_WARN.text
            } else {
                INK
            };
            let v_font = if v_col == INK { Font::Regular } else { Font::Bold };
            let v_disp = truncate_to_width(v, v_font, 8.0, max_vw);
            page.text_right(cx + col_w, y_row + 5.0, v_font, 8.0, v_col, &v_disp);
            page.line(cx, y_row + row_h, cx + col_w, y_row + row_h, 0.45, RULE_SOFT);
        };

        draw_cell(&mut page, left_x, chunk[0].0, &chunk[0].1, y);
        if chunk.len() > 1 {
            draw_cell(&mut page, right_col_x, chunk[1].0, &chunk[1].1, y);
        }
        y += row_h;
    }
    y += 14.0;

    // 5. Technical Notes / Detected Issues Block with the ONE surgical Signal Orange top rule.
    let problems: Vec<String> = res
        .get("problemas")
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    let mut notes: Vec<String> = res
        .get("notes")
        .and_then(|v| v.as_array())
        .filter(|a| !a.is_empty())
        .or_else(|| res.get("evidencias_forenses").and_then(|v| v.as_array()))
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    if !has_error_message(res)
        && md5_state == Some("match")
        && matches!(verdict_raw, "PROBABLE UPSCALE" | "SUSPICIOUS")
    {
        let axis_note = "Stream Integrity (MD5) verified uncorrupted container storage, while Origin Analysis detected lossy or upscaled evidence.".to_string();
        if !notes.contains(&axis_note) {
            notes.push(axis_note);
        }
    }

    let start_continuation = |pages: &mut Vec<PageBuilder>, page: &mut PageBuilder, y: &mut f64| {
        let finished = std::mem::replace(page, PageBuilder::new());
        pages.push(finished);
        *y = page.draw_running_header(
            &format!("FLAC VERIFIER  ·  TRACK {index:02} - CONTINUED"),
            &format!("ENGINE {ENGINE_VERSION}  ·  {date_utc}"),
        );
        page.text(MARGIN_L, *y, Font::Bold, 9.5, INK_MUTED_1, &cont_heading);
        *y += 16.0;
    };

    let notes_label_w = 108.0;
    let notes_body_x = MARGIN_L + notes_label_w + 16.0;
    let notes_body_w = CONTENT_W - notes_label_w - 16.0;

    let draw_editorial_notes = |pages: &mut Vec<PageBuilder>,
                                page: &mut PageBuilder,
                                y: &mut f64,
                                draw_orange_rule: bool,
                                heading_lbl: &str,
                                items: &[String]| {
        if *y + 34.0 > footer_limit {
            start_continuation(pages, page, y);
        }
        if draw_orange_rule {
            page.line(MARGIN_L, *y, right_x, *y, 1.5, ACCENT);
        } else {
            page.line(MARGIN_L, *y, right_x, *y, 0.5, RULE_SOFT);
        }
        *y += 11.0;

        page.text_tracked(
            MARGIN_L,
            *y,
            Font::Bold,
            7.2,
            0.55,
            INK,
            &heading_lbl.to_ascii_uppercase(),
        );
        page.text_tracked(
            MARGIN_L,
            *y + 11.0,
            Font::Regular,
            6.6,
            0.45,
            INK_MUTED_3,
            &format!("ENGINE {ENGINE_VERSION} AUDIT"),
        );

        let mut ny = *y;
        let item_wrap_w = if items.len() > 1 {
            notes_body_w - 13.0
        } else {
            notes_body_w
        };
        for (item_idx, item) in items.iter().enumerate() {
            let color = if item_idx == 0 { INK } else { INK_MUTED_1 };
            let lines = wrap_text(item, Font::Regular, 8.6, item_wrap_w);
            let item_h = (lines.len().max(1) as f64) * 12.2 + 3.0;
            if ny + item_h > footer_limit {
                start_continuation(pages, page, y);
                page.text_tracked(
                    MARGIN_L,
                    *y,
                    Font::Bold,
                    7.2,
                    0.55,
                    INK_MUTED_1,
                    &format!("{} (CONTINUED)", heading_lbl.to_ascii_uppercase()),
                );
                ny = *y;
            }
            for (li, line) in lines.iter().enumerate() {
                if ny + 12.2 > footer_limit {
                    start_continuation(pages, page, y);
                    ny = *y;
                }
                if li == 0 && items.len() > 1 {
                    page.text(notes_body_x, ny, Font::Regular, 8.6, INK_MUTED_3, "-");
                    page.text(notes_body_x + 13.0, ny, Font::Regular, 8.6, color, line);
                } else if items.len() > 1 {
                    page.text(notes_body_x + 13.0, ny, Font::Regular, 8.6, color, line);
                } else {
                    page.text(notes_body_x, ny, Font::Regular, 8.6, color, line);
                }
                ny += 12.2;
            }
            ny += 3.0;
        }
        *y = ny.max(*y + 24.0) + 6.0;
    };

    if !problems.is_empty() {
        draw_editorial_notes(&mut pages, &mut page, &mut y, true, "Detected issues", &problems);
        if !notes.is_empty() {
            draw_editorial_notes(&mut pages, &mut page, &mut y, false, "Technical notes", &notes);
        }
    } else if has_error_message(res) {
        draw_editorial_notes(
            &mut pages,
            &mut page,
            &mut y,
            true,
            "Detected issues",
            &["Not analyzed: no issues were evaluated.".to_string()],
        );
    } else if !notes.is_empty() {
        draw_editorial_notes(&mut pages, &mut page, &mut y, true, "Technical notes", &notes);
    } else {
        let empty_msg = if is_indeterminate_verdict(res) {
            "Indeterminate: insufficient analyzable audio to issue a verdict."
        } else {
            "No issues detected."
        };
        draw_editorial_notes(
            &mut pages,
            &mut page,
            &mut y,
            true,
            "Technical notes",
            &[empty_msg.to_string()],
        );
    }

    if spec_image.is_none() && y + 18.0 <= footer_limit {
        page.text(
            notes_body_x,
            y,
            Font::Regular,
            7.8,
            INK_MUTED_3,
            "(Spectrogram image unavailable for this track)",
        );
    }

    pages.push(page);
    pages
}

fn build_final_summary_pages(results: &[Value]) -> Vec<PageBuilder> {
    let right_x = PAGE_W - MARGIN_R;
    let row_h = 20.5;
    let footer_limit = PAGE_H - MARGIN_B - 24.0;
    let date_utc = format_utc_datetime();

    let mut pages = Vec::new();
    let mut cur_idx = 0usize;
    let mut page_offset = 0usize;

    while cur_idx < results.len() || pages.is_empty() {
        let mut page = PageBuilder::new();
        let mut y = page.draw_running_header(
            "FLAC VERIFIER  ·  OVERALL VERIFICATION INDEX",
            &format!("ENGINE {ENGINE_VERSION}  ·  {date_utc}"),
        );

        let title = if page_offset == 0 {
            "Overall Summary"
        } else {
            "Overall Summary (continued)"
        };
        page.text(MARGIN_L, y, Font::Bold, 16.0, INK, title);
        y += 24.0;

        // Clean editorial manifest table (no dark header fill; crisp #111111 header rule).
        let c_no = MARGIN_L;
        let c_file = MARGIN_L + 26.0;
        let c_score = MARGIN_L + CONTENT_W * 0.56;
        let c_issues = MARGIN_L + CONTENT_W * 0.67;

        page.text_tracked(c_no, y, Font::Regular, 6.8, 0.5, INK_MUTED_3, "NO.");
        page.text_tracked(c_file, y, Font::Regular, 6.8, 0.5, INK_MUTED_3, "TRACK");
        page.text_tracked(c_score, y, Font::Regular, 6.8, 0.5, INK_MUTED_3, "SCORE");
        page.text_tracked(c_issues, y, Font::Regular, 6.8, 0.5, INK_MUTED_3, "ISSUES");
        page.text_right_tracked(right_x, y, Font::Regular, 6.8, 0.5, INK_MUTED_3, "VERDICT");
        y += 12.0;
        page.line(MARGIN_L, y, right_x, y, 0.75, RULE_STRONG);
        y += 4.0;

        while cur_idx < results.len() && y + row_h <= footer_limit {
            let res = &results[cur_idx];
            let tone = verdict_tone(res);
            let fname = res.get("archivo").and_then(|v| v.as_str()).unwrap_or("?");
            let display_title = clean_track_display_title(fname);
            let score = if has_error_message(res) || is_indeterminate_verdict(res) {
                "-".to_string()
            } else {
                fmt_pct(res.get("score"))
            };
            let issues = if has_error_message(res) {
                "-".to_string()
            } else {
                res.get("problemas")
                    .and_then(|v| v.as_array())
                    .map(|a| a.len().to_string())
                    .unwrap_or_else(|| "0".to_string())
            };

            page.text(c_no, y + 4.8, Font::Regular, 8.0, INK_MUTED_2, &format!("{:02}", cur_idx + 1));
            page.text(
                c_file,
                y + 4.5,
                Font::Regular,
                8.4,
                INK,
                &truncate_to_width(display_title, Font::Regular, 8.4, c_score - c_file - 12.0),
            );
            page.text(c_score, y + 4.5, Font::Bold, 8.0, INK, &score);
            page.text(
                c_issues,
                y + 4.5,
                Font::Regular,
                8.0,
                if issues != "0" && issues != "-" { TONE_WARN.text } else { INK_MUTED_1 },
                &issues,
            );
            page.draw_pill_right(right_x, y + 1.8, tone.label, tone);

            y += row_h;
            page.line(MARGIN_L, y - 1.5, right_x, y - 1.5, 0.45, RULE_SOFT);
            cur_idx += 1;
        }

        pages.push(page);
        page_offset += 1;
        if results.is_empty() {
            break;
        }
    }
    pages
}

// ─── Public API ──────────────────────────────────────────────────────────────

/// Generates a complete pure-Rust PDF 1.4 forensic report.
///
/// `grid_provider` optionally supplies a pre-cached `SpectrogramGrid` for a
/// track (e.g., from Desktop `.specz` cache). If it returns `None` and the
/// track file exists on disk, the grid is streamed on demand.
pub fn generate_pdf_report<F>(
    analyzed_path: &Path,
    results: &[Value],
    output_dir: Option<&Path>,
    grid_provider: F,
) -> PdfReportOutcome
where
    F: FnMut(&Value) -> Option<SpectrogramGrid>,
{
    generate_pdf_report_cancellable(analyzed_path, results, output_dir, None, grid_provider)
}

/// Generates a forensic PDF report using privacy-first default path options
/// (local drive path omitted, folder name shown).
pub fn generate_pdf_report_with_options<F>(
    analyzed_path: &Path,
    results: &[Value],
    output_dir: Option<&Path>,
    privacy: PathPrivacyOptions,
    grid_provider: F,
) -> PdfReportOutcome
where
    F: FnMut(&Value) -> Option<SpectrogramGrid>,
{
    generate_pdf_report_cancellable_with_options(
        analyzed_path,
        results,
        output_dir,
        None,
        privacy,
        grid_provider,
    )
}

/// Cancellable variant of `generate_pdf_report`. When `cancel` becomes `true`,
/// generation aborts promptly without falling back to uncached disk decoding
/// and without writing any partial PDF file.
pub fn generate_pdf_report_cancellable<F>(
    analyzed_path: &Path,
    results: &[Value],
    output_dir: Option<&Path>,
    cancel: Option<&AtomicBool>,
    grid_provider: F,
) -> PdfReportOutcome
where
    F: FnMut(&Value) -> Option<SpectrogramGrid>,
{
    generate_pdf_report_cancellable_with_options(
        analyzed_path,
        results,
        output_dir,
        cancel,
        PathPrivacyOptions::default(),
        grid_provider,
    )
}

/// Cancellable PDF report generator with explicit `PathPrivacyOptions`.
pub fn generate_pdf_report_cancellable_with_options<F>(
    analyzed_path: &Path,
    results: &[Value],
    output_dir: Option<&Path>,
    cancel: Option<&AtomicBool>,
    privacy: PathPrivacyOptions,
    mut grid_provider: F,
) -> PdfReportOutcome
where
    F: FnMut(&Value) -> Option<SpectrogramGrid>,
{
    let is_cancelled = || cancel.is_some_and(|c| c.load(Ordering::Acquire));
    if is_cancelled() {
        return PdfReportOutcome {
            ok: false,
            ruta: None,
            paginas: 0,
            error: Some("PDF report generation cancelled".to_string()),
        };
    }
    if results.is_empty() {
        return PdfReportOutcome {
            ok: false,
            ruta: None,
            paginas: 0,
            error: Some("there are no results to include in the report".to_string()),
        };
    }

    let ordered = sort_results_by_original_index(results);
    let destination = report_path(analyzed_path, output_dir);
    let dest_fs = normalize_path_fs(&destination);
    if let Some(parent) = dest_fs.parent() {
        if let Err(e) = fs::create_dir_all(parent) {
            return PdfReportOutcome {
                ok: false,
                ruta: None,
                paginas: 0,
                error: Some(format!("Could not create destination folder: {e}")),
            };
        }
    }

    let (cover_target_label, album_label) =
        format_pdf_target_labels(analyzed_path, &ordered, privacy);

    let mut doc = PdfDoc::new();
    let catalog_id = doc.alloc_id();
    let pages_id = doc.alloc_id();
    let f1_id = doc.add_object(
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>"
            .to_vec(),
    );
    let f2_id = doc.add_object(
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica-Bold /Encoding /WinAnsiEncoding >>"
            .to_vec(),
    );
    let (all_flac_pdf, _) = batch_format_profile(&ordered);
    let pdf_doc_title = if all_flac_pdf {
        "FLAC verification report"
    } else {
        "Lossless audio verification report"
    };
    let info_id = doc.add_object(
        format!(
            "<< /Title ({pdf_doc_title}) /Author (FLAC VERIFIER) \
             /Creator (FLAC VERIFIER Pure-Rust PDF 1.4 Engine {ENGINE_VERSION}) \
             /Subject (Verification of {} file(s)) >>",
            ordered.len()
        )
        .into_bytes(),
    );

    let is_single_track =
        is_supported_audio_path(analyzed_path) || normalize_path_fs(analyzed_path).is_file();
    let mut built_pages: Vec<PageBuilder> = Vec::with_capacity(ordered.len() + 3);
    built_pages.push(build_cover_page(&cover_target_label, is_single_track, &ordered));

    // Stage 1: invoke caller's `FnMut` grid_provider sequentially while honoring
    // immediate cancellation before spawning any fallback decode or worker threads.
    let mut image_jobs: VecDeque<(usize, Option<SpectrogramGrid>)> =
        VecDeque::with_capacity(ordered.len());
    for (idx, res) in ordered.iter().enumerate() {
        if is_cancelled() {
            return PdfReportOutcome {
                ok: false,
                ruta: None,
                paginas: 0,
                error: Some("PDF report generation cancelled".to_string()),
            };
        }
        if has_error_message(res) {
            continue;
        }
        let supplied = grid_provider(res);
        if is_cancelled() {
            return PdfReportOutcome {
                ok: false,
                ruta: None,
                paginas: 0,
                error: Some("PDF report generation cancelled".to_string()),
            };
        }
        image_jobs.push_back((idx, supplied));
    }

    // Stage 2: compute fallback grids, rasterize Magma RGB, and Zlib-compress
    // spectrogram XObjects in parallel across bounded workers, then reassemble
    // in deterministic track order.
    let mut prepared_images: Vec<Option<CompressedPdfImage>> =
        (0..ordered.len()).map(|_| None).collect();
    let workers = crate::batch::default_workers(image_jobs.len());
    if image_jobs.len() >= 2 && workers > 1 {
        let queue = Mutex::new(image_jobs);
        let ordered_ref = &ordered;
        let batches: Vec<Vec<(usize, Option<CompressedPdfImage>)>> = thread::scope(|s| {
            let mut handles = Vec::with_capacity(workers);
            for _ in 0..workers {
                let q = &queue;
                handles.push(s.spawn(move || {
                    let mut local = Vec::new();
                    loop {
                        if cancel.is_some_and(|c| c.load(Ordering::Acquire)) {
                            break;
                        }
                        let next_job = match q.lock() {
                            Ok(mut guard) => guard.pop_front(),
                            Err(_) => None,
                        };
                        let Some((idx, supplied)) = next_job else {
                            break;
                        };
                        let img = prepare_track_pdf_image(&ordered_ref[idx], supplied, cancel);
                        local.push((idx, img));
                    }
                    local
                }));
            }
            handles
                .into_iter()
                .filter_map(|h| h.join().ok())
                .collect()
        });
        for batch in batches {
            for (idx, img) in batch {
                prepared_images[idx] = img;
            }
        }
    } else {
        for (idx, supplied) in image_jobs {
            if is_cancelled() {
                return PdfReportOutcome {
                    ok: false,
                    ruta: None,
                    paginas: 0,
                    error: Some("PDF report generation cancelled".to_string()),
                };
            }
            prepared_images[idx] = prepare_track_pdf_image(&ordered[idx], supplied, cancel);
        }
    }

    if is_cancelled() {
        return PdfReportOutcome {
            ok: false,
            ruta: None,
            paginas: 0,
            error: Some("PDF report generation cancelled".to_string()),
        };
    }

    // Stage 3: attach compressed images and build pages in deterministic order.
    for (idx, res) in ordered.iter().enumerate() {
        let spec_info = prepared_images[idx].take().map(|img| {
            let (w, h) = (img.width, img.height);
            let obj_id = doc.add_precompressed_rgb_image(img);
            (obj_id, w, h)
        });
        built_pages.extend(build_track_pages(idx + 1, ordered.len(), res, spec_info));
    }

    if is_cancelled() {
        return PdfReportOutcome {
            ok: false,
            ruta: None,
            paginas: 0,
            error: Some("PDF report generation cancelled".to_string()),
        };
    }

    built_pages.extend(build_final_summary_pages(&ordered));

    // Stamp exact dynamic `Page X of Y` footers after all continuation pages are laid out.
    let total_pages = built_pages.len();
    for (p_idx, pb) in built_pages.iter_mut().enumerate() {
        pb.draw_footer(&album_label, p_idx + 1, total_pages);
    }

    let mut page_obj_ids = Vec::with_capacity(built_pages.len());
    for pb in built_pages {
        let stream_id = match doc.add_content_stream(&pb.ops) {
            Ok(id) => id,
            Err(e) => {
                return PdfReportOutcome {
                    ok: false,
                    ruta: None,
                    paginas: 0,
                    error: Some(e),
                };
            }
        };
        let mut page_body = Vec::with_capacity(192 + pb.images.len() * 20);
        page_body.extend_from_slice(b"<< /Type /Page /Parent ");
        push_usize_ascii(&mut page_body, pages_id);
        page_body.extend_from_slice(b" 0 R /MediaBox [0 0 ");
        push_f2(&mut page_body, PAGE_W);
        page_body.push(b' ');
        push_f2(&mut page_body, PAGE_H);
        page_body.extend_from_slice(b"] /Resources << /Font << /F1 ");
        push_usize_ascii(&mut page_body, f1_id);
        page_body.extend_from_slice(b" 0 R /F2 ");
        push_usize_ascii(&mut page_body, f2_id);
        page_body.extend_from_slice(b" 0 R >>");
        if !pb.images.is_empty() {
            page_body.extend_from_slice(b" /XObject << ");
            for (idx, (name, id)) in pb.images.iter().enumerate() {
                if idx > 0 {
                    page_body.push(b' ');
                }
                page_body.push(b'/');
                page_body.extend_from_slice(name.as_bytes());
                page_body.push(b' ');
                push_usize_ascii(&mut page_body, *id);
                page_body.extend_from_slice(b" 0 R");
            }
            page_body.extend_from_slice(b" >>");
        }
        page_body.extend_from_slice(b" >> /Contents ");
        push_usize_ascii(&mut page_body, stream_id);
        page_body.extend_from_slice(b" 0 R >>");
        page_obj_ids.push(doc.add_object(page_body));
    }

    let mut pages_body = Vec::with_capacity(64 + page_obj_ids.len() * 10);
    pages_body.extend_from_slice(b"<< /Type /Pages /Kids [");
    for (idx, id) in page_obj_ids.iter().enumerate() {
        if idx > 0 {
            pages_body.push(b' ');
        }
        push_usize_ascii(&mut pages_body, *id);
        pages_body.extend_from_slice(b" 0 R");
    }
    pages_body.extend_from_slice(b"] /Count ");
    push_usize_ascii(&mut pages_body, page_obj_ids.len());
    pages_body.extend_from_slice(b" >>");
    doc.set_object(pages_id, pages_body);

    let mut catalog_body = Vec::with_capacity(48);
    catalog_body.extend_from_slice(b"<< /Type /Catalog /Pages ");
    push_usize_ascii(&mut catalog_body, pages_id);
    catalog_body.extend_from_slice(b" 0 R >>");
    doc.set_object(catalog_id, catalog_body);

    let pdf_bytes = doc.serialize(catalog_id, info_id);
    static PDF_TMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = PDF_TMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp_name = format!(
        ".{}.tmp.{}.{seq}",
        destination
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "report.pdf".to_string()),
        std::process::id()
    );
    let tmp_path = dest_fs.with_file_name(tmp_name);
    let write_res = File::create(&tmp_path).and_then(|mut f| {
        f.write_all(&pdf_bytes)?;
        f.sync_all()
    });
    if let Err(e) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return PdfReportOutcome {
            ok: false,
            ruta: None,
            paginas: 0,
            error: Some(format!("Could not write PDF file: {e}")),
        };
    }
    if fs::rename(&tmp_path, &dest_fs).is_err() {
        let _ = fs::remove_file(&dest_fs);
        if let Err(e) = fs::rename(&tmp_path, &dest_fs) {
            let _ = fs::remove_file(&tmp_path);
            return PdfReportOutcome {
                ok: false,
                ruta: None,
                paginas: 0,
                error: Some(format!("Could not finalize PDF file: {e}")),
            };
        }
    }

    PdfReportOutcome {
        ok: true,
        ruta: Some(destination.to_string_lossy().into_owned()),
        paginas: page_obj_ids.len(),
        error: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn generates_valid_pdf_1_4_with_embedded_magma_spectrogram() {
        let tmp_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target_test_pdf")
            .join(format!("run_{}", std::process::id()));
        let _ = fs::create_dir_all(&tmp_dir);

        let sample_res = vec![
            json!({
                "indice_original": 0,
                "archivo": "01 - Track One.flac",
                "veredicto": "GENUINE LOSSLESS",
                "score": 0.95,
                "dr": 11.4,
                "meta": {"sample_rate": 96000, "bits_per_sample": 24, "canales": 2, "duracion": 214.5},
                "md5": {"estado": "match"},
                "clip": {"hay_clipping": false, "runs_clip": 0},
                "bdi": {"aplica": true, "lsbs": "active", "resolucion_efectiva_bits": 24},
                "esp": {
                    "nyquist": 48000.0,
                    "techo_hz": 44200.0,
                    "techo_rel_nyquist": 0.92,
                    "corte_detectado": false,
                    "ratio_aplica": true,
                    "ratio": 0.0421,
                    "var_alta_db": 41.2,
                    "separacion_stereo": 0.1234
                },
                "problemas": [],
                "evidencias_forenses": ["Native 24-bit/96 kHz ultrasonic content verified."]
            }),
            json!({
                "indice_original": 1,
                "archivo": "02 - Upscaled Track.flac",
                "veredicto": "PROBABLE UPSCALE",
                "score": 0.0,
                "dr": 7.2,
                "meta": {"sample_rate": 96000, "bits_per_sample": 24, "canales": 2, "duracion": 190.0},
                "md5": {"estado": "match"},
                "clip": {"hay_clipping": true, "runs_clip": 4},
                "bdi": {"aplica": true, "lsbs": "empty", "resolucion_efectiva_bits": 16},
                "esp": {
                    "nyquist": 48000.0,
                    "techo_hz": 22050.0,
                    "techo_rel_nyquist": 0.46,
                    "corte_detectado": true,
                    "corte_artificial": true,
                    "frecuencia_corte": 22050.0,
                    "clase_corte": "far_cutoff",
                    "muro_brickwall_nyquist": true,
                    "gradiente_nyquist_db_khz": 78.4
                },
                "problemas": [
                    "Brickwall cut-off at 22.1 kHz inside a 96 kHz container.",
                    "Bottom 8 LSBs are empty (16-bit audio padded to 24-bit)."
                ]
            }),
        ];

        let fake_grid = SpectrogramGrid {
            width: 120,
            height: 60,
            sample_rate: 96000,
            nyquist_hz: 48000.0,
            duration_s: 200.0,
            min_db: -130.0,
            max_db: 0.0,
            grid_bytes: vec![96u8; 120 * 60],
        };

        let outcome = generate_pdf_report(
            &tmp_dir,
            &sample_res,
            Some(&tmp_dir),
            |_r| Some(fake_grid.clone()),
        );
        assert!(outcome.ok, "PDF generation failed: {:?}", outcome.error);
        assert_eq!(outcome.paginas, 4); // cover + 2 tracks + summary
        let pdf_path = PathBuf::from(outcome.ruta.unwrap());
        let bytes = fs::read(&pdf_path).unwrap();
        assert!(bytes.starts_with(b"%PDF-1.4\n"));
        assert!(bytes.windows(4).any(|w| w == b"xref"));
        assert!(bytes.windows(5).any(|w| w == b"%%EOF"));
        assert!(bytes.windows(12).any(|w| w == b"/FlateDecode"));
        assert!(bytes.windows(b"/Subtype /Image".len()).any(|w| w == b"/Subtype /Image"));

        // Verify PDF 1.4 §3.4.3 strict 20-byte xref entry length on every object.
        let xref_pos = bytes
            .windows(5)
            .position(|w| w == b"xref\n")
            .expect("xref section");
        let after_header = &bytes[xref_pos + 5..];
        let nl = after_header.iter().position(|&b| b == b'\n').unwrap();
        let count_line = std::str::from_utf8(&after_header[..nl]).unwrap();
        let obj_count: usize = count_line.split_whitespace().nth(1).unwrap().parse().unwrap();
        let entries = &after_header[nl + 1..];
        for i in 0..obj_count {
            let entry = &entries[i * 20..(i + 1) * 20];
            assert_eq!(entry.len(), 20);
            assert!(
                entry.ends_with(b" f\r\n") || entry.ends_with(b" n\r\n"),
                "Invalid 20-byte xref entry #{i}: {:?}",
                String::from_utf8_lossy(entry)
            );
        }

        let _ = fs::remove_dir_all(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target_test_pdf"));
    }

    #[test]
    fn cancellable_pdf_aborts_without_writing_or_fallback_decode() {
        let tmp_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target_test_pdf_cancel")
            .join(format!("run_{}", std::process::id()));
        let _ = fs::create_dir_all(&tmp_dir);

        let sample_res = vec![json!({
            "indice_original": 0,
            "archivo": "01 - Track.flac",
            "veredicto": "GENUINE LOSSLESS",
            "score": 0.95,
        })];
        let cancel = AtomicBool::new(true);
        let mut called = 0usize;
        let outcome = generate_pdf_report_cancellable(
            &tmp_dir,
            &sample_res,
            Some(&tmp_dir),
            Some(&cancel),
            |_r| {
                called += 1;
                None
            },
        );
        assert!(!outcome.ok);
        assert_eq!(called, 0, "grid_provider must not run when already cancelled");
        assert!(outcome.ruta.is_none());
        let pdf_count = fs::read_dir(&tmp_dir)
            .unwrap()
            .flatten()
            .filter(|e| e.path().extension().is_some_and(|x| x == "pdf"))
            .count();
        assert_eq!(pdf_count, 0, "no PDF file may be created on cancel");
        let _ = fs::remove_dir_all(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target_test_pdf_cancel"));
    }

    #[test]
    fn cancellable_pdf_aborts_mid_flight_in_grid_provider_without_writing() {
        let tmp_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target_test_pdf_cancel_mid")
            .join(format!("run_{}", std::process::id()));
        let _ = fs::create_dir_all(&tmp_dir);

        let sample_res: Vec<Value> = (0..4)
            .map(|i| {
                json!({
                    "indice_original": i,
                    "archivo": format!("{:02} - Track.flac", i + 1),
                    "veredicto": "GENUINE LOSSLESS",
                    "score": 0.95,
                })
            })
            .collect();
        let cancel = AtomicBool::new(false);
        let mut called = 0usize;
        let outcome = generate_pdf_report_cancellable(
            &tmp_dir,
            &sample_res,
            Some(&tmp_dir),
            Some(&cancel),
            |_r| {
                called += 1;
                if called == 2 {
                    cancel.store(true, Ordering::Release);
                }
                None
            },
        );
        assert!(!outcome.ok);
        assert_eq!(called, 2, "grid_provider must stop immediately after cancellation");
        assert!(outcome.ruta.is_none());
        let pdf_count = fs::read_dir(&tmp_dir)
            .unwrap()
            .flatten()
            .filter(|e| e.path().extension().is_some_and(|x| x == "pdf"))
            .count();
        assert_eq!(pdf_count, 0, "no PDF file may be created on mid-flight cancel");
        let _ = fs::remove_dir_all(
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target_test_pdf_cancel_mid"),
        );
    }

    #[test]
    fn flows_long_issue_lists_and_60_track_unicode_album_cleanly() {
        let tmp_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target_test_pdf_multi")
            .join(format!("run_{}", std::process::id()));
        let _ = fs::create_dir_all(&tmp_dir);

        let many_issues: Vec<String> = (1..=28)
            .map(|i| {
                format!(
                    "Issue #{i}: MDCT-1024 lattice σ ≥ 12.5 at (16.0 kHz) \\ backslash test €100"
                )
            })
            .collect();
        let mut tracks = Vec::with_capacity(60);
        tracks.push(json!({
            "indice_original": 0,
            "archivo": "01 - Track (Live) [日本語] Кириллица 🎵 €100.flac",
            "veredicto": "PROBABLE UPSCALE",
            "score": 0.0,
            "esp": {"techo_hz": 16000.0, "clase_corte": "far_cutoff", "frecuencia_corte": 16000.0},
            "problemas": many_issues,
            "notes": ["Secondary technical note verifying continuation flow"],
        }));
        for i in 1..60 {
            tracks.push(json!({
                "indice_original": i,
                "archivo": format!("{:02} - Track (Part {}) \\\\ Name.flac", i + 1, i),
                "veredicto": "GENUINE LOSSLESS",
                "score": 0.94,
                "problemas": [],
            }));
        }

        let fake_grid = SpectrogramGrid {
            width: 80,
            height: 40,
            sample_rate: 44100,
            nyquist_hz: 22050.0,
            duration_s: 180.0,
            min_db: -130.0,
            max_db: 0.0,
            grid_bytes: vec![80u8; 80 * 40],
        };

        let outcome = generate_pdf_report(&tmp_dir, &tracks, Some(&tmp_dir), |r| {
            if r.get("indice_original").and_then(|v| v.as_u64()) == Some(0) {
                Some(fake_grid.clone())
            } else {
                None
            }
        });
        assert!(outcome.ok, "multi-page PDF failed: {:?}", outcome.error);
        // 1 cover + >=2 pages for track 0 (28 issues + spectrogram) + 59 tracks + >=2 summary pages
        assert!(
            outcome.paginas >= 64,
            "expected continuation pages for 28 issues + 60-track summary, got {}",
            outcome.paginas
        );
        let pdf_path = PathBuf::from(outcome.ruta.unwrap());
        let bytes = fs::read(&pdf_path).unwrap();
        assert!(bytes.starts_with(b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n"));
        // Verify strict 20-byte xref table and exact startxref
        let xref_pos = bytes
            .windows(5)
            .position(|w| w == b"xref\n")
            .expect("xref section");
        let expected_startxref = format!("startxref\n{xref_pos}\n%%EOF\n");
        assert!(bytes.ends_with(expected_startxref.as_bytes()));
        let _ = fs::remove_dir_all(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target_test_pdf_multi"));
    }

    #[test]
    fn clean_report_path_uses_album_and_track_names_with_length_cap_and_sanitization() {
        let base = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target_test_pdf_names")
            .join(format!("run_{}", std::process::id()));
        let album_dir = base.join("Actin' Up Again");
        let _ = fs::create_dir_all(&album_dir);

        // Album folder -> `<Album> - FLAC Verifier.pdf` inside the album folder
        let alb_pdf = report_path(&album_dir, None);
        assert_eq!(
            alb_pdf.file_name().unwrap().to_string_lossy(),
            "Actin' Up Again - FLAC Verifier.pdf"
        );
        assert_eq!(alb_pdf.parent().unwrap(), album_dir.as_path());

        // Single track -> `<TrackStem> - FLAC Verifier.pdf` inside the track's folder
        let single_track = album_dir.join("01 - Back To This Bar.flac");
        let track_pdf = report_path(&single_track, None);
        assert_eq!(
            track_pdf.file_name().unwrap().to_string_lossy(),
            "01 - Back To This Bar - FLAC Verifier.pdf"
        );
        assert_eq!(track_pdf.parent().unwrap(), album_dir.as_path());

        // Overlong name caps stem cleanly at MAX_REPORT_STEM_CHARS and avoids Windows device names
        let huge = base.join("A".repeat(140));
        let huge_pdf = report_path(&huge, Some(&base));
        let huge_fname = huge_pdf.file_name().unwrap().to_string_lossy().into_owned();
        assert!(huge_fname.ends_with(REPORT_SUFFIX));
        assert!(huge_fname.chars().count() <= MAX_REPORT_STEM_CHARS + REPORT_SUFFIX.len());

        let reserved = base.join("CON");
        let res_pdf = report_path(&reserved, Some(&base));
        assert_eq!(
            res_pdf.file_name().unwrap().to_string_lossy(),
            "_CON - FLAC Verifier.pdf"
        );

        let _ = fs::remove_dir_all(
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target_test_pdf_names"),
        );
    }

    #[test]
    fn clean_track_display_title_strips_disc_track_prefixes_and_preserves_numeric_titles() {
        assert_eq!(clean_track_display_title("01-01 Actin' Up Again.flac"), "Actin' Up Again");
        assert_eq!(clean_track_display_title("1-02 Back To This Bar.flac"), "Back To This Bar");
        assert_eq!(clean_track_display_title("01-03 - Sweetheart.flac"), "Sweetheart");
        assert_eq!(clean_track_display_title("02.07. Track Seven.flac"), "Track Seven");
        assert_eq!(clean_track_display_title("01. Rebirth (intro).flac"), "Rebirth (intro)");
        assert_eq!(
            clean_track_display_title("01 - Reference Master (Lossless).flac"),
            "Reference Master (Lossless)"
        );
        assert_eq!(clean_track_display_title("01 Give Life Back to Music.flac"), "Give Life Back to Music");
        assert_eq!(clean_track_display_title("7 Rings.flac"), "7 Rings");
        assert_eq!(clean_track_display_title("21 Guns.flac"), "21 Guns");
        assert_eq!(clean_track_display_title("1989.flac"), "1989");
        assert_eq!(clean_track_display_title("24K Magic.flac"), "24K Magic");
        assert_eq!(clean_track_display_title("2-Step.flac"), "2-Step");
        assert_eq!(clean_track_display_title("10-4.flac"), "10-4");
        assert_eq!(clean_track_display_title("01-01.flac"), "01-01");
    }

    #[test]
    fn single_file_pdf_target_labels_strip_disc_track_prefix_and_extension() {
        let track_path = Path::new(r"C:\Music\OST\01-12 The Battle.flac");
        let default_priv = PathPrivacyOptions::default();
        assert_eq!(
            format_pdf_target_labels(track_path, &[], default_priv),
            ("The Battle".to_string(), "The Battle".to_string())
        );
        let no_folders = PathPrivacyOptions {
            include_drive_path: false,
            include_folder_names: false,
        };
        assert_eq!(
            format_pdf_target_labels(track_path, &[], no_folders),
            ("The Battle".to_string(), "The Battle".to_string())
        );
        let full_path = PathPrivacyOptions {
            include_drive_path: true,
            include_folder_names: true,
        };
        assert_eq!(
            format_pdf_target_labels(track_path, &[], full_path),
            (
                r"C:\Music\OST\01-12 The Battle.flac".to_string(),
                "The Battle".to_string()
            )
        );
    }

    #[test]
    fn fast_pdf_formatters_match_std_fmt_and_escape_winansi() {
        for &v in &[0.0, -0.0, 0.1234, 1.0, 12.3456, 595.28, 841.89, 1024.5, 0.0049] {
            let mut b2 = Vec::new();
            push_f2(&mut b2, v);
            assert_eq!(String::from_utf8(b2).unwrap(), format!("{v:.2}"), "f2 {v}");

            let mut b3 = Vec::new();
            push_f3(&mut b3, v);
            assert_eq!(String::from_utf8(b3).unwrap(), format!("{v:.3}"), "f3 {v}");

            let mut b6 = Vec::new();
            push_f6(&mut b6, v);
            assert_eq!(String::from_utf8(b6).unwrap(), format!("{v:.6}"), "f6 {v}");
        }
        assert_eq!(
            pdf_escape_winansi("Track (01) \\ Live — 24-bit σ≤2 ± 1°"),
            "Track \\(01\\) \\\\ Live \\227 24-bit sigma<=2 \\261 1\\260"
        );
        let long_path = "C:\\Music\\VeryLongAlbumNameWithoutSpaces\\01_Track_Title_24bit_96kHz.flac";
        let wrapped = wrap_text(long_path, Font::Regular, 8.0, 120.0);
        assert!(wrapped.len() >= 2);
        let trunc = truncate_to_width(long_path, Font::Regular, 8.0, 80.0);
        assert!(trunc.ends_with("..."));
    }
}
