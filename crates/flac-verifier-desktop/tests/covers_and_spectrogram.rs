// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 FLAC VERIFIER Contributors
//! Integration tests for offline album artwork extraction/caching (`covers`)
//! and `.specz` interactive spectrogram caching/protocol (`spectrogram_bridge`).

#[path = "../../flac-verifier-core/tests/common/mod.rs"]
mod common;

use std::collections::HashSet;
use std::fs;
use std::sync::atomic::AtomicBool;

use flac_verifier_core::report_png::encode_png_rgb;
use serde_json::json;

use flac_verifier_desktop::covers::{
    cache_cover_bytes, cover_file_path, extract_album_cover, is_safe_hash, prune_unused_covers,
};
use flac_verifier_desktop::spectrogram_bridge::{
    extract_forensic_markers, get_interactive_spectrogram, pack_binary_response, read_cached_grid,
    write_cached_grid,
};

use common::{encode_flac_f64, gen_clean_stereo_program, FlacEncodeOptions, TempTestDir};

fn make_colored_png(r: u8, g: u8, b: u8) -> Vec<u8> {
    let mut rgb = Vec::with_capacity(16 * 16 * 3);
    for _ in 0..(16 * 16) {
        rgb.extend_from_slice(&[r, g, b]);
    }
    encode_png_rgb(16, 16, &rgb).expect("encode 16x16 png")
}

#[test]
fn covers_priority_corrupt_fallback_hash_validation_and_legacy_webp_pruning() {
    let dir = TempTestDir::new("covers_int");
    let cache_dir = dir.path().join("covers_cache");
    let cache_str = cache_dir.to_string_lossy().into_owned();

    // 1. Safe hash guard blocks path traversal & invalid lengths
    assert!(is_safe_hash("0123456789abcdef"));
    assert!(!is_safe_hash("../etc/passwd"));
    assert!(!is_safe_hash("0123456789abcde")); // too short (<16)
    assert!(!is_safe_hash("0123456789abcdeg")); // non-hex

    // 2. Embedded Front Cover (type 3) takes precedence over Other (type 0) and sidecar
    let png_front = make_colored_png(220, 40, 40);
    let png_other = make_colored_png(40, 220, 40);
    let png_sidecar = make_colored_png(40, 40, 220);

    let sig = gen_clean_stereo_program(44100, 0.5, 5101);
    let mut opts = FlacEncodeOptions::new(44100, 2, 16);
    opts.pictures = vec![
        (0, "image/png".into(), png_other),
        (3, "image/png".into(), png_front.clone()),
    ];
    let alb1 = dir.path().join("AlbumEmbedded");
    fs::create_dir_all(&alb1).unwrap();
    let flac1 = dir.write_file("AlbumEmbedded/01.flac", &encode_flac_f64(&sig, &opts));
    dir.write_file("AlbumEmbedded/cover.png", &png_sidecar);

    let h1 = extract_album_cover(
        &alb1.to_string_lossy(),
        Some(&[flac1.to_string_lossy().into_owned()]),
        Some(&cache_str),
    )
    .expect("embedded front cover must extract");
    let expected_front = flac_verifier_desktop::covers::cover_hash_for_bytes(&png_front);
    assert_eq!(h1, expected_front, "Front Cover (type 3) must win over type 0 and sidecar");
    let cached_path = cover_file_path(&h1, Some(&cache_str)).expect("cover file on disk");
    assert_eq!(cached_path.extension().and_then(|e| e.to_str()), Some("jpg"));
    let jpg_bytes = fs::read(&cached_path).unwrap();
    assert!(jpg_bytes.starts_with(&[0xFF, 0xD8, 0xFF]), "cached cover must be valid JPEG");

    // 3. Corrupt embedded picture gracefully falls back to valid sidecar (`FOLDER.PNG` case-insensitive)
    let mut opts_corrupt = FlacEncodeOptions::new(44100, 2, 16);
    opts_corrupt.pictures = vec![(3, "image/png".into(), b"not-a-valid-png".to_vec())];
    let alb2 = dir.path().join("AlbumFallback");
    fs::create_dir_all(&alb2).unwrap();
    let flac2 = dir.write_file("AlbumFallback/01.flac", &encode_flac_f64(&sig, &opts_corrupt));
    dir.write_file("AlbumFallback/FOLDER.PNG", &png_sidecar);

    let h2 = extract_album_cover(
        &alb2.to_string_lossy(),
        Some(&[flac2.to_string_lossy().into_owned()]),
        Some(&cache_str),
    )
    .expect("must fall back to valid FOLDER.PNG sidecar");
    assert_eq!(h2, flac_verifier_desktop::covers::cover_hash_for_bytes(&png_sidecar));

    // 4. Corrupt / empty raw bytes return None
    assert!(cache_cover_bytes(b"", Some(&cache_str)).is_none());
    assert!(cache_cover_bytes(b"corrupt-image-bytes", Some(&cache_str)).is_none());

    // 5. Legacy Python `.webp` cover read-back + pruning of unused covers
    let legacy_hash = "fedcba9876543210";
    let legacy_webp = cache_dir.join(format!("{legacy_hash}.webp"));
    fs::write(&legacy_webp, b"RIFF\x10\x00\x00\x00WEBPVP8Lxxxx").unwrap();
    assert_eq!(
        cover_file_path(legacy_hash, Some(&cache_str)),
        Some(legacy_webp.clone())
    );

    let mut active = HashSet::new();
    active.insert(h1.clone());
    let pruned = prune_unused_covers(&active, Some(&cache_str));
    assert!(pruned >= 2, "must prune unused h2.jpg and legacy .webp, pruned {pruned}");
    assert!(cover_file_path(&h1, Some(&cache_str)).is_some());
    assert!(cover_file_path(&h2, Some(&cache_str)).is_none());
    assert!(cover_file_path(legacy_hash, Some(&cache_str)).is_none());
}

#[test]
fn spectrogram_specz_roundtrip_corrupt_recovery_cancellation_offline_and_markers() {
    let dir = TempTestDir::new("spec_bridge");
    let specs_dir = dir.path().join("specs");
    let specs_str = specs_dir.to_string_lossy().into_owned();

    // 1. Direct `.specz` v2 write/read round-trip + legacy `FVSP01` compatibility + corrupt rejection
    let spec_file = specs_dir.join("unit_test.specz");
    let grid: Vec<u8> = (0..(120 * 60)).map(|i| (i % 256) as u8).collect();
    assert!(write_cached_grid(
        &spec_file, 120, 60, 44100, 12.345, -130.0, 0.0, &grid
    ));
    let loaded = read_cached_grid(&spec_file, Some(120), Some(60), false).expect("read FVSP02");
    assert_eq!(loaded.width, 120);
    assert_eq!(loaded.height, 60);
    assert_eq!(loaded.sample_rate, 44100);
    assert_eq!(loaded.grid_bytes, grid);

    // Patch magic to legacy `FVSP01`: rejected when `allow_legacy=false`, accepted when `true`
    let mut legacy_bytes = fs::read(&spec_file).unwrap();
    legacy_bytes[0..6].copy_from_slice(b"FVSP01");
    let legacy_path = specs_dir.join("legacy.specz");
    fs::write(&legacy_path, &legacy_bytes).unwrap();
    assert!(read_cached_grid(&legacy_path, Some(120), Some(60), false).is_none());
    assert!(read_cached_grid(&legacy_path, Some(120), Some(60), true).is_some());

    // Truncated / corrupt `.specz` returns None cleanly
    let bad_spec = specs_dir.join("corrupt.specz");
    fs::write(&bad_spec, b"FVSP02truncated").unwrap();
    assert!(read_cached_grid(&bad_spec, None, None, true).is_none());

    // 2. End-to-end `get_interactive_spectrogram`: compute -> cache hit -> offline fallback
    let sig = gen_clean_stereo_program(44100, 1.5, 5201);
    let flac_path = dir.write_file(
        "01_spec.flac",
        &encode_flac_f64(&sig, &FlacEncodeOptions::new(44100, 2, 16)),
    );
    let flac_str = flac_path.to_string_lossy().into_owned();

    // Cancelled request aborts cleanly
    let cancel = AtomicBool::new(true);
    let res_cancel = get_interactive_spectrogram(
        &flac_str,
        None,
        Some(&specs_str),
        true,
        Some(&cancel),
        None,
        None,
        None,
    );
    assert_eq!(res_cancel.meta["ok"], false);
    assert_eq!(res_cancel.meta["cancelled"], true);

    // First real call computes & caches `.specz`
    let res1 = get_interactive_spectrogram(
        &flac_str,
        None,
        Some(&specs_str),
        true,
        None,
        None,
        None,
        None,
    );
    assert_eq!(res1.meta["ok"], true);
    assert_eq!(res1.meta["from_cache"], false);
    let cached_path = res1.meta["cache_path"].as_str().unwrap().to_string();
    let gb1 = res1.grid_bytes.as_ref().unwrap();
    assert_eq!(gb1.len(), 720 * 320);

    // Second call hits cache identically
    let res2 = get_interactive_spectrogram(
        &flac_str,
        None,
        Some(&specs_str),
        true,
        None,
        None,
        None,
        None,
    );
    assert_eq!(res2.meta["ok"], true);
    assert_eq!(res2.meta["from_cache"], true);
    assert_eq!(res2.grid_bytes.as_ref().unwrap(), gb1);

    // Remove the source FLAC (simulating disconnected NAS/drive) -> offline cache resolves cleanly!
    fs::remove_file(&flac_path).unwrap();
    let res_off = get_interactive_spectrogram(
        &flac_str,
        None,
        Some(&specs_str),
        true,
        None,
        Some(&cached_path),
        None,
        None,
    );
    assert_eq!(res_off.meta["ok"], true);
    assert_eq!(res_off.meta["offline_cache"], true);
    assert_eq!(res_off.grid_bytes.as_ref().unwrap(), gb1);

    // Binary IPC framing `[u32 LE meta_len][meta_json][raw_grid]`
    let packed = pack_binary_response(&res_off.meta, res_off.grid_bytes.as_deref());
    let meta_len = u32::from_le_bytes(packed[0..4].try_into().unwrap()) as usize;
    assert_eq!(packed.len(), 4 + meta_len + gb1.len());
    let parsed_meta: serde_json::Value = serde_json::from_slice(&packed[4..4 + meta_len]).unwrap();
    assert_eq!(parsed_meta["ok"], true);

    // Forensic markers extraction
    let markers = extract_forensic_markers(Some(&json!({
        "veredicto": "PROBABLE UPSCALE",
        "meta": {"sample_rate": 96000},
        "esp": {
            "muro_brickwall_nyquist": true,
            "techo_hz": 22050.0,
            "gradiente_nyquist_db_khz": 51.0,
            "mdct_lattice_detected": true,
            "mdct_lattice_family": "MDCT-1024 (Vorbis/AAC)",
            "mdct_lattice_snr": 14.0
        }
    })));
    assert!(markers.len() >= 2, "expected forensic markers, got {markers:?}");
}

#[test]
fn spectrogram_markers_respect_core_exemptions_and_dynamic_bitdepth() {
    // 1a. Sub-ceiling acoustic folding must not emit a folding alarm marker
    let exempted_fold = extract_forensic_markers(Some(&json!({
        "veredicto": "PROBABLY LOSSLESS",
        "meta": {"sample_rate": 44100, "bits_per_sample": 16},
        "esp": {
            "techo_hz": 12100.0,
            "clase_corte": "no_cutoff",
            "decaimiento_acustico_suave": true,
            "rolloff_banda_limitada_genuina": true,
            "spectral_folding_detected": true,
            "spectral_folding_pivot_hz": 12000.0,
            "finding_codes": []
        }
    })));
    assert!(
        !exempted_fold.iter().any(|m| m["kind"] == "folding"),
        "sub-ceiling acoustic folding must not emit folding alarm marker: {exempted_fold:?}"
    );

    // 1b. Uncorroborated 20 kHz shelf on GENUINE LOSSLESS emits subtle inconclusive marker
    let exempted_shelf = extract_forensic_markers(Some(&json!({
        "veredicto": "GENUINE LOSSLESS",
        "meta": {"sample_rate": 44100, "bits_per_sample": 16},
        "esp": {
            "techo_hz": 20000.0,
            "clase_corte": "no_cutoff",
            "sospecha_corte_opus_20k": true,
            "caida_opus_20k_db": 28.0,
            "finding_codes": []
        }
    })));
    let shelf = exempted_shelf
        .iter()
        .find(|m| m["kind"] == "shelf")
        .expect("subtle shelf marker");
    assert_eq!(shelf["subtle"], true);
    assert!(shelf["label"].as_str().unwrap().contains("inconclusive"));

    // 2. 32-bit zero-padded container shows "32-bit", not hardcoded "24-bit"
    let padded_32 = extract_forensic_markers(Some(&json!({
        "veredicto": "PROBABLE UPSCALE",
        "meta": {"sample_rate": 48000, "bits_per_sample": 32},
        "bdi": {"aplica": true, "lsbs": "empty", "forense_bits": {"es_padded_16_en_24": true}},
        "esp": {"techo_hz": 24000.0, "finding_codes": ["padded_16_in_24"]}
    })));
    let bd = padded_32.iter().find(|m| m["kind"] == "bitdepth").expect("bitdepth marker");
    assert!(
        bd["label"].as_str().unwrap().contains("32-bit"),
        "expected dynamic 32-bit label, got {bd:?}"
    );

    // 3. SBR and DSD parity markers
    let sbr_dsd = extract_forensic_markers(Some(&json!({
        "veredicto": "PROBABLE UPSCALE",
        "meta": {"sample_rate": 44100, "bits_per_sample": 16},
        "esp": {"sbr_qmf_detectado": true, "sbr_qmf_z": 10.5, "techo_hz": 20000.0}
    })));
    assert!(sbr_dsd.iter().any(|m| m["kind"] == "sbr"));

    let dsd = extract_forensic_markers(Some(&json!({
        "veredicto": "GENUINE LOSSLESS",
        "meta": {"sample_rate": 88200, "bits_per_sample": 24},
        "esp": {"es_transferencia_dsd": true, "techo_hz": 22000.0}
    })));
    assert!(dsd.iter().any(|m| m["label"] == "DSD noise shaping" && m["subtle"] == true));

    // 4. Album-rescued Hi-Res PROBABLY LOSSLESS does not get hires_ceiling alarm
    let rescued_hr = extract_forensic_markers(Some(&json!({
        "veredicto": "PROBABLY LOSSLESS",
        "coherencia_album": true,
        "album_coherence_action": "rescued_lossless",
        "meta": {"sample_rate": 96000, "bits_per_sample": 24},
        "esp": {"techo_hz": 19500.0, "finding_codes": []}
    })));
    assert!(
        !rescued_hr.iter().any(|m| m["kind"] == "hires_ceiling"),
        "rescued Hi-Res track must not show hires_ceiling alarm: {rescued_hr:?}"
    );
}
