// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 FLAC VERIFIER Contributors
//! FLAC VERIFIER v3 desktop shell built on Tauri v2 + native Edge WebView2.
//!
//! Presentation & orchestration shell only: all forensic audio decoding and
//! scoring executes inside `flac-verifier-core` (Engine 18.0).

#![cfg_attr(all(not(debug_assertions), not(test)), windows_subsystem = "windows")]

use flac_verifier_desktop::{
    covers, library_db, paths, scan_manager, settings, spectrogram_bridge, updater,
};

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
#[cfg(not(windows))]
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

use flac_verifier_core::diagnostic::{
    build_album_diagnostic, build_track_diagnostic, build_verdict_issue_url,
    validate_verdict_issue_url, DiagnosticContext, PRIVATE_REPORT_EMAIL,
};
use flac_verifier_core::ENGINE_VERSION;
use serde_json::{json, Value};
use tauri::ipc::Response as IpcResponse;
use tauri::{AppHandle, Emitter, Manager, State, WebviewWindowBuilder, WindowEvent};
use tauri_plugin_dialog::DialogExt;

use crate::library_db::{LibraryDb, TrackQuery};
use crate::paths::{
    default_covers_dir, default_db_path, default_specs_dir, is_portable_mode, normalize_path,
    resolve_data_dir,
};
use crate::scan_manager::ScanManager;
use crate::settings::{load_v3_settings, save_v3_settings, V3Settings};
use crate::spectrogram_bridge::{get_interactive_spectrogram, pack_binary_response};

pub const APP_VERSION: &str = updater::APP_VERSION;

#[cfg(any(target_os = "linux", test))]
use flac_verifier_desktop::{should_default_disable_dmabuf_renderer, WEBKIT_DISABLE_DMABUF_ENV};

/// Applies the default Linux WebKitGTK 2.42+ DMA-BUF renderer workaround before
/// GTK/WebKit initialization or spawning any threads, unless the user explicitly
/// overrode `WEBKIT_DISABLE_DMABUF_RENDERER`.
#[cfg(target_os = "linux")]
fn apply_linux_webkit_env_defaults() -> bool {
    if should_default_disable_dmabuf_renderer(
        std::env::var_os(WEBKIT_DISABLE_DMABUF_ENV).as_deref(),
    ) {
        std::env::set_var(WEBKIT_DISABLE_DMABUF_ENV, "1");
        true
    } else {
        false
    }
}

struct AppState {
    db: Arc<LibraryDb>,
    scanner: Arc<ScanManager>,
    data_dir: String,
    covers_dir: String,
    specs_dir: String,
    initial_path: Option<String>,
    settings: Mutex<V3Settings>,
    update_info: Mutex<Option<Value>>,
    update_in_progress: AtomicBool,
    spec_cancel: Mutex<Option<Arc<AtomicBool>>>,
    spec_prefetch_cancel: Mutex<Option<Arc<AtomicBool>>>,
}

fn count_verdict_pills(tracks: &[Value]) -> Value {
    let mut ok = 0usize;
    let mut warn = 0usize;
    let mut bad = 0usize;
    for t in tracks {
        match t.get("verdict_class").and_then(|v| v.as_str()) {
            Some("ok") => ok += 1,
            Some("warn") => warn += 1,
            Some("bad") => bad += 1,
            _ => {}
        }
    }
    json!({
        "all": tracks.len(),
        "ok": ok,
        "warn": warn,
        "bad": bad,
    })
}

#[cfg(windows)]
fn apply_dwm_titlebar(window: &tauri::WebviewWindow, dark: bool) {
    const DWMWA_USE_IMMERSIVE_DARK_MODE: u32 = 20;
    const DWMWA_USE_IMMERSIVE_DARK_MODE_OLD: u32 = 19;
    const DWMWA_CAPTION_COLOR: u32 = 35;

    #[link(name = "dwmapi")]
    extern "system" {
        fn DwmSetWindowAttribute(
            hwnd: isize,
            dw_attribute: u32,
            pv_attribute: *const std::ffi::c_void,
            cb_attribute: u32,
        ) -> i32;
    }

    let Ok(hwnd) = window.hwnd() else {
        return;
    };
    let hwnd_val = hwnd.0 as isize;
    let flag: i32 = if dark { 1 } else { 0 };
    // COLORREF is 0x00BBGGRR: dark `#101113` -> 0x00131110, light `#ffffff` -> 0x00ffffff
    let caption: u32 = if dark { 0x0013_1110 } else { 0x00ff_ffff };
    unsafe {
        let hr = DwmSetWindowAttribute(
            hwnd_val,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            (&flag as *const i32).cast(),
            std::mem::size_of::<i32>() as u32,
        );
        if hr != 0 {
            let _ = DwmSetWindowAttribute(
                hwnd_val,
                DWMWA_USE_IMMERSIVE_DARK_MODE_OLD,
                (&flag as *const i32).cast(),
                std::mem::size_of::<i32>() as u32,
            );
        }
        let _ = DwmSetWindowAttribute(
            hwnd_val,
            DWMWA_CAPTION_COLOR,
            (&caption as *const u32).cast(),
            std::mem::size_of::<u32>() as u32,
        );
    }
}

#[cfg(not(windows))]
fn apply_dwm_titlebar(_window: &tauri::WebviewWindow, _dark: bool) {}

// ─── Tauri IPC Commands (1:1 contract with `gui_v3.py::FlacVerifierApi`) ─────

#[tauri::command]
fn fv_bootstrap(state: State<'_, AppState>) -> Value {
    let settings = state.settings.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let cpu_count = thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4);
    let update_info = state
        .update_info
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
        .unwrap_or(Value::Null);
    json!({
        "ok": true,
        "app_version": APP_VERSION,
        "engine_version": ENGINE_VERSION,
        "portable": is_portable_mode(None),
        "theme": settings.theme,
        "settings": settings,
        "counts": state.db.get_sidebar_counts(),
        "roots": state.db.list_roots(),
        "outdated": state.db.count_outdated_albums(ENGINE_VERSION),
        "library_status": state.scanner.library_status(),
        "quick_drop_status": state.scanner.quick_drop_status(),
        "recent_quick_drops": state.db.list_recent_quick_drops(10),
        "initial_path": state.initial_path,
        "cpu_count": cpu_count,
        "update_info": update_info,
    })
}

#[tauri::command]
fn fv_set_theme(app: AppHandle, state: State<'_, AppState>, mode: String) -> Value {
    let clean = if mode.eq_ignore_ascii_case("light") {
        "light"
    } else {
        "dark"
    };
    {
        let mut guard = state.settings.lock().unwrap_or_else(|e| e.into_inner());
        *guard = save_v3_settings(&json!({ "theme": clean }), Some(&state.data_dir));
    }
    if let Some(win) = app.get_webview_window("main") {
        apply_dwm_titlebar(&win, clean != "light");
    }
    json!({ "ok": true, "theme": clean })
}

#[tauri::command]
fn fv_save_preferences(state: State<'_, AppState>, prefs: Value) -> Value {
    if !prefs.is_object() {
        return json!({ "ok": false, "error": "Invalid preferences payload" });
    }
    let copy = {
        let mut guard = state.settings.lock().unwrap_or_else(|e| e.into_inner());
        let updated = save_v3_settings(&prefs, Some(&state.data_dir));
        *guard = updated.clone();
        updated
    };
    state.scanner.set_pdf_privacy(copy.path_privacy_options());
    json!({ "ok": true, "settings": copy })
}

#[tauri::command]
fn fv_search_library(
    state: State<'_, AppState>,
    query: Option<String>,
    limit: Option<usize>,
) -> Value {
    let q = query.unwrap_or_default();
    let cap = limit.unwrap_or(10).clamp(1, 50);
    let mut res = state.db.search_command_palette(&q, cap);
    if let Some(obj) = res.as_object_mut() {
        obj.insert("ok".into(), json!(true));
    }
    res
}

#[tauri::command]
fn fv_get_overview(state: State<'_, AppState>) -> Value {
    json!({
        "ok": true,
        "counts": state.db.get_sidebar_counts(),
        "roots": state.db.list_roots(),
        "outdated": state.db.count_outdated_albums(ENGINE_VERSION),
        "library_status": state.scanner.library_status(),
    })
}

#[tauri::command]
fn fv_get_albums(
    state: State<'_, AppState>,
    root_id: Option<i64>,
    verdict_pill: Option<String>,
    search: Option<String>,
    sort_by: Option<String>,
    sort_desc: Option<bool>,
) -> Value {
    let settings = state.settings.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let eff_sort = sort_by
        .filter(|s| !s.is_empty())
        .unwrap_or(settings.albums_sort);
    let eff_desc = sort_desc.unwrap_or(settings.albums_sort_desc);
    let pill = verdict_pill.unwrap_or_else(|| "all".to_string());
    let search_s = search.unwrap_or_default();

    let all_for_pills = state
        .db
        .query_albums(root_id, "all", &search_s, &eff_sort, eff_desc);
    let mut ok_c = 0usize;
    let mut warn_c = 0usize;
    let mut bad_c = 0usize;
    for a in &all_for_pills {
        let flagged = a.get("flagged_count").and_then(|v| v.as_i64()).unwrap_or(0);
        let suspicious = a
            .get("suspicious_count")
            .and_then(|v| v.as_i64())
            .unwrap_or(0);
        if flagged > 0 {
            bad_c += 1;
        } else if suspicious > 0 {
            warn_c += 1;
        } else {
            ok_c += 1;
        }
    }

    let albums = match pill.as_str() {
        "ok" => all_for_pills
            .into_iter()
            .filter(|a| {
                a.get("flagged_count").and_then(|v| v.as_i64()).unwrap_or(0) == 0
                    && a.get("suspicious_count").and_then(|v| v.as_i64()).unwrap_or(0) == 0
            })
            .collect(),
        "warn" => all_for_pills
            .into_iter()
            .filter(|a| {
                a.get("flagged_count").and_then(|v| v.as_i64()).unwrap_or(0) == 0
                    && a.get("suspicious_count").and_then(|v| v.as_i64()).unwrap_or(0) > 0
            })
            .collect(),
        "bad" => all_for_pills
            .into_iter()
            .filter(|a| a.get("flagged_count").and_then(|v| v.as_i64()).unwrap_or(0) > 0)
            .collect(),
        _ => all_for_pills,
    };
    json!({
        "ok": true,
        "albums": albums,
        "pill_counts": {
            "all": ok_c + warn_c + bad_c,
            "ok": ok_c,
            "warn": warn_c,
            "bad": bad_c,
        }
    })
}

#[tauri::command]
fn fv_get_album_detail(
    state: State<'_, AppState>,
    album_id: i64,
    verdict_pill: Option<String>,
    search: Option<String>,
    sort_by: Option<String>,
    sort_desc: Option<bool>,
) -> Value {
    let Some(mut album) = state.db.get_album(album_id) else {
        return json!({ "ok": false, "error": "Album not found" });
    };
    let folder_path = album
        .get("folder_path")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let pdf_path = state.scanner.resolve_album_pdf(album_id, &folder_path);
    if let Some(obj) = album.as_object_mut() {
        obj.insert("pdf_path".into(), json!(pdf_path));
    }
    let pill = verdict_pill.unwrap_or_else(|| "all".to_string());
    let all_tracks = state.db.query_tracks(&TrackQuery {
        album_id: Some(album_id),
        root_id: None,
        view: "all".into(),
        verdict_pill: "all".into(),
        search: search.unwrap_or_default(),
        sort_by: sort_by.unwrap_or_else(|| "num".into()),
        sort_desc: sort_desc.unwrap_or(false),
        limit: None,
        offset: 0,
    });
    let pill_counts = count_verdict_pills(&all_tracks);
    let tracks: Vec<Value> = if pill == "all" {
        all_tracks
    } else {
        all_tracks
            .into_iter()
            .filter(|t| t.get("verdict_class").and_then(|v| v.as_str()) == Some(pill.as_str()))
            .collect()
    };
    json!({
        "ok": true,
        "album": album,
        "tracks": tracks,
        "pill_counts": pill_counts,
    })
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
fn fv_get_tracks(
    state: State<'_, AppState>,
    view: Option<String>,
    root_id: Option<i64>,
    verdict_pill: Option<String>,
    search: Option<String>,
    sort_by: Option<String>,
    sort_desc: Option<bool>,
    limit: Option<i64>,
    offset: Option<i64>,
) -> Value {
    let pill = verdict_pill.unwrap_or_else(|| "all".to_string());
    let (tracks, total, pill_counts) = state.db.query_tracks_with_pills(&TrackQuery {
        album_id: None,
        root_id,
        view: view.unwrap_or_else(|| "all".into()),
        verdict_pill: pill,
        search: search.unwrap_or_default(),
        sort_by: sort_by.unwrap_or_else(|| "num".into()),
        sort_desc: sort_desc.unwrap_or(false),
        limit: limit.map(|l| l.max(1)),
        offset: offset.unwrap_or(0).max(0),
    });
    json!({
        "ok": true,
        "tracks": tracks,
        "total": total,
        "pill_counts": pill_counts,
    })
}

#[tauri::command]
fn fv_get_track_detail(state: State<'_, AppState>, track_id: i64) -> Value {
    match state.db.get_track(track_id, true) {
        Some(track) => json!({ "ok": true, "track": track }),
        None => json!({ "ok": false, "error": "Track not found" }),
    }
}

/// Zero-base64 binary IPC command returning `[u32 LE json_len][json_meta][raw 230,400 grid_bytes]`.
#[tauri::command]
async fn fv_get_spectrogram_binary(
    state: State<'_, AppState>,
    file_path: String,
    track_id: Option<i64>,
    raw_result: Option<Value>,
    request_id: Option<i64>,
) -> Result<IpcResponse, String> {
    let my_cancel = Arc::new(AtomicBool::new(false));
    {
        let mut active = state.spec_cancel.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(prev) = active.replace(Arc::clone(&my_cancel)) {
            prev.store(true, Ordering::SeqCst);
        }
        let mut pref = state.spec_prefetch_cancel.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(prev) = pref.take() {
            prev.store(true, Ordering::SeqCst);
        }
    }

    let db = Arc::clone(&state.db);
    let specs_dir = state.specs_dir.clone();

    let packed = tauri::async_runtime::spawn_blocking(move || {
        let mut target_path = file_path;
        let mut result_payload = raw_result;
        let mut cached_spec_path: Option<String> = None;
        let mut file_size: Option<i64> = None;
        let mut file_mtime: Option<f64> = None;

        if let Some(tid) = track_id {
            if let Some(track) = db.get_track(tid, result_payload.is_none()) {
                if result_payload.is_none() {
                    result_payload = track.get("raw_result").cloned();
                }
                if target_path.trim().is_empty() {
                    target_path = track
                        .get("file_path")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                }
                cached_spec_path = track
                    .get("spec_cache_path")
                    .and_then(|v| v.as_str())
                    .map(str::to_string);
                file_size = track.get("file_size").and_then(|v| v.as_i64());
                file_mtime = track.get("file_mtime").and_then(|v| v.as_f64());
            }
        }

        let mut res = get_interactive_spectrogram(
            &target_path,
            result_payload.as_ref(),
            Some(&specs_dir),
            true,
            Some(&my_cancel),
            cached_spec_path.as_deref(),
            file_size,
            file_mtime,
        );

        if let Some(tid) = track_id {
            let ok = res.meta.get("ok").and_then(|v| v.as_bool()).unwrap_or(false);
            if ok {
                if let Some(cp) = res.meta.get("cache_path").and_then(|v| v.as_str()) {
                    if cached_spec_path.as_deref() != Some(cp) {
                        db.update_track_spec_cache(tid, Some(cp));
                    }
                }
            }
        }
        if let Some(req_id) = request_id {
            if let Some(obj) = res.meta.as_object_mut() {
                obj.insert("request_id".into(), json!(req_id));
            }
        }
        pack_binary_response(&res.meta, res.grid_bytes.as_deref())
    })
    .await
    .map_err(|e| e.to_string())?;

    Ok(IpcResponse::new(packed))
}

#[tauri::command]
fn fv_prefetch_spectrogram(
    state: State<'_, AppState>,
    file_path: String,
    track_id: Option<i64>,
) -> Value {
    let lib_st = state.scanner.library_status();
    let drop_st = state.scanner.quick_drop_status();
    if lib_st.get("state").and_then(|v| v.as_str()) != Some("idle")
        || drop_st.get("state").and_then(|v| v.as_str()) == Some("running")
    {
        return json!({ "ok": false, "skipped": "busy" });
    }
    let mut target = file_path;
    if target.trim().is_empty() {
        if let Some(tid) = track_id {
            if let Some(tr) = state.db.get_track(tid, false) {
                target = tr
                    .get("file_path")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
            }
        }
    }
    if target.trim().is_empty() || !Path::new(&target).is_file() {
        return json!({ "ok": false, "skipped": "missing" });
    }

    let cancel = Arc::new(AtomicBool::new(false));
    {
        let mut pref = state.spec_prefetch_cancel.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(prev) = pref.replace(Arc::clone(&cancel)) {
            prev.store(true, Ordering::SeqCst);
        }
    }

    let db = Arc::clone(&state.db);
    let specs_dir = state.specs_dir.clone();
    let _ = thread::Builder::new()
        .name("flac-spec-prefetch".into())
        .spawn(move || {
            if cancel.load(Ordering::Relaxed) {
                return;
            }
            let res = get_interactive_spectrogram(
                &target,
                None,
                Some(&specs_dir),
                true,
                Some(&cancel),
                None,
                None,
                None,
            );
            if !cancel.load(Ordering::Relaxed) {
                if let (Some(tid), Some(cp)) = (
                    track_id,
                    res.meta.get("cache_path").and_then(|v| v.as_str()),
                ) {
                    if res.meta.get("ok").and_then(|v| v.as_bool()).unwrap_or(false) {
                        db.update_track_spec_cache(tid, Some(cp));
                    }
                }
            }
        });
    json!({ "ok": true, "queued": true })
}

#[tauri::command]
fn fv_set_track_reviewed(
    state: State<'_, AppState>,
    track_id: i64,
    reviewed: bool,
    note: Option<String>,
) -> Value {
    match state
        .db
        .set_track_reviewed(track_id, reviewed, note.as_deref().unwrap_or(""))
    {
        Some(track) => json!({
            "ok": true,
            "track": track,
            "counts": state.db.get_sidebar_counts(),
        }),
        None => json!({ "ok": false, "error": "Track not found" }),
    }
}

#[tauri::command]
fn fv_set_tracks_reviewed(
    state: State<'_, AppState>,
    track_ids: Vec<i64>,
    reviewed: bool,
    note: Option<String>,
) -> Result<Value, String> {
    Ok(state
        .db
        .set_tracks_reviewed(&track_ids, reviewed, note.as_deref()))
}

// ── Native dialogs ───────────────────────────────────────────────────────────

#[tauri::command]
async fn fv_pick_folder(app: AppHandle, directory: Option<String>) -> Value {
    let dir_s = directory.unwrap_or_default();
    let picked = tauri::async_runtime::spawn_blocking(move || {
        let mut builder = app.dialog().file();
        if !dir_s.trim().is_empty() && Path::new(&dir_s).is_dir() {
            builder = builder.set_directory(&dir_s);
        }
        builder.blocking_pick_folder()
    })
    .await
    .ok()
    .flatten();

    match picked.and_then(|fp| fp.into_path().ok()) {
        Some(p) => json!({
            "ok": true,
            "cancelled": false,
            "path": normalize_path(&p.to_string_lossy()),
        }),
        None => json!({ "ok": false, "cancelled": true, "path": "" }),
    }
}

#[tauri::command]
async fn fv_pick_flac_file(app: AppHandle, directory: Option<String>) -> Value {
    let dir_s = directory.unwrap_or_default();
    let picked = tauri::async_runtime::spawn_blocking(move || {
        let mut builder = app
            .dialog()
            .file()
            .add_filter(
                "Lossless audio (FLAC, WAV, AIFF, ALAC, WavPack)",
                &["flac", "wav", "aif", "aiff", "m4a", "wv"],
            );
        if !dir_s.trim().is_empty() && Path::new(&dir_s).is_dir() {
            builder = builder.set_directory(&dir_s);
        }
        builder.blocking_pick_file()
    })
    .await
    .ok()
    .flatten();

    match picked.and_then(|fp| fp.into_path().ok()) {
        Some(p) => json!({
            "ok": true,
            "cancelled": false,
            "path": normalize_path(&p.to_string_lossy()),
        }),
        None => json!({ "ok": false, "cancelled": true, "path": "" }),
    }
}

// ── Library management & scans ───────────────────────────────────────────────

#[tauri::command]
async fn fv_add_library_folder(
    app: AppHandle,
    state: State<'_, AppState>,
    folder_path: Option<String>,
    options: Option<Value>,
) -> Result<Value, String> {
    let mut target = folder_path.as_deref().map(normalize_path).unwrap_or_default();
    if target.is_empty() {
        let picked = fv_pick_folder(app, None).await;
        if !picked.get("ok").and_then(|v| v.as_bool()).unwrap_or(false) {
            return Ok(json!({ "ok": false, "cancelled": true }));
        }
        target = picked
            .get("path")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
    }
    if !Path::new(&target).is_dir() {
        return Ok(json!({ "ok": false, "error": "Selected library folder does not exist" }));
    }

    let cur_settings = state.settings.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let opts = options.as_ref().and_then(|v| v.as_object());
    let workers = opts
        .and_then(|o| o.get("workers"))
        .and_then(|v| v.as_u64())
        .map(|w| w.min(32) as usize)
        .unwrap_or(cur_settings.workers as usize);
    let pdf = opts
        .and_then(|o| o.get("pdf"))
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let pdf_dest_mode = opts
        .and_then(|o| o.get("pdf_dest_mode"))
        .and_then(|v| v.as_str())
        .map(|s| if s == "custom" { "custom" } else { "album" })
        .unwrap_or(cur_settings.pdf_dest_mode.as_str())
        .to_string();
    let custom_pdf_dir = opts
        .and_then(|o| o.get("custom_pdf_dir"))
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .unwrap_or(cur_settings.custom_pdf_dir);
    let no_cache = opts
        .and_then(|o| o.get("no_cache"))
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let force = opts
        .and_then(|o| o.get("force"))
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
        || no_cache;

    if pdf && pdf_dest_mode == "custom" && custom_pdf_dir.is_empty() {
        return Ok(json!({ "ok": false, "error": "Select a custom destination folder for PDF reports" }));
    }

    let updated_settings = if opts.is_some() {
        let s = save_v3_settings(
            &json!({
                "workers": workers,
                "pdf_dest_mode": pdf_dest_mode,
                "custom_pdf_dir": custom_pdf_dir,
                "library_pdf": pdf,
                "library_no_cache": false,
            }),
            Some(&state.data_dir),
        );
        *state.settings.lock().unwrap_or_else(|e| e.into_inner()) = s.clone();
        s
    } else {
        state.settings.lock().unwrap_or_else(|e| e.into_inner()).clone()
    };

    let root = match state.db.add_root(&target, None) {
        Ok(r) => r,
        Err(e) => return Ok(json!({ "ok": false, "error": e })),
    };
    let root_id = root.get("id").and_then(|v| v.as_i64()).unwrap_or(0);
    let custom_dir_opt = if custom_pdf_dir.is_empty() {
        None
    } else {
        Some(custom_pdf_dir.as_str())
    };
    let scan = match state.scanner.enqueue_root_scan(
        root_id,
        force,
        workers,
        no_cache,
        pdf,
        &pdf_dest_mode,
        custom_dir_opt,
    ) {
        Ok(s) => s,
        Err(e) => return Ok(json!({ "ok": false, "error": e })),
    };

    Ok(json!({
        "ok": true,
        "root": root,
        "scan": scan,
        "roots": state.db.list_roots(),
        "settings": updated_settings,
        "library_status": state.scanner.library_status(),
    }))
}

#[tauri::command]
fn fv_remove_library_folder(
    state: State<'_, AppState>,
    root_id: i64,
    delete_albums: Option<bool>,
) -> Value {
    let removed = state
        .db
        .remove_root(root_id, delete_albums.unwrap_or(true))
        .unwrap_or(false);
    if removed {
        let active = state.db.active_cover_hashes();
        covers::prune_unused_covers(&active, Some(&state.covers_dir));
    }
    json!({
        "ok": removed,
        "roots": state.db.list_roots(),
        "counts": state.db.get_sidebar_counts(),
        "outdated": state.db.count_outdated_albums(ENGINE_VERSION),
    })
}

#[tauri::command]
fn fv_remove_album(
    state: State<'_, AppState>,
    album_id: i64,
    delete_pdf: Option<bool>,
) -> Value {
    fv_remove_albums(state, vec![album_id], delete_pdf)
}

#[tauri::command]
fn fv_remove_albums(
    state: State<'_, AppState>,
    album_ids: Vec<i64>,
    delete_pdf: Option<bool>,
) -> Value {
    let mut deleted_pdfs = 0usize;
    if delete_pdf.unwrap_or(false) {
        let custom_pdf_dir = {
            let guard = state.settings.lock().unwrap_or_else(|e| e.into_inner());
            if guard.custom_pdf_dir.trim().is_empty() {
                None
            } else {
                Some(guard.custom_pdf_dir.clone())
            }
        };
        for &aid in &album_ids {
            let folder = state
                .db
                .get_album(aid)
                .and_then(|a| {
                    a.get("folder_path")
                        .and_then(|v| v.as_str())
                        .map(str::to_string)
                })
                .unwrap_or_default();
            deleted_pdfs += state
                .scanner
                .delete_album_pdf(aid, &folder, custom_pdf_dir.as_deref());
        }
    }
    match state.db.remove_albums(&album_ids) {
        Ok(removed_count) => {
            for &aid in &album_ids {
                state.scanner.clear_album_pdf_state(aid);
            }
            let active = state.db.active_cover_hashes();
            covers::prune_unused_covers(&active, Some(&state.covers_dir));
            json!({
                "ok": true,
                "removed_count": removed_count,
                "deleted_pdfs": deleted_pdfs,
                "roots": state.db.list_roots(),
                "counts": state.db.get_sidebar_counts(),
                "outdated": state.db.count_outdated_albums(ENGINE_VERSION),
            })
        }
        Err(err) => json!({
            "ok": false,
            "error": err,
        }),
    }
}

#[tauri::command]
fn fv_prune_missing_albums(state: State<'_, AppState>, root_id: Option<i64>) -> Value {
    match state.db.prune_missing_albums(root_id) {
        Ok(removed_ids) => {
            let removed_count = removed_ids.len();
            for &aid in &removed_ids {
                state.scanner.clear_album_pdf_state(aid);
            }
            if removed_count > 0 {
                let active = state.db.active_cover_hashes();
                covers::prune_unused_covers(&active, Some(&state.covers_dir));
            }
            json!({
                "ok": true,
                "removed_count": removed_count,
                "removed_ids": removed_ids,
                "roots": state.db.list_roots(),
                "counts": state.db.get_sidebar_counts(),
                "outdated": state.db.count_outdated_albums(ENGINE_VERSION),
            })
        }
        Err(err) => json!({
            "ok": false,
            "error": err,
        }),
    }
}

#[tauri::command]
fn fv_reverify_albums(state: State<'_, AppState>, album_ids: Vec<i64>) -> Value {
    let workers = state.settings.lock().unwrap_or_else(|e| e.into_inner()).workers as usize;
    let mut queued_total = 0usize;
    let mut offline_count = 0usize;
    for aid in album_ids {
        let Some(album) = state.db.get_album(aid) else {
            continue;
        };
        let folder = album
            .get("folder_path")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        if !Path::new(&folder).is_dir() {
            offline_count += 1;
            continue;
        }
        let root_id = album.get("root_id").and_then(|v| v.as_i64());
        state.scanner.invalidate_album_pdf(aid);
        queued_total += state.scanner.enqueue_albums(&[folder], root_id, workers, true);
    }
    if queued_total == 0 && offline_count > 0 {
        return json!({
            "ok": false,
            "error": "Selected album folder(s) are offline or missing"
        });
    }
    json!({
        "ok": true,
        "queued": queued_total,
        "offline_skipped": offline_count,
        "library_status": state.scanner.library_status(),
    })
}

#[tauri::command]
fn fv_rescan_library(
    state: State<'_, AppState>,
    root_id: Option<i64>,
    force: Option<bool>,
) -> Value {
    let settings = state.settings.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let workers = settings.workers as usize;
    let eff_force = force.unwrap_or(false);
    // Incremental library rescans (`force == false`) must respect SQLite's
    // up-to-date tracking and never silently force-rescan indexed albums.
    let no_cache = eff_force;
    let pdf = settings.library_pdf;
    let pdf_dest_mode = settings.pdf_dest_mode.clone();
    let custom_dir_opt = if settings.custom_pdf_dir.trim().is_empty() {
        None
    } else {
        Some(settings.custom_pdf_dir.trim())
    };
    let scan = if let Some(rid) = root_id {
        state
            .scanner
            .enqueue_root_scan(
                rid,
                eff_force,
                workers,
                no_cache,
                pdf,
                &pdf_dest_mode,
                custom_dir_opt,
            )
            .unwrap_or_else(|e| json!({ "error": e }))
    } else {
        state.scanner.enqueue_all_roots_scan(
            eff_force,
            workers,
            no_cache,
            pdf,
            &pdf_dest_mode,
            custom_dir_opt,
        )
    };
    json!({
        "ok": true,
        "scan": scan,
        "library_status": state.scanner.library_status(),
    })
}

#[tauri::command]
fn fv_rescan_outdated(state: State<'_, AppState>, flagged_only: Option<bool>) -> Value {
    let albums = state
        .db
        .list_outdated_albums(ENGINE_VERSION, flagged_only.unwrap_or(false));
    let folders: Vec<String> = albums
        .into_iter()
        .filter_map(|a| {
            a.get("folder_path")
                .and_then(|v| v.as_str())
                .map(str::to_string)
        })
        .filter(|p| Path::new(p).is_dir())
        .collect();
    let workers = state.settings.lock().unwrap_or_else(|e| e.into_inner()).workers as usize;
    let queued = state.scanner.enqueue_albums(&folders, None, workers, false);
    json!({
        "ok": true,
        "queued": queued,
        "library_status": state.scanner.library_status(),
    })
}

#[tauri::command]
fn fv_reverify_album(state: State<'_, AppState>, album_id: i64) -> Value {
    let Some(album) = state.db.get_album(album_id) else {
        return json!({ "ok": false, "error": "Album not found" });
    };
    let folder = album
        .get("folder_path")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    if !Path::new(&folder).is_dir() {
        return json!({ "ok": false, "error": "Album folder is offline or missing" });
    }
    let root_id = album.get("root_id").and_then(|v| v.as_i64());
    let workers = state.settings.lock().unwrap_or_else(|e| e.into_inner()).workers as usize;
    state.scanner.invalidate_album_pdf(album_id);
    let queued = state.scanner.enqueue_albums(&[folder], root_id, workers, true);
    json!({
        "ok": true,
        "queued": queued,
        "library_status": state.scanner.library_status(),
    })
}

#[tauri::command]
fn fv_pause_library_scan(state: State<'_, AppState>) -> Value {
    state.scanner.pause_library();
    json!({ "ok": true, "library_status": state.scanner.library_status() })
}

#[tauri::command]
fn fv_resume_library_scan(state: State<'_, AppState>) -> Value {
    state.scanner.resume_library();
    json!({ "ok": true, "library_status": state.scanner.library_status() })
}

#[tauri::command]
fn fv_cancel_library_scan(state: State<'_, AppState>) -> Value {
    state.scanner.cancel_library();
    json!({ "ok": true, "library_status": state.scanner.library_status() })
}

// ── Quick Drop ───────────────────────────────────────────────────────────────

#[tauri::command]
#[allow(clippy::too_many_arguments)]
fn fv_start_quick_drop(
    state: State<'_, AppState>,
    target_path: String,
    pdf: Option<bool>,
    pdf_dest_mode: Option<String>,
    custom_pdf_dir: Option<String>,
    workers: Option<u32>,
    no_cache: Option<bool>,
) -> Value {
    let clean_mode = if pdf_dest_mode.as_deref() == Some("custom") {
        "custom"
    } else {
        "album"
    };
    let clean_dir = custom_pdf_dir.unwrap_or_default().trim().to_string();
    let clean_workers = workers.unwrap_or(0).min(32);
    let mut pref_updates = json!({
        "workers": clean_workers,
        "pdf_dest_mode": clean_mode,
        "quick_drop_pdf": pdf.unwrap_or(false),
    });
    if !clean_dir.is_empty() || clean_mode == "custom" {
        pref_updates["custom_pdf_dir"] = json!(clean_dir);
    }
    let updated = save_v3_settings(&pref_updates, Some(&state.data_dir));
    *state.settings.lock().unwrap_or_else(|e| e.into_inner()) = updated.clone();

    let clean_pdf = pdf.unwrap_or(false);
    let custom_dir_opt = if clean_dir.is_empty() {
        None
    } else {
        Some(clean_dir.as_str())
    };
    match state.scanner.start_quick_drop(
        &target_path,
        clean_workers as usize,
        no_cache.unwrap_or(false),
        clean_pdf,
        clean_mode,
        custom_dir_opt,
    ) {
        Ok(mut info) => {
            if let Some(obj) = info.as_object_mut() {
                obj.insert("ok".into(), json!(true));
                obj.insert("settings".into(), json!(updated));
            }
            info
        }
        Err(e) => json!({ "ok": false, "error": e }),
    }
}

#[tauri::command]
fn fv_cancel_quick_drop(state: State<'_, AppState>) -> Value {
    state.scanner.cancel_quick_drop();
    json!({ "ok": true, "quick_drop_status": state.scanner.quick_drop_status() })
}

#[tauri::command]
fn fv_promote_quick_drop(state: State<'_, AppState>) -> Value {
    let saved = state.scanner.promote_last_quick_drop_to_library();
    json!({
        "ok": true,
        "added_albums": saved.len(),
        "counts": state.db.get_sidebar_counts(),
    })
}

#[tauri::command]
fn fv_remove_recent_quick_drop(state: State<'_, AppState>, drop_id: i64) -> Value {
    match state.db.remove_recent_quick_drop(drop_id) {
        Ok(removed) => json!({
            "ok": true,
            "removed": removed,
            "recent_quick_drops": state.db.list_recent_quick_drops(10),
        }),
        Err(err) => json!({ "ok": false, "error": err }),
    }
}

#[tauri::command]
fn fv_clear_recent_quick_drops(state: State<'_, AppState>) -> Value {
    match state.db.clear_recent_quick_drops() {
        Ok(cleared) => json!({
            "ok": true,
            "cleared": cleared,
            "recent_quick_drops": [],
        }),
        Err(err) => json!({ "ok": false, "error": err }),
    }
}

#[tauri::command]
async fn fv_generate_quick_drop_pdf(
    app: AppHandle,
    state: State<'_, AppState>,
    pdf_dest_mode: Option<String>,
    custom_pdf_dir: Option<String>,
) -> Result<Value, String> {
    let clean_mode = if pdf_dest_mode.as_deref() == Some("custom") {
        "custom"
    } else {
        "album"
    };
    let mut clean_dir = custom_pdf_dir.unwrap_or_default().trim().to_string();
    if clean_mode == "custom" && clean_dir.is_empty() {
        let prev_dir = state.settings.lock().unwrap_or_else(|e| e.into_inner()).custom_pdf_dir.clone();
        let picked = fv_pick_folder(app.clone(), Some(prev_dir)).await;
        if !picked.get("ok").and_then(|v| v.as_bool()).unwrap_or(false) {
            return Ok(json!({ "ok": false, "cancelled": true }));
        }
        clean_dir = picked
            .get("path")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
    }

    let mut pref_updates = json!({ "pdf_dest_mode": clean_mode });
    if !clean_dir.is_empty() {
        pref_updates["custom_pdf_dir"] = json!(clean_dir);
    }
    let updated = save_v3_settings(&pref_updates, Some(&state.data_dir));
    *state.settings.lock().unwrap_or_else(|e| e.into_inner()) = updated.clone();

    let scanner = Arc::clone(&state.scanner);
    let mode_owned = clean_mode.to_string();
    let dir_opt = if clean_dir.is_empty() {
        None
    } else {
        Some(clean_dir)
    };
    let _ = thread::Builder::new()
        .name("flac-quick-drop-pdf".into())
        .spawn(move || {
            let mut res = scanner.generate_quick_drop_pdf(&mode_owned, dir_opt.as_deref());
            if let Some(obj) = res.as_object_mut() {
                obj.insert("lane".into(), json!("pdf"));
                obj.insert("event".into(), json!("quick_drop_pdf_done"));
            }
            let _ = app.emit("flac-event", res);
        });

    Ok(json!({ "ok": true, "started": true, "settings": updated }))
}

#[tauri::command]
async fn fv_generate_album_pdf(
    app: AppHandle,
    state: State<'_, AppState>,
    album_id: i64,
    pdf_dest_mode: Option<String>,
    custom_pdf_dir: Option<String>,
) -> Result<Value, String> {
    let Some(album) = state.db.get_album(album_id) else {
        return Ok(json!({ "ok": false, "error": "Album not found" }));
    };
    let folder_path = album
        .get("folder_path")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let album_title = album
        .get("title")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

    let output_dir: Option<String> = if pdf_dest_mode.as_deref() == Some("custom") {
        let trimmed = custom_pdf_dir.unwrap_or_default().trim().to_string();
        if !trimmed.is_empty() {
            Some(trimmed)
        } else {
            let picked = fv_pick_folder(app.clone(), None).await;
            if !picked.get("ok").and_then(|v| v.as_bool()).unwrap_or(false) {
                return Ok(json!({ "ok": false, "cancelled": true }));
            }
            picked
                .get("path")
                .and_then(|v| v.as_str())
                .map(str::to_string)
        }
    } else {
        None
    };

    let scanner = Arc::clone(&state.scanner);
    let _ = thread::Builder::new()
        .name("flac-album-pdf".into())
        .spawn(move || {
            let mut res = scanner.generate_album_pdf(album_id, &folder_path, output_dir.as_deref());
            if let Some(obj) = res.as_object_mut() {
                obj.insert("lane".into(), json!("pdf"));
                obj.insert("event".into(), json!("pdf_done"));
                obj.insert("album_id".into(), json!(album_id));
                obj.insert("album_title".into(), json!(album_title));
            }
            let _ = app.emit("flac-event", res);
        });

    Ok(json!({ "ok": true, "started": true }))
}

// ── Export, OS integration, offline mode, updates ────────────────────────────

#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn fv_export_tracks(
    app: AppHandle,
    state: State<'_, AppState>,
    fmt: Option<String>,
    view: Option<String>,
    album_id: Option<i64>,
    root_id: Option<i64>,
    verdict_pill: Option<String>,
    search: Option<String>,
    dest_path: Option<String>,
) -> Result<Value, String> {
    let ext = if fmt.as_deref().is_some_and(|s| s.eq_ignore_ascii_case("json")) {
        "json"
    } else {
        "csv"
    };
    // Always prompt via the native OS Save dialog so untrusted frontend code
    // cannot overwrite arbitrary files on disk.
    let _ = dest_path;
    let ext_owned = ext.to_string();
    let picked = tauri::async_runtime::spawn_blocking(move || {
        let filter_name = if ext_owned == "json" {
            "JSON files"
        } else {
            "CSV files"
        };
        app.dialog()
            .file()
            .set_file_name(format!("flac_verifier_library.{ext_owned}"))
            .add_filter(filter_name, &[&ext_owned])
            .blocking_save_file()
    })
    .await
    .ok()
    .flatten();
    let target = match picked.and_then(|fp| fp.into_path().ok()) {
        Some(p) => normalize_path(&p.to_string_lossy()),
        None => return Ok(json!({ "ok": false, "cancelled": true })),
    };

    let q = TrackQuery {
        album_id,
        root_id,
        view: view.unwrap_or_else(|| "all".into()),
        verdict_pill: verdict_pill.unwrap_or_else(|| "all".into()),
        search: search.unwrap_or_default(),
        sort_by: "score".into(),
        sort_desc: false,
        limit: None,
        offset: 0,
    };

    let privacy = state
        .settings
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .path_privacy_options();
    let res = if ext == "json" {
        state.db.export_tracks_json_with_privacy(&target, &q, privacy)
    } else {
        state.db.export_tracks_csv_with_privacy(&target, &q, privacy)
    };
    Ok(match res {
        Ok(count) => json!({ "ok": true, "path": target, "count": count }),
        Err(e) => json!({ "ok": false, "error": e }),
    })
}

#[cfg(windows)]
fn shell_open_windows(target: &str) -> Result<(), String> {
    #[link(name = "shell32")]
    extern "system" {
        fn ShellExecuteW(
            hwnd: isize,
            lp_operation: *const u16,
            lp_file: *const u16,
            lp_parameters: *const u16,
            lp_directory: *const u16,
            n_show_cmd: i32,
        ) -> isize;
    }
    const SW_SHOWNORMAL: i32 = 1;
    let to_wide = |s: &str| -> Vec<u16> { s.encode_utf16().chain(std::iter::once(0)).collect() };
    let op = to_wide("open");
    let file = to_wide(target);
    let rc = unsafe {
        ShellExecuteW(
            0,
            op.as_ptr(),
            file.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    if rc > 32 {
        Ok(())
    } else {
        Err(format!("ShellExecuteW failed with code {rc}"))
    }
}

/// Resolves a shell-safe Windows path for `ShellExecuteW` / `ILCreateFromPathW`.
///
/// When `norm` exceeds 240 characters, queries `GetShortPathNameW` over the
/// extended-length `\\?\` path so Shell APIs succeed even when Windows
/// `LongPathsEnabled` is disabled, falling back to `norm` if 8.3 short names
/// are disabled on the target volume.
#[cfg(windows)]
fn shell_target_windows(norm: &str) -> String {
    if norm.len() <= 240 {
        return norm.to_string();
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GetShortPathNameW(
            lpsz_long_path: *const u16,
            lpsz_short_path: *mut u16,
            cch_buffer: u32,
        ) -> u32;
    }
    let ext = flac_verifier_core::flac_io::normalize_path_fs(Path::new(norm));
    let w_ext: Vec<u16> = ext
        .to_string_lossy()
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    // SAFETY: `w_ext` is NUL-terminated UTF-16; first call queries required length.
    let needed = unsafe { GetShortPathNameW(w_ext.as_ptr(), std::ptr::null_mut(), 0) };
    if needed == 0 || needed > 32_768 {
        return norm.to_string();
    }
    let mut buf = vec![0u16; needed as usize];
    // SAFETY: `buf` has capacity `needed` UTF-16 code units.
    let written = unsafe { GetShortPathNameW(w_ext.as_ptr(), buf.as_mut_ptr(), needed) };
    if written == 0 || (written as usize) >= buf.len() {
        return norm.to_string();
    }
    let short = String::from_utf16_lossy(&buf[..written as usize]);
    if let Some(rest) = short.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = short.strip_prefix(r"\\?\") {
        rest.to_string()
    } else {
        short
    }
}

#[cfg(windows)]
fn reveal_in_explorer_windows(target: &str, is_file: bool, is_dir: bool) -> Result<(), String> {
    if !is_file {
        if is_dir {
            return shell_open_windows(target);
        }
        return Err("Target path must be an existing file or directory".to_string());
    }
    #[link(name = "shell32")]
    extern "system" {
        fn ILCreateFromPathW(psz_path: *const u16) -> *mut std::ffi::c_void;
        fn SHOpenFolderAndSelectItems(
            pidl_folder: *const std::ffi::c_void,
            cidl: u32,
            apidl: *const *const std::ffi::c_void,
            dw_flags: u32,
        ) -> i32;
        fn ILFree(pidl: *mut std::ffi::c_void);
    }
    #[link(name = "ole32")]
    extern "system" {
        fn CoInitializeEx(pv_reserved: *mut std::ffi::c_void, dw_coinit: u32) -> i32;
        fn CoUninitialize();
    }
    let w_path: Vec<u16> = target.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let co_hr = CoInitializeEx(std::ptr::null_mut(), 0x2); // COINIT_APARTMENTTHREADED
        let com_inited = co_hr == 0 || co_hr == 1; // S_OK or S_FALSE
        let pidl = ILCreateFromPathW(w_path.as_ptr());
        if pidl.is_null() {
            if com_inited {
                CoUninitialize();
            }
            return Err("Could not resolve shell item for path".to_string());
        }
        let hr = SHOpenFolderAndSelectItems(pidl, 0, std::ptr::null(), 0);
        ILFree(pidl);
        if com_inited {
            CoUninitialize();
        }
        if hr >= 0 {
            Ok(())
        } else {
            Err(format!("SHOpenFolderAndSelectItems failed (0x{:08x})", hr as u32))
        }
    }
}

#[tauri::command]
fn fv_reveal_in_explorer(state: State<'_, AppState>, path: String) -> Value {
    let norm = normalize_path(&path);
    if !state.scanner.is_authorized_reveal_path(&norm) {
        return json!({
            "ok": false,
            "error": "Path is invalid or UNC share is not part of a registered library root"
        });
    }
    let fs_path = flac_verifier_core::flac_io::normalize_path_fs(Path::new(&norm));
    let is_file = fs_path.is_file();
    let is_dir = !is_file && fs_path.is_dir();
    if !is_file && !is_dir {
        return json!({ "ok": false, "error": "Path does not exist on disk" });
    }
    #[cfg(windows)]
    let res = {
        let shell_target = shell_target_windows(&norm);
        reveal_in_explorer_windows(&shell_target, is_file, is_dir)
    };
    #[cfg(target_os = "macos")]
    let res = Command::new("open")
        .arg("-R")
        .arg(&norm)
        .spawn()
        .map(|_| ())
        .map_err(|e| e.to_string());
    #[cfg(all(not(windows), not(target_os = "macos")))]
    let res = {
        let p = Path::new(&norm);
        let folder = if is_file {
            p.parent().unwrap_or(p)
        } else {
            p
        };
        Command::new("xdg-open")
            .arg(folder)
            .spawn()
            .map(|_| ())
            .map_err(|e| e.to_string())
    };
    match res {
        Ok(()) => json!({ "ok": true }),
        Err(e) => json!({ "ok": false, "error": e }),
    }
}

#[tauri::command]
fn fv_open_external_path(state: State<'_, AppState>, path: String) -> Value {
    let norm = normalize_path(&path);
    if norm.is_empty() || norm.bytes().any(|b| b == 0) {
        return json!({ "ok": false, "error": "Invalid or unsupported file path" });
    }
    let custom_pdf_dir = {
        let guard = state.settings.lock().unwrap_or_else(|e| e.into_inner());
        if guard.custom_pdf_dir.trim().is_empty() {
            None
        } else {
            Some(guard.custom_pdf_dir.clone())
        }
    };
    if !state
        .scanner
        .is_authorized_external_pdf(&norm, custom_pdf_dir.as_deref())
    {
        return json!({
            "ok": false,
            "error": "PDF path must belong to a generated report, registered library root, or configured report folder"
        });
    }
    let fs_path = flac_verifier_core::flac_io::normalize_path_fs(Path::new(&norm));
    if !fs_path.is_file() {
        return json!({ "ok": false, "error": "Only existing PDF reports can be opened directly" });
    }
    #[cfg(windows)]
    let res = {
        let shell_target = shell_target_windows(&norm);
        shell_open_windows(&shell_target)
    };
    #[cfg(target_os = "macos")]
    let res = Command::new("open")
        .arg(&norm)
        .spawn()
        .map(|_| ())
        .map_err(|e| e.to_string());
    #[cfg(all(not(windows), not(target_os = "macos")))]
    let res = Command::new("xdg-open")
        .arg(&norm)
        .spawn()
        .map(|_| ())
        .map_err(|e| e.to_string());
    match res {
        Ok(()) => json!({ "ok": true }),
        Err(e) => json!({ "ok": false, "error": e }),
    }
}

#[tauri::command]
fn fv_open_external_url(url: String) -> Value {
    // Strict HTTPS allowlist: only official repository / GitHub Releases pages may be opened.
    let clean = match updater::validate_release_page_url(&url) {
        Ok(valid) => valid,
        Err(err) => return json!({ "ok": false, "error": err }),
    };
    #[cfg(windows)]
    let res = shell_open_windows(&clean);
    #[cfg(target_os = "macos")]
    let res = Command::new("open")
        .arg(&clean)
        .spawn()
        .map(|_| ())
        .map_err(|e| e.to_string());
    #[cfg(all(not(windows), not(target_os = "macos")))]
    let res = Command::new("xdg-open")
        .arg(&clean)
        .spawn()
        .map(|_| ())
        .map_err(|e| e.to_string());
    match res {
        Ok(()) => json!({ "ok": true }),
        Err(e) => json!({ "ok": false, "error": e }),
    }
}

fn desktop_platform_label() -> &'static str {
    if cfg!(windows) {
        "Windows"
    } else if cfg!(target_os = "macos") {
        "macOS"
    } else {
        "Linux"
    }
}

struct DiagnosticBundle {
    scope: String,
    json_pretty: String,
    json_compact: String,
    issue_url: String,
    json_prefilled: bool,
    suggested_filename: String,
    offline_mode: bool,
}

#[allow(clippy::too_many_arguments)]
fn build_desktop_diagnostic_bundle(
    state: &AppState,
    scope: Option<String>,
    track_id: Option<i64>,
    album_id: Option<i64>,
    raw_track: Option<Value>,
    raw_album_tracks: Option<Vec<Value>>,
    album_title: Option<String>,
) -> Result<DiagnosticBundle, String> {
    let settings = state
        .settings
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let privacy = settings.path_privacy_options();
    let offline_mode = settings.offline_mode;

    let resolved_scope = if scope.as_deref() == Some("album") {
        "album".to_string()
    } else {
        "track".to_string()
    };

    let mut ctx = DiagnosticContext::new(APP_VERSION, desktop_platform_label());
    ctx.include_folder_names = privacy.include_folder_names;

    let mut resolved_album_title = album_title
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    // Resolve library album tracks when `album_id` is available.
    let mut resolved_album_id = album_id;
    let mut resolved_track: Option<Value> = None;

    if resolved_scope == "track" {
        if let Some(tid) = track_id {
            if let Some(db_track) = state.db.get_track(tid, true) {
                if resolved_album_id.is_none() {
                    resolved_album_id = db_track.get("album_id").and_then(|v| v.as_i64());
                }
                if resolved_album_title.is_none() {
                    resolved_album_title = db_track
                        .get("album_title")
                        .and_then(|v| v.as_str())
                        .map(str::to_string);
                }
                resolved_track = db_track.get("raw_result").cloned().or(Some(db_track));
            }
        }
        if resolved_track.is_none() {
            resolved_track = raw_track;
        }
    }

    let mut resolved_album_tracks: Vec<Value> = Vec::new();
    if let Some(aid) = resolved_album_id {
        if resolved_album_title.is_none() {
            if let Some(alb) = state.db.get_album(aid) {
                resolved_album_title = alb
                    .get("title")
                    .and_then(|v| v.as_str())
                    .map(str::to_string);
            }
        }
        let rows = state.db.get_album_raw_results(aid);
        resolved_album_tracks = rows.into_iter().map(|(_, _, _, _, _, raw)| raw).collect();
    } else if let Some(raw_list) = raw_album_tracks {
        resolved_album_tracks = raw_list;
    }

    ctx.album_title = resolved_album_title;

    let payload = if resolved_scope == "album" {
        if resolved_album_tracks.is_empty() {
            return Err("No album tracks available for diagnostic export".to_string());
        }
        build_album_diagnostic(&resolved_album_tracks, &ctx)
    } else {
        let track_val = resolved_track
            .or_else(|| resolved_album_tracks.first().cloned())
            .ok_or_else(|| "Track diagnostic data not found".to_string())?;
        let ctx_slice = if resolved_album_tracks.is_empty() {
            None
        } else {
            Some(resolved_album_tracks.as_slice())
        };
        build_track_diagnostic(&track_val, ctx_slice, &ctx)
    };

    let issue = build_verdict_issue_url(&payload);
    let json_pretty =
        serde_json::to_string_pretty(&payload).map_err(|e| format!("JSON format error: {e}"))?;
    let json_compact =
        serde_json::to_string(&payload).map_err(|e| format!("JSON format error: {e}"))?;

    Ok(DiagnosticBundle {
        scope: resolved_scope,
        json_pretty,
        json_compact,
        issue_url: issue.url,
        json_prefilled: issue.json_prefilled,
        suggested_filename: issue.suggested_filename,
        offline_mode,
    })
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
fn fv_build_diagnostic_report(
    state: State<'_, AppState>,
    scope: Option<String>,
    track_id: Option<i64>,
    album_id: Option<i64>,
    raw_track: Option<Value>,
    raw_album_tracks: Option<Vec<Value>>,
    album_title: Option<String>,
) -> Value {
    match build_desktop_diagnostic_bundle(
        &state,
        scope,
        track_id,
        album_id,
        raw_track,
        raw_album_tracks,
        album_title,
    ) {
        Ok(b) => json!({
            "ok": true,
            "scope": b.scope,
            "json_pretty": b.json_pretty,
            "json_compact": b.json_compact,
            "issue_url": b.issue_url,
            "json_prefilled": b.json_prefilled,
            "suggested_filename": b.suggested_filename,
            "offline_mode": b.offline_mode,
            "private_email": PRIVATE_REPORT_EMAIL,
        }),
        Err(err) => json!({ "ok": false, "error": err }),
    }
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn fv_save_diagnostic_json(
    app: AppHandle,
    state: State<'_, AppState>,
    scope: Option<String>,
    track_id: Option<i64>,
    album_id: Option<i64>,
    raw_track: Option<Value>,
    raw_album_tracks: Option<Vec<Value>>,
    album_title: Option<String>,
) -> Result<Value, String> {
    let bundle = match build_desktop_diagnostic_bundle(
        &state,
        scope,
        track_id,
        album_id,
        raw_track,
        raw_album_tracks,
        album_title,
    ) {
        Ok(b) => b,
        Err(err) => return Ok(json!({ "ok": false, "error": err })),
    };

    let suggested = bundle.suggested_filename.clone();
    let picked = tauri::async_runtime::spawn_blocking(move || {
        app.dialog()
            .file()
            .set_file_name(suggested)
            .add_filter("JSON files", &["json"])
            .blocking_save_file()
    })
    .await
    .ok()
    .flatten();

    let target = match picked.and_then(|fp| fp.into_path().ok()) {
        Some(p) => normalize_path(&p.to_string_lossy()),
        None => return Ok(json!({ "ok": false, "cancelled": true })),
    };

    match fs::write(&target, format!("{}\n", bundle.json_pretty)) {
        Ok(()) => Ok(json!({
            "ok": true,
            "path": target,
            "filename": bundle.suggested_filename,
        })),
        Err(e) => Ok(json!({ "ok": false, "error": format!("Could not save file: {e}") })),
    }
}

fn open_verdict_issue_url_impl(url: &str, offline_mode: bool) -> Value {
    let clean = match validate_verdict_issue_url(url) {
        Ok(valid) => valid,
        Err(err) => return json!({ "ok": false, "error": err }),
    };
    // Invariant #5: offline_mode short-circuits strictly before any platform/network code.
    if offline_mode {
        return json!({
            "ok": false,
            "offline_mode": true,
            "url": clean,
            "error": "Offline mode is enabled. Copy the URL below to open it manually.",
        });
    }
    #[cfg(windows)]
    let res = shell_open_windows(&clean);
    #[cfg(target_os = "macos")]
    let res = Command::new("open")
        .arg(&clean)
        .spawn()
        .map(|_| ())
        .map_err(|e| e.to_string());
    #[cfg(all(not(windows), not(target_os = "macos")))]
    let res = Command::new("xdg-open")
        .arg(&clean)
        .spawn()
        .map(|_| ())
        .map_err(|e| e.to_string());
    match res {
        Ok(()) => json!({ "ok": true, "url": clean }),
        Err(e) => json!({ "ok": false, "error": e, "url": clean }),
    }
}

#[tauri::command]
fn fv_open_verdict_issue_url(state: State<'_, AppState>, url: String) -> Value {
    let offline_mode = state
        .settings
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .offline_mode;
    open_verdict_issue_url_impl(&url, offline_mode)
}

#[tauri::command]
fn fv_set_offline_mode(state: State<'_, AppState>, enabled: bool) -> Value {
    let copy = {
        let mut guard = state.settings.lock().unwrap_or_else(|e| e.into_inner());
        let updated = save_v3_settings(&json!({ "offline_mode": enabled }), Some(&state.data_dir));
        *guard = updated.clone();
        updated
    };
    if enabled {
        *state.update_info.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
    json!({ "ok": true, "offline_mode": enabled, "settings": copy })
}

#[tauri::command]
async fn fv_check_updates(state: State<'_, AppState>, force: Option<bool>) -> Result<Value, String> {
    let offline = state
        .settings
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .offline_mode
        && !force.unwrap_or(false);
    let info = tauri::async_runtime::spawn_blocking(move || {
        updater::check_for_update(APP_VERSION, offline, None)
    })
    .await
    .map_err(|e| e.to_string())?;
    if info.get("available").and_then(|v| v.as_bool()).unwrap_or(false) {
        *state.update_info.lock().unwrap_or_else(|e| e.into_inner()) = Some(info.clone());
    }
    Ok(info)
}

#[tauri::command]
fn fv_install_update(app: AppHandle, state: State<'_, AppState>) -> Value {
    let info = state
        .update_info
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let Some(info) = info.filter(|v| v.get("available").and_then(|b| b.as_bool()).unwrap_or(false)) else {
        return json!({ "ok": false, "error": "No update is currently available" });
    };

    let portable = info
        .get("is_portable")
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
        || is_portable_mode(None);
    if portable {
        let rel_url = info
            .get("release_url")
            .and_then(|v| v.as_str())
            .unwrap_or(updater::RELEASES_BASE_URL);
        if let Err(err) = updater::validate_release_page_url(rel_url) {
            return json!({ "ok": false, "error": err });
        }
        let open_res = fv_open_external_url(rel_url.to_string());
        if !open_res.get("ok").and_then(|v| v.as_bool()).unwrap_or(false) {
            return open_res;
        }
        return json!({ "ok": true, "mode": "portable", "opened_url": rel_url });
    }

    if state
        .update_in_progress
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return json!({ "ok": false, "error": "An update download is already in progress" });
    }

    let scanner = Arc::clone(&state.scanner);
    let app_handle = app.clone();
    let _ = thread::Builder::new()
        .name("flac-updater".into())
        .spawn(move || {
            let clear_flag = |ah: &AppHandle| {
                if let Some(st) = ah.try_state::<AppState>() {
                    st.update_in_progress.store(false, Ordering::SeqCst);
                }
            };
            let version = info
                .get("version")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let _ = app_handle.emit(
                "flac-event",
                json!({
                    "lane": "updater",
                    "event": "download_started",
                    "version": version,
                }),
            );

            let dl = updater::download_and_verify_installer(&info, |done, total| {
                let _ = app_handle.emit(
                    "flac-event",
                    json!({
                        "lane": "updater",
                        "event": "download_progress",
                        "downloaded": done,
                        "total": total,
                    }),
                );
            });
            if !dl.get("ok").and_then(|v| v.as_bool()).unwrap_or(false) {
                clear_flag(&app_handle);
                let _ = app_handle.emit(
                    "flac-event",
                    json!({
                        "lane": "updater",
                        "event": "download_error",
                        "error": dl.get("error").and_then(|v| v.as_str()).unwrap_or("Update download failed"),
                    }),
                );
                return;
            }

            let _ = app_handle.emit(
                "flac-event",
                json!({
                    "lane": "updater",
                    "event": "installing",
                    "version": version,
                }),
            );
            thread::sleep(std::time::Duration::from_millis(250));
            scanner.shutdown();

            let inst_path = dl
                .get("installer_path")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let verified_sha = dl.get("sha256").and_then(|v| v.as_str()).unwrap_or("");
            let launched =
                updater::launch_installer(inst_path, verified_sha, Some(std::process::id()));
            if !launched.get("ok").and_then(|v| v.as_bool()).unwrap_or(false) {
                clear_flag(&app_handle);
                let _ = app_handle.emit(
                    "flac-event",
                    json!({
                        "lane": "updater",
                        "event": "download_error",
                        "error": launched.get("error").and_then(|v| v.as_str()).unwrap_or("Could not start installer"),
                    }),
                );
                return;
            }
            app_handle.exit(0);
        });

    json!({ "ok": true, "mode": "installed", "started": true })
}

#[tauri::command]
fn fv_normalize_paths(raw_paths: Vec<String>) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for raw in raw_paths {
        let norm = normalize_path(&raw);
        if norm.is_empty() || !Path::new(&norm).exists() {
            continue;
        }
        let key = paths::path_key(&norm);
        if seen.insert(key) {
            out.push(norm);
        }
    }
    out
}

fn startup_log_path() -> PathBuf {
    #[cfg(windows)]
    {
        std::env::temp_dir().join("flac_verifier_rust_startup.log")
    }
    #[cfg(not(windows))]
    {
        let dir = PathBuf::from(resolve_data_dir(None, None));
        let _ = fs::create_dir_all(&dir);
        dir.join("startup.log")
    }
}

fn startup_log_enabled() -> bool {
    cfg!(debug_assertions) || std::env::var_os("FLAC_VERIFIER_DEBUG_LOG").is_some()
}

fn reset_startup_log() {
    if !startup_log_enabled() {
        return;
    }
    let p = startup_log_path();
    let _ = fs::write(&p, "");
}

fn log_startup(line: &str) {
    if !startup_log_enabled() {
        return;
    }
    let p = startup_log_path();
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&p) {
        let _ = writeln!(f, "[{}] {line}", paths::utc_now_iso());
    }
}

fn log_fatal(line: &str) {
    let p = startup_log_path();
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&p) {
        let _ = writeln!(f, "[{}] {line}", paths::utc_now_iso());
    }
}

fn webview2_sessions_root() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        if let Ok(local) = std::env::var("LOCALAPPDATA") {
            if !local.trim().is_empty() {
                return Some(
                    PathBuf::from(local)
                        .join("FLAC Verifier")
                        .join("WebView2_v4_sessions"),
                );
            }
        }
    }
    None
}

/// Removes stale per-PID fallback WebView2 directories left behind by previous
/// exited instances. Directories still held open by a live concurrent instance
/// fail to delete on Windows and are left untouched.
fn prune_stale_webview2_sessions() {
    let Some(root) = webview2_sessions_root() else {
        return;
    };
    let current_name = format!("pid_{}", std::process::id());
    if let Ok(entries) = fs::read_dir(&root) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with("pid_") && name != current_name {
                let _ = fs::remove_dir_all(entry.path());
            }
        }
    }
}

/// Returns an ordered list of WebView2 `user_data_folder` candidates:
/// 1. Primary persistent v4 profile (`%LOCALAPPDATA%\FLAC Verifier\WebView2_v4`,
///    isolated from Python v3 `pywebview` and legacy `WebView2` profiles).
/// 2. Per-process isolated fallback (`WebView2_v4_sessions\pid_<PID>`) used
///    automatically when WebView2 returns `HRESULT(0x800700AA)` (`ERROR_BUSY`)
///    due to a concurrent instance, lingering `msedgewebview2.exe`, or elevation mismatch.
/// 3. Temporary directory fallback (`%TEMP%\FLAC_Verifier_WebView2_pid_<PID>`) if
///    `%LOCALAPPDATA%` itself is locked or blocked by Controlled Folder Access.
fn resolve_webview2_candidates() -> Vec<PathBuf> {
    let pid = std::process::id();
    let mut candidates = Vec::with_capacity(3);
    #[cfg(windows)]
    {
        if let Ok(local) = std::env::var("LOCALAPPDATA") {
            if !local.trim().is_empty() {
                let base = PathBuf::from(local).join("FLAC Verifier");
                candidates.push(base.join("WebView2_v4"));
                candidates.push(base.join("WebView2_v4_sessions").join(format!("pid_{pid}")));
            }
        }
    }
    if candidates.is_empty() {
        candidates.push(PathBuf::from(resolve_data_dir(None, None)).join("webview_data_v4"));
    }
    candidates.push(std::env::temp_dir().join(format!("FLAC_Verifier_WebView2_pid_{pid}")));
    candidates
}

#[cfg(windows)]
fn show_fatal_error(title: &str, message: &str) {
    log_fatal(&format!("FATAL: {title} | {message}"));
    #[link(name = "user32")]
    extern "system" {
        fn MessageBoxW(
            hwnd: isize,
            text: *const u16,
            caption: *const u16,
            u_type: u32,
        ) -> i32;
    }
    let to_wide = |s: &str| -> Vec<u16> { s.encode_utf16().chain(std::iter::once(0)).collect() };
    let w_text = to_wide(message);
    let w_title = to_wide(title);
    unsafe {
        MessageBoxW(0, w_text.as_ptr(), w_title.as_ptr(), 0x0000_0010); // MB_ICONERROR
    }
}

#[cfg(not(windows))]
fn show_fatal_error(title: &str, message: &str) {
    log_fatal(&format!("FATAL: {title} | {message}"));
    eprintln!("{title}: {message}");
}

fn main() {
    #[cfg(target_os = "linux")]
    let linux_dmabuf_default_applied = apply_linux_webkit_env_defaults();

    reset_startup_log();
    std::panic::set_hook(Box::new(|info| {
        let loc = info
            .location()
            .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
            .unwrap_or_else(|| "unknown".to_string());
        let msg = format!("Unexpected panic at {loc}:\n\n{info}\n\nLog: {}", startup_log_path().display());
        show_fatal_error("FLAC Verifier - Startup Panic", &msg);
    }));

    log_startup(&format!(
        "step 1: main() entered, exe={:?}, cwd={:?}",
        std::env::current_exe().ok(),
        std::env::current_dir().ok()
    ));
    #[cfg(target_os = "linux")]
    if linux_dmabuf_default_applied {
        log_startup(&format!(
            "step 1b: set {WEBKIT_DISABLE_DMABUF_ENV}=1 (default Linux WebKitGTK DMA-BUF workaround)"
        ));
    } else {
        log_startup(&format!(
            "step 1b: preserving user override {WEBKIT_DISABLE_DMABUF_ENV}={:?}",
            std::env::var_os(WEBKIT_DISABLE_DMABUF_ENV)
        ));
    }

    let initial_path = std::env::args()
        .nth(1)
        .map(|s| normalize_path(&s))
        .filter(|s| !s.is_empty() && Path::new(s).exists());

    let data_dir = resolve_data_dir(None, None);
    let db_path = default_db_path(Some(&data_dir));
    let covers_dir = default_covers_dir(Some(&data_dir));
    let specs_dir = default_specs_dir(Some(&data_dir));
    let initial_settings = load_v3_settings(Some(&data_dir));
    let initial_dark = initial_settings.theme != "light";
    log_startup(&format!(
        "step 2: data_dir={data_dir}, db_path={db_path}, portable={}",
        is_portable_mode(None)
    ));

    let db = match LibraryDb::open(Some(&db_path)) {
        Ok(db) => Arc::new(db),
        Err(err) => {
            show_fatal_error(
                "FLAC Verifier - Startup Error",
                &format!("Could not open library database at:\n{db_path}\n\n{err}"),
            );
            return;
        }
    };
    log_startup("step 3: LibraryDb::open OK");

    let covers_dir_proto = covers_dir.clone();

    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .register_uri_scheme_protocol("fvcover", move |_ctx, request| {
            let method = request.method().as_str();
            if method != "GET" && method != "HEAD" {
                return tauri::http::Response::builder()
                    .status(405)
                    .body(Vec::new())
                    .unwrap();
            }
            let uri_path = request.uri().path().trim_start_matches('/');
            let hash = uri_path
                .strip_suffix(".webp")
                .or_else(|| uri_path.strip_suffix(".jpg"))
                .unwrap_or(uri_path);
            if let Some(full) = covers::cover_file_path(hash, Some(&covers_dir_proto)) {
                if let Ok(bytes) = fs::read(&full) {
                    let content_type = if bytes.len() >= 12
                        && &bytes[0..4] == b"RIFF"
                        && &bytes[8..12] == b"WEBP"
                    {
                        "image/webp"
                    } else if bytes.len() >= 3 && bytes[0] == 0xFF && bytes[1] == 0xD8 {
                        "image/jpeg"
                    } else {
                        "application/octet-stream"
                    };
                    let body = if method == "HEAD" { Vec::new() } else { bytes };
                    return tauri::http::Response::builder()
                        .status(200)
                        .header("Content-Type", content_type)
                        .header("X-Content-Type-Options", "nosniff")
                        .header("Cache-Control", "public, max-age=86400")
                        .body(body)
                        .unwrap();
                }
            }
            tauri::http::Response::builder()
                .status(404)
                .header("X-Content-Type-Options", "nosniff")
                .body(Vec::new())
                .unwrap()
        })
        .setup(move |app| {
            log_startup("step 4: Tauri setup() entered");
            let app_handle = app.handle().clone();
            let event_sink: scan_manager::EventSink = Arc::new(move |payload| {
                let _ = app_handle.emit("flac-event", payload);
            });
            let scanner = Arc::new(ScanManager::new(
                Arc::clone(&db),
                ENGINE_VERSION,
                covers_dir.clone(),
                specs_dir.clone(),
                event_sink,
            ));
            scanner.set_pdf_privacy(initial_settings.path_privacy_options());

            let startup_offline = initial_settings.offline_mode;
            app.manage(AppState {
                db,
                scanner,
                data_dir,
                covers_dir,
                specs_dir,
                initial_path,
                settings: Mutex::new(initial_settings),
                update_info: Mutex::new(None),
                update_in_progress: AtomicBool::new(false),
                spec_cancel: Mutex::new(None),
                spec_prefetch_cancel: Mutex::new(None),
            });
            log_startup("step 5: AppState managed, creating main WebviewWindow");

            if !startup_offline {
                let upd_app = app.handle().clone();
                let _ = thread::Builder::new()
                    .name("flac-startup-update-check".into())
                    .spawn(move || {
                        thread::sleep(std::time::Duration::from_secs(2));
                        if let Some(st) = upd_app.try_state::<AppState>() {
                            if st.settings.lock().unwrap_or_else(|e| e.into_inner()).offline_mode {
                                return;
                            }
                        }
                        let info = updater::check_for_update(APP_VERSION, false, None);
                        if info.get("available").and_then(|v| v.as_bool()).unwrap_or(false) {
                            if let Some(st) = upd_app.try_state::<AppState>() {
                                *st.update_info.lock().unwrap_or_else(|e| e.into_inner()) =
                                    Some(info.clone());
                            }
                            let _ = upd_app.emit(
                                "flac-event",
                                json!({
                                    "lane": "updater",
                                    "event": "update_available",
                                    "info": info,
                                }),
                            );
                        }
                    });
            }

            prune_stale_webview2_sessions();
            let win_cfg = app
                .config()
                .app
                .windows
                .first()
                .cloned()
                .ok_or_else(|| "Missing main window config in tauri.conf.json".to_string())?;

            let candidates = resolve_webview2_candidates();
            let mut created_win = None;
            let mut last_err: Option<tauri::Error> = None;
            for (attempt, wv2_dir) in candidates.iter().enumerate() {
                let _ = fs::create_dir_all(wv2_dir);
                log_startup(&format!(
                    "step 5b: attempt {} WebView2 data_directory={}",
                    attempt + 1,
                    wv2_dir.display()
                ));
                match WebviewWindowBuilder::from_config(app.handle(), &win_cfg)
                    .and_then(|b| b.data_directory(wv2_dir.clone()).build())
                {
                    Ok(w) => {
                        created_win = Some(w);
                        break;
                    }
                    Err(err) => {
                        log_fatal(&format!(
                            "WebView2 attempt {} failed on {}: {err}",
                            attempt + 1,
                            wv2_dir.display()
                        ));
                        last_err = Some(err);
                    }
                }
            }

            let win = match created_win {
                Some(w) => w,
                None => {
                    let err_txt = last_err
                        .map(|e| e.to_string())
                        .unwrap_or_else(|| "Unknown WebView2 initialization failure".to_string());
                    show_fatal_error(
                        "FLAC Verifier - Window Error",
                        &format!(
                            "Could not create the WebView2 desktop window after trying isolated profiles:\n\n{err_txt}\n\nLog: {}",
                            startup_log_path().display()
                        ),
                    );
                    // Exit cleanly instead of returning `Err` into Tauri's `.run()` panic hook,
                    // preventing a redundant second "Startup Panic" dialog.
                    std::process::exit(1);
                }
            };
            apply_dwm_titlebar(&win, initial_dark);
            let _ = win.show();
            let _ = win.set_focus();
            log_startup("step 6: main WebviewWindow created and shown OK");
            Ok(())
        })
        .on_window_event(|window, event| {
            if matches!(event, WindowEvent::CloseRequested { .. } | WindowEvent::Destroyed) {
                if let Some(state) = window.try_state::<AppState>() {
                    if let Some(prev) = state.spec_cancel.lock().unwrap_or_else(|e| e.into_inner()).take() {
                        prev.store(true, Ordering::SeqCst);
                    }
                    if let Some(prev) = state.spec_prefetch_cancel.lock().unwrap_or_else(|e| e.into_inner()).take() {
                        prev.store(true, Ordering::SeqCst);
                    }
                    state.scanner.shutdown();
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            fv_bootstrap,
            fv_set_theme,
            fv_save_preferences,
            fv_search_library,
            fv_get_overview,
            fv_get_albums,
            fv_get_album_detail,
            fv_get_tracks,
            fv_get_track_detail,
            fv_get_spectrogram_binary,
            fv_prefetch_spectrogram,
            fv_set_track_reviewed,
            fv_set_tracks_reviewed,
            fv_pick_folder,
            fv_pick_flac_file,
            fv_add_library_folder,
            fv_remove_library_folder,
            fv_remove_album,
            fv_remove_albums,
            fv_prune_missing_albums,
            fv_rescan_library,
            fv_rescan_outdated,
            fv_reverify_album,
            fv_reverify_albums,
            fv_pause_library_scan,
            fv_resume_library_scan,
            fv_cancel_library_scan,
            fv_start_quick_drop,
            fv_cancel_quick_drop,
            fv_promote_quick_drop,
            fv_remove_recent_quick_drop,
            fv_clear_recent_quick_drops,
            fv_generate_quick_drop_pdf,
            fv_generate_album_pdf,
            fv_export_tracks,
            fv_reveal_in_explorer,
            fv_open_external_path,
            fv_open_external_url,
            fv_build_diagnostic_report,
            fv_save_diagnostic_json,
            fv_open_verdict_issue_url,
            fv_set_offline_mode,
            fv_check_updates,
            fv_install_update,
            fv_normalize_paths,
        ])
        .run(tauri::generate_context!())
        .unwrap_or_else(|err| {
            show_fatal_error(
                "FLAC Verifier - Startup Error",
                &format!("Could not start FLAC Verifier desktop window:\n\n{err}"),
            );
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn webview2_candidates_isolate_v4_and_provide_pid_fallbacks() {
        let cands = resolve_webview2_candidates();
        assert!(cands.len() >= 2, "expected primary + fallback WebView2 dirs");
        // Must never collide with legacy Python / v3 `WebView2` folder name
        for p in &cands {
            assert_ne!(
                p.file_name().and_then(|s| s.to_str()),
                Some("WebView2"),
                "must not collide with legacy WebView2 folder: {}",
                p.display()
            );
        }
        // Fallback path must include current PID for concurrent instance isolation
        let pid_tag = format!("pid_{}", std::process::id());
        assert!(cands.iter().any(|p| p.to_string_lossy().contains(&pid_tag)));
    }

    #[test]
    fn tauri_context_embeds_ui_v3_and_icons_cleanly() {
        let ctx: tauri::Context<tauri::Wry> = tauri::generate_context!();
        assert_eq!(ctx.config().identifier, "com.flacverifier.desktop");
        for asset_name in [
            "index.html",
            "styles.css",
            "app.js",
            "i18n.js",
            "covers.js",
            "spectrogram.js",
            "tauri-bridge.js",
        ] {
            let bytes = ctx
                .assets()
                .get(&asset_name.into())
                .unwrap_or_else(|| panic!("{asset_name} must be embedded in Tauri context"));
            assert!(!bytes.is_empty(), "{asset_name} asset must not be empty");
        }
        assert_eq!(ctx.config().app.windows.len(), 1);
    }

    #[test]
    fn optional_python_interop_and_scan_manager_e2e() {
        let Ok(root_str) = std::env::var("FLAC_VERIFIER_INTEROP_DIR") else {
            return;
        };
        let root = PathBuf::from(&root_str);
        let album_dir = root.join("Album_Test");
        let py_db_path = root.join("py_data").join("library.db");
        let py_specs_dir = root.join("py_data").join("specs");
        let rs_data_dir = root.join("rs_data");
        let rs_db_path = rs_data_dir.join("library.db");
        let rs_covers_dir = rs_data_dir.join("covers");
        let rs_specs_dir = rs_data_dir.join("specs");

        // 1. Open Python-written `library.db` in Rust and verify 100% path_key / incremental match!
        let py_db = LibraryDb::open(Some(&py_db_path.to_string_lossy())).unwrap();
        assert_eq!(py_db.schema_version(), library_db::SCHEMA_VERSION);
        let py_counts = py_db.get_sidebar_counts();
        assert_eq!(py_counts["albums"], 1, "Rust must read Python album count");
        assert_eq!(py_counts["tracks"], 3, "Rust must read Python track count");

        let discovered = paths::discover_albums(&album_dir.to_string_lossy());
        assert_eq!(discovered.len(), 1);
        let plan = py_db.plan_incremental_scan(
            &discovered[0].folder_path,
            &discovered[0].flac_files,
            ENGINE_VERSION,
            false,
        );
        assert!(
            !plan.album_needs_scan,
            "Rust must match Python v3.0.2 library.db without re-scanning! plan={plan:?}"
        );

        // 2. Verify Rust reads Python-written `.specz` cache hit with zero re-computation!
        let first_flac = &discovered[0].flac_files[0];
        let spec_hit = get_interactive_spectrogram(
            first_flac,
            None,
            Some(&py_specs_dir.to_string_lossy()),
            true,
            None,
            None,
            None,
            None,
        );
        assert_eq!(spec_hit.meta["ok"], true);
        assert_eq!(
            spec_hit.meta["from_cache"], true,
            "Rust must get a direct .specz cache HIT on Python's cached file!"
        );
        let grid = spec_hit.grid_bytes.as_ref().expect("raw grid bytes");
        assert_eq!(grid.len(), 720 * 320);

        // 3. Run full Rust ScanManager Library scan + cover extraction + DB commit + export!
        let rs_db = Arc::new(LibraryDb::open(Some(&rs_db_path.to_string_lossy())).unwrap());
        let events = Arc::new(Mutex::new(Vec::<Value>::new()));
        let ev_clone = Arc::clone(&events);
        let scanner = ScanManager::new(
            Arc::clone(&rs_db),
            ENGINE_VERSION,
            rs_covers_dir.to_string_lossy().into_owned(),
            rs_specs_dir.to_string_lossy().into_owned(),
            Arc::new(move |ev| {
                ev_clone.lock().unwrap_or_else(|e| e.into_inner()).push(ev);
            }),
        );

        let added_root = rs_db
            .add_root(&album_dir.to_string_lossy(), Some("Interop"))
            .unwrap();
        let rid = added_root["id"].as_i64().unwrap();
        let enq = scanner
            .enqueue_root_scan(rid, true, 2, true, false, "album", None)
            .unwrap();
        assert_eq!(enq["queued"], 1);

        for _ in 0..300 {
            if scanner.library_status()["state"] == "idle" {
                break;
            }
            thread::sleep(Duration::from_millis(50));
        }
        assert_eq!(scanner.library_status()["state"], "idle");

        let rs_counts = rs_db.get_sidebar_counts();
        assert_eq!(rs_counts["albums"], 1);
        assert_eq!(rs_counts["tracks"], 3);
        let rs_albums = rs_db.query_albums(None, "all", "", "artist", false);
        assert_eq!(rs_albums[0]["title"], "Interop Album");
        assert_eq!(rs_albums[0]["artist"], "Interop Artist");
        assert_eq!(rs_albums[0]["year"], "2024");
        let cover_h = rs_albums[0]["cover_hash"]
            .as_str()
            .expect("embedded FLAC cover extracted");
        assert_eq!(cover_h.len(), 16);
        assert!(covers::cover_file_path(cover_h, Some(&rs_covers_dir.to_string_lossy())).is_some());

        // Compute Rust `.specz` cache so Python can verify reading it back!
        let rs_spec = get_interactive_spectrogram(
            first_flac,
            None,
            Some(&rs_specs_dir.to_string_lossy()),
            true,
            None,
            None,
            None,
            None,
        );
        assert_eq!(rs_spec.meta["ok"], true);
        assert_eq!(rs_spec.meta["from_cache"], false);

        // Quick Drop run + record_quick_drop
        let qd = scanner
            .start_quick_drop(&album_dir.to_string_lossy(), 2, true, false, "album", None)
            .unwrap();
        assert_eq!(qd["album_count"], 1);
        for _ in 0..300 {
            if scanner.quick_drop_status()["state"] != "running" {
                break;
            }
            thread::sleep(Duration::from_millis(50));
        }
        assert_eq!(scanner.quick_drop_status()["state"], "finished");
        assert_eq!(rs_db.list_recent_quick_drops(5).len(), 1);

        // CSV + JSON export
        let csv_out = rs_data_dir.join("export.csv");
        let json_out = rs_data_dir.join("export.json");
        assert_eq!(
            rs_db
                .export_tracks_csv(&csv_out.to_string_lossy(), &TrackQuery::default())
                .unwrap(),
            3
        );
        assert_eq!(
            rs_db
                .export_tracks_json(&json_out.to_string_lossy(), &TrackQuery::default())
                .unwrap(),
            3
        );

        scanner.shutdown();
    }

    #[test]
    fn open_verdict_issue_url_respects_offline_mode_and_allowlist() {
        let valid = "https://github.com/FraysKosher/flac-verifier/issues/new?template=verdict-report.yml&app_version=4.1.4";
        let res_off = open_verdict_issue_url_impl(valid, true);
        assert_eq!(res_off["ok"], false);
        assert_eq!(res_off["offline_mode"], true);
        assert_eq!(res_off["url"], valid);

        let res_evil = open_verdict_issue_url_impl("https://evil.example/issues/new?x=1", true);
        assert_eq!(res_evil["ok"], false);
        assert!(res_evil.get("offline_mode").is_none());
    }

    #[test]
    fn linux_webkit_dmabuf_default_respects_user_overrides() {
        use std::ffi::OsStr;

        assert_eq!(WEBKIT_DISABLE_DMABUF_ENV, "WEBKIT_DISABLE_DMABUF_RENDERER");
        assert!(should_default_disable_dmabuf_renderer(None));
        assert!(should_default_disable_dmabuf_renderer(Some(OsStr::new(""))));
        assert!(!should_default_disable_dmabuf_renderer(Some(OsStr::new("0"))));
        assert!(!should_default_disable_dmabuf_renderer(Some(OsStr::new("1"))));
        assert!(!should_default_disable_dmabuf_renderer(Some(OsStr::new("custom"))));
    }
}
