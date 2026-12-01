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

use flac_verifier_desktop::library_db::{LibraryDb, TrackQuery, SCHEMA_VERSION};
#[cfg(windows)]
use flac_verifier_desktop::paths::normalize_path;
use flac_verifier_desktop::paths::{
    discover_albums, is_portable_mode, path_key, resolve_data_dir, DATA_DIR_ENV_VAR,
    PORTABLE_FLAG_NAME,
};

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
        "17.5",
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
