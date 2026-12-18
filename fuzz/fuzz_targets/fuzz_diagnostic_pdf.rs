// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 FLAC VERIFIER Contributors
#![no_main]

use std::path::Path;

use libfuzzer_sys::fuzz_target;
use serde_json::{json, Value};

use flac_verifier_core::diagnostic::{
    build_album_diagnostic, build_track_diagnostic, build_verdict_issue_url,
    clean_diagnostic_filename, percent_encode_query_value, sanitize_album_label,
    sanitize_diagnostic_filename, sanitize_track_for_diagnostic, scrub_local_paths_in_text,
    validate_verdict_issue_url, DiagnosticContext,
};
use flac_verifier_core::report_pdf::{
    format_export_path, format_pdf_target_labels, report_path, PathPrivacyOptions,
};
use flac_verifier_core::report_png::{build_magma_lut, encode_png_rgb, render_spectrogram_rgb};
use flac_verifier_core::spectrogram::SpectrogramGrid;

fuzz_target!(|data: &[u8]| {
    if data.len() > 256 * 1024 || data.is_empty() {
        return;
    }

    let lossy = String::from_utf8_lossy(data);
    let flags = data[0];
    let include_folder_names = (flags & 1) != 0;
    let include_drive_path = (flags & 2) != 0;

    // 1. Pure string sanitization & URL helpers (zero disk I/O)
    let safe_name = sanitize_diagnostic_filename(&lossy);
    let _ = sanitize_album_label(&lossy);
    let _ = clean_diagnostic_filename(Some(&lossy));
    let _ = clean_diagnostic_filename(None);
    let _ = scrub_local_paths_in_text(&lossy);
    let _ = percent_encode_query_value(&lossy);
    let _ = validate_verdict_issue_url(&lossy);

    // 2. Diagnostic payload sanitization (both raw JSON and structured track fallback)
    let verdict = match (flags >> 2) % 5 {
        0 => "GENUINE LOSSLESS",
        1 => "PROBABLY LOSSLESS",
        2 => "SUSPICIOUS",
        3 => "PROBABLE UPSCALE",
        _ => "INDETERMINATE",
    };
    let structured_track = json!({
        "indice_original": 0,
        "archivo": lossy.as_ref(),
        "ruta": format!("C:\\Users\\Fuzzer\\Music\\{}", lossy.as_ref()),
        "veredicto": verdict,
        "score": 0.72,
        "dr": 10.5,
        "meta": {
            "sample_rate": 96000,
            "bits_per_sample": 24,
            "canales": 2,
            "duracion": 123.4,
            "album_tag": lossy.as_ref(),
            "local_root": "/Users/fuzzer/Secret"
        },
        "md5": { "estado": "match", "detalle": lossy.as_ref() },
        "clip": { "hay_clipping": (flags & 4) != 0, "runs_clip": (flags & 7) },
        "bdi": { "aplica": true, "lsbs": "active", "resolucion_efectiva_bits": 24 },
        "esp": {
            "nyquist": 48000.0,
            "techo_hz": 22050.0,
            "techo_rel_nyquist": 0.46,
            "corte_detectado": (flags & 8) != 0,
            "corte_artificial": (flags & 16) != 0,
            "frecuencia_corte": 20000.0,
            "sbr_qmf_detectado": (flags & 32) != 0,
            "sbr_qmf_z": 11.2,
            "mdct_lattice_detected": (flags & 64) != 0,
            "mdct_lattice_family": "MDCT-1024",
            "es_transferencia_dsd": (flags & 128) != 0,
            "espectrograma": "/home/fuzzer/spec.png"
        },
        "problemas": [lossy.as_ref()],
        "notes": [lossy.as_ref()],
        "evidencias_forenses": [lossy.as_ref()]
    });

    let parsed_json: Value =
        serde_json::from_slice(data).unwrap_or_else(|_| structured_track.clone());

    let mut ctx = DiagnosticContext::new("4.2.3", "FuzzOS");
    ctx.album_title = Some(lossy.to_string());
    ctx.include_folder_names = include_folder_names;

    let _ = sanitize_track_for_diagnostic(&parsed_json, include_folder_names);
    let track_diag =
        build_track_diagnostic(&parsed_json, Some(std::slice::from_ref(&parsed_json)), &ctx);
    let _ = build_verdict_issue_url(&track_diag);

    let structured_tracks = vec![structured_track];
    let album_diag = build_album_diagnostic(&structured_tracks, &ctx);
    let _ = build_verdict_issue_url(&album_diag);

    // 3. Magma LUT, spectrogram RGB rasterizer, and pure in-memory PNG encoder
    let _ = build_magma_lut();
    let gw = (data.get(1).copied().unwrap_or(64) as usize).clamp(0, 128);
    let gh = (data.get(2).copied().unwrap_or(32) as usize).clamp(0, 128);
    let grid_len = gw.saturating_mul(gh);
    let mut grid_bytes = vec![0u8; grid_len];
    if !grid_bytes.is_empty() {
        let src = &data[data.len().min(3)..];
        if !src.is_empty() {
            for (i, b) in grid_bytes.iter_mut().enumerate() {
                *b = src[i % src.len()];
            }
        }
    }
    let grid = SpectrogramGrid {
        width: gw,
        height: gh,
        sample_rate: 96_000,
        nyquist_hz: 48_000.0,
        duration_s: 180.0,
        min_db: -130.0,
        max_db: 0.0,
        grid_bytes,
    };

    let rendered = render_spectrogram_rgb(&grid, Some(&parsed_json));
    let _ = encode_png_rgb(rendered.width, rendered.height, &rendered.rgb);
    let _ = encode_png_rgb(gw, gh, &data[..data.len().min(4096)]);

    // 4. Pure in-memory PDF path/label helpers (no disk writes; full PDF file
    // serialization is covered by `report_pdf` unit and integration tests).
    let privacy = PathPrivacyOptions {
        include_drive_path,
        include_folder_names,
    };
    let _ = format_export_path(&lossy, privacy);
    let _ = format_pdf_target_labels(Path::new(&safe_name), &structured_tracks, privacy);
    let _ = report_path(Path::new(&safe_name), None);
});
