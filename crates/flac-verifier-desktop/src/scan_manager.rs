// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 FLAC VERIFIER Contributors
//! In-process background scan orchestrator (Library queue + Quick Drop lane).
//!
//! Executes `flac_verifier_core::batch::run_batch_two_phase_cancellable` directly
//! on worker threads with zero subprocess spawn overhead, preserving 100% of the
//! `ui_v3/` event contract, pause/resume, `Arc<AtomicBool>` cancellation, and
//! atomic per-album SQLite commits.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Instant;

use flac_verifier_core::audio_io::{
    detect_format_reader, is_supported_audio_path, read_audio_header_bundle_from_open_file,
};
use flac_verifier_core::batch::{
    collect_flac_files, run_batch_two_phase_with_options, BatchOptions, MAX_WORKERS,
};
use flac_verifier_core::bits::round_half_even;
use flac_verifier_core::cache::{cache_path, read_cache, write_cache};
use flac_verifier_core::flac_io::{
    hex_lower, normalize_path_fs, retry_io, FlacHeaderMetadataBundle,
};
use flac_verifier_core::report_pdf::{
    generate_pdf_report_cancellable_with_options, PathPrivacyOptions, PdfReportOutcome,
};
use flac_verifier_core::spectral::SpectralMode;
use flac_verifier_core::spectrogram::{
    compute_spectrogram_grid_file, SpectrogramGrid, DEFAULT_GRID_HEIGHT, DEFAULT_GRID_WIDTH,
};
use flac_verifier_core::verdict::apply_album_coherence;
use flac_verifier_core::{analyze_file_full_with_options, FileAnalysisOptions};
use serde_json::{json, Value};
use std::fs::{self, File};
use std::io::BufReader;
use std::sync::atomic::AtomicUsize;
use std::sync::mpsc;

use crate::covers;
use crate::library_db::LibraryDb;
use crate::paths::{
    basename_of, discover_albums, discover_albums_quick_drop, normalize_path, parent_dir_of,
    path_key,
};
use crate::spectrogram_bridge::{
    get_interactive_spectrogram, persist_spectrogram_grid_to_cache, try_get_cached_grid,
};

pub type EventSink = Arc<dyn Fn(Value) + Send + Sync>;

#[derive(Debug, Clone)]
pub struct LibraryAlbumTask {
    pub folder_path: String,
    pub flac_files: Vec<String>,
    pub root_id: Option<i64>,
    pub workers: usize,
    pub no_cache: bool,
    pub pdf: bool,
    pub pdf_dest_mode: String,
    pub custom_pdf_dir: Option<String>,
}

#[derive(Debug, Clone)]
struct QuickDropJob {
    target_path: String,
    album_targets: Vec<String>,
    workers: usize,
    no_cache: bool,
    pdf: bool,
    pdf_dest_mode: String,
    custom_pdf_dir: Option<String>,
}

struct LibraryState {
    queue: VecDeque<LibraryAlbumTask>,
    running: bool,
    state: String, // idle | scanning | pausing | paused
    paused: bool,
    total_albums: usize,
    done_albums: usize,
    skipped_albums: usize,
    total_tracks: usize,
    done_tracks: usize,
    current_album: String,
    current_album_path: String,
    current_track_file: String,
    current_track_idx: usize,
    current_track_total: usize,
    active_workers: usize,
    touched_roots: HashSet<i64>,
    worker_handle: Option<JoinHandle<()>>,
    active_pool: Option<Arc<(Mutex<WorkPool>, Condvar)>>,
}

impl Default for LibraryState {
    fn default() -> Self {
        Self {
            queue: VecDeque::new(),
            running: false,
            state: "idle".to_string(),
            paused: false,
            total_albums: 0,
            done_albums: 0,
            skipped_albums: 0,
            total_tracks: 0,
            done_tracks: 0,
            current_album: String::new(),
            current_album_path: String::new(),
            current_track_file: String::new(),
            current_track_idx: 0,
            current_track_total: 0,
            active_workers: 0,
            touched_roots: HashSet::new(),
            worker_handle: None,
            active_pool: None,
        }
    }
}

struct QuickDropState {
    running: bool,
    state: String, // idle | running | finished | cancelled | error
    last_targets: Vec<(String, String)>, // (target_path, album_folder)
    last_results: HashMap<String, Vec<Value>>,
    last_pdfs: Vec<String>,
    worker_handle: Option<JoinHandle<()>>,
}

impl Default for QuickDropState {
    fn default() -> Self {
        Self {
            running: false,
            state: "idle".to_string(),
            last_targets: Vec::new(),
            last_results: HashMap::new(),
            last_pdfs: Vec::new(),
            worker_handle: None,
        }
    }
}

pub struct ScanManager {
    db: Arc<LibraryDb>,
    engine_version: String,
    covers_dir: String,
    specs_dir: String,
    on_event: EventSink,
    lib_state: Arc<(Mutex<LibraryState>, Condvar)>,
    lib_cancel: Arc<AtomicBool>,
    drop_state: Arc<Mutex<QuickDropState>>,
    drop_cancel: Arc<AtomicBool>,
    last_progress_push: Arc<Mutex<Option<Instant>>>,
    generated_pdfs: Arc<Mutex<HashSet<String>>>,
    album_pdfs: Arc<Mutex<HashMap<i64, String>>>,
    stale_album_pdfs: Arc<Mutex<HashSet<i64>>>,
    pdf_privacy: Arc<Mutex<PathPrivacyOptions>>,
}

impl ScanManager {
    pub fn new(
        db: Arc<LibraryDb>,
        engine_version: impl Into<String>,
        covers_dir: impl Into<String>,
        specs_dir: impl Into<String>,
        on_event: EventSink,
    ) -> Self {
        Self {
            db,
            engine_version: engine_version.into(),
            covers_dir: covers_dir.into(),
            specs_dir: specs_dir.into(),
            on_event,
            lib_state: Arc::new((Mutex::new(LibraryState::default()), Condvar::new())),
            lib_cancel: Arc::new(AtomicBool::new(false)),
            drop_state: Arc::new(Mutex::new(QuickDropState::default())),
            drop_cancel: Arc::new(AtomicBool::new(false)),
            last_progress_push: Arc::new(Mutex::new(None)),
            generated_pdfs: Arc::new(Mutex::new(HashSet::new())),
            album_pdfs: Arc::new(Mutex::new(HashMap::new())),
            stale_album_pdfs: Arc::new(Mutex::new(HashSet::new())),
            pdf_privacy: Arc::new(Mutex::new(PathPrivacyOptions::default())),
        }
    }

    pub fn set_pdf_privacy(&self, privacy: PathPrivacyOptions) {
        *self.pdf_privacy.lock().unwrap_or_else(|e| e.into_inner()) = privacy;
    }

    pub fn pdf_privacy(&self) -> PathPrivacyOptions {
        *self.pdf_privacy.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn is_known_generated_pdf(&self, pdf_path: &str) -> bool {
        let key = path_key(pdf_path);
        !key.is_empty()
            && self
                .generated_pdfs
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .contains(&key)
    }

    /// Returns `true` when `path` matches or resides beneath a target or PDF
    /// produced by the active/most-recent Quick Drop session.
    pub fn is_known_quick_drop_path(&self, path: &str) -> bool {
        let key = path_key(path);
        if key.is_empty() {
            return false;
        }
        let st = self.drop_state.lock().unwrap_or_else(|e| e.into_inner());
        for pdf in &st.last_pdfs {
            if path_key(pdf) == key {
                return true;
            }
        }
        for (target, folder) in &st.last_targets {
            let tkey = path_key(target);
            let fkey = path_key(folder);
            if crate::library_db::path_key_is_under(&key, &tkey)
                || crate::library_db::path_key_is_under(&key, &fkey)
            {
                return true;
            }
        }
        false
    }

    /// Validates whether `norm_path` may be revealed in the OS file manager.
    ///
    /// UNC paths (`\\server\share\...`) are rejected before any filesystem call
    /// unless they belong to a registered library root, indexed album/track,
    /// Quick Drop target, or generated PDF report — preventing outbound SMB
    /// NTLM credential disclosure via untrusted IPC paths.
    pub fn is_authorized_reveal_path(&self, norm_path: &str) -> bool {
        if norm_path.is_empty() || norm_path.bytes().any(|b| b == 0) {
            return false;
        }
        if norm_path.starts_with(r"\\") {
            return self.is_known_generated_pdf(norm_path)
                || self.is_known_quick_drop_path(norm_path)
                || self.db.is_path_indexed_or_under_root(norm_path);
        }
        true
    }

    /// Validates whether `norm_pdf` may be opened in the OS default PDF viewer.
    ///
    /// Restricts both local and UNC PDFs to session-generated reports, indexed
    /// library roots/albums, Quick Drop targets, or the configured custom PDF
    /// output folder so untrusted IPC cannot launch arbitrary PDF files on disk.
    pub fn is_authorized_external_pdf(
        &self,
        norm_pdf: &str,
        custom_pdf_dir: Option<&str>,
    ) -> bool {
        if norm_pdf.is_empty() || norm_pdf.bytes().any(|b| b == 0) {
            return false;
        }
        let is_pdf = Path::new(norm_pdf)
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("pdf"));
        if !is_pdf {
            return false;
        }
        if self.is_known_generated_pdf(norm_pdf)
            || self.is_known_quick_drop_path(norm_pdf)
            || self.db.is_path_indexed_or_under_root(norm_pdf)
        {
            return true;
        }
        if let Some(dir) = custom_pdf_dir.map(normalize_path).filter(|s| !s.is_empty()) {
            let pdf_key = path_key(norm_pdf);
            let dir_key = path_key(&dir);
            if crate::library_db::path_key_is_under(&pdf_key, &dir_key) {
                return true;
            }
        }
        false
    }

    fn record_generated_pdf(&self, pdf_path: &str) {
        record_pdf_key(&self.generated_pdfs, pdf_path);
    }

    fn record_album_pdf(&self, album_id: i64, pdf_path: &str) {
        let norm = normalize_path(pdf_path);
        if norm.is_empty() {
            return;
        }
        self.album_pdfs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(album_id, norm);
        self.stale_album_pdfs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&album_id);
    }

    /// Marks any previously generated PDF for `album_id` as stale (e.g. after
    /// queueing a re-verification) so the UI switches back to "Generate PDF Report"
    /// until a fresh report is created.
    pub fn invalidate_album_pdf(&self, album_id: i64) {
        self.album_pdfs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&album_id);
        self.stale_album_pdfs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(album_id);
    }

    /// Resolves an existing PDF report for `album_id` if one is still present on disk.
    ///
    /// Checks session-recorded paths first (including reports saved to a custom folder),
    /// then `<album_folder>/<Album> - FLAC Verifier.pdf`, and finally legacy
    /// `<album_folder>/flac_verifier_report.pdf`. Returns `None` when invalidated by a
    /// re-verification or when the file was removed externally.
    pub fn resolve_album_pdf(&self, album_id: i64, album_folder: &str) -> Option<String> {
        if self
            .stale_album_pdfs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains(&album_id)
        {
            return None;
        }
        let recorded = self
            .album_pdfs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&album_id)
            .cloned();
        if let Some(p) = recorded {
            if flac_verifier_core::flac_io::normalize_path_fs(Path::new(&p)).is_file() {
                return Some(p);
            }
            self.album_pdfs
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&album_id);
        }
        let norm_folder = normalize_path(album_folder);
        if norm_folder.is_empty() {
            return None;
        }
        let named_pdf = flac_verifier_core::report_pdf::report_path(Path::new(&norm_folder), None);
        if flac_verifier_core::flac_io::normalize_path_fs(&named_pdf).is_file() {
            let norm_pdf = normalize_path(&named_pdf.to_string_lossy());
            if !norm_pdf.is_empty() {
                return Some(norm_pdf);
            }
        }
        let legacy_pdf = Path::new(&norm_folder).join(flac_verifier_core::report_pdf::REPORT_NAME);
        if flac_verifier_core::flac_io::normalize_path_fs(&legacy_pdf).is_file() {
            let norm_pdf = normalize_path(&legacy_pdf.to_string_lossy());
            if !norm_pdf.is_empty() {
                return Some(norm_pdf);
            }
        }
        None
    }

    /// Clears in-memory PDF tracking for `album_id` (e.g. after removing the album).
    pub fn clear_album_pdf_state(&self, album_id: i64) {
        self.album_pdfs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&album_id);
        self.stale_album_pdfs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&album_id);
    }

    /// Deletes authorized generated PDF report(s) belonging to `album_id` from disk.
    ///
    /// Only removes regular `.pdf` files (never symlinks) that pass
    /// `is_authorized_external_pdf`, covering both session-recorded custom paths
    /// and in-folder reports (`<Album> - FLAC Verifier.pdf` / `flac_verifier_report.pdf`).
    pub fn delete_album_pdf(
        &self,
        album_id: i64,
        album_folder: &str,
        custom_pdf_dir: Option<&str>,
    ) -> usize {
        let mut candidates: Vec<String> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        let mut push_cand = |p: String| {
            let norm = normalize_path(&p);
            let k = path_key(&norm);
            if !norm.is_empty() && seen.insert(k) {
                candidates.push(norm);
            }
        };

        if let Some(p) = self
            .album_pdfs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&album_id)
            .cloned()
        {
            push_cand(p);
        }
        let norm_folder = normalize_path(album_folder);
        if !norm_folder.is_empty() {
            let named = flac_verifier_core::report_pdf::report_path(Path::new(&norm_folder), None);
            push_cand(named.to_string_lossy().into_owned());
            let legacy = Path::new(&norm_folder).join(flac_verifier_core::report_pdf::REPORT_NAME);
            push_cand(legacy.to_string_lossy().into_owned());
        }

        let mut deleted = 0usize;
        for cand in candidates {
            if !self.is_authorized_external_pdf(&cand, custom_pdf_dir) {
                continue;
            }
            let fs_path = flac_verifier_core::flac_io::normalize_path_fs(Path::new(&cand));
            let Ok(meta) = std::fs::symlink_metadata(&fs_path) else {
                continue;
            };
            if !meta.is_file() || meta.file_type().is_symlink() {
                continue;
            }
            if std::fs::remove_file(&fs_path).is_ok() {
                deleted += 1;
                let k = path_key(&cand);
                self.generated_pdfs
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(&k);
            }
        }
        self.clear_album_pdf_state(album_id);
        deleted
    }

    fn emit(&self, payload: Value) {
        emit_throttled(&self.on_event, &self.last_progress_push, payload);
    }

    pub fn library_status(&self) -> Value {
        let (lock, _) = &*self.lib_state;
        let st = lock.lock().unwrap_or_else(|e| e.into_inner());
        snapshot_library_status(&st)
    }

    pub fn quick_drop_status(&self) -> Value {
        let st = self.drop_state.lock().unwrap_or_else(|e| e.into_inner());
        json!({
            "state": st.state,
            "pdf_paths": st.last_pdfs,
            "album_count": st.last_results.len(),
        })
    }

    // ── Lane 1: Library Background Queue ─────────────────────────────────────

    #[allow(clippy::too_many_arguments)]
    pub fn enqueue_root_scan(
        &self,
        root_id: i64,
        force: bool,
        workers: usize,
        no_cache: bool,
        pdf: bool,
        pdf_dest_mode: &str,
        custom_pdf_dir: Option<&str>,
    ) -> Result<Value, String> {
        let roots = self.db.list_roots();
        let root = roots
            .into_iter()
            .find(|r| r.get("id").and_then(|v| v.as_i64()) == Some(root_id))
            .ok_or_else(|| format!("Unknown library root id: {root_id}"))?;
        let root_path = root
            .get("path")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        // Explicitly probe directory readability before discovering or reconciling
        // missing albums so offline SMB/NAS mounts or unplugged drives never mark
        // indexed albums as missing.
        if fs::read_dir(root_path).is_err() {
            self.emit(json!({
                "lane": "library",
                "event": "root_offline",
                "root_id": root_id,
                "path": root_path,
            }));
            return Ok(json!({
                "queued": 0,
                "skipped": 0,
                "discovered": 0,
                "missing_marked": 0,
                "restored": 0,
                "offline": true,
            }));
        }
        let discovered = discover_albums(root_path);
        let discovered_folder_keys: HashSet<String> = discovered
            .iter()
            .map(|item| path_key(&item.folder_path))
            .collect();
        let (missing_marked, restored) = self
            .db
            .reconcile_root_missing_albums(root_id, &discovered_folder_keys)?;
        let effective_force = force || no_cache;
        let clean_mode = if pdf_dest_mode == "custom" {
            "custom".to_string()
        } else {
            "album".to_string()
        };
        let norm_pdf_dir = custom_pdf_dir
            .map(normalize_path)
            .filter(|s| !s.is_empty());
        let mut tasks = Vec::new();
        let mut skipped = 0usize;

        for item in &discovered {
            let plan = self.db.plan_incremental_scan(
                &item.folder_path,
                &item.flac_files,
                &self.engine_version,
                effective_force,
            );
            if !plan.album_needs_scan && !pdf {
                skipped += 1;
                continue;
            }
            tasks.push(LibraryAlbumTask {
                folder_path: item.folder_path.clone(),
                flac_files: item.flac_files.clone(),
                root_id: Some(root_id),
                workers,
                no_cache,
                pdf,
                pdf_dest_mode: clean_mode.clone(),
                custom_pdf_dir: norm_pdf_dir.clone(),
            });
        }

        if tasks.is_empty() {
            let _ = self.db.touch_root_scanned(root_id);
            self.emit(json!({
                "lane": "library",
                "event": "up_to_date",
                "root_id": root_id,
                "discovered": discovered.len(),
                "skipped": skipped,
                "missing_marked": missing_marked,
                "restored": restored,
            }));
            return Ok(json!({
                "queued": 0,
                "skipped": skipped,
                "discovered": discovered.len(),
                "missing_marked": missing_marked,
                "restored": restored,
                "offline": false,
            }));
        }

        let queued = tasks.len();
        self.enqueue_library_tasks(tasks, skipped, Some(root_id));
        Ok(json!({
            "queued": queued,
            "skipped": skipped,
            "discovered": discovered.len(),
            "missing_marked": missing_marked,
            "restored": restored,
            "offline": false,
        }))
    }

    pub fn enqueue_all_roots_scan(
        &self,
        force: bool,
        workers: usize,
        no_cache: bool,
        pdf: bool,
        pdf_dest_mode: &str,
        custom_pdf_dir: Option<&str>,
    ) -> Value {
        let mut total_queued = 0u64;
        let mut total_skipped = 0u64;
        let mut total_discovered = 0u64;
        let mut total_missing_marked = 0u64;
        let mut total_restored = 0u64;
        let mut scanned_root_keys: Vec<String> = Vec::new();
        for root in self.db.list_roots() {
            let enabled = root.get("enabled").and_then(|v| v.as_i64()).unwrap_or(0) != 0;
            let online = root.get("online").and_then(|v| v.as_bool()).unwrap_or(false);
            if !enabled || !online {
                continue;
            }
            if let Some(rp) = root.get("path").and_then(|v| v.as_str()) {
                let rk = path_key(rp);
                if !rk.is_empty() {
                    scanned_root_keys.push(rk);
                }
            }
            if let Some(rid) = root.get("id").and_then(|v| v.as_i64()) {
                if let Ok(info) = self.enqueue_root_scan(
                    rid,
                    force,
                    workers,
                    no_cache,
                    pdf,
                    pdf_dest_mode,
                    custom_pdf_dir,
                ) {
                    total_queued += info.get("queued").and_then(|v| v.as_u64()).unwrap_or(0);
                    total_skipped += info.get("skipped").and_then(|v| v.as_u64()).unwrap_or(0);
                    total_discovered += info.get("discovered").and_then(|v| v.as_u64()).unwrap_or(0);
                    total_missing_marked += info.get("missing_marked").and_then(|v| v.as_u64()).unwrap_or(0);
                    total_restored += info.get("restored").and_then(|v| v.as_u64()).unwrap_or(0);
                }
            }
        }

        // Also incrementally check Quick-Drop-promoted standalone albums (`root_id IS NULL`)
        // so footer Rescan does not skip them when no Library Folders are connected.
        let effective_force = force || no_cache;
        let clean_mode = if pdf_dest_mode == "custom" {
            "custom".to_string()
        } else {
            "album".to_string()
        };
        let norm_pdf_dir = custom_pdf_dir
            .map(normalize_path)
            .filter(|s| !s.is_empty());
        let mut standalone_tasks: Vec<LibraryAlbumTask> = Vec::new();
        let mut standalone_skipped = 0usize;
        let mut seen_standalone: HashSet<String> = HashSet::new();
        let mut standalone_missing_keys: HashSet<String> = HashSet::new();
        let mut standalone_present_keys: HashSet<String> = HashSet::new();

        for folder in self.db.list_standalone_album_folders() {
            let fkey = path_key(&folder);
            if fkey.is_empty() || !seen_standalone.insert(fkey.clone()) {
                continue;
            }
            if scanned_root_keys
                .iter()
                .any(|rk| crate::library_db::path_key_is_under(&fkey, rk))
            {
                continue;
            }
            let fs_folder = normalize_path_fs(Path::new(&folder));
            if !fs_folder.is_dir() {
                if standalone_parent_mount_online(&folder) {
                    standalone_missing_keys.insert(fkey);
                }
                continue;
            }
            // Only collect audio files directly in this standalone folder (non-recursive)
            // so rescanning a single Quick-Drop folder does not walk unrelated sibling subdirs.
            let mut found_here = false;
            for item in discover_albums(&folder) {
                if path_key(&item.folder_path) != fkey {
                    continue;
                }
                found_here = true;
                standalone_present_keys.insert(fkey.clone());
                total_discovered += 1;
                let plan = self.db.plan_incremental_scan(
                    &item.folder_path,
                    &item.flac_files,
                    &self.engine_version,
                    effective_force,
                );
                if !plan.album_needs_scan && !pdf {
                    standalone_skipped += 1;
                    total_skipped += 1;
                    continue;
                }
                standalone_tasks.push(LibraryAlbumTask {
                    folder_path: item.folder_path,
                    flac_files: item.flac_files,
                    root_id: None,
                    workers,
                    no_cache,
                    pdf,
                    pdf_dest_mode: clean_mode.clone(),
                    custom_pdf_dir: norm_pdf_dir.clone(),
                });
            }
            if !found_here {
                standalone_missing_keys.insert(fkey);
            }
        }
        if !standalone_missing_keys.is_empty() || !standalone_present_keys.is_empty() {
            if let Ok((marked, restored)) = self.db.reconcile_standalone_missing_albums(
                &standalone_missing_keys,
                &standalone_present_keys,
            ) {
                total_missing_marked += marked as u64;
                total_restored += restored as u64;
            }
        }
        if !standalone_tasks.is_empty() {
            total_queued += standalone_tasks.len() as u64;
            self.enqueue_library_tasks(standalone_tasks, standalone_skipped, None);
        }

        json!({
            "queued": total_queued,
            "skipped": total_skipped,
            "discovered": total_discovered,
            "missing_marked": total_missing_marked,
            "restored": total_restored,
        })
    }

    pub fn enqueue_albums(
        &self,
        album_folders: &[String],
        root_id: Option<i64>,
        workers: usize,
        no_cache: bool,
    ) -> usize {
        let mut tasks = Vec::new();
        for folder in album_folders {
            for item in discover_albums(folder) {
                tasks.push(LibraryAlbumTask {
                    folder_path: item.folder_path,
                    flac_files: item.flac_files,
                    root_id,
                    workers,
                    no_cache,
                    pdf: false,
                    pdf_dest_mode: "album".to_string(),
                    custom_pdf_dir: None,
                });
            }
        }
        let n = tasks.len();
        if n > 0 {
            self.enqueue_library_tasks(tasks, 0, root_id);
        }
        n
    }

    fn enqueue_library_tasks(
        &self,
        tasks: Vec<LibraryAlbumTask>,
        skipped: usize,
        root_id: Option<i64>,
    ) {
        let (lock, cvar) = &*self.lib_state;
        // Never call `JoinHandle::join()` while holding `lib_state` mutex.
        let mut st = loop {
            let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
            if !guard.running {
                if let Some(prev) = guard.worker_handle.take() {
                    drop(guard);
                    let _ = prev.join();
                    continue;
                }
            }
            break guard;
        };
        if !st.running {
            st.total_albums = 0;
            st.done_albums = 0;
            st.skipped_albums = 0;
            st.total_tracks = 0;
            st.done_tracks = 0;
            st.touched_roots.clear();
            st.paused = false;
            self.lib_cancel.store(false, Ordering::SeqCst);
        }

        let mut existing: HashSet<String> =
            st.queue.iter().map(|t| path_key(&t.folder_path)).collect();
        let mut added = 0usize;
        let mut added_tracks = 0usize;
        for task in tasks {
            let k = path_key(&task.folder_path);
            if existing.insert(k) {
                added += 1;
                added_tracks += task.flac_files.len();
                st.queue.push_back(task);
            }
        }
        st.total_albums += added;
        st.total_tracks += added_tracks;
        st.skipped_albums += skipped;
        if let Some(rid) = root_id {
            st.touched_roots.insert(rid);
        }

        if !st.running && !st.queue.is_empty() {
            self.lib_cancel.store(false, Ordering::SeqCst);
            st.running = true;
            st.state = "scanning".to_string();
            let db = Arc::clone(&self.db);
            let engine_version = self.engine_version.clone();
            let covers_dir = self.covers_dir.clone();
            let specs_dir = self.specs_dir.clone();
            let on_event = Arc::clone(&self.on_event);
            let lib_state = Arc::clone(&self.lib_state);
            let lib_cancel = Arc::clone(&self.lib_cancel);
            let throttle = Arc::clone(&self.last_progress_push);
            let generated_pdfs = Arc::clone(&self.generated_pdfs);
            let pdf_privacy = Arc::clone(&self.pdf_privacy);

            match thread::Builder::new()
                .name("flac-library-scanner".into())
                .spawn(move || {
                    library_worker_loop(
                        db,
                        engine_version,
                        covers_dir,
                        specs_dir,
                        on_event,
                        lib_state,
                        lib_cancel,
                        throttle,
                        generated_pdfs,
                        pdf_privacy,
                    );
                }) {
                Ok(handle) => {
                    st.worker_handle = Some(handle);
                    cvar.notify_all();
                }
                Err(_) => {
                    st.running = false;
                    st.state = "idle".to_string();
                }
            }
        }
    }

    pub fn pause_library(&self) {
        let (lock, _) = &*self.lib_state;
        let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
        if st.state == "scanning" {
            st.paused = true;
            let pool_opt = st.active_pool.clone();
            let already_idle_pool = if let Some(ref pool_pair) = pool_opt {
                let (plock, pcvar) = &**pool_pair;
                let mut p = plock.lock().unwrap_or_else(|e| e.into_inner());
                p.paused = true;
                let zero_active = p.active_workers == 0;
                pcvar.notify_all();
                zero_active
            } else {
                !st.running
            };
            st.state = if st.running && !already_idle_pool {
                "pausing"
            } else {
                "paused"
            }
            .to_string();
            let ev_name = st.state.clone();
            let mut snap = snapshot_library_status(&st);
            if let Some(obj) = snap.as_object_mut() {
                obj.insert("lane".into(), json!("library"));
                obj.insert("event".into(), json!(ev_name));
            }
            drop(st);
            self.emit(snap);
        }
    }

    pub fn resume_library(&self) {
        let (lock, cvar) = &*self.lib_state;
        let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
        if matches!(st.state.as_str(), "pausing" | "paused") {
            st.paused = false;
            st.state = "scanning".to_string();
            let pool_opt = st.active_pool.clone();
            let mut snap = snapshot_library_status(&st);
            if let Some(obj) = snap.as_object_mut() {
                obj.insert("lane".into(), json!("library"));
                obj.insert("event".into(), json!("resumed"));
            }
            if let Some(pool_pair) = pool_opt {
                let (plock, pcvar) = &*pool_pair;
                let mut p = plock.lock().unwrap_or_else(|e| e.into_inner());
                p.paused = false;
                pcvar.notify_all();
            }
            cvar.notify_all();
            drop(st);
            self.emit(snap);
        }
    }

    pub fn cancel_library(&self) {
        self.lib_cancel.store(true, Ordering::SeqCst);
        let (lock, cvar) = &*self.lib_state;
        let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
        st.paused = false;
        st.queue.clear();
        let pool_opt = st.active_pool.clone();
        if let Some(pool_pair) = pool_opt {
            let (plock, pcvar) = &*pool_pair;
            let mut p = plock.lock().unwrap_or_else(|e| e.into_inner());
            p.paused = false;
            p.closed = true;
            pcvar.notify_all();
        }
        cvar.notify_all();
    }

    // ── Lane 2: Quick Drop ───────────────────────────────────────────────────

    pub fn start_quick_drop(
        &self,
        target_path: &str,
        workers: usize,
        no_cache: bool,
        pdf: bool,
        pdf_dest_mode: &str,
        custom_pdf_dir: Option<&str>,
    ) -> Result<Value, String> {
        let norm_target = normalize_path(target_path);
        if norm_target.is_empty() || !Path::new(&norm_target).exists() {
            return Err("Selected path does not exist".to_string());
        }
        let album_targets: Vec<String> = if Path::new(&norm_target).is_file() {
            if !is_supported_audio_path(Path::new(&norm_target)) {
                return Err(
                    "Selected file is not a supported lossless audio file (.flac, .wav, .aif, .aiff, .m4a, .wv)"
                        .to_string(),
                );
            }
            vec![norm_target.clone()]
        } else {
            let discovered = discover_albums_quick_drop(&norm_target);
            let dirs: Vec<String> = discovered.into_iter().map(|d| d.folder_path).collect();
            if dirs.is_empty() {
                return Err(
                    "No supported audio files found in selected folder (.flac, .wav, .aif, .aiff, .m4a, .wv)"
                        .to_string(),
                );
            }
            dirs
        };

        let clean_mode = if pdf_dest_mode == "custom" {
            "custom".to_string()
        } else {
            "album".to_string()
        };
        let norm_pdf_dir = custom_pdf_dir
            .map(normalize_path)
            .filter(|s| !s.is_empty());

        // Never call `JoinHandle::join()` while holding `drop_state` mutex.
        let mut st = loop {
            let mut guard = self.drop_state.lock().unwrap_or_else(|e| e.into_inner());
            if guard.running {
                return Err("A Quick Drop scan is already running".to_string());
            }
            if let Some(prev) = guard.worker_handle.take() {
                drop(guard);
                let _ = prev.join();
                continue;
            }
            break guard;
        };
        self.drop_cancel.store(false, Ordering::SeqCst);
        st.running = true;
        st.state = "running".to_string();
        st.last_targets = album_targets
            .iter()
            .map(|t| {
                let folder = if Path::new(t).is_file() {
                    parent_dir_of(t)
                } else {
                    t.clone()
                };
                (t.clone(), folder)
            })
            .collect();
        st.last_results.clear();
        st.last_pdfs.clear();

        let album_count = album_targets.len();
        let job = QuickDropJob {
            target_path: norm_target.clone(),
            album_targets,
            workers,
            no_cache,
            pdf,
            pdf_dest_mode: clean_mode.clone(),
            custom_pdf_dir: norm_pdf_dir,
        };

        let db = Arc::clone(&self.db);
        let engine_version = self.engine_version.clone();
        let specs_dir = self.specs_dir.clone();
        let on_event = Arc::clone(&self.on_event);
        let drop_state = Arc::clone(&self.drop_state);
        let drop_cancel = Arc::clone(&self.drop_cancel);
        let throttle = Arc::clone(&self.last_progress_push);
        let generated_pdfs = Arc::clone(&self.generated_pdfs);
        let pdf_privacy = Arc::clone(&self.pdf_privacy);

        match thread::Builder::new()
            .name("flac-quick-drop".into())
            .spawn(move || {
                quick_drop_worker_loop(
                    job,
                    db,
                    engine_version,
                    specs_dir,
                    on_event,
                    drop_state,
                    drop_cancel,
                    throttle,
                    generated_pdfs,
                    pdf_privacy,
                );
            }) {
            Ok(handle) => {
                st.worker_handle = Some(handle);
            }
            Err(err) => {
                st.running = false;
                st.state = "error".to_string();
                return Err(format!("Could not start Quick Drop worker thread ({err})"));
            }
        }

        Ok(json!({
            "target_path": norm_target,
            "album_count": album_count,
            "pdf": pdf,
            "pdf_dest_mode": clean_mode,
        }))
    }

    pub fn cancel_quick_drop(&self) {
        self.drop_cancel.store(true, Ordering::SeqCst);
    }

    pub fn promote_last_quick_drop_to_library(&self) -> Vec<Value> {
        let snapshot: HashMap<String, Vec<Value>> = {
            let st = self.drop_state.lock().unwrap_or_else(|e| e.into_inner());
            st.last_results.clone()
        };
        let mut saved = Vec::new();
        for (folder_path, results) in snapshot {
            if results.is_empty() {
                continue;
            }
            if let Ok(albs) = self.db.upsert_folder_results(
                &folder_path,
                &results,
                &self.engine_version,
                None,
                false,
                true,
                |group_paths, allow_sidecar| {
                    covers::extract_album_cover_with_options(
                        &folder_path,
                        if group_paths.is_empty() {
                            None
                        } else {
                            Some(group_paths)
                        },
                        Some(&self.covers_dir),
                        allow_sidecar,
                    )
                },
            ) {
                saved.extend(albs);
            }
        }
        saved
    }

    /// Generates a pure-Rust PDF 1.4 report for an indexed library album using
    /// its stored SQLite `raw_result` records and cached `.specz` grids (no full re-scan).
    pub fn generate_album_pdf(
        &self,
        album_id: i64,
        album_folder: &str,
        output_dir: Option<&str>,
    ) -> Value {
        let norm_folder = normalize_path(album_folder);
        let clean_out = output_dir.map(normalize_path).filter(|s| !s.is_empty());
        let rows = self.db.get_album_raw_results(album_id);
        if rows.is_empty() {
            return json!({
                "ok": false,
                "error": "No analyzed track results found for this album"
            });
        }

        let mut meta_by_path: HashMap<String, TrackSpecHint> = HashMap::new();
        let mut results: Vec<Value> = Vec::with_capacity(rows.len());
        for (tid, fpath, spec_p, fsize, fmtime, val) in rows {
            meta_by_path.insert(path_key(&fpath), (tid, spec_p, fsize, fmtime));
            results.push(val);
        }

        let privacy = self.pdf_privacy();
        let outcome = render_pdf_with_spec_cache(
            Path::new(&norm_folder),
            &results,
            clean_out.as_deref().map(Path::new),
            &self.specs_dir,
            Some((&self.db, &meta_by_path)),
            None,
            None,
            privacy,
        );
        if outcome.ok {
            if let Some(ref p) = outcome.ruta {
                self.record_generated_pdf(p);
                self.record_album_pdf(album_id, p);
            }
            json!({
                "ok": true,
                "pdf_path": outcome.ruta,
                "paginas": outcome.paginas,
                "warnings": [],
            })
        } else {
            json!({
                "ok": false,
                "error": outcome.error.unwrap_or_else(|| "PDF report was not generated".to_string()),
            })
        }
    }

    /// Generates pure-Rust PDF 1.4 report(s) for the finished Quick Drop without re-scanning.
    pub fn generate_quick_drop_pdf(
        &self,
        pdf_dest_mode: &str,
        custom_pdf_dir: Option<&str>,
    ) -> Value {
        let (snapshot, targets) = {
            let st = self.drop_state.lock().unwrap_or_else(|e| e.into_inner());
            (st.last_results.clone(), st.last_targets.clone())
        };
        if snapshot.is_empty() {
            return json!({
                "ok": false,
                "error": "No Quick Drop results available to export"
            });
        }
        let clean_out = if pdf_dest_mode == "custom" {
            let dir = custom_pdf_dir.map(normalize_path).unwrap_or_default();
            if dir.is_empty() {
                return json!({
                    "ok": false,
                    "error": "Select a custom destination folder for the PDF report"
                });
            }
            Some(dir)
        } else {
            None
        };

        let mut ordered_pairs: Vec<(String, Vec<Value>)> = Vec::new();
        let mut used_folders: HashSet<String> = HashSet::new();
        for (target_path, album_folder) in targets {
            if let Some(res_list) = snapshot.get(&album_folder) {
                if !res_list.is_empty() && used_folders.insert(album_folder.clone()) {
                    ordered_pairs.push((target_path, res_list.clone()));
                }
            }
        }
        for (album_folder, res_list) in snapshot {
            if !res_list.is_empty() && used_folders.insert(album_folder.clone()) {
                ordered_pairs.push((album_folder, res_list));
            }
        }

        let privacy = self.pdf_privacy();
        let mut pdf_paths = Vec::new();
        let mut errors = Vec::new();
        for (target_path, results) in ordered_pairs {
            let outcome = render_pdf_with_spec_cache(
                Path::new(&target_path),
                &results,
                clean_out.as_deref().map(Path::new),
                &self.specs_dir,
                None,
                None,
                None,
                privacy,
            );
            if outcome.ok {
                if let Some(p) = outcome.ruta {
                    self.record_generated_pdf(&p);
                    pdf_paths.push(p);
                }
            } else if let Some(err) = outcome.error {
                errors.push(err);
            }
        }

        if !pdf_paths.is_empty() {
            {
                let mut st = self.drop_state.lock().unwrap_or_else(|e| e.into_inner());
                st.last_pdfs = pdf_paths.clone();
            }
            json!({
                "ok": true,
                "pdf_path": pdf_paths[0],
                "pdf_paths": pdf_paths,
                "warnings": errors,
            })
        } else {
            json!({
                "ok": false,
                "error": errors.first().cloned().unwrap_or_else(|| "PDF report was not generated".to_string()),
            })
        }
    }

    pub fn shutdown(&self) {
        self.cancel_library();
        self.cancel_quick_drop();
        let lib_handle = {
            let (lock, _) = &*self.lib_state;
            let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
            st.worker_handle.take()
        };
        let drop_handle = {
            let mut st = self.drop_state.lock().unwrap_or_else(|e| e.into_inner());
            st.worker_handle.take()
        };
        // Wait up to 2 s in a bounded reaper so closing the window never freezes UI
        // if an SMB/Hi-Res track is still mid-read.
        let (tx, rx) = std::sync::mpsc::channel();
        let _ = thread::Builder::new()
            .name("flac-shutdown-reaper".into())
            .spawn(move || {
                if let Some(h) = lib_handle {
                    let _ = h.join();
                }
                if let Some(h) = drop_handle {
                    let _ = h.join();
                }
                let _ = tx.send(());
            });
        let _ = rx.recv_timeout(std::time::Duration::from_secs(2));
    }
}

// ─── Worker loops & helpers ──────────────────────────────────────────────────

fn emit_throttled(
    sink: &EventSink,
    last_progress: &Mutex<Option<Instant>>,
    payload: Value,
) {
    if payload.get("event").and_then(|v| v.as_str()) == Some("track_progress") {
        let done = payload
            .get("tracks_done")
            .and_then(|v| v.as_u64())
            .unwrap_or(0);
        let total = payload
            .get("tracks_total")
            .and_then(|v| v.as_u64())
            .unwrap_or(0);
        let idx = payload
            .get("current_track_index")
            .and_then(|v| v.as_u64())
            .unwrap_or(0);
        let tot = payload
            .get("current_track_total")
            .and_then(|v| v.as_u64())
            .unwrap_or(0);
        let is_boundary = done <= 1
            || (total > 0 && done >= total)
            || (tot > 0 && idx >= tot);
        if !is_boundary {
            if let Ok(mut guard) = last_progress.lock() {
                let now = Instant::now();
                if let Some(prev) = *guard {
                    if now.duration_since(prev).as_millis() < 50 {
                        return;
                    }
                }
                *guard = Some(now);
            }
        }
    }
    sink(payload);
}

fn snapshot_library_status(st: &LibraryState) -> Value {
    let up_next: Vec<Value> = st
        .queue
        .iter()
        .take(25)
        .map(|t| {
            json!({
                "title": basename_of(&t.folder_path),
                "folder_path": t.folder_path,
                "track_count": t.flac_files.len(),
            })
        })
        .collect();
    let tracks_total = st.total_tracks;
    let tracks_done = if tracks_total > 0 {
        st.done_tracks.min(tracks_total)
    } else {
        st.done_tracks
    };
    let progress_pct = if tracks_total > 0 {
        round_half_even(
            ((tracks_done as f64 / tracks_total as f64) * 100.0).clamp(0.0, 100.0),
            1,
        )
    } else if st.total_albums > 0 {
        let frac = (st.done_albums as f64
            + if st.current_track_total > 0 {
                st.current_track_idx as f64 / st.current_track_total as f64
            } else {
                0.0
            })
            / st.total_albums as f64;
        round_half_even((frac * 100.0).clamp(0.0, 100.0), 1)
    } else {
        0.0
    };

    json!({
        "state": st.state,
        "paused": st.paused,
        "queued_albums": st.queue.len(),
        "total_albums": st.total_albums,
        "done_albums": st.done_albums,
        "skipped_albums": st.skipped_albums,
        "tracks_done": tracks_done,
        "tracks_total": tracks_total,
        "progress_pct": progress_pct,
        "current_album": st.current_album,
        "current_album_path": st.current_album_path,
        "current_track_file": st.current_track_file,
        "current_track_index": st.current_track_idx,
        "current_track_total": st.current_track_total,
        "active_workers": st.active_workers,
        "up_next": up_next,
    })
}

fn with_lane_event(mut status: Value, lane: &str, event: &str) -> Value {
    if let Some(obj) = status.as_object_mut() {
        obj.insert("lane".into(), json!(lane));
        obj.insert("event".into(), json!(event));
    }
    status
}

fn record_pdf_key(set: &Mutex<HashSet<String>>, pdf_path: &str) {
    let key = path_key(pdf_path);
    if key.is_empty() {
        return;
    }
    let mut guard = set.lock().unwrap_or_else(|e| e.into_inner());
    if guard.len() >= 1024 {
        guard.clear();
    }
    guard.insert(key);
}

type TrackSpecHint = (i64, Option<String>, Option<i64>, Option<f64>);

fn grid_from_spec_result(spec: &crate::spectrogram_bridge::SpectrogramResult) -> Option<SpectrogramGrid> {
    if !spec.meta.get("ok").and_then(|v| v.as_bool()).unwrap_or(false) {
        return None;
    }
    let grid_bytes = spec.grid_bytes.clone()?;
    let width = spec.meta.get("width").and_then(|v| v.as_u64()).unwrap_or(720) as usize;
    let height = spec.meta.get("height").and_then(|v| v.as_u64()).unwrap_or(320) as usize;
    let sr = spec.meta.get("sample_rate").and_then(|v| v.as_u64()).unwrap_or(44100) as u32;
    let nyq = spec
        .meta
        .get("nyquist_hz")
        .and_then(|v| v.as_f64())
        .unwrap_or((sr as f64) * 0.5);
    let dur = spec.meta.get("duration_s").and_then(|v| v.as_f64()).unwrap_or(0.0);
    let min_db = spec.meta.get("min_db").and_then(|v| v.as_f64()).unwrap_or(-130.0) as f32;
    let max_db = spec.meta.get("max_db").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;
    Some(SpectrogramGrid {
        width,
        height,
        sample_rate: sr,
        nyquist_hz: nyq,
        duration_s: dur,
        min_db,
        max_db,
        grid_bytes,
    })
}

#[allow(clippy::too_many_arguments)]
fn render_pdf_with_spec_cache(
    analyzed_path: &Path,
    results: &[Value],
    output_dir: Option<&Path>,
    specs_dir: &str,
    db_hint: Option<(&LibraryDb, &HashMap<String, TrackSpecHint>)>,
    in_memory_grids: Option<&HashMap<String, SpectrogramGrid>>,
    cancel: Option<&AtomicBool>,
    privacy: PathPrivacyOptions,
) -> PdfReportOutcome {
    let is_cancelled = || cancel.is_some_and(|c| c.load(Ordering::Acquire));
    if is_cancelled() {
        return PdfReportOutcome {
            ok: false,
            ruta: None,
            paginas: 0,
            error: Some("PDF report generation cancelled".to_string()),
        };
    }

    // Stage 1: resolve in-memory grids and `.specz` cache hits first; parallelize any
    // cache-miss `.specz` decodes across bounded workers and batch DB metadata updates.
    struct SpecMiss {
        idx: usize,
        ruta: String,
        tid: Option<i64>,
        spec_p: Option<String>,
        fsize: Option<i64>,
        fmtime: Option<f64>,
    }

    let mut resolved_grids: HashMap<String, SpectrogramGrid> = HashMap::new();
    let mut db_updates: Vec<(i64, String)> = Vec::new();
    let mut misses: Vec<SpecMiss> = Vec::new();

    for (idx, res) in results.iter().enumerate() {
        if is_cancelled() {
            return PdfReportOutcome {
                ok: false,
                ruta: None,
                paginas: 0,
                error: Some("PDF report generation cancelled".to_string()),
            };
        }
        let has_err = res
            .get("error")
            .and_then(|v| v.as_str())
            .is_some_and(|s| !s.is_empty());
        if has_err {
            continue;
        }
        let Some(ruta) = res.get("ruta").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) else {
            continue;
        };
        let key = path_key(ruta);
        if resolved_grids.contains_key(&key) {
            continue;
        }
        if let Some(grid) = in_memory_grids.and_then(|m| m.get(&key)) {
            resolved_grids.insert(key, grid.clone());
            continue;
        }
        let hint = db_hint.and_then(|(_, map)| map.get(&key));
        let (tid, spec_p, fsize, fmtime) = match hint {
            Some((id, sp, fs, mt)) => (Some(*id), sp.clone(), *fs, *mt),
            None => (None, None, None, None),
        };
        if let Some(hit) =
            try_get_cached_grid(ruta, Some(specs_dir), spec_p.as_deref(), fsize, fmtime)
        {
            if let (Some(_), Some(id), Some(cp)) = (db_hint, tid, hit.cache_path.as_deref()) {
                if spec_p.as_deref() != Some(cp) {
                    db_updates.push((id, cp.to_string()));
                }
            }
            resolved_grids.insert(
                key,
                SpectrogramGrid {
                    width: hit.width,
                    height: hit.height,
                    sample_rate: hit.sample_rate,
                    nyquist_hz: hit.nyquist_hz,
                    duration_s: hit.duration_s,
                    min_db: hit.min_db,
                    max_db: hit.max_db,
                    grid_bytes: hit.grid_bytes,
                },
            );
        } else {
            misses.push(SpecMiss {
                idx,
                ruta: ruta.to_string(),
                tid,
                spec_p,
                fsize,
                fmtime,
            });
        }
    }

    if !misses.is_empty() && !is_cancelled() {
        let miss_workers = thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4)
            .min(8)
            .min(misses.len());
        if miss_workers <= 1 {
            for m in misses {
                if is_cancelled() {
                    break;
                }
                let spec = get_interactive_spectrogram(
                    &m.ruta,
                    results.get(m.idx),
                    Some(specs_dir),
                    true,
                    cancel,
                    m.spec_p.as_deref(),
                    m.fsize,
                    m.fmtime,
                );
                if let (Some(_), Some(id), Some(cp)) = (
                    db_hint,
                    m.tid,
                    spec.meta.get("cache_path").and_then(|v| v.as_str()),
                ) {
                    if spec
                        .meta
                        .get("ok")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false)
                        && m.spec_p.as_deref() != Some(cp)
                    {
                        db_updates.push((id, cp.to_string()));
                    }
                }
                if let Some(grid) = grid_from_spec_result(&spec) {
                    resolved_grids.insert(path_key(&m.ruta), grid);
                }
            }
        } else {
            let next_miss = AtomicUsize::new(0);
            let (tx, rx) = mpsc::channel();
            thread::scope(|scope| {
                for _ in 0..miss_workers {
                    let tx_w = tx.clone();
                    let next_ref = &next_miss;
                    let misses_ref = &misses;
                    scope.spawn(move || loop {
                        if cancel.is_some_and(|c| c.load(Ordering::Acquire)) {
                            break;
                        }
                        let pos = next_ref.fetch_add(1, Ordering::Relaxed);
                        if pos >= misses_ref.len() {
                            break;
                        }
                        let m = &misses_ref[pos];
                        let spec = get_interactive_spectrogram(
                            &m.ruta,
                            results.get(m.idx),
                            Some(specs_dir),
                            true,
                            cancel,
                            m.spec_p.as_deref(),
                            m.fsize,
                            m.fmtime,
                        );
                        let ok = spec
                            .meta
                            .get("ok")
                            .and_then(|v| v.as_bool())
                            .unwrap_or(false);
                        let new_cp = if ok {
                            spec.meta
                                .get("cache_path")
                                .and_then(|v| v.as_str())
                                .filter(|cp| m.spec_p.as_deref() != Some(*cp))
                                .map(str::to_string)
                        } else {
                            None
                        };
                        let grid = grid_from_spec_result(&spec);
                        let _ = tx_w.send((path_key(&m.ruta), m.tid, new_cp, grid));
                    });
                }
                drop(tx);
                for (key, tid, new_cp, grid_opt) in rx {
                    if let (Some(_), Some(id), Some(cp)) = (db_hint, tid, new_cp) {
                        db_updates.push((id, cp));
                    }
                    if let Some(grid) = grid_opt {
                        resolved_grids.insert(key, grid);
                    }
                }
            });
        }
    }

    if is_cancelled() {
        return PdfReportOutcome {
            ok: false,
            ruta: None,
            paginas: 0,
            error: Some("PDF report generation cancelled".to_string()),
        };
    }

    if let Some((db, _)) = db_hint {
        if !db_updates.is_empty() {
            db.batch_update_track_spec_cache(&db_updates);
        }
    }

    generate_pdf_report_cancellable_with_options(
        analyzed_path,
        results,
        output_dir,
        cancel,
        privacy,
        |res| {
            if cancel.is_some_and(|c| c.load(Ordering::Acquire)) {
                return None;
            }
            let ruta = res.get("ruta").and_then(|v| v.as_str())?;
            resolved_grids.get(&path_key(ruta)).cloned()
        },
    )
}

struct TrackJob {
    album_seq: u64,
    orig_idx: usize,
    path: PathBuf,
    file_size: u64,
    no_cache: bool,
    capture_spec: bool,
}

struct WorkPool {
    jobs: Vec<TrackJob>,
    active_workers: usize,
    paused: bool,
    closed: bool,
}

/// Lowers background library scan worker priority on Windows so interactive UI
/// rendering and on-demand spectrogram decoding preempt background scans while
/// keeping 100% CPU utilization when the user is idle.
#[cfg(windows)]
fn lower_background_worker_priority() {
    // Win32 `THREAD_PRIORITY_BELOW_NORMAL = -1` (kernel32.dll is linked by Rust std).
    const THREAD_PRIORITY_BELOW_NORMAL: i32 = -1;
    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentThread() -> *mut core::ffi::c_void;
        fn SetThreadPriority(h_thread: *mut core::ffi::c_void, n_priority: i32) -> i32;
    }
    // SAFETY: `GetCurrentThread` returns a valid pseudo-handle for the calling thread
    // and `SetThreadPriority` only adjusts scheduling priority for this thread.
    unsafe {
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
    }
}

#[cfg(not(windows))]
fn lower_background_worker_priority() {}

struct TrackDoneMsg {
    album_seq: u64,
    orig_idx: usize,
    result: Value,
    bundle: Option<FlacHeaderMetadataBundle>,
    spec_path: Option<String>,
    grid: Option<SpectrogramGrid>,
}

struct ActiveAlbum {
    task: LibraryAlbumTask,
    total_tracks: usize,
    completed_tracks: usize,
    results: Vec<Option<Value>>,
    bundles: Vec<Option<FlacHeaderMetadataBundle>>,
    spec_paths: Vec<Option<String>>,
    in_mem_grids: HashMap<String, SpectrogramGrid>,
}

fn process_library_track_job(
    job: &TrackJob,
    specs_dir: &str,
    can_par_fin: bool,
    cancel: &AtomicBool,
) -> Option<TrackDoneMsg> {
    if cancel.load(Ordering::Acquire) {
        return None;
    }

    let path_str = job.path.to_string_lossy().into_owned();
    let mut cached_hit: Option<(Value, FlacHeaderMetadataBundle)> = None;

    if !job.no_cache {
        let cpath = normalize_path_fs(&cache_path(&job.path, SpectralMode::Full, None));
        if cpath.is_file() {
            let norm = normalize_path_fs(&job.path);
            if let Ok(file) = retry_io(|| File::open(&norm)) {
                let mut reader = BufReader::with_capacity(64 * 1024, file);
                if matches!(detect_format_reader(&mut reader), Ok(Some(_))) {
                    if let Ok(bundle) =
                        read_audio_header_bundle_from_open_file(&job.path, &mut reader, true)
                    {
                        let has_md5 = bundle.header.md5_supported
                            && bundle.header.md5_bytes.iter().any(|&b| b != 0);
                        let md5_hex = has_md5.then(|| hex_lower(&bundle.header.md5_bytes));
                        if let Some(mut val) = read_cache(
                            &job.path,
                            md5_hex.as_deref(),
                            SpectralMode::Full,
                            None,
                        ) {
                            if let Some(obj) = val.as_object_mut() {
                                obj.insert("indice_original".into(), json!(job.orig_idx));
                            }
                            cached_hit = Some((val, bundle));
                        }
                    }
                }
            }
        }
    }

    if let Some((val, bundle)) = cached_hit {
        let mut spec_path: Option<String> = None;
        let mut grid_out: Option<SpectrogramGrid> = None;
        if job.capture_spec {
            if let Some(hit) = try_get_cached_grid(&path_str, Some(specs_dir), None, None, None) {
                spec_path = hit.cache_path;
                grid_out = Some(SpectrogramGrid {
                    width: hit.width,
                    height: hit.height,
                    sample_rate: hit.sample_rate,
                    nyquist_hz: hit.nyquist_hz,
                    duration_s: hit.duration_s,
                    min_db: hit.min_db,
                    max_db: hit.max_db,
                    grid_bytes: hit.grid_bytes,
                });
            } else if let Ok(Some(grid)) = compute_spectrogram_grid_file(
                &job.path,
                DEFAULT_GRID_WIDTH,
                DEFAULT_GRID_HEIGHT,
                Some(cancel),
            ) {
                spec_path =
                    persist_spectrogram_grid_to_cache(&path_str, &grid, Some(specs_dir), false);
                grid_out = Some(grid);
            }
        }
        return Some(TrackDoneMsg {
            album_seq: job.album_seq,
            orig_idx: job.orig_idx,
            result: val,
            bundle: Some(bundle),
            spec_path,
            grid: grid_out,
        });
    }

    let opts = FileAnalysisOptions {
        capture_spectrogram: if job.capture_spec {
            Some((DEFAULT_GRID_WIDTH, DEFAULT_GRID_HEIGHT))
        } else {
            None
        },
        capture_header_bundle: true,
        capture_picture: true,
        parallel_finalize: can_par_fin,
    };
    let mut out =
        analyze_file_full_with_options(&job.path, SpectralMode::Full, None, Some(cancel), &opts);
    if cancel.load(Ordering::Acquire)
        || out
            .result
            .get("cancelled")
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
    {
        return None;
    }

    if !job.no_cache {
        if let Some(obj) = out.result.as_object_mut() {
            if !obj.contains_key("error") {
                obj.insert("desde_cache".into(), json!(false));
                let md5_hex = obj
                    .get("meta")
                    .and_then(|m| m.get("md5_hex"))
                    .and_then(|v| v.as_str())
                    .map(str::to_string);
                write_cache(
                    &job.path,
                    md5_hex.as_deref(),
                    SpectralMode::Full,
                    None,
                    &out.result,
                );
            }
        }
    }
    if let Some(obj) = out.result.as_object_mut() {
        obj.insert("indice_original".into(), json!(job.orig_idx));
    }

    let mut spec_path: Option<String> = None;
    if let Some(ref grid) = out.spectrogram {
        if out
            .result
            .get("error")
            .and_then(|v| v.as_str())
            .is_none_or(|s| s.is_empty())
        {
            spec_path =
                persist_spectrogram_grid_to_cache(&path_str, grid, Some(specs_dir), job.no_cache);
        }
    }

    Some(TrackDoneMsg {
        album_seq: job.album_seq,
        orig_idx: job.orig_idx,
        result: out.result,
        bundle: out.bundle,
        spec_path,
        grid: out.spectrogram,
    })
}

#[allow(clippy::too_many_arguments)]
fn finalize_and_emit_album(
    mut alb: ActiveAlbum,
    db: &LibraryDb,
    engine_version: &str,
    covers_dir: &str,
    specs_dir: &str,
    on_event: &EventSink,
    lib_state: &(Mutex<LibraryState>, Condvar),
    lib_cancel: &AtomicBool,
    throttle: &Mutex<Option<Instant>>,
    generated_pdfs: &Mutex<HashSet<String>>,
    pdf_privacy: &Mutex<PathPrivacyOptions>,
) {
    let mut batch: Vec<Value> = alb
        .results
        .into_iter()
        .enumerate()
        .map(|(i, opt)| {
            opt.unwrap_or_else(|| {
                let p = alb.task.flac_files.get(i).cloned().unwrap_or_default();
                let fname = basename_of(&p);
                json!({
                    "archivo": fname,
                    "ruta": p,
                    "error": "could not get the analysis result",
                    "indice_original": i,
                })
            })
        })
        .collect();

    if !batch.is_empty() {
        apply_album_coherence(&mut batch);
    }

    let mut errors: Vec<String> = Vec::new();
    let album_row: Option<Value> = if !batch.is_empty() {
        let bundles_ref = &alb.bundles;
        match db.upsert_folder_results_with_bundles(
            &alb.task.folder_path,
            &batch,
            engine_version,
            alb.task.root_id,
            true,
            true,
            Some(bundles_ref),
            Some(&alb.spec_paths),
            |group_paths, group_indices, allow_sidecar| {
                let preloaded: Vec<covers::PreloadedCover<'_>> = group_indices
                    .iter()
                    .map(|&i| match bundles_ref.get(i).and_then(|o| o.as_ref()) {
                        Some(b) => match b.first_picture.as_ref() {
                            Some(pic) => covers::PreloadedCover::Picture(pic),
                            None => covers::PreloadedCover::NoneInFile,
                        },
                        None => covers::PreloadedCover::NotCaptured,
                    })
                    .collect();
                covers::extract_album_cover_with_preloaded(
                    &alb.task.folder_path,
                    if group_paths.is_empty() {
                        Some(&alb.task.flac_files)
                    } else {
                        Some(group_paths)
                    },
                    Some(&preloaded),
                    Some(covers_dir),
                    allow_sidecar,
                )
            },
        ) {
            Ok(rows) => rows.into_iter().next(),
            Err(err) => {
                errors.push(err);
                None
            }
        }
    } else {
        None
    };

    let mut pdf_paths: Vec<String> = Vec::new();
    if alb.task.pdf && !batch.is_empty() && !lib_cancel.load(Ordering::Acquire) {
        let out_dir = if alb.task.pdf_dest_mode == "custom" {
            alb.task.custom_pdf_dir.as_deref().map(Path::new)
        } else {
            None
        };
        let privacy = *pdf_privacy.lock().unwrap_or_else(|e| e.into_inner());
        let outcome = render_pdf_with_spec_cache(
            Path::new(&alb.task.folder_path),
            &batch,
            out_dir,
            specs_dir,
            None,
            Some(&alb.in_mem_grids),
            Some(lib_cancel),
            privacy,
        );
        if outcome.ok {
            if let Some(p) = outcome.ruta {
                record_pdf_key(generated_pdfs, &p);
                pdf_paths.push(p);
            }
        } else if let Some(err) = outcome.error {
            errors.push(err);
        }
    }

    alb.in_mem_grids.clear();

    let ev = {
        let (lock, _) = lib_state;
        let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
        let shortfall = alb.total_tracks.saturating_sub(alb.completed_tracks);
        if shortfall > 0 {
            st.done_tracks += shortfall;
            if st.done_tracks > st.total_tracks {
                st.total_tracks = st.done_tracks;
            }
        }
        st.done_albums += 1;
        let mut ev = with_lane_event(snapshot_library_status(&st), "library", "album_done");
        if let Some(obj) = ev.as_object_mut() {
            obj.insert("folder_path".into(), json!(alb.task.folder_path));
            obj.insert("album".into(), album_row.unwrap_or(Value::Null));
            obj.insert("pdf_paths".into(), json!(pdf_paths));
            obj.insert("errors".into(), json!(errors));
        }
        ev
    };
    emit_throttled(on_event, throttle, ev);
}

#[allow(clippy::too_many_arguments)]
fn library_worker_loop(
    db: Arc<LibraryDb>,
    engine_version: String,
    covers_dir: String,
    specs_dir: String,
    on_event: EventSink,
    lib_state: Arc<(Mutex<LibraryState>, Condvar)>,
    lib_cancel: Arc<AtomicBool>,
    throttle: Arc<Mutex<Option<Instant>>>,
    generated_pdfs: Arc<Mutex<HashSet<String>>>,
    pdf_privacy: Arc<Mutex<PathPrivacyOptions>>,
) {
    let (lock, cvar) = &*lib_state;
    {
        let st = lock.lock().unwrap_or_else(|e| e.into_inner());
        emit_throttled(
            &on_event,
            &throttle,
            with_lane_event(snapshot_library_status(&st), "library", "started"),
        );
    }

    let mut cancelled = false;
    let mut next_album_seq = 1u64;

    'outer: loop {
        // Handle pause cleanly at album boundaries before admitting new albums.
        {
            let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
            if lib_cancel.load(Ordering::Acquire) {
                cancelled = true;
            } else if st.paused {
                st.state = "paused".to_string();
                let ev = with_lane_event(snapshot_library_status(&st), "library", "paused");
                drop(st);
                emit_throttled(&on_event, &throttle, ev);

                let mut st2 = lock.lock().unwrap_or_else(|e| e.into_inner());
                while st2.paused && !lib_cancel.load(Ordering::Relaxed) {
                    st2 = cvar.wait(st2).unwrap_or_else(|e| e.into_inner());
                }
                if lib_cancel.load(Ordering::Relaxed) {
                    cancelled = true;
                } else {
                    st2.state = "scanning".to_string();
                }
            }
        }

        if !cancelled {
            let requested_workers = {
                let st = lock.lock().unwrap_or_else(|e| e.into_inner());
                st.queue.front().map(|t| t.workers).unwrap_or(0)
            };
            let hw_cpus = thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(4);
            // Leave one logical CPU of headroom in Desktop Auto mode on 4+ thread
            // systems so WebView2 and on-demand spectrograms stay responsive while
            // background scanning keeps physical cores saturated.
            let default_w = if hw_cpus >= 4 {
                (hw_cpus - 1).min(MAX_WORKERS)
            } else {
                hw_cpus.max(1)
            };
            let pool_workers = if requested_workers > 0 {
                requested_workers.clamp(1, 32)
            } else {
                default_w.max(1)
            };
            // Keep at most 2 active albums (primary + 1 lookahead): eliminates tail-drain
            // idle gaps at album boundaries while finishing albums sequentially, reducing
            // SSD/RAM contention, and keeping `UP NEXT` & Stop/Cancel losses minimal.
            let max_active_albums = if pool_workers <= 1 { 1 } else { 2 };

            let initial_paused = lock.lock().unwrap_or_else(|e| e.into_inner()).paused;
            let pool_pair = Arc::new((
                Mutex::new(WorkPool {
                    jobs: Vec::new(),
                    active_workers: 0,
                    paused: initial_paused,
                    closed: false,
                }),
                Condvar::new(),
            ));
            {
                let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
                st.active_pool = Some(Arc::clone(&pool_pair));
            }
            let (tx, rx) = mpsc::channel::<TrackDoneMsg>();
            let mut active_albums: HashMap<u64, ActiveAlbum> = HashMap::new();

            let admit_albums = |active_albums: &mut HashMap<u64, ActiveAlbum>,
                                seq_counter: &mut u64| {
                while active_albums.len() < max_active_albums
                    && !lib_cancel.load(Ordering::Acquire)
                {
                    let (task, ev) = {
                        let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
                        if st.paused {
                            break;
                        }
                        let Some(task) = st.queue.pop_front() else {
                            break;
                        };
                        if active_albums.is_empty() {
                            st.current_album = basename_of(&task.folder_path);
                            st.current_album_path = task.folder_path.clone();
                            st.current_track_file.clear();
                            st.current_track_idx = 0;
                            st.current_track_total = task.flac_files.len();
                        }
                        st.active_workers = pool_workers;
                        let mut ev =
                            with_lane_event(snapshot_library_status(&st), "library", "album_start");
                        if let Some(obj) = ev.as_object_mut() {
                            obj.insert("folder_path".into(), json!(task.folder_path));
                        }
                        (task, ev)
                    };
                    emit_throttled(&on_event, &throttle, ev);

                    let total_tracks = task.flac_files.len();
                    let seq = *seq_counter;
                    *seq_counter += 1;

                    if total_tracks == 0 {
                        finalize_and_emit_album(
                            ActiveAlbum {
                                task,
                                total_tracks: 0,
                                completed_tracks: 0,
                                results: Vec::new(),
                                bundles: Vec::new(),
                                spec_paths: Vec::new(),
                                in_mem_grids: HashMap::new(),
                            },
                            &db,
                            &engine_version,
                            &covers_dir,
                            &specs_dir,
                            &on_event,
                            &lib_state,
                            &lib_cancel,
                            &throttle,
                            &generated_pdfs,
                            &pdf_privacy,
                        );
                        continue;
                    }

                    let mut new_jobs = Vec::with_capacity(total_tracks);
                    for (orig_idx, raw_path) in task.flac_files.iter().enumerate() {
                        let p = PathBuf::from(raw_path);
                        let sz = fs::metadata(normalize_path_fs(&p))
                            .map(|m| m.len())
                            .unwrap_or(0);
                        new_jobs.push(TrackJob {
                            album_seq: seq,
                            orig_idx,
                            path: p,
                            file_size: sz,
                            no_cache: task.no_cache,
                            capture_spec: task.pdf,
                        });
                    }

                    active_albums.insert(
                        seq,
                        ActiveAlbum {
                            task,
                            total_tracks,
                            completed_tracks: 0,
                            results: vec![None; total_tracks],
                            bundles: (0..total_tracks).map(|_| None).collect(),
                            spec_paths: vec![None; total_tracks],
                            in_mem_grids: HashMap::new(),
                        },
                    );

                    let (plock, pcvar) = &*pool_pair;
                    let mut p = plock.lock().unwrap_or_else(|e| e.into_inner());
                    p.jobs.extend(new_jobs);
                    // Sort by `album_seq DESC` then `file_size ASC` so `pop()` always finishes
                    // the oldest active album first (largest track first within it) and only
                    // steals from the lookahead album once the primary album's queue drains.
                    p.jobs.sort_by(|a, b| {
                        b.album_seq
                            .cmp(&a.album_seq)
                            .then_with(|| a.file_size.cmp(&b.file_size))
                            .then_with(|| b.orig_idx.cmp(&a.orig_idx))
                    });
                    pcvar.notify_all();
                }
            };

            admit_albums(&mut active_albums, &mut next_album_seq);

            if !active_albums.is_empty() && !lib_cancel.load(Ordering::Acquire) {
                thread::scope(|scope| {
                    for _ in 0..pool_workers {
                        let pool_ref = Arc::clone(&pool_pair);
                        let tx_w = tx.clone();
                        let cancel_ref = Arc::clone(&lib_cancel);
                        let specs_ref = specs_dir.as_str();
                        scope.spawn(move || {
                            lower_background_worker_priority();
                            let (plock, pcvar) = &*pool_ref;
                            loop {
                                let (job, can_par_fin) = {
                                    let mut p = plock.lock().unwrap_or_else(|e| e.into_inner());
                                    while (p.jobs.is_empty() || p.paused)
                                        && !p.closed
                                        && !cancel_ref.load(Ordering::Acquire)
                                    {
                                        p = pcvar.wait(p).unwrap_or_else(|e| e.into_inner());
                                    }
                                    if cancel_ref.load(Ordering::Acquire)
                                        || (p.closed && p.jobs.is_empty())
                                    {
                                        break;
                                    }
                                    let Some(job) = p.jobs.pop() else {
                                        continue;
                                    };
                                    let remaining = p.jobs.len();
                                    let prev_active = p.active_workers;
                                    p.active_workers += 1;
                                    let can_par =
                                        remaining == 0 && (prev_active + 1) < pool_workers;
                                    (job, can_par)
                                };

                                let msg_opt = process_library_track_job(
                                    &job,
                                    specs_ref,
                                    can_par_fin,
                                    &cancel_ref,
                                );

                                {
                                    let mut p = plock.lock().unwrap_or_else(|e| e.into_inner());
                                    p.active_workers = p.active_workers.saturating_sub(1);
                                }

                                if let Some(msg) = msg_opt {
                                    if tx_w.send(msg).is_err() {
                                        break;
                                    }
                                }
                                if cancel_ref.load(Ordering::Acquire) {
                                    break;
                                }
                            }
                        });
                    }
                    drop(tx);

                    let maybe_emit_paused = || {
                        let pool_quiesced = {
                            let (plock, _) = &*pool_pair;
                            let p = plock.lock().unwrap_or_else(|e| e.into_inner());
                            p.paused && p.active_workers == 0
                        };
                        if !pool_quiesced {
                            return;
                        }
                        let ev_opt = {
                            let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
                            if st.paused && st.state == "pausing" {
                                st.state = "paused".to_string();
                                Some(with_lane_event(
                                    snapshot_library_status(&st),
                                    "library",
                                    "paused",
                                ))
                            } else {
                                None
                            }
                        };
                        if let Some(ev) = ev_opt {
                            emit_throttled(&on_event, &throttle, ev);
                        }
                    };

                    loop {
                        if lib_cancel.load(Ordering::Acquire) {
                            cancelled = true;
                            break;
                        }
                        admit_albums(&mut active_albums, &mut next_album_seq);
                        if active_albums.is_empty() {
                            break;
                        }
                        maybe_emit_paused();

                        match rx.recv_timeout(std::time::Duration::from_millis(40)) {
                            Ok(msg) => {
                                if lib_cancel.load(Ordering::Acquire) {
                                    cancelled = true;
                                    break;
                                }
                                let mut finished_alb: Option<ActiveAlbum> = None;
                                if let Some(alb) = active_albums.get_mut(&msg.album_seq) {
                                    let idx = msg.orig_idx;
                                    let fname = msg
                                        .result
                                        .get("archivo")
                                        .and_then(|v| v.as_str())
                                        .unwrap_or("")
                                        .to_string();
                                    let ruta_key = msg
                                        .result
                                        .get("ruta")
                                        .and_then(|v| v.as_str())
                                        .map(path_key)
                                        .unwrap_or_default();
                                    if idx < alb.results.len() {
                                        alb.results[idx] = Some(msg.result);
                                        alb.bundles[idx] = msg.bundle;
                                        alb.spec_paths[idx] = msg.spec_path;
                                    }
                                    if let Some(grid) = msg.grid {
                                        if !ruta_key.is_empty() {
                                            alb.in_mem_grids.insert(ruta_key, grid);
                                        }
                                    }
                                    alb.completed_tracks += 1;

                                    let ev = {
                                        let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
                                        st.done_tracks += 1;
                                        if st.done_tracks > st.total_tracks {
                                            st.total_tracks = st.done_tracks;
                                        }
                                        st.current_album = basename_of(&alb.task.folder_path);
                                        st.current_album_path = alb.task.folder_path.clone();
                                        st.current_track_file = fname.clone();
                                        st.current_track_idx = alb.completed_tracks;
                                        st.current_track_total = alb.total_tracks;
                                        let mut ev = with_lane_event(
                                            snapshot_library_status(&st),
                                            "library",
                                            "track_progress",
                                        );
                                        if let Some(obj) = ev.as_object_mut() {
                                            obj.insert("file".into(), json!(fname));
                                        }
                                        ev
                                    };
                                    emit_throttled(&on_event, &throttle, ev);

                                    if alb.completed_tracks >= alb.total_tracks {
                                        finished_alb = active_albums.remove(&msg.album_seq);
                                    }
                                }
                                if let Some(done_alb) = finished_alb {
                                    // Admit next album before DB/PDF commit so workers stay saturated.
                                    admit_albums(&mut active_albums, &mut next_album_seq);
                                    finalize_and_emit_album(
                                        done_alb,
                                        &db,
                                        &engine_version,
                                        &covers_dir,
                                        &specs_dir,
                                        &on_event,
                                        &lib_state,
                                        &lib_cancel,
                                        &throttle,
                                        &generated_pdfs,
                                        &pdf_privacy,
                                    );
                                }
                                maybe_emit_paused();
                            }
                            Err(mpsc::RecvTimeoutError::Timeout) => {
                                maybe_emit_paused();
                                continue;
                            }
                            Err(mpsc::RecvTimeoutError::Disconnected) => break,
                        }
                    }

                    let (plock, pcvar) = &*pool_pair;
                    let mut p = plock.lock().unwrap_or_else(|e| e.into_inner());
                    p.paused = false;
                    p.closed = true;
                    pcvar.notify_all();
                });
            }

            {
                let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
                st.active_pool = None;
            }

            if lib_cancel.load(Ordering::Acquire) {
                cancelled = true;
            } else {
                // If paused at album boundary while queue still has albums, loop back to pause-wait.
                let is_paused = lock.lock().unwrap_or_else(|e| e.into_inner()).paused;
                if is_paused {
                    continue 'outer;
                }
            }
        }

        if !cancelled {
            let touched: Vec<i64> = {
                let st = lock.lock().unwrap_or_else(|e| e.into_inner());
                st.touched_roots.iter().copied().collect()
            };
            for rid in touched {
                let _ = db.touch_root_scanned(rid);
            }
        }

        // Guard against BOTH cancel->enqueue AND normal-drain->enqueue races under the
        // same lock before clearing `st.running = false`, so newly queued albums are never
        // stranded in `st.queue`.
        let final_ev = {
            let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
            if !st.queue.is_empty() {
                if cancelled {
                    lib_cancel.store(false, Ordering::SeqCst);
                    cancelled = false;
                }
                st.state = "scanning".to_string();
                continue 'outer;
            }
            st.running = false;
            st.state = "idle".to_string();
            st.paused = false;
            st.current_album.clear();
            st.current_album_path.clear();
            st.current_track_file.clear();
            st.current_track_idx = 0;
            st.current_track_total = 0;
            st.active_workers = 0;
            with_lane_event(
                snapshot_library_status(&st),
                "library",
                if cancelled { "cancelled" } else { "finished" },
            )
        };
        emit_throttled(&on_event, &throttle, final_ev);
        break 'outer;
    }
}

#[allow(clippy::too_many_arguments)]
fn quick_drop_worker_loop(
    job: QuickDropJob,
    db: Arc<LibraryDb>,
    engine_version: String,
    specs_dir: String,
    on_event: EventSink,
    drop_state: Arc<Mutex<QuickDropState>>,
    drop_cancel: Arc<AtomicBool>,
    throttle: Arc<Mutex<Option<Instant>>>,
    generated_pdfs: Arc<Mutex<HashSet<String>>>,
    pdf_privacy: Arc<Mutex<PathPrivacyOptions>>,
) {
    let total_albums = job.album_targets.len();
    let mut total_tracks = 0usize;
    let mut flagged_tracks = 0usize;
    let mut all_pdfs: Vec<String> = Vec::new();
    let mut all_errors: Vec<String> = Vec::new();
    let mut cancelled = false;

    emit_throttled(
        &on_event,
        &throttle,
        json!({
            "lane": "quick_drop",
            "event": "started",
            "target_path": job.target_path,
            "total_albums": total_albums,
        }),
    );

    for (i, target) in job.album_targets.iter().enumerate() {
        if drop_cancel.load(Ordering::Relaxed) {
            cancelled = true;
            break;
        }
        let idx = i + 1;
        let target_path = Path::new(target);
        let album_folder = if target_path.is_file() {
            parent_dir_of(target)
        } else {
            target.clone()
        };

        emit_throttled(
            &on_event,
            &throttle,
            json!({
                "lane": "quick_drop",
                "event": "album_start",
                "album_index": idx,
                "total_albums": total_albums,
                "target": target,
            }),
        );

        let files = match collect_flac_files(target_path) {
            Ok(f) => f,
            Err(e) => {
                all_errors.push(e);
                continue;
            }
        };

        let batch_opts = BatchOptions {
            capture_spectrogram: if job.pdf {
                Some((DEFAULT_GRID_WIDTH, DEFAULT_GRID_HEIGHT))
            } else {
                None
            },
            capture_header_bundle: false,
            capture_picture: false,
        };
        let mut in_mem_grids: HashMap<String, SpectrogramGrid> = HashMap::new();
        let mut grids_to_persist: Vec<(String, SpectrogramGrid)> = Vec::new();

        let summary = run_batch_two_phase_with_options(
            &files,
            SpectralMode::Full,
            None,
            job.workers,
            !job.no_cache,
            Some(&drop_cancel),
            &batch_opts,
            |_total, _w, _cache| {},
            |track_val| {
                emit_throttled(
                    &on_event,
                    &throttle,
                    json!({
                        "lane": "quick_drop",
                        "event": "track_result",
                        "album_index": idx,
                        "total_albums": total_albums,
                        "album_folder": album_folder,
                        "result": track_val,
                    }),
                );
            },
            |orig_idx, extra| {
                if let Some(grid) = extra.spectrogram {
                    if let Some(fp) = files.get(orig_idx) {
                        let pstr = fp.to_string_lossy().into_owned();
                        in_mem_grids.insert(path_key(&pstr), grid.clone());
                        grids_to_persist.push((pstr, grid));
                    }
                }
            },
        );

        if summary.cancelled || drop_cancel.load(Ordering::Relaxed) {
            cancelled = true;
            break;
        }

        if !grids_to_persist.is_empty() && !specs_dir.trim().is_empty() {
            let persist_workers = thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(4)
                .min(8)
                .min(grids_to_persist.len());
            let next_p = AtomicUsize::new(0);
            thread::scope(|scope| {
                for _ in 0..persist_workers {
                    let next_ref = &next_p;
                    let list_ref = &grids_to_persist;
                    let specs_ref = specs_dir.as_str();
                    let overwrite = job.no_cache;
                    scope.spawn(move || loop {
                        let pos = next_ref.fetch_add(1, Ordering::Relaxed);
                        if pos >= list_ref.len() {
                            break;
                        }
                        let (ref pstr, ref grid) = list_ref[pos];
                        let _ =
                            persist_spectrogram_grid_to_cache(pstr, grid, Some(specs_ref), overwrite);
                    });
                }
            });
        }

        if !summary.results.is_empty() {
            total_tracks += summary.results.len();
            for r in &summary.results {
                let has_err = r.get("error").is_some_and(|v| !v.is_null());
                let verdict = r.get("veredicto").and_then(|v| v.as_str()).unwrap_or("");
                if has_err || matches!(verdict, "PROBABLE UPSCALE" | "SUSPICIOUS") {
                    flagged_tracks += 1;
                }
            }
            if job.pdf {
                let out_dir = if job.pdf_dest_mode == "custom" {
                    job.custom_pdf_dir.as_deref().map(Path::new)
                } else {
                    None
                };
                let privacy = *pdf_privacy.lock().unwrap_or_else(|e| e.into_inner());
                let outcome = render_pdf_with_spec_cache(
                    Path::new(target),
                    &summary.results,
                    out_dir,
                    &specs_dir,
                    None,
                    Some(&in_mem_grids),
                    Some(&drop_cancel),
                    privacy,
                );
                if outcome.ok {
                    if let Some(p) = outcome.ruta {
                        record_pdf_key(&generated_pdfs, &p);
                        all_pdfs.push(p.clone());
                        {
                            let mut st = drop_state.lock().unwrap_or_else(|e| e.into_inner());
                            st.last_pdfs = all_pdfs.clone();
                        }
                        emit_throttled(
                            &on_event,
                            &throttle,
                            json!({
                                "lane": "quick_drop",
                                "event": "pdf_report",
                                "album_index": idx,
                                "ruta": p,
                                "paginas": outcome.paginas,
                            }),
                        );
                    }
                } else if let Some(err) = outcome.error {
                    all_errors.push(err.clone());
                    emit_throttled(
                        &on_event,
                        &throttle,
                        json!({
                            "lane": "quick_drop",
                            "event": "warning",
                            "mensaje": err,
                        }),
                    );
                }
            }
            let mut st = drop_state.lock().unwrap_or_else(|e| e.into_inner());
            st.last_results
                .entry(album_folder)
                .or_default()
                .extend(summary.results);
        }
    }

    if !cancelled && total_tracks > 0 {
        let _ = db.record_quick_drop(
            &job.target_path,
            None,
            total_tracks,
            flagged_tracks,
            &engine_version,
            &json!({
                "album_count": total_albums,
                "pdf_paths": all_pdfs,
                "errors": all_errors,
            }),
        );
    }

    let final_state = if cancelled {
        "cancelled"
    } else if !all_errors.is_empty() && total_tracks == 0 {
        "error"
    } else {
        "finished"
    };
    {
        let mut st = drop_state.lock().unwrap_or_else(|e| e.into_inner());
        st.running = false;
        st.state = final_state.to_string();
    }
    emit_throttled(
        &on_event,
        &throttle,
        json!({
            "lane": "quick_drop",
            "event": final_state,
            "target_path": job.target_path,
            "track_count": total_tracks,
            "flagged_count": flagged_tracks,
            "pdf_paths": all_pdfs,
            "errors": all_errors,
        }),
    );
}

/// Checks whether the drive or mount point hosting a missing standalone album
/// folder (`root_id IS NULL`) is currently online and readable. Returning `false`
/// prevents marking Quick-Drop albums on unplugged USB drives or offline NAS
/// shares as `Missing`.
fn standalone_parent_mount_online(folder: &str) -> bool {
    let trimmed = folder.trim();
    if trimmed.is_empty() {
        return false;
    }
    let fs_path = normalize_path_fs(Path::new(trimmed));
    if fs_path.is_dir() {
        return true;
    }

    #[cfg(windows)]
    {
        use std::path::Component;
        let mut mount = PathBuf::new();
        let mut has_prefix = false;
        for comp in Path::new(trimmed).components() {
            match comp {
                Component::Prefix(p) => {
                    mount.push(p.as_os_str());
                    has_prefix = true;
                }
                Component::RootDir => {
                    mount.push(comp.as_os_str());
                    break;
                }
                _ => break,
            }
        }
        if has_prefix {
            return fs::read_dir(&mount).is_ok();
        }
        let mut cur = fs_path.parent();
        while let Some(p) = cur {
            if p.exists() {
                return fs::read_dir(p).is_ok();
            }
            cur = p.parent();
        }
        false
    }

    #[cfg(not(windows))]
    {
        let p = Path::new(trimmed);
        let segs: Vec<&str> = p
            .components()
            .filter_map(|c| match c {
                std::path::Component::Normal(os) => os.to_str(),
                _ => None,
            })
            .collect();
        if let Some(&first) = segs.first() {
            if (first == "Volumes" || first == "mnt") && segs.len() >= 2 {
                let mount = PathBuf::from(format!("/{first}/{}", segs[1]));
                return fs::read_dir(&mount).is_ok();
            }
            if first == "media" && segs.len() >= 3 {
                let mount = PathBuf::from(format!("/media/{}/{}", segs[1], segs[2]));
                return fs::read_dir(&mount).is_ok();
            }
            if first == "run" && segs.len() >= 4 && segs[1] == "media" {
                let mount = PathBuf::from(format!("/run/media/{}/{}", segs[2], segs[3]));
                return fs::read_dir(&mount).is_ok();
            }
        }
        let mut cur = p.parent();
        while let Some(anc) = cur {
            if anc.exists() {
                return fs::read_dir(anc).is_ok();
            }
            cur = anc.parent();
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::PI;
    use std::io::Cursor;
    use std::time::Duration;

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

    fn make_test_png_bytes() -> Vec<u8> {
        let mut out = Vec::new();
        let img = image::RgbImage::from_fn(24, 24, |x, y| {
            image::Rgb([(x * 10) as u8, (y * 10) as u8, 180])
        });
        image::DynamicImage::ImageRgb8(img)
            .write_to(&mut Cursor::new(&mut out), image::ImageFormat::Png)
            .unwrap();
        out
    }

    fn make_verbatim_flac_with_tags_and_pic(
        n_frames: usize,
        album_tag: &str,
        title_tag: &str,
        freq_hz: f64,
        png_bytes: Option<&[u8]>,
    ) -> Vec<u8> {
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

        let mut out = Vec::new();
        out.extend_from_slice(b"fLaC");
        out.push(0x00); // STREAMINFO, not last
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
        out.extend_from_slice(&[0u8; 16]); // unset MD5

        let vendor = b"fv_desktop_test";
        let entries = [
            format!("ALBUM={album_tag}"),
            format!("TITLE={title_tag}"),
            "ARTIST=Test Ensemble".to_string(),
            "DATE=2025".to_string(),
        ];
        let mut vc_len = 4 + vendor.len() + 4;
        for e in &entries {
            vc_len += 4 + e.len();
        }
        let vc_last = if png_bytes.is_some() { 0x04 } else { 0x84 };
        out.push(vc_last);
        out.extend_from_slice(&(vc_len as u32).to_be_bytes()[1..4]);
        out.extend_from_slice(&(vendor.len() as u32).to_le_bytes());
        out.extend_from_slice(vendor);
        out.extend_from_slice(&(entries.len() as u32).to_le_bytes());
        for e in &entries {
            out.extend_from_slice(&(e.len() as u32).to_le_bytes());
            out.extend_from_slice(e.as_bytes());
        }

        if let Some(pic) = png_bytes {
            let mime = b"image/png";
            let pic_len = 4 + 4 + mime.len() + 4 + 16 + 4 + pic.len();
            out.push(0x86); // PICTURE, last
            out.extend_from_slice(&(pic_len as u32).to_be_bytes()[1..4]);
            out.extend_from_slice(&3u32.to_be_bytes()); // Front Cover
            out.extend_from_slice(&(mime.len() as u32).to_be_bytes());
            out.extend_from_slice(mime);
            out.extend_from_slice(&0u32.to_be_bytes()); // description len
            out.extend_from_slice(&[0u8; 16]); // dimensions
            out.extend_from_slice(&(pic.len() as u32).to_be_bytes());
            out.extend_from_slice(pic);
        }

        let mut frame = vec![0xFF, 0xF8, (7u8 << 4) | 9u8, (1u8 << 4) | (4u8 << 1), 0x00];
        frame.extend_from_slice(&((n_frames - 1) as u16).to_be_bytes());
        frame.push(test_crc8(&frame));
        for ch in 0..2usize {
            frame.push(0x02);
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

    fn wait_idle(mgr: &ScanManager, timeout: Duration) -> bool {
        let start = Instant::now();
        while start.elapsed() < timeout {
            if mgr.library_status()["state"] == "idle" {
                return true;
            }
            thread::sleep(Duration::from_millis(15));
        }
        false
    }

    #[test]
    fn library_pdf_captures_specz_and_single_open_tags_cover_during_scan() {
        let dir = std::env::temp_dir().join(format!(
            "fv_scan_mgr_specz_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        let _ = fs::remove_dir_all(&dir);
        let root_dir = dir.join("Music");
        let alb1 = root_dir.join("AlbumOne");
        let alb2 = root_dir.join("AlbumTwo");
        let covers_dir = dir.join("covers");
        let specs_dir = dir.join("specs");
        let pdf_dir = dir.join("pdfs");
        fs::create_dir_all(&alb1).unwrap();
        fs::create_dir_all(&alb2).unwrap();
        fs::create_dir_all(&covers_dir).unwrap();
        fs::create_dir_all(&specs_dir).unwrap();
        fs::create_dir_all(&pdf_dir).unwrap();

        let png = make_test_png_bytes();
        let f1 = make_verbatim_flac_with_tags_and_pic(
            16384,
            "Suite One",
            "Prelude",
            1000.0,
            Some(&png),
        );
        let f2 = make_verbatim_flac_with_tags_and_pic(
            16384,
            "Suite One",
            "Postlude",
            1500.0,
            None,
        );
        let f3 = make_verbatim_flac_with_tags_and_pic(
            16384,
            "Suite Two",
            "Nocturne",
            2000.0,
            Some(&png),
        );
        fs::write(alb1.join("01.flac"), &f1).unwrap();
        fs::write(alb1.join("02.flac"), &f2).unwrap();
        fs::write(alb2.join("01.flac"), &f3).unwrap();

        let db = Arc::new(LibraryDb::open(dir.join("library.db").to_str()).unwrap());
        let events = Arc::new(Mutex::new(Vec::<Value>::new()));
        let ev_sink = Arc::clone(&events);
        let mgr = ScanManager::new(
            Arc::clone(&db),
            "18.0",
            covers_dir.to_string_lossy().into_owned(),
            specs_dir.to_string_lossy().into_owned(),
            Arc::new(move |ev| ev_sink.lock().unwrap().push(ev)),
        );

        let root = db.add_root(&root_dir.to_string_lossy(), Some("Music")).unwrap();
        let rid = root["id"].as_i64().unwrap();
        let enq = mgr
            .enqueue_root_scan(
                rid,
                true,
                4,
                true,
                true,
                "custom",
                Some(&pdf_dir.to_string_lossy()),
            )
            .unwrap();
        assert_eq!(enq["queued"], 2);
        assert!(wait_idle(&mgr, Duration::from_secs(20)));

        let albums = db.query_albums(None, "all", "", "title", false);
        assert_eq!(albums.len(), 2);
        assert_eq!(albums[0]["title"], "Suite One");
        assert_eq!(albums[1]["title"], "Suite Two");
        let expected_hash = covers::cover_hash_for_bytes(&png);
        assert_eq!(albums[0]["cover_hash"].as_str(), Some(expected_hash.as_str()));
        assert_eq!(albums[1]["cover_hash"].as_str(), Some(expected_hash.as_str()));

        // Initial scan with `library_pdf=true` must have persisted `.specz` paths in SQLite.
        let alb1_id = albums[0]["id"].as_i64().unwrap();
        let rows1 = db.get_album_raw_results(alb1_id);
        assert_eq!(rows1.len(), 2);
        for (_, fpath, spec_p, _, _, _) in &rows1 {
            let sp = spec_p.as_deref().expect("spec_cache_path populated during scan");
            assert!(Path::new(sp).is_file(), "missing .specz for {fpath}: {sp}");
            let hit = try_get_cached_grid(fpath, Some(&specs_dir.to_string_lossy()), Some(sp), None, None);
            assert!(hit.is_some(), "warm .specz must hit after scan");
        }

        // Parallel Stage 1 fallback on cold specs dir must also batch-update DB `spec_cache_path`.
        let cold_specs = dir.join("specs_cold");
        fs::create_dir_all(&cold_specs).unwrap();
        let mgr_cold = ScanManager::new(
            Arc::clone(&db),
            "18.0",
            covers_dir.to_string_lossy().into_owned(),
            cold_specs.to_string_lossy().into_owned(),
            Arc::new(|_| {}),
        );
        let pdf_out = mgr_cold.generate_album_pdf(
            alb1_id,
            albums[0]["folder_path"].as_str().unwrap(),
            Some(&pdf_dir.to_string_lossy()),
        );
        assert_eq!(pdf_out["ok"], true);
        let rows_after = db.get_album_raw_results(alb1_id);
        for (_, _, spec_p, _, _, _) in &rows_after {
            let sp = spec_p.as_deref().unwrap();
            assert!(
                sp.contains("specs_cold"),
                "batch_update_track_spec_cache must update DB path to cold specs dir, got {sp}"
            );
        }

        // Pause / Resume / Cancel monotonic LibraryState check across multiple albums.
        let mut pause_folders = Vec::new();
        for i in 0..4usize {
            let ad = dir.join(format!("PauseAlb_{i}"));
            fs::create_dir_all(&ad).unwrap();
            let raw = make_verbatim_flac_with_tags_and_pic(
                16384,
                &format!("Pause Album {i}"),
                "Movement",
                1200.0 + (i as f64) * 100.0,
                None,
            );
            fs::write(ad.join("01.flac"), &raw).unwrap();
            pause_folders.push(ad.to_string_lossy().into_owned());
        }
        let n_queued = mgr.enqueue_albums(&pause_folders, None, 1, true);
        assert_eq!(n_queued, 4);
        mgr.pause_library();
        let mut saw_paused = false;
        for _ in 0..200 {
            let st = mgr.library_status();
            if st["state"] == "paused" {
                saw_paused = true;
                break;
            }
            if st["state"] == "idle" {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        if saw_paused {
            mgr.resume_library();
        }
        assert!(wait_idle(&mgr, Duration::from_secs(20)));
        assert_eq!(db.get_sidebar_counts()["albums"], 6);

        // Cancel stops scan cleanly and leaves state idle.
        mgr.enqueue_albums(&pause_folders, None, 2, true);
        mgr.cancel_library();
        assert!(wait_idle(&mgr, Duration::from_secs(20)));

        mgr_cold.shutdown();
        mgr.shutdown();
        let _ = fs::remove_dir_all(&dir);
    }
}
