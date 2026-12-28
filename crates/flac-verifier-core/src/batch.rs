// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 FLAC VERIFIER Contributors
//! Zero-dependency LPT-scheduled parallel batch runner and two-phase NDJSON helpers.
//!
//! Mirrors `motor_flac.py`'s batch orchestration:
//! - Natural sort (`1, 2, ..., 10`) and AppleDouble `._*` sidecar filtering;
//! - Longest-Processing-Time (LPT) scheduling (largest FLAC files dispatched first)
//!   across a bounded `std::thread::scope` worker pool (`--workers`, default `<= 8`);
//! - Two-phase streaming: `Immediate` tracks emit as soon as they finish, while
//!   `Deferred` tracks wait for `apply_album_coherence` on the `indice_original`-sorted
//!   batch so tie-breaking is 100% deterministic regardless of thread completion order.

use std::cmp::Ordering as CmpOrdering;
use std::fs::{self, File};
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::thread;

use serde_json::{json, Value};

use crate::audio_io::{
    detect_format_reader, is_supported_audio_filename, is_supported_audio_path,
    parse_audio_header_from_open_file, read_audio_header_bundle_from_open_file,
};
use crate::cache::{cache_path, read_cache_with_meta, write_cache_with_meta};
use crate::flac_io::{hex_lower, normalize_path_fs, retry_io, FlacHeaderMetadataBundle};
use crate::spectral::SpectralMode;
use crate::spectrogram::SpectrogramGrid;
use crate::verdict::{apply_album_coherence, classify_batch_disposition, BatchDisposition};
use crate::{analyze_file_full_with_options, FileAnalysisOptions};
#[cfg(feature = "lab-telemetry")]
use crate::analyze_file_full_with_options_lab;

pub const MIN_FILES_PARALLEL: usize = 2;
pub const MAX_WORKERS: usize = 16;
const APPLEDOUBLE_MAGIC: [u8; 4] = [0x00, 0x05, 0x16, 0x07];

/// Default worker count capped at `MAX_WORKERS` (16) and bounded by `n_files`.
pub fn default_workers(n_files: usize) -> usize {
    let cpus = thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1);
    cpus.min(MAX_WORKERS).min(n_files).max(1)
}

/// Resolves effective worker count given optional user override (`0` = automatic).
pub fn resolve_workers(requested: usize, n_pending: usize) -> usize {
    if n_pending <= 1 {
        return 1;
    }
    let w = if requested > 0 {
        requested
    } else {
        default_workers(n_pending)
    };
    if (w > 1 && n_pending >= MIN_FILES_PARALLEL) || requested > 1 {
        w.min(n_pending)
    } else {
        1
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum NatToken {
    Num(u128),
    Text(String),
}

impl Ord for NatToken {
    fn cmp(&self, other: &Self) -> CmpOrdering {
        match (self, other) {
            (NatToken::Num(a), NatToken::Num(b)) => a.cmp(b),
            (NatToken::Text(a), NatToken::Text(b)) => a.cmp(b),
            (NatToken::Num(_), NatToken::Text(_)) => CmpOrdering::Less,
            (NatToken::Text(_), NatToken::Num(_)) => CmpOrdering::Greater,
        }
    }
}

impl PartialOrd for NatToken {
    fn partial_cmp(&self, other: &Self) -> Option<CmpOrdering> {
        Some(self.cmp(other))
    }
}

/// Natural sort key matching `motor_flac.py::natural_sort_key`.
pub fn natural_sort_key(name: &str) -> (Vec<NatToken>, String, String) {
    let mut tokens = Vec::new();
    let bytes = name.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() {
            let start = i;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
            let num = name[start..i].parse::<u128>().unwrap_or(u128::MAX);
            tokens.push(NatToken::Num(num));
        } else {
            let start = i;
            while i < bytes.len() && !bytes[i].is_ascii_digit() {
                i += 1;
            }
            tokens.push(NatToken::Text(name[start..i].to_lowercase()));
        }
    }
    (tokens, name.to_lowercase(), name.to_string())
}

/// True when `path` is a macOS AppleDouble resource-fork stub (`._*` + magic `00 05 16 07`).
pub fn is_appledouble_stub(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
        return false;
    };
    if !name.starts_with("._") {
        return false;
    }
    let norm = normalize_path_fs(path);
    let Ok(mut f) = File::open(&norm) else {
        return false;
    };
    let mut buf = [0u8; 4];
    std::io::Read::read_exact(&mut f, &mut buf).is_ok() && buf == APPLEDOUBLE_MAGIC
}

/// Collects supported lossless audio files (`.flac`, `.wav`, `.aif`, `.aiff`, `.m4a`, `.wv`)
/// from a single path or directory (natural-sorted, AppleDouble-filtered).
pub fn collect_flac_files(path: &Path) -> Result<Vec<PathBuf>, String> {
    let norm = normalize_path_fs(path);
    let meta = retry_io(|| fs::metadata(&norm)).map_err(|_| "Invalid path".to_string())?;
    if meta.is_file() {
        if is_supported_audio_path(path) {
            return Ok(vec![path.to_path_buf()]);
        }
        return Err("Invalid path".to_string());
    }
    if meta.is_dir() {
        let entries = retry_io(|| {
            let mut names = Vec::new();
            for entry in fs::read_dir(&norm)? {
                let entry = entry?;
                names.push(entry.file_name().to_string_lossy().into_owned());
            }
            Ok(names)
        })
        .map_err(|e| format!("Could not list folder (OSError: {e})"))?;

        let mut audio_names: Vec<String> = entries
            .into_iter()
            .filter(|f| is_supported_audio_filename(f))
            .collect();
        audio_names.sort_by_cached_key(|n| natural_sort_key(n));

        let files: Vec<PathBuf> = audio_names
            .into_iter()
            .map(|n| path.join(n))
            .filter(|p| !is_appledouble_stub(p))
            .collect();
        if files.is_empty() {
            return Err("No supported audio files found (.flac, .wav, .aif, .aiff, .m4a, .wv)".to_string());
        }
        return Ok(files);
    }
    Err("Invalid path".to_string())
}

#[inline]
fn is_deferred(val: &Value) -> bool {
    val.as_object()
        .is_some_and(|m| classify_batch_disposition(m) == BatchDisposition::Deferred)
}

/// Extra single-open metadata and single-pass spectrogram data optionally captured per track.
#[derive(Debug, Clone, Default)]
pub struct BatchTrackExtra {
    pub bundle: Option<FlacHeaderMetadataBundle>,
    pub spectrogram: Option<SpectrogramGrid>,
}

/// Optional per-track captures enabled during batch analysis.
#[derive(Debug, Clone, Default)]
pub struct BatchOptions {
    pub capture_spectrogram: Option<(usize, usize)>,
    pub capture_header_bundle: bool,
    pub capture_picture: bool,
}

pub struct BatchSummary {
    pub results: Vec<Value>,
    pub updated_by_coherence: usize,
    pub effective_workers: usize,
    pub from_cache: usize,
    pub cancelled: bool,
}

struct ProbeOutcome {
    orig_idx: usize,
    hit: Option<Value>,
    bundle: Option<FlacHeaderMetadataBundle>,
    cpath: Option<PathBuf>,
    meta: Option<fs::Metadata>,
    size: u64,
}

fn probe_single_track(
    orig_idx: usize,
    path: &Path,
    mode: SpectralMode,
    seconds: Option<f64>,
    use_cache: bool,
    options: &BatchOptions,
) -> ProbeOutcome {
    let norm = normalize_path_fs(path);
    if !use_cache {
        let meta = fs::metadata(&norm).ok();
        let size = meta.as_ref().map_or(0, fs::Metadata::len);
        return ProbeOutcome {
            orig_idx,
            hit: None,
            bundle: None,
            cpath: None,
            meta,
            size,
        };
    }

    let cpath = normalize_path_fs(&cache_path(path, mode, seconds));
    let mut file_meta: Option<fs::Metadata> = None;
    let mut hit: Option<Value> = None;
    let mut bundle_out: Option<FlacHeaderMetadataBundle> = None;

    if cpath.is_file() {
        if let Ok(file) = retry_io(|| File::open(&norm)) {
            file_meta = file.metadata().ok();
            let cap = if options.capture_header_bundle {
                64 * 1024
            } else {
                8 * 1024
            };
            let mut reader = BufReader::with_capacity(cap, file);
            if matches!(detect_format_reader(&mut reader), Ok(Some(_))) {
                if options.capture_header_bundle {
                    if let Ok(bundle) = read_audio_header_bundle_from_open_file(
                        path,
                        &mut reader,
                        options.capture_picture,
                    ) {
                        let has_md5 = bundle.header.md5_supported
                            && bundle.header.md5_bytes.iter().any(|&b| b != 0);
                        let md5_hex = has_md5.then(|| hex_lower(&bundle.header.md5_bytes));
                        if let Some(mut cached) = read_cache_with_meta(
                            path,
                            Some(&cpath),
                            file_meta.as_ref(),
                            md5_hex.as_deref(),
                            mode,
                            seconds,
                        ) {
                            if let Some(obj) = cached.as_object_mut() {
                                obj.insert("indice_original".into(), json!(orig_idx));
                            }
                            hit = Some(cached);
                            bundle_out = Some(bundle);
                        }
                    }
                } else if let Ok(hdr) = parse_audio_header_from_open_file(path, &mut reader) {
                    let has_md5 = hdr.md5_supported && hdr.md5_bytes.iter().any(|&b| b != 0);
                    let md5_hex = has_md5.then(|| hex_lower(&hdr.md5_bytes));
                    if let Some(mut cached) = read_cache_with_meta(
                        path,
                        Some(&cpath),
                        file_meta.as_ref(),
                        md5_hex.as_deref(),
                        mode,
                        seconds,
                    ) {
                        if let Some(obj) = cached.as_object_mut() {
                            obj.insert("indice_original".into(), json!(orig_idx));
                        }
                        hit = Some(cached);
                    }
                }
            }
        }
    }

    if hit.is_none() && file_meta.is_none() {
        file_meta = fs::metadata(&norm).ok();
    }
    let size = file_meta.as_ref().map_or(0, fs::Metadata::len);

    ProbeOutcome {
        orig_idx,
        hit,
        bundle: bundle_out,
        cpath: Some(cpath),
        meta: file_meta,
        size,
    }
}

/// Runs LPT-scheduled parallel analysis with optional per-track caching and
/// two-phase streaming:
/// - `on_result` is invoked immediately for `BatchDisposition::Immediate` tracks
///   (and cache hits) as soon as they are ready;
/// - `BatchDisposition::Deferred` tracks are held until all tracks finish, then
///   `apply_album_coherence` runs on the `indice_original`-ordered batch, and
///   each deferred track is emitted to `on_result`.
pub fn run_batch_two_phase<F>(
    files: &[PathBuf],
    mode: SpectralMode,
    seconds: Option<f64>,
    requested_workers: usize,
    use_cache: bool,
    on_start: impl FnMut(usize, usize, bool),
    on_result: F,
) -> BatchSummary
where
    F: FnMut(&Value),
{
    run_batch_two_phase_cancellable(
        files,
        mode,
        seconds,
        requested_workers,
        use_cache,
        None,
        on_start,
        on_result,
    )
}

/// Cancellable variant of `run_batch_two_phase`. When `cancel` becomes `true`,
/// workers stop picking new tracks cleanly and `BatchSummary.cancelled` is `true`
/// without running partial album coherence.
#[allow(clippy::too_many_arguments)]
pub fn run_batch_two_phase_cancellable<F>(
    files: &[PathBuf],
    mode: SpectralMode,
    seconds: Option<f64>,
    requested_workers: usize,
    use_cache: bool,
    cancel: Option<&AtomicBool>,
    on_start: impl FnMut(usize, usize, bool),
    on_result: F,
) -> BatchSummary
where
    F: FnMut(&Value),
{
    run_batch_two_phase_with_options(
        files,
        mode,
        seconds,
        requested_workers,
        use_cache,
        cancel,
        &BatchOptions::default(),
        on_start,
        on_result,
        |_, _| {},
    )
}

/// Lab-telemetry variant of `run_batch_two_phase` populating `esp._lab`
/// with disk caching forced off so `cache_rs` is never read or polluted.
#[cfg(feature = "lab-telemetry")]
#[allow(clippy::too_many_arguments)]
pub fn run_batch_two_phase_lab<F>(
    files: &[PathBuf],
    mode: SpectralMode,
    seconds: Option<f64>,
    requested_workers: usize,
    _use_cache: bool,
    on_start: impl FnMut(usize, usize, bool),
    on_result: F,
) -> BatchSummary
where
    F: FnMut(&Value),
{
    run_batch_two_phase_with_options_impl(
        files,
        mode,
        seconds,
        requested_workers,
        false,
        None,
        &BatchOptions::default(),
        on_start,
        on_result,
        |_, _| {},
        true,
    )
}

/// Lab-telemetry variant of `run_batch_two_phase_with_options` populating `esp._lab`
/// with disk caching forced off so `cache_rs` is never read or polluted.
#[cfg(feature = "lab-telemetry")]
#[allow(clippy::too_many_arguments)]
pub fn run_batch_two_phase_with_options_lab<F, E>(
    files: &[PathBuf],
    mode: SpectralMode,
    seconds: Option<f64>,
    requested_workers: usize,
    _use_cache: bool,
    cancel: Option<&AtomicBool>,
    options: &BatchOptions,
    on_start: impl FnMut(usize, usize, bool),
    on_result: F,
    on_extra: E,
) -> BatchSummary
where
    F: FnMut(&Value),
    E: FnMut(usize, BatchTrackExtra),
{
    run_batch_two_phase_with_options_impl(
        files,
        mode,
        seconds,
        requested_workers,
        false,
        cancel,
        options,
        on_start,
        on_result,
        on_extra,
        true,
    )
}

/// Options-driven LPT-scheduled batch runner emitting per-track `BatchTrackExtra`
/// (single-open header bundle/cover and single-pass `SpectrogramGrid`) alongside
/// standard two-phase verdict streaming.
#[allow(clippy::too_many_arguments)]
pub fn run_batch_two_phase_with_options<F, E>(
    files: &[PathBuf],
    mode: SpectralMode,
    seconds: Option<f64>,
    requested_workers: usize,
    use_cache: bool,
    cancel: Option<&AtomicBool>,
    options: &BatchOptions,
    on_start: impl FnMut(usize, usize, bool),
    on_result: F,
    on_extra: E,
) -> BatchSummary
where
    F: FnMut(&Value),
    E: FnMut(usize, BatchTrackExtra),
{
    run_batch_two_phase_with_options_impl(
        files,
        mode,
        seconds,
        requested_workers,
        use_cache,
        cancel,
        options,
        on_start,
        on_result,
        on_extra,
        false,
    )
}

#[allow(clippy::too_many_arguments)]
fn run_batch_two_phase_with_options_impl<F, E>(
    files: &[PathBuf],
    mode: SpectralMode,
    seconds: Option<f64>,
    requested_workers: usize,
    use_cache: bool,
    cancel: Option<&AtomicBool>,
    options: &BatchOptions,
    mut on_start: impl FnMut(usize, usize, bool),
    mut on_result: F,
    mut on_extra: E,
    lab_telemetry: bool,
) -> BatchSummary
where
    F: FnMut(&Value),
    E: FnMut(usize, BatchTrackExtra),
{
    let is_cancelled = || cancel.is_some_and(|c| c.load(Ordering::Relaxed));
    let total = files.len();
    if is_cancelled() {
        return BatchSummary {
            results: Vec::new(),
            updated_by_coherence: 0,
            effective_workers: 0,
            from_cache: 0,
            cancelled: true,
        };
    }

    let mut results_slot: Vec<Option<Value>> = vec![None; total];
    let mut extras_slot: Vec<Option<BatchTrackExtra>> = vec![None; total];
    let mut meta_slot: Vec<Option<fs::Metadata>> = vec![None; total];
    let mut cpath_slot: Vec<Option<PathBuf>> = vec![None; total];
    let mut deferred_indices: Vec<usize> = Vec::new();
    let mut pending: Vec<(usize, u64)> = Vec::new();
    let mut from_cache = 0usize;

    // 1. Parallel cache & file-size probe (eliminates sequential pre-scan stall).
    let probe_workers = if requested_workers > 0 {
        requested_workers.min(total)
    } else {
        default_workers(total)
    };
    let use_parallel_probe = probe_workers > 1 && ((use_cache && total >= 4) || total >= 64);

    if use_parallel_probe {
        let next_probe = AtomicUsize::new(0);
        let (ptx, prx) = mpsc::channel::<ProbeOutcome>();
        thread::scope(|scope| {
            for _ in 0..probe_workers {
                let tx_w = ptx.clone();
                let next_ref = &next_probe;
                scope.spawn(move || loop {
                    if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                        break;
                    }
                    let idx = next_ref.fetch_add(1, Ordering::Relaxed);
                    if idx >= total {
                        break;
                    }
                    let outcome = probe_single_track(
                        idx,
                        &files[idx],
                        mode,
                        seconds,
                        use_cache,
                        options,
                    );
                    let _ = tx_w.send(outcome);
                });
            }
            drop(ptx);
            for out in prx {
                let idx = out.orig_idx;
                meta_slot[idx] = out.meta;
                cpath_slot[idx] = out.cpath;
                if let Some(cached_val) = out.hit {
                    from_cache += 1;
                    results_slot[idx] = Some(cached_val);
                    extras_slot[idx] = Some(BatchTrackExtra {
                        bundle: out.bundle,
                        spectrogram: None,
                    });
                } else {
                    pending.push((idx, out.size));
                }
            }
        });
    } else {
        for (orig_idx, path) in files.iter().enumerate() {
            if is_cancelled() {
                return BatchSummary {
                    results: Vec::new(),
                    updated_by_coherence: 0,
                    effective_workers: 0,
                    from_cache,
                    cancelled: true,
                };
            }
            let out = probe_single_track(orig_idx, path, mode, seconds, use_cache, options);
            meta_slot[orig_idx] = out.meta;
            cpath_slot[orig_idx] = out.cpath;
            if let Some(cached_val) = out.hit {
                from_cache += 1;
                results_slot[orig_idx] = Some(cached_val);
                extras_slot[orig_idx] = Some(BatchTrackExtra {
                    bundle: out.bundle,
                    spectrogram: None,
                });
            } else {
                pending.push((orig_idx, out.size));
            }
        }
    }

    if is_cancelled() {
        return BatchSummary {
            results: Vec::new(),
            updated_by_coherence: 0,
            effective_workers: 0,
            from_cache,
            cancelled: true,
        };
    }

    let workers = resolve_workers(requested_workers, pending.len());
    on_start(total, workers, use_cache);

    // Emit immediate cache hits right after `inicio`.
    for (orig_idx, slot) in results_slot.iter().enumerate() {
        if is_cancelled() {
            return BatchSummary {
                results: Vec::new(),
                updated_by_coherence: 0,
                effective_workers: workers,
                from_cache,
                cancelled: true,
            };
        }
        if let Some(val) = slot {
            if is_deferred(val) {
                deferred_indices.push(orig_idx);
            } else {
                on_result(val);
                on_extra(orig_idx, extras_slot[orig_idx].take().unwrap_or_default());
            }
        }
    }

    // 2. LPT sort: largest files dispatched first to eliminate tail worker idle time.
    pending.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));

    let max_budget = if requested_workers > 0 {
        requested_workers
    } else {
        thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(1)
            .min(MAX_WORKERS)
    };

    if workers <= 1 {
        for &(orig_idx, _) in &pending {
            if is_cancelled() {
                return BatchSummary {
                    results: Vec::new(),
                    updated_by_coherence: 0,
                    effective_workers: workers,
                    from_cache,
                    cancelled: true,
                };
            }
            let path = &files[orig_idx];
            let file_opts = FileAnalysisOptions {
                capture_spectrogram: options.capture_spectrogram,
                capture_header_bundle: options.capture_header_bundle,
                capture_picture: options.capture_picture,
                parallel_finalize: max_budget >= 2,
            };
            #[cfg(feature = "lab-telemetry")]
            let mut out = if lab_telemetry {
                analyze_file_full_with_options_lab(path, mode, seconds, cancel, &file_opts)
            } else {
                analyze_file_full_with_options(path, mode, seconds, cancel, &file_opts)
            };
            #[cfg(not(feature = "lab-telemetry"))]
            let mut out = {
                let _ = lab_telemetry;
                analyze_file_full_with_options(path, mode, seconds, cancel, &file_opts)
            };
            if is_cancelled()
                || out
                    .result
                    .get("cancelled")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false)
            {
                return BatchSummary {
                    results: Vec::new(),
                    updated_by_coherence: 0,
                    effective_workers: workers,
                    from_cache,
                    cancelled: true,
                };
            }
            if use_cache {
                if let Some(obj) = out.result.as_object_mut() {
                    if !obj.contains_key("error") {
                        obj.insert("desde_cache".into(), json!(false));
                        let md5_hex = obj
                            .get("meta")
                            .and_then(|m| m.get("md5_hex"))
                            .and_then(|v| v.as_str())
                            .map(str::to_string);
                        write_cache_with_meta(
                            path,
                            cpath_slot[orig_idx].as_deref(),
                            meta_slot[orig_idx].as_ref(),
                            md5_hex.as_deref(),
                            mode,
                            seconds,
                            &out.result,
                        );
                    }
                }
            }
            if let Some(obj) = out.result.as_object_mut() {
                obj.insert("indice_original".into(), json!(orig_idx));
            }
            let extra = BatchTrackExtra {
                bundle: out.bundle,
                spectrogram: out.spectrogram,
            };
            if is_deferred(&out.result) {
                deferred_indices.push(orig_idx);
                extras_slot[orig_idx] = Some(extra);
            } else {
                on_result(&out.result);
                on_extra(orig_idx, extra);
            }
            results_slot[orig_idx] = Some(out.result);
        }
    } else {
        let next_idx = AtomicUsize::new(0);
        let active_tracks = AtomicUsize::new(0);
        let (tx, rx) = mpsc::channel::<(usize, Value, BatchTrackExtra)>();

        thread::scope(|scope| {
            for _ in 0..workers {
                let tx_w = tx.clone();
                let next_ref = &next_idx;
                let active_ref = &active_tracks;
                let pending_ref = &pending;
                let meta_ref = &meta_slot;
                let cpath_ref = &cpath_slot;
                scope.spawn(move || loop {
                    if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                        break;
                    }
                    let pos = next_ref.fetch_add(1, Ordering::Relaxed);
                    if pos >= pending_ref.len() {
                        break;
                    }
                    let orig_idx = pending_ref[pos].0;
                    let path = &files[orig_idx];
                    let prev_active = active_ref.fetch_add(1, Ordering::AcqRel);
                    let remaining_after = pending_ref.len().saturating_sub(pos + 1);
                    let can_par_fin =
                        remaining_after == 0 && (prev_active + 1) < max_budget;
                    let file_opts = FileAnalysisOptions {
                        capture_spectrogram: options.capture_spectrogram,
                        capture_header_bundle: options.capture_header_bundle,
                        capture_picture: options.capture_picture,
                        parallel_finalize: can_par_fin,
                    };
                    #[cfg(feature = "lab-telemetry")]
                    let mut out = if lab_telemetry {
                        analyze_file_full_with_options_lab(path, mode, seconds, cancel, &file_opts)
                    } else {
                        analyze_file_full_with_options(path, mode, seconds, cancel, &file_opts)
                    };
                    #[cfg(not(feature = "lab-telemetry"))]
                    let mut out =
                        analyze_file_full_with_options(path, mode, seconds, cancel, &file_opts);
                    active_ref.fetch_sub(1, Ordering::AcqRel);

                    if cancel.is_some_and(|c| c.load(Ordering::Relaxed))
                        || out
                            .result
                            .get("cancelled")
                            .and_then(|v| v.as_bool())
                            .unwrap_or(false)
                    {
                        break;
                    }
                    if use_cache {
                        if let Some(obj) = out.result.as_object_mut() {
                            if !obj.contains_key("error") {
                                obj.insert("desde_cache".into(), json!(false));
                                let md5_hex = obj
                                    .get("meta")
                                    .and_then(|m| m.get("md5_hex"))
                                    .and_then(|v| v.as_str())
                                    .map(str::to_string);
                                write_cache_with_meta(
                                    path,
                                    cpath_ref[orig_idx].as_deref(),
                                    meta_ref[orig_idx].as_ref(),
                                    md5_hex.as_deref(),
                                    mode,
                                    seconds,
                                    &out.result,
                                );
                            }
                        }
                    }
                    if let Some(obj) = out.result.as_object_mut() {
                        obj.insert("indice_original".into(), json!(orig_idx));
                    }
                    let extra = BatchTrackExtra {
                        bundle: out.bundle,
                        spectrogram: out.spectrogram,
                    };
                    let _ = tx_w.send((orig_idx, out.result, extra));
                });
            }
            drop(tx);

            for (orig_idx, val, extra) in rx {
                if !is_cancelled() {
                    if is_deferred(&val) {
                        deferred_indices.push(orig_idx);
                        extras_slot[orig_idx] = Some(extra);
                    } else {
                        on_result(&val);
                        on_extra(orig_idx, extra);
                    }
                }
                results_slot[orig_idx] = Some(val);
            }
        });
    }

    if is_cancelled() {
        return BatchSummary {
            results: Vec::new(),
            updated_by_coherence: 0,
            effective_workers: workers,
            from_cache,
            cancelled: true,
        };
    }

    // 3. Reassemble in deterministic `indice_original` order before album coherence.
    let mut batch: Vec<Value> = results_slot
        .into_iter()
        .enumerate()
        .map(|(i, opt)| {
            opt.unwrap_or_else(|| {
                json!({
                    "archivo": files[i]
                        .file_name()
                        .map(|s| s.to_string_lossy().into_owned())
                        .unwrap_or_default(),
                    "ruta": files[i].to_string_lossy().into_owned(),
                    "error": "could not get the analysis result",
                    "indice_original": i,
                })
            })
        })
        .collect();

    let updated = apply_album_coherence(&mut batch);

    // Emit deferred tracks in original album order after album coherence has run.
    deferred_indices.sort_unstable();
    for orig_idx in deferred_indices {
        on_result(&batch[orig_idx]);
        on_extra(orig_idx, extras_slot[orig_idx].take().unwrap_or_default());
    }

    BatchSummary {
        results: batch,
        updated_by_coherence: updated,
        effective_workers: workers,
        from_cache,
        cancelled: false,
    }
}

/// Runs LPT-scheduled parallel analysis on explicit file paths WITHOUT album coherence
/// (used by `--analyze --workers N` for fast multi-track parity & benchmarking).
pub fn analyze_files_parallel(
    files: &[PathBuf],
    mode: SpectralMode,
    seconds: Option<f64>,
    requested_workers: usize,
) -> Vec<Value> {
    analyze_files_parallel_impl(files, mode, seconds, requested_workers, false)
}

/// Lab-telemetry variant of `analyze_files_parallel` populating `esp._lab`.
#[cfg(feature = "lab-telemetry")]
pub fn analyze_files_parallel_lab(
    files: &[PathBuf],
    mode: SpectralMode,
    seconds: Option<f64>,
    requested_workers: usize,
) -> Vec<Value> {
    analyze_files_parallel_impl(files, mode, seconds, requested_workers, true)
}

fn analyze_files_parallel_impl(
    files: &[PathBuf],
    mode: SpectralMode,
    seconds: Option<f64>,
    requested_workers: usize,
    lab_telemetry: bool,
) -> Vec<Value> {
    let total = files.len();
    if total == 0 {
        return Vec::new();
    }
    let workers = resolve_workers(requested_workers, total);
    let max_budget = if requested_workers > 0 {
        requested_workers
    } else {
        thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(1)
            .min(MAX_WORKERS)
    };
    if workers <= 1 {
        let opts = FileAnalysisOptions {
            capture_spectrogram: None,
            capture_header_bundle: false,
            capture_picture: false,
            parallel_finalize: max_budget >= 2,
        };
        #[cfg(not(feature = "lab-telemetry"))]
        let _ = lab_telemetry;
        return files
            .iter()
            .map(|p| {
                #[cfg(feature = "lab-telemetry")]
                if lab_telemetry {
                    return analyze_file_full_with_options_lab(p, mode, seconds, None, &opts)
                        .result;
                }
                analyze_file_full_with_options(p, mode, seconds, None, &opts).result
            })
            .collect();
    }

    let mut order: Vec<(usize, u64)> = files
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let sz = fs::metadata(normalize_path_fs(p))
                .map(|m| m.len())
                .unwrap_or(0);
            (i, sz)
        })
        .collect();
    order.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));

    let mut slots: Vec<Option<Value>> = vec![None; total];
    let next_idx = AtomicUsize::new(0);
    let active_tracks = AtomicUsize::new(0);
    let (tx, rx) = mpsc::channel::<(usize, Value)>();

    thread::scope(|scope| {
        for _ in 0..workers {
            let tx_w = tx.clone();
            let next_ref = &next_idx;
            let active_ref = &active_tracks;
            let order_ref = &order;
            scope.spawn(move || loop {
                let pos = next_ref.fetch_add(1, Ordering::Relaxed);
                if pos >= order_ref.len() {
                    break;
                }
                let orig_idx = order_ref[pos].0;
                let prev_active = active_ref.fetch_add(1, Ordering::AcqRel);
                let remaining_after = order_ref.len().saturating_sub(pos + 1);
                let can_par_fin = remaining_after == 0 && (prev_active + 1) < max_budget;
                let opts = FileAnalysisOptions {
                    capture_spectrogram: None,
                    capture_header_bundle: false,
                    capture_picture: false,
                    parallel_finalize: can_par_fin,
                };
                #[cfg(feature = "lab-telemetry")]
                let res = if lab_telemetry {
                    analyze_file_full_with_options_lab(&files[orig_idx], mode, seconds, None, &opts)
                        .result
                } else {
                    analyze_file_full_with_options(&files[orig_idx], mode, seconds, None, &opts)
                        .result
                };
                #[cfg(not(feature = "lab-telemetry"))]
                let res =
                    analyze_file_full_with_options(&files[orig_idx], mode, seconds, None, &opts)
                        .result;
                active_ref.fetch_sub(1, Ordering::AcqRel);
                let _ = tx_w.send((orig_idx, res));
            });
        }
        drop(tx);
        for (orig_idx, res) in rx {
            slots[orig_idx] = Some(res);
        }
    });

    slots
        .into_iter()
        .map(|v| v.unwrap_or(Value::Null))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cache::CACHE_ENV_VAR;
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

    fn make_verbatim_flac(n_frames: usize, album_tag: &str, freq_hz: f64) -> Vec<u8> {
        let sr = 44100u32;
        let channels = 2u32;
        let bps = 16u32;
        let mut pcm = Vec::with_capacity(n_frames * 2);
        for i in 0..n_frames {
            let t = (i as f64) / (sr as f64);
            let v = (14000.0 * (2.0 * PI * freq_hz * t).sin()).round() as i32;
            pcm.push(v);
            pcm.push(-v);
        }
        let mut hasher = Md5::new();
        for &s in &pcm {
            hasher.update(&s.to_le_bytes()[..2]);
        }
        let md5_bytes: [u8; 16] = hasher.finalize().into();

        let mut out = Vec::new();
        out.extend_from_slice(b"fLaC");
        out.push(0x00);
        out.extend_from_slice(&34u32.to_be_bytes()[1..4]);
        let bs = (n_frames as u16).to_be_bytes();
        out.extend_from_slice(&bs);
        out.extend_from_slice(&bs);
        out.extend_from_slice(&[0u8; 6]);
        let packed = ((sr as u64) << 44)
            | (((channels as u64) - 1) << 41)
            | (((bps as u64) - 1) << 36)
            | (n_frames as u64);
        out.extend_from_slice(&packed.to_be_bytes());
        out.extend_from_slice(&md5_bytes);

        let vendor = b"fv_batch_test";
        let entry = format!("ALBUM={album_tag}");
        let vc_len = 4 + vendor.len() + 4 + 4 + entry.len();
        out.push(0x84);
        out.extend_from_slice(&(vc_len as u32).to_be_bytes()[1..4]);
        out.extend_from_slice(&(vendor.len() as u32).to_le_bytes());
        out.extend_from_slice(vendor);
        out.extend_from_slice(&1u32.to_le_bytes());
        out.extend_from_slice(&(entry.len() as u32).to_le_bytes());
        out.extend_from_slice(entry.as_bytes());

        let mut frame = vec![0xFF, 0xF8, (7u8 << 4) | 9u8, (1u8 << 4) | (4u8 << 1), 0x00];
        frame.extend_from_slice(&((n_frames - 1) as u16).to_be_bytes());
        frame.push(test_crc8(&frame));
        for ch in 0..2usize {
            frame.push(0x02); // zero pad(1) + verbatim(6=000001) + wasted=0(1) -> 0b0_000001_0 = 0x02
            for i in 0..n_frames {
                let b = (pcm[i * 2 + ch] as i16).to_be_bytes();
                frame.extend_from_slice(&b);
            }
        }
        let crc16 = test_crc16(&frame);
        frame.extend_from_slice(&crc16.to_be_bytes());
        out.extend_from_slice(&frame);
        out
    }

    #[test]
    fn natural_sort_orders_track_numbers_numerically() {
        let mut names = vec!["10_end.flac", "2_two.flac", "1_one.flac", "20_last.flac"];
        names.sort_by_cached_key(|n| natural_sort_key(n));
        assert_eq!(names, vec!["1_one.flac", "2_two.flac", "10_end.flac", "20_last.flac"]);
    }

    #[test]
    fn batch_with_options_handles_cache_hits_misses_lpt_extra_and_indice_order() {
        let _guard = crate::cache::TEST_CACHE_ENV_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("fv_batch_opts_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("cache")).unwrap();
        let prev_env = std::env::var_os(CACHE_ENV_VAR);
        std::env::set_var(CACHE_ENV_VAR, dir.join("cache"));

        // Different frame sizes exercise LPT descending size order.
        let p0 = dir.join("01_small.flac");
        let p1 = dir.join("02_large.flac");
        let p2 = dir.join("03_medium.flac");
        let p3 = dir.join("04_extra.flac");
        fs::write(&p0, make_verbatim_flac(8192, "Test Album", 1000.0)).unwrap();
        fs::write(&p1, make_verbatim_flac(24576, "Test Album", 2000.0)).unwrap();
        fs::write(&p2, make_verbatim_flac(16384, "Test Album", 3000.0)).unwrap();
        fs::write(&p3, make_verbatim_flac(12288, "Test Album", 4000.0)).unwrap();
        let files = vec![p0.clone(), p1.clone(), p2.clone(), p3.clone()];

        let opts = BatchOptions {
            capture_spectrogram: Some((32, 16)),
            capture_header_bundle: true,
            capture_picture: false,
        };

        // Pass 1: cold cache populate (all misses -> spectrograms + bundles captured).
        let mut r1 = Vec::new();
        let mut e1 = Vec::new();
        let s1 = run_batch_two_phase_with_options(
            &files,
            SpectralMode::Full,
            None,
            4,
            true,
            None,
            &opts,
            |total, workers, cache| {
                assert_eq!(total, 4);
                assert!(workers >= 2);
                assert!(cache);
            },
            |v| r1.push(v["indice_original"].as_u64().unwrap() as usize),
            |idx, extra| {
                assert!(extra.bundle.is_some());
                assert!(extra.spectrogram.is_some());
                assert_eq!(extra.bundle.as_ref().unwrap().tags.album, "Test Album");
                e1.push(idx);
            },
        );
        assert_eq!(s1.from_cache, 0);
        assert_eq!(s1.results.len(), 4);
        for (i, res) in s1.results.iter().enumerate() {
            assert_eq!(res["indice_original"].as_u64().unwrap() as usize, i);
        }
        assert_eq!(r1.len(), 4);
        assert_eq!(e1.len(), 4);

        // Mutate p2 on disk so Pass 2 has 3 cache hits and 1 cache miss.
        fs::write(&p2, make_verbatim_flac(20480, "Test Album", 3500.0)).unwrap();
        let mut r2 = Vec::new();
        let mut e2_hits = 0usize;
        let mut e2_misses = 0usize;
        let s2 = run_batch_two_phase_with_options(
            &files,
            SpectralMode::Full,
            None,
            4,
            true,
            None,
            &opts,
            |_, _, _| {},
            |v| r2.push(v["indice_original"].as_u64().unwrap() as usize),
            |idx, extra| {
                assert!(extra.bundle.is_some());
                if idx == 2 {
                    assert!(extra.spectrogram.is_some());
                    e2_misses += 1;
                } else {
                    e2_hits += 1;
                }
            },
        );
        assert_eq!(s2.from_cache, 3);
        assert_eq!(e2_hits, 3);
        assert_eq!(e2_misses, 1);
        for (i, res) in s2.results.iter().enumerate() {
            assert_eq!(res["indice_original"].as_u64().unwrap() as usize, i);
        }

        if let Some(prev) = prev_env {
            std::env::set_var(CACHE_ENV_VAR, prev);
        } else {
            std::env::remove_var(CACHE_ENV_VAR);
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(feature = "lab-telemetry")]
    #[test]
    fn batch_lab_populates_lab_and_never_reads_or_writes_cache() {
        let _guard = crate::cache::TEST_CACHE_ENV_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("fv_batch_lab_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let cache_dir = dir.join("cache");
        fs::create_dir_all(&cache_dir).unwrap();
        let prev_env = std::env::var_os(CACHE_ENV_VAR);
        std::env::set_var(CACHE_ENV_VAR, &cache_dir);

        let p0 = dir.join("01_lab.flac");
        fs::write(&p0, make_verbatim_flac(16384, "Lab Album", 1000.0)).unwrap();
        let files = vec![p0.clone()];

        // 1. Cold lab run: must force cache off and write 0 cache files.
        let sum = run_batch_two_phase_lab(
            &files,
            SpectralMode::Full,
            None,
            1,
            true,
            |_, _, cache_enabled| assert!(!cache_enabled, "lab batch must force cache off"),
            |v| assert!(v["esp"].get("_lab").is_some()),
        );
        assert_eq!(sum.from_cache, 0);
        assert!(sum.results[0]["esp"].get("_lab").is_some());
        assert_eq!(
            fs::read_dir(&cache_dir).unwrap().count(),
            0,
            "lab batch must never write cache files"
        );

        // 2. Seed a normal cache entry, then run lab again: must neither read nor overwrite it.
        let seed_sum = run_batch_two_phase(
            &files,
            SpectralMode::Full,
            None,
            1,
            true,
            |_, _, cache_enabled| assert!(cache_enabled),
            |v| assert!(v["esp"].get("_lab").is_none()),
        );
        assert_eq!(seed_sum.from_cache, 0);
        fn collect_files_rec(root: &Path, out: &mut Vec<PathBuf>) {
            for e in fs::read_dir(root).unwrap().filter_map(Result::ok) {
                let p = e.path();
                if p.is_dir() {
                    collect_files_rec(&p, out);
                } else {
                    out.push(p);
                }
            }
            out.sort();
        }
        let mut entries = Vec::new();
        collect_files_rec(&cache_dir, &mut entries);
        assert_eq!(entries.len(), 1, "expected 1 seeded cache file");
        let cached_bytes_before = fs::read(&entries[0]).unwrap();

        let lab_after_seed = run_batch_two_phase_lab(
            &files,
            SpectralMode::Full,
            None,
            1,
            true,
            |_, _, cache_enabled| assert!(!cache_enabled, "lab batch must force cache off"),
            |v| assert!(v["esp"].get("_lab").is_some()),
        );
        assert_eq!(lab_after_seed.from_cache, 0);
        assert!(lab_after_seed.results[0]["esp"].get("_lab").is_some());
        let mut entries_after = Vec::new();
        collect_files_rec(&cache_dir, &mut entries_after);
        assert_eq!(entries_after, entries, "lab batch must not add cache files");
        assert_eq!(
            fs::read(&entries[0]).unwrap(),
            cached_bytes_before,
            "lab batch must not overwrite pre-existing cache entries"
        );

        // 3. Subsequent normal run still hits the untouched normal cache entry without `_lab`.
        let hit_sum = run_batch_two_phase(
            &files,
            SpectralMode::Full,
            None,
            1,
            true,
            |_, _, _| {},
            |v| assert!(v["esp"].get("_lab").is_none()),
        );
        assert_eq!(hit_sum.from_cache, 1);
        assert!(hit_sum.results[0]["esp"].get("_lab").is_none());

        let par = analyze_files_parallel_lab(&files, SpectralMode::Full, None, 1);
        assert!(par[0]["esp"].get("_lab").is_some());

        if let Some(prev) = prev_env {
            std::env::set_var(CACHE_ENV_VAR, prev);
        } else {
            std::env::remove_var(CACHE_ENV_VAR);
        }
        let _ = fs::remove_dir_all(&dir);
    }
}
