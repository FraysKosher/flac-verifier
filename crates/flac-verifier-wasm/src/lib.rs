// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 FLAC VERIFIER Contributors
//! Zero-dependency WebAssembly (`wasm32-unknown-unknown`) C-ABI entry point
//! for FLAC VERIFIER Engine 18.0.
//!
//! Exports:
//! - `fv_engine_version_ptr` / `fv_engine_version_len`
//! - `fv_alloc` / `fv_dealloc`
//! - `fv_ensure_input_buf` / `fv_input_buf_release` / `fv_input_buf_cap`
//! - `fv_result_ptr` / `fv_result_len` / `fv_result_clear`
//! - `fv_analyze_flac`           -> full Engine 18.0 forensic JSON (FLAC 8/16/24/32-bit, WAV/RF64, AIFF/AIFC, ALAC, WavPack)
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

/// Runs full Engine 18.0 forensic analysis over in-memory audio bytes.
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

/// Runs full Engine 18.0 forensic analysis AND computes a `[height, width]` uint8
/// dBFS spectrogram grid over in-memory audio bytes in a single decode pass.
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

#[cfg(test)]
mod tests {
    use super::*;
    use flac_verifier_core::alac_io::ERR_AAC_IN_M4A;
    use flac_verifier_core::bits::Md5Accumulator;
    use flac_verifier_core::wavpack_io::ERR_WAVPACK_HYBRID_NO_WVC;

    fn mp4_box(fourcc: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        let total = (8 + payload.len()) as u32;
        let mut out = Vec::with_capacity(total as usize);
        out.extend_from_slice(&total.to_be_bytes());
        out.extend_from_slice(fourcc);
        out.extend_from_slice(payload);
        out
    }

    fn mp4_fullbox(fourcc: &[u8; 4], version: u8, flags: u32, payload: &[u8]) -> Vec<u8> {
        let mut body = Vec::with_capacity(4 + payload.len());
        body.push(version);
        body.extend_from_slice(&flags.to_be_bytes()[1..4]);
        body.extend_from_slice(payload);
        mp4_box(fourcc, &body)
    }

    fn build_aac_m4a() -> Vec<u8> {
        let ftyp = mp4_box(b"ftyp", b"M4A \x00\x00\x00\x00M4A mp42isom");
        let mut hdlr_p = Vec::new();
        hdlr_p.extend_from_slice(&0u32.to_be_bytes());
        hdlr_p.extend_from_slice(b"soun");
        hdlr_p.extend_from_slice(&[0u8; 12]);
        hdlr_p.extend_from_slice(b"Sound\0");
        let hdlr = mp4_fullbox(b"hdlr", 0, 0, &hdlr_p);

        let mut entry_p = Vec::new();
        entry_p.extend_from_slice(&[0u8; 6]);
        entry_p.extend_from_slice(&1u16.to_be_bytes());
        entry_p.extend_from_slice(&[0u8; 8]);
        entry_p.extend_from_slice(&2u16.to_be_bytes());
        entry_p.extend_from_slice(&16u16.to_be_bytes());
        entry_p.extend_from_slice(&0u32.to_be_bytes());
        entry_p.extend_from_slice(&(44100u32 << 16).to_be_bytes());
        let entry = mp4_box(b"mp4a", &entry_p);
        let mut stsd_p = Vec::new();
        stsd_p.extend_from_slice(&1u32.to_be_bytes());
        stsd_p.extend_from_slice(&entry);
        let stsd = mp4_fullbox(b"stsd", 0, 0, &stsd_p);
        let stbl = mp4_box(b"stbl", &stsd);
        let minf = mp4_box(b"minf", &stbl);
        let mut mdia_p = hdlr;
        mdia_p.extend_from_slice(&minf);
        let mdia = mp4_box(b"mdia", &mdia_p);
        let trak = mp4_box(b"trak", &mdia);
        let moov = mp4_box(b"moov", &trak);
        let mut out = ftyp;
        out.extend_from_slice(&moov);
        out
    }

    fn build_uncompressed_alac_m4a(sr: u32, n_frames: usize) -> Vec<u8> {
        let frames_per_pkt = 1024usize;
        let mut packets = Vec::new();
        let mut durs = Vec::new();
        let mut pos = 0usize;
        while pos < n_frames {
            let nf = frames_per_pkt.min(n_frames - pos);
            let is_partial = nf != frames_per_pkt;
            let mut bits_acc = 0u64;
            let mut bits_used = 0u32;
            let mut raw = Vec::new();
            let push_bits = |raw: &mut Vec<u8>, acc: &mut u64, used: &mut u32, v: u64, n: u32| {
                for s in (0..n).rev() {
                    *acc = (*acc << 1) | ((v >> s) & 1);
                    *used += 1;
                    if *used == 8 {
                        raw.push(*acc as u8);
                        *acc = 0;
                        *used = 0;
                    }
                }
            };
            push_bits(&mut raw, &mut bits_acc, &mut bits_used, 1, 3);
            push_bits(&mut raw, &mut bits_acc, &mut bits_used, 0, 4);
            push_bits(&mut raw, &mut bits_acc, &mut bits_used, 0, 12);
            push_bits(&mut raw, &mut bits_acc, &mut bits_used, is_partial as u64, 1);
            push_bits(&mut raw, &mut bits_acc, &mut bits_used, 0, 2);
            push_bits(&mut raw, &mut bits_acc, &mut bits_used, 1, 1);
            if is_partial {
                push_bits(&mut raw, &mut bits_acc, &mut bits_used, nf as u64, 32);
            }
            for i in 0..nf {
                let t = ((pos + i) as f64) / (sr as f64);
                let l = (12000.0 * (2.0 * std::f64::consts::PI * 1000.0 * t).sin()).round() as i16;
                let r = -l;
                push_bits(&mut raw, &mut bits_acc, &mut bits_used, l as u16 as u64, 16);
                push_bits(&mut raw, &mut bits_acc, &mut bits_used, r as u16 as u64, 16);
            }
            push_bits(&mut raw, &mut bits_acc, &mut bits_used, 7, 3);
            if bits_used > 0 {
                raw.push((bits_acc << (8 - bits_used)) as u8);
            }
            packets.push(raw);
            durs.push(nf as u32);
            pos += nf;
        }

        let mut cookie = Vec::with_capacity(24);
        cookie.extend_from_slice(&(frames_per_pkt as u32).to_be_bytes());
        cookie.push(0);
        cookie.push(16);
        cookie.extend_from_slice(&[40, 10, 14, 2]);
        cookie.extend_from_slice(&255u16.to_be_bytes());
        cookie.extend_from_slice(&0u32.to_be_bytes());
        cookie.extend_from_slice(&0u32.to_be_bytes());
        cookie.extend_from_slice(&sr.to_be_bytes());
        let alac_box = mp4_fullbox(b"alac", 0, 0, &cookie);

        let mut entry_p = Vec::new();
        entry_p.extend_from_slice(&[0u8; 6]);
        entry_p.extend_from_slice(&1u16.to_be_bytes());
        entry_p.extend_from_slice(&[0u8; 8]);
        entry_p.extend_from_slice(&2u16.to_be_bytes());
        entry_p.extend_from_slice(&16u16.to_be_bytes());
        entry_p.extend_from_slice(&0u32.to_be_bytes());
        entry_p.extend_from_slice(&(sr << 16).to_be_bytes());
        entry_p.extend_from_slice(&alac_box);
        let entry = mp4_box(b"alac", &entry_p);
        let mut stsd_p = Vec::new();
        stsd_p.extend_from_slice(&1u32.to_be_bytes());
        stsd_p.extend_from_slice(&entry);
        let stsd = mp4_fullbox(b"stsd", 0, 0, &stsd_p);

        let mut stts_p = Vec::new();
        stts_p.extend_from_slice(&(durs.len() as u32).to_be_bytes());
        for d in &durs {
            stts_p.extend_from_slice(&1u32.to_be_bytes());
            stts_p.extend_from_slice(&d.to_be_bytes());
        }
        let stts = mp4_fullbox(b"stts", 0, 0, &stts_p);

        let mut stsz_p = Vec::new();
        stsz_p.extend_from_slice(&0u32.to_be_bytes());
        stsz_p.extend_from_slice(&(packets.len() as u32).to_be_bytes());
        for p in &packets {
            stsz_p.extend_from_slice(&(p.len() as u32).to_be_bytes());
        }
        let stsz = mp4_fullbox(b"stsz", 0, 0, &stsz_p);

        let mut stsc_p = Vec::new();
        stsc_p.extend_from_slice(&1u32.to_be_bytes());
        stsc_p.extend_from_slice(&1u32.to_be_bytes());
        stsc_p.extend_from_slice(&(packets.len() as u32).to_be_bytes());
        stsc_p.extend_from_slice(&1u32.to_be_bytes());
        let stsc = mp4_fullbox(b"stsc", 0, 0, &stsc_p);

        let ftyp = mp4_box(b"ftyp", b"M4A \x00\x00\x00\x00M4A mp42isom");
        let mut mdat_payload = Vec::new();
        for p in &packets {
            mdat_payload.extend_from_slice(p);
        }
        let mdat = mp4_box(b"mdat", &mdat_payload);

        let build_moov = |chunk_off: u32| -> Vec<u8> {
            let mut hdlr_p = Vec::new();
            hdlr_p.extend_from_slice(&0u32.to_be_bytes());
            hdlr_p.extend_from_slice(b"soun");
            hdlr_p.extend_from_slice(&[0u8; 12]);
            hdlr_p.extend_from_slice(b"Sound\0");
            let hdlr = mp4_fullbox(b"hdlr", 0, 0, &hdlr_p);

            let mut stco_p = Vec::new();
            stco_p.extend_from_slice(&1u32.to_be_bytes());
            stco_p.extend_from_slice(&chunk_off.to_be_bytes());
            let stco = mp4_fullbox(b"stco", 0, 0, &stco_p);

            let mut stbl_p = stsd.clone();
            stbl_p.extend_from_slice(&stts);
            stbl_p.extend_from_slice(&stsz);
            stbl_p.extend_from_slice(&stsc);
            stbl_p.extend_from_slice(&stco);
            let stbl = mp4_box(b"stbl", &stbl_p);
            let minf = mp4_box(b"minf", &stbl);
            let mut mdia_p = hdlr;
            mdia_p.extend_from_slice(&minf);
            let mdia = mp4_box(b"mdia", &mdia_p);
            let trak = mp4_box(b"trak", &mdia);
            mp4_box(b"moov", &trak)
        };

        let dummy_moov = build_moov(0);
        let mdat_data_off = (ftyp.len() + dummy_moov.len() + 8) as u32;
        let moov = build_moov(mdat_data_off);
        let mut out = ftyp;
        out.extend_from_slice(&moov);
        out.extend_from_slice(&mdat);
        out
    }

    fn build_wavpack_mono(sr: u32, n_frames: usize, hybrid: bool) -> Vec<u8> {
        let samples: Vec<i32> = (0..n_frames)
            .map(|i| {
                let t = (i as f64) / (sr as f64);
                (12000.0 * (2.0 * std::f64::consts::PI * 1000.0 * t).sin()).round() as i32
            })
            .collect();
        let mut md5_acc = Md5Accumulator::new(16, [1u8; 16]);
        let slices: [&[i32]; 1] = [&samples];
        md5_acc.update_planar(&slices, samples.len());
        let calc_hex = md5_acc.finalize().calculated.unwrap();
        let mut md5_bytes = [0u8; 16];
        for i in 0..16 {
            md5_bytes[i] = u8::from_str_radix(&calc_hex[i * 2..i * 2 + 2], 16).unwrap();
        }
        let mut crc = 0xFFFF_FFFFu32;
        for &s in &samples {
            crc = crc.wrapping_mul(3).wrapping_add(s as u32);
        }

        struct Bw {
            out: Vec<u8>,
            sr: u32,
            bc: u32,
        }
        impl Bw {
            fn put_bit(&mut self, b: u32) {
                self.sr |= (b & 1) << self.bc;
                self.bc += 1;
                if self.bc == 8 {
                    self.out.push(self.sr as u8);
                    self.sr = 0;
                    self.bc = 0;
                }
            }
            fn put_bits(&mut self, v: u32, n: u32) {
                for i in 0..n {
                    self.put_bit((v >> i) & 1);
                }
            }
            fn finish(mut self) -> Vec<u8> {
                if self.bc > 0 {
                    self.out.push(self.sr as u8);
                }
                if self.out.len() % 2 == 1 {
                    self.out.push(0);
                }
                self.out
            }
        }

        let mut med = [0u32; 3];
        let mut toks = Vec::with_capacity(n_frames);
        for &w in &samples {
            let (code, sign) = if w < 0 { ((!w) as u32, 1u32) } else { (w as u32, 0u32) };
            let m0 = (med[0] >> 4) + 1;
            let m1 = (med[1] >> 4) + 1;
            let m2 = (med[2] >> 4) + 1;
            let (oc, low, high) = if code < m0 {
                med[0] = med[0].saturating_sub(((med[0] + 126) >> 7) * 2);
                (0u32, 0u32, m0 - 1)
            } else if code < m0 + m1 {
                med[0] = med[0].wrapping_add(((med[0] + 128) >> 7) * 5);
                med[1] = med[1].saturating_sub(((med[1] + 62) >> 6) * 2);
                (1u32, m0, m0 + m1 - 1)
            } else if code < m0 + m1 + m2 {
                med[0] = med[0].wrapping_add(((med[0] + 128) >> 7) * 5);
                med[1] = med[1].wrapping_add(((med[1] + 64) >> 6) * 5);
                med[2] = med[2].saturating_sub(((med[2] + 30) >> 5) * 2);
                (2u32, m0 + m1, m0 + m1 + m2 - 1)
            } else {
                let oc = 2 + (code - m0 - m1) / m2;
                let l = m0 + m1 + (oc - 2) * m2;
                med[0] = med[0].wrapping_add(((med[0] + 128) >> 7) * 5);
                med[1] = med[1].wrapping_add(((med[1] + 64) >> 6) * 5);
                med[2] = med[2].wrapping_add(((med[2] + 32) >> 5) * 5);
                (oc, l, l + m2 - 1)
            };
            toks.push((oc, code - low, high - low, sign));
        }

        let mut bw = Bw { out: Vec::new(), sr: 0, bc: 0 };
        let mut m_sim = [0u32; 3];
        let mut h_zero = false;
        let mut h_one = false;
        for idx in 0..toks.len() {
            let (oc, rem, maxcode, sign) = toks[idx];
            if (m_sim[0] & !1) == 0 && !h_zero && !h_one {
                bw.put_bit(0);
            }
            match oc {
                0 => m_sim[0] = m_sim[0].saturating_sub(((m_sim[0] + 126) >> 7) * 2),
                1 => {
                    m_sim[0] = m_sim[0].wrapping_add(((m_sim[0] + 128) >> 7) * 5);
                    m_sim[1] = m_sim[1].saturating_sub(((m_sim[1] + 62) >> 6) * 2);
                }
                2 => {
                    m_sim[0] = m_sim[0].wrapping_add(((m_sim[0] + 128) >> 7) * 5);
                    m_sim[1] = m_sim[1].wrapping_add(((m_sim[1] + 64) >> 6) * 5);
                    m_sim[2] = m_sim[2].saturating_sub(((m_sim[2] + 30) >> 5) * 2);
                }
                _ => {
                    m_sim[0] = m_sim[0].wrapping_add(((m_sim[0] + 128) >> 7) * 5);
                    m_sim[1] = m_sim[1].wrapping_add(((m_sim[1] + 64) >> 6) * 5);
                    m_sim[2] = m_sim[2].wrapping_add(((m_sim[2] + 32) >> 5) * 5);
                }
            }
            if h_zero {
                h_zero = false;
            } else {
                let next_nz = toks.get(idx + 1).is_some_and(|n| n.0 > 0);
                let base = if h_one { (oc - 1) << 1 } else { oc << 1 };
                let raw = base | (next_nz as u32);
                if raw < 16 {
                    for _ in 0..raw { bw.put_bit(1); }
                    bw.put_bit(0);
                } else {
                    for _ in 0..16 { bw.put_bit(1); }
                    bw.put_bit(0);
                    let r2 = raw - 16;
                    if r2 < 2 {
                        for _ in 0..r2 { bw.put_bit(1); }
                        bw.put_bit(0);
                    } else {
                        let cb = 32 - r2.leading_zeros();
                        for _ in 0..cb { bw.put_bit(1); }
                        bw.put_bit(0);
                        bw.put_bits(r2, cb - 1);
                    }
                }
                h_one = (raw & 1) != 0;
                h_zero = !h_one;
            }
            if maxcode > 0 {
                let bc = 32 - maxcode.leading_zeros();
                let ex = (1u64 << bc) - (maxcode as u64) - 1;
                if (rem as u64) < ex {
                    bw.put_bits(rem, bc - 1);
                } else {
                    let sh = rem + (ex as u32);
                    bw.put_bits(sh >> 1, bc - 1);
                    bw.put_bit(sh & 1);
                }
            }
            bw.put_bit(sign);
        }

        let bs = bw.finish();
        let push_sub = |p: &mut Vec<u8>, func_id: u8, data: &[u8]| {
            let odd = data.len() % 2 == 1;
            let wc = data.len().div_ceil(2);
            let mut id = func_id & 0x3F;
            if odd { id |= 0x40; }
            if wc > 255 {
                id |= 0x80;
                p.push(id);
                p.push((wc & 0xFF) as u8);
                p.push(((wc >> 8) & 0xFF) as u8);
                p.push(((wc >> 16) & 0xFF) as u8);
            } else {
                p.push(id);
                p.push(wc as u8);
            }
            p.extend_from_slice(data);
            if odd { p.push(0); }
        };

        let mut payload = Vec::new();
        push_sub(&mut payload, 0x26, &md5_bytes);
        push_sub(&mut payload, 0x05, &[0u8; 6]);
        push_sub(&mut payload, 0x0A, &bs);

        let flags: u32 = 1 | 0x0000_0004 | (if hybrid { 0x0000_0008 } else { 0 }) | 0x0000_0800 | 0x0000_1000 | (9 << 23);
        let ck_size = (24 + payload.len()) as u32;
        let mut out = Vec::with_capacity(8 + ck_size as usize);
        out.extend_from_slice(b"wvpk");
        out.extend_from_slice(&ck_size.to_le_bytes());
        out.extend_from_slice(&0x0410u16.to_le_bytes());
        out.push(0);
        out.push(0);
        out.extend_from_slice(&(n_frames as u32).to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&(n_frames as u32).to_le_bytes());
        out.extend_from_slice(&flags.to_le_bytes());
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&payload);
        out
    }

    #[test]
    fn wasm_entrypoints_handle_alac_aac_wavpack_md5_and_hybrid_rejection() {
        let alac = build_uncompressed_alac_m4a(44100, 4096);
        let name_alac = b"track.m4a";
        let total = unsafe {
            fv_analyze_and_spectrogram(
                alac.as_ptr(),
                alac.len(),
                name_alac.as_ptr(),
                name_alac.len(),
                0,
                0.0,
                64,
                32,
            )
        };
        let buf = unsafe { slice::from_raw_parts(fv_result_ptr(), total) };
        let json_len = u32::from_le_bytes(buf[0..4].try_into().unwrap()) as usize;
        let spec_status = u32::from_le_bytes(buf[4..8].try_into().unwrap());
        assert_eq!(spec_status, 1);
        let alac_val: Value = serde_json::from_slice(&buf[8..8 + json_len]).unwrap();
        assert_eq!(alac_val["meta"]["format"].as_str(), Some("ALAC"));
        assert_eq!(alac_val["md5"]["estado"].as_str(), Some("not_supported"));
        assert!(alac_val.get("error").is_none());

        let aac = build_aac_m4a();
        let name_aac = b"lossy.m4a";
        let aac_len = unsafe {
            fv_analyze_flac(aac.as_ptr(), aac.len(), name_aac.as_ptr(), name_aac.len(), 0, 0.0)
        };
        let aac_val: Value =
            serde_json::from_slice(unsafe { slice::from_raw_parts(fv_result_ptr(), aac_len) })
                .unwrap();
        assert_eq!(aac_val["error"].as_str(), Some(ERR_AAC_IN_M4A));

        let wv = build_wavpack_mono(44100, 4096, false);
        let name_wv = b"track.wv";
        let wv_total = unsafe {
            fv_analyze_and_spectrogram(
                wv.as_ptr(),
                wv.len(),
                name_wv.as_ptr(),
                name_wv.len(),
                0,
                0.0,
                64,
                32,
            )
        };
        let wv_buf = unsafe { slice::from_raw_parts(fv_result_ptr(), wv_total) };
        let wv_json_len = u32::from_le_bytes(wv_buf[0..4].try_into().unwrap()) as usize;
        let wv_spec_status = u32::from_le_bytes(wv_buf[4..8].try_into().unwrap());
        assert_eq!(wv_spec_status, 1);
        let wv_val: Value = serde_json::from_slice(&wv_buf[8..8 + wv_json_len]).unwrap();
        assert_eq!(wv_val["meta"]["format"].as_str(), Some("WavPack"));
        assert_eq!(wv_val["md5"]["estado"].as_str(), Some("match"));
        assert!(wv_val.get("error").is_none());

        let wv_hyb = build_wavpack_mono(44100, 4096, true);
        let name_hyb = b"hybrid.wv";
        let hyb_len = unsafe {
            fv_analyze_flac(
                wv_hyb.as_ptr(),
                wv_hyb.len(),
                name_hyb.as_ptr(),
                name_hyb.len(),
                0,
                0.0,
            )
        };
        let hyb_val: Value =
            serde_json::from_slice(unsafe { slice::from_raw_parts(fv_result_ptr(), hyb_len) })
                .unwrap();
        assert_eq!(hyb_val["error"].as_str(), Some(ERR_WAVPACK_HYBRID_NO_WVC));
        fv_result_clear();
    }
}
