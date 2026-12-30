// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 FLAC VERIFIER Contributors
//! Integration tests for SQLite WAL library persistence, schema v1, portable
//! data-dir resolution, Windows/UNC path normalization, all 12 forensic sidebar
//! counters, reviewed persistence, CSV formula-injection escaping, and concurrent reads.

#[path = "../../flac-verifier-core/tests/common/mod.rs"]
mod common;

use std::env;
use std::fs;
use std::sync::{Arc, Mutex};
use std::thread;

use serde_json::json;

use flac_verifier_core::report_pdf::PathPrivacyOptions;
use flac_verifier_desktop::library_db::{
    summarize_album_coherence, LibraryDb, TrackQuery, SCHEMA_VERSION,
};
#[cfg(windows)]
use flac_verifier_desktop::paths::normalize_path;
use flac_verifier_desktop::paths::{
    discover_albums, is_portable_mode, path_key, resolve_data_dir, DATA_DIR_ENV_VAR,
    PORTABLE_FLAG_NAME,
};
use flac_verifier_desktop::scan_manager::ScanManager;
use flac_verifier_desktop::settings::V3Settings;

use common::{encode_flac_f64, gen_clean_stereo_program, FlacEncodeOptions, TempTestDir};

static DATA_DIR_ENV_LOCK: Mutex<()> = Mutex::new(());

#[test]
fn portable_flag_and_env_override_and_path_key_normalization() {
    let _guard = DATA_DIR_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = TempTestDir::new("paths_portable");
    let fake_exe = dir.path().join("bin").join("FLAC_Verifier.exe");
    fs::create_dir_all(fake_exe.parent().unwrap()).unwrap();
    fs::write(&fake_exe, b"exe").unwrap();

    // Without portable.flag -> non-portable
    assert!(!is_portable_mode(Some(&fake_exe)));

    // With portable.flag beside executable -> portable mode resolves to `<exe_dir>/data`
    fs::write(fake_exe.parent().unwrap().join(PORTABLE_FLAG_NAME), b"").unwrap();
    assert!(is_portable_mode(Some(&fake_exe)));

    let prev = env::var_os(DATA_DIR_ENV_VAR);
    env::remove_var(DATA_DIR_ENV_VAR);
    let resolved_port = resolve_data_dir(None, Some(&fake_exe));
    assert!(
        resolved_port.ends_with("data"),
        "portable mode must resolve to `<exe_dir>/data`, got {resolved_port}"
    );

    // Explicit `FLAC_VERIFIER_DATA_DIR` overrides portable mode
    let override_dir = dir.path().join("custom_data");
    env::set_var(DATA_DIR_ENV_VAR, &override_dir);
    let resolved_env = resolve_data_dir(None, Some(&fake_exe));
    assert_eq!(path_key(&resolved_env), path_key(&override_dir.to_string_lossy()));

    if let Some(p) = prev {
        env::set_var(DATA_DIR_ENV_VAR, p);
    } else {
        env::remove_var(DATA_DIR_ENV_VAR);
    }

    // Windows drive / slash / case / UNC / extended prefix canonical parity
    #[cfg(windows)]
    {
        assert_eq!(path_key(r"d:/Music/Album/"), path_key(r"D:\music\album"));
        assert_eq!(path_key(r"\\?\D:\Music\Album"), path_key(r"d:\music\album"));
        assert_eq!(
            path_key(r"\\?\unc\NAS\Audio\Album\"),
            path_key(r"\\nas\audio\album")
        );
        assert_eq!(normalize_path(r"\\NAS\Audio\"), r"\\NAS\Audio");
        assert_eq!(normalize_path(r"d:\"), r"D:\");
    }
}

#[test]
fn discover_albums_ignores_appledouble_and_system_dirs() {
    let dir = TempTestDir::new("discover_albums");
    let sig = gen_clean_stereo_program(44100, 0.4, 4101);
    let flac = encode_flac_f64(&sig, &FlacEncodeOptions::new(44100, 2, 16));

    dir.write_file("Album1/01.flac", &flac);
    dir.write_file("Album1/._01.flac", &[0x00, 0x05, 0x16, 0x07, 0, 0, 0, 0]);
    dir.write_file("Album1/_spectrograms/01.flac", &flac);
    dir.write_file("@eaDir/01.flac", &flac);

    let albums = discover_albums(&dir.path().to_string_lossy());
    assert_eq!(albums.len(), 1, "only Album1 must be discovered: {albums:?}");
    assert_eq!(albums[0].flac_files.len(), 1);
    assert!(albums[0].flac_files[0].ends_with("01.flac"));
}

#[test]
fn library_db_all_12_counters_review_persistence_csv_formula_escaping_and_concurrent_wal() {
    let dir = TempTestDir::new("libdb_full");
    let db_path = dir.path().join("library.db");
    let db = Arc::new(LibraryDb::open(Some(&db_path.to_string_lossy())).expect("open LibraryDb"));
    assert_eq!(db.schema_version(), SCHEMA_VERSION);

    let root = db
        .add_root(&dir.path().to_string_lossy(), Some("Main NAS"))
        .expect("add_root");
    let root_id = root["id"].as_i64().unwrap();

    let album_dir = dir.path().join("Various - Forensic Showcase");
    fs::create_dir_all(&album_dir).unwrap();
    let f = |name: &str| album_dir.join(name).to_string_lossy().into_owned();

    let results = vec![
        // 1. Genuine lossless (24/96)
        json!({
            "archivo": "01 - Genuine HiRes.flac",
            "ruta": f("01 - Genuine HiRes.flac"),
            "veredicto": "GENUINE LOSSLESS",
            "score": 0.96,
            "dr": 12.1,
            "meta": {"sample_rate": 96000, "bits_per_sample": 24},
            "md5": {"estado": "match"},
            "esp": {"techo_hz": 41000.0},
            "finding_codes": [],
            "problemas": [],
            "notes": [],
        }),
        // 2. Lossy transcode (MDCT lattice)
        json!({
            "archivo": "02 - MP3 Transcode.flac",
            "ruta": f("02 - MP3 Transcode.flac"),
            "veredicto": "PROBABLE UPSCALE",
            "score": 0.0,
            "dr": 7.5,
            "meta": {"sample_rate": 44100, "bits_per_sample": 16},
            "md5": {"estado": "match"},
            "esp": {
                "techo_hz": 16100.0,
                "mdct_lattice_detected": true,
                "mdct_lattice_family": "PQMF-576 (MP3)",
                "finding_codes": ["lapped_codec_lattice", "artificial_cutoff"]
            },
            "problemas": ["PQMF-576 (MP3) lattice detected"],
            "notes": [],
        }),
        // 3. Hi-Res brickwall upscale
        json!({
            "archivo": "03 - Fake HiRes.flac",
            "ruta": f("03 - Fake HiRes.flac"),
            "veredicto": "PROBABLE UPSCALE",
            "score": 0.1,
            "dr": 9.0,
            "meta": {"sample_rate": 96000, "bits_per_sample": 24},
            "md5": {"estado": "match"},
            "esp": {
                "techo_hz": 22050.0,
                "muro_brickwall_nyquist": true,
                "finding_codes": ["nyquist_brickwall", "hires_upscale_cutoff"]
            },
            "problemas": ["Upscaled from a 44.1/48 kHz lossless master"],
            "notes": [],
        }),
        // 4. Fake 24-bit padded 16-in-24
        json!({
            "archivo": "04 - Padded 24bit.flac",
            "ruta": f("04 - Padded 24bit.flac"),
            "veredicto": "SUSPICIOUS",
            "score": 0.55,
            "dr": 10.2,
            "meta": {"sample_rate": 48000, "bits_per_sample": 24},
            "md5": {"estado": "match"},
            "esp": {"techo_hz": 23500.0, "finding_codes": ["padded_16_in_24"]},
            "bdi": {"aplica": true, "lsbs": "empty", "forense_bits": {"aplica": true, "es_padded_16_en_24": true}},
            "problemas": ["16-bit content zero-padded into a 24-bit container"],
            "notes": [],
        }),
        // 5. AI neural vocoder + formula-injection filename for CSV test
        json!({
            "archivo": "=SUM(A1:A2), \"quote\".flac",
            "ruta": f("=SUM(A1:A2), \"quote\".flac"),
            "veredicto": "PROBABLE UPSCALE",
            "score": 0.0,
            "dr": 8.2,
            "meta": {"sample_rate": 48000, "bits_per_sample": 16},
            "md5": {"estado": "mismatch"},
            "esp": {
                "techo_hz": 22000.0,
                "neural_vocoder_detected": true,
                "finding_codes": ["neural_vocoder_artifacts"]
            },
            "problemas": ["Neural vocoder synthesis comb detected"],
            "notes": [],
        }),
    ];

    db.upsert_album_results(
        &album_dir.to_string_lossy(),
        &results,
        "17.3",
        Some(root_id),
        Some("abcdef0123456789"),
        true,
        false,
    )
    .expect("upsert album");

    // Verify all 12 forensic sidebar counters are populated accurately
    let c = db.get_sidebar_counts();
    assert_eq!(c["albums"], 1);
    assert_eq!(c["tracks"], 5);
    assert_eq!(c["genuine"], 1);
    assert_eq!(c["flagged"], 3);
    assert_eq!(c["suspicious"], 1);
    assert_eq!(c["needs_review"], 4);
    assert_eq!(c["reviewed"], 0);
    assert_eq!(c["corrupt_md5"], 1);
    assert_eq!(c["lossy"], 1);
    assert_eq!(c["hires_upscaled"], 1);
    assert_eq!(c["fake_24bit"], 1);
    assert_eq!(c["ai_neural"], 1);

    // Mark track #2 as reviewed with a formula-like note (`+SUM(A1:A2)`) and verify persistence
    let lossy = db.query_tracks(&TrackQuery {
        view: "lossy".into(),
        ..Default::default()
    });
    assert_eq!(lossy.len(), 1);
    let t2_id = lossy[0]["id"].as_i64().unwrap();
    db.set_track_reviewed(t2_id, true, "+SUM(A1:A2) approved")
        .expect("mark reviewed");

    // Re-upsert same album with a newer engine version where track #2 is STILL flagged ->
    // `reviewed` MUST persist!
    db.upsert_album_results(
        &album_dir.to_string_lossy(),
        &results,
        "17.4",
        Some(root_id),
        Some("abcdef0123456789"),
        true,
        false,
    )
    .expect("re-upsert album");
    let c_after = db.get_sidebar_counts();
    assert_eq!(c_after["reviewed"], 1, "reviewed flag must persist across re-scan while still flagged");

    // Now upgrade track #2 to GENUINE LOSSLESS -> reviewed flag must clear automatically
    let mut upgraded = results.clone();
    upgraded[1]["veredicto"] = json!("GENUINE LOSSLESS");
    upgraded[1]["score"] = json!(0.95);
    upgraded[1]["finding_codes"] = json!([]);
    upgraded[1]["problemas"] = json!([]);
    upgraded[1]["esp"] = json!({"techo_hz": 22050.0});
    db.upsert_album_results(
        &album_dir.to_string_lossy(),
        &upgraded,
        "18.0",
        Some(root_id),
        Some("abcdef0123456789"),
        true,
        false,
    )
    .expect("upgrade album");
    assert_eq!(
        db.get_sidebar_counts()["reviewed"],
        0,
        "reviewed flag must clear when track upgrades to genuine"
    );

    // CSV export must neutralize Excel formula injection (`=`, `+`, `-`, `@`) and escape quotes/commas
    let csv_path = dir.path().join("export.csv");
    let n_csv = db
        .export_tracks_csv(&csv_path.to_string_lossy(), &TrackQuery::default())
        .expect("export_tracks_csv");
    assert_eq!(n_csv, 5);
    let csv_text = fs::read_to_string(&csv_path).unwrap();
    assert!(
        csv_text.contains("\"'=SUM(A1:A2), \"\"quote\"\"\""),
        "CSV must prefix leading `=` with single quote and escape commas/quotes:\n{csv_text}"
    );

    // JSON export produces valid pretty JSON with exact count
    let json_path = dir.path().join("export.json");
    let n_json = db
        .export_tracks_json(&json_path.to_string_lossy(), &TrackQuery::default())
        .expect("export_tracks_json");
    assert_eq!(n_json, 5);
    let exported: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&json_path).unwrap()).unwrap();
    assert_eq!(exported["count"], 5);

    // Concurrent WAL readers must not block or fail while another thread queries
    let mut handles = Vec::new();
    for _ in 0..4 {
        let db_c = Arc::clone(&db);
        handles.push(thread::spawn(move || {
            for _ in 0..20 {
                let cnt = db_c.get_sidebar_counts();
                assert_eq!(cnt["tracks"], 5);
            }
        }));
    }
    for h in handles {
        h.join().unwrap();
    }

    // Removing the root cleans up library state without panic
    assert!(db.remove_root(root_id, true).expect("remove_root"));
    assert_eq!(db.get_sidebar_counts()["tracks"], 0);
}

#[test]
fn global_track_views_group_by_album_and_preserve_numeric_track_order() {
    let dir = TempTestDir::new("libdb_album_order");
    let db_path = dir.path().join("library.db");
    let db = LibraryDb::open(Some(&db_path.to_string_lossy())).expect("open LibraryDb");

    let alb_a = dir.path().join("Alpha - First Album");
    let alb_b = dir.path().join("Beta - Second Album");
    fs::create_dir_all(&alb_a).unwrap();
    fs::create_dir_all(&alb_b).unwrap();

    let mk = |folder: &std::path::Path, file: &str, score: f64| {
        json!({
            "archivo": file,
            "ruta": folder.join(file).to_string_lossy(),
            "veredicto": "PROBABLE UPSCALE",
            "score": score,
            "meta": {"sample_rate": 96000, "bits_per_sample": 24},
            "md5": {"estado": "match"},
            "esp": {"techo_hz": 22050.0, "muro_brickwall_nyquist": true, "finding_codes": ["nyquist_brickwall"]},
            "problemas": ["Upscaled"],
            "notes": [],
        })
    };

    // Deliberately vary scores so score-sorting would interleave albums and break track order
    db.upsert_album_results(
        &alb_a.to_string_lossy(),
        &[
            mk(&alb_a, "10 - Tenth.flac", 0.0),
            mk(&alb_a, "03 - Third.flac", 0.0),
            mk(&alb_a, "06 - Sixth.flac", 0.05),
        ],
        "17.3",
        None,
        None,
        true,
        false,
    )
    .unwrap();
    db.upsert_album_results(
        &alb_b.to_string_lossy(),
        &[
            mk(&alb_b, "06 - Middle.flac", 0.0),
            mk(&alb_b, "02 - Early.flac", 0.1),
        ],
        "17.3",
        None,
        None,
        true,
        false,
    )
    .unwrap();

    let rows = db.query_tracks(&TrackQuery {
        view: "hires_upscaled".into(),
        sort_by: "num".into(),
        sort_desc: false,
        ..Default::default()
    });
    let ordered: Vec<(String, String)> = rows
        .iter()
        .map(|r| {
            (
                r["album_title"].as_str().unwrap().to_string(),
                r["track_number"].as_str().unwrap().to_string(),
            )
        })
        .collect();
    assert_eq!(
        ordered,
        vec![
            ("Alpha - First Album".into(), "03".into()),
            ("Alpha - First Album".into(), "06".into()),
            ("Alpha - First Album".into(), "10".into()),
            ("Beta - Second Album".into(), "02".into()),
            ("Beta - Second Album".into(), "06".into()),
        ],
        "global track views must keep albums grouped and tracks in numeric album order"
    );
}

#[test]
fn sqlite_v1_to_v2_migration_preserves_all_data_with_zero_loss() {
    let dir = TempTestDir::new("libdb_mig_v1_v2");
    let db_path = dir.path().join("library.db");
    let root_path = dir.path().join("MusicRoot");
    let album_path = root_path.join("Artist - Classic Album");
    fs::create_dir_all(&album_path).unwrap();
    let track1_path = album_path.join("01 - Opening.flac");
    let track2_path = album_path.join("02 - Acoustic.flac");

    // 1. Seed an exact schema v1 database (albums.folder_key UNIQUE, NO album_key column)
    {
        let conn = rusqlite::Connection::open(&db_path).expect("open raw v1 sqlite");
        conn.execute_batch(
            "PRAGMA foreign_keys = ON;
             CREATE TABLE schema_meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
             INSERT INTO schema_meta(key, value) VALUES('schema_version', '1');
             CREATE TABLE library_roots (
                 id INTEGER PRIMARY KEY AUTOINCREMENT,
                 path TEXT NOT NULL,
                 path_key TEXT NOT NULL UNIQUE,
                 label TEXT NOT NULL,
                 added_at TEXT NOT NULL,
                 last_scanned_at TEXT,
                 enabled INTEGER NOT NULL DEFAULT 1
             );
             CREATE TABLE albums (
                 id INTEGER PRIMARY KEY AUTOINCREMENT,
                 root_id INTEGER REFERENCES library_roots(id) ON DELETE SET NULL,
                 folder_path TEXT NOT NULL,
                 folder_key TEXT NOT NULL UNIQUE,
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
             CREATE TABLE tracks (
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
             );
             CREATE TABLE recent_quick_drops (
                 id INTEGER PRIMARY KEY AUTOINCREMENT,
                 path TEXT NOT NULL,
                 path_key TEXT NOT NULL,
                 label TEXT NOT NULL,
                 track_count INTEGER NOT NULL DEFAULT 0,
                 flagged_count INTEGER NOT NULL DEFAULT 0,
                 engine_version TEXT NOT NULL DEFAULT '',
                 scanned_at TEXT NOT NULL,
                 summary_json TEXT NOT NULL DEFAULT '{}'
             );",
        )
        .expect("create exact v1 schema");

        let r_str = root_path.to_string_lossy().into_owned();
        let a_str = album_path.to_string_lossy().into_owned();
        let t1_str = track1_path.to_string_lossy().into_owned();
        let t2_str = track2_path.to_string_lossy().into_owned();

        conn.execute(
            "INSERT INTO library_roots(id, path, path_key, label, added_at, enabled)
             VALUES(10, ?1, ?2, 'LegacyRoot', '2026-01-01T00:00:00Z', 1)",
            rusqlite::params![r_str, path_key(&r_str)],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO albums(
                id, root_id, folder_path, folder_key, title, artist, year, cover_hash,
                track_count, flagged_count, suspicious_count, reviewed_count,
                sample_rate, bit_depth, coherence_summary, engine_version, updated_at
             ) VALUES(
                42, 10, ?1, ?2, 'Classic Album', 'Classic Artist', '1999', '0123456789abcdef',
                2, 0, 0, 1, 44100, 16, 'All tracks verified lossless', '17.3', '2026-01-01T00:00:00Z'
             )",
            rusqlite::params![a_str, path_key(&a_str)],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO tracks(
                id, album_id, file_path, file_key, filename, track_number, disc_number,
                title, artist, file_size, file_mtime, engine_version, verdict, verdict_class,
                score, bit_depth, sample_rate, dr, ceiling_hz, md5_status,
                primary_finding, raw_result_json, reviewed, reviewed_note, reviewed_at, updated_at
             ) VALUES
             (100, 42, ?1, ?2, '01 - Opening.flac', '01', '01', 'Opening', 'Classic Artist',
              12345, 1700000000.0, '17.3', 'GENUINE LOSSLESS', 'ok', 96.0, 16, 44100, 11.2,
              22050.0, 'match', '', '{\"archivo\":\"01 - Opening.flac\"}', 0, '', NULL, '2026-01-01T00:00:00Z'),
             (101, 42, ?3, ?4, '02 - Acoustic.flac', '02', '01', 'Acoustic', 'Classic Artist',
              23456, 1700000000.0, '17.3', 'SUSPICIOUS', 'warn', 55.0, 16, 44100, 12.8,
              14000.0, 'match', 'Low ceiling', '{\"archivo\":\"02 - Acoustic.flac\"}',
              1, 'Verified vinyl master', '2026-01-02T12:34:56Z', '2026-01-01T00:00:00Z')",
            rusqlite::params![t1_str, path_key(&t1_str), t2_str, path_key(&t2_str)],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO recent_quick_drops(path, path_key, label, track_count, flagged_count, engine_version, scanned_at, summary_json)
             VALUES(?1, ?2, 'Legacy Drop', 4, 1, '17.3', '2026-01-03T00:00:00Z', '{\"album_count\":1}')",
            rusqlite::params![a_str, path_key(&a_str)],
        )
        .unwrap();
    }

    // 2. Open with v3 LibraryDb -> must chain v1 -> v2 -> v3 in-place with ZERO data loss
    let db = LibraryDb::open(Some(&db_path.to_string_lossy())).expect("migrate v1 -> v3");
    assert_eq!(db.schema_version(), SCHEMA_VERSION);
    assert_eq!(db.schema_version(), 3);

    let roots = db.list_roots();
    assert_eq!(roots.len(), 1);
    assert_eq!(roots[0]["id"], 10);
    assert_eq!(roots[0]["label"], "LegacyRoot");

    let alb = db.get_album(42).expect("migrated album id 42 must survive");
    assert_eq!(alb["title"], "Classic Album");
    assert_eq!(alb["artist"], "Classic Artist");
    assert_eq!(alb["cover_hash"], "0123456789abcdef");
    assert_eq!(alb["reviewed_count"], 1);
    assert_eq!(alb["is_missing"], false);
    assert!(alb["missing_since"].is_null());

    let t1 = db.get_track(100, true).expect("track 100 must survive");
    assert_eq!(t1["title"], "Opening");
    assert_eq!(t1["reviewed"], false);

    let t2 = db.get_track(101, true).expect("track 101 must survive");
    assert_eq!(t2["title"], "Acoustic");
    assert_eq!(t2["reviewed"], true);
    assert_eq!(t2["reviewed_note"], "Verified vinyl master");
    assert_eq!(t2["reviewed_at"], "2026-01-02T12:34:56Z");

    let drops = db.list_recent_quick_drops(10);
    assert_eq!(drops.len(), 1);
    assert_eq!(drops[0]["label"], "Legacy Drop");

    // 3. Migrated v2 DB must now accept multiple distinct albums sharing the same folder_key
    let flat_dir = dir.path().join("FlatFolder");
    fs::create_dir_all(&flat_dir).unwrap();
    let multi = db
        .upsert_folder_results(
            &flat_dir.to_string_lossy(),
            &[
                json!({
                    "archivo": "a.flac",
                    "ruta": flat_dir.join("a.flac").to_string_lossy(),
                    "veredicto": "GENUINE LOSSLESS",
                    "score": 0.95,
                    "meta": {"sample_rate": 44100, "bits_per_sample": 16, "album_tag": "First Split"},
                    "md5": {"estado": "match"},
                    "esp": {"techo_hz": 22050.0},
                }),
                json!({
                    "archivo": "b.flac",
                    "ruta": flat_dir.join("b.flac").to_string_lossy(),
                    "veredicto": "GENUINE LOSSLESS",
                    "score": 0.95,
                    "meta": {"sample_rate": 44100, "bits_per_sample": 16, "album_tag": "Second Split"},
                    "md5": {"estado": "match"},
                    "esp": {"techo_hz": 22050.0},
                }),
            ],
            "17.4",
            None,
            true,
            false,
            |_, _| None,
        )
        .expect("split albums in migrated v2 db");
    assert_eq!(multi.len(), 2);
}

#[test]
fn flat_multi_album_folder_splits_cleanly_with_modal_format_and_preserves_reviews() {
    let dir = TempTestDir::new("libdb_flat_split");
    let db = LibraryDb::open(Some(&dir.path().join("library.db").to_string_lossy())).unwrap();
    let flat = dir.path().join("Downloads");
    fs::create_dir_all(&flat).unwrap();

    let sig = gen_clean_stereo_program(44100, 0.25, 901);
    let write_tagged = |fname: &str, comments: &[(&str, &str)]| {
        let mut opts = FlacEncodeOptions::new(44100, 2, 16);
        for &(k, v) in comments {
            opts.vorbis_comments.push((k.to_string(), v.to_string()));
        }
        dir.write_file(&format!("Downloads/{fname}"), &encode_flac_f64(&sig, &opts))
    };

    let p1 = write_tagged(
        "cancion1.flac",
        &[
            ("TITLE", "Song A1"),
            ("ARTIST", "Artist Alpha"),
            ("ALBUMARTIST", "Artist Alpha"),
            ("ALBUM", "Alpha Album"),
            ("DATE", "2012"),
            ("TRACKNUMBER", "01"),
        ],
    );
    let p2 = write_tagged(
        "cancion2.flac",
        &[
            ("TITLE", "Song A2"),
            ("ARTIST", "Artist Alpha"),
            ("ALBUMARTIST", "Artist Alpha"),
            ("ALBUM", "Alpha Album"),
            ("DATE", "2012"),
            ("TRACKNUMBER", "02"),
        ],
    );
    let p3 = write_tagged(
        "cancion3.flac",
        &[
            ("TITLE", "Song A3 Bonus"),
            ("ARTIST", "Artist Alpha"),
            ("ALBUMARTIST", "Artist Alpha"),
            ("ALBUM", "Alpha Album"),
            ("DATE", "2012"),
            ("TRACKNUMBER", "03"),
        ],
    );
    let p4 = write_tagged(
        "cancion4.flac",
        &[
            ("TITLE", "Song B1"),
            ("ARTIST", "Artist Beta"),
            ("ALBUMARTIST", "Artist Beta"),
            ("ALBUM", "Beta Album"),
            ("DATE", "1989"),
            ("TRACKNUMBER", "10"),
        ],
    );

    let mk = |p: &std::path::Path, bits: i64, verdict: &str| {
        json!({
            "archivo": p.file_name().unwrap().to_string_lossy(),
            "ruta": p.to_string_lossy(),
            "veredicto": verdict,
            "score": if verdict == "SUSPICIOUS" { 0.55 } else { 0.95 },
            "meta": {"sample_rate": 44100, "bits_per_sample": bits},
            "md5": {"estado": "match"},
            "esp": {"techo_hz": 22050.0},
            "problemas": [],
            "notes": [],
        })
    };

    // 2 tracks of Alpha at 16-bit + 1 bonus track at 24-bit -> modal bit_depth must be 16 (not 24)
    let results = vec![
        mk(&p1, 16, "GENUINE LOSSLESS"),
        mk(&p2, 16, "SUSPICIOUS"),
        mk(&p3, 24, "GENUINE LOSSLESS"),
        mk(&p4, 16, "GENUINE LOSSLESS"),
    ];
    let created = db
        .upsert_folder_results(
            &flat.to_string_lossy(),
            &results,
            "17.4",
            None,
            true,
            true,
            |_, _| None,
        )
        .unwrap();
    assert_eq!(created.len(), 2, "flat folder with 2 distinct ALBUM tags must create 2 albums");

    let alpha = created.iter().find(|a| a["title"] == "Alpha Album").unwrap();
    let beta = created.iter().find(|a| a["title"] == "Beta Album").unwrap();
    assert_eq!(alpha["artist"], "Artist Alpha");
    assert_eq!(alpha["year"], "2012");
    assert_eq!(alpha["track_count"], 3);
    assert_eq!(alpha["bit_depth"], 16, "modal bit depth must reflect majority 16-bit tracks");
    assert_eq!(beta["artist"], "Artist Beta");
    assert_eq!(beta["year"], "1989");
    assert_eq!(beta["track_count"], 1);

    // Mark Song A2 reviewed and re-upsert -> review must persist
    let alpha_tracks = db.query_tracks(&TrackQuery {
        album_id: alpha["id"].as_i64(),
        ..Default::default()
    });
    let a2_id = alpha_tracks
        .iter()
        .find(|t| t["title"] == "Song A2")
        .unwrap()["id"]
        .as_i64()
        .unwrap();
    db.set_track_reviewed(a2_id, true, "Checked").unwrap();

    db.upsert_folder_results(
        &flat.to_string_lossy(),
        &results,
        "17.4",
        None,
        true,
        true,
        |_, _| None,
    )
    .unwrap();
    assert_eq!(db.get_track(a2_id, false).unwrap()["reviewed"], true);
}

#[test]
fn multidisc_sorting_album_track_search_export_privacy_and_accuraterip_copy() {
    let dir = TempTestDir::new("libdb_ux_fixes");
    let db = LibraryDb::open(Some(&dir.path().join("library.db").to_string_lossy())).unwrap();
    let alb_dir = dir.path().join("SecretUser").join("Double Album");
    fs::create_dir_all(&alb_dir).unwrap();

    let sig = gen_clean_stereo_program(44100, 0.2, 902);
    let write_track = |fname: &str, title: &str, artist: &str, trk: &str, disc: &str| {
        let mut opts = FlacEncodeOptions::new(44100, 2, 16);
        opts.vorbis_comments.push(("TITLE".into(), title.into()));
        opts.vorbis_comments.push(("ARTIST".into(), artist.into()));
        opts.vorbis_comments.push(("ALBUMARTIST".into(), "Various Artists".into()));
        opts.vorbis_comments.push(("ALBUM".into(), "Soundtrack Anthology".into()));
        opts.vorbis_comments.push(("TRACKNUMBER".into(), trk.into()));
        if !disc.is_empty() {
            opts.vorbis_comments.push(("DISCNUMBER".into(), disc.into()));
        }
        dir.write_file(
            &format!("SecretUser/Double Album/{fname}"),
            &encode_flac_f64(&sig, &opts),
        )
    };

    let p_d1_t1 = write_track("01.flac", "Disc One First", "Singer One", "01", "01");
    let p_nodisc_t2 = write_track("02.flac", "Missing Disc Second", "Featured Guest", "02", "");
    let p_d2_t1 = write_track("03.flac", "Disc Two Opener", "Singer Three", "01", "02");

    let mk = |p: &std::path::Path| {
        json!({
            "archivo": p.file_name().unwrap().to_string_lossy(),
            "ruta": p.to_string_lossy(),
            "veredicto": "GENUINE LOSSLESS",
            "score": 0.96,
            "meta": {"sample_rate": 44100, "bits_per_sample": 16},
            "md5": {"estado": "match"},
            "accuraterip": {"aplica": true, "sector_aligned": true},
            "esp": {"techo_hz": 22050.0},
            "problemas": [],
            "notes": [],
        })
    };

    let alb = db
        .upsert_album_results(
            &alb_dir.to_string_lossy(),
            &[mk(&p_d2_t1), mk(&p_nodisc_t2), mk(&p_d1_t1)],
            "17.4",
            None,
            None,
            true,
            true,
        )
        .unwrap();
    let aid = alb["id"].as_i64().unwrap();

    // 1. Missing DISCNUMBER sorts alongside Disc 1 (track 02 after Disc 01 track 01, before Disc 02)
    let ordered_titles: Vec<String> = db
        .query_tracks(&TrackQuery {
            album_id: Some(aid),
            sort_by: "num".into(),
            sort_desc: false,
            ..Default::default()
        })
        .into_iter()
        .map(|t| t["title"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(
        ordered_titles,
        vec!["Disc One First", "Missing Disc Second", "Disc Two Opener"],
        "missing DISCNUMBER must sort as Disc 1 instead of ahead of Disc 01"
    );

    // 2. query_albums finds albums matching a track's title or featured artist
    let by_title = db.query_albums(None, "all", "Disc Two Opener", "artist", false);
    assert_eq!(by_title.len(), 1);
    let by_artist = db.query_albums(None, "all", "Featured Guest", "artist", false);
    assert_eq!(by_artist.len(), 1);

    // 3. Command palette SQLite search returns matching albums + tracks
    let cmd = db.search_command_palette("Featured Guest", 10);
    assert_eq!(cmd["albums"].as_array().unwrap().len(), 1);
    assert_eq!(cmd["tracks"].as_array().unwrap().len(), 1);

    // 4. CSV & JSON exports obey PathPrivacyOptions
    let csv_priv = dir.path().join("priv.csv");
    db.export_tracks_csv_with_privacy(
        &csv_priv.to_string_lossy(),
        &TrackQuery::default(),
        PathPrivacyOptions::default(),
    )
    .unwrap();
    let csv_txt = fs::read_to_string(&csv_priv).unwrap();
    assert!(!csv_txt.contains("SecretUser"), "default private CSV must omit drive/user path");
    assert!(csv_txt.contains("Double Album/01.flac"));

    let json_nofolder = dir.path().join("nofolder.json");
    db.export_tracks_json_with_privacy(
        &json_nofolder.to_string_lossy(),
        &TrackQuery::default(),
        PathPrivacyOptions {
            include_drive_path: false,
            include_folder_names: false,
        },
    )
    .unwrap();
    let json_txt = fs::read_to_string(&json_nofolder).unwrap();
    assert!(!json_txt.contains("SecretUser"));
    assert!(!json_txt.contains("Double Album"));
    assert!(!json_txt.contains("file_key"), "private JSON export must omit local file_key");
    assert!(json_txt.contains("\"01.flac\""));

    // 5. AccurateRip copy reflects local CDDA sector alignment & singular/verdict wording
    let single_prob = summarize_album_coherence(&[json!({
        "veredicto": "PROBABLY LOSSLESS",
        "accuraterip": {"aplica": true, "sector_aligned": true},
    })]);
    assert!(
        single_prob.contains("CDDA sector-aligned (offline AccurateRip CRC computed)")
            && single_prob.contains("track probably lossless"),
        "unexpected single-track summary: {single_prob}"
    );
    let multi_gen = summarize_album_coherence(&[
        json!({"veredicto": "GENUINE LOSSLESS", "accuraterip": {"aplica": true, "sector_aligned": true}}),
        json!({"veredicto": "GENUINE LOSSLESS", "accuraterip": {"aplica": true, "sector_aligned": true}}),
    ]);
    assert!(
        multi_gen.contains("CDDA sector-aligned (offline AccurateRip CRC computed)")
            && multi_gen.contains("all tracks verified lossless"),
        "unexpected multi-track summary: {multi_gen}"
    );
    let unaligned = summarize_album_coherence(&[json!({
        "veredicto": "GENUINE LOSSLESS",
        "accuraterip": {"aplica": true, "sector_aligned": false},
    })]);
    assert!(
        !unaligned.contains("CDDA sector-aligned"),
        "sector_aligned=false must never claim CDDA sector-aligned: {unaligned}"
    );
}

#[test]
fn footer_rescan_includes_quick_drop_standalone_albums_without_roots() {
    let dir = TempTestDir::new("libdb_standalone_rescan");
    let db = Arc::new(
        LibraryDb::open(Some(&dir.path().join("library.db").to_string_lossy())).unwrap(),
    );
    let standalone_dir = dir.path().join("StandaloneQuickDrop");
    let sig = gen_clean_stereo_program(44100, 0.2, 903);
    let flac_path = dir.write_file(
        "StandaloneQuickDrop/01 - Track.flac",
        &encode_flac_f64(&sig, &FlacEncodeOptions::new(44100, 2, 16)),
    );

    // Promote a standalone album with root_id = None and outdated engine_version = "17.3"
    db.upsert_album_results(
        &standalone_dir.to_string_lossy(),
        &[json!({
            "archivo": "01 - Track.flac",
            "ruta": flac_path.to_string_lossy(),
            "veredicto": "GENUINE LOSSLESS",
            "score": 0.95,
            "meta": {"sample_rate": 44100, "bits_per_sample": 16},
            "md5": {"estado": "match"},
            "esp": {"techo_hz": 22050.0},
        })],
        "17.3",
        None,
        None,
        true,
        false,
    )
    .unwrap();
    assert!(db.list_roots().is_empty());
    assert_eq!(db.list_standalone_album_folders().len(), 1);

    let scanner = ScanManager::new(
        Arc::clone(&db),
        "17.4",
        dir.path().join("covers").to_string_lossy().into_owned(),
        dir.path().join("specs").to_string_lossy().into_owned(),
        Arc::new(|_| {}),
    );
    let res = scanner.enqueue_all_roots_scan(false, 1, true, false, "album", None);
    assert_eq!(
        res["queued"], 1,
        "footer Rescan must queue outdated Quick-Drop standalone albums even with no Library Folders: {res}"
    );
    scanner.shutdown();
}

#[test]
fn desktop_coherence_respects_authoritative_finding_codes_indeterminate_counts_and_hires_rates() {
    use flac_verifier_desktop::library_db::{
        derive_primary_finding, derive_smart_tags, extract_finding_codes,
    };

    // 1. Clean GENUINE LOSSLESS track with authoritative empty `esp.finding_codes` and raw
    //    exempted flags MUST NOT produce false smart tags or hijack `primary_finding`.
    let exempted_clean = json!({
        "veredicto": "GENUINE LOSSLESS",
        "score": 0.96,
        "meta": {"sample_rate": 44100, "bits_per_sample": 16},
        "md5": {"estado": "match"},
        "esp": {
            "techo_hz": 12100.0,
            "clase_corte": "no_cutoff",
            "decaimiento_acustico_suave": true,
            "rolloff_banda_limitada_genuina": true,
            "spectral_folding_detected": true,
            "spectral_folding_pivot_hz": 12000.0,
            "sospecha_corte_opus_20k": true,
            "finding_codes": []
        }
    });
    let codes = extract_finding_codes(&exempted_clean);
    assert!(codes.is_empty(), "authoritative empty finding_codes must stay empty: {codes:?}");
    let tags = derive_smart_tags(&exempted_clean, &codes, "ok");
    assert!(tags.is_empty(), "clean exempted track must have zero smart tags: {tags:?}");
    assert_eq!(
        derive_primary_finding(&exempted_clean, &codes, "GENUINE LOSSLESS", "ok"),
        "Clean CD"
    );

    // 2. Hi-Res 88.2 kHz formats with decimal precision (not "88k")
    let hires_882 = json!({
        "veredicto": "GENUINE LOSSLESS",
        "meta": {"sample_rate": 88200, "bits_per_sample": 24},
        "md5": {"estado": "match"},
        "esp": {"finding_codes": []}
    });
    assert_eq!(
        derive_primary_finding(&hires_882, &[], "GENUINE LOSSLESS", "ok"),
        "Native 24/88.2k"
    );

    // 3. Album-rescued PROBABLY LOSSLESS shows "Album-verified"
    let rescued = json!({
        "veredicto": "PROBABLY LOSSLESS",
        "coherencia_album": true,
        "album_coherence_action": "rescued_lossless",
        "meta": {"sample_rate": 44100, "bits_per_sample": 16},
        "md5": {"estado": "match"},
        "esp": {"finding_codes": []}
    });
    assert_eq!(
        derive_primary_finding(&rescued, &[], "PROBABLY LOSSLESS", "ok"),
        "Album-verified"
    );

    // 4. Indeterminate album summary & DB indeterminate_count never claim "All tracks verified lossless"
    let indet_summary = summarize_album_coherence(&[
        json!({"veredicto": "GENUINE LOSSLESS"}),
        json!({"veredicto": "indeterminate"}),
    ]);
    assert!(
        indet_summary.contains("1 of 2 track(s) indeterminate"),
        "unexpected mixed indeterminate summary: {indet_summary}"
    );
    let dir = TempTestDir::new("libdb_indet_count");
    let db = LibraryDb::open(Some(&dir.path().join("library.db").to_string_lossy())).unwrap();
    let alb_dir = dir.path().join("IndetAlbum");
    let up = db
        .upsert_album_results(
            &alb_dir.to_string_lossy(),
            &[
                json!({
                    "archivo": "01 - Ok.flac",
                    "ruta": alb_dir.join("01 - Ok.flac").to_string_lossy(),
                    "veredicto": "GENUINE LOSSLESS",
                    "score": 0.98,
                    "meta": {"sample_rate": 44100, "bits_per_sample": 16},
                    "md5": {"estado": "match"},
                    "esp": {"techo_hz": 22050.0, "finding_codes": []}
                }),
                json!({
                    "archivo": "02 - Silence.flac",
                    "ruta": alb_dir.join("02 - Silence.flac").to_string_lossy(),
                    "veredicto": "indeterminate",
                    "score": 0.0,
                    "meta": {"sample_rate": 44100, "bits_per_sample": 16},
                    "md5": {"estado": "match"},
                    "esp": {"error": "Digital silence"}
                }),
            ],
            "18.0",
            None,
            None,
            true,
            false,
        )
        .unwrap();
    let alb_id = up["id"].as_i64().unwrap();
    let fetched = db.get_album(alb_id).unwrap();
    assert_eq!(fetched["indeterminate_count"], 1);
    assert!(fetched["coherence_summary"]
        .as_str()
        .unwrap()
        .contains("indeterminate"));
}

#[test]
fn recent_quick_drops_remove_and_clear_preserve_disk_files_and_indexed_library() {
    let dir = TempTestDir::new("libdb_recent_drops_clear");
    let db = LibraryDb::open(Some(&dir.path().join("library.db").to_string_lossy())).unwrap();

    // Create a real FLAC file on disk and also index it into the persistent library
    let album_dir = dir.path().join("IndexedAlbum");
    let sig = gen_clean_stereo_program(44100, 0.2, 2801);
    let flac_path = dir.write_file(
        "IndexedAlbum/01 - Track.flac",
        &encode_flac_f64(&sig, &FlacEncodeOptions::new(44100, 2, 16)),
    );
    db.upsert_album_results(
        &album_dir.to_string_lossy(),
        &[json!({
            "archivo": "01 - Track.flac",
            "ruta": flac_path.to_string_lossy(),
            "veredicto": "GENUINE LOSSLESS",
            "score": 0.98,
            "meta": {"sample_rate": 44100, "bits_per_sample": 16},
            "md5": {"estado": "match"},
            "esp": {"techo_hz": 22050.0, "finding_codes": []}
        })],
        "18.0",
        None,
        None,
        true,
        false,
    )
    .unwrap();

    let d1 = db
        .record_quick_drop(
            &album_dir.to_string_lossy(),
            Some("IndexedAlbum"),
            1,
            0,
            "18.0",
            &json!({"album_count": 1}),
        )
        .unwrap();
    let d2 = db
        .record_quick_drop(
            &flac_path.to_string_lossy(),
            Some("01 - Track.flac"),
            1,
            0,
            "18.0",
            &json!({"album_count": 1}),
        )
        .unwrap();
    let d3 = db
        .record_quick_drop(
            &dir.path().join("AnotherDrop").to_string_lossy(),
            Some("AnotherDrop"),
            5,
            2,
            "18.0",
            &json!({"album_count": 1}),
        )
        .unwrap();
    assert_eq!(db.list_recent_quick_drops(10).len(), 3);

    // 1. Remove a single entry by ID; missing ID returns false cleanly
    let id2 = d2["id"].as_i64().unwrap();
    assert!(db.remove_recent_quick_drop(id2).unwrap());
    assert!(!db.remove_recent_quick_drop(id2).unwrap());
    let remaining = db.list_recent_quick_drops(10);
    assert_eq!(remaining.len(), 2);
    let rem_ids: Vec<i64> = remaining.iter().filter_map(|r| r["id"].as_i64()).collect();
    assert!(rem_ids.contains(&d1["id"].as_i64().unwrap()));
    assert!(rem_ids.contains(&d3["id"].as_i64().unwrap()));
    assert!(!rem_ids.contains(&id2));

    // 2. Clear all remaining entries; second clear returns 0 cleanly
    assert_eq!(db.clear_recent_quick_drops().unwrap(), 2);
    assert!(db.list_recent_quick_drops(10).is_empty());
    assert_eq!(db.clear_recent_quick_drops().unwrap(), 0);

    // 3. Safety guarantee: disk files and indexed library albums/tracks remain untouched
    assert!(flac_path.exists(), "clearing Quick Drop history must never delete files on disk");
    let counts = db.get_sidebar_counts();
    assert_eq!(counts["albums"], 1, "indexed library albums must remain untouched");
    assert_eq!(counts["tracks"], 1, "indexed library tracks must remain untouched");
}

#[test]
fn batch_set_tracks_reviewed_updates_multiple_albums_atomically_and_preserves_notes() {
    let dir = TempTestDir::new("libdb_batch_review");
    let db = LibraryDb::open(Some(&dir.path().join("library.db").to_string_lossy())).unwrap();

    let alb1_dir = dir.path().join("AlbumOne");
    let alb2_dir = dir.path().join("AlbumTwo");
    fs::create_dir_all(&alb1_dir).unwrap();
    fs::create_dir_all(&alb2_dir).unwrap();

    let mk_track = |folder: &std::path::Path, file: &str, verdict: &str| {
        json!({
            "archivo": file,
            "ruta": folder.join(file).to_string_lossy(),
            "veredicto": verdict,
            "score": if verdict == "GENUINE LOSSLESS" { 0.96 } else if verdict == "SUSPICIOUS" { 0.55 } else { 0.12 },
            "meta": {"sample_rate": 44100, "bits_per_sample": 16},
            "md5": {"estado": "match"},
            "esp": {"techo_hz": 16000.0},
            "problemas": if verdict == "GENUINE LOSSLESS" { json!([]) } else { json!(["Flagged test evidence"]) },
            "notes": [],
        })
    };

    let alb1 = db
        .upsert_album_results(
            &alb1_dir.to_string_lossy(),
            &[
                mk_track(&alb1_dir, "01 - BadA.flac", "PROBABLE UPSCALE"),
                mk_track(&alb1_dir, "02 - WarnA.flac", "SUSPICIOUS"),
                mk_track(&alb1_dir, "03 - OkA.flac", "GENUINE LOSSLESS"),
            ],
            "17.7",
            None,
            None,
            true,
            false,
        )
        .unwrap();
    let alb2 = db
        .upsert_album_results(
            &alb2_dir.to_string_lossy(),
            &[
                mk_track(&alb2_dir, "01 - BadB.flac", "PROBABLE UPSCALE"),
                mk_track(&alb2_dir, "02 - OkB.flac", "GENUINE LOSSLESS"),
            ],
            "17.7",
            None,
            None,
            true,
            false,
        )
        .unwrap();

    let alb1_id = alb1["id"].as_i64().unwrap();
    let alb2_id = alb2["id"].as_i64().unwrap();

    let t_a1 = db
        .query_tracks(&TrackQuery {
            album_id: Some(alb1_id),
            sort_by: "num".into(),
            ..Default::default()
        });
    let t_a2 = db
        .query_tracks(&TrackQuery {
            album_id: Some(alb2_id),
            sort_by: "num".into(),
            ..Default::default()
        });
    let id_a_bad = t_a1[0]["id"].as_i64().unwrap();
    let id_a_warn = t_a1[1]["id"].as_i64().unwrap();
    let id_b_bad = t_a2[0]["id"].as_i64().unwrap();

    // 1. Empty / invalid / missing IDs return cleanly with updated = 0
    let noop = db.set_tracks_reviewed(&[], true, None);
    assert_eq!(noop["ok"], true);
    assert_eq!(noop["updated"], 0);
    assert!(noop["tracks"].as_array().unwrap().is_empty());

    let invalid = db.set_tracks_reviewed(&[0, -7, 999_999], true, Some("ignored"));
    assert_eq!(invalid["ok"], true);
    assert_eq!(invalid["updated"], 0);
    assert!(invalid["tracks"].as_array().unwrap().is_empty());

    // 2. Seed distinct per-track notes, then restore flag while keeping note
    db.set_track_reviewed(id_a_bad, true, "vinyl rip A").unwrap();
    db.set_track_reviewed(id_a_warn, true, "cassette master W").unwrap();
    let single_restore = db.set_tracks_reviewed(&[id_a_bad, id_a_warn], false, None);
    assert_eq!(single_restore["ok"], true);
    assert_eq!(single_restore["updated"], 2);
    assert_eq!(single_restore["tracks"][0]["reviewed"], false);
    assert_eq!(single_restore["tracks"][0]["reviewed_note"], "vinyl rip A");
    assert!(single_restore["tracks"][0]["reviewed_at"].is_null());
    assert_eq!(single_restore["tracks"][1]["reviewed_note"], "cassette master W");

    let c0 = db.get_sidebar_counts();
    assert_eq!(c0["needs_review"], 3);
    assert_eq!(c0["reviewed"], 0);
    assert_eq!(c0["flagged"], 2);
    assert_eq!(c0["suspicious"], 1);

    // 3. Bulk mark across two albums with duplicates + missing ID + note: None -> preserves existing notes
    let bulk_res = db.set_tracks_reviewed(
        &[id_a_bad, id_b_bad, id_a_bad, 888_888, id_a_warn],
        true,
        None,
    );
    assert_eq!(bulk_res["ok"], true);
    assert_eq!(bulk_res["updated"], 3);
    let ret_tracks = bulk_res["tracks"].as_array().unwrap();
    assert_eq!(ret_tracks.len(), 3);
    assert_eq!(ret_tracks[0]["id"], id_a_bad);
    assert_eq!(ret_tracks[0]["reviewed"], true);
    assert_eq!(ret_tracks[0]["reviewed_note"], "vinyl rip A");
    assert!(!ret_tracks[0]["reviewed_at"].is_null());
    assert_eq!(ret_tracks[1]["id"], id_b_bad);
    assert_eq!(ret_tracks[1]["reviewed"], true);
    assert_eq!(ret_tracks[1]["reviewed_note"], "");
    assert_eq!(ret_tracks[2]["id"], id_a_warn);
    assert_eq!(ret_tracks[2]["reviewed"], true);
    assert_eq!(ret_tracks[2]["reviewed_note"], "cassette master W");

    let c1 = &bulk_res["counts"];
    assert_eq!(c1["needs_review"], 0);
    assert_eq!(c1["reviewed"], 3);
    assert_eq!(c1["flagged"], 0);
    assert_eq!(c1["suspicious"], 0);
    assert_eq!(*c1, db.get_sidebar_counts());

    let alb1_after = db.get_album(alb1_id).unwrap();
    let alb2_after = db.get_album(alb2_id).unwrap();
    assert_eq!(alb1_after["flagged_count"], 0);
    assert_eq!(alb1_after["suspicious_count"], 0);
    assert_eq!(alb1_after["reviewed_count"], 2);
    assert_eq!(alb2_after["flagged_count"], 0);
    assert_eq!(alb2_after["reviewed_count"], 1);

    // 4. Bulk restore with note: Some("  batch restored  ") updates reviewed_note and clears reviewed_at
    let restore_res = db.set_tracks_reviewed(&[id_a_bad, id_b_bad], false, Some("  batch restored  "));
    assert_eq!(restore_res["ok"], true);
    assert_eq!(restore_res["updated"], 2);
    assert_eq!(restore_res["tracks"][0]["reviewed"], false);
    assert_eq!(restore_res["tracks"][0]["reviewed_note"], "batch restored");
    assert!(restore_res["tracks"][0]["reviewed_at"].is_null());
    assert_eq!(restore_res["tracks"][1]["reviewed"], false);
    assert_eq!(restore_res["tracks"][1]["reviewed_note"], "batch restored");

    let c2 = db.get_sidebar_counts();
    assert_eq!(c2["needs_review"], 2);
    assert_eq!(c2["reviewed"], 1);
    assert_eq!(c2["flagged"], 2);
    assert_eq!(c2["suspicious"], 0);
    assert_eq!(db.get_album(alb1_id).unwrap()["flagged_count"], 1);
    assert_eq!(db.get_album(alb1_id).unwrap()["reviewed_count"], 1);
    assert_eq!(db.get_album(alb2_id).unwrap()["flagged_count"], 1);
    assert_eq!(db.get_album(alb2_id).unwrap()["reviewed_count"], 0);
}

#[test]
fn sqlite_v2_to_v3_migration_preserves_composite_album_key_and_reviews() {
    let dir = TempTestDir::new("libdb_mig_v2_v3");
    let db_path = dir.path().join("library.db");
    let flat_dir = dir.path().join("FlatMultiAlbum");
    fs::create_dir_all(&flat_dir).unwrap();
    let fkey = path_key(&flat_dir.to_string_lossy());
    let akey_alpha = format!("{fkey}::album:alpha");
    let akey_beta = format!("{fkey}::album:beta");
    let t1_path = flat_dir.join("01 - Alpha.flac");
    let t2_path = flat_dir.join("02 - Beta.flac");

    // 1. Seed an exact schema v2 database (with composite album_key UNIQUE, no is_missing column)
    {
        let conn = rusqlite::Connection::open(&db_path).expect("open raw v2 sqlite");
        conn.execute_batch(
            "PRAGMA foreign_keys = ON;
             CREATE TABLE schema_meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
             INSERT INTO schema_meta(key, value) VALUES('schema_version', '2');
             CREATE TABLE library_roots (
                 id INTEGER PRIMARY KEY AUTOINCREMENT,
                 path TEXT NOT NULL,
                 path_key TEXT NOT NULL UNIQUE,
                 label TEXT NOT NULL,
                 added_at TEXT NOT NULL,
                 last_scanned_at TEXT,
                 enabled INTEGER NOT NULL DEFAULT 1
             );
             CREATE TABLE albums (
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
             CREATE TABLE tracks (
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
             );
             CREATE TABLE recent_quick_drops (
                 id INTEGER PRIMARY KEY AUTOINCREMENT,
                 path TEXT NOT NULL,
                 path_key TEXT NOT NULL,
                 label TEXT NOT NULL,
                 track_count INTEGER NOT NULL DEFAULT 0,
                 flagged_count INTEGER NOT NULL DEFAULT 0,
                 engine_version TEXT NOT NULL DEFAULT '',
                 scanned_at TEXT NOT NULL,
                 summary_json TEXT NOT NULL DEFAULT '{}'
             );",
        )
        .expect("create exact v2 schema");

        let flat_s = flat_dir.to_string_lossy().into_owned();
        conn.execute(
            "INSERT INTO albums(
                id, root_id, folder_path, folder_key, album_key, title, artist, year,
                track_count, flagged_count, suspicious_count, reviewed_count,
                sample_rate, bit_depth, coherence_summary, engine_version, updated_at
             ) VALUES
             (11, NULL, ?1, ?2, ?3, 'Alpha', 'Artist A', '2020', 1, 0, 0, 1, 44100, 16, '', '17.6', '2026-06-01T00:00:00Z'),
             (12, NULL, ?1, ?2, ?4, 'Beta', 'Artist B', '2021', 1, 0, 0, 0, 96000, 24, '', '17.6', '2026-06-01T00:00:00Z')",
            rusqlite::params![flat_s, fkey, akey_alpha, akey_beta],
        )
        .unwrap();
        let t1_s = t1_path.to_string_lossy().into_owned();
        let t2_s = t2_path.to_string_lossy().into_owned();
        conn.execute(
            "INSERT INTO tracks(
                id, album_id, file_path, file_key, filename, track_number, disc_number,
                title, artist, file_size, file_mtime, engine_version, verdict, verdict_class,
                score, bit_depth, sample_rate, md5_status, raw_result_json,
                reviewed, reviewed_note, reviewed_at, updated_at
             ) VALUES
             (201, 11, ?1, ?2, '01 - Alpha.flac', '01', '01', 'Alpha Track', 'Artist A',
              1000, 1700000000.0, '17.6', 'SUSPICIOUS', 'warn', 55.0, 16, 44100, 'match', '{}',
              1, 'Keep v2 review note', '2026-06-02T00:00:00Z', '2026-06-01T00:00:00Z'),
             (202, 12, ?3, ?4, '02 - Beta.flac', '02', '01', 'Beta Track', 'Artist B',
              2000, 1700000000.0, '17.6', 'GENUINE LOSSLESS', 'ok', 96.0, 24, 96000, 'match', '{}',
              0, '', NULL, '2026-06-01T00:00:00Z')",
            rusqlite::params![t1_s, path_key(&t1_s), t2_s, path_key(&t2_s)],
        )
        .unwrap();
    }

    // 2. Open with v3 LibraryDb -> additive migration must preserve composite album_keys and tracks
    let db = LibraryDb::open(Some(&db_path.to_string_lossy())).expect("migrate v2 -> v3");
    assert_eq!(db.schema_version(), 3);

    let a11 = db.get_album(11).expect("album 11 survived");
    let a12 = db.get_album(12).expect("album 12 survived");
    assert_eq!(a11["title"], "Alpha");
    assert_eq!(a11["is_missing"], false);
    assert!(a11["missing_since"].is_null());
    assert_eq!(a12["title"], "Beta");
    assert_eq!(a12["is_missing"], false);

    let tr1 = db.get_track(201, false).expect("track 201 survived");
    assert_eq!(tr1["reviewed"], true);
    assert_eq!(tr1["reviewed_note"], "Keep v2 review note");
    assert_eq!(db.get_track(202, false).expect("track 202 survived")["title"], "Beta Track");

    // Verify directly in SQLite that composite album_key values were NEVER overwritten with folder_key
    let conn = rusqlite::Connection::open(&db_path).expect("inspect migrated sqlite");
    let k11: String = conn
        .query_row("SELECT album_key FROM albums WHERE id = 11", [], |r| r.get(0))
        .unwrap();
    let k12: String = conn
        .query_row("SELECT album_key FROM albums WHERE id = 12", [], |r| r.get(0))
        .unwrap();
    assert_eq!(k11, akey_alpha);
    assert_eq!(k12, akey_beta);
}

#[test]
fn reconcile_missing_albums_offline_guard_upsert_restore_and_prune() {
    let dir = TempTestDir::new("libdb_missing_reconcile");
    let db_path = dir.path().join("library.db");
    let covers_dir = dir.path().join("covers");
    let specs_dir = dir.path().join("specs");
    fs::create_dir_all(&covers_dir).unwrap();
    fs::create_dir_all(&specs_dir).unwrap();

    let root1_dir = dir.path().join("RootOne");
    let root2_dir = dir.path().join("RootTwo");
    let alb_present = root1_dir.join("Album Present");
    let alb_gone = root1_dir.join("Album Gone");
    let alb_other_root = root2_dir.join("Other Root Album");
    let alb_standalone = dir.path().join("Standalone Album");
    fs::create_dir_all(&alb_present).unwrap();
    fs::create_dir_all(&alb_gone).unwrap();
    fs::create_dir_all(&alb_other_root).unwrap();
    fs::create_dir_all(&alb_standalone).unwrap();

    let sig = gen_clean_stereo_program(44100, 0.25, 1811);
    let flac_bytes = encode_flac_f64(&sig, &FlacEncodeOptions::new(44100, 2, 16));
    let p_present = alb_present.join("01.flac");
    let p_gone = alb_gone.join("01.flac");
    let p_other = alb_other_root.join("01.flac");
    let p_standalone = alb_standalone.join("01.flac");
    fs::write(&p_present, &flac_bytes).unwrap();
    fs::write(&p_gone, &flac_bytes).unwrap();
    fs::write(&p_other, &flac_bytes).unwrap();
    fs::write(&p_standalone, &flac_bytes).unwrap();

    let db = Arc::new(LibraryDb::open(Some(&db_path.to_string_lossy())).unwrap());
    let root1_id = db
        .add_root(&root1_dir.to_string_lossy(), Some("Root One"))
        .unwrap()["id"]
        .as_i64()
        .unwrap();
    let root2_id = db
        .add_root(&root2_dir.to_string_lossy(), Some("Root Two"))
        .unwrap()["id"]
        .as_i64()
        .unwrap();

    let mk_res = |p: &std::path::Path| {
        vec![json!({
            "archivo": "01.flac",
            "ruta": p.to_string_lossy(),
            "veredicto": "GENUINE LOSSLESS",
            "score": 0.96,
            "meta": {"sample_rate": 44100, "bits_per_sample": 16},
            "md5": {"estado": "match"},
            "esp": {"techo_hz": 22050.0},
            "problemas": [],
            "notes": [],
        })]
    };

    let id_present = db
        .upsert_album_results(&alb_present.to_string_lossy(), &mk_res(&p_present), "18.0", Some(root1_id), None, true, false)
        .unwrap()["id"]
        .as_i64()
        .unwrap();
    let id_gone = db
        .upsert_album_results(&alb_gone.to_string_lossy(), &mk_res(&p_gone), "18.0", Some(root1_id), None, true, false)
        .unwrap()["id"]
        .as_i64()
        .unwrap();
    let id_other = db
        .upsert_album_results(&alb_other_root.to_string_lossy(), &mk_res(&p_other), "18.0", Some(root2_id), None, true, false)
        .unwrap()["id"]
        .as_i64()
        .unwrap();
    let id_standalone = db
        .upsert_album_results(&alb_standalone.to_string_lossy(), &mk_res(&p_standalone), "18.0", None, None, true, false)
        .unwrap()["id"]
        .as_i64()
        .unwrap();

    let events = Arc::new(Mutex::new(Vec::<serde_json::Value>::new()));
    let ev_sink = Arc::clone(&events);
    let scanner = ScanManager::new(
        Arc::clone(&db),
        "18.0",
        covers_dir.to_string_lossy().into_owned(),
        specs_dir.to_string_lossy().into_owned(),
        Arc::new(move |ev| {
            ev_sink.lock().unwrap_or_else(|e| e.into_inner()).push(ev);
        }),
    );

    // 1. Delete Album Gone on disk, rescan RootOne (online) -> marks only Album Gone missing
    fs::remove_dir_all(&alb_gone).unwrap();
    let scan1 = scanner
        .enqueue_root_scan(root1_id, false, 2, false, false, "album", None)
        .unwrap();
    assert_eq!(scan1["queued"], 0);
    assert_eq!(scan1["offline"], false);
    assert_eq!(scan1["missing_marked"], 1);
    assert_eq!(scan1["restored"], 0);
    assert_eq!(db.get_album(id_gone).unwrap()["is_missing"], true);
    assert!(db.get_album(id_gone).unwrap()["missing_since"].is_string());
    assert_eq!(db.get_album(id_present).unwrap()["is_missing"], false);
    assert_eq!(db.get_album(id_other).unwrap()["is_missing"], false);
    assert_eq!(db.get_album(id_standalone).unwrap()["is_missing"], false);
    assert_eq!(db.get_sidebar_counts()["missing_albums"], 1);

    // Verify up_to_date event carried missing_marked=1, restored=0
    {
        let evs = events.lock().unwrap();
        let up_ev = evs.iter().rev().find(|e| e["event"] == "up_to_date").expect("up_to_date event");
        assert_eq!(up_ev["missing_marked"], 1);
        assert_eq!(up_ev["restored"], 0);
    }

    // 2. Re-appear Album Gone on disk -> reconcile restores is_missing=0, missing_since=NULL
    let mut disc_keys = std::collections::HashSet::new();
    disc_keys.insert(path_key(&alb_present.to_string_lossy()));
    disc_keys.insert(path_key(&alb_gone.to_string_lossy()));
    let (marked2, restored2) = db.reconcile_root_missing_albums(root1_id, &disc_keys).unwrap();
    assert_eq!((marked2, restored2), (0, 1));
    assert_eq!(db.get_album(id_gone).unwrap()["is_missing"], false);
    assert!(db.get_album(id_gone).unwrap()["missing_since"].is_null());
    assert_eq!(db.get_sidebar_counts()["missing_albums"], 0);

    // 3. Mark Album Gone missing again, then take RootOne completely offline -> Album Present stays NOT missing
    let mut only_present = std::collections::HashSet::new();
    only_present.insert(path_key(&alb_present.to_string_lossy()));
    assert_eq!(db.reconcile_root_missing_albums(root1_id, &only_present).unwrap(), (1, 0));
    fs::remove_dir_all(&root1_dir).unwrap();
    let scan_offline = scanner
        .enqueue_root_scan(root1_id, false, 2, false, false, "album", None)
        .unwrap();
    assert_eq!(scan_offline["offline"], true);
    assert_eq!(scan_offline["missing_marked"], 0);
    assert_eq!(scan_offline["restored"], 0);
    assert_eq!(
        db.get_album(id_present).unwrap()["is_missing"],
        false,
        "offline root must never mark remaining albums as missing"
    );

    // 4. upsert_folder_results_with_bundles resets is_missing=0 and missing_since=NULL
    db.upsert_folder_results_with_bundles(
        &alb_gone.to_string_lossy(),
        &mk_res(&p_gone),
        "18.0",
        Some(root1_id),
        true,
        false,
        None,
        None,
        |_, _, _| None,
    )
    .unwrap();
    assert_eq!(db.get_album(id_gone).unwrap()["is_missing"], false);
    assert!(db.get_album(id_gone).unwrap()["missing_since"].is_null());

    // 5. Mark Album Gone missing again and prune_missing_albums -> deletes ONLY Album Gone
    assert_eq!(db.reconcile_root_missing_albums(root1_id, &only_present).unwrap(), (1, 0));
    assert_eq!(db.get_sidebar_counts()["missing_albums"], 1);
    let pruned = db.prune_missing_albums(None).unwrap();
    assert_eq!(pruned, vec![id_gone]);
    assert!(db.get_album(id_gone).is_none());
    assert!(db.get_album(id_present).is_some());
    assert!(db.get_album(id_other).is_some());
    assert!(db.get_album(id_standalone).is_some());
    assert_eq!(db.get_sidebar_counts()["missing_albums"], 0);
    assert_eq!(db.get_sidebar_counts()["albums"], 3);

    scanner.shutdown();
}

#[test]
fn album_issue_percentage_metrics_sorting_filters_and_settings_validation() {
    let dir = TempTestDir::new("libdb_issue_pct_v431");
    let db_path = dir.path().join("library.db");
    let db = LibraryDb::open(Some(&db_path.to_string_lossy())).expect("open LibraryDb");

    let mk_track = |folder: &std::path::Path, idx: usize, verdict: &str| {
        let name = format!("{idx:03} - Track.flac");
        let score = match verdict {
            "PROBABLE UPSCALE" => 0.08,
            "SUSPICIOUS" => 0.52,
            "INDETERMINATE" => 0.0,
            _ => 0.96,
        };
        let mut obj = json!({
            "archivo": name,
            "ruta": folder.join(&name).to_string_lossy(),
            "veredicto": verdict,
            "score": score,
            "meta": {"sample_rate": 44100, "bits_per_sample": 16},
            "md5": {"estado": "match"},
            "esp": {"techo_hz": 22050.0},
            "problemas": [],
            "notes": [],
        });
        if verdict == "INDETERMINATE" {
            obj["error"] = json!("Digital silence: no analyzable audio");
        }
        obj
    };

    let seed_album = |artist: &str, title: &str, verdicts: &[&str]| -> i64 {
        let folder = dir.path().join(format!("{artist} - {title}"));
        fs::create_dir_all(&folder).unwrap();
        let results: Vec<serde_json::Value> = verdicts
            .iter()
            .enumerate()
            .map(|(i, v)| mk_track(&folder, i + 1, v))
            .collect();
        let row = db
            .upsert_album_results(&folder.to_string_lossy(), &results, "18.0", None, None, true, false)
            .expect("upsert album");
        let aid = row["id"].as_i64().unwrap();
        // Set explicit artist/title directly for deterministic tie-breaker testing
        let conn = rusqlite::Connection::open(&db_path).unwrap();
        conn.execute(
            "UPDATE albums SET artist = ?1, title = ?2 WHERE id = ?3",
            rusqlite::params![artist, title, aid],
        )
        .unwrap();
        aid
    };

    // 1. 100% issues (4/4 flagged)
    let id_all_bad = seed_album(
        "Artist Full",
        "All Bad",
        &["PROBABLE UPSCALE", "PROBABLE UPSCALE", "PROBABLE UPSCALE", "PROBABLE UPSCALE"],
    );

    // 2. 50% tie-breakers:
    //    - 2/4 all bad (issue_count=2, flagged=2)
    //    - 2/4 mixed (issue_count=2, flagged=1, suspicious=1)
    //    - 1/2 bad Artist A vs Artist B (issue_count=1, flagged=1)
    let id_tie_2_allbad = seed_album(
        "Artist Z",
        "Tie 2of4 Bad",
        &["PROBABLE UPSCALE", "PROBABLE UPSCALE", "GENUINE LOSSLESS", "GENUINE LOSSLESS"],
    );
    let id_tie_2_mixed = seed_album(
        "Artist A",
        "Tie 2of4 Mixed",
        &["PROBABLE UPSCALE", "SUSPICIOUS", "GENUINE LOSSLESS", "GENUINE LOSSLESS"],
    );
    let id_tie_1_b = seed_album(
        "Artist B",
        "Tie 1of2 B",
        &["PROBABLE UPSCALE", "GENUINE LOSSLESS"],
    );
    let id_tie_1_a = seed_album(
        "Artist A",
        "Tie 1of2 A",
        &["PROBABLE UPSCALE", "GENUINE LOSSLESS"],
    );

    // 3. Mixed bad + warn + reviewed + ok + indeterminate (5 tracks)
    //    Start with 2 bad, 1 warn, 1 ok, 1 indeterminate -> mark 1 bad reviewed -> 2/5 = 40%
    let id_mixed_rev = seed_album(
        "Artist Mix",
        "Mixed With Reviewed",
        &["PROBABLE UPSCALE", "PROBABLE UPSCALE", "SUSPICIOUS", "GENUINE LOSSLESS", "INDETERMINATE"],
    );
    let mixed_tracks = db.query_tracks(&TrackQuery {
        album_id: Some(id_mixed_rev),
        ..Default::default()
    });
    let first_bad_id = mixed_tracks
        .iter()
        .find(|tr| tr["verdict_class"] == "bad")
        .unwrap()["id"]
        .as_i64()
        .unwrap();
    db.set_track_reviewed(first_bad_id, true, "Accepted master")
        .expect("mark reviewed");

    // 4. <1% boxset (1 suspicious out of 250 tracks = 0.4%)
    let mut boxset_verdicts = vec!["GENUINE LOSSLESS"; 250];
    boxset_verdicts[0] = "SUSPICIOUS";
    let id_sub_one = seed_album("Artist Box", "Giant Boxset", &boxset_verdicts);

    // 5. Clean album (0/3 = 0%)
    let id_clean = seed_album(
        "Artist Clean",
        "Pure Lossless",
        &["GENUINE LOSSLESS", "GENUINE LOSSLESS", "GENUINE LOSSLESS"],
    );

    // 6. Zero-track album row (edge case: zero division by zero)
    let id_zero_tracks: i64 = {
        let conn = rusqlite::Connection::open(&db_path).unwrap();
        let zero_dir = dir.path().join("Zero Tracks");
        let zero_str = zero_dir.to_string_lossy().into_owned();
        let zkey = path_key(&zero_str);
        conn.execute(
            "INSERT INTO albums(
                root_id, folder_path, folder_key, album_key, title, artist, year,
                track_count, flagged_count, suspicious_count, reviewed_count,
                engine_version, updated_at
             ) VALUES(
                NULL, ?1, ?2, ?2, 'Empty Shell', 'Artist Zero', '2026',
                0, 0, 0, 0, '18.0', '2026-12-21T00:00:00Z'
             )",
            rusqlite::params![zero_str, zkey],
        )
        .unwrap();
        conn.last_insert_rowid()
    };

    // Verify exact issue_count & issue_pct via get_album
    let alb_full = db.get_album(id_all_bad).unwrap();
    assert_eq!(alb_full["issue_count"], 4);
    assert!((alb_full["issue_pct"].as_f64().unwrap() - 100.0).abs() < 1e-9);

    let alb_mixed = db.get_album(id_mixed_rev).unwrap();
    assert_eq!(alb_mixed["track_count"], 5);
    assert_eq!(alb_mixed["flagged_count"], 1);
    assert_eq!(alb_mixed["suspicious_count"], 1);
    assert_eq!(alb_mixed["reviewed_count"], 1);
    assert_eq!(alb_mixed["indeterminate_count"], 1);
    assert_eq!(alb_mixed["issue_count"], 2);
    assert!((alb_mixed["issue_pct"].as_f64().unwrap() - 40.0).abs() < 1e-9);

    let alb_sub_one = db.get_album(id_sub_one).unwrap();
    assert_eq!(alb_sub_one["issue_count"], 1);
    assert!((alb_sub_one["issue_pct"].as_f64().unwrap() - 0.4).abs() < 1e-9);

    let alb_zero = db.get_album(id_zero_tracks).unwrap();
    assert_eq!(alb_zero["track_count"], 0);
    assert_eq!(alb_zero["issue_count"], 0);
    assert_eq!(alb_zero["issue_pct"].as_f64().unwrap(), 0.0);

    // Verify DESC ordering with exact deterministic tie-breakers
    let desc_rows = db.query_albums(None, "all", "", "issue_pct", true);
    let desc_ids: Vec<i64> = desc_rows.iter().map(|a| a["id"].as_i64().unwrap()).collect();
    assert_eq!(
        desc_ids,
        vec![
            id_all_bad,      // 100% (4/4)
            id_tie_2_allbad, // 50% (2/4, issue=2, flagged=2)
            id_tie_2_mixed,  // 50% (2/4, issue=2, flagged=1)
            id_tie_1_a,      // 50% (1/2, issue=1, flagged=1, Artist A)
            id_tie_1_b,      // 50% (1/2, issue=1, flagged=1, Artist B)
            id_mixed_rev,    // 40% (2/5)
            id_sub_one,      // 0.4% (1/250)
            id_clean,        // 0% (Artist Clean)
            id_zero_tracks,  // 0% (Artist Zero)
        ],
        "issue_pct DESC must apply exact ratio, issue_count, flagged_count, artist, title, id tie-breakers"
    );

    // Verify ASC ordering (lowest % first, with tie-breakers respecting ASC direction on counts and ASC artist/title)
    let asc_rows = db.query_albums(None, "all", "", "issue_pct", false);
    let asc_ids: Vec<i64> = asc_rows.iter().map(|a| a["id"].as_i64().unwrap()).collect();
    assert_eq!(
        asc_ids,
        vec![
            id_clean,        // 0% (Artist Clean)
            id_zero_tracks,  // 0% (Artist Zero)
            id_sub_one,      // 0.4% (1/250)
            id_mixed_rev,    // 40% (2/5)
            id_tie_1_a,      // 50% (issue=1, flagged=1, Artist A)
            id_tie_1_b,      // 50% (issue=1, flagged=1, Artist B)
            id_tie_2_mixed,  // 50% (issue=2, flagged=1)
            id_tie_2_allbad, // 50% (issue=2, flagged=2)
            id_all_bad,      // 100% (4/4)
        ],
        "issue_pct ASC must order lowest issue percentage first deterministically"
    );

    // Verify query_albums exposes matching issue_count and issue_pct fields
    let q_mixed = desc_rows
        .iter()
        .find(|a| a["id"].as_i64() == Some(id_mixed_rev))
        .unwrap();
    assert_eq!(q_mixed["issue_count"], 2);
    assert!((q_mixed["issue_pct"].as_f64().unwrap() - 40.0).abs() < 1e-9);

    // Combine sort_by = "issue_pct" with verdict_pill & search
    let bad_tie_desc: Vec<i64> = db
        .query_albums(None, "bad", "Tie", "issue_pct", true)
        .iter()
        .map(|a| a["id"].as_i64().unwrap())
        .collect();
    assert_eq!(
        bad_tie_desc,
        vec![id_tie_2_allbad, id_tie_2_mixed, id_tie_1_a, id_tie_1_b]
    );

    let warn_only: Vec<i64> = db
        .query_albums(None, "warn", "", "issue_pct", true)
        .iter()
        .map(|a| a["id"].as_i64().unwrap())
        .collect();
    assert_eq!(warn_only, vec![id_sub_one]);

    let ok_only: Vec<i64> = db
        .query_albums(None, "ok", "", "issue_pct", false)
        .iter()
        .map(|a| a["id"].as_i64().unwrap())
        .collect();
    assert_eq!(ok_only, vec![id_clean, id_zero_tracks]);

    // Verify V3Settings::merge_json accepts "issue_pct" and rejects invalid sort keys
    let mut settings = V3Settings::default();
    settings.merge_json(json!({ "albums_sort": "issue_pct", "albums_sort_desc": true }).as_object().unwrap());
    assert_eq!(settings.albums_sort, "issue_pct");
    assert!(settings.albums_sort_desc);

    settings.merge_json(json!({ "albums_sort": "not_a_real_sort" }).as_object().unwrap());
    assert_eq!(settings.albums_sort, "issue_pct", "unknown albums_sort values must be ignored");
}

#[test]
fn corrupt_decode_errors_wrapper_view_vendor_and_backfill_contract() {
    let dir = TempTestDir::new("libdb_v441_views");
    let db_path = dir.path().join("library.db");
    let alb_dir = dir.path().join("AuditAlbum");
    fs::create_dir_all(&alb_dir).unwrap();

    let db = LibraryDb::open(Some(&db_path.to_string_lossy())).unwrap();
    let results = vec![
        // 1. STREAMINFO MD5 mismatch -> included in corrupt_md5
        json!({
            "archivo": "01_md5_bad.flac",
            "ruta": alb_dir.join("01_md5_bad.flac").to_string_lossy(),
            "meta": {"sample_rate": 44100, "bits_per_sample": 16, "vendor": "reference libFLAC 1.4.3"},
            "md5": {"estado": "mismatch"},
            "error": "STREAMINFO MD5 does not match the decoded audio - file corrupt or modified",
        }),
        // 2. Frame CRC-16 corruption (mid-stream bit-flip) -> included in corrupt_md5
        json!({
            "archivo": "02_crc_bad.flac",
            "ruta": alb_dir.join("02_crc_bad.flac").to_string_lossy(),
            "meta": {"sample_rate": 44100, "bits_per_sample": 16},
            "error": "Could not decode the audio: corrupt FLAC bitstream: frame CRC-16 mismatch; audio stream contains damaged frames or CRC mismatches",
        }),
        // 3. Truncated FLAC stream -> included in corrupt_md5
        json!({
            "archivo": "03_trunc.flac",
            "ruta": alb_dir.join("03_trunc.flac").to_string_lossy(),
            "meta": {"sample_rate": 44100, "bits_per_sample": 16},
            "error": "Could not decode the audio: truncated FLAC stream: file ended before completing declared audio frames",
        }),
        // 4. --no-md5 absent -> NOT corrupt
        json!({
            "archivo": "04_nomd5.flac",
            "ruta": alb_dir.join("04_nomd5.flac").to_string_lossy(),
            "veredicto": "GENUINE LOSSLESS",
            "score": 1.0,
            "meta": {"sample_rate": 44100, "bits_per_sample": 16, "vendor": "reference libFLAC 1.4.3"},
            "md5": {"estado": "absent"},
            "esp": {"techo_hz": 22050.0},
            "problemas": [],
            "notes": [],
        }),
        // 5. ID3-wrapped FLAC -> GENUINE LOSSLESS, NOT in Needs Review, YES in nonstandard_wrapper
        json!({
            "archivo": "05_id3_wrapped.flac",
            "ruta": alb_dir.join("05_id3_wrapped.flac").to_string_lossy(),
            "veredicto": "GENUINE LOSSLESS",
            "score": 1.0,
            "meta": {"sample_rate": 44100, "bits_per_sample": 16, "vendor": "CUETools 2.2.6"},
            "md5": {"estado": "match"},
            "esp": {"techo_hz": 22050.0},
            "problemas": [],
            "notes": ["Non-standard FLAC wrapper detected (ID3v2 header 128 bytes): metadata wrapper skipped, audio stream analyzed without penalty."],
        }),
        // 6-9. All 4 non-corrupt container rejections -> NOT in corrupt_md5
        json!({
            "archivo": "06_aac.m4a",
            "ruta": alb_dir.join("06_aac.m4a").to_string_lossy(),
            "error": flac_verifier_core::alac_io::ERR_AAC_IN_M4A,
        }),
        json!({
            "archivo": "07_wv_hybrid.wv",
            "ruta": alb_dir.join("07_wv_hybrid.wv").to_string_lossy(),
            "error": flac_verifier_core::wavpack_io::ERR_WAVPACK_HYBRID_NO_WVC,
        }),
        json!({
            "archivo": "08_other_m4a.m4a",
            "ruta": alb_dir.join("08_other_m4a.m4a").to_string_lossy(),
            "error": "Unsupported non-ALAC codec inside .m4a container (detected 'ac-3')",
        }),
        json!({
            "archivo": "09_wv_dsd.wv",
            "ruta": alb_dir.join("09_wv_dsd.wv").to_string_lossy(),
            "error": "WavPack DSD streams are not supported (PCM only)",
        }),
        // 10. Cancelled -> NOT in corrupt_md5
        json!({
            "archivo": "10_cancelled.flac",
            "ruta": alb_dir.join("10_cancelled.flac").to_string_lossy(),
            "cancelled": true,
            "error": "Analysis cancelled",
        }),
    ];

    db.upsert_album_results(&alb_dir.to_string_lossy(), &results, "18.0", None, None, true, true)
        .unwrap();

    let counts = db.get_sidebar_counts();
    assert_eq!(counts["corrupt_md5"], 3, "only MD5 mismatch, CRC error, and truncated FLAC belong in corrupt_md5");
    assert_eq!(counts["nonstandard_wrapper"], 1, "ID3-wrapped FLAC must appear in nonstandard_wrapper");

    let corrupt_rows = db.query_tracks(&TrackQuery {
        view: "corrupt_md5".into(),
        ..Default::default()
    });
    let corrupt_names: Vec<&str> = corrupt_rows
        .iter()
        .map(|t| t["filename"].as_str().unwrap())
        .collect();
    assert_eq!(corrupt_names, vec!["01_md5_bad.flac", "02_crc_bad.flac", "03_trunc.flac"]);

    let wrapper_rows = db.query_tracks(&TrackQuery {
        view: "nonstandard_wrapper".into(),
        ..Default::default()
    });
    assert_eq!(wrapper_rows.len(), 1);
    assert_eq!(wrapper_rows[0]["filename"], "05_id3_wrapped.flac");
    assert_eq!(wrapper_rows[0]["verdict"], "GENUINE LOSSLESS");

    // Verify Needs Review does NOT include the clean ID3-wrapped FLAC
    let review_rows = db.query_tracks(&TrackQuery {
        view: "needs_review".into(),
        ..Default::default()
    });
    assert!(
        !review_rows.iter().any(|t| t["filename"] == "05_id3_wrapped.flac"),
        "ID3-wrapped FLAC must stay out of Needs Review"
    );

    // Verify vendor extraction on get_track(id, false) and get_track(id, true)
    let id_wrapped = wrapper_rows[0]["id"].as_i64().unwrap();
    let tr_no_raw = db.get_track(id_wrapped, false).unwrap();
    let tr_with_raw = db.get_track(id_wrapped, true).unwrap();
    assert_eq!(tr_no_raw["vendor"], "CUETools 2.2.6");
    assert_eq!(tr_with_raw["vendor"], "CUETools 2.2.6");

    // Verify one-time startup backfill restores smart tags on a simulated pre-v4.4.1 DB
    drop(db);
    {
        let raw_conn = rusqlite::Connection::open(&db_path).unwrap();
        raw_conn
            .execute("UPDATE tracks SET smart_tags_json = '[]'", [])
            .unwrap();
        raw_conn
            .execute("DELETE FROM schema_meta WHERE key = 'smart_tags_v441_backfill'", [])
            .unwrap();
    }
    let reopened = LibraryDb::open(Some(&db_path.to_string_lossy())).unwrap();
    let backfilled = reopened.get_sidebar_counts();
    assert_eq!(backfilled["corrupt_md5"], 3, "backfill must restore corrupt_md5 tags on existing DBs");
    assert_eq!(backfilled["nonstandard_wrapper"], 1, "backfill must restore nonstandard_wrapper tags on existing DBs");
}

#[test]
fn standalone_quick_drop_missing_reconciliation_marks_restores_and_respects_offline_mount() {
    let dir = TempTestDir::new("libdb_standalone_missing");
    let db = Arc::new(
        LibraryDb::open(Some(&dir.path().join("library.db").to_string_lossy())).unwrap(),
    );
    let alb_dir = dir.path().join("StandaloneAlbum");
    let sig = gen_clean_stereo_program(44100, 0.2, 919);
    let flac_bytes = encode_flac_f64(&sig, &FlacEncodeOptions::new(44100, 2, 16));
    let flac_path = dir.write_file("StandaloneAlbum/01.flac", &flac_bytes);

    db.upsert_album_results(
        &alb_dir.to_string_lossy(),
        &[json!({
            "archivo": "01.flac",
            "ruta": flac_path.to_string_lossy(),
            "veredicto": "GENUINE LOSSLESS",
            "score": 1.0,
            "meta": {"sample_rate": 44100, "bits_per_sample": 16},
            "md5": {"estado": "match"},
            "esp": {"techo_hz": 22050.0},
            "problemas": [],
            "notes": [],
        })],
        "18.0",
        None,
        None,
        true,
        true,
    )
    .unwrap();

    // Also insert a standalone album pointing to a guaranteed-offline volume
    #[cfg(windows)]
    let offline_dir = r"Q:\UnpluggedUSB\MissingAlbum";
    #[cfg(not(windows))]
    let offline_dir = "/Volumes/FV_NonExistent_USB_99999/MissingAlbum";
    db.upsert_album_results(
        offline_dir,
        &[json!({
            "archivo": "01.flac",
            "ruta": format!("{offline_dir}/01.flac"),
            "veredicto": "GENUINE LOSSLESS",
            "score": 1.0,
            "meta": {"sample_rate": 44100, "bits_per_sample": 16},
            "md5": {"estado": "match"},
            "esp": {"techo_hz": 22050.0},
            "problemas": [],
            "notes": [],
        })],
        "18.0",
        None,
        None,
        true,
        true,
    )
    .unwrap();

    let mgr = ScanManager::new(
        Arc::clone(&db),
        "18.0",
        dir.path().join("covers").to_string_lossy().into_owned(),
        dir.path().join("specs").to_string_lossy().into_owned(),
        Arc::new(|_| {}),
    );

    // 1. Delete local standalone folder on online drive -> Rescan marks it Missing, leaves offline drive untouched
    fs::remove_dir_all(&alb_dir).unwrap();
    let res1 = mgr.enqueue_all_roots_scan(false, 1, false, false, "album", None);
    assert_eq!(res1["missing_marked"], 1);
    assert_eq!(res1["restored"], 0);
    assert_eq!(db.get_sidebar_counts()["missing_albums"], 1);

    // 2. Restore local standalone folder -> Rescan clears is_missing
    dir.write_file("StandaloneAlbum/01.flac", &flac_bytes);
    let res2 = mgr.enqueue_all_roots_scan(false, 1, false, false, "album", None);
    assert_eq!(res2["missing_marked"], 0);
    assert_eq!(res2["restored"], 1);
    assert_eq!(db.get_sidebar_counts()["missing_albums"], 0);

    mgr.shutdown();
}
