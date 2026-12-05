// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 FLAC VERIFIER Contributors
//! Core Rust engine facade for FLAC VERIFIER (Engine 17.6).
//!
//! Native targets expose disk streaming, LPT parallel batching (`batch`), and
//! Windows-safe per-track caching (`cache`). All forensic DSP, RFC 9639 32-bit
//! decoding, scoring, album coherence, and spectrogram grid generation also
//! compile cleanly to `wasm32-unknown-unknown` over in-memory byte slices.

#[cfg(not(target_arch = "wasm32"))]
pub mod batch;
pub mod bits;
#[cfg(not(target_arch = "wasm32"))]
pub mod cache;
pub mod diagnostic;
pub mod fft;
pub mod flac_io;
pub mod hires;
pub mod lattice;
pub mod model;
pub mod pillars;
#[cfg(not(target_arch = "wasm32"))]
pub mod report_pdf;
#[cfg(not(target_arch = "wasm32"))]
pub mod report_png;
pub mod spectral;
pub mod spectrogram;
pub mod verdict;

use std::io::{Cursor, Read, Seek};
#[cfg(not(target_arch = "wasm32"))]
use std::io::{BufReader, SeekFrom};
#[cfg(not(target_arch = "wasm32"))]
use std::path::Path;
use std::sync::atomic::AtomicBool;

use serde_json::{json, Map, Value};

use crate::bits::{
    classify_from_clip_stats, silence_floor, AccurateRipAccumulator, ClippingAccumulator,
    DrAccumulator, ForensicBitsAccumulator, Md5Accumulator, StreamingBitDepthAccumulator,
};
use crate::flac_io::{
    parse_flac_header_reader, stream_flac_blocks_reader_cancellable, verify_signature_reader,
    FlacIoError, ParsedFlacHeader,
};
#[cfg(not(target_arch = "wasm32"))]
use crate::model::{BitDepthReport, Phase1TrackResult};
use crate::model::{ForensicBitsReport, Md5Status};
use crate::spectral::{SpectralAccumulator, SpectralMode};
use crate::verdict::finalize_track_verdict;

pub const ENGINE_VERSION: &str = "17.6";
pub const RUST_PORT_PHASE: &str = "phase5e-engine-17.6-native+wasm32+desktop+pdf+updater";

#[cfg(not(target_arch = "wasm32"))]
fn make_error(
    path: &Path,
    message: impl Into<String>,
    meta: Option<model::FlacMetadata>,
) -> Phase1TrackResult {
    let filename = path
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    Phase1TrackResult {
        filename,
        path: path.to_string_lossy().into_owned(),
        error: Some(message.into()),
        meta,
        peak: None,
        md5: None,
        accuraterip: None,
        clip: None,
        clip_stats: None,
        dr: None,
        bdi: None,
        silence: None,
    }
}

/// Runs the complete Phase 1 single-pass streaming analysis on one FLAC file.
#[cfg(not(target_arch = "wasm32"))]
pub fn analyze_file_phase1(path: &Path) -> Phase1TrackResult {
    let norm = flac_io::normalize_path_fs(path);
    let file = match flac_io::retry_io(|| std::fs::File::open(&norm)) {
        Ok(f) => f,
        Err(_) => {
            return make_error(
                path,
                "file is not a valid FLAC (missing fLaC signature)",
                None,
            );
        }
    };
    let mut reader = BufReader::with_capacity(64 * 1024, file);
    if !verify_signature_reader(&mut reader) {
        return make_error(
            path,
            "file is not a valid FLAC (missing fLaC signature)",
            None,
        );
    }
    if reader.seek(SeekFrom::Start(0)).is_err() {
        return make_error(path, "invalid FLAC metadata: seek failed", None);
    }

    let header = match parse_flac_header_reader(&mut reader) {
        Ok(h) => h,
        Err(msg) => {
            let meta = model::FlacMetadata::invalid(Some(msg.clone()));
            return make_error(path, format!("invalid FLAC metadata: {msg}"), Some(meta));
        }
    };
    let meta = header.to_metadata();

    let bits = header.bits_per_sample;
    let sr = header.sample_rate;
    let channels = header.channels as usize;
    let scale = 1.0 / ((1u64 << bits.saturating_sub(1)) as f64);

    let mut md5_acc = Md5Accumulator::new(bits, header.md5_bytes);
    let mut ar_acc = AccurateRipAccumulator::new(bits, sr, header.channels);
    let mut clip_acc = ClippingAccumulator::new(channels, bits);
    let mut dr_acc = DrAccumulator::new(sr, channels, bits);
    let mut bdi_acc = StreamingBitDepthAccumulator::new(bits, header.total_samples);
    let mut forensic_acc = if bits == 24 || bits == 32 {
        Some(ForensicBitsAccumulator::new(bits, sr, channels))
    } else {
        None
    };

    let mut peak_abs_int: u32 = 0;

    let stream_res = stream_flac_blocks_reader_cancellable(
        reader,
        &header,
        None,
        |slab, n_frames, offset| {
            let mut block_max_abs: u32 = 0;
            for &s in slab {
                let a = s.unsigned_abs();
                if a > block_max_abs {
                    block_max_abs = a;
                }
            }
            if block_max_abs > peak_abs_int {
                peak_abs_int = block_max_abs;
            }

            md5_acc.add_interleaved_i32(slab);
            ar_acc.add_interleaved_i32(slab);
            clip_acc.add_interleaved_i32(slab, block_max_abs as i64);
            dr_acc.add_interleaved_i32(slab);
            bdi_acc.add_block_i32(slab, n_frames, offset);
            if let Some(ref mut f_acc) = forensic_acc {
                f_acc.add_interleaved_i32(slab);
            }
        },
    );

    if let Err(err) = stream_res {
        return make_error(path, err.to_string(), Some(meta));
    }

    let peak = (peak_abs_int as f64) * scale;
    let md5 = md5_acc.finalize();
    let (clip, clip_stats) = clip_acc.finalize();
    let dr = dr_acc.finalize();

    let filename = path
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();

    let is_silence = peak < silence_floor(bits);
    if is_silence {
        return Phase1TrackResult {
            filename,
            path: path.to_string_lossy().into_owned(),
            error: None,
            meta: Some(meta),
            peak: Some(peak),
            md5: Some(md5),
            accuraterip: None,
            clip: Some(clip),
            clip_stats: Some(clip_stats),
            dr: Some(dr),
            bdi: Some(BitDepthReport::not_applicable()),
            silence: Some(true),
        };
    }

    if md5.status == Md5Status::Mismatch {
        return Phase1TrackResult {
            filename,
            path: path.to_string_lossy().into_owned(),
            error: None,
            meta: Some(meta),
            peak: Some(peak),
            md5: Some(md5),
            accuraterip: None,
            clip: Some(clip),
            clip_stats: Some(clip_stats),
            dr: Some(dr),
            bdi: Some(BitDepthReport::not_applicable()),
            silence: Some(false),
        };
    }

    let accuraterip = ar_acc.finalize();
    let forensic = if let Some(ref mut f_acc) = forensic_acc {
        Some(f_acc.finalize())
    } else if bits > 16 {
        Some(ForensicBitsReport::not_applicable())
    } else {
        None
    };
    let bdi = bdi_acc.finalize(forensic);

    Phase1TrackResult {
        filename,
        path: path.to_string_lossy().into_owned(),
        error: None,
        meta: Some(meta),
        peak: Some(peak),
        md5: Some(md5),
        accuraterip: Some(accuraterip),
        clip: Some(clip),
        clip_stats: Some(clip_stats),
        dr: Some(dr),
        bdi: Some(bdi),
        silence: Some(false),
    }
}

/// Core single-pass forensic analysis shared by both native files and `wasm32` byte buffers.
#[allow(clippy::too_many_arguments)]
fn analyze_stream_metrics<R: Read + Seek>(
    reader: R,
    header: &ParsedFlacHeader,
    filename: &str,
    path_str: &str,
    mode: SpectralMode,
    seconds: Option<f64>,
    cancel: Option<&AtomicBool>,
    mut grid_acc: Option<&mut spectrogram::FullTrackSpectrogramAccumulator>,
) -> Value {
    let meta = header.to_metadata();
    let bits = header.bits_per_sample;
    let sr = header.sample_rate;
    let channels = header.channels as usize;
    let scale = 1.0 / ((1u64 << bits.saturating_sub(1)) as f64);

    let mut md5_acc = Md5Accumulator::new(bits, header.md5_bytes);
    let mut ar_acc = AccurateRipAccumulator::new(bits, sr, header.channels);
    let mut clip_acc = ClippingAccumulator::new(channels, bits);
    let mut dr_acc = DrAccumulator::new(sr, channels, bits);
    let mut bdi_acc = StreamingBitDepthAccumulator::new(bits, header.total_samples);
    let mut forensic_acc = if bits == 24 || bits == 32 {
        Some(ForensicBitsAccumulator::new(bits, sr, channels))
    } else {
        None
    };
    let mut spec_acc = SpectralAccumulator::new(sr, channels, bits, mode, seconds);
    let mut peak_abs_int: u32 = 0;

    let stream_res = stream_flac_blocks_reader_cancellable(reader, header, cancel, |slab, n_frames, offset| {
        let mut block_max_abs: u32 = 0;
        for &s in slab {
            let a = s.unsigned_abs();
            if a > block_max_abs {
                block_max_abs = a;
            }
        }
        if block_max_abs > peak_abs_int {
            peak_abs_int = block_max_abs;
        }
        md5_acc.add_interleaved_i32(slab);
        ar_acc.add_interleaved_i32(slab);
        clip_acc.add_interleaved_i32(slab, block_max_abs as i64);
        dr_acc.add_interleaved_i32(slab);
        bdi_acc.add_block_i32(slab, n_frames, offset);
        if let Some(ref mut f_acc) = forensic_acc {
            f_acc.add_interleaved_i32(slab);
        }
        spec_acc.add_interleaved_i32(slab, n_frames, offset);
        if let Some(ref mut g_acc) = grid_acc {
            g_acc.add_interleaved_i32(slab, n_frames);
        }
    });

    if let Err(err) = stream_res {
        if matches!(err, FlacIoError::Cancelled) {
            return json!({
                "archivo": filename,
                "ruta": path_str,
                "meta": meta,
                "cancelled": true,
                "error": "Analysis cancelled",
            });
        }
        return json!({
            "archivo": filename,
            "ruta": path_str,
            "meta": meta,
            "error": format!("Could not decode the audio ({err})"),
        });
    }

    let peak = (peak_abs_int as f64) * scale;
    let md5 = md5_acc.finalize();
    if peak < silence_floor(bits) {
        return json!({
            "archivo": filename,
            "ruta": path_str,
            "meta": meta,
            "md5": md5,
            "error": "digital silence: the file contains no analyzable signal (no verdict is issued)",
        });
    }
    if md5.status == Md5Status::Mismatch {
        return json!({
            "archivo": filename,
            "ruta": path_str,
            "meta": meta,
            "md5": md5,
            "error": "STREAMINFO MD5 does not match the decoded audio — file corrupt or modified",
        });
    }

    let (clip, clip_stats) = clip_acc.finalize();
    let dr = dr_acc.finalize();
    let accuraterip = ar_acc.finalize();
    let forensic = if let Some(ref mut f_acc) = forensic_acc {
        Some(f_acc.finalize())
    } else if bits > 16 {
        Some(ForensicBitsReport::not_applicable())
    } else {
        None
    };
    let bdi = bdi_acc.finalize(forensic);
    let mut esp: Map<String, Value> = spec_acc.finalize_3a();

    if esp.get("error").is_none_or(|v| v.is_null()) {
        let flag = |k: &str| esp.get(k).and_then(|v| v.as_bool()).unwrap_or(false);
        let has_codec_sig = flag("corte_artificial")
            || flag("sospecha_joint_stereo")
            || flag("sospecha_corte_opus_20k")
            || flag("islas_mdct_sfb21")
            || flag("sospecha_excitador_armonico")
            || flag("sbr_qmf_detectado")
            || flag("modulacion_psicoacustica_20k")
            || flag("mdct_lattice_detected")
            || flag("neural_vocoder_detected")
            || verdict::has_confirmed_spectral_folding(&esp)
            || esp.get("iqr_corte_hz").and_then(|v| v.as_f64()).unwrap_or(0.0) > 1800.0
            || esp.get("ratio_huecos_mdct").and_then(|v| v.as_f64()).unwrap_or(0.0) > 0.10;

        let clip_cls = classify_from_clip_stats(
            clip_stats,
            esp.get("techo_hz").and_then(|v| v.as_f64()),
            esp.get("frecuencia_corte").and_then(|v| v.as_f64()),
            Some((sr / 2) as f64),
            esp.get("gradiente_borde_db_khz").and_then(|v| v.as_f64()),
            has_codec_sig,
            flag("decaimiento_acustico_suave"),
        );
        for (k, v) in clip_cls {
            esp.insert(k, v);
        }
    }

    json!({
        "archivo": filename,
        "ruta": path_str,
        "meta": meta,
        "pico": peak,
        "md5": md5,
        "accuraterip": accuraterip,
        "clip": clip,
        "dr": dr,
        "bdi": bdi,
        "esp": esp,
    })
}

/// Runs single-pass Phase 1 + spectral metrics on a FLAC file on disk.
#[cfg(not(target_arch = "wasm32"))]
pub fn analyze_file_phase3a(path: &Path, mode: SpectralMode, seconds: Option<f64>) -> Value {
    analyze_file_phase3a_cancellable(path, mode, seconds, None)
}

/// Cancellable variant of `analyze_file_phase3a` that aborts mid-track when `cancel` is set.
#[cfg(not(target_arch = "wasm32"))]
pub fn analyze_file_phase3a_cancellable(
    path: &Path,
    mode: SpectralMode,
    seconds: Option<f64>,
    cancel: Option<&AtomicBool>,
) -> Value {
    let filename = path
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let path_str = path.to_string_lossy().into_owned();

    let norm = flac_io::normalize_path_fs(path);
    let file = match flac_io::retry_io(|| std::fs::File::open(&norm)) {
        Ok(f) => f,
        Err(_) => {
            return json!({
                "archivo": filename,
                "ruta": path_str,
                "error": "Not a valid FLAC signature",
            });
        }
    };
    let mut reader = BufReader::with_capacity(64 * 1024, file);
    if !verify_signature_reader(&mut reader) {
        return json!({
            "archivo": filename,
            "ruta": path_str,
            "error": "Not a valid FLAC signature",
        });
    }
    if let Err(err) = reader.seek(SeekFrom::Start(0)) {
        return json!({
            "archivo": filename,
            "ruta": path_str,
            "error": format!("Could not read FLAC metadata (I/O error: {err})"),
        });
    }
    let header = match parse_flac_header_reader(&mut reader) {
        Ok(h) => h,
        Err(msg) => {
            return json!({
                "archivo": filename,
                "ruta": path_str,
                "error": format!("Could not read FLAC metadata ({msg})"),
            });
        }
    };
    analyze_stream_metrics(
        reader, &header, &filename, &path_str, mode, seconds, cancel, None,
    )
}

/// Runs the complete Engine 17.6 single-pass forensic analysis on one FLAC file on disk.
#[cfg(not(target_arch = "wasm32"))]
pub fn analyze_file_full(path: &Path, mode: SpectralMode, seconds: Option<f64>) -> Value {
    analyze_file_full_cancellable(path, mode, seconds, None)
}

/// Cancellable variant of `analyze_file_full` that aborts mid-track when `cancel` is set.
#[cfg(not(target_arch = "wasm32"))]
pub fn analyze_file_full_cancellable(
    path: &Path,
    mode: SpectralMode,
    seconds: Option<f64>,
    cancel: Option<&AtomicBool>,
) -> Value {
    let mut val = analyze_file_phase3a_cancellable(path, mode, seconds, cancel);
    if let Some(obj) = val.as_object_mut() {
        if obj.contains_key("error") {
            return val;
        }
        obj.remove("pico");
        finalize_track_verdict(obj);
    }
    val
}

/// Runs the complete Engine 17.6 single-pass forensic analysis directly over an
/// in-memory FLAC byte slice (used by `wasm32` and zero-disk tests).
pub fn analyze_flac_bytes(
    bytes: &[u8],
    filename: &str,
    mode: SpectralMode,
    seconds: Option<f64>,
) -> Value {
    let mut cursor = Cursor::new(bytes);
    if !verify_signature_reader(&mut cursor) {
        return json!({
            "archivo": filename,
            "ruta": filename,
            "error": "Not a valid FLAC signature",
        });
    }
    cursor.set_position(0);
    let header = match parse_flac_header_reader(&mut cursor) {
        Ok(h) => h,
        Err(msg) => {
            return json!({
                "archivo": filename,
                "ruta": filename,
                "error": format!("Could not read FLAC metadata ({msg})"),
            });
        }
    };
    let mut val = analyze_stream_metrics(
        Cursor::new(bytes),
        &header,
        filename,
        filename,
        mode,
        seconds,
        None,
        None,
    );
    if let Some(obj) = val.as_object_mut() {
        if obj.contains_key("error") {
            return val;
        }
        obj.remove("pico");
        finalize_track_verdict(obj);
    }
    val
}

/// Runs the complete Engine 17.6 forensic analysis AND computes a `[height, width]`
/// uint8 dBFS spectrogram grid over an in-memory FLAC byte slice in a single
/// streaming FLAC decode pass (eliminating the second decode pass in Web Workers).
pub fn analyze_flac_bytes_with_spectrogram(
    bytes: &[u8],
    filename: &str,
    mode: SpectralMode,
    seconds: Option<f64>,
    width: usize,
    height: usize,
) -> (Value, Option<spectrogram::SpectrogramGrid>) {
    let mut cursor = Cursor::new(bytes);
    if !verify_signature_reader(&mut cursor) {
        return (
            json!({
                "archivo": filename,
                "ruta": filename,
                "error": "Not a valid FLAC signature",
            }),
            None,
        );
    }
    cursor.set_position(0);
    let header = match parse_flac_header_reader(&mut cursor) {
        Ok(h) => h,
        Err(msg) => {
            return (
                json!({
                    "archivo": filename,
                    "ruta": filename,
                    "error": format!("Could not read FLAC metadata ({msg})"),
                }),
                None,
            );
        }
    };
    let eff_w = if width == 0 {
        spectrogram::DEFAULT_GRID_WIDTH
    } else {
        width
    };
    let eff_h = if height == 0 {
        spectrogram::DEFAULT_GRID_HEIGHT
    } else {
        height
    };
    let mut grid_acc = spectrogram::FullTrackSpectrogramAccumulator::new(
        header.sample_rate,
        header.channels as usize,
        header.bits_per_sample,
        eff_w,
        eff_h,
        header.total_samples,
    );
    let mut val = analyze_stream_metrics(
        Cursor::new(bytes),
        &header,
        filename,
        filename,
        mode,
        seconds,
        None,
        Some(&mut grid_acc),
    );
    if let Some(obj) = val.as_object_mut() {
        if obj.contains_key("error") {
            return (val, None);
        }
        obj.remove("pico");
        finalize_track_verdict(obj);
    }
    (val, Some(grid_acc.finalize()))
}
