// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 FLAC VERIFIER Contributors
//! On-demand `720x320` uint8 dBFS interactive spectrogram bridge, `.specz`
//! zlib disk cache (100% compatible with Python `spectrogram_bridge.py` v3.0.2),
//! forensic overlay markers, and zero-base64 binary IPC framing.

use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::UNIX_EPOCH;

use flac_verifier_core::bits::round_half_even;
use flac_verifier_core::cache::sha256_bytes;
use flac_verifier_core::flac_io::{hex_lower, normalize_path_fs};
use flac_verifier_core::spectrogram::{
    compute_spectrogram_grid_file, SpectrogramGrid, DEFAULT_GRID_HEIGHT, DEFAULT_GRID_WIDTH,
};
use flate2::read::ZlibDecoder;
use flate2::write::ZlibEncoder;
use flate2::Compression;
use serde_json::{json, Value};

use crate::paths::{basename_of, default_specs_dir, normalize_path, parent_dir_of, path_key};

const CACHE_MAGIC: &[u8; 6] = b"FVSP02";
const LEGACY_CACHE_MAGIC: &[u8; 6] = b"FVSP01";
// Python struct `<6sHHIdff`: 6 + 2 + 2 + 4 + 8 + 4 + 4 = 30 bytes (no padding under `<`).
const HEADER_SIZE: usize = 30;
static SPEC_TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct CachedGrid {
    pub width: usize,
    pub height: usize,
    pub sample_rate: u32,
    pub nyquist_hz: f64,
    pub duration_s: f64,
    pub min_db: f32,
    pub max_db: f32,
    pub grid_bytes: Vec<u8>,
    pub from_cache: bool,
    pub cache_path: Option<String>,
}

pub struct SpectrogramResult {
    pub meta: Value,
    pub grid_bytes: Option<Vec<u8>>,
}

/// Packs `(meta_json, optional_raw_grid_bytes)` into a zero-base64 binary IPC buffer:
/// `[u32 LE meta_json_len][meta_json_utf8][raw_grid_bytes]`.
pub fn pack_binary_response(meta: &Value, grid_bytes: Option<&[u8]>) -> Vec<u8> {
    let meta_bytes = serde_json::to_vec(meta).unwrap_or_else(|_| b"{\"ok\":false}".to_vec());
    let grid_len = grid_bytes.map_or(0, |b| b.len());
    let mut out = Vec::with_capacity(4 + meta_bytes.len() + grid_len);
    out.extend_from_slice(&(meta_bytes.len() as u32).to_le_bytes());
    out.extend_from_slice(&meta_bytes);
    if let Some(gb) = grid_bytes {
        out.extend_from_slice(gb);
    }
    out
}

pub fn grid_cache_key(
    file_path: &str,
    file_size: u64,
    file_mtime_ns: u128,
    width: usize,
    height: usize,
) -> String {
    let token = format!(
        "{}|{file_size}|{file_mtime_ns}|{width}x{height}|v2",
        path_key(file_path)
    );
    let full = hex_lower(&sha256_bytes(token.as_bytes()));
    full[..20].to_string()
}

fn expected_root_hint(file_path: &str) -> String {
    let norm = normalize_path(file_path);
    if norm.is_empty() {
        return String::new();
    }
    if norm.starts_with(r"\\") {
        let parts: Vec<&str> = norm
            .trim_start_matches('\\')
            .split('\\')
            .filter(|p| !p.is_empty())
            .collect();
        if parts.len() >= 2 {
            return format!(r"\\{}\{}", parts[0], parts[1]);
        }
        if let Some(first) = parts.first() {
            return format!(r"\\{first}");
        }
        return norm;
    }
    let bytes = norm.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return format!("{}\\", &norm[..2]);
    }
    if norm.starts_with('/') {
        let parts: Vec<&str> = norm.split('/').filter(|p| !p.is_empty()).collect();
        if parts.len() >= 2 && matches!(parts[0], "Volumes" | "mnt" | "media") {
            return format!("/{}/{}", parts[0], parts[1]);
        }
        if let Some(first) = parts.first() {
            return format!("/{first}");
        }
        return "/".to_string();
    }
    let parent = parent_dir_of(&norm);
    if parent.is_empty() { norm } else { parent }
}

pub fn read_cached_grid(
    cache_path: &Path,
    expected_width: Option<usize>,
    expected_height: Option<usize>,
    allow_legacy: bool,
) -> Option<CachedGrid> {
    let raw = fs::read(cache_path).ok()?;
    if raw.len() <= HEADER_SIZE {
        return None;
    }
    let magic = &raw[0..6];
    let valid_magic = magic == CACHE_MAGIC || (allow_legacy && magic == LEGACY_CACHE_MAGIC);
    if !valid_magic {
        return None;
    }
    let width = u16::from_le_bytes([raw[6], raw[7]]) as usize;
    let height = u16::from_le_bytes([raw[8], raw[9]]) as usize;
    let sr = u32::from_le_bytes([raw[10], raw[11], raw[12], raw[13]]);
    let duration_s = f64::from_le_bytes(raw[14..22].try_into().ok()?);
    let min_db = f32::from_le_bytes(raw[22..26].try_into().ok()?);
    let max_db = f32::from_le_bytes(raw[26..30].try_into().ok()?);

    if width == 0 || height == 0 || width > 4096 || height > 4096 || sr == 0 {
        return None;
    }
    if expected_width.is_some_and(|w| w != width) || expected_height.is_some_and(|h| h != height) {
        return None;
    }
    let expected_len = width.checked_mul(height)?;
    let mut decoder = ZlibDecoder::new(&raw[HEADER_SIZE..]).take((expected_len + 1) as u64);
    let mut grid_bytes = Vec::with_capacity(expected_len);
    decoder.read_to_end(&mut grid_bytes).ok()?;
    if grid_bytes.len() != expected_len {
        return None;
    }
    Some(CachedGrid {
        width,
        height,
        sample_rate: sr,
        nyquist_hz: (sr as f64) * 0.5,
        duration_s: round_half_even(duration_s, 3),
        min_db,
        max_db,
        grid_bytes,
        from_cache: true,
        cache_path: Some(normalize_path(&cache_path.to_string_lossy())),
    })
}

#[allow(clippy::too_many_arguments)]
pub fn write_cached_grid(
    cache_path: &Path,
    width: usize,
    height: usize,
    sample_rate: u32,
    duration_s: f64,
    min_db: f32,
    max_db: f32,
    grid_bytes: &[u8],
) -> bool {
    let Some(folder) = cache_path.parent() else {
        return false;
    };
    if fs::create_dir_all(folder).is_err() {
        return false;
    }
    let mut header = [0u8; HEADER_SIZE];
    header[0..6].copy_from_slice(CACHE_MAGIC);
    header[6..8].copy_from_slice(&(width as u16).to_le_bytes());
    header[8..10].copy_from_slice(&(height as u16).to_le_bytes());
    header[10..14].copy_from_slice(&sample_rate.to_le_bytes());
    header[14..22].copy_from_slice(&duration_s.to_le_bytes());
    header[22..26].copy_from_slice(&min_db.to_le_bytes());
    header[26..30].copy_from_slice(&max_db.to_le_bytes());

    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::fast());
    if encoder.write_all(grid_bytes).is_err() {
        return false;
    }
    let Ok(compressed) = encoder.finish() else {
        return false;
    };

    let id = SPEC_TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp = folder.join(format!(".spec-{}-{id}.specz", std::process::id()));
    let write_ok = File::create(&tmp).and_then(|mut f| {
        f.write_all(&header)?;
        f.write_all(&compressed)?;
        f.flush()
    });
    if write_ok.is_err() {
        let _ = fs::remove_file(&tmp);
        return false;
    }
    if fs::rename(&tmp, cache_path).is_err() {
        let _ = fs::remove_file(cache_path);
        if fs::rename(&tmp, cache_path).is_err() {
            let _ = fs::remove_file(&tmp);
            return false;
        }
    }
    true
}

fn resolve_offline_cached_grid(
    file_path: &str,
    cache_root: &str,
    width: usize,
    height: usize,
    cached_spec_path: Option<&str>,
    file_size: Option<i64>,
    file_mtime: Option<f64>,
) -> Option<CachedGrid> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut push_cand = |cand: &str| {
        let norm = normalize_path(cand);
        if norm.is_empty() || !norm.to_ascii_lowercase().ends_with(".specz") {
            return;
        }
        let k = path_key(&norm);
        if seen.insert(k) {
            candidates.push(PathBuf::from(norm));
        }
    };

    if let Some(raw_spec) = cached_spec_path {
        let trimmed = raw_spec.trim();
        if trimmed.to_ascii_lowercase().ends_with(".specz") {
            push_cand(trimmed);
            let base = basename_of(trimmed);
            if !base.is_empty() && !cache_root.is_empty() {
                let joined = Path::new(cache_root).join(base);
                push_cand(&joined.to_string_lossy());
            }
        }
    }

    if !cache_root.is_empty() {
        if let (Some(sz), Some(mt)) = (file_size, file_mtime) {
            if sz > 0 && mt > 0.0 {
                let ns1 = (mt * 1_000_000_000.0).round() as u128;
                let ns2 = (mt as u64 as u128) * 1_000_000_000u128;
                for ns in [ns1, ns2] {
                    let key = grid_cache_key(file_path, sz as u64, ns, width, height);
                    let joined = Path::new(cache_root).join(format!("{key}.specz"));
                    push_cand(&joined.to_string_lossy());
                }
            }
        }
    }

    for cand in candidates {
        if let Some(hit) = read_cached_grid(&cand, None, None, true) {
            return Some(hit);
        }
    }
    None
}

fn bool_opt(obj: Option<&Value>, key: &str) -> bool {
    obj.and_then(|v| v.get(key))
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
}

fn f64_opt(obj: Option<&Value>, key: &str) -> f64 {
    obj.and_then(|v| v.get(key))
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0)
}

/// Extracts presentation-only frequency overlay markers matching `spectrogram_bridge.py`.
pub fn extract_forensic_markers(result: Option<&Value>) -> Vec<Value> {
    let Some(res) = result.filter(|v| v.is_object()) else {
        return Vec::new();
    };
    let spectrum = res.get("esp");
    let esp_map = spectrum.and_then(|v| v.as_object());
    let meta = res.get("meta");
    let bdi = res.get("bdi");
    let forensic = bdi.and_then(|b| b.get("forense_bits"));
    let sr = meta
        .and_then(|m| m.get("sample_rate"))
        .and_then(|v| v.as_i64())
        .unwrap_or(0);
    let bits = meta
        .and_then(|m| m.get("bits_per_sample"))
        .and_then(|v| v.as_i64())
        .filter(|&b| b > 0)
        .unwrap_or(24);
    let nyquist = if sr > 0 { (sr as f64) * 0.5 } else { 0.0 };
    let mut markers: Vec<Value> = Vec::new();

    let mut raw_codes: HashSet<String> = HashSet::new();
    for arr_opt in [
        res.get("hallazgos"),
        res.get("finding_codes"),
        spectrum.and_then(|s| s.get("finding_codes")),
    ] {
        if let Some(arr) = arr_opt.and_then(|v| v.as_array()) {
            for entry in arr {
                if let Some(s) = entry.as_str() {
                    raw_codes.insert(s.to_string());
                } else if let Some(c) = entry.get("code").and_then(|v| v.as_str()) {
                    raw_codes.insert(c.to_string());
                }
            }
        }
    }

    if bool_opt(spectrum, "muro_brickwall_nyquist") {
        let ceiling = {
            let v = f64_opt(spectrum, "techo_hz");
            if v > 0.0 { v } else { 22050.0 }
        };
        let grad = f64_opt(spectrum, "gradiente_nyquist_db_khz");
        let mut label = format!("Brickwall {:.1} kHz", ceiling / 1000.0);
        if grad > 0.0 {
            label.push_str(&format!(" (-{grad:.1} dB/kHz)"));
        }
        markers.push(json!({"freq_hz": ceiling, "label": label, "kind": "brickwall"}));
    }

    if bool_opt(spectrum, "mdct_lattice_detected") {
        let family = spectrum
            .and_then(|s| s.get("mdct_lattice_family"))
            .and_then(|v| v.as_str())
            .unwrap_or("MDCT");
        let snr = f64_opt(spectrum, "mdct_lattice_snr");
        let freq = {
            let fc = f64_opt(spectrum, "frecuencia_corte");
            let th = f64_opt(spectrum, "techo_hz");
            if fc > 0.0 {
                fc
            } else if th > 0.0 {
                th
            } else {
                nyquist * 0.8
            }
        };
        let label = if snr > 0.0 {
            format!("{family} · {snr:.1} σ")
        } else {
            family.to_string()
        };
        markers.push(json!({"freq_hz": freq, "label": label, "kind": "lattice"}));
    } else if bool_opt(spectrum, "corte_artificial") {
        let fc = {
            let a = f64_opt(spectrum, "frecuencia_corte");
            if a > 0.0 { a } else { f64_opt(spectrum, "techo_hz") }
        };
        if fc > 0.0
            && !(bool_opt(spectrum, "rolloff_analogico_genuino")
                || bool_opt(spectrum, "es_transferencia_dsd"))
        {
            let is_hires_src_nyq = esp_map.is_some_and(|m| {
                flac_verifier_core::verdict::is_hires_source_nyquist_cutoff(sr, m)
            });
            let lbl = if is_hires_src_nyq {
                format!("Source Nyquist cut-off {:.2} kHz", fc / 1000.0)
            } else {
                format!("Codec cut-off {:.2} kHz", fc / 1000.0)
            };
            markers.push(json!({"freq_hz": fc, "label": lbl, "kind": "cutoff"}));
        }
    }

    if bool_opt(spectrum, "sbr_qmf_detectado") && !bool_opt(spectrum, "sospecha_excitador_armonico")
    {
        let z_sbr = f64_opt(spectrum, "sbr_qmf_z");
        let freq = {
            let fc = f64_opt(spectrum, "frecuencia_corte");
            if fc > 4000.0 && (nyquist <= 0.0 || fc < nyquist) {
                fc
            } else if nyquist > 0.0 {
                11_500.0_f64.min(nyquist * 0.65)
            } else {
                11_500.0
            }
        };
        let label = if z_sbr > 0.0 {
            format!("HE-AAC SBR ({z_sbr:.1} σ)")
        } else {
            "HE-AAC SBR replication".to_string()
        };
        markers.push(json!({"freq_hz": freq, "label": label, "kind": "sbr"}));
    }

    if bool_opt(spectrum, "sospecha_corte_opus_20k")
        && !(bool_opt(spectrum, "es_transferencia_dsd")
            || bool_opt(spectrum, "rolloff_analogico_genuino"))
    {
        let drop = f64_opt(spectrum, "caida_opus_20k_db");
        let convicted_lossy = res.get("album_coherence_action").and_then(|v| v.as_str())
            == Some("convicted_lossy");
        let corroborated = raw_codes.contains("opus_20k_cutoff")
            || convicted_lossy
            || esp_map.is_some_and(|m| {
                let (_, other, sub) = flac_verifier_core::verdict::opus_corroboration_flags(m);
                other || sub
            });
        if corroborated {
            let label = if drop > 0.0 {
                format!("20.0 kHz shelf (-{drop:.0} dB)")
            } else {
                "20.0 kHz codec shelf".to_string()
            };
            markers.push(json!({"freq_hz": 20000.0, "label": label, "kind": "shelf"}));
        } else {
            let label = if drop > 0.0 {
                format!("20.0 kHz shelf (-{drop:.0} dB, inconclusive)")
            } else {
                "20.0 kHz shelf (inconclusive)".to_string()
            };
            markers.push(json!({
                "freq_hz": 20000.0,
                "label": label,
                "kind": "shelf",
                "subtle": true,
            }));
        }
    }

    if bool_opt(spectrum, "neural_vocoder_detected") {
        let spacing = {
            let v = f64_opt(spectrum, "vocoder_comb_spacing_hz");
            if v > 0.0 { v } else { 1200.0 }
        };
        let z_val = f64_opt(spectrum, "vocoder_hf_comb_z");
        let anchor = if nyquist > 0.0 {
            (nyquist * 0.5).min((spacing * 10.0).max(4000.0))
        } else {
            12000.0
        };
        let mut label = format!("Neural comb {spacing:.0} Hz");
        if z_val > 0.0 {
            label.push_str(&format!(" ({z_val:.1} σ)"));
        }
        markers.push(json!({"freq_hz": anchor, "label": label, "kind": "neural"}));
    }

    if esp_map.is_some_and(flac_verifier_core::verdict::has_confirmed_spectral_folding)
        && !bool_opt(spectrum, "sbr_qmf_detectado")
        && !bool_opt(spectrum, "sospecha_excitador_armonico")
    {
        let pivot = f64_opt(spectrum, "spectral_folding_pivot_hz");
        if pivot > 0.0 {
            markers.push(json!({
                "freq_hz": pivot,
                "label": format!("Spectral folding pivot {:.2} kHz", pivot / 1000.0),
                "kind": "folding",
            }));
        }
    }

    let bdi_aplica = bool_opt(bdi, "aplica");
    let bdi_lsbs = bdi
        .and_then(|b| b.get("lsbs"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let has_noise_shaped_24 = bool_opt(spectrum, "noise_shaped_16_in_24")
        && bdi_aplica
        && bdi_lsbs != "empty"
        && !bool_opt(forensic, "es_padded_16_en_24")
        && !bool_opt(forensic, "es_16bit_dither_en_24")
        && !bool_opt(forensic, "es_24bit_escalado_en_peine");
    if markers.is_empty()
        && (bool_opt(forensic, "es_padded_16_en_24")
            || bool_opt(forensic, "es_16bit_dither_en_24")
            || bool_opt(forensic, "es_24bit_escalado_en_peine")
            || has_noise_shaped_24)
    {
        let ceiling = {
            let th = f64_opt(spectrum, "techo_hz");
            if th > 0.0 {
                th
            } else if nyquist > 0.0 {
                nyquist * 0.9
            } else {
                20000.0
            }
        };
        markers.push(json!({
            "freq_hz": ceiling,
            "label": format!("Inflated {bits}-bit container (16-bit core)"),
            "kind": "bitdepth",
        }));
    }

    let ceiling_hz = f64_opt(spectrum, "techo_hz");
    let verdict = res.get("veredicto").and_then(|v| v.as_str()).unwrap_or("");
    let has_ceiling_marker = markers.iter().any(|m| {
        matches!(
            m.get("kind").and_then(|v| v.as_str()),
            Some("brickwall" | "cutoff" | "hires_ceiling" | "ceiling")
        )
    });
    let hires_verified_analog = (bool_opt(spectrum, "rolloff_analogico_genuino")
        || bool_opt(spectrum, "es_transferencia_dsd"))
        && matches!(verdict, "GENUINE LOSSLESS" | "PROBABLY LOSSLESS");
    let rescued_lossless = verdict == "PROBABLY LOSSLESS"
        && (res.get("album_coherence_action").and_then(|v| v.as_str()) == Some("rescued_lossless")
            || bool_opt(Some(res), "coherencia_album"))
        && !raw_codes.contains("hires_no_ultrasonic")
        && !raw_codes.contains("hires_below_cd");

    if bool_opt(spectrum, "es_transferencia_dsd") {
        let freq = if ceiling_hz > 0.0 { ceiling_hz } else { 22000.0 };
        markers.push(json!({
            "freq_hz": freq,
            "label": "DSD noise shaping",
            "kind": "reference",
            "subtle": true,
        }));
    }

    if sr >= 88200 && ceiling_hz > 0.0 {
        if !has_ceiling_marker
            && !hires_verified_analog
            && !rescued_lossless
            && (ceiling_hz < 22050.0
                || raw_codes.contains("hires_no_ultrasonic")
                || raw_codes.contains("hires_below_cd")
                || (matches!(verdict, "SUSPICIOUS" | "PROBABLE UPSCALE") && ceiling_hz < 24500.0))
        {
            let lbl = if ceiling_hz < 22050.0 {
                format!(
                    "Ceiling {:.1} kHz (below 22.05 kHz CD limit)",
                    ceiling_hz / 1000.0
                )
            } else {
                format!(
                    "Ceiling {:.1} kHz (no ultrasonic content)",
                    ceiling_hz / 1000.0
                )
            };
            markers.push(json!({"freq_hz": ceiling_hz, "label": lbl, "kind": "hires_ceiling"}));
        }
        let near_cd_ref = markers.iter().any(|m| {
            m.get("freq_hz")
                .and_then(|v| v.as_f64())
                .is_some_and(|f| (f - 22050.0).abs() < 250.0)
        });
        if !near_cd_ref && nyquist > 26000.0 {
            markers.push(json!({
                "freq_hz": 22050.0,
                "label": "CD Nyquist (22.05 kHz)",
                "kind": "reference",
                "subtle": true,
            }));
        }
    } else if markers.is_empty()
        && ceiling_hz > 0.0
        && (raw_codes.contains("low_spectral_ceiling")
            || (nyquist > 0.0
                && ceiling_hz < nyquist * 0.72
                && matches!(verdict, "SUSPICIOUS" | "PROBABLE UPSCALE")))
    {
        markers.push(json!({
            "freq_hz": ceiling_hz,
            "label": format!("Low spectral ceiling ({:.1} kHz)", ceiling_hz / 1000.0),
            "kind": "ceiling",
        }));
    }

    markers
}

/// Computes the deterministic `.specz` v2 cache path for `file_path` at `(width, height)`
/// using the file's current byte length and modification timestamp.
pub fn specz_cache_path_for_file(
    file_path: &str,
    cache_dir: Option<&str>,
    width: usize,
    height: usize,
) -> Option<PathBuf> {
    let norm = normalize_path(file_path);
    if norm.is_empty() {
        return None;
    }
    let fs_path = normalize_path_fs(Path::new(&norm));
    let meta = fs::metadata(&fs_path).ok()?;
    if !meta.is_file() {
        return None;
    }
    let root = match cache_dir {
        Some(d) if !d.trim().is_empty() => normalize_path(d),
        _ => default_specs_dir(None),
    };
    let sz = meta.len();
    let mtime_ns = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let key = grid_cache_key(&norm, sz, mtime_ns, width, height);
    Some(PathBuf::from(&root).join(format!("{key}.specz")))
}

/// Writes an already-computed `SpectrogramGrid` directly to the `.specz` disk cache
/// (no FLAC re-open or re-decode). Returns the normalized `.specz` path on success.
pub fn persist_spectrogram_grid_to_cache(
    file_path: &str,
    grid: &SpectrogramGrid,
    cache_dir: Option<&str>,
    overwrite: bool,
) -> Option<String> {
    let cand = specz_cache_path_for_file(file_path, cache_dir, grid.width, grid.height)?;
    if !overwrite && read_cached_grid(&cand, Some(grid.width), Some(grid.height), false).is_some() {
        return Some(normalize_path(&cand.to_string_lossy()));
    }
    if write_cached_grid(
        &cand,
        grid.width,
        grid.height,
        grid.sample_rate,
        grid.duration_s,
        grid.min_db,
        grid.max_db,
        &grid.grid_bytes,
    ) {
        Some(normalize_path(&cand.to_string_lossy()))
    } else {
        None
    }
}

/// Checks `.specz` disk cache (online or offline hint) without decoding the FLAC file.
#[allow(clippy::too_many_arguments)]
pub fn try_get_cached_grid(
    file_path: &str,
    cache_dir: Option<&str>,
    cached_spec_path: Option<&str>,
    file_size: Option<i64>,
    file_mtime: Option<f64>,
) -> Option<CachedGrid> {
    let width = DEFAULT_GRID_WIDTH;
    let height = DEFAULT_GRID_HEIGHT;
    let norm = normalize_path(file_path);
    if norm.is_empty() {
        return None;
    }
    let root = match cache_dir {
        Some(d) if !d.trim().is_empty() => normalize_path(d),
        _ => default_specs_dir(None),
    };
    let fs_path = normalize_path_fs(Path::new(&norm));
    if !fs_path.is_file() {
        return resolve_offline_cached_grid(
            &norm,
            &root,
            width,
            height,
            cached_spec_path,
            file_size,
            file_mtime,
        );
    }
    let cand = specz_cache_path_for_file(&norm, Some(&root), width, height)?;
    read_cached_grid(&cand, Some(width), Some(height), false)
}

/// Computes or loads a cached `720x320` spectrogram grid without base64 overhead.
#[allow(clippy::too_many_arguments)]
pub fn get_interactive_spectrogram(
    file_path: &str,
    result: Option<&Value>,
    cache_dir: Option<&str>,
    use_cache: bool,
    cancel: Option<&AtomicBool>,
    cached_spec_path: Option<&str>,
    file_size: Option<i64>,
    file_mtime: Option<f64>,
) -> SpectrogramResult {
    let width = DEFAULT_GRID_WIDTH;
    let height = DEFAULT_GRID_HEIGHT;
    let norm = normalize_path(file_path);
    let root = match cache_dir {
        Some(d) if !d.trim().is_empty() => normalize_path(d),
        _ => default_specs_dir(None),
    };
    let markers = extract_forensic_markers(result);

    let fs_path = normalize_path_fs(Path::new(&norm));
    if norm.is_empty() || !fs_path.is_file() {
        if !norm.is_empty() && use_cache {
            if let Some(hit) = resolve_offline_cached_grid(
                &norm,
                &root,
                width,
                height,
                cached_spec_path,
                file_size,
                file_mtime,
            ) {
                return SpectrogramResult {
                    meta: json!({
                        "ok": true,
                        "offline_cache": true,
                        "from_cache": true,
                        "cache_path": hit.cache_path,
                        "width": hit.width,
                        "height": hit.height,
                        "sample_rate": hit.sample_rate,
                        "nyquist_hz": hit.nyquist_hz,
                        "duration_s": hit.duration_s,
                        "min_db": hit.min_db,
                        "max_db": hit.max_db,
                        "markers": markers,
                    }),
                    grid_bytes: Some(hit.grid_bytes),
                };
            }
        }
        let hint = if norm.is_empty() {
            String::new()
        } else {
            expected_root_hint(&norm)
        };
        let msg = if hint.is_empty() {
            "Audio file is offline or no longer accessible".to_string()
        } else {
            format!("Audio file is offline or no longer accessible ({hint})")
        };
        return SpectrogramResult {
            meta: json!({
                "ok": false,
                "offline": true,
                "expected_root": hint,
                "error": msg,
            }),
            grid_bytes: None,
        };
    }

    let mut cache_path: Option<PathBuf> = None;
    if use_cache {
        if let Ok(meta) = fs::metadata(&fs_path) {
            let sz = meta.len();
            let mtime_ns = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let key = grid_cache_key(&norm, sz, mtime_ns, width, height);
            let cand = PathBuf::from(&root).join(format!("{key}.specz"));
            if let Some(hit) = read_cached_grid(&cand, Some(width), Some(height), false) {
                return SpectrogramResult {
                    meta: json!({
                        "ok": true,
                        "from_cache": true,
                        "cache_path": hit.cache_path,
                        "width": hit.width,
                        "height": hit.height,
                        "sample_rate": hit.sample_rate,
                        "nyquist_hz": hit.nyquist_hz,
                        "duration_s": hit.duration_s,
                        "min_db": hit.min_db,
                        "max_db": hit.max_db,
                        "markers": markers,
                    }),
                    grid_bytes: Some(hit.grid_bytes),
                };
            }
            cache_path = Some(cand);
        }
    }

    match compute_spectrogram_grid_file(Path::new(&norm), width, height, cancel) {
        Ok(None) => SpectrogramResult {
            meta: json!({
                "ok": false,
                "cancelled": true,
                "error": "Spectrogram render cancelled",
            }),
            grid_bytes: None,
        },
        Ok(Some(grid)) => {
            let mut persisted_path: Option<String> = None;
            if let Some(cp) = cache_path.as_ref() {
                if write_cached_grid(
                    cp,
                    grid.width,
                    grid.height,
                    grid.sample_rate,
                    grid.duration_s,
                    grid.min_db,
                    grid.max_db,
                    &grid.grid_bytes,
                ) {
                    persisted_path = Some(normalize_path(&cp.to_string_lossy()));
                }
            }
            SpectrogramResult {
                meta: json!({
                    "ok": true,
                    "from_cache": false,
                    "cache_path": persisted_path,
                    "width": grid.width,
                    "height": grid.height,
                    "sample_rate": grid.sample_rate,
                    "nyquist_hz": grid.nyquist_hz,
                    "duration_s": grid.duration_s,
                    "min_db": grid.min_db,
                    "max_db": grid.max_db,
                    "markers": markers,
                }),
                grid_bytes: Some(grid.grid_bytes),
            }
        }
        Err(err) => SpectrogramResult {
            meta: json!({
                "ok": false,
                "error": format!("Could not render spectrogram ({err})"),
            }),
            grid_bytes: None,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn specz_v2_header_roundtrip_and_binary_ipc_pack() {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("target")
            .join("test_specz");
        let _ = fs::remove_dir_all(&dir);
        let spec_path = dir.join("sample.specz");
        let grid: Vec<u8> = (0..(720 * 320)).map(|i| (i % 251) as u8).collect();
        assert!(write_cached_grid(
            &spec_path,
            720,
            320,
            44100,
            182.345,
            -130.0,
            0.0,
            &grid
        ));
        let loaded = read_cached_grid(&spec_path, Some(720), Some(320), false).unwrap();
        assert_eq!(loaded.sample_rate, 44100);
        assert_eq!(loaded.duration_s, 182.345);
        assert_eq!(loaded.grid_bytes, grid);

        let packed = pack_binary_response(&json!({"ok": true, "width": 720}), Some(&grid));
        let meta_len = u32::from_le_bytes(packed[0..4].try_into().unwrap()) as usize;
        assert_eq!(&packed[4 + meta_len..], grid.as_slice());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn persist_and_try_get_cached_grid_roundtrip() {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("target")
            .join("test_specz_persist");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let fake_flac = dir.join("track01.flac");
        fs::write(&fake_flac, b"fLaCmockdata").unwrap();
        let specs_dir = dir.join("specs");

        let grid = SpectrogramGrid {
            width: DEFAULT_GRID_WIDTH,
            height: DEFAULT_GRID_HEIGHT,
            sample_rate: 96000,
            nyquist_hz: 48000.0,
            duration_s: 123.456,
            min_db: -130.0,
            max_db: 0.0,
            grid_bytes: vec![42u8; DEFAULT_GRID_WIDTH * DEFAULT_GRID_HEIGHT],
        };
        let flac_s = fake_flac.to_string_lossy().into_owned();
        let specs_s = specs_dir.to_string_lossy().into_owned();
        let saved = persist_spectrogram_grid_to_cache(&flac_s, &grid, Some(&specs_s), false)
            .expect("persist grid");
        assert!(Path::new(&saved).is_file());

        let hit = try_get_cached_grid(&flac_s, Some(&specs_s), None, None, None)
            .expect("cached grid hit");
        assert_eq!(hit.sample_rate, 96000);
        assert_eq!(hit.duration_s, 123.456);
        assert_eq!(hit.grid_bytes, grid.grid_bytes);

        let _ = fs::remove_dir_all(&dir);
    }
}
