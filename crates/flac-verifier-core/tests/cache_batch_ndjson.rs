// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 FLAC VERIFIER Contributors
//! Integration tests for per-track caching, invalidation, JSON sanitization,
//! LPT parallel batch orchestration, cancellation, and NDJSON protocol invariants.

mod common;

use std::env;
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use serde_json::{json, Value};

use flac_verifier_core::batch::{
    analyze_files_parallel, collect_flac_files, is_appledouble_stub, natural_sort_key,
    run_batch_two_phase, run_batch_two_phase_cancellable,
};
use flac_verifier_core::cache::{
    cache_path, read_cache, to_json_line, write_cache, CACHE_ENV_VAR, CACHE_SCHEMA_VERSION,
};
use flac_verifier_core::spectral::SpectralMode;
use flac_verifier_core::{analyze_file_full, analyze_file_full_cancellable, ENGINE_VERSION};

use common::{
    encode_flac_f64, gen_clean_stereo_program, lowpass_brickwall_interleaved, FlacEncodeOptions,
    TempTestDir,
};

static CACHE_ENV_LOCK: Mutex<()> = Mutex::new(());

fn collect_non_finite_keys(val: &Value, path: &str, out: &mut Vec<String>) {
    match val {
        Value::Number(n) => {
            if let Some(f) = n.as_f64() {
                if !f.is_finite() {
                    out.push(path.to_string());
                }
            }
        }
        Value::Array(arr) => {
            for (i, item) in arr.iter().enumerate() {
                collect_non_finite_keys(item, &format!("{path}[{i}]"), out);
            }
        }
        Value::Object(map) => {
            for (k, v) in map {
                collect_non_finite_keys(v, &format!("{path}.{k}"), out);
            }
        }
        _ => {}
    }
}

#[test]
fn cache_roundtrip_and_invalidation_matrix() {
    let _guard = CACHE_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = TempTestDir::new("cache_matrix");
    let cache_dir = dir.path().join("cache_root");
    fs::create_dir_all(&cache_dir).unwrap();

    let prev_env = env::var_os(CACHE_ENV_VAR);
    env::set_var(CACHE_ENV_VAR, &cache_dir);

    let sig = gen_clean_stereo_program(44100, 1.5, 2001);
    let flac_bytes = encode_flac_f64(&sig, &FlacEncodeOptions::new(44100, 2, 16));
    let track = dir.write_file("01_track.flac", &flac_bytes);

    let res = analyze_file_full(&track, SpectralMode::Full, None);
    assert!(res.get("error").is_none());
    let md5_hex = res["meta"]["md5_hex"].as_str();

    // 1. Write + read hit
    write_cache(&track, md5_hex, SpectralMode::Full, None, &res);
    let hit = read_cache(&track, md5_hex, SpectralMode::Full, None)
        .expect("cache must hit immediately after write");
    assert_eq!(hit["desde_cache"], true);
    assert_eq!(hit["veredicto"], res["veredicto"]);
    assert_eq!(hit["score"], res["score"]);

    // Atomic write must not leave stray temporary files in the cache directory
    let cpath = cache_path(&track, SpectralMode::Full, None);
    let cache_parent = cpath.parent().unwrap();
    let stray_tmps = fs::read_dir(cache_parent)
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().contains(".tmp."))
        .count();
    assert_eq!(stray_tmps, 0, "atomic cache write must leave zero .tmp files");

    // 2. SpectralMode or seconds mismatch -> cache miss
    assert!(read_cache(&track, md5_hex, SpectralMode::Center, None).is_none());
    assert!(read_cache(&track, md5_hex, SpectralMode::Seconds, Some(10.0)).is_none());

    // 3. MD5 mismatch -> cache miss
    assert!(read_cache(&track, Some("00000000000000000000000000000000"), SpectralMode::Full, None).is_none());

    // 4. ENGINE_VERSION mismatch in stored cache JSON -> cache miss
    let raw = fs::read_to_string(&cpath).unwrap();
    let mut entry: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(entry["clave"]["motor"], ENGINE_VERSION);
    assert_eq!(entry["clave"]["esquema"], CACHE_SCHEMA_VERSION);

    entry["clave"]["motor"] = json!("16.0-stale");
    fs::write(&cpath, serde_json::to_string(&entry).unwrap()).unwrap();
    assert!(
        read_cache(&track, md5_hex, SpectralMode::Full, None).is_none(),
        "stale ENGINE_VERSION must invalidate cache"
    );

    // 5. CACHE_SCHEMA_VERSION mismatch -> cache miss
    entry["clave"]["motor"] = json!(ENGINE_VERSION);
    entry["clave"]["esquema"] = json!("1.0.0-stale");
    fs::write(&cpath, serde_json::to_string(&entry).unwrap()).unwrap();
    assert!(
        read_cache(&track, md5_hex, SpectralMode::Full, None).is_none(),
        "stale CACHE_SCHEMA_VERSION must invalidate cache"
    );

    // 6. Corrupted JSON in cache file -> graceful miss (no panic)
    fs::write(&cpath, b"{not valid json").unwrap();
    assert!(read_cache(&track, md5_hex, SpectralMode::Full, None).is_none());

    // 7. Re-write fresh cache, then mutate file size on disk -> cache miss
    write_cache(&track, md5_hex, SpectralMode::Full, None, &res);
    assert!(read_cache(&track, md5_hex, SpectralMode::Full, None).is_some());
    let mut extended = flac_bytes.clone();
    extended.extend_from_slice(&[0u8; 32]);
    fs::write(&track, &extended).unwrap();
    assert!(
        read_cache(&track, md5_hex, SpectralMode::Full, None).is_none(),
        "modified file size must invalidate cache"
    );

    if let Some(prev) = prev_env {
        env::set_var(CACHE_ENV_VAR, prev);
    } else {
        env::remove_var(CACHE_ENV_VAR);
    }
}

#[test]
fn collect_flac_files_natural_sort_and_appledouble_filtering() {
    let dir = TempTestDir::new("collect_sort");
    let sig = gen_clean_stereo_program(44100, 0.5, 2002);
    let flac = encode_flac_f64(&sig, &FlacEncodeOptions::new(44100, 2, 16));

    dir.write_file("10_Ten.flac", &flac);
    dir.write_file("2_Two.flac", &flac);
    dir.write_file("1_One.flac", &flac);
    dir.write_file("README.txt", b"not audio");
    // macOS AppleDouble resource-fork stub (magic 00 05 16 07) must be filtered out
    let ad = dir.write_file("._1_One.flac", &[0x00, 0x05, 0x16, 0x07, 0x00, 0x02, 0x00, 0x00]);
    assert!(is_appledouble_stub(&ad));

    // A regular FLAC starting with `._` without AppleDouble magic is NOT an AppleDouble stub
    let not_ad = dir.write_file("._real_weird_name.flac", &flac);
    assert!(!is_appledouble_stub(&not_ad));

    let collected = collect_flac_files(dir.path()).expect("collect flac files");
    let names: Vec<String> = collected
        .iter()
        .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    assert!(
        !names.iter().any(|n| n == "._1_One.flac"),
        "AppleDouble stub must be excluded: {names:?}"
    );
    let idx1 = names.iter().position(|n| n == "1_One.flac").unwrap();
    let idx2 = names.iter().position(|n| n == "2_Two.flac").unwrap();
    let idx10 = names.iter().position(|n| n == "10_Ten.flac").unwrap();
    assert!(idx1 < idx2 && idx2 < idx10, "natural sort failed: {names:?}");

    // Natural sort key direct verification
    assert!(natural_sort_key("Track 2.flac") < natural_sort_key("Track 10.flac"));

    // Invalid/empty directory errors cleanly
    let empty_dir = dir.path().join("empty_sub");
    fs::create_dir_all(&empty_dir).unwrap();
    assert!(collect_flac_files(&empty_dir).is_err());
    assert!(collect_flac_files(Path::new("nonexistent_dir_fv_rs_99999")).is_err());
}

#[test]
fn lpt_parallel_batch_determinism_ndjson_sanitization_and_cancellation() {
    let dir = TempTestDir::new("batch_lpt");
    let opts = FlacEncodeOptions::new(44100, 2, 16);

    // Create 4 tracks of varying lengths (different sizes exercise LPT ordering)
    let mut paths = Vec::new();
    for (i, dur) in [(1, 1.0), (2, 2.2), (3, 1.5), (4, 2.6)] {
        let sig = gen_clean_stereo_program(44100, dur, 2100 + i as u64);
        let p = dir.write_file(&format!("0{i}_track.flac"), &encode_flac_f64(&sig, &opts));
        paths.push(p);
    }
    // Add one 15 kHz cut track to exercise mixed Immediate/Deferred batch handling
    let sig_cut = lowpass_brickwall_interleaved(
        &gen_clean_stereo_program(44100, 1.8, 2105),
        2,
        44100,
        15000.0,
        96,
    );
    paths.push(dir.write_file("05_cut.flac", &encode_flac_f64(&sig_cut, &opts)));

    // 1. Sequential (workers=1) vs parallel (workers=4) must produce identical results in album order
    let seq = analyze_files_parallel(&paths, SpectralMode::Full, None, 1);
    let par = analyze_files_parallel(&paths, SpectralMode::Full, None, 4);
    assert_eq!(seq.len(), par.len());
    for i in 0..seq.len() {
        assert_eq!(seq[i]["archivo"], par[i]["archivo"]);
        assert_eq!(seq[i]["veredicto"], par[i]["veredicto"]);
        assert_eq!(seq[i]["score"], par[i]["score"]);
        assert_eq!(seq[i]["esp"], par[i]["esp"]);
        // Zero NaN/Infinity anywhere in serialized NDJSON
        let mut bad_nums = Vec::new();
        collect_non_finite_keys(&par[i], "root", &mut bad_nums);
        assert!(bad_nums.is_empty(), "non-finite JSON fields: {bad_nums:?}");
        let line = to_json_line(par[i].clone());
        assert!(!line.contains("NaN") && !line.contains("Infinity"));
        let reparsed: Value = serde_json::from_str(&line).expect("valid NDJSON line");
        assert!(reparsed.is_object());
    }

    // 2. Two-phase batch runner emits start once and all 5 track results exactly once
    let mut started = false;
    let mut emitted_indices = Vec::new();
    let summary = run_batch_two_phase(
        &paths,
        SpectralMode::Full,
        None,
        3,
        false,
        |total, _workers, _cache| {
            started = true;
            assert_eq!(total, 5);
        },
        |res| {
            let idx = res["indice_original"].as_u64().unwrap() as usize;
            emitted_indices.push(idx);
        },
    );
    assert!(started);
    assert!(!summary.cancelled);
    assert_eq!(summary.results.len(), 5);
    assert_eq!(emitted_indices.len(), 5);
    emitted_indices.sort_unstable();
    assert_eq!(emitted_indices, vec![0, 1, 2, 3, 4]);

    // 3. Cancellation via AtomicBool aborts cleanly mid-track and at batch level
    let cancel_flag = AtomicBool::new(true);
    let cancelled_track =
        analyze_file_full_cancellable(&paths[0], SpectralMode::Full, None, Some(&cancel_flag));
    assert_eq!(cancelled_track["cancelled"], true);

    let mut emitted_on_cancel = 0usize;
    let cancel_batch = run_batch_two_phase_cancellable(
        &paths,
        SpectralMode::Full,
        None,
        2,
        false,
        Some(&cancel_flag),
        |_, _, _| {},
        |_| emitted_on_cancel += 1,
    );
    assert!(cancel_batch.cancelled);
    assert_eq!(emitted_on_cancel, 0);

    // 4. Mid-batch cancellation triggered after first emitted result stops remaining work
    let mid_cancel = AtomicBool::new(false);
    let mut mid_emitted = 0usize;
    let mid_summary = run_batch_two_phase_cancellable(
        &paths,
        SpectralMode::Full,
        None,
        1,
        false,
        Some(&mid_cancel),
        |_, _, _| {},
        |_| {
            mid_emitted += 1;
            mid_cancel.store(true, Ordering::Relaxed);
        },
    );
    assert!(mid_summary.cancelled);
    assert!(mid_emitted >= 1 && mid_emitted < paths.len());
}
