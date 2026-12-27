// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 FLAC VERIFIER Contributors
//! Zero-dependency WebAssembly (`wasm32-unknown-unknown`) C-ABI entry point
//! for FLAC VERIFIER Engine 17.6.
//!
//! Exports:
//! - `fv_engine_version_ptr` / `fv_engine_version_len`
//! - `fv_alloc` / `fv_dealloc`
//! - `fv_ensure_input_buf` / `fv_input_buf_release` / `fv_input_buf_cap`
//! - `fv_result_ptr` / `fv_result_len` / `fv_result_clear`
//! - `fv_analyze_flac`           -> full Engine 18.0 forensic JSON (FLAC 8/16/24/32-bit, WAV/RF64, AIFF/AIFC)
//! - `fv_analyze_and_spectrogram`-> single-pass forensic JSON + `[height, width]` u8 dBFS grid
//! - `fv_apply_album_coherence`  -> album-level coherence over a JSON array of tracks
//! - `fv_spectrogram_grid`       -> compact binary header (32 B) + `[height, width]` u8 dBFS grid
//! - `fv_build_diagnostic_json`  -> privacy-sanitized diagnostic JSON + GitHub Issue Form URL

use std::alloc::{alloc, dealloc, Layout};
use std::cell::RefCell;
use std::io::Write;
use std::slice;

use flac_verifier_core::diagnostic::{
    build_album_diagnostic, build_track_diagnostic, build_verdict_issue_url, DiagnosticContext,
};
use flac_verifier_core::spectral::SpectralMode;
use flac_verifier_core::spectrogram::compute_spectrogram_grid_bytes;
use flac_verifier_core::verdict::apply_album_coherence;
use flac_verifier_core::{
    analyze_flac_bytes, analyze_flac_bytes_with_spectrogram, ENGINE_VERSION,
};
use serde_json::{json, Value};

/// Maximum reusable input scratch capacity retained across calls per worker (8 MiB).
/// Larger tracks shrink the buffer immediately after analysis so multi-worker pools
/// do not permanently pin large allocations in WASM linear memory.
const MAX_RETAINED_WASM_INPUT_BYTES: usize = 8 * 1024 * 1024;

thread_local! {
    static RESULT_BUF: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
    static INPUT_BUF: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

fn with_result_buf<F>(f: F) -> usize
where
    F: FnOnce(&mut Vec<u8>),
{
    RESULT_BUF.with(|cell| {
        let mut buf = cell.borrow_mut();
        buf.clear();
        f(&mut buf);
        buf.len()
    })
}

fn store_json(val: &Value) -> usize {
    with_result_buf(|out| {
        if let Err(e) = serde_json::to_writer(&mut *out, val) {
            out.clear();
            let _ = out.write_all(format!(r#"{{"error":"serialization failed: {e}"}}"#).as_bytes());
        }
    })
}

#[no_mangle]
pub extern "C" fn fv_engine_version_ptr() -> *const u8 {
    ENGINE_VERSION.as_ptr()
}

#[no_mangle]
pub extern "C" fn fv_engine_version_len() -> usize {
    ENGINE_VERSION.len()
}

/// Allocates a linear-memory byte buffer of length `len` for host writes.
#[no_mangle]
pub extern "C" fn fv_alloc(len: usize) -> *mut u8 {
    if len == 0 {
        return core::ptr::null_mut();
    }
    let Ok(layout) = Layout::from_size_align(len, 16) else {
        return core::ptr::null_mut();
    };
    // SAFETY: `len > 0` and alignment is a valid power of two.
    unsafe { alloc(layout) }
}

/// Releases a buffer previously allocated by `fv_alloc`.
///
/// # Safety
/// `(ptr, len)` must have been returned by `fv_alloc(len)` and not yet freed.
#[no_mangle]
pub unsafe extern "C" fn fv_dealloc(ptr: *mut u8, len: usize) {
    if ptr.is_null() || len == 0 {
        return;
    }
    if let Ok(layout) = Layout::from_size_align(len, 16) {
        // SAFETY: caller guarantees `(ptr, len)` came from `fv_alloc(len)`.
        unsafe { dealloc(ptr, layout) };
    }
}

#[no_mangle]
pub extern "C" fn fv_result_ptr() -> *const u8 {
    RESULT_BUF.with(|cell| cell.borrow().as_ptr())
}

#[no_mangle]
pub extern "C" fn fv_result_len() -> usize {
    RESULT_BUF.with(|cell| cell.borrow().len())
}

/// Releases the last output buffer immediately to keep 32-bit WASM memory flat.
#[no_mangle]
pub extern "C" fn fv_result_clear() {
    RESULT_BUF.with(|cell| {
        let mut buf = cell.borrow_mut();
        buf.clear();
        buf.shrink_to_fit();
    });
}

/// Ensures the reusable thread-local input buffer has at least `len` bytes of
/// capacity and returns its writable linear-memory pointer (or null if `len == 0`).
#[no_mangle]
pub extern "C" fn fv_ensure_input_buf(len: usize) -> *mut u8 {
    if len == 0 || len > (isize::MAX as usize) {
        return core::ptr::null_mut();
    }
    INPUT_BUF.with(|cell| {
        let mut buf = cell.borrow_mut();
        buf.clear();
        if buf.capacity() < len {
            buf.reserve_exact(len);
        }
        buf.as_mut_ptr()
    })
}

/// Shrinks the reusable input buffer when its capacity exceeds
/// `MAX_RETAINED_WASM_INPUT_BYTES` (8 MiB) so large tracks do not stay pinned.
#[no_mangle]
pub extern "C" fn fv_input_buf_release() {
    INPUT_BUF.with(|cell| {
        let mut buf = cell.borrow_mut();
        buf.clear();
        if buf.capacity() > MAX_RETAINED_WASM_INPUT_BYTES {
            buf.shrink_to_fit();
        }
    });
}

/// Returns the current retained capacity of the reusable input buffer in bytes.
#[no_mangle]
pub extern "C" fn fv_input_buf_cap() -> usize {
    INPUT_BUF.with(|cell| cell.borrow().capacity())
}

/// Runs full Engine 17.6 forensic analysis over in-memory FLAC bytes.
///
/// `mode_code`: `0` = full, `1` = center, `2` = seconds.
/// `seconds`: positive duration when `mode_code == 2`, ignored otherwise.
/// Returns the byte length of the UTF-8 JSON result stored at `fv_result_ptr()`.
/// # Safety
/// When non-null, `data_ptr` and `name_ptr` must point to valid initialized memory
/// of lengths `data_len` and `name_len` respectively.
#[no_mangle]
pub unsafe extern "C" fn fv_analyze_flac(
    data_ptr: *const u8,
    data_len: usize,
    name_ptr: *const u8,
    name_len: usize,
    mode_code: u32,
    seconds: f64,
) -> usize {
    let bytes: &[u8] = if data_ptr.is_null() || data_len == 0 || data_len > (isize::MAX as usize) {
        &[]
    } else {
        // SAFETY: host allocated and populated `[data_ptr .. data_ptr + data_len]`.
        unsafe { slice::from_raw_parts(data_ptr, data_len) }
    };
    let filename = if name_ptr.is_null() || name_len == 0 || name_len > (isize::MAX as usize) {
        "track.flac".to_string()
    } else {
        // SAFETY: host allocated and populated `[name_ptr .. name_ptr + name_len]`.
        let raw = unsafe { slice::from_raw_parts(name_ptr, name_len) };
        String::from_utf8_lossy(raw).into_owned()
    };

    let mode = match mode_code {
        1 => SpectralMode::Center,
        2 => SpectralMode::Seconds,
        _ => SpectralMode::Full,
    };
    let sec_opt = if mode == SpectralMode::Seconds && seconds.is_finite() && seconds > 0.0 {
        Some(seconds)
    } else {
        None
    };

    let result = analyze_flac_bytes(bytes, &filename, mode, sec_opt);
    store_json(&result)
}

/// Runs full Engine 17.6 forensic analysis AND computes a `[height, width]` uint8
/// dBFS spectrogram grid over in-memory FLAC bytes in a single decode pass.
///
/// Binary layout stored at `fv_result_ptr()`:
/// - `0..4`           `json_len: u32` (LE)
/// - `4..8`           `spec_status: u32` (LE; `1` = grid present, `0` = absent)
/// - `8..8+json_len`  UTF-8 JSON analysis result
/// - If `spec_status == 1`, immediately following the JSON bytes:
///   - `0..4`   `width: u32` (LE)
///   - `4..8`   `height: u32` (LE)
///   - `8..12`  `sample_rate: u32` (LE)
///   - `12..20` `duration_s: f64` (LE)
///   - `20..24` `min_db: f32` (LE)
///   - `24..28` `max_db: f32` (LE)
///   - `28..`   `grid_bytes: [u8; width * height]`
/// # Safety
/// When non-null, `data_ptr` and `name_ptr` must point to valid initialized memory
/// of lengths `data_len` and `name_len` respectively.
#[no_mangle]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn fv_analyze_and_spectrogram(
    data_ptr: *const u8,
    data_len: usize,
    name_ptr: *const u8,
    name_len: usize,
    mode_code: u32,
    seconds: f64,
    width: u32,
    height: u32,
) -> usize {
    let bytes: &[u8] = if data_ptr.is_null() || data_len == 0 || data_len > (isize::MAX as usize) {
        &[]
    } else {
        // SAFETY: host allocated and populated `[data_ptr .. data_ptr + data_len]`.
        unsafe { slice::from_raw_parts(data_ptr, data_len) }
    };
    let filename = if name_ptr.is_null() || name_len == 0 || name_len > (isize::MAX as usize) {
        "track.flac".to_string()
    } else {
        // SAFETY: host allocated and populated `[name_ptr .. name_ptr + name_len]`.
        let raw = unsafe { slice::from_raw_parts(name_ptr, name_len) };
        String::from_utf8_lossy(raw).into_owned()
    };

    let mode = match mode_code {
        1 => SpectralMode::Center,
        2 => SpectralMode::Seconds,
        _ => SpectralMode::Full,
    };
    let sec_opt = if mode == SpectralMode::Seconds && seconds.is_finite() && seconds > 0.0 {
        Some(seconds)
    } else {
        None
    };
    let safe_w = (width as usize).clamp(16, 4096);
    let safe_h = (height as usize).clamp(16, 4096);

    let (result, spec_opt) =
        analyze_flac_bytes_with_spectrogram(bytes, &filename, mode, sec_opt, safe_w, safe_h);
    with_result_buf(|out| {
        out.resize(8, 0);
        if let Err(e) = serde_json::to_writer(&mut *out, &result) {
            out.truncate(8);
            let _ = out.write_all(format!(r#"{{"error":"serialization failed: {e}"}}"#).as_bytes());
        }
        let json_len = (out.len() - 8) as u32;
        let spec_status = if spec_opt.is_some() { 1u32 } else { 0u32 };
        out[0..4].copy_from_slice(&json_len.to_le_bytes());
        out[4..8].copy_from_slice(&spec_status.to_le_bytes());
        if let Some(grid) = spec_opt {
            out.reserve(28 + grid.grid_bytes.len());
            out.extend_from_slice(&(grid.width as u32).to_le_bytes());
            out.extend_from_slice(&(grid.height as u32).to_le_bytes());
            out.extend_from_slice(&grid.sample_rate.to_le_bytes());
            out.extend_from_slice(&grid.duration_s.to_le_bytes());
            out.extend_from_slice(&grid.min_db.to_le_bytes());
            out.extend_from_slice(&grid.max_db.to_le_bytes());
            out.extend_from_slice(&grid.grid_bytes);
        }
    })
}

/// Applies album-level coherence to a UTF-8 JSON array of track result objects.
///
/// Returns `{ "updated": N, "results": [...] }` at `fv_result_ptr()`.
/// # Safety
/// When non-null, `json_ptr` must point to `json_len` valid initialized bytes.
#[no_mangle]
pub unsafe extern "C" fn fv_apply_album_coherence(json_ptr: *const u8, json_len: usize) -> usize {
    let raw: &[u8] = if json_ptr.is_null() || json_len == 0 || json_len > (isize::MAX as usize) {
        b"[]"
    } else {
        // SAFETY: host allocated and populated `[json_ptr .. json_ptr + json_len]`.
        unsafe { slice::from_raw_parts(json_ptr, json_len) }
    };
    match serde_json::from_slice::<Value>(raw) {
        Ok(Value::Array(mut arr)) => {
            let updated = apply_album_coherence(&mut arr);
            with_result_buf(|out| {
                let _ = write!(out, r#"{{"updated":{updated},"results":"#);
                if let Err(e) = serde_json::to_writer(&mut *out, &arr) {
                    out.clear();
                    let _ = out
                        .write_all(format!(r#"{{"error":"serialization failed: {e}"}}"#).as_bytes());
                    return;
                }
                out.push(b'}');
            })
        }
        Ok(_) => store_json(&json!({"error": "expected JSON array of track results"})),
        Err(e) => store_json(&json!({"error": format!("invalid JSON: {e}")})),
    }
}

/// Computes a `[height, width]` uint8 dBFS spectrogram grid directly from FLAC bytes.
///
/// Binary layout stored at `fv_result_ptr()`:
/// - Success (`status == 1`, total length `32 + width * height`):
///   - `0..4`   `width: u32` (LE)
///   - `4..8`   `height: u32` (LE)
///   - `8..12`  `sample_rate: u32` (LE)
///   - `12..16` `status: u32` = `1` (LE)
///   - `16..24` `duration_s: f64` (LE)
///   - `24..28` `min_db: f32` (LE)
///   - `28..32` `max_db: f32` (LE)
///   - `32..`   `grid_bytes: [u8; width * height]` (row 0 = 0 Hz, row height-1 = Nyquist)
/// - Error (`status == 0`):
///   - `0..16`  zeros (`status = 0`)
///   - `16..`   UTF-8 error message
/// # Safety
/// When non-null, `data_ptr` must point to `data_len` valid initialized bytes.
#[no_mangle]
pub unsafe extern "C" fn fv_spectrogram_grid(
    data_ptr: *const u8,
    data_len: usize,
    width: u32,
    height: u32,
) -> usize {
    let bytes: &[u8] = if data_ptr.is_null() || data_len == 0 || data_len > (isize::MAX as usize) {
        &[]
    } else {
        // SAFETY: host allocated and populated `[data_ptr .. data_ptr + data_len]`.
        unsafe { slice::from_raw_parts(data_ptr, data_len) }
    };
    let safe_w = (width as usize).clamp(16, 4096);
    let safe_h = (height as usize).clamp(16, 4096);

    match compute_spectrogram_grid_bytes(bytes, safe_w, safe_h) {
        Ok(grid) => with_result_buf(|out| {
            out.reserve(32 + grid.grid_bytes.len());
            out.extend_from_slice(&(grid.width as u32).to_le_bytes());
            out.extend_from_slice(&(grid.height as u32).to_le_bytes());
            out.extend_from_slice(&grid.sample_rate.to_le_bytes());
            out.extend_from_slice(&1u32.to_le_bytes());
            out.extend_from_slice(&grid.duration_s.to_le_bytes());
            out.extend_from_slice(&grid.min_db.to_le_bytes());
            out.extend_from_slice(&grid.max_db.to_le_bytes());
            out.extend_from_slice(&grid.grid_bytes);
        }),
        Err(msg) => with_result_buf(|out| {
            out.reserve(16 + msg.len());
            out.extend_from_slice(&[0u8; 16]);
            out.extend_from_slice(msg.as_bytes());
        }),
    }
}

/// Builds a privacy-sanitized diagnostic JSON payload and GitHub Issue Form URL
/// from a UTF-8 JSON request (`{ scope, app_version, platform, album_title,
/// include_folder_names, track, tracks }`).
///
/// # Safety
/// When non-null, `req_ptr` must point to `req_len` valid initialized bytes.
#[no_mangle]
pub unsafe extern "C" fn fv_build_diagnostic_json(req_ptr: *const u8, req_len: usize) -> usize {
    let raw: &[u8] = if req_ptr.is_null() || req_len == 0 || req_len > (isize::MAX as usize) {
        b"{}"
    } else {
        // SAFETY: host allocated and populated `[req_ptr .. req_ptr + req_len]`.
        unsafe { slice::from_raw_parts(req_ptr, req_len) }
    };
    let req: Value = match serde_json::from_slice(raw) {
        Ok(v) => v,
        Err(e) => return store_json(&json!({ "error": format!("invalid JSON: {e}") })),
    };

    let scope = req.get("scope").and_then(|v| v.as_str()).unwrap_or("track");
    let app_version = req
        .get("app_version")
        .and_then(|v| v.as_str())
        .unwrap_or(env!("CARGO_PKG_VERSION"));
    let platform = req
        .get("platform")
        .and_then(|v| v.as_str())
        .unwrap_or("Web (WASM SIMD128)");
    let album_title = req
        .get("album_title")
        .and_then(|v| v.as_str())
        .map(ToString::to_string);
    let include_folder_names = req
        .get("include_folder_names")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);

    let mut ctx = DiagnosticContext::new(app_version, platform);
    ctx.album_title = album_title;
    ctx.include_folder_names = include_folder_names;

    let tracks_arr: Vec<Value> = req
        .get("tracks")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();

    let payload = if scope == "album" {
        build_album_diagnostic(&tracks_arr, &ctx)
    } else {
        let track_val = req
            .get("track")
            .cloned()
            .or_else(|| tracks_arr.first().cloned())
            .unwrap_or_else(|| json!({}));
        let ctx_tracks = if tracks_arr.is_empty() {
            None
        } else {
            Some(tracks_arr.as_slice())
        };
        build_track_diagnostic(&track_val, ctx_tracks, &ctx)
    };

    let issue = build_verdict_issue_url(&payload);
    let json_pretty = serde_json::to_string_pretty(&payload).unwrap_or_default();
    let json_compact = serde_json::to_string(&payload).unwrap_or_default();

    store_json(&json!({
        "payload": payload,
        "json_pretty": json_pretty,
        "json_compact": json_compact,
        "issue_url": issue.url,
        "json_prefilled": issue.json_prefilled,
        "suggested_filename": issue.suggested_filename,
    }))
}
