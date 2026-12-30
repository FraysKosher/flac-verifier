// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 FLAC VERIFIER Contributors
//! Persistent SQLite WAL library store for FLAC VERIFIER v3 (100% schema &
//! path-key compatible with Python `library_db.py` v3.0.2).
//!
//! Zero audio analysis happens here: this module only indexes results already
//! computed by `flac-verifier-core` and preserves the raw JSON payload verbatim.

use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::UNIX_EPOCH;

use flac_verifier_core::bits::round_half_even;
use flac_verifier_core::flac_io::{
    normalize_album_tag, FlacHeaderMetadataBundle, FlacVorbisTags,
};
use flac_verifier_core::report_pdf::{format_export_path, PathPrivacyOptions};
use rusqlite::{params, params_from_iter, types::Value as SqlValue, Connection, Row};
use serde_json::{json, Map, Value};

use crate::paths::{basename_of, default_db_path, normalize_path, parent_dir_of, path_key, utc_now_iso};

pub const SCHEMA_VERSION: i64 = 3;
static EXPORT_TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

const LOSSY_FINDING_CODES: &[&str] = &[
    "lapped_codec_lattice",
    "artificial_cutoff",
    "opus_20k_cutoff",
    "sbr_replica",
    "mp3_sfb21_islands",
    "psychoacoustic_mod_20k",
    "joint_stereo_collapse",
    "stereo_phase_coupling",
    "cutoff_jitter",
    "mdct_spectral_holes",
    "exciter_rectification",
    "gibbs_lossy_clipping",
    "album_lossy_consistency",
];

const HIRES_UPSCALE_CODES: &[&str] = &[
    "hires_below_cd",
    "hires_no_ultrasonic",
    "nyquist_brickwall",
    "aliasing_mirror",
    "hires_upscale_cutoff",
];

const FAKE_24BIT_CODES: &[&str] = &[
    "padded_16_in_24",
    "dither_16_in_24",
    "empty_lsbs",
    "partial_lsbs",
    "gain_comb_24",
    "noise_shaped_16_in_24",
    "container_not_backed",
];

const AI_NEURAL_CODES: &[&str] = &["neural_vocoder_artifacts", "spectral_folding_bwe"];

const CAUTIONARY_NOTE_TOKENS: &[&str] = &[
    "partial",
    "limited",
    "below",
    "missing",
    "warning",
    "suspicious",
    "unverified",
    "borderline",
    "reduced",
    "no ultrasonic",
    "no high",
    "low ceiling",
    "low spectral",
    "low-brightness",
    "very low high-to-mid",
    "inactive",
    "inconclusive",
    "dual-mono",
    "limiter",
    "upscale",
    "cut-off",
    "jitter",
    "shelf",
    "mirroring",
    "sub-ceiling",
    "skipped",
    "stationary",
];

const V1_STATEMENTS: &[&str] = &[
    "CREATE TABLE IF NOT EXISTS schema_meta (
        key TEXT PRIMARY KEY,
        value TEXT NOT NULL
    )",
    "CREATE TABLE IF NOT EXISTS library_roots (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        path TEXT NOT NULL,
        path_key TEXT NOT NULL UNIQUE,
        label TEXT NOT NULL,
        added_at TEXT NOT NULL,
        last_scanned_at TEXT,
        enabled INTEGER NOT NULL DEFAULT 1
    )",
    "CREATE TABLE IF NOT EXISTS albums (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        root_id INTEGER REFERENCES library_roots(id) ON DELETE SET NULL,
        folder_path TEXT NOT NULL,
        folder_key TEXT NOT NULL,
        album_key TEXT NOT NULL UNIQUE,
        title TEXT NOT NULL,
        artist TEXT NOT NULL,
        year TEXT NOT NULL DEFAULT '',
        cover_hash TEXT,
        track_count INTEGER NOT NULL DEFAULT 0,
        flagged_count INTEGER NOT NULL DEFAULT 0,
        suspicious_count INTEGER NOT NULL DEFAULT 0,
        reviewed_count INTEGER NOT NULL DEFAULT 0,
        sample_rate INTEGER,
        bit_depth INTEGER,
        coherence_summary TEXT NOT NULL DEFAULT '',
        engine_version TEXT NOT NULL DEFAULT '',
        updated_at TEXT NOT NULL,
        is_missing INTEGER NOT NULL DEFAULT 0,
        missing_since TEXT
    )",
    "CREATE TABLE IF NOT EXISTS tracks (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        album_id INTEGER NOT NULL REFERENCES albums(id) ON DELETE CASCADE,
        file_path TEXT NOT NULL,
        file_key TEXT NOT NULL UNIQUE,
        filename TEXT NOT NULL,
        track_number TEXT NOT NULL DEFAULT '',
        disc_number TEXT NOT NULL DEFAULT '',
        title TEXT NOT NULL,
        artist TEXT NOT NULL DEFAULT '',
        file_size INTEGER NOT NULL DEFAULT 0,
        file_mtime REAL NOT NULL DEFAULT 0.0,
        engine_version TEXT NOT NULL DEFAULT '',
        verdict TEXT NOT NULL DEFAULT '',
        verdict_class TEXT NOT NULL DEFAULT 'neutral',
        score REAL,
        bit_depth INTEGER,
        sample_rate INTEGER,
        dr REAL,
        ceiling_hz REAL,
        md5_status TEXT NOT NULL DEFAULT '',
        accuraterip_json TEXT,
        primary_finding TEXT NOT NULL DEFAULT '',
        finding_codes_json TEXT NOT NULL DEFAULT '[]',
        smart_tags_json TEXT NOT NULL DEFAULT '[]',
        evidence_json TEXT NOT NULL DEFAULT '[]',
        raw_result_json TEXT NOT NULL DEFAULT '{}',
        spec_cache_path TEXT,
        reviewed INTEGER NOT NULL DEFAULT 0,
        reviewed_note TEXT NOT NULL DEFAULT '',
        reviewed_at TEXT,
        updated_at TEXT NOT NULL
    )",
    "CREATE TABLE IF NOT EXISTS recent_quick_drops (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        path TEXT NOT NULL,
        path_key TEXT NOT NULL,
        label TEXT NOT NULL,
        track_count INTEGER NOT NULL DEFAULT 0,
        flagged_count INTEGER NOT NULL DEFAULT 0,
        engine_version TEXT NOT NULL DEFAULT '',
        scanned_at TEXT NOT NULL,
        summary_json TEXT NOT NULL DEFAULT '{}'
    )",
    "CREATE INDEX IF NOT EXISTS idx_albums_root_id ON albums(root_id)",
    "CREATE INDEX IF NOT EXISTS idx_albums_engine_ver ON albums(engine_version)",
    "CREATE INDEX IF NOT EXISTS idx_albums_folder_key ON albums(folder_key)",
    "CREATE INDEX IF NOT EXISTS idx_albums_is_missing ON albums(is_missing)",
    "CREATE INDEX IF NOT EXISTS idx_tracks_album_id ON tracks(album_id)",
    "CREATE INDEX IF NOT EXISTS idx_tracks_verdict_class ON tracks(verdict_class)",
    "CREATE INDEX IF NOT EXISTS idx_tracks_reviewed ON tracks(reviewed)",
    "CREATE INDEX IF NOT EXISTS idx_tracks_md5 ON tracks(md5_status)",
    "CREATE INDEX IF NOT EXISTS idx_tracks_engine_ver ON tracks(engine_version)",
    "CREATE INDEX IF NOT EXISTS idx_tracks_score ON tracks(score)",
    "CREATE INDEX IF NOT EXISTS idx_quick_drops_scanned ON recent_quick_drops(scanned_at DESC)",
];

#[derive(Debug, Clone)]
pub struct TrackDisplayTags {
    pub title: String,
    pub artist: String,
    pub album_artist: String,
    pub album: String,
    pub has_explicit_album_tag: bool,
    pub year: String,
    pub track_number: String,
    pub disc_number: String,
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct IncrementalPlan {
    pub needs_scan: Vec<String>,
    pub up_to_date: Vec<String>,
    pub removed_keys: Vec<String>,
    pub album_needs_scan: bool,
}

#[derive(Debug, Clone, Default)]
pub struct TrackQuery {
    pub album_id: Option<i64>,
    pub root_id: Option<i64>,
    pub view: String,
    pub verdict_pill: String,
    pub search: String,
    pub sort_by: String,
    pub sort_desc: bool,
    pub limit: Option<i64>,
    pub offset: i64,
}

pub struct LibraryDb {
    #[allow(dead_code)]
    pub db_path: String,
    conn: Mutex<Connection>,
}

impl LibraryDb {
    pub fn open(db_path: Option<&str>) -> Result<Self, String> {
        let resolved = match db_path {
            Some(p) if !p.trim().is_empty() => normalize_path(p),
            _ => default_db_path(None),
        };
        if let Some(parent) = Path::new(&resolved).parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent).map_err(|e| format!("create DB dir: {e}"))?;
            }
        }
        let conn = Connection::open(&resolved).map_err(|e| format!("open SQLite: {e}"))?;
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA busy_timeout = 10000;
             PRAGMA foreign_keys = ON;
             PRAGMA temp_store = MEMORY;
             PRAGMA cache_size = -16000;
             PRAGMA mmap_size = 67108864;",
        )
        .map_err(|e| format!("SQLite PRAGMAs: {e}"))?;

        let db = Self {
            db_path: resolved,
            conn: Mutex::new(conn),
        };
        db.ensure_schema()?;
        Ok(db)
    }

    fn ensure_schema(&self) -> Result<(), String> {
        let conn = self.conn.lock().map_err(|_| "DB lock poisoned".to_string())?;
        let current = current_schema_version_locked(&conn);
        if current == 0 {
            conn.execute_batch("BEGIN IMMEDIATE")
                .map_err(|e| e.to_string())?;
            let res: Result<(), rusqlite::Error> = (|| {
                for stmt in V1_STATEMENTS {
                    conn.execute_batch(stmt)?;
                }
                conn.execute(
                    "INSERT INTO schema_meta(key, value) VALUES('schema_version', ?1)
                     ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                    params![SCHEMA_VERSION.to_string()],
                )?;
                Ok(())
            })();
            match res {
                Ok(()) => {
                    if let Err(e) = conn.execute_batch("COMMIT") {
                        let _ = conn.execute_batch("ROLLBACK");
                        return Err(e.to_string());
                    }
                }
                Err(err) => {
                    let _ = conn.execute_batch("ROLLBACK");
                    return Err(format!("schema creation failed: {err}"));
                }
            }
        } else if current < SCHEMA_VERSION {
            if current < 2 {
                // Safe SQLite 12-step rebuild of `albums` to add composite `album_key UNIQUE`
                // while removing UNIQUE from `folder_key`. Disabling foreign keys OUTSIDE the
                // transaction guarantees `DROP TABLE albums` never cascades to `tracks`.
                conn.execute_batch("PRAGMA foreign_keys = OFF;")
                    .map_err(|e| format!("disable FK for v2 migration: {e}"))?;
                let mig_res = (|| -> Result<(), String> {
                    conn.execute_batch("BEGIN IMMEDIATE")
                        .map_err(|e| e.to_string())?;
                    let inner: Result<(), rusqlite::Error> = (|| {
                        conn.execute_batch(
                            "CREATE TABLE albums_v2 (
                                id INTEGER PRIMARY KEY AUTOINCREMENT,
                                root_id INTEGER REFERENCES library_roots(id) ON DELETE SET NULL,
                                folder_path TEXT NOT NULL,
                                folder_key TEXT NOT NULL,
                                album_key TEXT NOT NULL UNIQUE,
                                title TEXT NOT NULL,
                                artist TEXT NOT NULL,
                                year TEXT NOT NULL DEFAULT '',
                                cover_hash TEXT,
                                track_count INTEGER NOT NULL DEFAULT 0,
                                flagged_count INTEGER NOT NULL DEFAULT 0,
                                suspicious_count INTEGER NOT NULL DEFAULT 0,
                                reviewed_count INTEGER NOT NULL DEFAULT 0,
                                sample_rate INTEGER,
                                bit_depth INTEGER,
                                coherence_summary TEXT NOT NULL DEFAULT '',
                                engine_version TEXT NOT NULL DEFAULT '',
                                updated_at TEXT NOT NULL
                            );
                            INSERT INTO albums_v2 (
                                id, root_id, folder_path, folder_key, album_key,
                                title, artist, year, cover_hash, track_count,
                                flagged_count, suspicious_count, reviewed_count,
                                sample_rate, bit_depth, coherence_summary,
                                engine_version, updated_at
                            )
                            SELECT
                                id, root_id, folder_path, folder_key, folder_key,
                                title, artist, year, cover_hash, track_count,
                                flagged_count, suspicious_count, reviewed_count,
                                sample_rate, bit_depth, coherence_summary,
                                engine_version, updated_at
                            FROM albums;
                            DROP TABLE albums;
                            ALTER TABLE albums_v2 RENAME TO albums;
                            CREATE INDEX IF NOT EXISTS idx_albums_root_id ON albums(root_id);
                            CREATE INDEX IF NOT EXISTS idx_albums_engine_ver ON albums(engine_version);
                            CREATE INDEX IF NOT EXISTS idx_albums_folder_key ON albums(folder_key);",
                        )?;
                        conn.execute(
                            "INSERT INTO schema_meta(key, value) VALUES('schema_version', '2')
                             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                            [],
                        )?;
                        Ok(())
                    })();
                    match inner {
                        Ok(()) => {
                            conn.execute_batch("COMMIT").map_err(|e| e.to_string())?;
                            Ok(())
                        }
                        Err(err) => {
                            let _ = conn.execute_batch("ROLLBACK");
                            Err(format!("schema migration v1->v2 failed: {err}"))
                        }
                    }
                })();
                let _ = conn.execute_batch("PRAGMA foreign_keys = ON;");
                mig_res?;
                let fk_violations: i64 = conn
                    .prepare("PRAGMA foreign_key_check")
                    .and_then(|mut st| {
                        let rows = st.query_map([], |_| Ok(1i64))?;
                        Ok(rows.flatten().count() as i64)
                    })
                    .unwrap_or(0);
                if fk_violations > 0 {
                    return Err(format!(
                        "schema migration v1->v2 detected {fk_violations} foreign key violation(s)"
                    ));
                }
            }
            if current < 3 {
                // Additive idempotent v2->v3 migration: track missing albums without rebuilding
                // the `albums` table or overwriting existing composite `album_key` values.
                conn.execute_batch("BEGIN IMMEDIATE")
                    .map_err(|e| e.to_string())?;
                let inner: Result<(), rusqlite::Error> = (|| {
                    let mut existing_cols: HashSet<String> = HashSet::new();
                    {
                        let mut st = conn.prepare("PRAGMA table_info(albums)")?;
                        let rows = st.query_map([], |r| r.get::<_, String>(1))?;
                        for col in rows.flatten() {
                            existing_cols.insert(col);
                        }
                    }
                    if !existing_cols.contains("is_missing") {
                        conn.execute_batch(
                            "ALTER TABLE albums ADD COLUMN is_missing INTEGER NOT NULL DEFAULT 0;",
                        )?;
                    }
                    if !existing_cols.contains("missing_since") {
                        conn.execute_batch(
                            "ALTER TABLE albums ADD COLUMN missing_since TEXT;",
                        )?;
                    }
                    conn.execute_batch(
                        "CREATE INDEX IF NOT EXISTS idx_albums_is_missing ON albums(is_missing);",
                    )?;
                    conn.execute(
                        "INSERT INTO schema_meta(key, value) VALUES('schema_version', '3')
                         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                        [],
                    )?;
                    Ok(())
                })();
                match inner {
                    Ok(()) => {
                        if let Err(e) = conn.execute_batch("COMMIT") {
                            let _ = conn.execute_batch("ROLLBACK");
                            return Err(e.to_string());
                        }
                    }
                    Err(err) => {
                        let _ = conn.execute_batch("ROLLBACK");
                        return Err(format!("schema migration v2->v3 failed: {err}"));
                    }
                }
            }
        }
        // Covering composite indexes (safe idempotent DDL for both fresh and migrated DBs):
        // 1. `idx_tracks_verdict_rev_album`: turns per-album neutral/indeterminate counts into O(1) index seeks.
        // 2. `idx_tracks_album_agg`: covers per-album aggregate recomputation without reading `raw_result_json`.
        // 3. `idx_tracks_sidebar_cover`: covers `get_sidebar_counts` via compact index-only scan.
        // 4. `idx_albums_is_missing`: speeds up missing-album counts and pruning.
        conn.execute_batch(
            "CREATE INDEX IF NOT EXISTS idx_tracks_verdict_rev_album
                 ON tracks(verdict_class, reviewed, album_id);
             CREATE INDEX IF NOT EXISTS idx_tracks_album_agg
                 ON tracks(album_id, verdict_class, reviewed, sample_rate, bit_depth);
             CREATE INDEX IF NOT EXISTS idx_tracks_sidebar_cover
                 ON tracks(verdict_class, reviewed, md5_status, smart_tags_json);
             CREATE INDEX IF NOT EXISTS idx_albums_is_missing
                 ON albums(is_missing);",
        )
        .map_err(|e| format!("create covering indexes: {e}"))?;
        backfill_v441_smart_tags_locked(&conn)?;
        Ok(())
    }

    #[allow(dead_code)]
    pub fn schema_version(&self) -> i64 {
        let Ok(conn) = self.conn.lock() else {
            return 0;
        };
        current_schema_version_locked(&conn)
    }

    // ── Library roots ────────────────────────────────────────────────────────

    pub fn add_root(&self, folder_path: &str, label: Option<&str>) -> Result<Value, String> {
        let norm = normalize_path(folder_path);
        let key = path_key(&norm);
        if norm.is_empty() || key.is_empty() {
            return Err("Root folder path cannot be empty".to_string());
        }
        let display_label = label
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| basename_of(&norm));
        let now = utc_now_iso();

        let conn = self.conn.lock().map_err(|_| "DB lock poisoned".to_string())?;
        conn.execute_batch("BEGIN IMMEDIATE")
            .map_err(|e| e.to_string())?;
        let res = (|| -> Result<Value, rusqlite::Error> {
            conn.execute(
                "INSERT INTO library_roots(path, path_key, label, added_at, enabled)
                 VALUES(?1, ?2, ?3, ?4, 1)
                 ON CONFLICT(path_key) DO UPDATE SET
                     path = excluded.path,
                     label = excluded.label,
                     enabled = 1",
                params![norm, key, display_label, now],
            )?;
            let row = conn.query_row(
                "SELECT id, path, path_key, label, added_at, last_scanned_at, enabled
                 FROM library_roots WHERE path_key = ?1",
                params![key],
                row_to_root_basic,
            )?;
            Ok(row)
        })();
        match res {
            Ok(val) => {
                if let Err(e) = conn.execute_batch("COMMIT") {
                    let _ = conn.execute_batch("ROLLBACK");
                    return Err(e.to_string());
                }
                Ok(val)
            }
            Err(e) => {
                let _ = conn.execute_batch("ROLLBACK");
                Err(e.to_string())
            }
        }
    }

    pub fn remove_root(&self, root_id: i64, delete_albums: bool) -> Result<bool, String> {
        let conn = self.conn.lock().map_err(|_| "DB lock poisoned".to_string())?;
        conn.execute_batch("BEGIN IMMEDIATE")
            .map_err(|e| e.to_string())?;
        let res = (|| -> Result<usize, rusqlite::Error> {
            if delete_albums {
                conn.execute("DELETE FROM albums WHERE root_id = ?1", params![root_id])?;
            }
            conn.execute("DELETE FROM library_roots WHERE id = ?1", params![root_id])
        })();
        match res {
            Ok(n) => {
                if let Err(e) = conn.execute_batch("COMMIT") {
                    let _ = conn.execute_batch("ROLLBACK");
                    return Err(e.to_string());
                }
                Ok(n > 0)
            }
            Err(e) => {
                let _ = conn.execute_batch("ROLLBACK");
                Err(e.to_string())
            }
        }
    }

    #[allow(dead_code)]
    pub fn remove_album(&self, album_id: i64) -> Result<bool, String> {
        Ok(self.remove_albums(&[album_id])? > 0)
    }

    pub fn remove_albums(&self, album_ids: &[i64]) -> Result<usize, String> {
        if album_ids.is_empty() {
            return Ok(0);
        }
        let conn = self.conn.lock().map_err(|_| "DB lock poisoned".to_string())?;
        conn.execute_batch("BEGIN IMMEDIATE")
            .map_err(|e| e.to_string())?;
        let res = (|| -> Result<usize, rusqlite::Error> {
            let mut total_deleted = 0usize;
            for &aid in album_ids {
                conn.execute("DELETE FROM tracks WHERE album_id = ?1", params![aid])?;
                total_deleted += conn.execute("DELETE FROM albums WHERE id = ?1", params![aid])?;
            }
            Ok(total_deleted)
        })();
        match res {
            Ok(n) => {
                if let Err(e) = conn.execute_batch("COMMIT") {
                    let _ = conn.execute_batch("ROLLBACK");
                    return Err(e.to_string());
                }
                Ok(n)
            }
            Err(e) => {
                let _ = conn.execute_batch("ROLLBACK");
                Err(e.to_string())
            }
        }
    }

    pub fn reconcile_root_missing_albums(
        &self,
        root_id: i64,
        discovered_folder_keys: &HashSet<String>,
    ) -> Result<(usize, usize), String> {
        let now = utc_now_iso();
        let conn = self.conn.lock().map_err(|_| "DB lock poisoned".to_string())?;
        conn.execute_batch("BEGIN IMMEDIATE")
            .map_err(|e| e.to_string())?;
        let res = (|| -> Result<(usize, usize), rusqlite::Error> {
            let rows: Vec<(i64, String, i64)> = {
                let mut st = conn.prepare_cached(
                    "SELECT id, folder_key, is_missing FROM albums WHERE root_id = ?1",
                )?;
                let it = st.query_map(params![root_id], |r| {
                    Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?))
                })?;
                it.flatten().collect()
            };

            let mut newly_marked = 0usize;
            let mut restored = 0usize;
            let mut mark_stmt = conn.prepare_cached(
                "UPDATE albums
                 SET is_missing = 1, missing_since = COALESCE(missing_since, ?1)
                 WHERE id = ?2",
            )?;
            let mut restore_stmt = conn.prepare_cached(
                "UPDATE albums SET is_missing = 0, missing_since = NULL WHERE id = ?1",
            )?;

            for (aid, fkey, is_missing) in rows {
                if discovered_folder_keys.contains(&fkey) {
                    if is_missing != 0 {
                        restore_stmt.execute(params![aid])?;
                        restored += 1;
                    }
                } else if is_missing == 0 {
                    mark_stmt.execute(params![now, aid])?;
                    newly_marked += 1;
                }
            }
            Ok((newly_marked, restored))
        })();
        match res {
            Ok(counts) => {
                if let Err(e) = conn.execute_batch("COMMIT") {
                    let _ = conn.execute_batch("ROLLBACK");
                    return Err(e.to_string());
                }
                Ok(counts)
            }
            Err(e) => {
                let _ = conn.execute_batch("ROLLBACK");
                Err(e.to_string())
            }
        }
    }

    pub fn reconcile_standalone_missing_albums(
        &self,
        missing_folder_keys: &HashSet<String>,
        present_folder_keys: &HashSet<String>,
    ) -> Result<(usize, usize), String> {
        if missing_folder_keys.is_empty() && present_folder_keys.is_empty() {
            return Ok((0, 0));
        }
        let now = utc_now_iso();
        let conn = self.conn.lock().map_err(|_| "DB lock poisoned".to_string())?;
        conn.execute_batch("BEGIN IMMEDIATE")
            .map_err(|e| e.to_string())?;
        let res = (|| -> Result<(usize, usize), rusqlite::Error> {
            let rows: Vec<(i64, String, i64)> = {
                let mut st = conn.prepare_cached(
                    "SELECT id, folder_key, is_missing FROM albums WHERE root_id IS NULL",
                )?;
                let it = st.query_map([], |r| {
                    Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?))
                })?;
                it.flatten().collect()
            };

            let mut newly_marked = 0usize;
            let mut restored = 0usize;
            let mut mark_stmt = conn.prepare_cached(
                "UPDATE albums
                 SET is_missing = 1, missing_since = COALESCE(missing_since, ?1)
                 WHERE id = ?2",
            )?;
            let mut restore_stmt = conn.prepare_cached(
                "UPDATE albums SET is_missing = 0, missing_since = NULL WHERE id = ?1",
            )?;

            for (aid, fkey, is_missing) in rows {
                if present_folder_keys.contains(&fkey) {
                    if is_missing != 0 {
                        restore_stmt.execute(params![aid])?;
                        restored += 1;
                    }
                } else if missing_folder_keys.contains(&fkey) && is_missing == 0 {
                    mark_stmt.execute(params![now, aid])?;
                    newly_marked += 1;
                }
            }
            Ok((newly_marked, restored))
        })();
        match res {
            Ok(counts) => {
                if let Err(e) = conn.execute_batch("COMMIT") {
                    let _ = conn.execute_batch("ROLLBACK");
                    return Err(e.to_string());
                }
                Ok(counts)
            }
            Err(e) => {
                let _ = conn.execute_batch("ROLLBACK");
                Err(e.to_string())
            }
        }
    }

    pub fn prune_missing_albums(&self, root_id: Option<i64>) -> Result<Vec<i64>, String> {
        let conn = self.conn.lock().map_err(|_| "DB lock poisoned".to_string())?;
        conn.execute_batch("BEGIN IMMEDIATE")
            .map_err(|e| e.to_string())?;
        let res = (|| -> Result<Vec<i64>, rusqlite::Error> {
            let ids: Vec<i64> = if let Some(rid) = root_id {
                let mut st = conn.prepare_cached(
                    "SELECT id FROM albums WHERE is_missing = 1 AND root_id = ?1 ORDER BY id ASC",
                )?;
                let rows = st.query_map(params![rid], |r| r.get::<_, i64>(0))?;
                rows.flatten().collect()
            } else {
                let mut st = conn.prepare_cached(
                    "SELECT id FROM albums WHERE is_missing = 1 ORDER BY id ASC",
                )?;
                let rows = st.query_map([], |r| r.get::<_, i64>(0))?;
                rows.flatten().collect()
            };
            for &aid in &ids {
                conn.execute("DELETE FROM tracks WHERE album_id = ?1", params![aid])?;
                conn.execute("DELETE FROM albums WHERE id = ?1", params![aid])?;
            }
            Ok(ids)
        })();
        match res {
            Ok(ids) => {
                if let Err(e) = conn.execute_batch("COMMIT") {
                    let _ = conn.execute_batch("ROLLBACK");
                    return Err(e.to_string());
                }
                Ok(ids)
            }
            Err(e) => {
                let _ = conn.execute_batch("ROLLBACK");
                Err(e.to_string())
            }
        }
    }

    pub fn touch_root_scanned(&self, root_id: i64) -> Result<(), String> {
        let now = utc_now_iso();
        let conn = self.conn.lock().map_err(|_| "DB lock poisoned".to_string())?;
        conn.prepare_cached("UPDATE library_roots SET last_scanned_at = ?1 WHERE id = ?2")
            .and_then(|mut st| st.execute(params![now, root_id]))
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn list_roots(&self) -> Vec<Value> {
        let mut rows: Vec<Value> = {
            let Ok(conn) = self.conn.lock() else {
                return Vec::new();
            };
            let sql = "SELECT
                    r.id, r.path, r.path_key, r.label, r.added_at,
                    r.last_scanned_at, r.enabled,
                    COUNT(DISTINCT a.id) AS album_count,
                    COALESCE(SUM(a.track_count), 0) AS track_count,
                    COALESCE(SUM(a.flagged_count), 0) AS flagged_count
                FROM library_roots r
                LEFT JOIN albums a ON a.root_id = r.id
                GROUP BY r.id
                ORDER BY r.added_at ASC, r.id ASC";
            let Ok(mut stmt) = conn.prepare_cached(sql) else {
                return Vec::new();
            };
            stmt.query_map([], |r| {
                Ok(json!({
                    "id": r.get::<_, i64>(0)?,
                    "path": r.get::<_, String>(1)?,
                    "path_key": r.get::<_, String>(2)?,
                    "label": r.get::<_, String>(3)?,
                    "added_at": r.get::<_, String>(4)?,
                    "last_scanned_at": r.get::<_, Option<String>>(5)?,
                    "enabled": r.get::<_, i64>(6)?,
                    "album_count": r.get::<_, i64>(7)?,
                    "track_count": r.get::<_, i64>(8)?,
                    "flagged_count": r.get::<_, i64>(9)?,
                    "online": false,
                }))
            })
            .map(|it| it.flatten().collect())
            .unwrap_or_default()
        };
        // Probe filesystem/NAS availability strictly OUTSIDE the SQLite lock so
        // offline SMB shares can never stall database queries or freeze the UI.
        for row in &mut rows {
            if let Some(obj) = row.as_object_mut() {
                let p = obj.get("path").and_then(|v| v.as_str()).unwrap_or("");
                obj.insert("online".into(), json!(Path::new(p).is_dir()));
            }
        }
        rows
    }

    // ── Incremental scan planning ────────────────────────────────────────────

    pub fn plan_incremental_scan(
        &self,
        folder_path: &str,
        flac_files: &[String],
        current_engine_version: &str,
        force: bool,
    ) -> IncrementalPlan {
        let fkey = path_key(folder_path);
        let mut current_ordered: Vec<(String, String)> = Vec::with_capacity(flac_files.len());
        let mut current_keys: HashSet<String> = HashSet::with_capacity(flac_files.len());
        for p in flac_files {
            let norm = normalize_path(p);
            let k = path_key(&norm);
            if current_keys.insert(k.clone()) {
                current_ordered.push((k, norm));
            }
        }

        let (album_ver_ok, existing): (bool, HashMap<String, (i64, f64, String)>) = {
            let Ok(conn) = self.conn.lock() else {
                return IncrementalPlan {
                    needs_scan: current_ordered.into_iter().map(|(_, p)| p).collect(),
                    up_to_date: Vec::new(),
                    removed_keys: Vec::new(),
                    album_needs_scan: true,
                };
            };
            let album_rows: Vec<(i64, String)> = conn
                .prepare_cached("SELECT id, engine_version FROM albums WHERE folder_key = ?1")
                .and_then(|mut st| {
                    let rows = st.query_map(params![fkey], |r| Ok((r.get(0)?, r.get(1)?)))?;
                    Ok(rows.flatten().collect())
                })
                .unwrap_or_default();
            let mut map = HashMap::new();
            let ver_ok = if !album_rows.is_empty() {
                if let Ok(mut st) = conn.prepare_cached(
                    "SELECT t.file_key, t.file_size, t.file_mtime, t.engine_version
                     FROM tracks t
                     JOIN albums a ON a.id = t.album_id
                     WHERE a.folder_key = ?1",
                ) {
                    if let Ok(rows) = st.query_map(params![fkey], |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, i64>(1)?,
                            r.get::<_, f64>(2)?,
                            r.get::<_, String>(3)?,
                        ))
                    }) {
                        for row in rows.flatten() {
                            map.insert(row.0, (row.1, row.2, row.3));
                        }
                    }
                }
                album_rows.iter().all(|(_, ver)| ver == current_engine_version)
            } else {
                false
            };
            (ver_ok, map)
        };

        let mut needs_scan = Vec::new();
        let mut up_to_date = Vec::new();
        for (k, fpath) in &current_ordered {
            if force {
                needs_scan.push(fpath.clone());
                continue;
            }
            if let Some(&(db_size, db_mtime, ref db_ver)) = existing.get(k) {
                let (sz_ok, mt_ok) = match file_size_mtime(fpath) {
                    Some((sz, mt)) => (sz == db_size, (mt - db_mtime).abs() <= 1e-3),
                    None => (false, false),
                };
                if sz_ok && mt_ok && db_ver == current_engine_version {
                    up_to_date.push(fpath.clone());
                } else {
                    needs_scan.push(fpath.clone());
                }
            } else {
                needs_scan.push(fpath.clone());
            }
        }

        let removed_keys: Vec<String> = existing
            .keys()
            .filter(|k| !current_keys.contains(*k))
            .cloned()
            .collect();
        let album_needs_scan = !needs_scan.is_empty() || !removed_keys.is_empty() || !album_ver_ok;

        IncrementalPlan {
            needs_scan,
            up_to_date,
            removed_keys,
            album_needs_scan,
        }
    }

    // ── Atomic per-album writes ──────────────────────────────────────────────

    #[allow(clippy::too_many_arguments)]
    pub fn upsert_album_results(
        &self,
        folder_path: &str,
        results: &[Value],
        engine_version: &str,
        root_id: Option<i64>,
        cover_hash: Option<&str>,
        prune_missing: bool,
        read_tags: bool,
    ) -> Result<Value, String> {
        let albums = self.upsert_folder_results(
            folder_path,
            results,
            engine_version,
            root_id,
            prune_missing,
            read_tags,
            |_paths, _allow_sidecar| cover_hash.map(str::to_string),
        )?;
        albums
            .into_iter()
            .next()
            .ok_or_else(|| "No album rows written".to_string())
    }

    /// Atomically upserts all track results discovered in `folder_path`.
    ///
    /// When a flat folder contains tracks tagged with more than one distinct
    /// Vorbis `ALBUM` tag, each album is stored as its own logical `albums` row
    /// (keyed by `album_key = "<folder_key>::album:<norm>"`) with independent
    /// metadata, cover art, and coherence summary instead of collapsing into a
    /// single merged album.
    #[allow(clippy::too_many_arguments)]
    pub fn upsert_folder_results<F>(
        &self,
        folder_path: &str,
        results: &[Value],
        engine_version: &str,
        root_id: Option<i64>,
        prune_missing: bool,
        read_tags: bool,
        mut cover_provider: F,
    ) -> Result<Vec<Value>, String>
    where
        F: FnMut(&[String], bool) -> Option<String>,
    {
        self.upsert_folder_results_with_bundles(
            folder_path,
            results,
            engine_version,
            root_id,
            prune_missing,
            read_tags,
            None,
            None,
            |group_paths, _group_indices, allow_sidecar| cover_provider(group_paths, allow_sidecar),
        )
    }

    /// Single-open variant of `upsert_folder_results` that consumes pre-parsed
    /// `FlacHeaderMetadataBundle`s and pre-persisted `.specz` cache paths directly
    /// without re-opening FLAC files on disk.
    #[allow(clippy::too_many_arguments)]
    pub fn upsert_folder_results_with_bundles<F>(
        &self,
        folder_path: &str,
        results: &[Value],
        engine_version: &str,
        root_id: Option<i64>,
        prune_missing: bool,
        read_tags: bool,
        bundles: Option<&[Option<FlacHeaderMetadataBundle>]>,
        spec_cache_paths: Option<&[Option<String>]>,
        mut cover_provider: F,
    ) -> Result<Vec<Value>, String>
    where
        F: FnMut(&[String], &[usize], bool) -> Option<String>,
    {
        if results.is_empty() {
            return Ok(Vec::new());
        }
        let folder_norm = normalize_path(folder_path);
        let fkey = path_key(&folder_norm);
        let now = utc_now_iso();

        // Gather Vorbis tags and file stats OUTSIDE the DB lock so I/O never blocks UI reads.
        let mut tags_by_key: HashMap<String, TrackDisplayTags> = HashMap::new();
        let mut stats_by_key: HashMap<String, (i64, f64)> = HashMap::new();
        let mut resolved_paths: Vec<(String, String)> = Vec::with_capacity(results.len());

        for (idx, item) in results.iter().enumerate() {
            let raw_path = item
                .get("ruta")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| {
                    let fname = item.get("archivo").and_then(|v| v.as_str()).unwrap_or("");
                    Path::new(&folder_norm)
                        .join(fname)
                        .to_string_lossy()
                        .into_owned()
                });
            let fpath = normalize_path(&raw_path);
            let tkey = path_key(&fpath);
            let pre_bundle = bundles.and_then(|b| b.get(idx)).and_then(|opt| opt.as_ref());
            let mut tag = if read_tags {
                if let Some(bundle) = pre_bundle {
                    track_display_tags_from_vorbis(&bundle.tags, &fpath, &folder_norm)
                } else if Path::new(&fpath).is_file() {
                    read_flac_tags(&fpath)
                } else {
                    fallback_tags_from_path(&fpath, &folder_norm)
                }
            } else {
                fallback_tags_from_path(&fpath, &folder_norm)
            };
            // Honor engine-extracted `meta.album_tag` when file tags were not read from disk.
            if !tag.has_explicit_album_tag {
                if let Some(meta_album) = item
                    .get("meta")
                    .and_then(|m| m.get("album_tag"))
                    .and_then(|v| v.as_str())
                    .or_else(|| item.get("album_tag").and_then(|v| v.as_str()))
                {
                    let trimmed = meta_album.trim();
                    if !trimmed.is_empty() && !trimmed.eq_ignore_ascii_case("unknown album") {
                        tag.album = trimmed.to_string();
                        tag.has_explicit_album_tag = true;
                    }
                }
            }
            let st = file_size_mtime(&fpath).unwrap_or_else(|| {
                (
                    item.get("file_size").and_then(|v| v.as_i64()).unwrap_or(0),
                    item.get("file_mtime").and_then(|v| v.as_f64()).unwrap_or(0.0),
                )
            });
            tags_by_key.insert(tkey.clone(), tag);
            stats_by_key.insert(tkey.clone(), st);
            resolved_paths.push((fpath, tkey));
        }

        // Partition flat folders containing >1 distinct explicit ALBUM tag into clean album groups.
        let mut distinct_explicit_albums: Vec<String> = Vec::new();
        for (_, tkey) in &resolved_paths {
            if let Some(tag) = tags_by_key.get(tkey) {
                if tag.has_explicit_album_tag {
                    let norm_alb = normalize_album_tag(&tag.album);
                    if !norm_alb.is_empty() && !distinct_explicit_albums.contains(&norm_alb) {
                        distinct_explicit_albums.push(norm_alb);
                    }
                }
            }
        }
        let is_split = distinct_explicit_albums.len() > 1;

        struct PreparedGroup {
            album_key: String,
            indices: Vec<usize>,
            inferred_title: String,
            inferred_artist: String,
            inferred_year: String,
            coherence_summary: String,
            cover_hash: Option<String>,
        }

        let mut group_order: Vec<String> = Vec::new();
        let mut group_indices: Vec<Vec<usize>> = Vec::new();
        if !is_split {
            group_order.push(fkey.clone());
            group_indices.push((0..results.len()).collect());
        } else {
            for (idx, (_, tkey)) in resolved_paths.iter().enumerate() {
                let akey = tags_by_key
                    .get(tkey)
                    .filter(|t| t.has_explicit_album_tag)
                    .map(|t| normalize_album_tag(&t.album))
                    .filter(|s| !s.is_empty())
                    .map(|norm| format!("{fkey}::album:{norm}"))
                    .unwrap_or_else(|| format!("{fkey}::untagged"));
                if let Some(pos) = group_order.iter().position(|k| k == &akey) {
                    group_indices[pos].push(idx);
                } else {
                    group_order.push(akey);
                    group_indices.push(vec![idx]);
                }
            }
        }

        let folder_base = basename_of(&folder_norm);
        let mut prepared_groups: Vec<PreparedGroup> = Vec::with_capacity(group_order.len());
        for (akey, idxs) in group_order.into_iter().zip(group_indices) {
            let group_result_refs: Vec<&Value> = idxs.iter().map(|&i| &results[i]).collect();
            let group_paths: Vec<String> = idxs
                .iter()
                .map(|&i| resolved_paths[i].0.clone())
                .collect();

            let mut album_titles: Vec<&str> = Vec::new();
            let mut album_artists: Vec<&str> = Vec::new();
            let mut track_artists: Vec<&str> = Vec::new();
            let mut years: Vec<&str> = Vec::new();
            for &i in &idxs {
                let (_, ref tkey) = resolved_paths[i];
                if let Some(tag) = tags_by_key.get(tkey) {
                    if tag.has_explicit_album_tag
                        && !tag.album.trim().is_empty()
                        && !tag.album.eq_ignore_ascii_case("Unknown Album")
                    {
                        album_titles.push(tag.album.as_str());
                    }
                    if !tag.album_artist.trim().is_empty() {
                        album_artists.push(tag.album_artist.as_str());
                    }
                    if !tag.artist.trim().is_empty() {
                        track_artists.push(tag.artist.as_str());
                    }
                    if !tag.year.trim().is_empty() {
                        years.push(tag.year.as_str());
                    }
                }
            }

            let inferred_title = if let Some(mode_title) = mode_non_empty(&album_titles) {
                mode_title
            } else if akey.ends_with("::untagged") {
                if folder_base.is_empty() {
                    "Untagged Tracks".to_string()
                } else {
                    format!("{folder_base} (Untagged)")
                }
            } else if !folder_base.is_empty() {
                folder_base.clone()
            } else {
                "Unknown Album".to_string()
            };

            let mut unique_album_artists: Vec<&str> = Vec::new();
            for &aa in &album_artists {
                if !unique_album_artists.iter().any(|x| x.eq_ignore_ascii_case(aa)) {
                    unique_album_artists.push(aa);
                }
            }
            let mut unique_track_artists: Vec<&str> = Vec::new();
            for &ta in &track_artists {
                if !unique_track_artists.iter().any(|x| x.eq_ignore_ascii_case(ta)) {
                    unique_track_artists.push(ta);
                }
            }
            let inferred_artist = if unique_album_artists.len() == 1 {
                unique_album_artists[0].to_string()
            } else if unique_album_artists.len() > 2 {
                "Various Artists".to_string()
            } else if let Some(mode_aa) = mode_non_empty(&album_artists) {
                mode_aa
            } else if unique_track_artists.len() > 2 {
                "Various Artists".to_string()
            } else if let Some(mode_ta) = mode_non_empty(&track_artists) {
                mode_ta
            } else {
                "Unknown Artist".to_string()
            };

            let inferred_year = mode_non_empty(&years).unwrap_or_default();
            let coherence_summary = summarize_album_coherence_refs(&group_result_refs);
            let group_cover = cover_provider(&group_paths, &idxs, !is_split);

            prepared_groups.push(PreparedGroup {
                album_key: akey,
                indices: idxs,
                inferred_title,
                inferred_artist,
                inferred_year,
                coherence_summary,
                cover_hash: group_cover,
            });
        }

        let conn = self.conn.lock().map_err(|_| "DB lock poisoned".to_string())?;
        conn.execute_batch("BEGIN IMMEDIATE")
            .map_err(|e| e.to_string())?;

        let tx_res = (|| -> Result<Vec<Value>, rusqlite::Error> {
            // Preserve existing review state across the entire folder so splitting a
            // previously merged flat folder never loses reviewed flags or notes.
            let mut existing_reviews: HashMap<String, (i64, String, Option<String>)> =
                HashMap::new();
            {
                let mut st = conn.prepare_cached(
                    "SELECT t.file_key, t.reviewed, t.reviewed_note, t.reviewed_at
                     FROM tracks t
                     JOIN albums a ON a.id = t.album_id
                     WHERE a.folder_key = ?1",
                )?;
                let rows = st.query_map(params![fkey], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, Option<String>>(3)?,
                    ))
                })?;
                for row in rows.flatten() {
                    existing_reviews.insert(row.0, (row.1, row.2, row.3));
                }
            }

            let existing_folder_root_id: Option<i64> = conn
                .prepare_cached(
                    "SELECT root_id FROM albums WHERE folder_key = ?1 AND root_id IS NOT NULL LIMIT 1",
                )?
                .query_row(params![fkey], |r| r.get(0))
                .ok()
                .flatten();

            let mut active_album_keys: Vec<String> = Vec::with_capacity(prepared_groups.len());
            let mut album_vals: Vec<Value> = Vec::with_capacity(prepared_groups.len());

            for group in &prepared_groups {
                active_album_keys.push(group.album_key.clone());
                let existing_album: Option<(i64, Option<i64>, Option<String>)> = conn
                    .prepare_cached(
                        "SELECT id, root_id, cover_hash FROM albums WHERE album_key = ?1",
                    )?
                    .query_row(params![group.album_key], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                    .ok();

                let effective_root_id = root_id
                    .or_else(|| existing_album.as_ref().and_then(|e| e.1))
                    .or(existing_folder_root_id);
                let effective_cover: Option<String> = group
                    .cover_hash
                    .clone()
                    .or_else(|| existing_album.as_ref().and_then(|e| e.2.clone()));

                let album_id = if let Some((aid, _, _)) = existing_album {
                    conn.prepare_cached(
                        "UPDATE albums SET
                            root_id = ?1, folder_path = ?2, folder_key = ?3, title = ?4,
                            artist = ?5, year = ?6, cover_hash = ?7, coherence_summary = ?8,
                            engine_version = ?9, updated_at = ?10,
                            is_missing = 0, missing_since = NULL
                         WHERE id = ?11",
                    )?
                    .execute(params![
                        effective_root_id,
                        folder_norm,
                        fkey,
                        group.inferred_title,
                        group.inferred_artist,
                        group.inferred_year,
                        effective_cover,
                        group.coherence_summary,
                        engine_version,
                        now,
                        aid
                    ])?;
                    aid
                } else {
                    conn.prepare_cached(
                        "INSERT INTO albums(
                            root_id, folder_path, folder_key, album_key, title, artist, year,
                            cover_hash, coherence_summary, engine_version, updated_at,
                            is_missing, missing_since
                         ) VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, 0, NULL)",
                    )?
                    .execute(params![
                        effective_root_id,
                        folder_norm,
                        fkey,
                        group.album_key,
                        group.inferred_title,
                        group.inferred_artist,
                        group.inferred_year,
                        effective_cover,
                        group.coherence_summary,
                        engine_version,
                        now
                    ])?;
                    conn.last_insert_rowid()
                };

                let mut seen_keys: Vec<String> = Vec::with_capacity(group.indices.len());
                {
                    let mut track_upsert_stmt = conn.prepare_cached(
                        "INSERT INTO tracks(
                            album_id, file_path, file_key, filename, track_number,
                            disc_number, title, artist, file_size, file_mtime,
                            engine_version, verdict, verdict_class, score, bit_depth,
                            sample_rate, dr, ceiling_hz, md5_status, accuraterip_json,
                            primary_finding, finding_codes_json, smart_tags_json,
                            evidence_json, raw_result_json, spec_cache_path,
                            reviewed, reviewed_note, reviewed_at, updated_at
                        ) VALUES(
                            ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15,
                            ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25, ?26, ?27, ?28, ?29, ?30
                        )
                        ON CONFLICT(file_key) DO UPDATE SET
                            album_id = excluded.album_id,
                            file_path = excluded.file_path,
                            filename = excluded.filename,
                            track_number = excluded.track_number,
                            disc_number = excluded.disc_number,
                            title = excluded.title,
                            artist = excluded.artist,
                            file_size = excluded.file_size,
                            file_mtime = excluded.file_mtime,
                            engine_version = excluded.engine_version,
                            verdict = excluded.verdict,
                            verdict_class = excluded.verdict_class,
                            score = excluded.score,
                            bit_depth = excluded.bit_depth,
                            sample_rate = excluded.sample_rate,
                            dr = excluded.dr,
                            ceiling_hz = excluded.ceiling_hz,
                            md5_status = excluded.md5_status,
                            accuraterip_json = excluded.accuraterip_json,
                            primary_finding = excluded.primary_finding,
                            finding_codes_json = excluded.finding_codes_json,
                            smart_tags_json = excluded.smart_tags_json,
                            evidence_json = excluded.evidence_json,
                            raw_result_json = excluded.raw_result_json,
                            spec_cache_path = COALESCE(
                                excluded.spec_cache_path,
                                CASE
                                    WHEN tracks.file_size = excluded.file_size
                                         AND ABS(tracks.file_mtime - excluded.file_mtime) <= 1e-3
                                    THEN tracks.spec_cache_path
                                    ELSE NULL
                                END
                            ),
                            reviewed = excluded.reviewed,
                            reviewed_note = excluded.reviewed_note,
                            reviewed_at = excluded.reviewed_at,
                            updated_at = excluded.updated_at",
                    )?;
                    for &idx in &group.indices {
                        let item = &results[idx];
                        let (fpath, tkey) = &resolved_paths[idx];
                        seen_keys.push(tkey.clone());

                        let fname = item
                            .get("archivo")
                            .and_then(|v| v.as_str())
                            .filter(|s| !s.is_empty())
                            .map(str::to_string)
                            .unwrap_or_else(|| basename_of(fpath));
                        let tag = tags_by_key.get(tkey);
                        let (file_size, file_mtime) =
                            stats_by_key.get(tkey).copied().unwrap_or((0, 0.0));

                        let (verdict, verdict_class) = classify_verdict(item);
                        let score_pct = normalize_score_pct(item.get("score"));
                        let meta = item.get("meta");
                        let spectrum = item.get("esp");
                        let md5 = item.get("md5");
                        let bit_depth = meta
                            .and_then(|m| m.get("bits_per_sample"))
                            .and_then(|v| v.as_i64());
                        let sample_rate = meta
                            .and_then(|m| m.get("sample_rate"))
                            .and_then(|v| v.as_i64());
                        let dr_val = item.get("dr").and_then(|v| v.as_f64());
                        let ceiling_hz = spectrum
                            .and_then(|s| s.get("techo_hz"))
                            .and_then(|v| v.as_f64());
                        let md5_status = md5
                            .and_then(|m| m.get("estado"))
                            .and_then(|v| v.as_str())
                            .unwrap_or("");
                        let ar_json = item
                            .get("accuraterip")
                            .filter(|v| !v.is_null())
                            .and_then(|v| serde_json::to_string(v).ok());
                        let finding_codes = extract_finding_codes(item);
                        let smart_tags = derive_smart_tags(item, &finding_codes, verdict_class);
                        let primary_finding =
                            derive_primary_finding(item, &finding_codes, &verdict, verdict_class);
                        let evidence_items = build_evidence_items(item);
                        let spec_cache = spec_cache_paths
                            .and_then(|list| list.get(idx))
                            .and_then(|opt| opt.as_deref())
                            .filter(|s| !s.is_empty())
                            .map(str::to_string)
                            .or_else(|| {
                                spectrum
                                    .and_then(|s| s.get("espectrograma"))
                                    .and_then(|v| v.as_str())
                                    .filter(|s| !s.is_empty())
                                    .map(str::to_string)
                            });

                        let (reviewed, reviewed_note, reviewed_at) =
                            if verdict == "GENUINE LOSSLESS" {
                                (0i64, String::new(), None)
                            } else {
                                existing_reviews
                                    .get(tkey)
                                    .cloned()
                                    .unwrap_or((0, String::new(), None))
                            };

                        let title_val = tag
                            .map(|t| t.title.as_str())
                            .filter(|s| !s.is_empty())
                            .map(str::to_string)
                            .unwrap_or_else(|| clean_title_from_filename(&fname));
                        let artist_val = tag
                            .map(|t| t.artist.as_str())
                            .filter(|s| !s.is_empty())
                            .unwrap_or(group.inferred_artist.as_str());
                        let track_num = tag.map(|t| t.track_number.as_str()).unwrap_or("");
                        let disc_num = tag.map(|t| t.disc_number.as_str()).unwrap_or("");

                        let fc_json = if finding_codes.is_empty() {
                            "[]".to_string()
                        } else {
                            serde_json::to_string(&finding_codes).unwrap_or_else(|_| "[]".into())
                        };
                        let st_json = if smart_tags.is_empty() {
                            "[]".to_string()
                        } else {
                            serde_json::to_string(&smart_tags).unwrap_or_else(|_| "[]".into())
                        };
                        let ev_json = if evidence_items.is_empty() {
                            "[]".to_string()
                        } else {
                            serde_json::to_string(&evidence_items).unwrap_or_else(|_| "[]".into())
                        };
                        let raw_json = serde_json::to_string(item).unwrap_or_else(|_| "{}".into());

                        track_upsert_stmt.execute(params![
                            album_id,
                            fpath,
                            tkey,
                            fname,
                            track_num,
                            disc_num,
                            title_val,
                            artist_val,
                            file_size,
                            file_mtime,
                            engine_version,
                            verdict,
                            verdict_class,
                            score_pct,
                            bit_depth,
                            sample_rate,
                            dr_val,
                            ceiling_hz,
                            md5_status,
                            ar_json,
                            primary_finding,
                            fc_json,
                            st_json,
                            ev_json,
                            raw_json,
                            spec_cache,
                            reviewed,
                            reviewed_note,
                            reviewed_at,
                            now,
                        ])?;
                    }
                }

                if prune_missing && !seen_keys.is_empty() {
                    let placeholders = vec!["?"; seen_keys.len()].join(",");
                    let sql = format!(
                        "DELETE FROM tracks WHERE album_id = ? AND file_key NOT IN ({placeholders})"
                    );
                    let mut sql_params: Vec<SqlValue> = Vec::with_capacity(seen_keys.len() + 1);
                    sql_params.push(SqlValue::Integer(album_id));
                    for k in &seen_keys {
                        sql_params.push(SqlValue::Text(k.clone()));
                    }
                    conn.execute(&sql, params_from_iter(sql_params))?;
                }

                let ind_count = recompute_album_aggregates_locked(&conn, album_id)?;
                let alb_row = conn
                    .prepare_cached(
                        "SELECT a.id, a.root_id, a.folder_path, a.folder_key, a.title, a.artist, a.year,
                                a.cover_hash, a.track_count, a.flagged_count, a.suspicious_count,
                                a.reviewed_count, a.sample_rate, a.bit_depth, a.coherence_summary,
                                a.engine_version, a.updated_at, r.label, ?2,
                                a.is_missing, a.missing_since
                         FROM albums a
                         LEFT JOIN library_roots r ON r.id = a.root_id
                         WHERE a.id = ?1",
                    )?
                    .query_row(params![album_id, ind_count], row_to_album_json)?;
                album_vals.push(alb_row);
            }

            if prune_missing && !active_album_keys.is_empty() {
                let placeholders = vec!["?"; active_album_keys.len()].join(",");
                let sql = format!(
                    "DELETE FROM albums WHERE folder_key = ? AND album_key NOT IN ({placeholders})"
                );
                let mut sql_params: Vec<SqlValue> = Vec::with_capacity(active_album_keys.len() + 1);
                sql_params.push(SqlValue::Text(fkey.clone()));
                for k in &active_album_keys {
                    sql_params.push(SqlValue::Text(k.clone()));
                }
                conn.execute(&sql, params_from_iter(sql_params))?;
            } else if is_split {
                // Even during non-pruning Quick Drop promotion, clean up any empty legacy
                // single-row album whose tracks all migrated into split `::album:*` rows.
                conn.prepare_cached(
                    "DELETE FROM albums
                     WHERE folder_key = ?1
                       AND album_key = ?1
                       AND NOT EXISTS (SELECT 1 FROM tracks t WHERE t.album_id = albums.id)",
                )?
                .execute(params![fkey])?;
            }

            Ok(album_vals)
        })();

        match tx_res {
            Ok(vals) => {
                if let Err(e) = conn.execute_batch("COMMIT") {
                    let _ = conn.execute_batch("ROLLBACK");
                    return Err(e.to_string());
                }
                Ok(vals)
            }
            Err(e) => {
                let _ = conn.execute_batch("ROLLBACK");
                Err(e.to_string())
            }
        }
    }

    pub fn update_track_spec_cache(&self, track_id: i64, spec_cache_path: Option<&str>) -> bool {
        let clean = spec_cache_path
            .map(normalize_path)
            .filter(|s| !s.is_empty());
        let Ok(conn) = self.conn.lock() else {
            return false;
        };
        conn.prepare_cached("UPDATE tracks SET spec_cache_path = ?1 WHERE id = ?2")
            .and_then(|mut st| st.execute(params![clean, track_id]))
            .map(|n| n > 0)
            .unwrap_or(false)
    }

    /// Batch-updates `spec_cache_path` for multiple tracks inside a single SQLite
    /// WAL transaction using a cached prepared statement.
    pub fn batch_update_track_spec_cache(&self, updates: &[(i64, String)]) -> usize {
        if updates.is_empty() {
            return 0;
        }
        let Ok(conn) = self.conn.lock() else {
            return 0;
        };
        if conn.execute_batch("BEGIN IMMEDIATE").is_err() {
            return 0;
        }
        let res = (|| -> Result<usize, rusqlite::Error> {
            let mut stmt =
                conn.prepare_cached("UPDATE tracks SET spec_cache_path = ?1 WHERE id = ?2")?;
            let mut updated = 0usize;
            for (tid, path) in updates {
                let clean = normalize_path(path);
                if clean.is_empty() {
                    continue;
                }
                updated += stmt.execute(params![clean, tid])?;
            }
            Ok(updated)
        })();
        match res {
            Ok(count) => {
                if conn.execute_batch("COMMIT").is_err() {
                    let _ = conn.execute_batch("ROLLBACK");
                    return 0;
                }
                count
            }
            Err(_) => {
                let _ = conn.execute_batch("ROLLBACK");
                0
            }
        }
    }

    /// Returns stored track records (with parsed `raw_result` JSON) for an album
    /// ordered by disc/track number so PDF reports can be generated instantly
    /// without re-scanning audio files.
    #[allow(clippy::type_complexity)]
    pub fn get_album_raw_results(
        &self,
        album_id: i64,
    ) -> Vec<(i64, String, Option<String>, Option<i64>, Option<f64>, Value)> {
        let Ok(conn) = self.conn.lock() else {
            return Vec::new();
        };
        let Ok(mut stmt) = conn.prepare_cached(
            "SELECT id, file_path, spec_cache_path, file_size, file_mtime, raw_result_json
             FROM tracks
             WHERE album_id = ?1
             ORDER BY COALESCE(CAST(NULLIF(disc_number, '') AS INTEGER), 1) ASC,
                      COALESCE(CAST(NULLIF(track_number, '') AS INTEGER), 999999) ASC,
                      filename COLLATE NOCASE ASC",
        ) else {
            return Vec::new();
        };
        let rows = match stmt.query_map(params![album_id], |row| {
            let tid: i64 = row.get(0)?;
            let fpath: String = row.get(1)?;
            let spec_p: Option<String> = row.get(2)?;
            let fsize: Option<i64> = row.get(3)?;
            let fmtime: Option<f64> = row.get(4)?;
            let raw_str: Option<String> = row.get(5)?;
            Ok((tid, fpath, spec_p, fsize, fmtime, raw_str))
        }) {
            Ok(r) => r,
            Err(_) => return Vec::new(),
        };
        let mut out = Vec::new();
        for (idx, item) in rows.flatten().enumerate() {
            let (tid, fpath, spec_p, fsize, fmtime, raw_str) = item;
            let Some(s) = raw_str else {
                continue;
            };
            let Ok(mut val) = serde_json::from_str::<Value>(&s) else {
                continue;
            };
            if let Some(obj) = val.as_object_mut() {
                obj.insert("indice_original".into(), json!(idx));
                if obj.get("ruta").and_then(|v| v.as_str()).is_none_or(|r| r.is_empty()) {
                    obj.insert("ruta".into(), json!(fpath));
                }
            }
            out.push((tid, fpath, spec_p, fsize, fmtime, val));
        }
        out
    }

    pub fn set_track_reviewed(&self, track_id: i64, reviewed: bool, note: &str) -> Option<Value> {
        let now = if reviewed { Some(utc_now_iso()) } else { None };
        let conn = self.conn.lock().ok()?;
        conn.execute_batch("BEGIN IMMEDIATE").ok()?;
        let res = (|| -> Result<Option<Value>, rusqlite::Error> {
            let aid: Option<i64> = conn
                .prepare_cached("SELECT album_id FROM tracks WHERE id = ?1")?
                .query_row(params![track_id], |r| r.get(0))
                .ok();
            let Some(album_id) = aid else {
                return Ok(None);
            };
            conn.prepare_cached(
                "UPDATE tracks SET reviewed = ?1, reviewed_note = ?2, reviewed_at = ?3 WHERE id = ?4",
            )?
            .execute(params![if reviewed { 1i64 } else { 0i64 }, note.trim(), now, track_id])?;
            let _ = recompute_album_aggregates_locked(&conn, album_id)?;
            let tr = conn
                .prepare_cached(
                    "SELECT
                        t.id, t.album_id, t.file_path, t.file_key, t.filename,
                        t.track_number, t.disc_number, t.title, t.artist,
                        t.file_size, t.file_mtime, t.engine_version, t.verdict,
                        t.verdict_class, t.score, t.bit_depth, t.sample_rate, t.dr,
                        t.ceiling_hz, t.md5_status, t.accuraterip_json,
                        t.primary_finding, t.finding_codes_json, t.smart_tags_json,
                        t.evidence_json, t.spec_cache_path, t.reviewed,
                        t.reviewed_note, t.reviewed_at, t.updated_at,
                        a.title, a.artist, a.year, a.cover_hash, a.coherence_summary,
                        NULL,
                        CASE
                            WHEN LOWER(t.filename) LIKE '%.flac' THEN 'FLAC'
                            WHEN LOWER(t.filename) LIKE '%.wav' THEN 'WAV'
                            WHEN LOWER(t.filename) LIKE '%.aiff' OR LOWER(t.filename) LIKE '%.aif' THEN 'AIFF'
                            WHEN LOWER(t.filename) LIKE '%.wv' THEN 'WavPack'
                            ELSE COALESCE(json_extract(t.raw_result_json, '$.meta.format'), '')
                        END,
                        CASE
                            WHEN t.bit_depth = 32 AND LOWER(t.filename) NOT LIKE '%.flac'
                            THEN COALESCE(json_extract(t.raw_result_json, '$.meta.is_float_pcm'), 0)
                            ELSE 0
                        END,
                        ''
                     FROM tracks t
                     JOIN albums a ON a.id = t.album_id
                     WHERE t.id = ?1",
                )?
                .query_row(params![track_id], |r| row_to_track_json(r, false))?;
            Ok(Some(tr))
        })();
        match res {
            Ok(v) => {
                if conn.execute_batch("COMMIT").is_err() {
                    let _ = conn.execute_batch("ROLLBACK");
                    return None;
                }
                v
            }
            Err(_) => {
                let _ = conn.execute_batch("ROLLBACK");
                None
            }
        }
    }

    pub fn set_tracks_reviewed(&self, track_ids: &[i64], reviewed: bool, note: Option<&str>) -> Value {
        let mut clean_ids: Vec<i64> = Vec::with_capacity(track_ids.len());
        let mut seen_ids: HashSet<i64> = HashSet::with_capacity(track_ids.len());
        for &id in track_ids {
            if id > 0 && seen_ids.insert(id) {
                clean_ids.push(id);
            }
        }
        if clean_ids.is_empty() {
            return json!({
                "ok": true,
                "updated": 0,
                "tracks": [],
                "counts": self.get_sidebar_counts(),
            });
        }

        let now = if reviewed { Some(utc_now_iso()) } else { None };
        let rev_flag = if reviewed { 1i64 } else { 0i64 };
        let trimmed_note = note.map(str::trim);

        let tx_outcome: Result<(usize, Vec<Value>), String> = {
            let Ok(conn) = self.conn.lock() else {
                return json!({ "ok": false, "error": "DB lock poisoned" });
            };
            if let Err(e) = conn.execute_batch("BEGIN IMMEDIATE") {
                return json!({ "ok": false, "error": e.to_string() });
            }
            let res = (|| -> Result<(usize, Vec<Value>), rusqlite::Error> {
                let mut affected_albums: Vec<i64> = Vec::new();
                let mut seen_albums: HashSet<i64> = HashSet::new();
                let mut updated_ids: Vec<i64> = Vec::with_capacity(clean_ids.len());
                let mut updated = 0usize;

                let mut aid_stmt =
                    conn.prepare_cached("SELECT album_id FROM tracks WHERE id = ?1")?;

                for &tid in &clean_ids {
                    let aid: Option<i64> = aid_stmt.query_row(params![tid], |r| r.get(0)).ok();
                    let Some(album_id) = aid else {
                        continue;
                    };
                    if seen_albums.insert(album_id) {
                        affected_albums.push(album_id);
                    }
                    let changed = if let Some(n) = trimmed_note {
                        conn.prepare_cached(
                            "UPDATE tracks SET reviewed = ?1, reviewed_note = ?2, reviewed_at = ?3 WHERE id = ?4",
                        )?
                        .execute(params![rev_flag, n, now, tid])?
                    } else {
                        conn.prepare_cached(
                            "UPDATE tracks SET reviewed = ?1, reviewed_at = ?2 WHERE id = ?3",
                        )?
                        .execute(params![rev_flag, now, tid])?
                    };
                    if changed > 0 {
                        updated += changed;
                        updated_ids.push(tid);
                    }
                }

                for aid in affected_albums {
                    let _ = recompute_album_aggregates_locked(&conn, aid)?;
                }

                let mut track_stmt = conn.prepare_cached(
                    "SELECT
                        t.id, t.album_id, t.file_path, t.file_key, t.filename,
                        t.track_number, t.disc_number, t.title, t.artist,
                        t.file_size, t.file_mtime, t.engine_version, t.verdict,
                        t.verdict_class, t.score, t.bit_depth, t.sample_rate, t.dr,
                        t.ceiling_hz, t.md5_status, t.accuraterip_json,
                        t.primary_finding, t.finding_codes_json, t.smart_tags_json,
                        t.evidence_json, t.spec_cache_path, t.reviewed,
                        t.reviewed_note, t.reviewed_at, t.updated_at,
                        a.title, a.artist, a.year, a.cover_hash, a.coherence_summary,
                        NULL,
                        CASE
                            WHEN LOWER(t.filename) LIKE '%.flac' THEN 'FLAC'
                            WHEN LOWER(t.filename) LIKE '%.wav' THEN 'WAV'
                            WHEN LOWER(t.filename) LIKE '%.aiff' OR LOWER(t.filename) LIKE '%.aif' THEN 'AIFF'
                            WHEN LOWER(t.filename) LIKE '%.wv' THEN 'WavPack'
                            ELSE COALESCE(json_extract(t.raw_result_json, '$.meta.format'), '')
                        END,
                        CASE
                            WHEN t.bit_depth = 32 AND LOWER(t.filename) NOT LIKE '%.flac'
                            THEN COALESCE(json_extract(t.raw_result_json, '$.meta.is_float_pcm'), 0)
                            ELSE 0
                        END,
                        ''
                     FROM tracks t
                     JOIN albums a ON a.id = t.album_id
                     WHERE t.id = ?1",
                )?;
                let mut tracks = Vec::with_capacity(updated_ids.len());
                for tid in updated_ids {
                    if let Ok(tr) =
                        track_stmt.query_row(params![tid], |r| row_to_track_json(r, false))
                    {
                        tracks.push(tr);
                    }
                }
                Ok((updated, tracks))
            })();

            match res {
                Ok((updated, tracks)) => match conn.execute_batch("COMMIT") {
                    Ok(()) => Ok((updated, tracks)),
                    Err(e) => {
                        let _ = conn.execute_batch("ROLLBACK");
                        Err(e.to_string())
                    }
                },
                Err(e) => {
                    let _ = conn.execute_batch("ROLLBACK");
                    Err(e.to_string())
                }
            }
        };

        match tx_outcome {
            Ok((updated, tracks)) => json!({
                "ok": true,
                "updated": updated,
                "tracks": tracks,
                "counts": self.get_sidebar_counts(),
            }),
            Err(err) => json!({
                "ok": false,
                "error": err,
            }),
        }
    }

    // ── Engine version coherence ─────────────────────────────────────────────

    pub fn count_outdated_albums(&self, current_engine_version: &str) -> Value {
        let Ok(conn) = self.conn.lock() else {
            return json!({"total_outdated": 0, "flagged_outdated": 0, "versions": []});
        };
        let (total_out, flagged_out) = conn
            .prepare_cached(
                "SELECT
                    COUNT(*),
                    COALESCE(SUM(CASE WHEN flagged_count > 0 OR suspicious_count > 0 THEN 1 ELSE 0 END), 0)
                 FROM albums WHERE engine_version != ?1",
            )
            .and_then(|mut st| {
                st.query_row(params![current_engine_version], |r| {
                    Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))
                })
            })
            .unwrap_or((0, 0));
        let versions: Vec<String> = conn
            .prepare_cached(
                "SELECT DISTINCT engine_version FROM albums
                 WHERE engine_version != '' AND engine_version != ?1
                 ORDER BY engine_version ASC",
            )
            .and_then(|mut st| {
                let rows = st.query_map(params![current_engine_version], |r| r.get::<_, String>(0))?;
                Ok(rows.flatten().collect())
            })
            .unwrap_or_default();
        json!({
            "total_outdated": total_out,
            "flagged_outdated": flagged_out,
            "versions": versions,
        })
    }

    pub fn list_outdated_albums(&self, current_engine_version: &str, flagged_only: bool) -> Vec<Value> {
        let Ok(conn) = self.conn.lock() else {
            return Vec::new();
        };
        let mut where_sql = "a.engine_version != ?1".to_string();
        if flagged_only {
            where_sql.push_str(" AND (a.flagged_count > 0 OR a.suspicious_count > 0)");
        }
        let sql = format!(
            "SELECT a.id, a.root_id, a.folder_path, a.folder_key, a.title, a.artist, a.year,
                    a.cover_hash, a.track_count, a.flagged_count, a.suspicious_count,
                    a.reviewed_count, a.sample_rate, a.bit_depth, a.coherence_summary,
                    a.engine_version, a.updated_at, r.label,
                    COALESCE(ind.cnt, 0),
                    a.is_missing, a.missing_since
             FROM albums a
             LEFT JOIN library_roots r ON r.id = a.root_id
             LEFT JOIN (
                 SELECT album_id, COUNT(*) AS cnt
                 FROM tracks
                 WHERE verdict_class = 'neutral' AND reviewed = 0
                 GROUP BY album_id
             ) ind ON ind.album_id = a.id
             WHERE {where_sql}
             ORDER BY a.flagged_count DESC, a.title COLLATE NOCASE ASC"
        );
        conn.prepare_cached(&sql)
            .and_then(|mut st| {
                let rows = st.query_map(params![current_engine_version], row_to_album_json)?;
                Ok(rows.flatten().collect())
            })
            .unwrap_or_default()
    }

    // ── Queries & global filters ─────────────────────────────────────────────

    pub fn get_sidebar_counts(&self) -> Value {
        let Ok(conn) = self.conn.lock() else {
            return json!({});
        };
        let (album_count, missing_albums): (i64, i64) = conn
            .prepare_cached(
                "SELECT COUNT(*), COALESCE(SUM(CASE WHEN is_missing != 0 THEN 1 ELSE 0 END), 0)
                 FROM albums",
            )
            .and_then(|mut st| st.query_row([], |r| Ok((r.get(0)?, r.get(1)?))))
            .unwrap_or((0, 0));
        let agg = conn
            .prepare_cached(
                "SELECT
                    COUNT(*),
                    COALESCE(SUM(CASE WHEN verdict_class = 'ok' THEN 1 ELSE 0 END), 0),
                    COALESCE(SUM(CASE WHEN verdict_class = 'warn' AND reviewed = 0 THEN 1 ELSE 0 END), 0),
                    COALESCE(SUM(CASE WHEN verdict_class = 'bad' AND reviewed = 0 THEN 1 ELSE 0 END), 0),
                    COALESCE(SUM(CASE WHEN verdict_class IN ('bad', 'warn') AND reviewed = 0 THEN 1 ELSE 0 END), 0),
                    COALESCE(SUM(CASE WHEN reviewed = 1 THEN 1 ELSE 0 END), 0),
                    COALESCE(SUM(CASE WHEN smart_tags_json LIKE '%\"corrupt_md5\"%' THEN 1 ELSE 0 END), 0),
                    COALESCE(SUM(CASE WHEN smart_tags_json LIKE '%\"lossy\"%' THEN 1 ELSE 0 END), 0),
                    COALESCE(SUM(CASE WHEN smart_tags_json LIKE '%\"hires_upscaled\"%' THEN 1 ELSE 0 END), 0),
                    COALESCE(SUM(CASE WHEN smart_tags_json LIKE '%\"fake_24bit\"%' THEN 1 ELSE 0 END), 0),
                    COALESCE(SUM(CASE WHEN smart_tags_json LIKE '%\"ai_neural\"%' THEN 1 ELSE 0 END), 0),
                    COALESCE(SUM(CASE WHEN smart_tags_json LIKE '%\"nonstandard_wrapper\"%' THEN 1 ELSE 0 END), 0)
                 FROM tracks",
            )
            .and_then(|mut st| {
                st.query_row([], |r| {
                    Ok(json!({
                        "albums": album_count,
                        "missing_albums": missing_albums,
                        "tracks": r.get::<_, i64>(0)?,
                        "genuine": r.get::<_, i64>(1)?,
                        "suspicious": r.get::<_, i64>(2)?,
                        "flagged": r.get::<_, i64>(3)?,
                        "needs_review": r.get::<_, i64>(4)?,
                        "reviewed": r.get::<_, i64>(5)?,
                        "corrupt_md5": r.get::<_, i64>(6)?,
                        "lossy": r.get::<_, i64>(7)?,
                        "hires_upscaled": r.get::<_, i64>(8)?,
                        "fake_24bit": r.get::<_, i64>(9)?,
                        "ai_neural": r.get::<_, i64>(10)?,
                        "nonstandard_wrapper": r.get::<_, i64>(11)?,
                    }))
                })
            });
        agg.unwrap_or_else(|_| {
            json!({
                "albums": album_count, "missing_albums": missing_albums,
                "tracks": 0, "genuine": 0, "suspicious": 0,
                "flagged": 0, "needs_review": 0, "reviewed": 0, "corrupt_md5": 0,
                "lossy": 0, "hires_upscaled": 0, "fake_24bit": 0, "ai_neural": 0,
                "nonstandard_wrapper": 0
            })
        })
    }

    pub fn get_album(&self, album_id: i64) -> Option<Value> {
        let conn = self.conn.lock().ok()?;
        let mut stmt = conn
            .prepare_cached(
                "SELECT a.id, a.root_id, a.folder_path, a.folder_key, a.title, a.artist, a.year,
                        a.cover_hash, a.track_count, a.flagged_count, a.suspicious_count,
                        a.reviewed_count, a.sample_rate, a.bit_depth, a.coherence_summary,
                        a.engine_version, a.updated_at, r.label,
                        (SELECT COUNT(*) FROM tracks t
                         WHERE t.verdict_class = 'neutral' AND t.reviewed = 0 AND t.album_id = a.id),
                        a.is_missing, a.missing_since
                 FROM albums a
                 LEFT JOIN library_roots r ON r.id = a.root_id
                 WHERE a.id = ?1",
            )
            .ok()?;
        stmt.query_row(params![album_id], row_to_album_json).ok()
    }

    pub fn query_albums(
        &self,
        root_id: Option<i64>,
        verdict_pill: &str,
        search: &str,
        sort_by: &str,
        sort_desc: bool,
    ) -> Vec<Value> {
        self.query_albums_limited(root_id, verdict_pill, search, sort_by, sort_desc, None)
    }

    fn query_albums_limited(
        &self,
        root_id: Option<i64>,
        verdict_pill: &str,
        search: &str,
        sort_by: &str,
        sort_desc: bool,
        limit: Option<i64>,
    ) -> Vec<Value> {
        let mut clauses: Vec<String> = Vec::new();
        let mut sql_params: Vec<SqlValue> = Vec::new();
        if let Some(rid) = root_id {
            clauses.push("a.root_id = ?".to_string());
            sql_params.push(SqlValue::Integer(rid));
        }
        match verdict_pill {
            "ok" => clauses.push("a.flagged_count = 0 AND a.suspicious_count = 0".to_string()),
            "warn" => clauses.push("a.flagged_count = 0 AND a.suspicious_count > 0".to_string()),
            "bad" => clauses.push("a.flagged_count > 0".to_string()),
            _ => {}
        }
        let q = search.trim();
        if !q.is_empty() {
            let like = format!("%{q}%");
            clauses.push(
                "(a.title LIKE ? COLLATE NOCASE OR a.artist LIKE ? COLLATE NOCASE \
                  OR a.folder_path LIKE ? COLLATE NOCASE \
                  OR EXISTS (SELECT 1 FROM tracks t WHERE t.album_id = a.id \
                             AND (t.title LIKE ? COLLATE NOCASE OR t.artist LIKE ? COLLATE NOCASE)))"
                    .to_string(),
            );
            sql_params.push(SqlValue::Text(like.clone()));
            sql_params.push(SqlValue::Text(like.clone()));
            sql_params.push(SqlValue::Text(like.clone()));
            sql_params.push(SqlValue::Text(like.clone()));
            sql_params.push(SqlValue::Text(like));
        }

        let dir = if sort_desc { "DESC" } else { "ASC" };
        let order_sql = match sort_by.to_ascii_lowercase().as_str() {
            "title" => format!("a.title COLLATE NOCASE {dir}, a.artist COLLATE NOCASE ASC"),
            "flagged" => format!(
                "a.flagged_count {dir}, a.suspicious_count {dir}, \
                 a.artist COLLATE NOCASE ASC, a.title COLLATE NOCASE ASC"
            ),
            "issue_pct" => format!(
                "CASE WHEN a.track_count > 0 \
                      THEN (CAST(a.flagged_count + a.suspicious_count AS REAL) / CAST(a.track_count AS REAL)) \
                      ELSE 0.0 END {dir}, \
                 (a.flagged_count + a.suspicious_count) {dir}, \
                 a.flagged_count {dir}, \
                 a.artist COLLATE NOCASE ASC, a.title COLLATE NOCASE ASC, a.id ASC"
            ),
            "year" => format!(
                "CASE WHEN TRIM(a.year) = '' THEN 1 ELSE 0 END ASC, \
                 a.year {dir}, a.artist COLLATE NOCASE ASC, a.title COLLATE NOCASE ASC"
            ),
            "format" => format!(
                "COALESCE(a.sample_rate, 0) {dir}, COALESCE(a.bit_depth, 0) {dir}, \
                 a.artist COLLATE NOCASE ASC, a.title COLLATE NOCASE ASC"
            ),
            "tracks" => format!(
                "a.track_count {dir}, a.artist COLLATE NOCASE ASC, a.title COLLATE NOCASE ASC"
            ),
            "recent" => format!("a.updated_at {dir}, a.id {dir}"),
            _ => format!(
                "CASE WHEN TRIM(a.artist) = '' THEN 1 ELSE 0 END ASC, \
                 a.artist COLLATE NOCASE {dir}, \
                 CASE WHEN TRIM(a.year) = '' THEN 1 ELSE 0 END ASC, \
                 a.year {dir}, a.title COLLATE NOCASE {dir}"
            ),
        };

        let where_sql = if clauses.is_empty() {
            String::new()
        } else {
            format!("WHERE {}", clauses.join(" AND "))
        };
        let limit_sql = if let Some(lim) = limit {
            sql_params.push(SqlValue::Integer(lim.max(1)));
            "LIMIT ?"
        } else {
            ""
        };
        let sql = format!(
            "SELECT a.id, a.root_id, a.folder_path, a.folder_key, a.title, a.artist, a.year,
                    a.cover_hash, a.track_count, a.flagged_count, a.suspicious_count,
                    a.reviewed_count, a.sample_rate, a.bit_depth, a.coherence_summary,
                    a.engine_version, a.updated_at, r.label,
                    COALESCE(ind.cnt, 0),
                    a.is_missing, a.missing_since
             FROM albums a
             LEFT JOIN library_roots r ON r.id = a.root_id
             LEFT JOIN (
                 SELECT album_id, COUNT(*) AS cnt
                 FROM tracks
                 WHERE verdict_class = 'neutral' AND reviewed = 0
                 GROUP BY album_id
             ) ind ON ind.album_id = a.id
             {where_sql}
             ORDER BY {order_sql}
             {limit_sql}"
        );
        let Ok(conn) = self.conn.lock() else {
            return Vec::new();
        };
        conn.prepare_cached(&sql)
            .and_then(|mut st| {
                let rows = st.query_map(params_from_iter(sql_params), row_to_album_json)?;
                Ok(rows.flatten().collect())
            })
            .unwrap_or_default()
    }

    pub fn get_track(&self, track_id: i64, include_raw: bool) -> Option<Value> {
        let conn = self.conn.lock().ok()?;
        let sql = if include_raw {
            "SELECT
                t.id, t.album_id, t.file_path, t.file_key, t.filename,
                t.track_number, t.disc_number, t.title, t.artist,
                t.file_size, t.file_mtime, t.engine_version, t.verdict,
                t.verdict_class, t.score, t.bit_depth, t.sample_rate, t.dr,
                t.ceiling_hz, t.md5_status, t.accuraterip_json,
                t.primary_finding, t.finding_codes_json, t.smart_tags_json,
                t.evidence_json, t.spec_cache_path, t.reviewed,
                t.reviewed_note, t.reviewed_at, t.updated_at,
                a.title, a.artist, a.year, a.cover_hash, a.coherence_summary,
                t.raw_result_json,
                CASE
                    WHEN LOWER(t.filename) LIKE '%.flac' THEN 'FLAC'
                    WHEN LOWER(t.filename) LIKE '%.wav' THEN 'WAV'
                    WHEN LOWER(t.filename) LIKE '%.aiff' OR LOWER(t.filename) LIKE '%.aif' THEN 'AIFF'
                    WHEN LOWER(t.filename) LIKE '%.wv' THEN 'WavPack'
                    ELSE COALESCE(json_extract(t.raw_result_json, '$.meta.format'), '')
                END,
                CASE
                    WHEN t.bit_depth = 32 AND LOWER(t.filename) NOT LIKE '%.flac'
                    THEN COALESCE(json_extract(t.raw_result_json, '$.meta.is_float_pcm'), 0)
                    ELSE 0
                END,
                COALESCE(json_extract(t.raw_result_json, '$.meta.vendor'), '')
             FROM tracks t
             JOIN albums a ON a.id = t.album_id
             WHERE t.id = ?1"
        } else {
            "SELECT
                t.id, t.album_id, t.file_path, t.file_key, t.filename,
                t.track_number, t.disc_number, t.title, t.artist,
                t.file_size, t.file_mtime, t.engine_version, t.verdict,
                t.verdict_class, t.score, t.bit_depth, t.sample_rate, t.dr,
                t.ceiling_hz, t.md5_status, t.accuraterip_json,
                t.primary_finding, t.finding_codes_json, t.smart_tags_json,
                t.evidence_json, t.spec_cache_path, t.reviewed,
                t.reviewed_note, t.reviewed_at, t.updated_at,
                a.title, a.artist, a.year, a.cover_hash, a.coherence_summary,
                NULL,
                CASE
                    WHEN LOWER(t.filename) LIKE '%.flac' THEN 'FLAC'
                    WHEN LOWER(t.filename) LIKE '%.wav' THEN 'WAV'
                    WHEN LOWER(t.filename) LIKE '%.aiff' OR LOWER(t.filename) LIKE '%.aif' THEN 'AIFF'
                    WHEN LOWER(t.filename) LIKE '%.wv' THEN 'WavPack'
                    ELSE COALESCE(json_extract(t.raw_result_json, '$.meta.format'), '')
                END,
                CASE
                    WHEN t.bit_depth = 32 AND LOWER(t.filename) NOT LIKE '%.flac'
                    THEN COALESCE(json_extract(t.raw_result_json, '$.meta.is_float_pcm'), 0)
                    ELSE 0
                END,
                COALESCE(json_extract(t.raw_result_json, '$.meta.vendor'), '')
             FROM tracks t
             JOIN albums a ON a.id = t.album_id
             WHERE t.id = ?1"
        };
        conn.prepare_cached(sql)
            .and_then(|mut st| st.query_row(params![track_id], |r| row_to_track_json(r, include_raw)))
            .ok()
    }

    fn build_track_where(q: &TrackQuery, include_verdict_pill: bool) -> (String, Vec<SqlValue>) {
        let mut clauses: Vec<String> = Vec::new();
        let mut sql_params: Vec<SqlValue> = Vec::new();

        if let Some(aid) = q.album_id {
            clauses.push("t.album_id = ?".to_string());
            sql_params.push(SqlValue::Integer(aid));
        }
        if let Some(rid) = q.root_id {
            clauses.push("a.root_id = ?".to_string());
            sql_params.push(SqlValue::Integer(rid));
        }
        match q.view.as_str() {
            "needs_review" => {
                clauses.push("t.verdict_class IN ('bad', 'warn') AND t.reviewed = 0".into())
            }
            "reviewed" => clauses.push("t.reviewed = 1".into()),
            "corrupt_md5"
            | "nonstandard_wrapper"
            | "lossy"
            | "hires_upscaled"
            | "fake_24bit"
            | "ai_neural" => {
                clauses.push("t.smart_tags_json LIKE ?".into());
                sql_params.push(SqlValue::Text(format!("%\"{}\"%", q.view)));
            }
            _ => {}
        }
        if include_verdict_pill
            && matches!(q.verdict_pill.as_str(), "ok" | "warn" | "bad" | "neutral")
        {
            clauses.push("t.verdict_class = ?".into());
            sql_params.push(SqlValue::Text(q.verdict_pill.clone()));
        }
        let search = q.search.trim();
        if !search.is_empty() {
            let like = format!("%{search}%");
            clauses.push(
                "(t.title LIKE ? COLLATE NOCASE OR t.artist LIKE ? COLLATE NOCASE \
                  OR t.filename LIKE ? COLLATE NOCASE OR t.primary_finding LIKE ? COLLATE NOCASE \
                  OR t.verdict LIKE ? COLLATE NOCASE OR a.title LIKE ? COLLATE NOCASE \
                  OR a.artist LIKE ? COLLATE NOCASE)"
                    .into(),
            );
            for _ in 0..7 {
                sql_params.push(SqlValue::Text(like.clone()));
            }
        }

        let where_sql = if clauses.is_empty() {
            String::new()
        } else {
            format!("WHERE {}", clauses.join(" AND "))
        };
        (where_sql, sql_params)
    }

    fn query_tracks_on_conn(conn: &Connection, q: &TrackQuery) -> Vec<Value> {
        let (where_sql, mut sql_params) = Self::build_track_where(q, true);
        let dir = if q.sort_desc { "DESC" } else { "ASC" };
        let track_num_order = format!(
            "COALESCE(CAST(NULLIF(t.disc_number, '') AS INTEGER), 1) {dir}, \
             COALESCE(CAST(NULLIF(t.track_number, '') AS INTEGER), 999999) {dir}, \
             t.track_number {dir}, t.filename COLLATE NOCASE {dir}"
        );
        let album_group_prefix = "CASE WHEN TRIM(a.artist) = '' THEN 1 ELSE 0 END ASC, \
             a.artist COLLATE NOCASE ASC, \
             CASE WHEN TRIM(a.year) = '' THEN 1 ELSE 0 END ASC, \
             a.year ASC, \
             a.title COLLATE NOCASE ASC, \
             a.id ASC";
        let order_sql = if matches!(q.sort_by.as_str(), "num" | "album_order") {
            if q.album_id.is_some() {
                track_num_order
            } else {
                format!("{album_group_prefix}, {track_num_order}")
            }
        } else if q.sort_by == "album" {
            format!(
                "a.title COLLATE NOCASE {dir}, a.id ASC, \
                 COALESCE(CAST(NULLIF(t.disc_number, '') AS INTEGER), 1) ASC, \
                 COALESCE(CAST(NULLIF(t.track_number, '') AS INTEGER), 999999) ASC, \
                 t.track_number ASC, t.filename COLLATE NOCASE ASC"
            )
        } else {
            let col = match q.sort_by.as_str() {
                "title" => "t.title COLLATE NOCASE",
                "artist" => "t.artist COLLATE NOCASE",
                "verdict" => "t.verdict COLLATE NOCASE",
                "sr" => "COALESCE(t.sample_rate, 0)",
                "bits" => "COALESCE(t.bit_depth, 0)",
                "dr" => "COALESCE(t.dr, -1.0)",
                "ceiling" => "COALESCE(t.ceiling_hz, 0.0)",
                "finding" => "t.primary_finding COLLATE NOCASE",
                "updated" => "t.updated_at",
                _ => "COALESCE(t.score, -1.0)",
            };
            format!(
                "{col} {dir}, {album_group_prefix}, \
                 COALESCE(CAST(NULLIF(t.disc_number, '') AS INTEGER), 1) ASC, \
                 COALESCE(CAST(NULLIF(t.track_number, '') AS INTEGER), 999999) ASC, \
                 t.track_number ASC, t.id ASC"
            )
        };

        let limit_sql = if let Some(lim) = q.limit {
            sql_params.push(SqlValue::Integer(lim.max(1)));
            sql_params.push(SqlValue::Integer(q.offset.max(0)));
            "LIMIT ? OFFSET ?"
        } else {
            ""
        };

        let sql = format!(
            "SELECT
                t.id, t.album_id, t.file_path, t.file_key, t.filename,
                t.track_number, t.disc_number, t.title, t.artist,
                t.file_size, t.file_mtime, t.engine_version, t.verdict,
                t.verdict_class, t.score, t.bit_depth, t.sample_rate, t.dr,
                t.ceiling_hz, t.md5_status, t.accuraterip_json,
                t.primary_finding, t.finding_codes_json, t.smart_tags_json,
                t.evidence_json, t.spec_cache_path, t.reviewed,
                t.reviewed_note, t.reviewed_at, t.updated_at,
                a.title, a.artist, a.year, a.cover_hash, a.coherence_summary,
                NULL,
                CASE
                    WHEN LOWER(t.filename) LIKE '%.flac' THEN 'FLAC'
                    WHEN LOWER(t.filename) LIKE '%.wav' THEN 'WAV'
                    WHEN LOWER(t.filename) LIKE '%.aiff' OR LOWER(t.filename) LIKE '%.aif' THEN 'AIFF'
                    WHEN LOWER(t.filename) LIKE '%.wv' THEN 'WavPack'
                    ELSE COALESCE(json_extract(t.raw_result_json, '$.meta.format'), '')
                END,
                CASE
                    WHEN t.bit_depth = 32 AND LOWER(t.filename) NOT LIKE '%.flac'
                    THEN COALESCE(json_extract(t.raw_result_json, '$.meta.is_float_pcm'), 0)
                    ELSE 0
                END,
                ''
             FROM tracks t
             JOIN albums a ON a.id = t.album_id
             {where_sql}
             ORDER BY {order_sql}
             {limit_sql}"
        );
        conn.prepare_cached(&sql)
            .and_then(|mut st| {
                let rows = st.query_map(params_from_iter(sql_params), |r| row_to_track_json(r, false))?;
                Ok(rows.flatten().collect())
            })
            .unwrap_or_default()
    }

    pub fn query_tracks(&self, q: &TrackQuery) -> Vec<Value> {
        let Ok(conn) = self.conn.lock() else {
            return Vec::new();
        };
        Self::query_tracks_on_conn(&conn, q)
    }

    /// Computes verdict pill counts in SQL (without deserializing track JSON columns)
    /// and fetches only the requested `verdict_pill` + `LIMIT`/`OFFSET` page.
    ///
    /// Returns `(page_tracks, filtered_total, pill_counts_json)`.
    pub fn query_tracks_with_pills(&self, q: &TrackQuery) -> (Vec<Value>, usize, Value) {
        let empty_pills = json!({ "all": 0, "ok": 0, "warn": 0, "bad": 0 });
        let Ok(conn) = self.conn.lock() else {
            return (Vec::new(), 0, empty_pills);
        };

        let (where_no_pill, count_params) = Self::build_track_where(q, false);
        let count_sql = format!(
            "SELECT
                COUNT(*),
                COALESCE(SUM(CASE WHEN t.verdict_class = 'ok' THEN 1 ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN t.verdict_class = 'warn' THEN 1 ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN t.verdict_class = 'bad' THEN 1 ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN t.verdict_class = 'neutral' THEN 1 ELSE 0 END), 0)
             FROM tracks t
             JOIN albums a ON a.id = t.album_id
             {where_no_pill}"
        );
        let (all_c, ok_c, warn_c, bad_c, neutral_c) = conn
            .prepare_cached(&count_sql)
            .and_then(|mut st| {
                st.query_row(params_from_iter(count_params), |r| {
                    Ok((
                        r.get::<_, i64>(0).unwrap_or(0).max(0) as usize,
                        r.get::<_, i64>(1).unwrap_or(0).max(0) as usize,
                        r.get::<_, i64>(2).unwrap_or(0).max(0) as usize,
                        r.get::<_, i64>(3).unwrap_or(0).max(0) as usize,
                        r.get::<_, i64>(4).unwrap_or(0).max(0) as usize,
                    ))
                })
            })
            .unwrap_or((0, 0, 0, 0, 0));

        let pill_counts = json!({
            "all": all_c,
            "ok": ok_c,
            "warn": warn_c,
            "bad": bad_c,
        });
        let total = match q.verdict_pill.as_str() {
            "all" => all_c,
            "ok" => ok_c,
            "warn" => warn_c,
            "bad" => bad_c,
            "neutral" => neutral_c,
            _ => 0,
        };
        if total == 0 {
            return (Vec::new(), 0, pill_counts);
        }
        let rows = Self::query_tracks_on_conn(&conn, q);
        (rows, total, pill_counts)
    }

    /// Lists distinct folder paths for standalone albums promoted from Quick Drop
    /// (`root_id IS NULL`) so footer Rescan can incrementally verify them too.
    pub fn list_standalone_album_folders(&self) -> Vec<String> {
        let Ok(conn) = self.conn.lock() else {
            return Vec::new();
        };
        conn.prepare_cached(
            "SELECT DISTINCT folder_path FROM albums
             WHERE root_id IS NULL AND TRIM(folder_path) != ''
             ORDER BY folder_path ASC",
        )
        .and_then(|mut st| {
            let rows = st.query_map([], |r| r.get::<_, String>(0))?;
            Ok(rows.flatten().collect())
        })
        .unwrap_or_default()
    }

    /// Searches across the full SQLite library for the `Ctrl+K` Command Palette.
    pub fn search_command_palette(&self, query: &str, limit: usize) -> Value {
        let cap = limit.clamp(1, 50) as i64;
        let q = query.trim();
        let albums = self.query_albums_limited(None, "all", q, "artist", false, Some(cap));
        let tracks = self.query_tracks(&TrackQuery {
            album_id: None,
            root_id: None,
            view: "all".into(),
            verdict_pill: "all".into(),
            search: q.to_string(),
            sort_by: "album_order".into(),
            sort_desc: false,
            limit: Some(cap),
            offset: 0,
        });
        json!({
            "albums": albums,
            "tracks": tracks,
        })
    }

    // ── Export helpers ───────────────────────────────────────────────────────

    pub fn export_tracks_csv(&self, dest_path: &str, q: &TrackQuery) -> Result<usize, String> {
        self.export_tracks_csv_with_privacy(dest_path, q, PathPrivacyOptions::default())
    }

    pub fn export_tracks_csv_with_privacy(
        &self,
        dest_path: &str,
        q: &TrackQuery,
        privacy: PathPrivacyOptions,
    ) -> Result<usize, String> {
        let tracks = self.query_tracks(q);
        let dest = normalize_path(dest_path);
        let fields = [
            "track_number",
            "title",
            "artist",
            "album_title",
            "verdict",
            "score",
            "bit_depth",
            "sample_rate",
            "dr",
            "ceiling_hz",
            "md5_status",
            "primary_finding",
            "reviewed",
            "reviewed_note",
            "engine_version",
            "file_path",
        ];
        let mut buf = String::new();
        buf.push_str(&fields.join(","));
        buf.push_str("\r\n");
        for row in &tracks {
            for (i, f) in fields.iter().enumerate() {
                if i > 0 {
                    buf.push(',');
                }
                let cell = if *f == "file_path" {
                    row.get(*f)
                        .and_then(|v| v.as_str())
                        .map(|s| format_export_path(s, privacy))
                        .unwrap_or_default()
                } else {
                    match row.get(*f) {
                        None | Some(Value::Null) => String::new(),
                        Some(Value::String(s)) => s.clone(),
                        Some(Value::Bool(b)) => if *b { "True".into() } else { "False".into() },
                        Some(other) => other.to_string(),
                    }
                };
                buf.push_str(&csv_escape(&cell));
            }
            buf.push_str("\r\n");
        }
        atomic_write_bytes(&dest, buf.as_bytes())?;
        Ok(tracks.len())
    }

    pub fn export_tracks_json(&self, dest_path: &str, q: &TrackQuery) -> Result<usize, String> {
        self.export_tracks_json_with_privacy(dest_path, q, PathPrivacyOptions::default())
    }

    pub fn export_tracks_json_with_privacy(
        &self,
        dest_path: &str,
        q: &TrackQuery,
        privacy: PathPrivacyOptions,
    ) -> Result<usize, String> {
        let mut tracks = self.query_tracks(q);
        let omit_local_keys = !privacy.include_drive_path || !privacy.include_folder_names;
        for row in &mut tracks {
            if let Some(obj) = row.as_object_mut() {
                if let Some(fp) = obj.get("file_path").and_then(|v| v.as_str()).map(str::to_string) {
                    obj.insert("file_path".into(), json!(format_export_path(&fp, privacy)));
                }
                if omit_local_keys {
                    obj.remove("file_key");
                    obj.remove("spec_cache_path");
                }
            }
        }
        let dest = normalize_path(dest_path);
        let payload = json!({
            "exported_at": utc_now_iso(),
            "count": tracks.len(),
            "tracks": tracks,
        });
        let text = serde_json::to_string_pretty(&payload).map_err(|e| e.to_string())?;
        atomic_write_bytes(&dest, text.as_bytes())?;
        Ok(tracks.len())
    }

    // ── Recent Quick Drops & active covers ───────────────────────────────────

    pub fn record_quick_drop(
        &self,
        target_path: &str,
        label: Option<&str>,
        track_count: usize,
        flagged_count: usize,
        engine_version: &str,
        summary: &Value,
    ) -> Result<Value, String> {
        let norm = normalize_path(target_path);
        let key = path_key(&norm);
        let display = label
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| basename_of(&norm));
        let now = utc_now_iso();
        let summary_str = serde_json::to_string(summary).unwrap_or_else(|_| "{}".into());

        let conn = self.conn.lock().map_err(|_| "DB lock poisoned".to_string())?;
        conn.prepare_cached(
            "INSERT INTO recent_quick_drops(
                path, path_key, label, track_count, flagged_count,
                engine_version, scanned_at, summary_json
             ) VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        )
        .and_then(|mut st| {
            st.execute(params![
                norm,
                key,
                display,
                track_count as i64,
                flagged_count as i64,
                engine_version,
                now,
                summary_str
            ])
        })
        .map_err(|e| e.to_string())?;
        let id = conn.last_insert_rowid();
        Ok(json!({
            "id": id,
            "path": norm,
            "path_key": key,
            "label": display,
            "track_count": track_count,
            "flagged_count": flagged_count,
            "engine_version": engine_version,
            "scanned_at": now,
            "summary": summary,
        }))
    }

    pub fn list_recent_quick_drops(&self, limit: usize) -> Vec<Value> {
        let Ok(conn) = self.conn.lock() else {
            return Vec::new();
        };
        conn.prepare_cached(
            "SELECT id, path, path_key, label, track_count, flagged_count,
                    engine_version, scanned_at, summary_json
             FROM recent_quick_drops
             ORDER BY scanned_at DESC, id DESC
             LIMIT ?1",
        )
        .and_then(|mut st| {
            let rows = st.query_map(params![limit.max(1) as i64], |r| {
                let raw_summary: String = r.get(8)?;
                let summary: Value = serde_json::from_str(&raw_summary).unwrap_or_else(|_| json!({}));
                Ok(json!({
                    "id": r.get::<_, i64>(0)?,
                    "path": r.get::<_, String>(1)?,
                    "path_key": r.get::<_, String>(2)?,
                    "label": r.get::<_, String>(3)?,
                    "track_count": r.get::<_, i64>(4)?,
                    "flagged_count": r.get::<_, i64>(5)?,
                    "engine_version": r.get::<_, String>(6)?,
                    "scanned_at": r.get::<_, String>(7)?,
                    "summary": summary,
                }))
            })?;
            Ok(rows.flatten().collect())
        })
        .unwrap_or_default()
    }

    pub fn remove_recent_quick_drop(&self, drop_id: i64) -> Result<bool, String> {
        let conn = self.conn.lock().map_err(|_| "DB lock poisoned".to_string())?;
        let deleted = conn
            .prepare_cached("DELETE FROM recent_quick_drops WHERE id = ?1")
            .and_then(|mut st| st.execute(params![drop_id]))
            .map_err(|e| e.to_string())?;
        Ok(deleted > 0)
    }

    pub fn clear_recent_quick_drops(&self) -> Result<usize, String> {
        let conn = self.conn.lock().map_err(|_| "DB lock poisoned".to_string())?;
        let deleted = conn
            .execute("DELETE FROM recent_quick_drops", [])
            .map_err(|e| e.to_string())?;
        Ok(deleted)
    }

    pub fn active_cover_hashes(&self) -> HashSet<String> {
        let Ok(conn) = self.conn.lock() else {
            return HashSet::new();
        };
        conn.prepare_cached(
            "SELECT DISTINCT cover_hash FROM albums WHERE cover_hash IS NOT NULL AND cover_hash != ''",
        )
        .and_then(|mut st| {
            let rows = st.query_map([], |r| r.get::<_, String>(0))?;
            Ok(rows.flatten().collect())
        })
        .unwrap_or_default()
    }

    /// Returns `true` when `norm_path` matches or resides beneath any indexed
    /// library root, album folder, track file, or recorded Quick Drop path.
    ///
    /// Performs SQLite lookups only (zero filesystem or SMB probing) so callers
    /// can gate UNC paths safely before touching the OS filesystem.
    pub fn is_path_indexed_or_under_root(&self, norm_path: &str) -> bool {
        let key = path_key(norm_path);
        if key.is_empty() {
            return false;
        }
        let Ok(conn) = self.conn.lock() else {
            return false;
        };

        let exact = conn
            .prepare_cached(
                "SELECT 1 FROM tracks WHERE file_key = ?1
                 UNION ALL
                 SELECT 1 FROM albums WHERE folder_key = ?1
                 UNION ALL
                 SELECT 1 FROM library_roots WHERE path_key = ?1
                 UNION ALL
                 SELECT 1 FROM recent_quick_drops WHERE path_key = ?1
                 LIMIT 1",
            )
            .and_then(|mut st| st.query_row(params![key], |r| r.get::<_, i64>(0)))
            .is_ok();
        if exact {
            return true;
        }

        let check_under_table = |sql: &str| -> bool {
            let Ok(mut stmt) = conn.prepare_cached(sql) else {
                return false;
            };
            let Ok(rows) = stmt.query_map([], |r| r.get::<_, String>(0)) else {
                return false;
            };
            for base_key in rows.flatten() {
                if path_key_is_under(&key, &base_key) {
                    return true;
                }
            }
            false
        };

        check_under_table("SELECT path_key FROM library_roots")
            || check_under_table("SELECT folder_key FROM albums")
            || check_under_table("SELECT path_key FROM recent_quick_drops")
    }
}

/// Returns `true` if canonical `candidate_key` equals or is a strict descendant
/// of canonical `base_key` (enforcing a path separator boundary so `\\srv\share`
/// never matches `\\srv\share2`).
pub fn path_key_is_under(candidate_key: &str, base_key: &str) -> bool {
    if candidate_key.is_empty() || base_key.is_empty() {
        return false;
    }
    if candidate_key == base_key {
        return true;
    }
    if base_key.ends_with('\\') || base_key.ends_with('/') {
        return candidate_key.starts_with(base_key);
    }
    candidate_key
        .strip_prefix(base_key)
        .is_some_and(|rest| rest.starts_with('\\') || rest.starts_with('/'))
}

// ─── Row mappers & helpers ───────────────────────────────────────────────────

fn current_schema_version_locked(conn: &Connection) -> i64 {
    let exists: Option<String> = conn
        .query_row(
            "SELECT name FROM sqlite_master WHERE type='table' AND name='schema_meta'",
            [],
            |r| r.get(0),
        )
        .ok();
    if exists.is_none() {
        return 0;
    }
    conn.query_row(
        "SELECT value FROM schema_meta WHERE key = 'schema_version'",
        [],
        |r| r.get::<_, String>(0),
    )
    .ok()
    .and_then(|s| s.parse::<i64>().ok())
    .unwrap_or(0)
}

/// Returns the most frequent non-empty trimmed string (case-insensitive grouping,
/// preserving first-seen casing and breaking ties by insertion order).
fn mode_non_empty(values: &[&str]) -> Option<String> {
    let mut counts: Vec<(String, String, usize)> = Vec::new();
    for &raw in values {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let fold = trimmed.to_lowercase();
        if let Some(entry) = counts.iter_mut().find(|(k, _, _)| *k == fold) {
            entry.2 += 1;
        } else {
            counts.push((fold, trimmed.to_string(), 1));
        }
    }
    let mut best_idx: Option<usize> = None;
    let mut best_count = 0usize;
    for (idx, (_, _, count)) in counts.iter().enumerate() {
        if *count > best_count {
            best_count = *count;
            best_idx = Some(idx);
        }
    }
    best_idx.map(|i| counts.swap_remove(i).1)
}

/// Recomputes per-album track counters and modal `(sample_rate, bit_depth)` using a
/// single covering-index pass (`idx_tracks_album_agg`), returning `indeterminate_count`.
fn recompute_album_aggregates_locked(conn: &Connection, album_id: i64) -> Result<i64, rusqlite::Error> {
    let mut tc = 0i64;
    let mut fc = 0i64;
    let mut sc = 0i64;
    let mut rc = 0i64;
    let mut ind_c = 0i64;
    let mut max_sr: Option<i64> = None;
    let mut max_bd: Option<i64> = None;
    let mut fmt_counts: Vec<(i64, Option<i64>, usize)> = Vec::new();

    {
        let mut st = conn.prepare_cached(
            "SELECT verdict_class, reviewed, sample_rate, bit_depth
             FROM tracks
             WHERE album_id = ?1",
        )?;
        let rows = st.query_map(params![album_id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, Option<i64>>(2)?,
                r.get::<_, Option<i64>>(3)?,
            ))
        })?;
        for row in rows {
            let (vc, rev, sr_opt, bd_opt) = row?;
            tc += 1;
            if rev == 1 {
                rc += 1;
            } else if rev == 0 {
                match vc.as_str() {
                    "bad" => fc += 1,
                    "warn" => sc += 1,
                    "neutral" => ind_c += 1,
                    _ => {}
                }
            }
            if let Some(s) = sr_opt {
                if max_sr.is_none_or(|m| s > m) {
                    max_sr = Some(s);
                }
                if let Some(entry) = fmt_counts.iter_mut().find(|(es, eb, _)| *es == s && *eb == bd_opt) {
                    entry.2 += 1;
                } else {
                    fmt_counts.push((s, bd_opt, 1));
                }
            }
            if let Some(b) = bd_opt {
                if max_bd.is_none_or(|m| b > m) {
                    max_bd = Some(b);
                }
            }
        }
    }

    // Prefer the modal (most frequent) (sample_rate, bit_depth) pair; tie-break by highest sr, then bd.
    let (sr, bd) = if let Some(&(best_sr, best_bd, _)) = fmt_counts.iter().max_by(|a, b| {
        a.2.cmp(&b.2)
            .then_with(|| a.0.cmp(&b.0))
            .then_with(|| a.1.cmp(&b.1))
    }) {
        (Some(best_sr), best_bd)
    } else {
        (max_sr, max_bd)
    };

    conn.prepare_cached(
        "UPDATE albums SET
            track_count = ?1, flagged_count = ?2, suspicious_count = ?3,
            reviewed_count = ?4, sample_rate = ?5, bit_depth = ?6
         WHERE id = ?7",
    )?
    .execute(params![tc, fc, sc, rc, sr, bd, album_id])?;
    Ok(ind_c)
}

fn row_to_root_basic(r: &Row<'_>) -> Result<Value, rusqlite::Error> {
    Ok(json!({
        "id": r.get::<_, i64>(0)?,
        "path": r.get::<_, String>(1)?,
        "path_key": r.get::<_, String>(2)?,
        "label": r.get::<_, String>(3)?,
        "added_at": r.get::<_, String>(4)?,
        "last_scanned_at": r.get::<_, Option<String>>(5)?,
        "enabled": r.get::<_, i64>(6)?,
    }))
}

#[inline]
fn compute_album_issue_metrics(
    track_count: i64,
    flagged_count: i64,
    suspicious_count: i64,
) -> (i64, f64) {
    let issue_count = flagged_count.saturating_add(suspicious_count).max(0);
    let issue_pct = if track_count > 0 {
        (100.0 * issue_count as f64) / (track_count as f64)
    } else {
        0.0
    };
    (issue_count, issue_pct)
}

fn row_to_album_json(r: &Row<'_>) -> Result<Value, rusqlite::Error> {
    let track_count = r.get::<_, i64>(8)?;
    let flagged_count = r.get::<_, i64>(9)?;
    let suspicious_count = r.get::<_, i64>(10)?;
    let (issue_count, issue_pct) =
        compute_album_issue_metrics(track_count, flagged_count, suspicious_count);
    Ok(json!({
        "id": r.get::<_, i64>(0)?,
        "root_id": r.get::<_, Option<i64>>(1)?,
        "folder_path": r.get::<_, String>(2)?,
        "folder_key": r.get::<_, String>(3)?,
        "title": r.get::<_, String>(4)?,
        "artist": r.get::<_, String>(5)?,
        "year": r.get::<_, String>(6)?,
        "cover_hash": r.get::<_, Option<String>>(7)?,
        "track_count": track_count,
        "flagged_count": flagged_count,
        "suspicious_count": suspicious_count,
        "issue_count": issue_count,
        "issue_pct": issue_pct,
        "reviewed_count": r.get::<_, i64>(11)?,
        "sample_rate": r.get::<_, Option<i64>>(12)?,
        "bit_depth": r.get::<_, Option<i64>>(13)?,
        "coherence_summary": r.get::<_, String>(14)?,
        "engine_version": r.get::<_, String>(15)?,
        "updated_at": r.get::<_, String>(16)?,
        "root_label": r.get::<_, Option<String>>(17)?,
        "indeterminate_count": r.get::<_, i64>(18).unwrap_or(0),
        "is_missing": r.get::<_, i64>(19).unwrap_or(0) != 0,
        "missing_since": r.get::<_, Option<String>>(20).unwrap_or(None),
    }))
}

#[inline]
fn parse_json_array_fast(raw: &str) -> Value {
    if raw == "[]" || raw.is_empty() {
        Value::Array(Vec::new())
    } else {
        serde_json::from_str(raw).unwrap_or_else(|_| Value::Array(Vec::new()))
    }
}

#[inline]
fn opt_i64_to_val(v: Option<i64>) -> Value {
    match v {
        Some(n) => Value::from(n),
        None => Value::Null,
    }
}

#[inline]
fn opt_f64_to_val(v: Option<f64>) -> Value {
    match v {
        Some(f) => Value::from(f),
        None => Value::Null,
    }
}

#[inline]
fn opt_str_to_val(v: Option<String>) -> Value {
    match v {
        Some(s) => Value::String(s),
        None => Value::Null,
    }
}

fn row_to_track_json(r: &Row<'_>, include_raw: bool) -> Result<Value, rusqlite::Error> {
    let ar_raw: Option<String> = r.get(20)?;
    let fc_raw: String = r.get(22)?;
    let st_raw: String = r.get(23)?;
    let ev_raw: String = r.get(24)?;
    let reviewed_i: i64 = r.get(26)?;

    let accuraterip: Value = match ar_raw.as_deref() {
        None | Some("") | Some("null") => Value::Null,
        Some(s) => serde_json::from_str(s).unwrap_or(Value::Null),
    };
    let finding_codes = parse_json_array_fast(&fc_raw);
    let smart_tags = parse_json_array_fast(&st_raw);
    let evidence = parse_json_array_fast(&ev_raw);

    let mut obj = Map::new();
    obj.insert("id".into(), Value::from(r.get::<_, i64>(0)?));
    obj.insert("album_id".into(), Value::from(r.get::<_, i64>(1)?));
    obj.insert("file_path".into(), Value::String(r.get::<_, String>(2)?));
    obj.insert("file_key".into(), Value::String(r.get::<_, String>(3)?));
    obj.insert("filename".into(), Value::String(r.get::<_, String>(4)?));
    obj.insert("track_number".into(), Value::String(r.get::<_, String>(5)?));
    obj.insert("disc_number".into(), Value::String(r.get::<_, String>(6)?));
    obj.insert("title".into(), Value::String(r.get::<_, String>(7)?));
    obj.insert("artist".into(), Value::String(r.get::<_, String>(8)?));
    obj.insert("file_size".into(), Value::from(r.get::<_, i64>(9)?));
    obj.insert("file_mtime".into(), Value::from(r.get::<_, f64>(10)?));
    obj.insert("engine_version".into(), Value::String(r.get::<_, String>(11)?));
    obj.insert("verdict".into(), Value::String(r.get::<_, String>(12)?));
    obj.insert("verdict_class".into(), Value::String(r.get::<_, String>(13)?));
    obj.insert("score".into(), opt_f64_to_val(r.get::<_, Option<f64>>(14)?));
    obj.insert("bit_depth".into(), opt_i64_to_val(r.get::<_, Option<i64>>(15)?));
    obj.insert("sample_rate".into(), opt_i64_to_val(r.get::<_, Option<i64>>(16)?));
    obj.insert("dr".into(), opt_f64_to_val(r.get::<_, Option<f64>>(17)?));
    obj.insert("ceiling_hz".into(), opt_f64_to_val(r.get::<_, Option<f64>>(18)?));
    obj.insert("md5_status".into(), Value::String(r.get::<_, String>(19)?));
    obj.insert("accuraterip".into(), accuraterip);
    obj.insert("primary_finding".into(), Value::String(r.get::<_, String>(21)?));
    obj.insert("finding_codes".into(), finding_codes);
    obj.insert("smart_tags".into(), smart_tags);
    obj.insert("evidence".into(), evidence);
    obj.insert("spec_cache_path".into(), opt_str_to_val(r.get::<_, Option<String>>(25)?));
    obj.insert("reviewed".into(), Value::Bool(reviewed_i != 0));
    obj.insert("reviewed_note".into(), Value::String(r.get::<_, String>(27)?));
    obj.insert("reviewed_at".into(), opt_str_to_val(r.get::<_, Option<String>>(28)?));
    obj.insert("updated_at".into(), Value::String(r.get::<_, String>(29)?));
    obj.insert("album_title".into(), Value::String(r.get::<_, String>(30)?));
    obj.insert("album_artist".into(), Value::String(r.get::<_, String>(31)?));
    obj.insert("album_year".into(), Value::String(r.get::<_, String>(32)?));
    obj.insert("cover_hash".into(), opt_str_to_val(r.get::<_, Option<String>>(33)?));
    obj.insert("album_coherence".into(), Value::String(r.get::<_, String>(34)?));

    if include_raw {
        let raw_str: Option<String> = r.get(35)?;
        let raw_val: Value = raw_str
            .as_deref()
            .and_then(|s| serde_json::from_str(s).ok())
            .unwrap_or_else(|| json!({}));
        obj.insert("raw_result".into(), raw_val);
    }

    let format_str: String = r.get(36)?;
    let is_float_i: i64 = r.get(37)?;
    let vendor_str: String = r.get(38)?;
    if !format_str.is_empty() {
        obj.insert("format".into(), Value::String(format_str));
    }
    obj.insert("is_float_pcm".into(), Value::Bool(is_float_i != 0));
    let vendor_trimmed = vendor_str.trim();
    if !vendor_trimmed.is_empty() {
        obj.insert("vendor".into(), Value::String(vendor_trimmed.to_string()));
    }

    Ok(Value::Object(obj))
}

fn file_size_mtime(path: &str) -> Option<(i64, f64)> {
    let fs_path = flac_verifier_core::flac_io::normalize_path_fs(Path::new(path));
    let meta = fs::metadata(&fs_path).ok()?;
    let size = meta.len() as i64;
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0);
    Some((size, mtime))
}

fn csv_escape(cell: &str) -> String {
    let first_non_ws = cell.trim_start().chars().next();
    let safe = if matches!(first_non_ws, Some('=' | '+' | '-' | '@'))
        || cell.starts_with('\t')
        || cell.starts_with('\r')
    {
        format!("'{cell}")
    } else {
        cell.to_string()
    };
    if safe.contains(',') || safe.contains('"') || safe.contains('\n') || safe.contains('\r') {
        format!("\"{}\"", safe.replace('"', "\"\""))
    } else {
        safe
    }
}

fn atomic_write_bytes(dest_path: &str, bytes: &[u8]) -> Result<(), String> {
    let dest = Path::new(dest_path);
    let folder = dest.parent().unwrap_or_else(|| Path::new("."));
    if !folder.as_os_str().is_empty() {
        fs::create_dir_all(folder).map_err(|e| e.to_string())?;
    }
    let id = EXPORT_TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp = folder.join(format!(".export-{}-{id}.tmp", std::process::id()));
    let write_res = File::create(&tmp).and_then(|mut f| {
        f.write_all(bytes)?;
        f.sync_all()
    });
    if let Err(e) = write_res {
        let _ = fs::remove_file(&tmp);
        return Err(e.to_string());
    }
    if fs::rename(&tmp, dest).is_err() {
        let _ = fs::remove_file(dest);
        if let Err(e) = fs::rename(&tmp, dest) {
            let _ = fs::remove_file(&tmp);
            return Err(e.to_string());
        }
    }
    Ok(())
}

// ─── Tag parsing (mirrors `library_db.py::read_flac_tags`) ────────────────────

fn parse_track_number(raw: &str, filename: &str) -> String {
    let text = raw.trim();
    if !text.is_empty() {
        let head = text.split('/').next().unwrap_or("").trim();
        if !head.is_empty() && head.bytes().all(|b| b.is_ascii_digit()) {
            return if head.len() < 2 {
                format!("0{head}")
            } else {
                head.to_string()
            };
        }
    }
    let base = basename_of(filename);
    let trimmed = base.trim_start();
    // Handle disc-track prefixes like "01-11 Song.flac" or "1-03 Song.flac" -> "11" / "03".
    let d1_len = trimmed.bytes().take_while(|b| b.is_ascii_digit()).count();
    if (1..=2).contains(&d1_len) {
        let after_d1 = trimmed[d1_len..].trim_start();
        if after_d1.starts_with('-') || after_d1.starts_with('.') {
            let after_sep = after_d1[1..].trim_start();
            let d2: String = after_sep.chars().take_while(|c| c.is_ascii_digit()).collect();
            if (1..=3).contains(&d2.len()) {
                return if d2.len() < 2 { format!("0{d2}") } else { d2 };
            }
        }
    }
    let digits: String = trimmed.chars().take_while(|c| c.is_ascii_digit()).collect();
    if !digits.is_empty() {
        return if digits.len() < 2 {
            format!("0{digits}")
        } else {
            digits
        };
    }
    String::new()
}

fn parse_year(raw: &str) -> String {
    let bytes = raw.as_bytes();
    for i in 0..bytes.len().saturating_sub(3) {
        let slice = &bytes[i..i + 4];
        if slice.iter().all(|b| b.is_ascii_digit()) {
            let prev_ok = i == 0 || !bytes[i - 1].is_ascii_alphanumeric();
            let next_ok = i + 4 == bytes.len() || !bytes[i + 4].is_ascii_alphanumeric();
            if prev_ok && next_ok && (&slice[0..2] == b"19" || &slice[0..2] == b"20") {
                return String::from_utf8_lossy(slice).into_owned();
            }
        }
    }
    String::new()
}

fn clean_title_from_filename(filename: &str) -> String {
    let base = basename_of(filename);
    let stem = Path::new(&base)
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or(base);
    let trimmed = stem.trim_start();
    let dlen = trimmed.bytes().take_while(|b| b.is_ascii_digit()).count();

    // Handle disc-track prefixes like "01-01 Song", "1-02 - Song", "02.07 Song".
    if (1..=2).contains(&dlen) {
        let after_d1 = trimmed[dlen..].trim_start();
        if let Some(sep1) = after_d1.chars().next().filter(|c| matches!(c, '-' | '.')) {
            let after_sep1 = after_d1[sep1.len_utf8()..].trim_start();
            let d2_len = after_sep1.bytes().take_while(|b| b.is_ascii_digit()).count();
            if (1..=3).contains(&d2_len) {
                let after_d2 = &after_sep1[d2_len..];
                if let Some(next_ch) = after_d2.chars().next() {
                    if next_ch.is_whitespace() || matches!(next_ch, '-' | '.' | '_' | ')' | '–' | '—') {
                        let cleaned = after_d2.trim_start_matches(|c: char| {
                            c.is_whitespace() || matches!(c, '-' | '.' | '_' | ')' | '–' | '—')
                        });
                        if !cleaned.is_empty() && !cleaned.bytes().all(|b| b.is_ascii_digit()) {
                            return cleaned.to_string();
                        }
                    }
                }
            }
        }
    }

    if (1..=3).contains(&dlen) {
        let raw_rest = &trimmed[dlen..];
        let had_ws_before = raw_rest.starts_with(char::is_whitespace);
        let rest = raw_rest.trim_start();
        if let Some(first) = rest.chars().next() {
            if matches!(first, '-' | '.' | '_' | ')' | '–' | '—') {
                let after_sep = &rest[first.len_utf8()..];
                let had_ws_after = after_sep.starts_with(char::is_whitespace);
                let is_hyphen_compound =
                    first == '-' && dlen == 1 && !had_ws_before && !had_ws_after;
                if !is_hyphen_compound {
                    let cleaned = after_sep.trim_start_matches(|c: char| {
                        c.is_whitespace() || matches!(c, '-' | '.' | '_' | '–' | '—')
                    });
                    if !cleaned.is_empty() && !cleaned.bytes().all(|b| b.is_ascii_digit()) {
                        return cleaned.to_string();
                    }
                }
            }
        }
        if dlen == 2 && trimmed.starts_with('0') {
            if let Some(after_sp) = trimmed[2..].strip_prefix(' ') {
                let cleaned = after_sp.trim_start();
                if !cleaned.is_empty() && !cleaned.bytes().all(|b| b.is_ascii_digit()) {
                    return cleaned.to_string();
                }
            }
        }
    }
    stem
}

fn fallback_tags_from_path(file_path: &str, folder_norm: &str) -> TrackDisplayTags {
    let fname = basename_of(file_path);
    let folder_name = basename_of(folder_norm);
    TrackDisplayTags {
        title: clean_title_from_filename(&fname),
        artist: String::new(),
        album_artist: String::new(),
        album: if folder_name.is_empty() {
            "Unknown Album".to_string()
        } else {
            folder_name
        },
        has_explicit_album_tag: false,
        year: String::new(),
        track_number: parse_track_number("", &fname),
        disc_number: String::new(),
    }
}

fn apply_vorbis_tags(
    mut info: TrackDisplayTags,
    tags: &FlacVorbisTags,
    fname: &str,
) -> TrackDisplayTags {
    if !tags.title.is_empty() {
        info.title = tags.title.clone();
    }
    if !tags.artist.is_empty() {
        info.artist = tags.artist.clone();
    }
    if !tags.album_artist.is_empty() {
        info.album_artist = tags.album_artist.clone();
    }
    if !tags.album.is_empty() {
        info.album = tags.album.clone();
        info.has_explicit_album_tag = true;
    }
    info.year = parse_year(&tags.date);
    info.track_number = parse_track_number(&tags.track_number, fname);
    if !tags.disc_number.is_empty() {
        let head = tags.disc_number.split('/').next().unwrap_or("").trim();
        if !head.is_empty() && head.bytes().all(|b| b.is_ascii_digit()) {
            info.disc_number = if head.len() < 2 {
                format!("0{head}")
            } else {
                head.to_string()
            };
        } else {
            info.disc_number = head.to_string();
        }
    }
    info
}

pub fn track_display_tags_from_vorbis(
    tags: &FlacVorbisTags,
    file_path: &str,
    folder_norm: &str,
) -> TrackDisplayTags {
    let fname = basename_of(file_path);
    let base = fallback_tags_from_path(file_path, folder_norm);
    apply_vorbis_tags(base, tags, &fname)
}

pub fn read_flac_tags(file_path: &str) -> TrackDisplayTags {
    let folder_norm = parent_dir_of(file_path);
    let info = fallback_tags_from_path(file_path, &folder_norm);
    let fname = basename_of(file_path);
    let Some(tags) = flac_verifier_core::audio_io::read_audio_tags(Path::new(file_path)) else {
        return info;
    };
    apply_vorbis_tags(info, &tags, &fname)
}

// ─── Verdict / finding / tag classification (1:1 with `library_db.py`) ────────

fn bool_field(obj: Option<&Value>, key: &str) -> bool {
    obj.and_then(|v| v.get(key))
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
}

pub fn normalize_score_pct(raw_score: Option<&Value>) -> Option<f64> {
    let v = raw_score?;
    if v.is_boolean() || v.is_null() {
        return None;
    }
    let val = v.as_f64()?;
    if !val.is_finite() {
        return None;
    }
    if (0.0..=1.0).contains(&val) {
        Some(round_half_even(val * 100.0, 1))
    } else {
        Some(round_half_even(val.clamp(0.0, 100.0), 1))
    }
}

pub fn classify_verdict(result: &Value) -> (String, &'static str) {
    let md5_state = result
        .get("md5")
        .and_then(|m| m.get("estado"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    if md5_state == "mismatch" {
        return ("CORRUPT MD5".to_string(), "bad");
    }
    if let Some(err) = result.get("error").and_then(|v| v.as_str()) {
        if !err.is_empty() {
            if err.to_ascii_lowercase().contains("silence") {
                return ("indeterminate".to_string(), "neutral");
            }
            return ("ERROR".to_string(), "bad");
        }
    }
    let verdict = result
        .get("veredicto")
        .and_then(|v| v.as_str())
        .unwrap_or("indeterminate")
        .to_string();
    let cls = match verdict.as_str() {
        "GENUINE LOSSLESS" | "PROBABLY LOSSLESS" => "ok",
        "SUSPICIOUS" => "warn",
        "PROBABLE UPSCALE" => "bad",
        _ => "neutral",
    };
    (verdict, cls)
}

fn format_sr_khz(sr: i64) -> String {
    if sr % 1000 == 0 {
        format!("{}k", sr / 1000)
    } else {
        format!("{:.1}k", (sr as f64) / 1000.0)
    }
}

pub fn extract_finding_codes(result: &Value) -> Vec<String> {
    let mut codes: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut add = |code: &str| {
        if !code.is_empty() && seen.insert(code.to_string()) {
            codes.push(code.to_string());
        }
    };

    let spectrum = result.get("esp");
    let esp_map = spectrum.and_then(|v| v.as_object());
    let meta = result.get("meta");
    let bdi = result.get("bdi");
    let forensic = bdi.and_then(|b| b.get("forense_bits"));
    let md5 = result.get("md5");
    let sr = meta
        .and_then(|m| m.get("sample_rate"))
        .and_then(|v| v.as_i64())
        .unwrap_or(0);

    let top_codes = result.get("finding_codes").and_then(|v| v.as_array());
    let esp_codes = spectrum
        .and_then(|s| s.get("finding_codes"))
        .and_then(|v| v.as_array());
    let has_authoritative_codes = top_codes.is_some() || esp_codes.is_some();

    if let Some(arr) = top_codes {
        for raw in arr {
            if let Some(s) = raw.as_str() {
                add(s);
            }
        }
    }
    if let Some(arr) = esp_codes {
        for raw in arr {
            if let Some(s) = raw.as_str() {
                add(s);
            }
        }
    }

    // Only reconstruct finding codes from raw flags for legacy payloads that
    // predate `flac-verifier-core` emitting `esp.finding_codes`.
    if !has_authoritative_codes {
        if bool_field(spectrum, "mdct_lattice_detected") {
            add("lapped_codec_lattice");
        }
        if bool_field(spectrum, "corte_artificial")
            && !(bool_field(spectrum, "rolloff_analogico_genuino")
                || bool_field(spectrum, "es_transferencia_dsd"))
        {
            let is_hires_source_nyq = esp_map.is_some_and(|m| {
                flac_verifier_core::verdict::is_hires_source_nyquist_cutoff(sr, m)
            });
            add(if is_hires_source_nyq {
                "hires_upscale_cutoff"
            } else {
                "artificial_cutoff"
            });
        }
        if bool_field(spectrum, "sospecha_corte_opus_20k")
            && !(bool_field(spectrum, "es_transferencia_dsd")
                || bool_field(spectrum, "rolloff_analogico_genuino"))
            && esp_map.is_some_and(|m| {
                let (_, other, sub) = flac_verifier_core::verdict::opus_corroboration_flags(m);
                other || sub
            })
        {
            add("opus_20k_cutoff");
        }
        if bool_field(spectrum, "sbr_qmf_detectado")
            && !bool_field(spectrum, "sospecha_excitador_armonico")
        {
            add("sbr_replica");
        }
        if bool_field(spectrum, "islas_mdct_sfb21") {
            add("mp3_sfb21_islands");
        }
        if bool_field(spectrum, "modulacion_psicoacustica_20k") {
            add("psychoacoustic_mod_20k");
        }
        if bool_field(spectrum, "sospecha_joint_stereo") {
            add("joint_stereo_collapse");
        }
        if bool_field(spectrum, "stereo_phase_coupling") {
            add("stereo_phase_coupling");
        }
        if bool_field(spectrum, "sospecha_excitador_armonico") {
            add("exciter_rectification");
        }
        if bool_field(spectrum, "clipping_reconstruccion_lossy") {
            add("gibbs_lossy_clipping");
        }
        if bool_field(spectrum, "muro_brickwall_nyquist") {
            add("nyquist_brickwall");
        }
        if bool_field(spectrum, "espejo_aliasing_detectado") {
            add("aliasing_mirror");
        }
        if bool_field(spectrum, "neural_vocoder_detected") {
            add("neural_vocoder_artifacts");
        }
        if esp_map.is_some_and(flac_verifier_core::verdict::has_confirmed_spectral_folding)
            && !bool_field(spectrum, "sbr_qmf_detectado")
            && !bool_field(spectrum, "sospecha_excitador_armonico")
        {
            add("spectral_folding_bwe");
        }
        if bool_field(bdi, "aplica") {
            let state = bdi
                .and_then(|b| b.get("lsbs").or_else(|| b.get("estado")))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            if bool_field(forensic, "es_padded_16_en_24") {
                add("padded_16_in_24");
            }
            if bool_field(forensic, "es_16bit_dither_en_24") {
                add("dither_16_in_24");
            }
            if bool_field(forensic, "es_24bit_escalado_en_peine") {
                add("gain_comb_24");
            }
            if state == "empty" {
                add("empty_lsbs");
            } else if state == "partial" {
                add("partial_lsbs");
            }
            if bool_field(spectrum, "noise_shaped_16_in_24")
                && state != "empty"
                && !bool_field(forensic, "es_padded_16_en_24")
                && !bool_field(forensic, "es_16bit_dither_en_24")
                && !bool_field(forensic, "es_24bit_escalado_en_peine")
            {
                add("noise_shaped_16_in_24");
            }
        }
    }

    if md5.and_then(|m| m.get("estado")).and_then(|v| v.as_str()) == Some("mismatch") {
        add("corrupt_md5");
    }
    if result.get("album_coherence_action").and_then(|v| v.as_str()) == Some("convicted_lossy")
        || bool_field(Some(result), "coherencia_album_lossy")
    {
        add("album_lossy_consistency");
    }
    codes
}

fn is_non_corrupt_container_rejection(err: &str) -> bool {
    err == flac_verifier_core::alac_io::ERR_AAC_IN_M4A
        || err == flac_verifier_core::wavpack_io::ERR_WAVPACK_HYBRID_NO_WVC
        || err.starts_with("Unsupported non-ALAC codec inside .m4a container")
        || err == "WavPack DSD streams are not supported (PCM only)"
}

pub fn is_corrupt_or_decode_error(result: &Value) -> bool {
    if result
        .get("md5")
        .and_then(|m| m.get("estado"))
        .and_then(|v| v.as_str())
        == Some("mismatch")
    {
        return true;
    }
    if bool_field(Some(result), "cancelled") {
        return false;
    }
    if let Some(err) = result.get("error").and_then(|v| v.as_str()) {
        let trimmed = err.trim();
        if !trimmed.is_empty()
            && !trimmed.to_ascii_lowercase().contains("silence")
            && !is_non_corrupt_container_rejection(trimmed)
        {
            return true;
        }
    }
    false
}

pub fn has_nonstandard_flac_wrapper(result: &Value) -> bool {
    result
        .get("notes")
        .and_then(|v| v.as_array())
        .is_some_and(|arr| {
            arr.iter().any(|n| {
                n.as_str()
                    .is_some_and(|s| s.contains("Non-standard FLAC wrapper detected"))
            })
        })
}

fn backfill_v441_smart_tags_locked(conn: &Connection) -> Result<(), String> {
    let already_done: bool = conn
        .query_row(
            "SELECT value FROM schema_meta WHERE key = 'smart_tags_v441_backfill'",
            [],
            |r| r.get::<_, String>(0),
        )
        .map(|v| v == "1")
        .unwrap_or(false);
    if already_done {
        return Ok(());
    }

    conn.execute_batch("BEGIN IMMEDIATE")
        .map_err(|e| format!("v441 smart_tags backfill begin: {e}"))?;
    let res = (|| -> Result<(), rusqlite::Error> {
        let candidates: Vec<(i64, String, String)> = {
            let mut st = conn.prepare(
                "SELECT id, smart_tags_json, raw_result_json
                 FROM tracks
                 WHERE verdict = 'ERROR'
                    OR md5_status = 'mismatch'
                    OR (LOWER(filename) LIKE '%.flac'
                        AND raw_result_json LIKE '%Non-standard FLAC wrapper detected%')",
            )?;
            let rows = st.query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })?;
            rows.flatten().collect()
        };

        let mut upd = conn.prepare("UPDATE tracks SET smart_tags_json = ?1 WHERE id = ?2")?;
        for (tid, st_json, raw_json) in candidates {
            let Ok(raw_val) = serde_json::from_str::<Value>(&raw_json) else {
                continue;
            };
            let mut tags: Vec<String> = serde_json::from_str(&st_json).unwrap_or_default();
            let mut changed = false;
            if is_corrupt_or_decode_error(&raw_val) && !tags.iter().any(|t| t == "corrupt_md5") {
                tags.push("corrupt_md5".to_string());
                changed = true;
            }
            if has_nonstandard_flac_wrapper(&raw_val)
                && !tags.iter().any(|t| t == "nonstandard_wrapper")
            {
                tags.push("nonstandard_wrapper".to_string());
                changed = true;
            }
            if changed {
                let updated_json = serde_json::to_string(&tags).unwrap_or_else(|_| "[]".into());
                upd.execute(params![updated_json, tid])?;
            }
        }
        conn.execute(
            "INSERT INTO schema_meta(key, value) VALUES('smart_tags_v441_backfill', '1')
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            [],
        )?;
        Ok(())
    })();

    match res {
        Ok(()) => {
            if let Err(e) = conn.execute_batch("COMMIT") {
                let _ = conn.execute_batch("ROLLBACK");
                return Err(format!("v441 smart_tags backfill commit: {e}"));
            }
            Ok(())
        }
        Err(e) => {
            let _ = conn.execute_batch("ROLLBACK");
            Err(format!("v441 smart_tags backfill failed: {e}"))
        }
    }
}

pub fn derive_smart_tags(
    result: &Value,
    finding_codes: &[String],
    verdict_class: &str,
) -> Vec<String> {
    let has_any = |list: &[&str]| finding_codes.iter().any(|c| list.contains(&c.as_str()));
    let meta = result.get("meta");
    let spectrum = result.get("esp");
    let sr = meta
        .and_then(|m| m.get("sample_rate"))
        .and_then(|v| v.as_i64())
        .unwrap_or(0);
    let ceiling = spectrum.and_then(|s| s.get("techo_hz")).and_then(|v| v.as_f64());

    let mut tags = Vec::new();
    if has_any(LOSSY_FINDING_CODES) {
        tags.push("lossy".to_string());
    }
    let mut is_hires_upscaled = has_any(HIRES_UPSCALE_CODES);
    if !is_hires_upscaled
        && sr > 48000
        && matches!(verdict_class, "bad" | "warn")
        && ceiling.is_some_and(|c| c > 0.0 && c <= 25000.0)
    {
        is_hires_upscaled = true;
    }
    if is_hires_upscaled {
        tags.push("hires_upscaled".to_string());
    }
    if has_any(FAKE_24BIT_CODES) {
        tags.push("fake_24bit".to_string());
    }
    if has_any(AI_NEURAL_CODES) {
        tags.push("ai_neural".to_string());
    }
    if is_corrupt_or_decode_error(result) || finding_codes.iter().any(|c| c == "corrupt_md5") {
        tags.push("corrupt_md5".to_string());
    }
    if has_nonstandard_flac_wrapper(result) {
        tags.push("nonstandard_wrapper".to_string());
    }
    tags
}

pub fn derive_primary_finding(
    result: &Value,
    finding_codes: &[String],
    verdict: &str,
    verdict_class: &str,
) -> String {
    if result
        .get("md5")
        .and_then(|m| m.get("estado"))
        .and_then(|v| v.as_str())
        == Some("mismatch")
    {
        return "Corrupt MD5".to_string();
    }
    if let Some(err) = result.get("error").and_then(|v| v.as_str()) {
        if !err.is_empty() {
            if err.to_ascii_lowercase().contains("silence") {
                return "Digital silence".to_string();
            }
            if err == flac_verifier_core::alac_io::ERR_AAC_IN_M4A {
                return "Lossy AAC (.m4a)".to_string();
            }
            if err == flac_verifier_core::wavpack_io::ERR_WAVPACK_HYBRID_NO_WVC {
                return "WavPack hybrid (no .wvc)".to_string();
            }
            return "Decode error".to_string();
        }
    }

    let spectrum = result.get("esp");
    let meta = result.get("meta");
    let sr = meta
        .and_then(|m| m.get("sample_rate"))
        .and_then(|v| v.as_i64())
        .unwrap_or(0);
    let bits = meta
        .and_then(|m| m.get("bits_per_sample"))
        .and_then(|v| v.as_i64())
        .unwrap_or(0);
    let has_code = |code: &str| finding_codes.iter().any(|c| c == code);
    let coh = result
        .get("album_coherence_action")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    if has_code("neural_vocoder_artifacts") {
        if let Some(sp) = spectrum
            .and_then(|s| s.get("vocoder_comb_spacing_hz"))
            .and_then(|v| v.as_f64())
        {
            if sp > 0.0 {
                return if sp >= 1000.0 {
                    format!("AI · {:.1}k comb", sp / 1000.0)
                } else {
                    format!("AI · {sp:.0} Hz comb")
                };
            }
        }
        return "AI · Neural vocoder".to_string();
    }
    if has_code("spectral_folding_bwe") {
        return "Spectral folding BWE".to_string();
    }
    if has_code("lapped_codec_lattice") {
        let fam = spectrum
            .and_then(|s| s.get("mdct_lattice_family"))
            .and_then(|v| v.as_str())
            .unwrap_or("MDCT");
        let head = fam.split('(').next().unwrap_or(fam).trim();
        return if head.is_empty() {
            fam.to_string()
        } else {
            head.to_string()
        };
    }
    if has_code("sbr_replica") {
        return "HE-AAC SBR".to_string();
    }
    if has_code("exciter_rectification") {
        return "Harmonic exciter / SBR".to_string();
    }
    if has_code("nyquist_brickwall") {
        if let Some(c) = spectrum.and_then(|s| s.get("techo_hz")).and_then(|v| v.as_f64()) {
            if c > 0.0 {
                return format!("Brickwall {:.1} kHz", c / 1000.0);
            }
        }
        return "Nyquist brickwall".to_string();
    }
    if has_code("aliasing_mirror") {
        return "Aliasing mirror".to_string();
    }
    if has_code("padded_16_in_24") {
        return "16-in-24 padded".to_string();
    }
    if has_code("dither_16_in_24") {
        return "16-in-24 dither".to_string();
    }
    if has_code("gain_comb_24") {
        return "24-bit gain comb".to_string();
    }
    if has_code("empty_lsbs") {
        return "Empty LSBs".to_string();
    }
    if has_code("noise_shaped_16_in_24") {
        return "16-in-24 shaped".to_string();
    }
    if has_code("mp3_sfb21_islands") {
        return "MP3 sfb21".to_string();
    }
    if has_code("opus_20k_cutoff") {
        return "20 kHz shelf".to_string();
    }
    if has_code("hires_upscale_cutoff") {
        let fc = spectrum
            .and_then(|s| s.get("frecuencia_corte").or_else(|| s.get("techo_hz")))
            .and_then(|v| v.as_f64());
        return match fc {
            Some(f) if f > 0.0 => format!("Source Nyquist {:.1}k", f / 1000.0),
            _ => "Source Nyquist".to_string(),
        };
    }
    if has_code("artificial_cutoff") {
        let fc = spectrum
            .and_then(|s| s.get("frecuencia_corte").or_else(|| s.get("techo_hz")))
            .and_then(|v| v.as_f64());
        return match fc {
            Some(f) if f > 0.0 => format!("Cut-off {:.1} kHz", f / 1000.0),
            _ => "Codec cut-off".to_string(),
        };
    }
    if has_code("joint_stereo_collapse") || has_code("stereo_phase_coupling") {
        return "Stereo collapse".to_string();
    }
    if has_code("hires_no_ultrasonic") || has_code("hires_below_cd") {
        if let Some(c) = spectrum.and_then(|s| s.get("techo_hz")).and_then(|v| v.as_f64()) {
            if c > 0.0 {
                return format!("No ultrasonic ({:.1}k)", c / 1000.0);
            }
        }
        return "No ultrasonic".to_string();
    }
    if has_code("container_not_backed") {
        return "Band-limited container".to_string();
    }
    if has_code("low_spectral_ceiling") {
        return "Low ceiling".to_string();
    }
    if has_code("cutoff_jitter") {
        return "Cut-off jitter".to_string();
    }
    if has_code("partial_lsbs") {
        return "Partial LSBs".to_string();
    }
    if coh == "convicted_hires_upscale" {
        return "Album Hi-Res upscale".to_string();
    }
    if coh == "convicted_lossy" || has_code("album_lossy_consistency") {
        return "Album lossy match".to_string();
    }
    if verdict_class == "ok" {
        if verdict == "PROBABLY LOSSLESS" {
            if coh == "rescued_lossless" || bool_field(Some(result), "coherencia_album") {
                return "Album-verified".to_string();
            }
            if bool_field(spectrum, "decaimiento_acustico_suave")
                || bool_field(spectrum, "rolloff_banda_limitada_genuina")
            {
                return "Acoustic / archival".to_string();
            }
            return "Likely lossless".to_string();
        }
        if bool_field(spectrum, "es_transferencia_dsd") {
            return "DSD transfer".to_string();
        }
        if bits >= 24 && sr >= 88200 {
            return format!("Native {bits}/{}", format_sr_khz(sr));
        }
        if sr == 44100 && bits == 16 {
            return "Clean CD".to_string();
        }
        return "Clean".to_string();
    }
    if verdict_class == "neutral" {
        return "Indeterminate".to_string();
    }
    "Check evidence".to_string()
}

fn classify_note_level(text: &str, verdict_class: &str) -> &'static str {
    let low = text.to_ascii_lowercase();
    if CAUTIONARY_NOTE_TOKENS.iter().any(|tok| low.contains(tok)) {
        return "neutral";
    }
    if matches!(verdict_class, "bad" | "warn") {
        return "neutral";
    }
    "ok"
}

pub fn build_evidence_items(result: &Value) -> Vec<Value> {
    let (_, verdict_class) = classify_verdict(result);
    let mut items = Vec::new();
    if let Some(err) = result.get("error").and_then(|v| v.as_str()) {
        if !err.is_empty() {
            items.push(json!({"level": "bad", "text": err}));
        }
    }
    if let Some(arr) = result.get("problemas").and_then(|v| v.as_array()) {
        for p in arr {
            if let Some(s) = p.as_str() {
                items.push(json!({"level": "bad", "text": s}));
            }
        }
    }
    if let Some(arr) = result.get("notes").and_then(|v| v.as_array()) {
        for n in arr {
            if let Some(s) = n.as_str() {
                items.push(json!({"level": classify_note_level(s, verdict_class), "text": s}));
            }
        }
    }
    if items.is_empty() {
        if let Some(arr) = result.get("evidencias_forenses").and_then(|v| v.as_array()) {
            for e in arr {
                if let Some(s) = e.as_str() {
                    items.push(json!({"level": classify_note_level(s, verdict_class), "text": s}));
                }
            }
        }
    }
    items
}

pub fn summarize_album_coherence(results: &[Value]) -> String {
    let refs: Vec<&Value> = results.iter().collect();
    summarize_album_coherence_refs(&refs)
}

fn summarize_album_coherence_refs(results: &[&Value]) -> String {
    if results.is_empty() {
        return String::new();
    }
    let mut convicted_lossy = 0usize;
    let mut convicted_hires = 0usize;
    let mut rescued = 0usize;
    let mut bad = 0usize;
    let mut warn = 0usize;
    let mut neutral = 0usize;
    let mut ar_ok = 0usize;
    let mut genuine = 0usize;

    for &r in results {
        let act = r
            .get("album_coherence_action")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let (verdict, cls) = classify_verdict(r);
        if verdict == "GENUINE LOSSLESS" {
            genuine += 1;
        }
        if act == "convicted_lossy" || bool_field(Some(r), "coherencia_album_lossy") {
            convicted_lossy += 1;
        }
        if act == "convicted_hires_upscale" {
            convicted_hires += 1;
        }
        if act == "rescued_lossless"
            || (bool_field(Some(r), "coherencia_album")
                && act != "convicted_lossy"
                && act != "convicted_hires_upscale"
                && !bool_field(Some(r), "coherencia_album_lossy")
                && cls == "ok")
        {
            rescued += 1;
        }
        if cls == "bad" {
            bad += 1;
        } else if cls == "warn" {
            warn += 1;
        } else if cls == "neutral" {
            neutral += 1;
        }
        if bool_field(r.get("accuraterip"), "aplica")
            && bool_field(r.get("accuraterip"), "sector_aligned")
        {
            ar_ok += 1;
        }
    }

    let total = results.len();
    if bad == 0 && warn == 0 {
        if neutral == total {
            return if total == 1 {
                "Track indeterminate (not verified)".to_string()
            } else {
                format!("All {total} track(s) indeterminate (not verified)")
            };
        }
        if neutral > 0 {
            return format!("{neutral} of {total} track(s) indeterminate (not verified)");
        }
        if rescued > 0 {
            return format!("Album verified · {rescued} acoustic track(s) confirmed by coherence");
        }
        let all_genuine = genuine == total;
        if ar_ok == total && total > 0 {
            return match (total, all_genuine) {
                (1, true) => {
                    "CDDA sector-aligned (offline AccurateRip CRC computed) · track verified lossless"
                        .to_string()
                }
                (1, false) => {
                    "CDDA sector-aligned (offline AccurateRip CRC computed) · track probably lossless"
                        .to_string()
                }
                (_, true) => {
                    "CDDA sector-aligned (offline AccurateRip CRC computed) · all tracks verified lossless"
                        .to_string()
                }
                (_, false) => {
                    "CDDA sector-aligned (offline AccurateRip CRC computed) · all tracks lossless or probably lossless"
                        .to_string()
                }
            };
        }
        return match (total, all_genuine) {
            (1, true) => "Track verified lossless".to_string(),
            (1, false) => "Track probably lossless".to_string(),
            (_, true) => "All tracks verified lossless".to_string(),
            (_, false) => "All tracks lossless or probably lossless".to_string(),
        };
    }
    if convicted_lossy > 0 {
        return format!("Lossy album quorum · {bad} of {total} track(s) flagged");
    }
    if convicted_hires > 0 {
        return format!("Upscaled Hi-Res album quorum · {bad} of {total} track(s) flagged");
    }
    if bad > 0 {
        return format!("Mixed provenance · {bad} of {total} track(s) flagged");
    }
    format!("{warn} of {total} track(s) marked suspicious")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sqlite_wal_crud_review_and_smart_tags_parity() {
        let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("target")
            .join("test_library_db");
        let _ = fs::remove_dir_all(&dir);
        let db_path = dir.join("library.db");
        let db = LibraryDb::open(Some(&db_path.to_string_lossy())).unwrap();
        assert_eq!(db.schema_version(), SCHEMA_VERSION);

        let root = db.add_root(&dir.to_string_lossy(), Some("TestRoot")).unwrap();
        let root_id = root["id"].as_i64().unwrap();

        let album_dir = dir.join("Artist - Album");
        fs::create_dir_all(&album_dir).unwrap();
        let results = vec![
            json!({
                "archivo": "01 - Track One.flac",
                "ruta": album_dir.join("01 - Track One.flac").to_string_lossy(),
                "veredicto": "GENUINE LOSSLESS",
                "score": 0.92,
                "dr": 11.4,
                "meta": {"sample_rate": 96000, "bits_per_sample": 24},
                "md5": {"estado": "ok"},
                "esp": {"techo_hz": 41200.0},
                "problemas": [],
                "notes": ["Full ultrasonic content up to 41.2 kHz"],
            }),
            json!({
                "archivo": "02 - Transcode.flac",
                "ruta": album_dir.join("02 - Transcode.flac").to_string_lossy(),
                "veredicto": "PROBABLE UPSCALE",
                "score": 0.15,
                "dr": 8.0,
                "meta": {"sample_rate": 44100, "bits_per_sample": 16},
                "md5": {"estado": "ok"},
                "esp": {
                    "techo_hz": 16200.0,
                    "mdct_lattice_detected": true,
                    "mdct_lattice_family": "PQMF-576 (MP3)",
                    "mdct_lattice_snr": 18.4,
                },
                "problemas": ["PQMF-576 (MP3) lattice detected"],
                "notes": [],
            }),
        ];

        let alb = db
            .upsert_album_results(
                &album_dir.to_string_lossy(),
                &results,
                "17.3",
                Some(root_id),
                Some("0123456789abcdef"),
                true,
                false,
            )
            .unwrap();
        assert_eq!(alb["track_count"], 2);
        assert_eq!(alb["flagged_count"], 1);
        assert_eq!(alb["cover_hash"], "0123456789abcdef");

        let counts = db.get_sidebar_counts();
        assert_eq!(counts["albums"], 1);
        assert_eq!(counts["tracks"], 2);
        assert_eq!(counts["genuine"], 1);
        assert_eq!(counts["flagged"], 1);
        assert_eq!(counts["lossy"], 1);

        let lossy_tracks = db.query_tracks(&TrackQuery {
            view: "lossy".into(),
            ..Default::default()
        });
        assert_eq!(lossy_tracks.len(), 1);
        assert_eq!(lossy_tracks[0]["primary_finding"], "PQMF-576");
        let tid = lossy_tracks[0]["id"].as_i64().unwrap();

        let rev = db.set_track_reviewed(tid, true, "known vinyl bonus").unwrap();
        assert_eq!(rev["reviewed"], true);
        let counts2 = db.get_sidebar_counts();
        assert_eq!(counts2["flagged"], 0);
        assert_eq!(counts2["reviewed"], 1);

        drop(db);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn v2_upgrade_builds_covering_indexes_and_left_join_outdated_and_palette_match() {
        let dir = std::env::temp_dir().join(format!(
            "flac_verifier_db_v2_idx_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        let _ = fs::create_dir_all(&dir);
        let db_path = dir.join("library.db");

        // 1. Seed a v2 database, then drop the 3 new covering indexes to simulate a pre-existing v2 DB.
        {
            let db = LibraryDb::open(db_path.to_str()).expect("open db");
            for a_idx in 0..4usize {
                let alb_dir = dir.join(format!("Album {a_idx}"));
                let _ = fs::create_dir_all(&alb_dir);
                let t1 = alb_dir.join("01 - Main.flac");
                let t2 = alb_dir.join("02 - Interlude.flac");
                let _ = fs::write(&t1, b"fLaC");
                let _ = fs::write(&t2, b"fLaC");

                let (v1, s1) = if a_idx == 0 {
                    ("PROBABLE UPSCALE", 0.15)
                } else {
                    ("GENUINE LOSSLESS", 0.96)
                };
                let (v2, s2) = if a_idx <= 1 {
                    ("INDETERMINATE", 0.50)
                } else {
                    ("GENUINE LOSSLESS", 0.94)
                };
                let results = vec![
                    json!({
                        "archivo": "01 - Main.flac",
                        "ruta": t1.to_string_lossy(),
                        "veredicto": v1,
                        "score": s1,
                        "meta": {"sample_rate": 44100, "bits_per_sample": 16},
                        "md5": {"estado": "ok"},
                        "esp": {"techo_hz": 20500.0},
                        "problemas": [],
                        "notes": [],
                    }),
                    json!({
                        "archivo": "02 - Interlude.flac",
                        "ruta": t2.to_string_lossy(),
                        "veredicto": v2,
                        "score": s2,
                        "meta": {"sample_rate": 44100, "bits_per_sample": 16},
                        "md5": {"estado": "ok"},
                        "esp": {"techo_hz": 12000.0},
                        "problemas": [],
                        "notes": [],
                    }),
                ];
                let ver = if a_idx < 3 { "17.5" } else { "18.0" };
                db.upsert_album_results(
                    &alb_dir.to_string_lossy(),
                    &results,
                    ver,
                    None,
                    None,
                    true,
                    false,
                )
                .unwrap();
            }
            let conn = db.conn.lock().unwrap();
            conn.execute_batch(
                "DROP INDEX IF EXISTS idx_tracks_verdict_rev_album;
                 DROP INDEX IF EXISTS idx_tracks_album_agg;
                 DROP INDEX IF EXISTS idx_tracks_sidebar_cover;",
            )
            .unwrap();
        }

        // 2. Re-open existing v2 DB: ensure_schema must idempotently create all 3 covering indexes.
        let db = LibraryDb::open(db_path.to_str()).expect("reopen upgraded v2 db");
        {
            let conn = db.conn.lock().unwrap();
            for idx_name in [
                "idx_tracks_verdict_rev_album",
                "idx_tracks_album_agg",
                "idx_tracks_sidebar_cover",
            ] {
                let exists: i64 = conn
                    .query_row(
                        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'index' AND name = ?1",
                        params![idx_name],
                        |r| r.get(0),
                    )
                    .unwrap();
                assert_eq!(exists, 1, "expected covering index {idx_name}");
            }
        }

        // 3. Verify `list_outdated_albums` (LEFT JOIN indeterminate_count) & `flagged_only`.
        let outdated_all = db.list_outdated_albums("18.0", false);
        assert_eq!(outdated_all.len(), 3);
        let outdated_flagged = db.list_outdated_albums("18.0", true);
        assert_eq!(outdated_flagged.len(), 1);
        assert_eq!(outdated_flagged[0]["flagged_count"], 1);
        assert_eq!(outdated_flagged[0]["indeterminate_count"], 1);

        // 4. Verify `query_albums` and `get_album` agree on `indeterminate_count` before/after review.
        let albums = db.query_albums(None, "all", "", "title", false);
        assert_eq!(albums.len(), 4);
        assert_eq!(albums[0]["indeterminate_count"], 1);
        assert_eq!(albums[1]["indeterminate_count"], 1);
        assert_eq!(albums[2]["indeterminate_count"], 0);
        assert_eq!(albums[3]["indeterminate_count"], 0);
        let a1_id = albums[1]["id"].as_i64().unwrap();
        assert_eq!(db.get_album(a1_id).unwrap()["indeterminate_count"], 1);

        let a1_tracks = db.query_tracks(&TrackQuery {
            album_id: Some(a1_id),
            verdict_pill: "neutral".into(),
            ..Default::default()
        });
        assert_eq!(a1_tracks.len(), 1);
        db.set_track_reviewed(a1_tracks[0]["id"].as_i64().unwrap(), true, "silent interlude")
            .unwrap();
        assert_eq!(db.get_album(a1_id).unwrap()["indeterminate_count"], 0);

        // 5. Verify `search_command_palette` enforces pushed-down LIMIT.
        let palette = db.search_command_palette("Album", 2);
        assert_eq!(palette["albums"].as_array().unwrap().len(), 2);

        // 6. Verify `query_tracks_with_pills` matches full scan across pills, pagination, and unknown pills.
        let all_ref = db.query_tracks(&TrackQuery {
            sort_by: "num".into(),
            ..Default::default()
        });
        let (page, total, pills) = db.query_tracks_with_pills(&TrackQuery {
            verdict_pill: "all".into(),
            sort_by: "num".into(),
            limit: Some(2),
            offset: 1,
            ..Default::default()
        });
        assert_eq!(total, all_ref.len());
        assert_eq!(pills["all"].as_u64().unwrap() as usize, all_ref.len());
        assert_eq!(pills["bad"].as_u64().unwrap(), 1);
        assert_eq!(pills["ok"].as_u64().unwrap(), 5);
        assert_eq!(page.len(), 2);
        assert_eq!(page[0]["id"], all_ref[1]["id"]);
        assert_eq!(page[1]["id"], all_ref[2]["id"]);

        let (ok_page, ok_total, ok_pills) = db.query_tracks_with_pills(&TrackQuery {
            verdict_pill: "ok".into(),
            sort_by: "num".into(),
            limit: Some(2),
            offset: 2,
            ..Default::default()
        });
        assert_eq!(ok_total, 5);
        assert_eq!(ok_pills, pills);
        assert_eq!(ok_page.len(), 2);
        assert!(ok_page.iter().all(|t| t["verdict_class"] == "ok"));

        let (unknown_page, unknown_total, unknown_pills) = db.query_tracks_with_pills(&TrackQuery {
            verdict_pill: "nonexistent".into(),
            ..Default::default()
        });
        assert_eq!(unknown_total, 0);
        assert!(unknown_page.is_empty());
        assert_eq!(unknown_pills, pills);

        drop(db);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn single_open_bundle_tags_parity_and_batch_spec_cache_update() {
        use flac_verifier_core::flac_io::{FlacHeaderMetadataBundle, ParsedFlacHeader};

        let dir = std::env::temp_dir().join(format!(
            "flac_verifier_db_bundles_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        let _ = fs::remove_dir_all(&dir);
        let alb_dir = dir.join("Artist - SingleOpen");
        fs::create_dir_all(&alb_dir).unwrap();
        let db = LibraryDb::open(dir.join("library.db").to_str()).expect("open db");

        let vorbis = FlacVorbisTags {
            title: "Opening Movement".into(),
            artist: "Test Ensemble".into(),
            album_artist: "Test Ensemble".into(),
            album: "Single Open Suite".into(),
            date: "2024-05-01".into(),
            track_number: "1/2".into(),
            disc_number: "2/2".into(),
        };
        let t1 = alb_dir.join("01 - ignored.flac");
        let t2 = alb_dir.join("02 - Fallback.flac");
        let tags1 = track_display_tags_from_vorbis(
            &vorbis,
            &t1.to_string_lossy(),
            &alb_dir.to_string_lossy(),
        );
        assert_eq!(tags1.title, "Opening Movement");
        assert_eq!(tags1.album, "Single Open Suite");
        assert!(tags1.has_explicit_album_tag);
        assert_eq!(tags1.year, "2024");
        assert_eq!(tags1.track_number, "01");
        assert_eq!(tags1.disc_number, "02");

        let bundle1 = FlacHeaderMetadataBundle {
            header: ParsedFlacHeader {
                sample_rate: 96000,
                channels: 2,
                bits_per_sample: 24,
                total_samples: 96000,
                md5_bytes: [0u8; 16],
                vendor: None,
                album_tag: Some("Single Open Suite".into()),
                audio_data_offset: 42,
                ..Default::default()
            },
            tags: vorbis,
            first_picture: None,
        };
        let results = vec![
            json!({
                "archivo": "01 - ignored.flac",
                "ruta": t1.to_string_lossy(),
                "veredicto": "GENUINE LOSSLESS",
                "score": 0.98,
                "meta": {"sample_rate": 96000, "bits_per_sample": 24},
                "md5": {"estado": "match"},
                "esp": {"techo_hz": 44000.0},
                "problemas": [],
                "notes": [],
            }),
            json!({
                "archivo": "02 - Fallback.flac",
                "ruta": t2.to_string_lossy(),
                "veredicto": "GENUINE LOSSLESS",
                "score": 0.97,
                "meta": {"sample_rate": 96000, "bits_per_sample": 24},
                "md5": {"estado": "match"},
                "esp": {"techo_hz": 44000.0},
                "problemas": [],
                "notes": [],
            }),
        ];
        let bundles = vec![Some(bundle1), None];
        let spec_paths = vec![Some(dir.join("specs/t1.specz").to_string_lossy().into_owned()), None];

        let albs = db
            .upsert_folder_results_with_bundles(
                &alb_dir.to_string_lossy(),
                &results,
                "18.0",
                None,
                true,
                true,
                Some(&bundles),
                Some(&spec_paths),
                |_paths, _idxs, _sidecar| Some("0123456789abcdef".into()),
            )
            .expect("upsert with bundles");
        assert_eq!(albs.len(), 1);
        assert_eq!(albs[0]["title"], "Single Open Suite");
        assert_eq!(albs[0]["artist"], "Test Ensemble");
        assert_eq!(albs[0]["year"], "2024");

        let rows = db.get_album_raw_results(albs[0]["id"].as_i64().unwrap());
        assert_eq!(rows.len(), 2);
        // Track 2 has disc_number="" -> COALESCE(...,1) sorts before disc 2 ("02")
        let t1_row = rows.iter().find(|r| r.1.ends_with("01 - ignored.flac")).unwrap();
        let t2_row = rows.iter().find(|r| r.1.ends_with("02 - Fallback.flac")).unwrap();
        assert!(t1_row.2.as_deref().unwrap().ends_with("t1.specz"));
        assert!(t2_row.2.is_none());

        let updated = db.batch_update_track_spec_cache(&[(
            t2_row.0,
            dir.join("specs/t2.specz").to_string_lossy().into_owned(),
        )]);
        assert_eq!(updated, 1);
        let t2_after = db.get_track(t2_row.0, false).unwrap();
        assert!(t2_after["spec_cache_path"].as_str().unwrap().ends_with("t2.specz"));

        let csv_path = dir.join("export.csv");
        assert_eq!(
            db.export_tracks_csv(&csv_path.to_string_lossy(), &TrackQuery::default())
                .unwrap(),
            2
        );
        assert!(csv_path.is_file());

        drop(db);
        let _ = fs::remove_dir_all(&dir);
    }
}
