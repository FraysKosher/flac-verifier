// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 FLAC VERIFIER Contributors
//! Lightweight pure-Rust PDF 1.4 forensic album report generator.
//!
//! Produces crisp A4 reports using direct PDF 1.4 objects, standard Type1
//! Base-14 fonts (`Helvetica`, `Helvetica-Bold` with WinAnsi
//! encoding — zero embedded font bloat), `/FlateDecode` page content streams,
//! and `/FlateDecode` RGB `/Image` XObjects for Magma spectrograms.
//!
//! Structure matches `informe_pdf.py`:
//!   1. Cover page: brand header, album metadata, executive verdict summary.
//!   2. One forensic detail page per track: verdict badge, 4-column technical
//!      table, detected issues / technical notes, and framed Magma spectrogram.
//!   3. Final summary table across all tracks (with automatic pagination).

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use flate2::write::ZlibEncoder;
use flate2::Compression;
use serde_json::Value;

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
const MARGIN_L: f64 = 20.0 * MM;
const MARGIN_R: f64 = 20.0 * MM;
const MARGIN_T: f64 = 18.0 * MM;
const MARGIN_B: f64 = 20.0 * MM;
const CONTENT_W: f64 = PAGE_W - MARGIN_L - MARGIN_R; // 170 mm

// Print palette (light surface tokens harmonized with `informe_pdf.py`).
const INK: [f64; 3] = [0.09, 0.10, 0.12];
const INK_SEC: [f64; 3] = [0.38, 0.42, 0.47];
const RULE: [f64; 3] = [0.84, 0.86, 0.89];
const RAISED: [f64; 3] = [0.95, 0.96, 0.97];
const ACCENT: [f64; 3] = [0.06, 0.48, 0.56];

#[derive(Clone, Copy)]
struct VerdictTone {
    label: &'static str,
    text: [f64; 3],
    bg: [f64; 3],
    border: [f64; 3],
}

const TONE_OK: VerdictTone = VerdictTone {
    label: "GENUINE LOSSLESS",
    text: [0.09, 0.42, 0.24],
    bg: [0.91, 0.97, 0.93],
    border: [0.64, 0.85, 0.72],
};
const TONE_PROB: VerdictTone = VerdictTone {
    label: "PROBABLY LOSSLESS",
    text: [0.08, 0.40, 0.36],
    bg: [0.91, 0.96, 0.96],
    border: [0.62, 0.84, 0.82],
};
const TONE_WARN: VerdictTone = VerdictTone {
    label: "SUSPICIOUS",
    text: [0.58, 0.37, 0.05],
    bg: [0.99, 0.96, 0.89],
    border: [0.92, 0.81, 0.56],
};
const TONE_BAD: VerdictTone = VerdictTone {
    label: "PROBABLE UPSCALE",
    text: [0.63, 0.14, 0.17],
    bg: [0.99, 0.92, 0.92],
    border: [0.91, 0.67, 0.68],
};
const TONE_UNK: VerdictTone = VerdictTone {
    label: "INDETERMINATE",
    text: [0.33, 0.37, 0.43],
    bg: [0.94, 0.95, 0.96],
    border: [0.76, 0.79, 0.83],
};
const TONE_ERR: VerdictTone = VerdictTone {
    label: "NO VERDICT (ERROR)",
    text: [0.62, 0.11, 0.16],
    bg: [0.99, 0.91, 0.92],
    border: [0.90, 0.62, 0.65],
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
    let is_single_file = raw.to_ascii_lowercase().ends_with(".flac");
    let segs = non_prefix_segments(&raw);
    let basename = segs
        .last()
        .map(|s| (*s).to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| if is_single_file { "track.flac".to_string() } else { "Album".to_string() });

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
            return (basename.clone(), basename);
        }
        if let Some(title) = tag_album {
            return (title.clone(), title);
        }
        return (
            "Omitted (folder names hidden)".to_string(),
            "FLAC verification report".to_string(),
        );
    }

    if privacy.include_drive_path {
        (raw.into_owned(), basename)
    } else {
        (basename.clone(), basename)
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
    let raw_name = if abs.is_dir()
        || !abs
            .to_string_lossy()
            .to_ascii_lowercase()
            .ends_with(".flac")
    {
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
fn pdf_escape_winansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 16);
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '(' => out.push_str("\\("),
            ')' => out.push_str("\\)"),
            '\r' | '\n' | '\t' => out.push(' '),
            ' '..='~' => out.push(ch),
            // Useful typography mapped directly into WinAnsiEncoding bytes:
            '€' => out.push_str("\\200"),
            '…' => out.push_str("\\205"),
            'Š' => out.push_str("\\212"),
            'Œ' => out.push_str("\\214"),
            'Ž' => out.push_str("\\216"),
            '‘' => out.push_str("\\221"),
            '’' => out.push_str("\\222"),
            '“' => out.push_str("\\223"),
            '”' => out.push_str("\\224"),
            '•' => out.push_str("\\225"),
            '–' => out.push_str("\\226"),
            '—' => out.push_str("\\227"),
            '™' => out.push_str("\\231"),
            'š' => out.push_str("\\232"),
            'œ' => out.push_str("\\234"),
            'ž' => out.push_str("\\236"),
            'Ÿ' => out.push_str("\\237"),
            '·' => out.push_str("\\267"),
            '²' => out.push_str("\\262"),
            '±' => out.push_str("\\261"),
            '°' => out.push_str("\\260"),
            '×' => out.push_str("\\327"),
            '≤' => out.push_str("<="),
            '≥' => out.push_str(">="),
            'σ' => out.push_str("sigma"),
            'Δ' => out.push('d'),
            c if (0xA0..=0xFF).contains(&(c as u32)) => {
                out.push_str(&format!("\\{:03o}", c as u32));
            }
            _ => out.push('?'),
        }
    }
    out
}

/// Approximate width of text in points for Helvetica, accounting for WinAnsi expansions
/// (`σ` -> `sigma`, `≤` -> `<=`, `≥` -> `>=`) and wide uppercase glyphs (`W`, `M`, `G`, `O`, `Q`).
fn approx_text_width(text: &str, font: Font, size: f64) -> f64 {
    let scale = if matches!(font, Font::Bold) { 1.07 } else { 1.0 };
    let mut units = 0.0;
    for ch in text.chars() {
        let w = match ch {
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
        };
        units += w;
    }
    units * size * scale
}

fn wrap_text(text: &str, font: Font, size: f64, max_w: f64) -> Vec<String> {
    let clean = text.replace(['\r', '\n'], " ");
    let words: Vec<&str> = clean.split_whitespace().collect();
    if words.is_empty() {
        return vec![String::new()];
    }
    let mut lines: Vec<String> = Vec::new();
    let mut cur = String::new();
    for word in words {
        if approx_text_width(word, font, size) > max_w {
            if !cur.is_empty() {
                lines.push(std::mem::take(&mut cur));
            }
            // Split long space-less paths/tokens cleanly at separators or width boundary.
            let mut piece = String::new();
            for ch in word.chars() {
                let mut next = piece.clone();
                next.push(ch);
                if approx_text_width(&next, font, size) > max_w && !piece.is_empty() {
                    lines.push(piece);
                    piece = ch.to_string();
                } else {
                    piece = next;
                }
            }
            if !piece.is_empty() {
                cur = piece;
            }
            continue;
        }
        let candidate = if cur.is_empty() {
            word.to_string()
        } else {
            format!("{cur} {word}")
        };
        if approx_text_width(&candidate, font, size) <= max_w {
            cur = candidate;
        } else if !cur.is_empty() {
            lines.push(cur);
            cur = word.to_string();
        } else {
            lines.push(truncate_to_width(word, font, size, max_w));
            cur.clear();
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
    let mut out = String::new();
    for ch in text.chars() {
        let mut next = out.clone();
        next.push(ch);
        if approx_text_width(&format!("{next}..."), font, size) > max_w {
            break;
        }
        out = next;
    }
    out.push_str("...");
    out
}

struct PageBuilder {
    ops: String,
    images: Vec<(String, usize)>, // (resource_name, image_obj_id)
}

impl PageBuilder {
    fn new() -> Self {
        Self {
            ops: String::with_capacity(4096),
            images: Vec::new(),
        }
    }

    #[inline]
    fn py(y_top: f64) -> f64 {
        PAGE_H - y_top
    }

    fn set_fill(&mut self, c: [f64; 3]) {
        use std::fmt::Write;
        let _ = writeln!(self.ops, "{:.3} {:.3} {:.3} rg", c[0], c[1], c[2]);
    }

    fn set_stroke(&mut self, c: [f64; 3]) {
        use std::fmt::Write;
        let _ = writeln!(self.ops, "{:.3} {:.3} {:.3} RG", c[0], c[1], c[2]);
    }

    fn fill_rect(&mut self, x: f64, y_top: f64, w: f64, h: f64, c: [f64; 3]) {
        use std::fmt::Write;
        self.set_fill(c);
        let y_bot = Self::py(y_top + h);
        let _ = writeln!(self.ops, "{x:.2} {y_bot:.2} {w:.2} {h:.2} re f");
    }

    fn stroke_rect(&mut self, x: f64, y_top: f64, w: f64, h: f64, lw: f64, c: [f64; 3]) {
        use std::fmt::Write;
        self.set_stroke(c);
        let y_bot = Self::py(y_top + h);
        let _ = writeln!(self.ops, "{lw:.2} w {x:.2} {y_bot:.2} {w:.2} {h:.2} re S");
    }

    fn line(&mut self, x1: f64, y1_top: f64, x2: f64, y2_top: f64, lw: f64, c: [f64; 3]) {
        use std::fmt::Write;
        self.set_stroke(c);
        let _ = writeln!(
            self.ops,
            "{lw:.2} w {x1:.2} {:.2} m {x2:.2} {:.2} l S",
            Self::py(y1_top),
            Self::py(y2_top)
        );
    }

    fn text(&mut self, x: f64, y_top: f64, font: Font, size: f64, c: [f64; 3], s: &str) {
        use std::fmt::Write;
        self.set_fill(c);
        let baseline = Self::py(y_top + size * 0.80);
        let escaped = pdf_escape_winansi(s);
        let _ = writeln!(
            self.ops,
            "BT {} {size:.2} Tf 1 0 0 1 {x:.2} {baseline:.2} Tm ({escaped}) Tj ET",
            font.tag()
        );
    }

    fn text_right(&mut self, right_x: f64, y_top: f64, font: Font, size: f64, c: [f64; 3], s: &str) {
        let w = approx_text_width(s, font, size);
        self.text(right_x - w, y_top, font, size, c, s);
    }

    fn text_center(&mut self, center_x: f64, y_top: f64, font: Font, size: f64, c: [f64; 3], s: &str) {
        let w = approx_text_width(s, font, size);
        self.text(center_x - w * 0.5, y_top, font, size, c, s);
    }

    fn draw_image(&mut self, img_name: &str, img_obj_id: usize, x: f64, y_top: f64, w: f64, h: f64) {
        use std::fmt::Write;
        self.images.push((img_name.to_string(), img_obj_id));
        let y_bot = Self::py(y_top + h);
        let _ = writeln!(
            self.ops,
            "q {w:.2} 0 0 {h:.2} {x:.2} {y_bot:.2} cm /{img_name} Do Q"
        );
    }

    fn draw_footer(&mut self, album_label: &str, page_num: usize, total_pages: usize) {
        let line_y = PAGE_H - 14.0 * MM;
        self.line(MARGIN_L, line_y, PAGE_W - MARGIN_R, line_y, 0.45, RULE);
        let left = truncate_to_width(
            &format!("FLAC VERIFIER — {album_label}"),
            Font::Regular,
            7.5,
            CONTENT_W * 0.65,
        );
        self.text(MARGIN_L, line_y + 3.2, Font::Regular, 7.5, INK_SEC, &left);
        let right = format!("Page {page_num} of {total_pages}  ·  engine {ENGINE_VERSION}");
        self.text_right(PAGE_W - MARGIN_R, line_y + 3.2, Font::Regular, 7.5, INK_SEC, &right);
    }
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

    fn add_rgb_image(&mut self, img: &RenderedSpectrogram) -> Result<usize, String> {
        let mut enc = ZlibEncoder::new(Vec::with_capacity(img.rgb.len() / 4), Compression::default());
        enc.write_all(&img.rgb)
            .map_err(|e| format!("PDF image deflate error: {e}"))?;
        let compressed = enc
            .finish()
            .map_err(|e| format!("PDF image deflate finish error: {e}"))?;

        let header = format!(
            "<< /Type /XObject /Subtype /Image /Width {} /Height {} \
             /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /FlateDecode /Length {} >>\nstream\n",
            img.width,
            img.height,
            compressed.len()
        );
        let mut body = Vec::with_capacity(header.len() + compressed.len() + 12);
        body.extend_from_slice(header.as_bytes());
        body.extend_from_slice(&compressed);
        body.extend_from_slice(b"\nendstream");
        Ok(self.add_object(body))
    }

    fn add_content_stream(&mut self, ops: &str) -> Result<usize, String> {
        let mut enc = ZlibEncoder::new(Vec::with_capacity(ops.len() / 2), Compression::default());
        enc.write_all(ops.as_bytes())
            .map_err(|e| format!("PDF stream deflate error: {e}"))?;
        let compressed = enc
            .finish()
            .map_err(|e| format!("PDF stream deflate finish error: {e}"))?;

        let header = format!(
            "<< /Filter /FlateDecode /Length {} >>\nstream\n",
            compressed.len()
        );
        let mut body = Vec::with_capacity(header.len() + compressed.len() + 12);
        body.extend_from_slice(header.as_bytes());
        body.extend_from_slice(&compressed);
        body.extend_from_slice(b"\nendstream");
        Ok(self.add_object(body))
    }

    fn serialize(&self, catalog_id: usize, info_id: usize) -> Vec<u8> {
        let mut out = Vec::with_capacity(64 * 1024);
        out.extend_from_slice(b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n");

        let mut offsets = Vec::with_capacity(self.objects.len() + 1);
        offsets.push(0usize);
        for (i, body) in self.objects.iter().enumerate() {
            offsets.push(out.len());
            let obj_num = i + 1;
            out.extend_from_slice(format!("{obj_num} 0 obj\n").as_bytes());
            out.extend_from_slice(body);
            out.extend_from_slice(b"\nendobj\n");
        }

        let xref_offset = out.len();
        out.extend_from_slice(format!("xref\n0 {}\n", self.objects.len() + 1).as_bytes());
        // PDF 1.4 §3.4.3 requires each xref entry to be EXACTLY 20 bytes (`nnnnnnnnnn ggggg n\r\n`).
        out.extend_from_slice(b"0000000000 65535 f\r\n");
        for &off in &offsets[1..] {
            out.extend_from_slice(format!("{off:010} 00000 n\r\n").as_bytes());
        }
        out.extend_from_slice(
            format!(
                "trailer\n<< /Size {} /Root {catalog_id} 0 R /Info {info_id} 0 R >>\n\
                 startxref\n{xref_offset}\n%%EOF\n",
                self.objects.len() + 1
            )
            .as_bytes(),
        );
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
        return "—".to_string();
    };
    if let Some(i) = v.as_i64() {
        if decimals == 0 {
            return format!("{}{unit}", fmt_spaced_int(i));
        }
        return format!("{:.prec$}{unit}", i as f64, prec = decimals);
    }
    if let Some(f) = v.as_f64() {
        if !f.is_finite() {
            return "—".to_string();
        }
        if decimals == 0 {
            return format!("{}{unit}", fmt_spaced_int(f.round() as i64));
        }
        return format!("{f:.prec$}{unit}", prec = decimals);
    }
    "—".to_string()
}

fn fmt_pct(val: Option<&Value>) -> String {
    match val.and_then(|v| v.as_f64()) {
        Some(f) if f.is_finite() => format!("{:.0} %", f * 100.0),
        _ => "—".to_string(),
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

fn build_cover_page(
    target_label: &str,
    is_single_track: bool,
    results: &[Value],
) -> PageBuilder {
    let mut page = PageBuilder::new();
    let mut y = MARGIN_T;

    page.text(MARGIN_L, y, Font::Bold, 12.0, ACCENT, "FLAC VERIFIER");
    y += 15.0;
    page.text(
        MARGIN_L,
        y,
        Font::Regular,
        9.5,
        INK_SEC,
        "Authenticity and lossless verification",
    );
    y += 18.0;
    page.line(MARGIN_L, y, PAGE_W - MARGIN_R, y, 0.9, ACCENT);
    y += 16.0;

    page.text(MARGIN_L, y, Font::Bold, 21.0, INK, "FLAC verification report");
    y += 28.0;
    for line in wrap_text(
        "Forensic lossless audit: lossy transcodes, Hi-Res upscales, bit-depth inflation, and AI/neural bandwidth extension.",
        Font::Regular,
        9.5,
        CONTENT_W,
    ) {
        page.text(MARGIN_L, y, Font::Regular, 9.5, INK_SEC, &line);
        y += 13.0;
    }
    y += 12.0;

    // Metadata block (cap long paths cleanly at 4 lines so cover never collides with footer)
    let target_key = if is_single_track {
        "Track analyzed:"
    } else {
        "Album analyzed:"
    };
    let meta_rows = [
        (target_key, target_label),
        ("Analysis date:", &format_utc_datetime()),
        ("Engine version:", ENGINE_VERSION),
    ];
    for (k, v) in meta_rows {
        page.text(MARGIN_L, y, Font::Bold, 9.5, INK, k);
        let val_x = MARGIN_L + 88.0;
        let max_val_w = CONTENT_W - 88.0;
        let mut wrapped = wrap_text(v, Font::Regular, 9.5, max_val_w);
        if wrapped.len() > 4 {
            wrapped.truncate(4);
            if let Some(last) = wrapped.last_mut() {
                *last = truncate_to_width(&format!("{last}..."), Font::Regular, 9.5, max_val_w);
            }
        }
        for (i, line) in wrapped.iter().enumerate() {
            page.text(val_x, y + (i as f64) * 12.5, Font::Regular, 9.5, INK, line);
        }
        y += (wrapped.len().max(1) as f64) * 12.5 + 3.0;
    }
    page.text(MARGIN_L, y, Font::Bold, 9.5, INK, "Files analyzed:");
    page.text(
        MARGIN_L + 88.0,
        y,
        Font::Regular,
        9.5,
        INK,
        &results.len().to_string(),
    );
    y += 24.0;

    // Executive summary table
    page.text(MARGIN_L, y, Font::Bold, 12.0, INK, "Executive summary");
    y += 18.0;

    let mut counts: HashMap<&'static str, usize> = HashMap::new();
    let mut errors = 0usize;
    for r in results {
        if has_error_message(r) || r.get("veredicto").is_none() {
            errors += 1;
        } else {
            let tone = verdict_tone(r);
            *counts.entry(tone.label).or_insert(0) += 1;
        }
    }

    let col_w = [76.0 * MM, 32.0 * MM, 32.0 * MM];
    let table_w = col_w[0] + col_w[1] + col_w[2];
    let row_h = 19.0;

    // Header row
    page.fill_rect(MARGIN_L, y, table_w, row_h, RAISED);
    page.stroke_rect(MARGIN_L, y, table_w, row_h, 0.35, RULE);
    page.text(MARGIN_L + 6.0, y + 5.5, Font::Bold, 8.0, INK_SEC, "VERDICT");
    page.text_center(MARGIN_L + col_w[0] + col_w[1] * 0.5, y + 5.5, Font::Bold, 8.0, INK_SEC, "FILES");
    page.text_center(
        MARGIN_L + col_w[0] + col_w[1] + col_w[2] * 0.5,
        y + 5.5,
        Font::Bold,
        8.0,
        INK_SEC,
        "PERCENTAGE",
    );
    y += row_h;

    let total = results.len();
    let ordered_tones = [TONE_OK, TONE_PROB, TONE_WARN, TONE_BAD, TONE_UNK];
    for tone in ordered_tones {
        let count = counts.get(tone.label).copied().unwrap_or(0);
        if count == 0 {
            continue;
        }
        let pct = if total > 0 {
            format!("{:.0} %", (count as f64) * 100.0 / (total as f64))
        } else {
            "0 %".to_string()
        };
        page.fill_rect(MARGIN_L, y, table_w, row_h, tone.bg);
        page.stroke_rect(MARGIN_L, y, table_w, row_h, 0.35, RULE);
        page.text(MARGIN_L + 6.0, y + 5.0, Font::Bold, 8.5, tone.text, tone.label);
        page.text_center(
            MARGIN_L + col_w[0] + col_w[1] * 0.5,
            y + 5.0,
            Font::Bold,
            8.5,
            tone.text,
            &count.to_string(),
        );
        page.text_center(
            MARGIN_L + col_w[0] + col_w[1] + col_w[2] * 0.5,
            y + 5.0,
            Font::Regular,
            8.5,
            tone.text,
            &pct,
        );
        y += row_h;
    }
    if errors > 0 {
        let pct = if total > 0 {
            format!("{:.0} %", (errors as f64) * 100.0 / (total as f64))
        } else {
            "0 %".to_string()
        };
        page.fill_rect(MARGIN_L, y, table_w, row_h, TONE_ERR.bg);
        page.stroke_rect(MARGIN_L, y, table_w, row_h, 0.35, RULE);
        page.text(MARGIN_L + 6.0, y + 5.0, Font::Bold, 8.5, TONE_ERR.text, TONE_ERR.label);
        page.text_center(
            MARGIN_L + col_w[0] + col_w[1] * 0.5,
            y + 5.0,
            Font::Bold,
            8.5,
            TONE_ERR.text,
            &errors.to_string(),
        );
        page.text_center(
            MARGIN_L + col_w[0] + col_w[1] + col_w[2] * 0.5,
            y + 5.0,
            Font::Regular,
            8.5,
            TONE_ERR.text,
            &pct,
        );
        y += row_h;
    }

    // TOTAL row
    page.fill_rect(MARGIN_L, y, table_w, row_h, RAISED);
    page.stroke_rect(MARGIN_L, y, table_w, row_h, 0.35, RULE);
    page.text(MARGIN_L + 6.0, y + 5.0, Font::Bold, 8.5, INK, "TOTAL");
    page.text_center(
        MARGIN_L + col_w[0] + col_w[1] * 0.5,
        y + 5.0,
        Font::Bold,
        8.5,
        INK,
        &total.to_string(),
    );
    page.text_center(
        MARGIN_L + col_w[0] + col_w[1] + col_w[2] * 0.5,
        y + 5.0,
        Font::Bold,
        8.5,
        INK,
        "100 %",
    );
    y += row_h + 16.0;

    let footer_limit = PAGE_H - MARGIN_B - 14.0;
    let methodology = "Each verdict combines deterministic forensic checks: STREAMINFO MD5 stream integrity, lapped-transform codec lattice inversion (MDCT/PQMF/CELT/WMA and HE-AAC SBR), AI/neural vocoder and spectral-folding detection, Hi-Res/DSD ultrasonic morphology, and 24/32-bit algebraic LSB audits. Offline AccurateRip CRCs are reported separately for CDDA tracks and do not affect the verdict. A track with a confirmed blocking defect never receives the top verdict.";
    for line in wrap_text(methodology, Font::Regular, 9.0, CONTENT_W) {
        if y + 12.5 > footer_limit {
            break;
        }
        page.text(MARGIN_L, y, Font::Regular, 9.0, INK_SEC, &line);
        y += 12.5;
    }

    page
}

fn build_track_pages(
    index: usize,
    total_tracks: usize,
    res: &Value,
    spec_image: Option<(usize, usize, usize)>, // (obj_id, px_w, px_h)
) -> Vec<PageBuilder> {
    let mut pages: Vec<PageBuilder> = Vec::new();
    let mut page = PageBuilder::new();
    let mut y = MARGIN_T;
    let footer_limit = PAGE_H - MARGIN_B - 14.0;

    let filename = res
        .get("archivo")
        .and_then(|v| v.as_str())
        .unwrap_or("?");
    let heading = truncate_to_width(
        &format!("{index} of {total_tracks}  ·  {filename}"),
        Font::Bold,
        12.0,
        CONTENT_W,
    );
    let cont_heading = truncate_to_width(
        &format!("{index} of {total_tracks}  ·  {filename} (continued)"),
        Font::Bold,
        11.0,
        CONTENT_W,
    );
    page.text(MARGIN_L, y, Font::Bold, 12.0, INK, &heading);
    y += 18.0;

    // Verdict badge
    let tone = verdict_tone(res);
    let badge_h = 22.0;
    page.fill_rect(MARGIN_L, y, CONTENT_W, badge_h, tone.bg);
    page.stroke_rect(MARGIN_L, y, CONTENT_W, badge_h, 0.7, tone.border);
    let badge_text = if has_error_message(res) {
        tone.label.to_string()
    } else if is_indeterminate_verdict(res) {
        format!("{}  ·  score —", tone.label)
    } else {
        format!("{}  ·  score {}", tone.label, fmt_pct(res.get("score")))
    };
    page.text_center(
        MARGIN_L + CONTENT_W * 0.5,
        y + 5.8,
        Font::Bold,
        10.5,
        tone.text,
        &badge_text,
    );
    y += badge_h + 10.0;

    if let Some(err_str) = res.get("error").and_then(|v| v.as_str()).filter(|s| !s.trim().is_empty()) {
        let mut err_lines = wrap_text(&format!("Could not analyze: {err_str}"), Font::Regular, 9.0, CONTENT_W);
        if err_lines.len() > 6 {
            err_lines.truncate(6);
            if let Some(last) = err_lines.last_mut() {
                *last = truncate_to_width(&format!("{last}..."), Font::Regular, 9.0, CONTENT_W);
            }
        }
        for line in err_lines {
            page.text(MARGIN_L, y, Font::Regular, 9.0, TONE_ERR.text, &line);
            y += 12.0;
        }
        y += 6.0;
    }

    // 4-column technical table (label, value, label, value)
    let meta = res.get("meta");
    let esp = res.get("esp");
    let bdi = res.get("bdi");
    let md5 = res.get("md5");
    let clip = res.get("clip");

    let mut pairs: Vec<(&'static str, String)> = Vec::with_capacity(14);
    let fmt_str = if let Some(m) = meta.filter(|v| v.is_object()) {
        format!(
            "{} · {} bits · {} ch",
            fmt_num(m.get("sample_rate"), " Hz", 0),
            m.get("bits_per_sample").and_then(|v| v.as_i64()).map(|b| b.to_string()).unwrap_or_else(|| "?".into()),
            m.get("canales").and_then(|v| v.as_i64()).map(|c| c.to_string()).unwrap_or_else(|| "?".into()),
        )
    } else {
        "—".to_string()
    };
    pairs.push(("Format", fmt_str));
    pairs.push(("Duration", fmt_num(meta.and_then(|m| m.get("duracion")), " s", 1)));

    let size_str = res
        .get("ruta")
        .and_then(|v| v.as_str())
        .and_then(|p| fs::metadata(normalize_path_fs(Path::new(p))).ok())
        .map(|m| format!("{:.1} MB", (m.len() as f64) / (1024.0 * 1024.0)))
        .unwrap_or_else(|| "—".to_string());
    pairs.push(("Size", size_str));

    let md5_str = match md5.and_then(|m| m.get("estado")).and_then(|v| v.as_str()) {
        Some("match") => "verified (match)",
        Some("mismatch") => "MISMATCH — file corrupt",
        Some("absent") => "no MD5 recorded",
        Some("unverifiable") => "not verifiable at bit depth",
        _ => "—",
    };
    pairs.push(("MD5 integrity", md5_str.to_string()));

    let clip_str = if let Some(c) = clip.filter(|v| v.is_object()) {
        if c.get("hay_clipping").and_then(|v| v.as_bool()).unwrap_or(false) {
            let runs = c.get("runs_clip").and_then(|v| v.as_i64()).unwrap_or(0);
            format!("{runs} clipping run(s) at 0 dBFS")
        } else {
            "no clipping".to_string()
        }
    } else {
        "—".to_string()
    };
    pairs.push(("Clipping", clip_str));
    pairs.push(("Dynamic range", fmt_num(res.get("dr"), " dB (est.)", 1)));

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
                _ => "—",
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
    } else {
        "not applicable (<= 16 bits)".to_string()
    };
    pairs.push(("LSB utilization", lsb_str));

    if esp.filter(|v| v.is_object()).is_none() {
        pairs.push(("Spectrum", "not evaluated".to_string()));
    } else if let Some(err) = esp
        .and_then(|e| e.get("error"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
    {
        pairs.push(("Spectrum", format!("not analyzed ({err})")));
    } else {
        pairs.push((
            "Spectral ceiling",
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
        pairs.push(("Spectral cut-off", cut_str));
        let ratio_str = if esp.and_then(|e| e.get("ratio_aplica")).and_then(|v| v.as_bool()).unwrap_or(false) {
            fmt_num(esp.and_then(|e| e.get("ratio")), "", 5)
        } else {
            "not applicable".to_string()
        };
        pairs.push(("High/mid ratio", ratio_str));
        pairs.push(("High-band var.", fmt_num(esp.and_then(|e| e.get("var_alta_db")), " dB²", 1)));
        pairs.push(("L-R separation", fmt_num(esp.and_then(|e| e.get("separacion_stereo")), "", 4)));
        pairs.push(("Nyquist", fmt_num(esp.and_then(|e| e.get("nyquist")), " Hz", 0)));
    }

    let lbl_w = 32.0 * MM;
    let val_w = 53.0 * MM;
    let row_h = 16.5;
    for chunk in pairs.chunks(2) {
        let (l1, v1) = &chunk[0];
        let (l2, v2) = if chunk.len() > 1 {
            (chunk[1].0, chunk[1].1.as_str())
        } else {
            ("", "")
        };
        let x0 = MARGIN_L;
        let x1 = x0 + lbl_w;
        let x2 = x1 + val_w;
        let x3 = x2 + lbl_w;

        page.fill_rect(x0, y, lbl_w, row_h, RAISED);
        page.fill_rect(x2, y, lbl_w, row_h, RAISED);
        page.stroke_rect(x0, y, lbl_w, row_h, 0.3, RULE);
        page.stroke_rect(x1, y, val_w, row_h, 0.3, RULE);
        page.stroke_rect(x2, y, lbl_w, row_h, 0.3, RULE);
        page.stroke_rect(x3, y, val_w, row_h, 0.3, RULE);

        page.text(x0 + 4.0, y + 4.2, Font::Regular, 8.0, INK_SEC, l1);
        page.text(
            x1 + 4.0,
            y + 4.2,
            Font::Regular,
            8.0,
            INK,
            &truncate_to_width(v1, Font::Regular, 8.0, val_w - 8.0),
        );
        if !l2.is_empty() {
            page.text(x2 + 4.0, y + 4.2, Font::Regular, 8.0, INK_SEC, l2);
            page.text(
                x3 + 4.0,
                y + 4.2,
                Font::Regular,
                8.0,
                INK,
                &truncate_to_width(v2, Font::Regular, 8.0, val_w - 8.0),
            );
        }
        y += row_h;
    }
    y += 12.0;

    let problems: Vec<String> = res
        .get("problemas")
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    let notes: Vec<String> = res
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

    // Helper that flows long bullet lists cleanly across continuation pages without ever
    // truncating issues or colliding with the page footer.
    let start_continuation = |pages: &mut Vec<PageBuilder>, page: &mut PageBuilder, y: &mut f64| {
        let finished = std::mem::replace(page, PageBuilder::new());
        pages.push(finished);
        *y = MARGIN_T;
        page.text(MARGIN_L, *y, Font::Bold, 11.0, INK_SEC, &cont_heading);
        *y += 18.0;
    };

    let draw_bullets = |pages: &mut Vec<PageBuilder>,
                        page: &mut PageBuilder,
                        y: &mut f64,
                        heading_lbl: &str,
                        items: &[String]| {
        if *y + 30.0 > footer_limit {
            start_continuation(pages, page, y);
        }
        page.text(MARGIN_L, *y, Font::Bold, 11.0, INK, heading_lbl);
        *y += 16.0;
        for item in items {
            let lines = wrap_text(item, Font::Regular, 8.8, CONTENT_W - 14.0);
            let item_h = (lines.len().max(1) as f64) * 11.8 + 1.5;
            if *y + item_h > footer_limit {
                start_continuation(pages, page, y);
                page.text(
                    MARGIN_L,
                    *y,
                    Font::Bold,
                    10.5,
                    INK,
                    &format!("{heading_lbl} (continued)"),
                );
                *y += 15.0;
            }
            for (li, line) in lines.iter().enumerate() {
                if *y + 11.8 > footer_limit {
                    start_continuation(pages, page, y);
                }
                if li == 0 {
                    page.text(MARGIN_L + 4.0, *y, Font::Bold, 8.8, INK_SEC, "•");
                }
                page.text(MARGIN_L + 12.0, *y, Font::Regular, 8.8, INK, line);
                *y += 11.8;
            }
            *y += 1.5;
        }
        *y += 6.0;
    };

    if !problems.is_empty() {
        draw_bullets(&mut pages, &mut page, &mut y, "Detected issues", &problems);
        if !notes.is_empty() {
            draw_bullets(&mut pages, &mut page, &mut y, "Technical notes", &notes);
        }
    } else if has_error_message(res) {
        if y + 36.0 > footer_limit {
            start_continuation(&mut pages, &mut page, &mut y);
        }
        page.text(MARGIN_L, y, Font::Bold, 11.0, INK, "Detected issues");
        y += 16.0;
        page.text(MARGIN_L, y, Font::Regular, 9.0, INK, "Not analyzed: no issues were evaluated.");
        y += 18.0;
    } else if !notes.is_empty() {
        draw_bullets(&mut pages, &mut page, &mut y, "Technical notes", &notes);
    } else {
        if y + 36.0 > footer_limit {
            start_continuation(&mut pages, &mut page, &mut y);
        }
        page.text(MARGIN_L, y, Font::Bold, 11.0, INK, "Technical notes");
        y += 16.0;
        let empty_msg = if is_indeterminate_verdict(res) {
            "Indeterminate: insufficient analyzable audio to issue a verdict."
        } else {
            "No issues detected."
        };
        page.text(MARGIN_L, y, Font::Regular, 9.0, INK, empty_msg);
        y += 18.0;
    }

    // Spectrogram section: flows to a continuation page when space below bullets is tight,
    // so the spectrogram is never omitted or clipped into the footer.
    let min_spec_block_h = if spec_image.is_some() { 16.0 + 36.0 * MM + 8.0 } else { 32.0 };
    if y + min_spec_block_h > footer_limit {
        start_continuation(&mut pages, &mut page, &mut y);
    }
    page.text(MARGIN_L, y, Font::Bold, 11.0, INK, "Spectrogram");
    y += 16.0;
    let max_avail_h = (footer_limit - y - 8.0).max(0.0);
    if let Some((img_obj_id, px_w, px_h)) = spec_image {
        let avail_h = max_avail_h.min(72.0 * MM);
        let max_w = CONTENT_W - 6.0;
        let aspect = (px_w as f64) / (px_h.max(1) as f64);
        let mut draw_w = max_w;
        let mut draw_h = draw_w / aspect;
        if draw_h > avail_h {
            draw_h = avail_h;
            draw_w = draw_h * aspect;
        }
        page.stroke_rect(MARGIN_L, y, draw_w + 6.0, draw_h + 6.0, 0.6, RULE);
        page.draw_image("ImSpec", img_obj_id, MARGIN_L + 3.0, y + 3.0, draw_w, draw_h);
    } else {
        page.text(
            MARGIN_L,
            y,
            Font::Regular,
            8.8,
            INK_SEC,
            "(no image: spectrogram unavailable for this track)",
        );
    }

    pages.push(page);
    pages
}

fn build_final_summary_pages(results: &[Value]) -> Vec<PageBuilder> {
    let col_w = [10.0 * MM, 64.0 * MM, 54.0 * MM, 20.0 * MM, 22.0 * MM];
    let table_w: f64 = col_w.iter().sum();
    let row_h = 17.5;
    let footer_limit = PAGE_H - MARGIN_B - 14.0;

    let mut pages = Vec::new();
    let mut cur_idx = 0usize;
    let mut page_offset = 0usize;

    while cur_idx < results.len() || pages.is_empty() {
        let mut page = PageBuilder::new();
        let mut y = MARGIN_T;
        let title = if page_offset == 0 {
            "Overall summary"
        } else {
            "Overall summary (continued)"
        };
        page.text(MARGIN_L, y, Font::Bold, 12.0, INK, title);
        y += 18.0;

        // Table header
        page.fill_rect(MARGIN_L, y, table_w, row_h, RAISED);
        let headers = ["#", "FILE", "VERDICT", "SCORE", "ISSUES"];
        let mut x = MARGIN_L;
        for (i, h_lbl) in headers.iter().enumerate() {
            page.stroke_rect(x, y, col_w[i], row_h, 0.3, RULE);
            if matches!(i, 0 | 3 | 4) {
                page.text_center(x + col_w[i] * 0.5, y + 4.8, Font::Bold, 8.0, INK_SEC, h_lbl);
            } else {
                page.text(x + 4.0, y + 4.8, Font::Bold, 8.0, INK_SEC, h_lbl);
            }
            x += col_w[i];
        }
        y += row_h;

        while cur_idx < results.len() && y + row_h <= footer_limit {
            let res = &results[cur_idx];
            let tone = verdict_tone(res);
            let fname = res.get("archivo").and_then(|v| v.as_str()).unwrap_or("?");
            let score = if has_error_message(res) || is_indeterminate_verdict(res) {
                "—".to_string()
            } else {
                fmt_pct(res.get("score"))
            };
            let issues = if has_error_message(res) {
                "—".to_string()
            } else {
                res.get("problemas")
                    .and_then(|v| v.as_array())
                    .map(|a| a.len().to_string())
                    .unwrap_or_else(|| "0".to_string())
            };

            let x0 = MARGIN_L;
            let x1 = x0 + col_w[0];
            let x2 = x1 + col_w[1];
            let x3 = x2 + col_w[2];
            let x4 = x3 + col_w[3];

            page.fill_rect(x2, y, col_w[2], row_h, tone.bg);
            page.stroke_rect(x0, y, col_w[0], row_h, 0.3, RULE);
            page.stroke_rect(x1, y, col_w[1], row_h, 0.3, RULE);
            page.stroke_rect(x2, y, col_w[2], row_h, 0.3, RULE);
            page.stroke_rect(x3, y, col_w[3], row_h, 0.3, RULE);
            page.stroke_rect(x4, y, col_w[4], row_h, 0.3, RULE);

            page.text_center(x0 + col_w[0] * 0.5, y + 4.5, Font::Regular, 8.0, INK, &(cur_idx + 1).to_string());
            page.text(
                x1 + 4.0,
                y + 4.5,
                Font::Regular,
                8.0,
                INK,
                &truncate_to_width(fname, Font::Regular, 8.0, col_w[1] - 8.0),
            );
            page.text(
                x2 + 4.0,
                y + 4.5,
                Font::Bold,
                7.8,
                tone.text,
                &truncate_to_width(tone.label, Font::Bold, 7.8, col_w[2] - 8.0),
            );
            page.text_center(x3 + col_w[3] * 0.5, y + 4.5, Font::Regular, 8.0, INK, &score);
            page.text_center(x4 + col_w[4] * 0.5, y + 4.5, Font::Regular, 8.0, INK, &issues);

            y += row_h;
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
    let info_id = doc.add_object(
        format!(
            "<< /Title (FLAC verification report) /Author (FLAC VERIFIER) \
             /Creator (FLAC VERIFIER Pure-Rust PDF 1.4 Engine {ENGINE_VERSION}) \
             /Subject (Verification of {} file(s)) >>",
            ordered.len()
        )
        .into_bytes(),
    );

    let is_single_track = analyzed_path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("flac"))
        || normalize_path_fs(analyzed_path).is_file();
    let mut built_pages: Vec<PageBuilder> = Vec::with_capacity(ordered.len() + 3);
    built_pages.push(build_cover_page(&cover_target_label, is_single_track, &ordered));

    for (idx, res) in ordered.iter().enumerate() {
        if is_cancelled() {
            return PdfReportOutcome {
                ok: false,
                ruta: None,
                paginas: 0,
                error: Some("PDF report generation cancelled".to_string()),
            };
        }
        let has_err = has_error_message(res);
        let spec_info = if has_err {
            None
        } else {
            let supplied = grid_provider(res);
            if is_cancelled() {
                return PdfReportOutcome {
                    ok: false,
                    ruta: None,
                    paginas: 0,
                    error: Some("PDF report generation cancelled".to_string()),
                };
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
                return PdfReportOutcome {
                    ok: false,
                    ruta: None,
                    paginas: 0,
                    error: Some("PDF report generation cancelled".to_string()),
                };
            }
            if let Some(grid) = grid_opt {
                let rendered = render_spectrogram_rgb(&grid, Some(res));
                match doc.add_rgb_image(&rendered) {
                    Ok(obj_id) => Some((obj_id, rendered.width, rendered.height)),
                    Err(_) => None,
                }
            } else {
                None
            }
        };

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
        let xobj_dict = if pb.images.is_empty() {
            String::new()
        } else {
            let entries: Vec<String> = pb
                .images
                .iter()
                .map(|(name, id)| format!("/{name} {id} 0 R"))
                .collect();
            format!(" /XObject << {} >>", entries.join(" "))
        };
        let page_body = format!(
            "<< /Type /Page /Parent {pages_id} 0 R /MediaBox [0 0 {PAGE_W:.2} {PAGE_H:.2}] \
             /Resources << /Font << /F1 {f1_id} 0 R /F2 {f2_id} 0 R >>{xobj_dict} >> \
             /Contents {stream_id} 0 R >>"
        );
        page_obj_ids.push(doc.add_object(page_body.into_bytes()));
    }

    let kids: Vec<String> = page_obj_ids.iter().map(|id| format!("{id} 0 R")).collect();
    doc.set_object(
        pages_id,
        format!(
            "<< /Type /Pages /Kids [{}] /Count {} >>",
            kids.join(" "),
            page_obj_ids.len()
        )
        .into_bytes(),
    );
    doc.set_object(
        catalog_id,
        format!("<< /Type /Catalog /Pages {pages_id} 0 R >>").into_bytes(),
    );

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
}
