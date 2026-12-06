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
use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::{json, Value};

use crate::bits::{
    classify_from_clip_stats, peak_abs_planar, silence_floor, AccurateRipAccumulator,
    ClippingAccumulator, DrAccumulator, ForensicBitsAccumulator, Md5Accumulator,
    StreamingBitDepthAccumulator, FRAMES_BY_BLOCK,
};
use crate::flac_io::{
    classify_flac_io_error, detect_flac_wrapper_for_header, parse_flac_header_reader,
    stream_flac_planar_cancellable, verify_signature_reader, FlacIoError, ParsedFlacHeader,
};
#[cfg(not(target_arch = "wasm32"))]
use crate::flac_io::{read_flac_header_bundle_reader, FlacHeaderMetadataBundle};
#[cfg(not(target_arch = "wasm32"))]
use crate::model::{BitDepthReport, Phase1TrackResult};
use crate::model::{ForensicBitsReport, Md5Status};
use crate::spectral::{SpectralAccumulator, SpectralMode};
use crate::verdict::finalize_track_verdict;

pub const ENGINE_VERSION: &str = "17.6";
pub const RUST_PORT_PHASE: &str = "phase5e-engine-17.6-native+wasm32+desktop+pdf+updater";

/// Options controlling optional single-pass extras and intra-track parallel finalization.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, Clone, Default)]
pub struct FileAnalysisOptions {
    pub capture_spectrogram: Option<(usize, usize)>,
    pub capture_header_bundle: bool,
    pub capture_picture: bool,
    pub parallel_finalize: bool,
}

/// Output of `analyze_file_full_with_options`, bundling verdict JSON with optional
/// single-open header metadata/cover and single-pass spectrogram grid.
#[cfg(not(target_arch = "wasm32"))]
pub struct FileAnalysisOutput {
    pub result: Value,
    pub bundle: Option<FlacHeaderMetadataBundle>,
    pub spectrogram: Option<spectrogram::SpectrogramGrid>,
}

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

#[inline]
fn update_bdi_planar_chunked(
    bdi_acc: &mut StreamingBitDepthAccumulator,
    channels: &[&[i32]],
    n_frames: usize,
    offset: u64,
) {
    let n_ch = channels.len();
    if n_frames == 0 || n_ch == 0 {
        return;
    }
    let mut bpos = 0usize;
    while bpos < n_frames {
        let cur_off = offset + (bpos as u64);
        let rem_in_blk = FRAMES_BY_BLOCK - ((cur_off as usize) % FRAMES_BY_BLOCK);
        let take = (n_frames - bpos).min(rem_in_blk);
        if n_ch <= 8 {
            let mut sub: [&[i32]; 8] = [&[]; 8];
            for ch in 0..n_ch {
                sub[ch] = &channels[ch][bpos..bpos + take];
            }
            bdi_acc.update_planar(&sub[..n_ch], take, cur_off);
        } else {
            let sub: Vec<&[i32]> = channels.iter().map(|c| &c[bpos..bpos + take]).collect();
            bdi_acc.update_planar(&sub, take, cur_off);
        }
        bpos += take;
    }
}

#[inline]
fn flush_planar_block_to_spectral(
    spec_acc: &mut SpectralAccumulator,
    mut grid_acc: Option<&mut spectrogram::FullTrackSpectrogramAccumulator>,
    planar_blk: &[Vec<i32>],
    n_frames: usize,
    offset: u64,
) {
    let n_ch = planar_blk.len();
    if n_frames == 0 || n_ch == 0 {
        return;
    }
    if n_ch <= 8 {
        let mut refs: [&[i32]; 8] = [&[]; 8];
        for ch in 0..n_ch {
            refs[ch] = &planar_blk[ch][..n_frames];
        }
        spec_acc.add_planar_i32(&refs[..n_ch], n_frames, offset);
        if let Some(ref mut g_acc) = grid_acc {
            g_acc.add_planar_i32(&refs[..n_ch], n_frames, offset);
        }
    } else {
        let refs: Vec<&[i32]> = planar_blk.iter().map(|v| &v[..n_frames]).collect();
        spec_acc.add_planar_i32(&refs, n_frames, offset);
        if let Some(ref mut g_acc) = grid_acc {
            g_acc.add_planar_i32(&refs, n_frames, offset);
        }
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

    let stream_res = stream_flac_planar_cancellable(
        reader,
        &header,
        None,
        |ch_slices, n_frames, offset| {
            if n_frames == 0 {
                return;
            }
            let block_max_abs = peak_abs_planar(ch_slices, n_frames);
            if block_max_abs > peak_abs_int {
                peak_abs_int = block_max_abs;
            }

            md5_acc.update_planar(ch_slices, n_frames);
            ar_acc.update_planar(ch_slices, n_frames);
            clip_acc.update_planar(ch_slices, n_frames, block_max_abs as i64);
            dr_acc.update_planar(ch_slices, n_frames);
            if bits > 16 {
                update_bdi_planar_chunked(&mut bdi_acc, ch_slices, n_frames, offset);
            }
            if let Some(ref mut f_acc) = forensic_acc {
                f_acc.update_planar(ch_slices, n_frames);
            }
        },
    );

    if let Err(err) = stream_res {
        return make_error(path, classify_flac_io_error(&err), Some(meta));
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

/// Core single-pass planar forensic analysis shared by both native files and `wasm32` byte buffers.
#[allow(clippy::too_many_arguments)]
fn analyze_stream_metrics<R: Read + Seek>(
    mut reader: R,
    header: &ParsedFlacHeader,
    filename: &str,
    path_str: &str,
    mode: SpectralMode,
    seconds: Option<f64>,
    cancel: Option<&AtomicBool>,
    mut grid_acc: Option<spectrogram::FullTrackSpectrogramAccumulator>,
    parallel_finalize: bool,
) -> (Value, Option<spectrogram::SpectrogramGrid>) {
    let meta = header.to_metadata();
    let wrapper_note = match detect_flac_wrapper_for_header(&mut reader, header) {
        Ok(w) => w.wrapper_note(),
        Err(e) => {
            if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                return (
                    json!({
                        "archivo": filename,
                        "ruta": path_str,
                        "meta": meta,
                        "cancelled": true,
                        "error": "Analysis cancelled",
                    }),
                    None,
                );
            }
            let io_err = FlacIoError::Io(e);
            return (
                json!({
                    "archivo": filename,
                    "ruta": path_str,
                    "meta": meta,
                    "error": format!(
                        "Could not decode the audio ({})",
                        classify_flac_io_error(&io_err)
                    ),
                }),
                None,
            );
        }
    };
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

    let spec_max_sample: Option<u64> = if mode == SpectralMode::Seconds {
        let s = seconds.unwrap_or(15.0).max(1.0);
        Some((s * (sr as f64)).round_ties_even() as u64)
    } else {
        None
    };
    let need_grid = grid_acc.is_some();
    let init_cap = if header.total_samples > 0 {
        (header.total_samples as usize).min(FRAMES_BY_BLOCK)
    } else {
        8192
    };
    let mut planar_blk: Vec<Vec<i32>> = (0..channels)
        .map(|_| Vec::with_capacity(init_cap))
        .collect();
    let mut planar_offset: u64 = 0;

    let stream_res =
        stream_flac_planar_cancellable(reader, header, cancel, |ch_slices, n_frames, offset| {
            if n_frames == 0 {
                return;
            }
            let block_max_abs = peak_abs_planar(ch_slices, n_frames);
            if block_max_abs > peak_abs_int {
                peak_abs_int = block_max_abs;
            }
            md5_acc.update_planar(ch_slices, n_frames);
            ar_acc.update_planar(ch_slices, n_frames);
            clip_acc.update_planar(ch_slices, n_frames, block_max_abs as i64);
            dr_acc.update_planar(ch_slices, n_frames);
            if bits > 16 {
                update_bdi_planar_chunked(&mut bdi_acc, ch_slices, n_frames, offset);
            }
            if let Some(ref mut f_acc) = forensic_acc {
                f_acc.update_planar(ch_slices, n_frames);
            }

            if !need_grid && spec_max_sample.is_some_and(|m| planar_offset >= m) {
                return;
            }

            let mut src_pos = 0usize;
            while src_pos < n_frames {
                let cur_len = planar_blk[0].len();
                let room = FRAMES_BY_BLOCK - cur_len;
                let take = (n_frames - src_pos).min(room);
                for ch in 0..channels {
                    planar_blk[ch].extend_from_slice(&ch_slices[ch][src_pos..src_pos + take]);
                }
                src_pos += take;
                if planar_blk[0].len() == FRAMES_BY_BLOCK {
                    flush_planar_block_to_spectral(
                        &mut spec_acc,
                        grid_acc.as_mut(),
                        &planar_blk,
                        FRAMES_BY_BLOCK,
                        planar_offset,
                    );
                    planar_offset += FRAMES_BY_BLOCK as u64;
                    for ch_buf in &mut planar_blk {
                        ch_buf.clear();
                    }
                    if !need_grid && spec_max_sample.is_some_and(|m| planar_offset >= m) {
                        break;
                    }
                }
            }
        });

    if let Err(err) = stream_res {
        if matches!(err, FlacIoError::Cancelled) {
            return (
                json!({
                    "archivo": filename,
                    "ruta": path_str,
                    "meta": meta,
                    "cancelled": true,
                    "error": "Analysis cancelled",
                }),
                None,
            );
        }
        return (
            json!({
                "archivo": filename,
                "ruta": path_str,
                "meta": meta,
                "error": format!("Could not decode the audio ({})", classify_flac_io_error(&err)),
            }),
            None,
        );
    }

    let rem_frames = planar_blk.first().map_or(0, Vec::len);
    if rem_frames > 0 && (need_grid || spec_max_sample.is_none_or(|m| planar_offset < m)) {
        flush_planar_block_to_spectral(
            &mut spec_acc,
            grid_acc.as_mut(),
            &planar_blk,
            rem_frames,
            planar_offset,
        );
    }
    drop(planar_blk);

    let peak = (peak_abs_int as f64) * scale;
    let md5 = md5_acc.finalize();
    if peak < silence_floor(bits) {
        return (
            json!({
                "archivo": filename,
                "ruta": path_str,
                "meta": meta,
                "md5": md5,
                "error": "digital silence: the file contains no analyzable signal (no verdict is issued)",
            }),
            None,
        );
    }
    if md5.status == Md5Status::Mismatch {
        return (
            json!({
                "archivo": filename,
                "ruta": path_str,
                "meta": meta,
                "md5": md5,
                "error": "STREAMINFO MD5 does not match the decoded audio — file corrupt or modified",
            }),
            None,
        );
    }

    let finalize_phase1_tail = || {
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
        let grid = grid_acc.map(|g| g.finalize());
        (clip, clip_stats, dr, accuraterip, bdi, grid)
    };

    #[cfg(not(target_arch = "wasm32"))]
    let ((clip, clip_stats, dr, accuraterip, bdi, grid), mut esp) =
        if parallel_finalize && !cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            std::thread::scope(|scope| {
                let tail_handle = scope.spawn(finalize_phase1_tail);
                let esp_map = spec_acc.finalize_3a();
                let tail_res = tail_handle
                    .join()
                    .expect("phase1/spectrogram finalizer thread panicked");
                (tail_res, esp_map)
            })
        } else {
            (finalize_phase1_tail(), spec_acc.finalize_3a())
        };

    #[cfg(target_arch = "wasm32")]
    let ((clip, clip_stats, dr, accuraterip, bdi, grid), mut esp) = {
        let _ = parallel_finalize;
        (finalize_phase1_tail(), spec_acc.finalize_3a())
    };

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

    let mut out = json!({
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
    });
    if let Some(note) = wrapper_note {
        if let Some(obj) = out.as_object_mut() {
            obj.insert("notes".to_string(), json!([note]));
        }
    }
    (out, grid)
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

    if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
        return json!({
            "archivo": filename,
            "ruta": path_str,
            "cancelled": true,
            "error": "Analysis cancelled",
        });
    }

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
    let (val, _) = analyze_stream_metrics(
        reader,
        &header,
        &filename,
        &path_str,
        mode,
        seconds,
        cancel,
        None,
        false,
    );
    val
}

/// Runs the complete Engine 17.6 single-pass planar forensic analysis on one FLAC
/// file on disk with optional single-open header bundle and spectrogram capture.
#[cfg(not(target_arch = "wasm32"))]
pub fn analyze_file_full_with_options(
    path: &Path,
    mode: SpectralMode,
    seconds: Option<f64>,
    cancel: Option<&AtomicBool>,
    options: &FileAnalysisOptions,
) -> FileAnalysisOutput {
    let filename = path
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let path_str = path.to_string_lossy().into_owned();

    if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
        return FileAnalysisOutput {
            result: json!({
                "archivo": filename,
                "ruta": path_str,
                "cancelled": true,
                "error": "Analysis cancelled",
            }),
            bundle: None,
            spectrogram: None,
        };
    }

    let norm = flac_io::normalize_path_fs(path);
    let file = match flac_io::retry_io(|| std::fs::File::open(&norm)) {
        Ok(f) => f,
        Err(_) => {
            return FileAnalysisOutput {
                result: json!({
                    "archivo": filename,
                    "ruta": path_str,
                    "error": "Not a valid FLAC signature",
                }),
                bundle: None,
                spectrogram: None,
            };
        }
    };
    let mut reader = BufReader::with_capacity(64 * 1024, file);
    if !verify_signature_reader(&mut reader) {
        return FileAnalysisOutput {
            result: json!({
                "archivo": filename,
                "ruta": path_str,
                "error": "Not a valid FLAC signature",
            }),
            bundle: None,
            spectrogram: None,
        };
    }
    if let Err(err) = reader.seek(SeekFrom::Start(0)) {
        return FileAnalysisOutput {
            result: json!({
                "archivo": filename,
                "ruta": path_str,
                "error": format!("Could not read FLAC metadata (I/O error: {err})"),
            }),
            bundle: None,
            spectrogram: None,
        };
    }

    let (header, bundle) = if options.capture_header_bundle {
        match read_flac_header_bundle_reader(&mut reader, options.capture_picture) {
            Ok(b) => {
                let h = b.header.clone();
                (h, Some(b))
            }
            Err(msg) => {
                return FileAnalysisOutput {
                    result: json!({
                        "archivo": filename,
                        "ruta": path_str,
                        "error": format!("Could not read FLAC metadata ({msg})"),
                    }),
                    bundle: None,
                    spectrogram: None,
                };
            }
        }
    } else {
        match parse_flac_header_reader(&mut reader) {
            Ok(h) => (h, None),
            Err(msg) => {
                return FileAnalysisOutput {
                    result: json!({
                        "archivo": filename,
                        "ruta": path_str,
                        "error": format!("Could not read FLAC metadata ({msg})"),
                    }),
                    bundle: None,
                    spectrogram: None,
                };
            }
        }
    };

    let grid_acc = options.capture_spectrogram.map(|(w, h)| {
        let eff_w = if w == 0 {
            spectrogram::DEFAULT_GRID_WIDTH
        } else {
            w
        };
        let eff_h = if h == 0 {
            spectrogram::DEFAULT_GRID_HEIGHT
        } else {
            h
        };
        spectrogram::FullTrackSpectrogramAccumulator::new(
            header.sample_rate,
            header.channels as usize,
            header.bits_per_sample,
            eff_w,
            eff_h,
            header.total_samples,
        )
    });

    let (mut val, spectrogram) = analyze_stream_metrics(
        reader,
        &header,
        &filename,
        &path_str,
        mode,
        seconds,
        cancel,
        grid_acc,
        options.parallel_finalize,
    );
    if let Some(obj) = val.as_object_mut() {
        if obj.contains_key("error") {
            return FileAnalysisOutput {
                result: val,
                bundle,
                spectrogram: None,
            };
        }
        obj.remove("pico");
        finalize_track_verdict(obj);
    }
    FileAnalysisOutput {
        result: val,
        bundle,
        spectrogram,
    }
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
    let par = std::thread::available_parallelism()
        .map(|n| n.get() >= 2)
        .unwrap_or(false);
    analyze_file_full_with_options(
        path,
        mode,
        seconds,
        cancel,
        &FileAnalysisOptions {
            capture_spectrogram: None,
            capture_header_bundle: false,
            capture_picture: false,
            parallel_finalize: par,
        },
    )
    .result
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
    let (mut val, _) = analyze_stream_metrics(
        Cursor::new(bytes),
        &header,
        filename,
        filename,
        mode,
        seconds,
        None,
        None,
        false,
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
    let grid_acc = spectrogram::FullTrackSpectrogramAccumulator::new(
        header.sample_rate,
        header.channels as usize,
        header.bits_per_sample,
        eff_w,
        eff_h,
        header.total_samples,
    );
    let (mut val, grid_opt) = analyze_stream_metrics(
        Cursor::new(bytes),
        &header,
        filename,
        filename,
        mode,
        seconds,
        None,
        Some(grid_acc),
        false,
    );
    if let Some(obj) = val.as_object_mut() {
        if obj.contains_key("error") {
            return (val, None);
        }
        obj.remove("pico");
        finalize_track_verdict(obj);
    }
    (val, grid_opt)
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use crate::flac_io::stream_flac_blocks_reader_cancellable;
    use md5::{Digest, Md5};
    use std::f64::consts::PI;

    fn test_crc8(data: &[u8]) -> u8 {
        let mut crc = 0u8;
        for &b in data {
            crc ^= b;
            for _ in 0..8 {
                crc = if (crc & 0x80) != 0 { (crc << 1) ^ 0x07 } else { crc << 1 };
            }
        }
        crc
    }

    fn test_crc16(data: &[u8]) -> u16 {
        let mut crc = 0u16;
        for &b in data {
            crc ^= (b as u16) << 8;
            for _ in 0..8 {
                crc = if (crc & 0x8000) != 0 { (crc << 1) ^ 0x8005 } else { crc << 1 };
            }
        }
        crc
    }

    fn encode_test_verbatim_flac(
        sr: u32,
        channels: u32,
        bps: u32,
        samples_interleaved: &[i32],
        block_size: usize,
        album_tag: Option<&str>,
    ) -> Vec<u8> {
        let total_frames = (samples_interleaved.len() / channels as usize) as u64;
        let mut hasher = Md5::new();
        let byte_w = (bps / 8) as usize;
        for &s in samples_interleaved {
            hasher.update(&s.to_le_bytes()[..byte_w]);
        }
        let md5_bytes: [u8; 16] = hasher.finalize().into();

        let mut out = Vec::new();
        out.extend_from_slice(b"fLaC");

        let has_vc = album_tag.is_some();
        out.push(if has_vc { 0x00 } else { 0x80 });
        out.extend_from_slice(&34u32.to_be_bytes()[1..4]);
        let bs = (block_size as u16).to_be_bytes();
        out.extend_from_slice(&bs);
        out.extend_from_slice(&bs);
        out.extend_from_slice(&[0u8; 6]);
        let packed = ((sr as u64) << 44)
            | (((channels as u64) - 1) << 41)
            | (((bps as u64) - 1) << 36)
            | total_frames;
        out.extend_from_slice(&packed.to_be_bytes());
        out.extend_from_slice(&md5_bytes);

        if let Some(alb) = album_tag {
            let vendor = b"fv_test";
            let entry = format!("ALBUM={alb}");
            let vc_len = 4 + vendor.len() + 4 + 4 + entry.len();
            out.push(0x84);
            out.extend_from_slice(&(vc_len as u32).to_be_bytes()[1..4]);
            out.extend_from_slice(&(vendor.len() as u32).to_le_bytes());
            out.extend_from_slice(vendor);
            out.extend_from_slice(&1u32.to_le_bytes());
            out.extend_from_slice(&(entry.len() as u32).to_le_bytes());
            out.extend_from_slice(entry.as_bytes());
        }

        let n_ch = channels as usize;
        let mut pos = 0usize;
        let mut frame_no = 0u64;
        while pos < total_frames as usize {
            let nf = block_size.min(total_frames as usize - pos);
            let mut hdr = Vec::new();
            hdr.push(0xFF);
            hdr.push(0xF8);
            let sr_code = match sr {
                44100 => 9u8,
                48000 => 10u8,
                96000 => 11u8,
                _ => 0u8,
            };
            hdr.push((7u8 << 4) | sr_code);
            let bps_code = match bps {
                16 => 4u8,
                24 => 6u8,
                32 => 7u8,
                _ => 4u8,
            };
            hdr.push((((n_ch as u8) - 1) << 4) | (bps_code << 1));
            // Single-byte UTF-8 frame number (< 128 frames in unit test)
            hdr.push(frame_no as u8);
            hdr.extend_from_slice(&((nf - 1) as u16).to_be_bytes());
            if sr_code == 0 {
                hdr.extend_from_slice(&(sr as u16).to_be_bytes());
            }
            let crc8 = test_crc8(&hdr);
            hdr.push(crc8);

            struct BitW {
                buf: Vec<u8>,
                acc: u64,
                bits: u32,
            }
            impl BitW {
                fn push(&mut self, val: u64, n: u32) {
                    self.acc = (self.acc << n) | (val & ((1u64 << n) - 1));
                    self.bits += n;
                    while self.bits >= 8 {
                        self.bits -= 8;
                        self.buf.push((self.acc >> self.bits) as u8);
                    }
                }
                fn finish(mut self) -> Vec<u8> {
                    if self.bits > 0 {
                        self.buf.push((self.acc << (8 - self.bits)) as u8);
                    }
                    self.buf
                }
            }

            let mut bw = BitW {
                buf: hdr,
                acc: 0,
                bits: 0,
            };
            for ch in 0..n_ch {
                bw.push(0, 1); // zero pad
                bw.push(1, 6); // VERBATIM subframe
                bw.push(0, 1); // no wasted bits
                for i in 0..nf {
                    let s = samples_interleaved[(pos + i) * n_ch + ch] as i64;
                    bw.push(s as u64, bps);
                }
            }
            let mut frame = bw.finish();
            let crc16 = test_crc16(&frame);
            frame.extend_from_slice(&crc16.to_be_bytes());
            out.extend_from_slice(&frame);

            pos += nf;
            frame_no += 1;
        }
        out
    }

    fn legacy_interleaved_stream_metrics(
        bytes: &[u8],
        filename: &str,
        mode: SpectralMode,
        seconds: Option<f64>,
    ) -> Value {
        let mut cursor = Cursor::new(bytes);
        let header = parse_flac_header_reader(&mut cursor).unwrap();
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

        stream_flac_blocks_reader_cancellable(Cursor::new(bytes), &header, None, |slab, n_frames, offset| {
            let mut block_max_abs: u32 = 0;
            for &s in slab {
                block_max_abs = block_max_abs.max(s.unsigned_abs());
            }
            peak_abs_int = peak_abs_int.max(block_max_abs);
            md5_acc.add_interleaved_i32(slab);
            ar_acc.add_interleaved_i32(slab);
            clip_acc.add_interleaved_i32(slab, block_max_abs as i64);
            dr_acc.add_interleaved_i32(slab);
            bdi_acc.add_block_i32(slab, n_frames, offset);
            if let Some(ref mut f_acc) = forensic_acc {
                f_acc.add_interleaved_i32(slab);
            }
            spec_acc.add_interleaved_i32(slab, n_frames, offset);
        })
        .unwrap();

        let peak = (peak_abs_int as f64) * scale;
        let md5 = md5_acc.finalize();
        let (clip, clip_stats) = clip_acc.finalize();
        let dr = dr_acc.finalize();
        let accuraterip = ar_acc.finalize();
        let forensic = forensic_acc.map(|mut f| f.finalize());
        let bdi = bdi_acc.finalize(forensic);
        let mut esp = spec_acc.finalize_3a();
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
        let mut out = json!({
            "archivo": filename,
            "ruta": filename,
            "meta": meta,
            "md5": md5,
            "accuraterip": accuraterip,
            "clip": clip,
            "dr": dr,
            "bdi": bdi,
            "esp": esp,
        });
        let _ = peak;
        finalize_track_verdict(out.as_object_mut().unwrap());
        out
    }

    #[test]
    fn planar_fusion_matches_legacy_interleaved_across_16_and_32bit() {
        for &(bps, block_sz) in &[(16u32, 4096usize), (32u32, 4608usize)] {
            let sr = 44100u32;
            let n_frames = 22_000usize;
            let scale = ((1u64 << (bps - 1)) as f64) * 0.45;
            let mut pcm = Vec::with_capacity(n_frames * 2);
            for i in 0..n_frames {
                let t = (i as f64) / (sr as f64);
                let l = (scale * (0.5 * (2.0 * PI * 440.0 * t).sin() + 0.3 * (2.0 * PI * 14500.0 * t).cos())).round() as i32;
                let r = (scale * (0.4 * (2.0 * PI * 660.0 * t).cos() + 0.3 * (2.0 * PI * 18100.0 * t).sin())).round() as i32;
                pcm.push(l);
                pcm.push(r);
            }
            let flac_bytes = encode_test_verbatim_flac(sr, 2, bps, &pcm, block_sz, Some("Planar Test"));

            let legacy = legacy_interleaved_stream_metrics(&flac_bytes, "test.flac", SpectralMode::Full, None);
            let (planar, grid_opt) = analyze_flac_bytes_with_spectrogram(
                &flac_bytes,
                "test.flac",
                SpectralMode::Full,
                None,
                64,
                32,
            );
            assert_eq!(planar, legacy, "bps={bps} block_sz={block_sz}");

            let ref_grid = spectrogram::compute_spectrogram_grid_bytes(&flac_bytes, 64, 32).unwrap();
            let got_grid = grid_opt.unwrap();
            assert_eq!(got_grid.grid_bytes, ref_grid.grid_bytes, "spectrogram parity bps={bps}");
        }
    }

    #[test]
    fn analyze_file_full_with_options_captures_bundle_and_parallel_finalize_parity() {
        let dir = std::env::temp_dir().join(format!("fv_lib_opts_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let sr = 44100u32;
        let n_frames = 16_384usize;
        let scale = 32767.0 * 0.4;
        let mut pcm = Vec::with_capacity(n_frames * 2);
        for i in 0..n_frames {
            let t = (i as f64) / (sr as f64);
            pcm.push((scale * (2.0 * PI * 880.0 * t).sin()).round() as i32);
            pcm.push((scale * (2.0 * PI * 1320.0 * t).cos()).round() as i32);
        }
        let flac_bytes = encode_test_verbatim_flac(sr, 2, 16, &pcm, 4096, Some("Bundle Album"));
        let path = dir.join("01_bundle.flac");
        std::fs::write(&path, &flac_bytes).unwrap();

        let seq = analyze_file_full_with_options(
            &path,
            SpectralMode::Full,
            None,
            None,
            &FileAnalysisOptions {
                capture_spectrogram: Some((48, 24)),
                capture_header_bundle: true,
                capture_picture: false,
                parallel_finalize: false,
            },
        );
        let par = analyze_file_full_with_options(
            &path,
            SpectralMode::Full,
            None,
            None,
            &FileAnalysisOptions {
                capture_spectrogram: Some((48, 24)),
                capture_header_bundle: true,
                capture_picture: false,
                parallel_finalize: true,
            },
        );
        assert_eq!(seq.result, par.result);
        assert_eq!(
            seq.spectrogram.as_ref().unwrap().grid_bytes,
            par.spectrogram.as_ref().unwrap().grid_bytes
        );
        assert_eq!(seq.bundle.unwrap().tags.album, "Bundle Album");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
