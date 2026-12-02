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

use flac_verifier_core::batch::{collect_flac_files, run_batch_two_phase_cancellable};
use flac_verifier_core::bits::round_half_even;
use flac_verifier_core::report_pdf::{
    generate_pdf_report_cancellable_with_options, PathPrivacyOptions, PdfReportOutcome,
};
use flac_verifier_core::spectral::SpectralMode;
use flac_verifier_core::spectrogram::SpectrogramGrid;
use serde_json::{json, Value};

use crate::covers;
use crate::library_db::LibraryDb;
use crate::paths::{basename_of, discover_albums, normalize_path, parent_dir_of, path_key};
use crate::spectrogram_bridge::get_interactive_spectrogram;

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
        let discovered = discover_albums(root_path);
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
            }));
            return Ok(json!({
                "queued": 0,
                "skipped": skipped,
                "discovered": discovered.len(),
            }));
        }

        let queued = tasks.len();
        self.enqueue_library_tasks(tasks, skipped, Some(root_id));
        Ok(json!({
            "queued": queued,
            "skipped": skipped,
            "discovered": discovered.len(),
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
            if !Path::new(&folder).is_dir() {
                continue;
            }
            // Only collect `.flac` files directly in this standalone folder (non-recursive)
            // so rescanning a single Quick-Drop folder does not walk unrelated sibling subdirs.
            for item in discover_albums(&folder) {
                if path_key(&item.folder_path) != fkey {
                    continue;
                }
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
        }
        if !standalone_tasks.is_empty() {
            total_queued += standalone_tasks.len() as u64;
            self.enqueue_library_tasks(standalone_tasks, standalone_skipped, None);
        }

        json!({
            "queued": total_queued,
            "skipped": total_skipped,
            "discovered": total_discovered,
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
            st.state = if st.running { "pausing" } else { "paused" }.to_string();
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
            let mut snap = snapshot_library_status(&st);
            if let Some(obj) = snap.as_object_mut() {
                obj.insert("lane".into(), json!("library"));
                obj.insert("event".into(), json!("resumed"));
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
            if !norm_target.to_ascii_lowercase().ends_with(".flac") {
                return Err("Selected file is not a .flac audio file".to_string());
            }
            vec![norm_target.clone()]
        } else {
            let discovered = discover_albums(&norm_target);
            let dirs: Vec<String> = discovered.into_iter().map(|d| d.folder_path).collect();
            if dirs.is_empty() {
                return Err("No .flac files found in selected folder".to_string());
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
        let idx = payload
            .get("current_track_index")
            .and_then(|v| v.as_u64())
            .unwrap_or(0);
        let tot = payload
            .get("current_track_total")
            .and_then(|v| v.as_u64())
            .unwrap_or(0);
        let is_boundary = idx <= 1 || (tot > 0 && idx >= tot);
        if !is_boundary {
            if let Ok(mut guard) = last_progress.lock() {
                let now = Instant::now();
                if let Some(prev) = *guard {
                    if now.duration_since(prev).as_millis() < 80 {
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

fn render_pdf_with_spec_cache(
    analyzed_path: &Path,
    results: &[Value],
    output_dir: Option<&Path>,
    specs_dir: &str,
    db_hint: Option<(&LibraryDb, &HashMap<String, TrackSpecHint>)>,
    cancel: Option<&AtomicBool>,
    privacy: PathPrivacyOptions,
) -> PdfReportOutcome {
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
        let hint = db_hint.and_then(|(_, map)| map.get(&path_key(ruta)));
        let (tid, spec_p, fsize, fmtime) = match hint {
            Some((id, sp, fs, mt)) => (Some(*id), sp.as_deref(), *fs, *mt),
            None => (None, None, None, None),
        };
        let spec = get_interactive_spectrogram(
            ruta,
            Some(res),
            Some(specs_dir),
            true,
            cancel,
            spec_p,
            fsize,
            fmtime,
        );
        if !spec.meta.get("ok").and_then(|v| v.as_bool()).unwrap_or(false) {
            return None;
        }
        if let (Some((db, _)), Some(id), Some(cp)) = (
            db_hint,
            tid,
            spec.meta.get("cache_path").and_then(|v| v.as_str()),
        ) {
            if spec_p != Some(cp) {
                db.update_track_spec_cache(id, Some(cp));
            }
        }
        let grid_bytes = spec.grid_bytes?;
        let width = spec.meta.get("width").and_then(|v| v.as_u64()).unwrap_or(720) as usize;
        let height = spec.meta.get("height").and_then(|v| v.as_u64()).unwrap_or(320) as usize;
        let sr = spec.meta.get("sample_rate").and_then(|v| v.as_u64()).unwrap_or(44100) as u32;
        let nyq = spec.meta.get("nyquist_hz").and_then(|v| v.as_f64()).unwrap_or((sr as f64) * 0.5);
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
    })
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
    'outer: loop {
        loop {
            if lib_cancel.load(Ordering::Acquire) {
                cancelled = true;
                break;
            }

        // Handle pause cleanly between albums.
        {
            let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
            if st.paused {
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
                    break;
                }
                st2.state = "scanning".to_string();
            }
        }

        let task = {
            let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
            let Some(task) = st.queue.pop_front() else {
                break;
            };
            st.current_album = basename_of(&task.folder_path);
            st.current_album_path = task.folder_path.clone();
            st.current_track_file.clear();
            st.current_track_idx = 0;
            st.current_track_total = task.flac_files.len();
            let default_w = thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(4)
                .min(8);
            st.active_workers = if task.workers > 0 { task.workers } else { default_w };
            let mut ev = with_lane_event(snapshot_library_status(&st), "library", "album_start");
            if let Some(obj) = ev.as_object_mut() {
                obj.insert("folder_path".into(), json!(task.folder_path));
            }
            drop(st);
            emit_throttled(&on_event, &throttle, ev);
            task
        };

        let files: Vec<PathBuf> = task.flac_files.iter().map(PathBuf::from).collect();
        let expected_tracks = files.len();

        let summary = run_batch_two_phase_cancellable(
            &files,
            SpectralMode::Full,
            None,
            task.workers,
            !task.no_cache,
            Some(&lib_cancel),
            |total, eff_workers, _cache| {
                let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
                if total > 0 && total != st.current_track_total {
                    let delta = total as isize - st.current_track_total as isize;
                    st.current_track_total = total;
                    st.total_tracks = (st.total_tracks as isize + delta)
                        .max(st.done_tracks as isize) as usize;
                }
                if eff_workers > 0 {
                    st.active_workers = eff_workers;
                }
                let mut ev =
                    with_lane_event(snapshot_library_status(&st), "library", "track_progress");
                let cur_file = st.current_track_file.clone();
                drop(st);
                if let Some(obj) = ev.as_object_mut() {
                    obj.insert("file".into(), json!(cur_file));
                }
                emit_throttled(&on_event, &throttle, ev);
            },
            |track_val| {
                let fname = track_val
                    .get("archivo")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
                st.current_track_idx += 1;
                st.done_tracks += 1;
                if st.done_tracks > st.total_tracks {
                    st.total_tracks = st.done_tracks;
                }
                st.current_track_file = fname.clone();
                let mut ev =
                    with_lane_event(snapshot_library_status(&st), "library", "track_progress");
                drop(st);
                if let Some(obj) = ev.as_object_mut() {
                    obj.insert("file".into(), json!(fname));
                }
                emit_throttled(&on_event, &throttle, ev);
            },
        );

        if summary.cancelled || lib_cancel.load(Ordering::Relaxed) {
            cancelled = true;
            break;
        }

        let mut errors: Vec<String> = Vec::new();
        let album_row: Option<Value> = if !summary.results.is_empty() {
            match db.upsert_folder_results(
                &task.folder_path,
                &summary.results,
                &engine_version,
                task.root_id,
                true,
                true,
                |group_paths, allow_sidecar| {
                    covers::extract_album_cover_with_options(
                        &task.folder_path,
                        if group_paths.is_empty() {
                            Some(&task.flac_files)
                        } else {
                            Some(group_paths)
                        },
                        Some(&covers_dir),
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
        if task.pdf && !summary.results.is_empty() {
            let out_dir = if task.pdf_dest_mode == "custom" {
                task.custom_pdf_dir.as_deref().map(Path::new)
            } else {
                None
            };
            let privacy = *pdf_privacy.lock().unwrap_or_else(|e| e.into_inner());
            let outcome = render_pdf_with_spec_cache(
                Path::new(&task.folder_path),
                &summary.results,
                out_dir,
                &specs_dir,
                None,
                Some(&lib_cancel),
                privacy,
            );
            if outcome.ok {
                if let Some(p) = outcome.ruta {
                    record_pdf_key(&generated_pdfs, &p);
                    pdf_paths.push(p);
                }
            } else if let Some(err) = outcome.error {
                errors.push(err);
            }
        }

        let ev = {
            let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
            let alb_exp = st.current_track_total.max(expected_tracks);
            let shortfall = alb_exp.saturating_sub(st.current_track_idx);
            if shortfall > 0 {
                st.done_tracks += shortfall;
                if st.done_tracks > st.total_tracks {
                    st.total_tracks = st.done_tracks;
                }
            }
            st.done_albums += 1;
            let mut ev = with_lane_event(snapshot_library_status(&st), "library", "album_done");
            if let Some(obj) = ev.as_object_mut() {
                obj.insert("folder_path".into(), json!(task.folder_path));
                obj.insert("album".into(), album_row.unwrap_or(Value::Null));
                obj.insert("pdf_paths".into(), json!(pdf_paths));
                obj.insert("errors".into(), json!(errors));
            }
            ev
        };
            emit_throttled(&on_event, &throttle, ev);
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

        let summary = run_batch_two_phase_cancellable(
            &files,
            SpectralMode::Full,
            None,
            job.workers,
            !job.no_cache,
            Some(&drop_cancel),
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
        );

        if summary.cancelled || drop_cancel.load(Ordering::Relaxed) {
            cancelled = true;
            break;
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
