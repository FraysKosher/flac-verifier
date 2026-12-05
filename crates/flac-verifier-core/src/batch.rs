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
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::thread;

use serde_json::{json, Value};

use crate::{analyze_file_full, analyze_file_full_cancellable};
use crate::cache::{cache_path, read_cache, write_cache};
use crate::flac_io::{
    normalize_path_fs, parse_flac_header_reader, retry_io, verify_signature_reader,
};
use crate::spectral::SpectralMode;
use crate::verdict::{apply_album_coherence, classify_batch_disposition, BatchDisposition};

pub const MIN_FILES_PARALLEL: usize = 3;
pub const MAX_WORKERS: usize = 8;
const APPLEDOUBLE_MAGIC: [u8; 4] = [0x00, 0x05, 0x16, 0x07];

/// Default worker count capped at `MAX_WORKERS` (8) matching `motor_flac.py`.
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
    if w > 1 && n_pending >= MIN_FILES_PARALLEL {
        w.min(n_pending)
    } else if requested > 1 {
        // Honour explicit `--workers N` even on 2 files when user asks for it.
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
    f.read_exact(&mut buf).is_ok() && buf == APPLEDOUBLE_MAGIC
}

/// Collects `.flac` files from a single path or directory (natural-sorted, AppleDouble-filtered).
pub fn collect_flac_files(path: &Path) -> Result<Vec<PathBuf>, String> {
    let norm = normalize_path_fs(path);
    let meta = retry_io(|| fs::metadata(&norm)).map_err(|_| "Invalid path".to_string())?;
    if meta.is_file() {
        let is_flac = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("flac"));
        if is_flac {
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

        let mut flac_names: Vec<String> = entries
            .into_iter()
            .filter(|f| f.to_ascii_lowercase().ends_with(".flac"))
            .collect();
        flac_names.sort_by_cached_key(|n| natural_sort_key(n));

        let files: Vec<PathBuf> = flac_names
            .into_iter()
            .map(|n| path.join(n))
            .filter(|p| !is_appledouble_stub(p))
            .collect();
        if files.is_empty() {
            return Err("No .flac files found".to_string());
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

pub struct BatchSummary {
    pub results: Vec<Value>,
    pub updated_by_coherence: usize,
    pub effective_workers: usize,
    pub from_cache: usize,
    pub cancelled: bool,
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
    mut on_start: impl FnMut(usize, usize, bool),
    mut on_result: F,
) -> BatchSummary
where
    F: FnMut(&Value),
{
    let is_cancelled = || cancel.is_some_and(|c| c.load(Ordering::Relaxed));
    let total = files.len();
    let mut results_slot: Vec<Option<Value>> = vec![None; total];
    let mut deferred_indices: Vec<usize> = Vec::new();
    let mut pending: Vec<(usize, u64)> = Vec::new();
    let mut from_cache = 0usize;

    // 1. Fast cache pre-scan (avoids decoding already-verified tracks).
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
        let mut hit: Option<Value> = None;
        let mut known_size: Option<u64> = None;
        if use_cache {
            let cpath = normalize_path_fs(&cache_path(path, mode, seconds));
            if cpath.is_file() {
                let norm = normalize_path_fs(path);
                if let Ok(file) = retry_io(|| File::open(&norm)) {
                    known_size = file.metadata().ok().map(|m| m.len());
                    let mut reader = BufReader::with_capacity(8 * 1024, file);
                    if verify_signature_reader(&mut reader)
                        && reader.seek(SeekFrom::Start(0)).is_ok()
                    {
                        if let Ok(hdr) = parse_flac_header_reader(&mut reader) {
                            let meta = hdr.to_metadata();
                            if let Some(mut cached) =
                                read_cache(path, meta.md5_hex.as_deref(), mode, seconds)
                            {
                                if let Some(obj) = cached.as_object_mut() {
                                    obj.insert("indice_original".into(), json!(orig_idx));
                                }
                                hit = Some(cached);
                            }
                        }
                    }
                }
            }
        }
        if let Some(cached_val) = hit {
            from_cache += 1;
            results_slot[orig_idx] = Some(cached_val);
        } else {
            let sz = known_size.unwrap_or_else(|| {
                fs::metadata(normalize_path_fs(path))
                    .map(|m| m.len())
                    .unwrap_or(0)
            });
            pending.push((orig_idx, sz));
        }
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
            }
        }
    }

    // 2. LPT sort: largest files dispatched first to eliminate tail worker idle time.
    pending.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));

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
            let mut val = analyze_file_full_cancellable(path, mode, seconds, cancel);
            if is_cancelled() || val.get("cancelled").and_then(|v| v.as_bool()).unwrap_or(false) {
                return BatchSummary {
                    results: Vec::new(),
                    updated_by_coherence: 0,
                    effective_workers: workers,
                    from_cache,
                    cancelled: true,
                };
            }
            if use_cache {
                if let Some(obj) = val.as_object_mut() {
                    if !obj.contains_key("error") {
                        obj.insert("desde_cache".into(), json!(false));
                        let md5_hex = obj
                            .get("meta")
                            .and_then(|m| m.get("md5_hex"))
                            .and_then(|v| v.as_str())
                            .map(|s| s.to_string());
                        write_cache(path, md5_hex.as_deref(), mode, seconds, &Value::Object(obj.clone()));
                    }
                }
            }
            if let Some(obj) = val.as_object_mut() {
                obj.insert("indice_original".into(), json!(orig_idx));
            }
            if is_deferred(&val) {
                deferred_indices.push(orig_idx);
            } else {
                on_result(&val);
            }
            results_slot[orig_idx] = Some(val);
        }
    } else {
        let next_idx = AtomicUsize::new(0);
        let (tx, rx) = mpsc::channel::<(usize, Value)>();

        thread::scope(|scope| {
            for _ in 0..workers {
                let tx_w = tx.clone();
                let next_ref = &next_idx;
                let pending_ref = &pending;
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
                    let mut val = analyze_file_full_cancellable(path, mode, seconds, cancel);
                    if cancel.is_some_and(|c| c.load(Ordering::Relaxed))
                        || val.get("cancelled").and_then(|v| v.as_bool()).unwrap_or(false)
                    {
                        break;
                    }
                    if use_cache {
                        if let Some(obj) = val.as_object_mut() {
                            if !obj.contains_key("error") {
                                obj.insert("desde_cache".into(), json!(false));
                                let md5_hex = obj
                                    .get("meta")
                                    .and_then(|m| m.get("md5_hex"))
                                    .and_then(|v| v.as_str())
                                    .map(|s| s.to_string());
                                write_cache(
                                    path,
                                    md5_hex.as_deref(),
                                    mode,
                                    seconds,
                                    &Value::Object(obj.clone()),
                                );
                            }
                        }
                    }
                    if let Some(obj) = val.as_object_mut() {
                        obj.insert("indice_original".into(), json!(orig_idx));
                    }
                    let _ = tx_w.send((orig_idx, val));
                });
            }
            drop(tx);

            for (orig_idx, val) in rx {
                if !is_cancelled() {
                    if is_deferred(&val) {
                        deferred_indices.push(orig_idx);
                    } else {
                        on_result(&val);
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
    let total = files.len();
    if total == 0 {
        return Vec::new();
    }
    let workers = resolve_workers(requested_workers, total);
    if workers <= 1 {
        return files
            .iter()
            .map(|p| analyze_file_full(p, mode, seconds))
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
    let (tx, rx) = mpsc::channel::<(usize, Value)>();

    thread::scope(|scope| {
        for _ in 0..workers {
            let tx_w = tx.clone();
            let next_ref = &next_idx;
            let order_ref = &order;
            scope.spawn(move || loop {
                let pos = next_ref.fetch_add(1, Ordering::Relaxed);
                if pos >= order_ref.len() {
                    break;
                }
                let orig_idx = order_ref[pos].0;
                let res = analyze_file_full(&files[orig_idx], mode, seconds);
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

    #[test]
    fn natural_sort_orders_track_numbers_numerically() {
        let mut names = vec!["10_end.flac", "2_two.flac", "1_one.flac", "20_last.flac"];
        names.sort_by_cached_key(|n| natural_sort_key(n));
        assert_eq!(names, vec!["1_one.flac", "2_two.flac", "10_end.flac", "20_last.flac"]);
    }
}
