// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 FLAC VERIFIER Contributors
//! Pure-Rust Magma spectrogram rasterizer and minimal PNG encoder.
//!
//! Renders crisp Spek-style spectrograms (Magma LUT, kHz frequency axis,
//! `mm:ss` time axis, `-130..0 dB` colorbar, and Engine 17.6 forensic markers)
//! directly from a `SpectrogramGrid` into an RGB buffer (for zero-overhead PDF
//! 1.4 `/FlateDecode` image embedding) or a standalone PNG file (`--png`).

use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use flate2::write::ZlibEncoder;
use flate2::Compression;
use serde_json::Value;

use crate::spectrogram::{
    compute_spectrogram_grid_file, SpectrogramGrid, DEFAULT_GRID_HEIGHT, DEFAULT_GRID_WIDTH,
};

const MAGMA_STOPS: [(f64, [f64; 3]); 6] = [
    (0.00, [8.0, 8.0, 14.0]),
    (0.22, [34.0, 17.0, 68.0]),
    (0.45, [108.0, 30.0, 108.0]),
    (0.68, [196.0, 62.0, 86.0]),
    (0.86, [244.0, 144.0, 72.0]),
    (1.00, [252.0, 238.0, 176.0]),
];

/// Rendered RGB24 spectrogram canvas ready for PNG encoding or PDF embedding.
#[derive(Debug, Clone)]
pub struct RenderedSpectrogram {
    pub width: usize,
    pub height: usize,
    /// Packed `R, G, B` bytes in top-to-bottom row-major order (`width * height * 3`).
    pub rgb: Vec<u8>,
}

/// Builds the 256-entry RGB Magma lookup table matching `ui_v3/spectrogram.js`.
pub fn build_magma_lut() -> [[u8; 3]; 256] {
    let mut lut = [[0u8; 3]; 256];
    for (i, slot) in lut.iter_mut().enumerate() {
        let v = (i as f64) / 255.0;
        let mut rgb = [252u8, 238u8, 176u8];
        for s in 1..MAGMA_STOPS.len() {
            if v <= MAGMA_STOPS[s].0 {
                let (p0, a) = MAGMA_STOPS[s - 1];
                let (p1, b) = MAGMA_STOPS[s];
                let t = (v - p0) / (p1 - p0);
                rgb = [
                    (a[0] + (b[0] - a[0]) * t).round().clamp(0.0, 255.0) as u8,
                    (a[1] + (b[1] - a[1]) * t).round().clamp(0.0, 255.0) as u8,
                    (a[2] + (b[2] - a[2]) * t).round().clamp(0.0, 255.0) as u8,
                ];
                break;
            }
        }
        *slot = rgb;
    }
    lut
}

fn cached_magma_lut() -> &'static [[u8; 3]; 256] {
    static LUT: OnceLock<[[u8; 3]; 256]> = OnceLock::new();
    LUT.get_or_init(build_magma_lut)
}

#[derive(Debug, Clone)]
struct ForensicOverlayMarker {
    freq_hz: f64,
    label: String,
    color: [u8; 3],
}

fn extract_overlay_markers(result: Option<&Value>, nyquist_hz: f64) -> Vec<ForensicOverlayMarker> {
    let Some(res) = result.filter(|v| v.is_object()) else {
        return Vec::new();
    };
    let esp = res.get("esp");
    let esp_map = esp.and_then(|v| v.as_object());
    let b_opt = |k: &str| esp.and_then(|s| s.get(k)).and_then(|v| v.as_bool()).unwrap_or(false);
    let f_opt = |k: &str| esp.and_then(|s| s.get(k)).and_then(|v| v.as_f64()).unwrap_or(0.0);

    let mut markers = Vec::new();

    if b_opt("muro_brickwall_nyquist") {
        let freq = {
            let t = f_opt("techo_hz");
            if t > 0.0 { t } else { 22050.0 }
        };
        let grad = f_opt("gradiente_nyquist_db_khz");
        let label = if grad > 0.0 {
            format!("Brickwall {:.1} kHz (-{:.1} dB/kHz)", freq / 1000.0, grad)
        } else {
            format!("Brickwall {:.1} kHz", freq / 1000.0)
        };
        markers.push(ForensicOverlayMarker {
            freq_hz: freq,
            label,
            color: [110, 224, 255],
        });
    }

    if b_opt("mdct_lattice_detected") {
        let fam = esp
            .and_then(|s| s.get("mdct_lattice_family"))
            .and_then(|v| v.as_str())
            .unwrap_or("MDCT");
        let snr = f_opt("mdct_lattice_snr");
        let freq = {
            let fc = f_opt("frecuencia_corte");
            let th = f_opt("techo_hz");
            if fc > 0.0 {
                fc
            } else if th > 0.0 {
                th
            } else {
                nyquist_hz * 0.8
            }
        };
        let label = if snr > 0.0 {
            format!("{fam} ({snr:.1} sigma)")
        } else {
            fam.to_string()
        };
        markers.push(ForensicOverlayMarker {
            freq_hz: freq,
            label,
            color: [255, 118, 134],
        });
    } else if b_opt("corte_artificial")
        && !b_opt("rolloff_analogico_genuino")
        && !b_opt("es_transferencia_dsd")
    {
        let fc = {
            let a = f_opt("frecuencia_corte");
            if a > 0.0 { a } else { f_opt("techo_hz") }
        };
        if fc > 0.0 {
            markers.push(ForensicOverlayMarker {
                freq_hz: fc,
                label: format!("Cut-off {:.2} kHz", fc / 1000.0),
                color: [120, 218, 255],
            });
        }
    }

    if b_opt("sbr_qmf_detectado") {
        let z_sbr = f_opt("sbr_qmf_z");
        let freq = {
            let fc = f_opt("frecuencia_corte");
            if fc > 4000.0 && fc < nyquist_hz {
                fc
            } else {
                11_500.0_f64.min(nyquist_hz * 0.65)
            }
        };
        let label = if z_sbr > 0.0 {
            format!("HE-AAC SBR ({z_sbr:.1} sigma)")
        } else {
            "HE-AAC SBR replication".to_string()
        };
        markers.push(ForensicOverlayMarker {
            freq_hz: freq,
            label,
            color: [255, 196, 92],
        });
    }

    if b_opt("sospecha_corte_opus_20k")
        && !b_opt("es_transferencia_dsd")
        && !b_opt("rolloff_analogico_genuino")
    {
        let has_opus_code = esp
            .and_then(|s| s.get("finding_codes"))
            .and_then(|v| v.as_array())
            .is_some_and(|arr| arr.iter().any(|c| c.as_str() == Some("opus_20k_cutoff")));
        let convicted_lossy = res.get("album_coherence_action").and_then(|v| v.as_str())
            == Some("convicted_lossy");
        let corroborated = has_opus_code
            || convicted_lossy
            || esp_map.is_some_and(|m| {
                let (_, other, sub) = crate::verdict::opus_corroboration_flags(m);
                other || sub
            });
        if corroborated {
            let is_celt = esp_map.is_some_and(|m| {
                crate::verdict::has_celt_opus_signature(m)
                    && !crate::verdict::has_non_opus_codec_signature(m)
            });
            markers.push(ForensicOverlayMarker {
                freq_hz: 20_000.0,
                label: if is_celt {
                    "Opus 20.0 kHz cut-off".to_string()
                } else {
                    "20.0 kHz codec shelf".to_string()
                },
                color: [255, 118, 134],
            });
        }
    }

    if b_opt("neural_vocoder_detected") {
        let spacing = {
            let v = f_opt("vocoder_comb_spacing_hz");
            if v > 0.0 { v } else { 1200.0 }
        };
        let z_val = f_opt("vocoder_hf_comb_z");
        let freq = if nyquist_hz > 0.0 {
            (nyquist_hz * 0.5).min((spacing * 10.0).max(4000.0))
        } else {
            12_000.0
        };
        let label = if z_val > 0.0 {
            format!("Neural comb {spacing:.0} Hz ({z_val:.1} sigma)")
        } else {
            format!("Neural comb {spacing:.0} Hz")
        };
        markers.push(ForensicOverlayMarker {
            freq_hz: freq,
            label,
            color: [255, 118, 134],
        });
    }

    if esp_map.is_some_and(crate::verdict::has_confirmed_spectral_folding) {
        let pivot = f_opt("spectral_folding_pivot_hz");
        let freq = if pivot > 0.0 {
            pivot
        } else {
            let f = f_opt("techo_hz");
            if f > 0.0 { f } else { nyquist_hz * 0.68 }
        };
        let label = if pivot > 0.0 {
            format!("Spectral folding {:.2} kHz", pivot / 1000.0)
        } else {
            "Spectral folding BWE".to_string()
        };
        markers.push(ForensicOverlayMarker {
            freq_hz: freq,
            label,
            color: [255, 196, 92],
        });
    }

    if b_opt("es_transferencia_dsd") {
        let freq = {
            let f = f_opt("techo_hz");
            if f > 0.0 { f } else { 22000.0 }
        };
        markers.push(ForensicOverlayMarker {
            freq_hz: freq,
            label: "DSD noise shaping".to_string(),
            color: [134, 232, 178],
        });
    }

    markers
        .into_iter()
        .filter(|m| m.freq_hz.is_finite() && m.freq_hz > 0.0 && m.freq_hz < nyquist_hz)
        .take(4)
        .collect()
}

// ─── Minimal 5x7 ASCII bitmap font for crisp PNG axes ────────────────────────

fn glyph_5x7(ch: char) -> [u8; 7] {
    match ch {
        '0' => [0x0E, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0E],
        '1' => [0x04, 0x0C, 0x04, 0x04, 0x04, 0x04, 0x0E],
        '2' => [0x0E, 0x11, 0x01, 0x02, 0x04, 0x08, 0x1F],
        '3' => [0x1F, 0x02, 0x04, 0x02, 0x01, 0x11, 0x0E],
        '4' => [0x02, 0x06, 0x0A, 0x12, 0x1F, 0x02, 0x02],
        '5' => [0x1F, 0x10, 0x1E, 0x01, 0x01, 0x11, 0x0E],
        '6' => [0x06, 0x08, 0x10, 0x1E, 0x11, 0x11, 0x0E],
        '7' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08],
        '8' => [0x0E, 0x11, 0x11, 0x0E, 0x11, 0x11, 0x0E],
        '9' => [0x0E, 0x11, 0x11, 0x0F, 0x01, 0x02, 0x0C],
        'A' | 'a' => [0x0E, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'B' => [0x1E, 0x11, 0x11, 0x1E, 0x11, 0x11, 0x1E],
        'b' => [0x10, 0x10, 0x1E, 0x11, 0x11, 0x11, 0x1E],
        'C' | 'c' => [0x0E, 0x11, 0x10, 0x10, 0x10, 0x11, 0x0E],
        'D' => [0x1C, 0x12, 0x11, 0x11, 0x11, 0x12, 0x1C],
        'd' => [0x01, 0x01, 0x0F, 0x11, 0x11, 0x11, 0x0F],
        'E' | 'e' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x1F],
        'F' | 'f' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x10],
        'G' | 'g' => [0x0E, 0x11, 0x10, 0x17, 0x11, 0x11, 0x0F],
        'H' => [0x11, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'h' => [0x10, 0x10, 0x1E, 0x11, 0x11, 0x11, 0x11],
        'I' | 'i' => [0x0E, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0E],
        'J' | 'j' => [0x07, 0x02, 0x02, 0x02, 0x02, 0x12, 0x0C],
        'K' => [0x11, 0x12, 0x14, 0x18, 0x14, 0x12, 0x11],
        'k' => [0x10, 0x10, 0x12, 0x14, 0x18, 0x14, 0x12],
        'L' | 'l' => [0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x1F],
        'M' | 'm' => [0x11, 0x1B, 0x15, 0x15, 0x11, 0x11, 0x11],
        'N' | 'n' => [0x11, 0x19, 0x15, 0x13, 0x11, 0x11, 0x11],
        'O' | 'o' => [0x0E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'P' | 'p' => [0x1E, 0x11, 0x11, 0x1E, 0x10, 0x10, 0x10],
        'Q' | 'q' => [0x0E, 0x11, 0x11, 0x11, 0x15, 0x12, 0x0D],
        'R' | 'r' => [0x1E, 0x11, 0x11, 0x1E, 0x14, 0x12, 0x11],
        'S' | 's' => [0x0F, 0x10, 0x10, 0x0E, 0x01, 0x01, 0x1E],
        'T' | 't' => [0x1F, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
        'U' | 'u' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'V' | 'v' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x0A, 0x04],
        'W' | 'w' => [0x11, 0x11, 0x11, 0x15, 0x15, 0x1B, 0x11],
        'X' | 'x' => [0x11, 0x11, 0x0A, 0x04, 0x0A, 0x11, 0x11],
        'Y' | 'y' => [0x11, 0x11, 0x0A, 0x04, 0x04, 0x04, 0x04],
        'Z' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x10, 0x1F],
        'z' => [0x00, 0x00, 0x1F, 0x02, 0x04, 0x08, 0x1F],
        '-' => [0x00, 0x00, 0x00, 0x1F, 0x00, 0x00, 0x00],
        '.' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x0C, 0x0C],
        ':' => [0x00, 0x0C, 0x0C, 0x00, 0x0C, 0x0C, 0x00],
        '/' => [0x01, 0x02, 0x02, 0x04, 0x08, 0x08, 0x10],
        '(' => [0x02, 0x04, 0x08, 0x08, 0x08, 0x04, 0x02],
        ')' => [0x08, 0x04, 0x02, 0x02, 0x02, 0x04, 0x08],
        '%' => [0x19, 0x1A, 0x02, 0x04, 0x08, 0x0B, 0x13],
        '_' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x1F],
        _ => [0x00; 7],
    }
}

struct Canvas {
    w: usize,
    h: usize,
    rgb: Vec<u8>,
}

impl Canvas {
    fn new(w: usize, h: usize, bg: [u8; 3]) -> Self {
        let safe_w = w.clamp(1, 8192);
        let safe_h = h.clamp(1, 8192);
        let len = safe_w
            .checked_mul(safe_h)
            .and_then(|px| px.checked_mul(3))
            .expect("canvas dimensions within safe bounds");
        let mut rgb = vec![0u8; len];
        for px in rgb.as_chunks_mut::<3>().0 {
            px.copy_from_slice(&bg);
        }
        Self {
            w: safe_w,
            h: safe_h,
            rgb,
        }
    }

    #[inline]
    fn set_px(&mut self, x: isize, y: isize, c: [u8; 3]) {
        if x < 0 || y < 0 {
            return;
        }
        let (ux, uy) = (x as usize, y as usize);
        if ux >= self.w || uy >= self.h {
            return;
        }
        let idx = (uy * self.w + ux) * 3;
        self.rgb[idx] = c[0];
        self.rgb[idx + 1] = c[1];
        self.rgb[idx + 2] = c[2];
    }

    #[inline]
    fn blend_px(&mut self, x: isize, y: isize, c: [u8; 3], alpha: f32) {
        if x < 0 || y < 0 {
            return;
        }
        let (ux, uy) = (x as usize, y as usize);
        if ux >= self.w || uy >= self.h {
            return;
        }
        let idx = (uy * self.w + ux) * 3;
        let inv = 1.0 - alpha;
        self.rgb[idx] = (self.rgb[idx] as f32 * inv + c[0] as f32 * alpha).round() as u8;
        self.rgb[idx + 1] = (self.rgb[idx + 1] as f32 * inv + c[1] as f32 * alpha).round() as u8;
        self.rgb[idx + 2] = (self.rgb[idx + 2] as f32 * inv + c[2] as f32 * alpha).round() as u8;
    }

    fn fill_rect(&mut self, x: usize, y: usize, w: usize, h: usize, c: [u8; 3]) {
        let x1 = (x + w).min(self.w);
        let y1 = (y + h).min(self.h);
        for py in y..y1 {
            for px in x..x1 {
                let idx = (py * self.w + px) * 3;
                self.rgb[idx] = c[0];
                self.rgb[idx + 1] = c[1];
                self.rgb[idx + 2] = c[2];
            }
        }
    }

    fn stroke_rect(&mut self, x: usize, y: usize, w: usize, h: usize, c: [u8; 3]) {
        if w == 0 || h == 0 {
            return;
        }
        let x1 = x + w - 1;
        let y1 = y + h - 1;
        for px in x..=x1 {
            self.set_px(px as isize, y as isize, c);
            self.set_px(px as isize, y1 as isize, c);
        }
        for py in y..=y1 {
            self.set_px(x as isize, py as isize, c);
            self.set_px(x1 as isize, py as isize, c);
        }
    }

    fn draw_text(&mut self, x: isize, y: isize, text: &str, c: [u8; 3]) {
        let mut cursor = x;
        for ch in text.chars() {
            let bits = glyph_5x7(ch);
            for (row, &mask) in bits.iter().enumerate() {
                for col in 0..5 {
                    if (mask & (1 << (4 - col))) != 0 {
                        self.set_px(cursor + col as isize, y + row as isize, c);
                    }
                }
            }
            cursor += 6;
        }
    }

    fn draw_text_right(&mut self, right_x: isize, y: isize, text: &str, c: [u8; 3]) {
        let width = (text.chars().count() as isize) * 6 - 1;
        self.draw_text(right_x - width, y, text, c);
    }

    fn draw_text_center(&mut self, center_x: isize, y: isize, text: &str, c: [u8; 3]) {
        let width = (text.chars().count() as isize) * 6 - 1;
        self.draw_text(center_x - width / 2, y, text, c);
    }
}

fn format_clock(seconds: f64) -> String {
    let s = seconds.max(0.0).round() as u64;
    format!("{:02}:{:02}", s / 60, s % 60)
}

fn nice_khz_step(nyq_khz: f64) -> f64 {
    if nyq_khz <= 26.0 {
        4.0
    } else if nyq_khz <= 55.0 {
        10.0
    } else {
        20.0
    }
}

/// Renders a `SpectrogramGrid` into a crisp Spek-style RGB24 canvas (`852 x 372`).
pub fn render_spectrogram_rgb(
    grid: &SpectrogramGrid,
    result: Option<&Value>,
) -> RenderedSpectrogram {
    let lut = cached_magma_lut();
    let gw = grid.width.clamp(1, 4096);
    let gh = grid.height.clamp(1, 4096);

    let pad_l = 58usize;
    let pad_r = 74usize;
    let pad_t = 16usize;
    let pad_b = 30usize;
    let total_w = pad_l + gw + pad_r;
    let total_h = pad_t + gh + pad_b;

    let bg = [13u8, 15u8, 18u8];
    let border = [52u8, 58u8, 68u8];
    let text_col = [184u8, 192u8, 204u8];
    let grid_col = [255u8, 255u8, 255u8];

    let mut canvas = Canvas::new(total_w, total_h, bg);

    // 1. Copy flipped Magma spectrogram into the plot area (high freq at y = pad_t).
    // Use the caller's real row stride (`grid.width`) when `grid.width > 0` so oversized
    // grids (> 4096 cols) crop cleanly instead of skewing scanlines.
    let src_stride = grid.width.max(1);
    let grid_len = grid.grid_bytes.len();
    for y in 0..gh {
        let src_row = (gh - 1 - y).saturating_mul(src_stride);
        let dst_start = ((pad_t + y) * total_w + pad_l) * 3;
        let dst_row = &mut canvas.rgb[dst_start..dst_start + gw * 3];
        if src_row.saturating_add(gw) <= grid_len {
            let src = &grid.grid_bytes[src_row..src_row + gw];
            let (src_chunks, src_rem) = src.as_chunks::<4>();
            let (dst_chunks, dst_rem) = dst_row.as_chunks_mut::<12>();
            for (sc, dc) in src_chunks.iter().zip(dst_chunks.iter_mut()) {
                let c0 = lut[sc[0] as usize];
                let c1 = lut[sc[1] as usize];
                let c2 = lut[sc[2] as usize];
                let c3 = lut[sc[3] as usize];
                dc[0..3].copy_from_slice(&c0);
                dc[3..6].copy_from_slice(&c1);
                dc[6..9].copy_from_slice(&c2);
                dc[9..12].copy_from_slice(&c3);
            }
            for (s, dc) in src_rem.iter().zip(dst_rem.as_chunks_mut::<3>().0.iter_mut()) {
                dc.copy_from_slice(&lut[*s as usize]);
            }
        } else {
            for (x, dc) in dst_row.as_chunks_mut::<3>().0.iter_mut().enumerate() {
                let val = grid
                    .grid_bytes
                    .get(src_row.saturating_add(x))
                    .copied()
                    .unwrap_or(0);
                dc.copy_from_slice(&lut[val as usize]);
            }
        }
    }

    // 2. Frequency Y-axis ticks & subtle horizontal gridlines.
    let nyq_hz = if grid.nyquist_hz.is_finite() && grid.nyquist_hz > 1.0 {
        grid.nyquist_hz.min(1_000_000.0)
    } else {
        22_050.0
    };
    let nyq_khz = nyq_hz / 1000.0;
    let step_khz = nice_khz_step(nyq_khz).max(1.0);
    let mut k = 0.0;
    while k <= nyq_khz + 1e-6 {
        let frac = (k / nyq_khz).clamp(0.0, 1.0);
        let py = pad_t + ((1.0 - frac) * (gh.saturating_sub(1) as f64)).round() as usize;
        if k > 0.0 && k < nyq_khz - 0.5 {
            for px in pad_l..(pad_l + gw) {
                canvas.blend_px(px as isize, py as isize, grid_col, 0.08);
            }
        }
        for tx in (pad_l.saturating_sub(4))..pad_l {
            canvas.set_px(tx as isize, py as isize, border);
        }
        let lbl = format!("{} kHz", k.round() as u32);
        canvas.draw_text_right((pad_l - 7) as isize, (py as isize) - 3, &lbl, text_col);
        k += step_khz;
    }
    // Top Nyquist label if it wasn't right on the last tick.
    let top_lbl = if (nyq_khz - nyq_khz.round()).abs() < 0.05 {
        format!("{} kHz", nyq_khz.round() as u32)
    } else {
        format!("{nyq_khz:.1} k")
    };
    if nyq_khz - (k - step_khz) > step_khz * 0.35 {
        canvas.draw_text_right((pad_l - 7) as isize, (pad_t as isize) - 3, &top_lbl, text_col);
    }

    // 3. Time X-axis ticks & subtle vertical gridlines.
    let dur = if grid.duration_s.is_finite() && grid.duration_s > 0.0 {
        grid.duration_s
    } else {
        0.0
    };
    let x_ticks = 6usize;
    for i in 0..=x_ticks {
        let frac = (i as f64) / (x_ticks as f64);
        let px = pad_l + (frac * (gw.saturating_sub(1) as f64)).round() as usize;
        if i > 0 && i < x_ticks {
            for py in pad_t..(pad_t + gh) {
                canvas.blend_px(px as isize, py as isize, grid_col, 0.08);
            }
        }
        for ty in (pad_t + gh)..(pad_t + gh + 4) {
            canvas.set_px(px as isize, ty as isize, border);
        }
        let clk = format_clock(dur * frac);
        canvas.draw_text_center(px as isize, (pad_t + gh + 8) as isize, &clk, text_col);
    }

    // 4. Right-hand Magma dBFS color bar (`0 dB` .. `-130 dB`).
    let bar_x = pad_l + gw + 14;
    let bar_w = 12usize;
    for y in 0..gh {
        let u8_idx = (((gh - 1 - y) * 255) / gh.saturating_sub(1).max(1)).min(255);
        let c = lut[u8_idx];
        for bx in 0..bar_w {
            canvas.set_px((bar_x + bx) as isize, (pad_t + y) as isize, c);
        }
    }
    canvas.stroke_rect(bar_x, pad_t, bar_w, gh, border);
    let min_db = grid.min_db as f64;
    let max_db = grid.max_db as f64;
    for &db_val in &[0.0f64, -30.0, -60.0, -90.0, -130.0] {
        let frac = ((db_val - min_db) / (max_db - min_db).max(1.0)).clamp(0.0, 1.0);
        let py = pad_t + ((1.0 - frac) * (gh.saturating_sub(1) as f64)).round() as usize;
        let lbl = format!("{} dB", db_val.round() as i32);
        canvas.draw_text((bar_x + bar_w + 5) as isize, (py as isize) - 3, &lbl, text_col);
    }

    // 5. Forensic horizontal markers (dashed lines + dark pill label).
    let markers = extract_overlay_markers(result, nyq_hz);
    let mut occupied_label_ys: Vec<isize> = Vec::new();
    for marker in markers {
        let frac = (marker.freq_hz / nyq_hz).clamp(0.0, 1.0);
        let py = pad_t + ((1.0 - frac) * (gh.saturating_sub(1) as f64)).round() as usize;
        for px in pad_l..(pad_l + gw) {
            if ((px - pad_l) / 5).is_multiple_of(2) {
                canvas.set_px(px as isize, py as isize, marker.color);
            }
        }
        let text_w = (marker.label.chars().count() * 6).saturating_sub(1);
        let box_w = text_w + 10;
        let box_h = 13usize;
        if gh > box_h + 6 && gw > box_w + 10 {
            let box_x = (pad_l + gw).saturating_sub(box_w + 8);
            let mut box_y = (py as isize) - 16;
            if box_y < (pad_t as isize) + 2 {
                box_y = (py as isize) + 4;
            }
            for &prev_y in &occupied_label_ys {
                if (box_y - prev_y).abs() < 15 {
                    box_y = prev_y - 16;
                }
            }
            let min_y = (pad_t as isize) + 2;
            let max_y = (pad_t + gh - box_h - 2) as isize;
            let clamped_y = box_y.clamp(min_y, max_y) as usize;
            occupied_label_ys.push(clamped_y as isize);

            canvas.fill_rect(box_x, clamped_y, box_w, box_h, [12, 16, 22]);
            canvas.stroke_rect(box_x, clamped_y, box_w, box_h, marker.color);
            canvas.draw_text(
                (box_x + 5) as isize,
                (clamped_y + 3) as isize,
                &marker.label,
                [238, 244, 250],
            );
        }
    }

    // 6. Plot frame border.
    canvas.stroke_rect(pad_l, pad_t, gw, gh, border);

    RenderedSpectrogram {
        width: total_w,
        height: total_h,
        rgb: canvas.rgb,
    }
}

// ─── Minimal pure-Rust PNG encoder (RGB24 + Sub filter + zlib IDAT) ──────────

const CRC32_SLICE8_TABLES: [[u32; 256]; 8] = {
    let mut tables = [[0u32; 256]; 8];
    let mut i = 0usize;
    while i < 256 {
        let mut crc = i as u32;
        let mut b = 0;
        while b < 8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
            b += 1;
        }
        tables[0][i] = crc;
        i += 1;
    }
    let mut t = 1usize;
    while t < 8 {
        let mut i = 0usize;
        while i < 256 {
            let prev = tables[t - 1][i];
            tables[t][i] = tables[0][(prev & 0xFF) as usize] ^ (prev >> 8);
            i += 1;
        }
        t += 1;
    }
    tables
};

#[inline]
fn crc32_ieee(bytes: &[u8]) -> u32 {
    let mut crc: u32 = 0xFFFF_FFFF;
    let (chunks, remainder) = bytes.as_chunks::<8>();
    for chunk in chunks {
        let lo = u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]) ^ crc;
        let hi = u32::from_le_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]);
        crc = CRC32_SLICE8_TABLES[7][(lo & 0xFF) as usize]
            ^ CRC32_SLICE8_TABLES[6][((lo >> 8) & 0xFF) as usize]
            ^ CRC32_SLICE8_TABLES[5][((lo >> 16) & 0xFF) as usize]
            ^ CRC32_SLICE8_TABLES[4][((lo >> 24) & 0xFF) as usize]
            ^ CRC32_SLICE8_TABLES[3][(hi & 0xFF) as usize]
            ^ CRC32_SLICE8_TABLES[2][((hi >> 8) & 0xFF) as usize]
            ^ CRC32_SLICE8_TABLES[1][((hi >> 16) & 0xFF) as usize]
            ^ CRC32_SLICE8_TABLES[0][((hi >> 24) & 0xFF) as usize];
    }
    for &b in remainder {
        crc = CRC32_SLICE8_TABLES[0][((crc ^ (b as u32)) & 0xFF) as usize] ^ (crc >> 8);
    }
    !crc
}

#[inline]
fn png_sub_filter_row(src: &[u8], row_buf: &mut [u8]) {
    let stride = src.len();
    if stride == 0 {
        return;
    }
    debug_assert!(stride >= 3 && row_buf.len() > stride);
    row_buf[0] = 1; // Sub filter
    row_buf[1] = src[0];
    row_buf[2] = src[1];
    row_buf[3] = src[2];
    let tail_len = stride - 3;
    if tail_len == 0 {
        return;
    }
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    if tail_len >= 32 && crate::fft::cpu_has_avx2_fma() {
        // SAFETY: `src.len() == stride`, `row_buf.len() >= stride + 1`, and runtime `avx2` verified.
        unsafe {
            png_sub_filter_tail_avx2(src, row_buf);
        }
        return;
    }
    #[cfg(target_arch = "aarch64")]
    if tail_len >= 16 && crate::fft::cpu_has_neon() {
        // SAFETY: `src.len() == stride`, `row_buf.len() >= stride + 1`, and runtime `neon` verified.
        unsafe {
            png_sub_filter_tail_neon(src, row_buf);
        }
        return;
    }
    #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
    if tail_len >= 16 {
        // SAFETY: `src.len() == stride`, `row_buf.len() >= stride + 1`, and `simd128` active.
        unsafe {
            png_sub_filter_tail_wasm_simd128(src, row_buf);
        }
        return;
    }
    png_sub_filter_tail_scalar(src, row_buf);
}

#[inline]
fn png_sub_filter_tail_scalar(src: &[u8], row_buf: &mut [u8]) {
    for i in 3..src.len() {
        row_buf[i + 1] = src[i].wrapping_sub(src[i - 3]);
    }
}

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
#[target_feature(enable = "avx2")]
unsafe fn png_sub_filter_tail_avx2(src: &[u8], row_buf: &mut [u8]) {
    #[cfg(target_arch = "x86")]
    use std::arch::x86::*;
    #[cfg(target_arch = "x86_64")]
    use std::arch::x86_64::*;

    let stride = src.len();
    assert!(stride >= 3 && row_buf.len() > stride);
    let sp = src.as_ptr();
    let dp = row_buf.as_mut_ptr();
    let mut i = 3usize;
    while i + 32 <= stride {
        let cur = _mm256_loadu_si256(sp.add(i) as *const __m256i);
        let prev = _mm256_loadu_si256(sp.add(i - 3) as *const __m256i);
        _mm256_storeu_si256(dp.add(i + 1) as *mut __m256i, _mm256_sub_epi8(cur, prev));
        i += 32;
    }
    while i < stride {
        *dp.add(i + 1) = (*sp.add(i)).wrapping_sub(*sp.add(i - 3));
        i += 1;
    }
}

#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "neon")]
unsafe fn png_sub_filter_tail_neon(src: &[u8], row_buf: &mut [u8]) {
    use std::arch::aarch64::*;
    let stride = src.len();
    assert!(stride >= 3 && row_buf.len() > stride);
    let sp = src.as_ptr();
    let dp = row_buf.as_mut_ptr();
    let mut i = 3usize;
    while i + 16 <= stride {
        let cur = vld1q_u8(sp.add(i));
        let prev = vld1q_u8(sp.add(i - 3));
        vst1q_u8(dp.add(i + 1), vsubq_u8(cur, prev));
        i += 16;
    }
    while i < stride {
        *dp.add(i + 1) = (*sp.add(i)).wrapping_sub(*sp.add(i - 3));
        i += 1;
    }
}

#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
unsafe fn png_sub_filter_tail_wasm_simd128(src: &[u8], row_buf: &mut [u8]) {
    use core::arch::wasm32::*;
    let stride = src.len();
    assert!(stride >= 3 && row_buf.len() > stride);
    let sp = src.as_ptr();
    let dp = row_buf.as_mut_ptr();
    let mut i = 3usize;
    while i + 16 <= stride {
        let cur = v128_load(sp.add(i) as *const v128);
        let prev = v128_load(sp.add(i - 3) as *const v128);
        v128_store(dp.add(i + 1) as *mut v128, u8x16_sub(cur, prev));
        i += 16;
    }
    while i < stride {
        *dp.add(i + 1) = (*sp.add(i)).wrapping_sub(*sp.add(i - 3));
        i += 1;
    }
}

fn push_png_chunk(out: &mut Vec<u8>, chunk_type: &[u8; 4], data: &[u8]) -> Result<(), String> {
    if data.len() > (i32::MAX as usize) {
        return Err("PNG chunk exceeds 2 GiB specification limit".to_string());
    }
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    let crc_start = out.len();
    out.extend_from_slice(chunk_type);
    out.extend_from_slice(data);
    let crc = crc32_ieee(&out[crc_start..]);
    out.extend_from_slice(&crc.to_be_bytes());
    Ok(())
}

/// Encodes packed top-to-bottom RGB24 pixels into a valid PNG byte stream.
pub fn encode_png_rgb(width: usize, height: usize, rgb: &[u8]) -> Result<Vec<u8>, String> {
    if width == 0
        || height == 0
        || width > (i32::MAX as usize)
        || height > (i32::MAX as usize)
    {
        return Err("Invalid PNG dimensions".to_string());
    }
    let expected = width
        .checked_mul(height)
        .and_then(|px| px.checked_mul(3))
        .ok_or_else(|| "PNG buffer size overflow".to_string())?;
    if rgb.len() != expected {
        return Err("Invalid RGB buffer dimensions for PNG encoding".to_string());
    }
    let mut out = Vec::with_capacity(rgb.len() / 3 + 128);
    // Standard 8-byte PNG signature.
    out.extend_from_slice(&[137, 80, 78, 71, 13, 10, 26, 10]);

    // IHDR: width(4), height(4), bit_depth=8, color_type=2 (Truecolor RGB), comp=0, filter=0, interlace=0
    let mut ihdr = [0u8; 13];
    ihdr[0..4].copy_from_slice(&(width as u32).to_be_bytes());
    ihdr[4..8].copy_from_slice(&(height as u32).to_be_bytes());
    ihdr[8] = 8;
    ihdr[9] = 2;
    push_png_chunk(&mut out, b"IHDR", &ihdr)?;

    // Filter each scanline with PNG filter type 1 (Sub, bpp=3) for compact zlib output.
    let stride = width * 3;
    let mut encoder = ZlibEncoder::new(Vec::with_capacity(rgb.len() / 4), Compression::fast());
    let mut row_buf = vec![0u8; stride + 1];
    for y in 0..height {
        let src = &rgb[y * stride..(y + 1) * stride];
        png_sub_filter_row(src, &mut row_buf);
        encoder
            .write_all(&row_buf)
            .map_err(|e| format!("PNG zlib write error: {e}"))?;
    }
    let compressed = encoder
        .finish()
        .map_err(|e| format!("PNG zlib finish error: {e}"))?;
    push_png_chunk(&mut out, b"IDAT", &compressed)?;
    push_png_chunk(&mut out, b"IEND", &[])?;
    Ok(out)
}

/// Computes and saves a Magma PNG spectrogram into `<album>/_spectrograms/<stem>_spectrogram.png`.
pub fn save_spectrogram_png(
    flac_path: &Path,
    result: Option<&Value>,
    precomputed_grid: Option<&SpectrogramGrid>,
) -> Result<PathBuf, String> {
    let owned_grid;
    let grid = match precomputed_grid {
        Some(g) => g,
        None => {
            owned_grid = compute_spectrogram_grid_file(
                flac_path,
                DEFAULT_GRID_WIDTH,
                DEFAULT_GRID_HEIGHT,
                None,
            )?
            .ok_or_else(|| "Spectrogram computation cancelled".to_string())?;
            &owned_grid
        }
    };

    let rendered = render_spectrogram_rgb(grid, result);
    let png_bytes = encode_png_rgb(rendered.width, rendered.height, &rendered.rgb)?;

    let parent = flac_path.parent().unwrap_or_else(|| Path::new("."));
    let specs_dir = crate::flac_io::normalize_path_fs(&parent.join("_spectrograms"));
    fs::create_dir_all(&specs_dir)
        .map_err(|e| format!("Could not create _spectrograms directory: {e}"))?;
    let stem = flac_path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "track".to_string());
    let dest = parent
        .join("_spectrograms")
        .join(format!("{stem}_spectrogram.png"));
    let dest_fs = specs_dir.join(format!("{stem}_spectrogram.png"));
    static PNG_TMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = PNG_TMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = specs_dir.join(format!(".{stem}_spectrogram.tmp.{}.{seq}", std::process::id()));
    File::create(&tmp)
        .and_then(|mut f| {
            f.write_all(&png_bytes)?;
            f.sync_all()
        })
        .map_err(|e| format!("Could not write spectrogram PNG: {e}"))?;
    if fs::rename(&tmp, &dest_fs).is_err() {
        let _ = fs::remove_file(&dest_fs);
        fs::rename(&tmp, &dest_fs).map_err(|e| {
            let _ = fs::remove_file(&tmp);
            format!("Could not finalize spectrogram PNG: {e}")
        })?;
    }
    Ok(dest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn magma_lut_endpoints_and_png_encoding_are_valid() {
        assert_eq!(crc32_ieee(b"123456789"), 0xCBF4_3926);
        let lut = build_magma_lut();
        assert_eq!(lut[0], [8, 8, 14]);
        assert_eq!(lut[255], [252, 238, 176]);

        let mut grid_bytes = vec![0u8; 720 * 320];
        for y in 0..320 {
            for x in 0..720 {
                grid_bytes[y * 720 + x] = ((x + y) % 256) as u8;
            }
        }
        let grid = SpectrogramGrid {
            width: 720,
            height: 320,
            sample_rate: 44100,
            nyquist_hz: 22050.0,
            duration_s: 185.0,
            min_db: -130.0,
            max_db: 0.0,
            grid_bytes,
        };
        let rendered = render_spectrogram_rgb(&grid, None);
        assert_eq!(rendered.width, 58 + 720 + 74);
        assert_eq!(rendered.height, 16 + 320 + 30);
        let png = encode_png_rgb(rendered.width, rendered.height, &rendered.rgb).unwrap();
        assert_eq!(&png[0..8], &[137, 80, 78, 71, 13, 10, 26, 10]);
        assert_eq!(&png[12..16], b"IHDR");
        assert!(png.windows(4).any(|w| w == b"IDAT"));
        assert_eq!(&png[png.len() - 8..png.len() - 4], b"IEND");
    }

    #[test]
    fn overlay_markers_use_real_sbr_and_spectral_folding_keys_and_clamp_dimensions() {
        let res = serde_json::json!({
            "esp": {
                "sbr_qmf_detectado": true,
                "sbr_qmf_z": 12.4,
                "spectral_folding_detected": true,
                "spectral_folding_pivot_hz": 10250.0,
                "techo_hz": 20000.0
            }
        });
        let markers = extract_overlay_markers(Some(&res), 22050.0);
        assert_eq!(markers.len(), 2);
        assert!(markers[0].label.contains("12.4 sigma"), "got {}", markers[0].label);
        assert!((markers[1].freq_hz - 10250.0).abs() < 1e-6);
        assert!(markers[1].label.contains("10.25 kHz"), "got {}", markers[1].label);

        // Extreme dimensions must clamp cleanly without arithmetic overflow or panic.
        let tiny_empty = SpectrogramGrid {
            width: 0,
            height: 0,
            sample_rate: 44100,
            nyquist_hz: 22050.0,
            duration_s: 0.0,
            min_db: -130.0,
            max_db: 0.0,
            grid_bytes: Vec::new(),
        };
        let rendered = render_spectrogram_rgb(&tiny_empty, Some(&res));
        assert_eq!(rendered.width, 58 + 1 + 74);
        assert_eq!(rendered.height, 16 + 1 + 30);
    }

    #[test]
    fn oversized_grid_width_preserves_row_stride_without_skew() {
        let real_w = 5000usize;
        let real_h = 40usize;
        let mut grid_bytes = vec![0u8; real_w * real_h];
        // Stamp each row with a distinct uniform intensity so any stride skew is immediately visible.
        for y in 0..real_h {
            let val = ((y * 6) % 256) as u8;
            for x in 0..real_w {
                grid_bytes[y * real_w + x] = val;
            }
        }
        let grid = SpectrogramGrid {
            width: real_w,
            height: real_h,
            sample_rate: 44100,
            nyquist_hz: 22050.0,
            duration_s: 10.0,
            min_db: -130.0,
            max_db: 0.0,
            grid_bytes,
        };
        let lut = build_magma_lut();
        let rendered = render_spectrogram_rgb(&grid, None);
        assert_eq!(rendered.width, 58 + 4096 + 74);
        assert_eq!(rendered.height, 16 + real_h + 30);
        // Plot area interior rows `y = 2` (`dst_y = 18`, src row 37) and `y = 3` (`dst_y = 19`,
        // src row 36) sit between 20 kHz and 22.05 kHz (no horizontal gridlines, no border).
        let row2_expected = lut[37 * 6];
        let row3_expected = lut[36 * 6];
        for &col in &[10usize, 100, 1500, 3500] {
            let idx2 = (18 * rendered.width + (58 + col)) * 3;
            let idx3 = (19 * rendered.width + (58 + col)) * 3;
            assert_eq!(
                &rendered.rgb[idx2..idx2 + 3],
                &row2_expected,
                "row 2 stride skewed at col {col}"
            );
            assert_eq!(
                &rendered.rgb[idx3..idx3 + 3],
                &row3_expected,
                "row 3 stride skewed at col {col}"
            );
        }
    }

    fn crc32_ieee_scalar_ref(data: &[u8]) -> u32 {
        let mut crc = 0xFFFF_FFFFu32;
        for &b in data {
            crc ^= b as u32;
            for _ in 0..8 {
                let mask = (crc & 1).wrapping_neg();
                crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
            }
        }
        crc ^ 0xFFFF_FFFF
    }

    #[test]
    fn crc32_slice8_matches_bitwise_reference_across_boundary_and_unaligned_slices() {
        let backing: Vec<u8> = (0..1050)
            .map(|i| ((i * 73 + 19) ^ (i >> 3)) as u8)
            .collect();
        for offset in 0..16 {
            for len in [0usize, 1, 3, 7, 8, 15, 17, 31, 63, 64, 65, 255, 513, 1024] {
                if offset + len > backing.len() {
                    continue;
                }
                let slice = &backing[offset..offset + len];
                assert_eq!(
                    crc32_ieee(slice),
                    crc32_ieee_scalar_ref(slice),
                    "crc32 mismatch at offset={offset} len={len}"
                );
            }
        }
    }

    #[test]
    fn png_sub_filter_simd_matches_scalar_on_boundary_and_unaligned_rows() {
        let backing: Vec<u8> = (0..2200)
            .map(|i| ((i * 131 + 37) ^ (i >> 2)) as u8)
            .collect();
        for offset in [0usize, 1, 2, 3, 7, 15] {
            for px_count in [0usize, 1, 2, 3, 5, 7, 8, 11, 15, 17, 32, 63, 720] {
                let row_bytes = px_count * 3;
                if offset + row_bytes > backing.len() {
                    continue;
                }
                let row = &backing[offset..offset + row_bytes];
                let mut got = vec![0u8; row_bytes + 1];
                let mut expected = vec![0u8; row_bytes + 1];
                png_sub_filter_row(row, &mut got);
                if row_bytes >= 3 {
                    expected[0] = 1;
                    expected[1] = row[0];
                    expected[2] = row[1];
                    expected[3] = row[2];
                    png_sub_filter_tail_scalar(row, &mut expected);
                }
                assert_eq!(
                    got, expected,
                    "sub-filter mismatch at offset={offset} px_count={px_count}"
                );
            }
        }
    }
}
