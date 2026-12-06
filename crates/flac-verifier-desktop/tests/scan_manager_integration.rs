// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 FLAC VERIFIER Contributors
//! End-to-end integration tests for `ScanManager`:
//! Library root scanning, incremental skips, cancel-and-requeue race safety,
//! Quick Drop execution, promotion to library, and post-scan PDF generation.

#[path = "../../flac-verifier-core/tests/common/mod.rs"]
mod common;

use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use flac_verifier_core::ENGINE_VERSION;
use serde_json::Value;

use flac_verifier_desktop::library_db::LibraryDb;
use flac_verifier_desktop::scan_manager::ScanManager;

use common::{
    encode_flac_f64, gen_clean_stereo_program, minimal_valid_png_bytes, FlacEncodeOptions,
    TempTestDir,
};

fn wait_until(timeout: Duration, mut cond: impl FnMut() -> bool) -> bool {
    let start = Instant::now();
    while start.elapsed() < timeout {
        if cond() {
            return true;
        }
        thread::sleep(Duration::from_millis(20));
    }
    false
}

#[test]
fn library_root_scan_incremental_skip_and_requeue_after_drain() {
    let dir = TempTestDir::new("scan_mgr_lib");
    let db_path = dir.path().join("library.db");
    let covers_dir = dir.path().join("covers");
    let specs_dir = dir.path().join("specs");
    let music_root = dir.path().join("MusicRoot");
    let album_a = music_root.join("AlbumA");
    let album_b = music_root.join("AlbumB");
    fs::create_dir_all(&album_a).unwrap();
    fs::create_dir_all(&album_b).unwrap();

    let sig = gen_clean_stereo_program(44100, 1.0, 6101);
    let mut opts = FlacEncodeOptions::new(44100, 2, 16);
    opts.vorbis_comments = vec![
        ("ARTIST".into(), "Scan Artist".into()),
        ("ALBUM".into(), "Album A".into()),
    ];
    opts.pictures = vec![(3, "image/png".into(), minimal_valid_png_bytes())];
    let flac = encode_flac_f64(&sig, &opts);
    dir.write_file("MusicRoot/AlbumA/01 - Opening.flac", &flac);
    dir.write_file("MusicRoot/AlbumA/02 - Finale.flac", &flac);

    let db = Arc::new(LibraryDb::open(Some(&db_path.to_string_lossy())).unwrap());
    let events: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
    let ev_sink = Arc::clone(&events);
    let mgr = ScanManager::new(
        Arc::clone(&db),
        ENGINE_VERSION,
        covers_dir.to_string_lossy().into_owned(),
        specs_dir.to_string_lossy().into_owned(),
        Arc::new(move |ev| {
            ev_sink.lock().unwrap().push(ev);
        }),
    );

    let root = db
        .add_root(&music_root.to_string_lossy(), Some("TestLib"))
        .unwrap();
    let root_id = root["id"].as_i64().unwrap();

    // 1. Initial scan queues AlbumA (2 tracks) and indexes it into SQLite
    let q1 = mgr
        .enqueue_root_scan(root_id, false, 2, true, false, "album", None)
        .expect("enqueue root scan");
    assert_eq!(q1["queued"], 1);
    assert!(
        wait_until(Duration::from_secs(20), || {
            mgr.library_status()["state"] == "idle" && db.get_sidebar_counts()["tracks"] == 2
        }),
        "library scan did not finish in time; status={:?}",
        mgr.library_status()
    );
    assert_eq!(db.get_sidebar_counts()["albums"], 1);
    assert_eq!(db.get_sidebar_counts()["genuine"], 2);

    // 2. Incremental re-scan with unchanged files skips AlbumA cleanly (queued=0, skipped=1)
    let q2 = mgr
        .enqueue_root_scan(root_id, false, 2, false, false, "album", None)
        .expect("incremental rescan");
    assert_eq!(q2["queued"], 0);
    assert_eq!(q2["skipped"], 1);

    // 3. Add AlbumB and enqueue right after drain to verify clean re-spawn (no stuck queue)
    dir.write_file("MusicRoot/AlbumB/01 - Bonus.flac", &flac);
    let q3 = mgr
        .enqueue_root_scan(root_id, false, 2, false, false, "album", None)
        .expect("enqueue AlbumB");
    assert_eq!(q3["queued"], 1);
    assert_eq!(q3["skipped"], 1);
    assert!(
        wait_until(Duration::from_secs(20), || {
            mgr.library_status()["state"] == "idle" && db.get_sidebar_counts()["tracks"] == 3
        }),
        "second library scan did not finish; status={:?}",
        mgr.library_status()
    );

    // 4. Generate library album PDF without re-scanning
    let albums = db.query_albums(None, "", "", "recent", false);
    assert_eq!(albums.len(), 2);
    let alb_id = albums[0]["id"].as_i64().unwrap();
    let alb_folder = albums[0]["folder_path"].as_str().unwrap();
    let pdf_dir = dir.path().join("pdfs");
    fs::create_dir_all(&pdf_dir).unwrap();
    let pdf_res = mgr.generate_album_pdf(alb_id, alb_folder, Some(&pdf_dir.to_string_lossy()));
    assert_eq!(pdf_res["ok"], true, "album PDF failed: {pdf_res}");
    let pdf_path = pdf_res["pdf_path"].as_str().unwrap();
    assert!(PathBuf::from(pdf_path).is_file());
    assert!(mgr.is_known_generated_pdf(pdf_path));

    mgr.shutdown();
}

#[test]
fn library_pause_halts_mid_album_and_resumes_cleanly() {
    let dir = TempTestDir::new("scan_mgr_pause");
    let db_path = dir.path().join("library.db");
    let covers_dir = dir.path().join("covers");
    let specs_dir = dir.path().join("specs");
    let music_root = dir.path().join("MusicRoot");

    // Create 3 albums x 4 tracks (12 tracks total, 2.0 s each) so track-level pause
    // always catches remaining tracks inside the active WorkPool before completion.
    let sig = gen_clean_stereo_program(44100, 2.0, 7701);
    for alb_idx in 1..=3usize {
        let alb_dir = music_root.join(format!("Album_{alb_idx:02}"));
        fs::create_dir_all(&alb_dir).unwrap();
        let mut opts = FlacEncodeOptions::new(44100, 2, 16);
        opts.vorbis_comments = vec![
            ("ARTIST".into(), "Pause Artist".into()),
            ("ALBUM".into(), format!("Pause Album {alb_idx}")),
        ];
        let flac = encode_flac_f64(&sig, &opts);
        for trk_idx in 1..=4usize {
            dir.write_file(
                &format!("MusicRoot/Album_{alb_idx:02}/{trk_idx:02} - Track.flac"),
                &flac,
            );
        }
    }

    let db = Arc::new(LibraryDb::open(Some(&db_path.to_string_lossy())).unwrap());
    let mgr = ScanManager::new(
        Arc::clone(&db),
        ENGINE_VERSION,
        covers_dir.to_string_lossy().into_owned(),
        specs_dir.to_string_lossy().into_owned(),
        Arc::new(|_| {}),
    );

    let root = db
        .add_root(&music_root.to_string_lossy(), Some("PauseRoot"))
        .unwrap();
    let root_id = root["id"].as_i64().unwrap();

    let q = mgr
        .enqueue_root_scan(root_id, true, 2, true, false, "album", None)
        .expect("enqueue pause scan");
    assert_eq!(q["queued"], 3);

    // Pause immediately; workers must stop dispatching remaining tracks and reach `paused`.
    mgr.pause_library();
    assert!(
        wait_until(Duration::from_secs(10), || {
            mgr.library_status()["state"] == "paused"
        }),
        "scan did not reach paused state promptly; status={:?}",
        mgr.library_status()
    );

    let st_paused = mgr.library_status();
    let done_at_pause = st_paused["tracks_done"].as_u64().unwrap_or(0);
    let total_tracks = st_paused["tracks_total"].as_u64().unwrap_or(0);
    assert_eq!(total_tracks, 12);
    assert!(
        done_at_pause < total_tracks,
        "pause must halt before draining all tracks (done={done_at_pause}/{total_tracks})"
    );

    // Verify no further tracks are processed while paused.
    thread::sleep(Duration::from_millis(200));
    let st_still_paused = mgr.library_status();
    assert_eq!(st_still_paused["state"], "paused");
    assert_eq!(
        st_still_paused["tracks_done"].as_u64().unwrap_or(0),
        done_at_pause,
        "tracks_done must not advance while paused"
    );

    // Resume and verify all 3 albums / 12 tracks complete cleanly.
    mgr.resume_library();
    assert!(
        wait_until(Duration::from_secs(30), || {
            mgr.library_status()["state"] == "idle" && db.get_sidebar_counts()["tracks"] == 12
        }),
        "resumed scan did not finish cleanly; status={:?}, counts={:?}",
        mgr.library_status(),
        db.get_sidebar_counts()
    );
    assert_eq!(db.get_sidebar_counts()["albums"], 3);
    assert_eq!(db.get_sidebar_counts()["tracks"], 12);

    // Incremental rescan afterwards must skip all 3 indexed albums.
    let q_inc = mgr
        .enqueue_root_scan(root_id, false, 2, false, false, "album", None)
        .expect("incremental rescan after resume");
    assert_eq!(q_inc["queued"], 0);
    assert_eq!(q_inc["skipped"], 3);

    mgr.shutdown();
}

#[test]
fn quick_drop_scan_promote_to_library_and_post_scan_pdf() {
    let dir = TempTestDir::new("scan_mgr_qd");
    let db_path = dir.path().join("library.db");
    let covers_dir = dir.path().join("covers");
    let specs_dir = dir.path().join("specs");
    let qd_album = dir.path().join("QuickDropAlbum");
    fs::create_dir_all(&qd_album).unwrap();

    let sig = gen_clean_stereo_program(44100, 1.0, 6201);
    let flac = encode_flac_f64(&sig, &FlacEncodeOptions::new(44100, 2, 16));
    dir.write_file("QuickDropAlbum/01 - Quick.flac", &flac);

    let db = Arc::new(LibraryDb::open(Some(&db_path.to_string_lossy())).unwrap());
    let mgr = ScanManager::new(
        Arc::clone(&db),
        ENGINE_VERSION,
        covers_dir.to_string_lossy().into_owned(),
        specs_dir.to_string_lossy().into_owned(),
        Arc::new(|_| {}),
    );

    let started = mgr
        .start_quick_drop(&qd_album.to_string_lossy(), 2, true, false, "album", None)
        .expect("start_quick_drop");
    assert_eq!(started["album_count"], 1);

    assert!(
        wait_until(Duration::from_secs(20), || {
            mgr.quick_drop_status()["state"] == "finished"
        }),
        "Quick Drop did not finish: {:?}",
        mgr.quick_drop_status()
    );

    // Before promotion, Library DB still has 0 albums
    assert_eq!(db.get_sidebar_counts()["albums"], 0);

    // Promote finished Quick Drop to Library DB
    let promoted = mgr.promote_last_quick_drop_to_library();
    assert_eq!(promoted.len(), 1);
    assert_eq!(db.get_sidebar_counts()["albums"], 1);
    assert_eq!(db.get_sidebar_counts()["tracks"], 1);

    // Post-scan Quick Drop PDF generation into custom dir without re-scanning
    let pdf_out = dir.path().join("qd_pdfs");
    fs::create_dir_all(&pdf_out).unwrap();
    let pdf_res = mgr.generate_quick_drop_pdf("custom", Some(&pdf_out.to_string_lossy()));
    assert_eq!(pdf_res["ok"], true, "Quick Drop PDF failed: {pdf_res}");
    let paths = pdf_res["pdf_paths"].as_array().unwrap();
    assert_eq!(paths.len(), 1);
    let pdf_p = paths[0].as_str().unwrap();
    assert!(PathBuf::from(pdf_p).is_file());
    assert!(mgr.is_known_generated_pdf(pdf_p));

    // Security regression: IPC reveal/open authorization guards (UNC & arbitrary local PDFs)
    assert!(
        !mgr.is_authorized_reveal_path(r"\\attacker.example\share\secret.flac"),
        "unregistered UNC path must be blocked before any SMB access"
    );
    assert!(
        !mgr.is_authorized_external_pdf(r"\\attacker.example\share\evil.pdf", None),
        "unregistered UNC PDF must be blocked"
    );
    assert!(
        !mgr.is_authorized_external_pdf(
            &dir.path().join("unregistered_local.pdf").to_string_lossy(),
            None
        ),
        "arbitrary local PDF outside roots/reports must be blocked"
    );
    assert!(
        !mgr.is_authorized_external_pdf(
            &pdf_out.join("not_a_pdf.exe").to_string_lossy(),
            Some(&pdf_out.to_string_lossy())
        ),
        "non-PDF executable inside custom_pdf_dir must be blocked"
    );
    assert!(
        mgr.is_authorized_external_pdf(pdf_p, None),
        "session-generated PDF must be authorized"
    );
    assert!(
        mgr.is_authorized_external_pdf(
            &pdf_out.join("other_report.pdf").to_string_lossy(),
            Some(&pdf_out.to_string_lossy())
        ),
        "PDF inside configured custom_pdf_dir must be authorized"
    );
    // Sibling prefix bypass guard: `\\nas\music` must never authorize `\\nas\music2\track.flac`.
    assert!(!flac_verifier_desktop::library_db::path_key_is_under(
        r"\\nas\music2\track.flac",
        r"\\nas\music"
    ));
    assert!(flac_verifier_desktop::library_db::path_key_is_under(
        r"\\nas\music\album\01.flac",
        r"\\nas\music"
    ));

    // Repeated Quick Drop invocations must cleanly join the previous worker outside the mutex.
    let started2 = mgr
        .start_quick_drop(&qd_album.to_string_lossy(), 2, true, false, "album", None)
        .expect("second start_quick_drop");
    assert_eq!(started2["album_count"], 1);
    assert!(wait_until(Duration::from_secs(20), || {
        mgr.quick_drop_status()["state"] == "finished"
    }));

    // Contextual album PDF lifecycle: none -> custom folder -> invalidate on re-verify -> album folder -> deleted
    let promoted_id = promoted[0]["id"].as_i64().unwrap();
    let promoted_folder = promoted[0]["folder_path"].as_str().unwrap();
    assert!(
        mgr.resolve_album_pdf(promoted_id, promoted_folder).is_none(),
        "album with no report must resolve to None"
    );

    let custom_dir = dir.path().join("custom_album_pdfs");
    fs::create_dir_all(&custom_dir).unwrap();
    let gen_custom = mgr.generate_album_pdf(
        promoted_id,
        promoted_folder,
        Some(&custom_dir.to_string_lossy()),
    );
    assert_eq!(gen_custom["ok"], true, "custom album PDF failed: {gen_custom}");
    let custom_pdf_path = gen_custom["pdf_path"].as_str().unwrap().to_string();
    assert!(PathBuf::from(&custom_pdf_path).is_file());
    assert_eq!(
        mgr.resolve_album_pdf(promoted_id, promoted_folder).as_deref(),
        Some(custom_pdf_path.as_str()),
        "custom-folder album PDF must persist for Open PDF / Reveal PDF"
    );
    assert!(mgr.is_authorized_reveal_path(&custom_pdf_path));
    assert!(mgr.is_authorized_external_pdf(&custom_pdf_path, None));

    // Re-verify invalidation must hide any older PDF until regenerated.
    mgr.invalidate_album_pdf(promoted_id);
    assert!(
        mgr.resolve_album_pdf(promoted_id, promoted_folder).is_none(),
        "invalidated album must revert to Generate PDF Report even while old file exists"
    );

    // Generating in album folder uses clean `<Album> - FLAC Verifier.pdf` naming;
    // deleting via `delete_album_pdf` removes both the named and legacy reports cleanly.
    let gen_default = mgr.generate_album_pdf(promoted_id, promoted_folder, None);
    assert_eq!(gen_default["ok"], true, "default album PDF failed: {gen_default}");
    let default_pdf_path = gen_default["pdf_path"].as_str().unwrap().to_string();
    assert!(
        default_pdf_path.ends_with("QuickDropAlbum - FLAC Verifier.pdf"),
        "expected clean album PDF filename, got: {default_pdf_path}"
    );
    assert_eq!(
        mgr.resolve_album_pdf(promoted_id, promoted_folder).as_deref(),
        Some(default_pdf_path.as_str())
    );
    fs::remove_file(&default_pdf_path).unwrap();
    assert!(
        mgr.resolve_album_pdf(promoted_id, promoted_folder).is_none(),
        "externally deleted PDF must automatically revert to None"
    );

    // Backward compatibility: legacy `flac_verifier_report.pdf` is still detected and deletable.
    let legacy_pdf = PathBuf::from(promoted_folder).join(flac_verifier_core::report_pdf::REPORT_NAME);
    fs::write(&legacy_pdf, b"%PDF-1.4\n%%EOF\n").unwrap();
    assert!(
        mgr.resolve_album_pdf(promoted_id, promoted_folder)
            .as_deref()
            .is_some_and(|p| p.ends_with("flac_verifier_report.pdf")),
        "legacy flac_verifier_report.pdf must still be resolved"
    );
    let removed_n = mgr.delete_album_pdf(promoted_id, promoted_folder, None);
    assert_eq!(removed_n, 1, "delete_album_pdf must remove legacy PDF when requested");
    assert!(!legacy_pdf.exists());
    assert!(mgr.resolve_album_pdf(promoted_id, promoted_folder).is_none());

    // Custom-folder PDF deletion when removing album with delete_pdf=true
    let gen_custom2 = mgr.generate_album_pdf(
        promoted_id,
        promoted_folder,
        Some(&custom_dir.to_string_lossy()),
    );
    assert_eq!(gen_custom2["ok"], true);
    let custom_pdf2 = PathBuf::from(gen_custom2["pdf_path"].as_str().unwrap());
    assert!(custom_pdf2.is_file());
    let removed_custom = mgr.delete_album_pdf(promoted_id, promoted_folder, None);
    assert_eq!(removed_custom, 1, "delete_album_pdf must remove recorded custom-folder PDF");
    assert!(!custom_pdf2.exists());

    mgr.shutdown();
}
