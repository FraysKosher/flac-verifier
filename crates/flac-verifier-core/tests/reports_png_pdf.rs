// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 FLAC VERIFIER Contributors
//! Strict specification compliance tests for the pure-Rust Magma PNG encoder
//! and the pure-Rust PDF 1.4 forensic report generator.

mod common;

use std::fs;
use std::io::Read;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;

use flate2::read::ZlibDecoder;
use serde_json::json;

use flac_verifier_core::report_pdf::{
    format_export_path, generate_pdf_report, generate_pdf_report_cancellable,
    generate_pdf_report_with_options, report_path, PathPrivacyOptions,
};
use flac_verifier_core::report_png::{
    encode_png_rgb, render_spectrogram_rgb, save_spectrogram_png,
};
use flac_verifier_core::spectrogram::SpectrogramGrid;

use common::{encode_flac_f64, gen_clean_stereo_program, FlacEncodeOptions, TempTestDir};

fn crc32_ieee(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

/// Validates PNG signature, every chunk's IEEE CRC-32, IHDR fields, IDAT zlib
/// decompression + Sub unfiltering, and IEND termination.
fn validate_and_decode_png_rgb(png: &[u8]) -> (usize, usize, Vec<u8>) {
    assert!(png.len() >= 8 + 25 + 12);
    assert_eq!(&png[0..8], &[137, 80, 78, 71, 13, 10, 26, 10]);

    let mut pos = 8usize;
    let mut width = 0usize;
    let mut height = 0usize;
    let mut idat_all = Vec::new();
    let mut saw_ihdr = false;
    let mut saw_iend = false;

    while pos < png.len() {
        assert!(pos + 12 <= png.len(), "truncated PNG chunk at offset {pos}");
        let len = u32::from_be_bytes(png[pos..pos + 4].try_into().unwrap()) as usize;
        let ctype = &png[pos + 4..pos + 8];
        let data_start = pos + 8;
        let data_end = data_start + len;
        assert!(data_end + 4 <= png.len(), "truncated PNG chunk payload");
        let payload = &png[data_start..data_end];
        let stored_crc = u32::from_be_bytes(png[data_end..data_end + 4].try_into().unwrap());
        let calc_crc = crc32_ieee(&png[pos + 4..data_end]);
        assert_eq!(
            stored_crc,
            calc_crc,
            "CRC-32 mismatch on PNG chunk {:?}",
            String::from_utf8_lossy(ctype)
        );

        match ctype {
            b"IHDR" => {
                assert_eq!(len, 13);
                width = u32::from_be_bytes(payload[0..4].try_into().unwrap()) as usize;
                height = u32::from_be_bytes(payload[4..8].try_into().unwrap()) as usize;
                assert_eq!(payload[8], 8, "bit depth must be 8");
                assert_eq!(payload[9], 2, "color type must be RGB (2)");
                assert_eq!(payload[10], 0, "compression method must be 0");
                assert_eq!(payload[11], 0, "filter method must be 0");
                assert_eq!(payload[12], 0, "interlace must be 0");
                saw_ihdr = true;
            }
            b"IDAT" => idat_all.extend_from_slice(payload),
            b"IEND" => {
                assert_eq!(len, 0);
                saw_iend = true;
            }
            _ => {}
        }
        pos = data_end + 4;
    }

    assert!(saw_ihdr && saw_iend, "PNG must contain IHDR and IEND");
    assert_eq!(pos, png.len());

    let mut raw = Vec::new();
    ZlibDecoder::new(&idat_all[..])
        .read_to_end(&mut raw)
        .expect("IDAT must be valid zlib stream");
    let stride = width * 3;
    assert_eq!(raw.len(), height * (stride + 1));

    // Unfilter every scanline (supports filter 0 None and filter 1 Sub)
    let mut rgb = vec![0u8; height * stride];
    for y in 0..height {
        let row = &raw[y * (stride + 1)..(y + 1) * (stride + 1)];
        let dst = &mut rgb[y * stride..(y + 1) * stride];
        match row[0] {
            0 => dst.copy_from_slice(&row[1..]),
            1 => {
                for i in 0..stride {
                    let left = if i >= 3 { dst[i - 3] } else { 0 };
                    dst[i] = row[i + 1].wrapping_add(left);
                }
            }
            other => panic!("unexpected PNG scanline filter type {other}"),
        }
    }
    (width, height, rgb)
}

#[test]
fn png_magma_encoder_roundtrip_crc_sub_filter_overlays_and_disk_save() {
    let dir = TempTestDir::new("png_spec");

    // 1. Direct RGB round-trip through PNG Sub filter + zlib + IEEE CRC-32
    let mut src_rgb = Vec::with_capacity(64 * 32 * 3);
    for y in 0..32u8 {
        for x in 0..64u8 {
            src_rgb.push(x.wrapping_mul(4));
            src_rgb.push(y.wrapping_mul(8));
            src_rgb.push(x ^ y);
        }
    }
    let png = encode_png_rgb(64, 32, &src_rgb).expect("encode_png_rgb");
    let (w, h, decoded_rgb) = validate_and_decode_png_rgb(&png);
    assert_eq!((w, h), (64, 32));
    assert_eq!(decoded_rgb, src_rgb, "unfiltered PNG pixels must match source RGB bit-for-bit");

    // 2. Spectrogram rendering with forensic overlay markers changes pixels vs clean render
    let grid = SpectrogramGrid {
        width: 180,
        height: 90,
        sample_rate: 44100,
        nyquist_hz: 22050.0,
        duration_s: 120.0,
        min_db: -130.0,
        max_db: 0.0,
        grid_bytes: (0..(180 * 90)).map(|i| ((i * 7) % 256) as u8).collect(),
    };
    let clean_render = render_spectrogram_rgb(&grid, None);
    let overlaid_res = json!({
        "esp": {
            "muro_brickwall_nyquist": true,
            "techo_hz": 16000.0,
            "gradiente_nyquist_db_khz": 48.0,
            "mdct_lattice_detected": true,
            "mdct_lattice_family": "PQMF-576 (MP3)",
            "mdct_lattice_snr": 15.2,
            "sbr_qmf_detectado": true,
            "sbr_qmf_z": 11.4,
            "spectral_folding_detected": true,
            "spectral_folding_pivot_hz": 10000.0,
            "neural_vocoder_detected": true,
            "vocoder_hf_comb_z": 18.0
        }
    });
    let marked_render = render_spectrogram_rgb(&grid, Some(&overlaid_res));
    assert_eq!(clean_render.width, marked_render.width);
    assert_eq!(clean_render.height, marked_render.height);
    assert_ne!(
        clean_render.rgb, marked_render.rgb,
        "forensic overlay markers must visibly draw onto the spectrogram canvas"
    );
    let marked_png = encode_png_rgb(marked_render.width, marked_render.height, &marked_render.rgb).unwrap();
    let (mw, mh, _) = validate_and_decode_png_rgb(&marked_png);
    assert_eq!((mw, mh), (marked_render.width, marked_render.height));

    // 3. save_spectrogram_png writes valid PNG atomically to `<album>/_spectrograms/`
    let sig = gen_clean_stereo_program(44100, 1.5, 3001);
    let flac_path = dir.write_file(
        "01 - SaveTest.flac",
        &encode_flac_f64(&sig, &FlacEncodeOptions::new(44100, 2, 16)),
    );
    let saved = save_spectrogram_png(&flac_path, Some(&overlaid_res), None)
        .expect("save_spectrogram_png");
    assert!(saved.exists());
    let saved_bytes = fs::read(&saved).unwrap();
    let (sw, sh, _) = validate_and_decode_png_rgb(&saved_bytes);
    assert!(sw > 700 && sh > 300);
}

#[test]
fn pdf_14_strict_spec_xref_flate_streams_escaping_unicode_and_pagination() {
    let dir = TempTestDir::new("pdf_strict");
    let album_dir = dir.path().join("Album (日本語) [한국어] Кириллица 🎵");
    fs::create_dir_all(&album_dir).unwrap();

    // Track 0 has 30 issues with parentheses, backslashes, WinAnsi symbols, CJK, Cyrillic, and emoji
    let issues: Vec<String> = (1..=30)
        .map(|i| {
            format!(
                "Finding ({i}) \\ path\\to\\file: σ ≥ 12.0 ≤ 18.5 — €50 日本語 한국어 Кириллица 🔥"
            )
        })
        .collect();

    let mut tracks = Vec::with_capacity(55);
    tracks.push(json!({
        "indice_original": 0,
        "archivo": "01 - Track (Mix \\ Rev) 日本語 한국어 🎵.flac",
        "veredicto": "PROBABLE UPSCALE",
        "score": 0.0,
        "meta": {"sample_rate": 96000, "bits_per_sample": 24, "canales": 2, "duracion": 215.4},
        "md5": {"estado": "match"},
        "dr": 8.4,
        "esp": {"techo_hz": 22050.0, "clase_corte": "far_cutoff", "frecuencia_corte": 22000.0},
        "problemas": issues,
        "notes": ["Note with (nested (parens)) and \\\\ trailing slash \\"]
    }));
    for i in 1..55 {
        tracks.push(json!({
            "indice_original": i,
            "archivo": format!("{:02} - Track (Part {}) [€100].flac", i + 1, i),
            "veredicto": if i % 7 == 0 { "SUSPICIOUS" } else { "GENUINE LOSSLESS" },
            "score": if i % 7 == 0 { 0.55 } else { 0.96 },
            "meta": {"sample_rate": 44100, "bits_per_sample": 16, "canales": 2, "duracion": 190.0},
            "md5": {"estado": "match"},
            "dr": 11.2,
            "esp": {"techo_hz": 22050.0, "clase_corte": "no_cutoff"},
            "problemas": [],
            "notes": []
        }));
    }

    let grid = SpectrogramGrid {
        width: 100,
        height: 50,
        sample_rate: 96000,
        nyquist_hz: 48000.0,
        duration_s: 215.4,
        min_db: -130.0,
        max_db: 0.0,
        grid_bytes: vec![120u8; 100 * 50],
    };

    let outcome = generate_pdf_report(&album_dir, &tracks, Some(dir.path()), |r| {
        if r["indice_original"].as_u64() == Some(0) {
            Some(grid.clone())
        } else {
            None
        }
    });
    assert!(outcome.ok, "PDF generation failed: {:?}", outcome.error);
    // Cover (1) + Track 0 (>=2 pages for 30 issues + spectrogram) + 54 tracks + >=2 summary pages
    assert!(outcome.paginas >= 59, "got {} pages", outcome.paginas);

    let pdf_path = PathBuf::from(outcome.ruta.unwrap());
    let bytes = fs::read(&pdf_path).unwrap();

    // 1. Strict PDF 1.4 binary header
    assert!(bytes.starts_with(b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n"));

    // 2. Exact xref offset, startxref, and strict 20-byte xref entries pointing to valid objects
    let xref_pos = bytes
        .windows(6)
        .rposition(|w| w == b"\nxref\n")
        .map(|p| p + 1)
        .expect("xref section");
    let expected_tail = format!("startxref\n{xref_pos}\n%%EOF\n");
    assert!(
        bytes.ends_with(expected_tail.as_bytes()),
        "startxref must match exact byte offset of xref"
    );

    let after_xref = &bytes[xref_pos + 5..];
    let nl = after_xref.iter().position(|&b| b == b'\n').unwrap();
    let hdr_line = std::str::from_utf8(&after_xref[..nl]).unwrap();
    let obj_count: usize = hdr_line.split_whitespace().nth(1).unwrap().parse().unwrap();
    assert!(obj_count > 60);

    let entries = &after_xref[nl + 1..];
    let mut flate_streams_verified = 0usize;
    let mut page_streams_verified = 0usize;

    for obj_id in 0..obj_count {
        let entry = &entries[obj_id * 20..(obj_id + 1) * 20];
        assert_eq!(entry.len(), 20);
        if obj_id == 0 {
            assert_eq!(entry, b"0000000000 65535 f\r\n");
            continue;
        }
        assert!(entry.ends_with(b" 00000 n\r\n"), "bad xref entry #{obj_id}");
        let off: usize = std::str::from_utf8(&entry[..10]).unwrap().parse().unwrap();
        let prefix = format!("{obj_id} 0 obj\n");
        assert!(
            bytes[off..].starts_with(prefix.as_bytes()),
            "xref offset {off} does not start with `{}`",
            prefix.trim()
        );

        // Locate endobj and verify any /FlateDecode stream decompresses cleanly
        let end_rel = bytes[off..]
            .windows(7)
            .position(|w| w == b"\nendobj")
            .expect("object endobj");
        let obj_slice = &bytes[off..off + end_rel];
        if obj_slice.windows(12).any(|w| w == b"/FlateDecode") {
            let st_rel = obj_slice
                .windows(7)
                .position(|w| w == b"stream\n")
                .expect("stream start");
            let en_rel = obj_slice
                .windows(10)
                .rposition(|w| w == b"\nendstream")
                .expect("stream end");
            let compressed = &obj_slice[st_rel + 7..en_rel];
            let mut decompressed = Vec::new();
            ZlibDecoder::new(compressed)
                .read_to_end(&mut decompressed)
                .unwrap_or_else(|e| panic!("FlateDecode failed on obj #{obj_id}: {e}"));
            flate_streams_verified += 1;

            // For page content streams (not /Image XObjects), check balanced PDF string escaping
            if !obj_slice.windows(15).any(|w| w == b"/Subtype /Image") {
                page_streams_verified += 1;
                // Walk PDF literal strings `(...)` respecting `\` escapes to prove zero syntax corruption
                let mut in_str = false;
                let mut depth = 0i32;
                let mut escaped = false;
                for &b in &decompressed {
                    if !in_str {
                        if b == b'(' {
                            in_str = true;
                            depth = 1;
                        }
                    } else if escaped {
                        escaped = false;
                    } else if b == b'\\' {
                        escaped = true;
                    } else if b == b'(' {
                        depth += 1;
                    } else if b == b')' {
                        depth -= 1;
                        if depth == 0 {
                            in_str = false;
                        }
                    }
                }
                assert!(
                    !in_str && depth == 0 && !escaped,
                    "unbalanced PDF literal string in content stream of obj #{obj_id}"
                );
            }
        }
    }

    assert!(flate_streams_verified >= 60);
    assert!(page_streams_verified >= 59);
    assert!(pdf_contains_text(&bytes, "ORIGIN ANALYSIS - VERDICT"));
    assert!(pdf_contains_text(&bytes, "STREAM INTEGRITY (MD5)"));
    assert!(pdf_contains_text(&bytes, "ORIGIN EVIDENCE"));
    assert!(pdf_contains_text(&bytes, "lossless provenance"));
    assert!(pdf_contains_text(&bytes, "Verified (MD5 match)"));
    assert!(pdf_contains_text(&bytes, "Lossy or upscale evidence detected"));
    assert!(pdf_contains_text(
        &bytes,
        "Stream Integrity (MD5) verified uncorrupted container storage"
    ));

    // 3. report_path sanitization strips forbidden Windows filename characters
    let weird = dir.path().join("A<B>:C|D");
    let rp = report_path(&weird, Some(dir.path()));
    let fname = rp.file_name().unwrap().to_string_lossy();
    assert!(!fname.contains('<') && !fname.contains('>') && !fname.contains(':') && !fname.contains('|'));

    // 4. Cancelled generation does not write a file
    let cancel = AtomicBool::new(true);
    let aborted = generate_pdf_report_cancellable(
        &album_dir,
        &tracks[..1],
        Some(dir.path()),
        Some(&cancel),
        |_| None,
    );
    assert!(!aborted.ok);
    assert!(aborted.ruta.is_none());
}

fn extract_pdf_tj_strings(pdf_bytes: &[u8]) -> Vec<String> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    while let Some(st_rel) = pdf_bytes[pos..].windows(7).position(|w| w == b"stream\n") {
        let stream_start = pos + st_rel + 7;
        let Some(en_rel) = pdf_bytes[stream_start..]
            .windows(10)
            .position(|w| w == b"\nendstream")
        else {
            break;
        };
        let stream_end = stream_start + en_rel;
        let mut decompressed = Vec::new();
        if ZlibDecoder::new(&pdf_bytes[stream_start..stream_end])
            .read_to_end(&mut decompressed)
            .is_ok()
        {
            if let Ok(text) = String::from_utf8(decompressed) {
                let bytes = text.as_bytes();
                let mut i = 0usize;
                while i < bytes.len() {
                    if bytes[i] == b'(' {
                        i += 1;
                        let mut depth = 1usize;
                        let mut escaped = false;
                        let mut lit = String::new();
                        while i < bytes.len() && depth > 0 {
                            let b = bytes[i];
                            i += 1;
                            if escaped {
                                lit.push(b as char);
                                escaped = false;
                                continue;
                            }
                            match b {
                                b'\\' => escaped = true,
                                b'(' => {
                                    depth += 1;
                                    lit.push('(');
                                }
                                b')' => {
                                    depth -= 1;
                                    if depth > 0 {
                                        lit.push(')');
                                    }
                                }
                                _ => lit.push(b as char),
                            }
                        }
                        // Confirm this literal string belongs to a `Tj` operator.
                        let rest = bytes.get(i..).unwrap_or(&[]);
                        let trimmed = rest
                            .iter()
                            .position(|b| !b.is_ascii_whitespace())
                            .and_then(|pos| rest.get(pos..))
                            .unwrap_or(&[]);
                        if trimmed.starts_with(b"Tj") {
                            out.push(lit);
                        }
                    } else {
                        i += 1;
                    }
                }
            }
        }
        pos = stream_end + 10;
    }
    out
}

/// Checks whether a PDF's rendered `Tj` text contains `needle`, resilient to
/// PDF line-wrapping across both whitespace and long space-less path segments.
fn pdf_contains_text(pdf_bytes: &[u8], needle: &str) -> bool {
    let chunks = extract_pdf_tj_strings(pdf_bytes);
    let spaced = chunks.join(" ");
    if spaced.contains(needle) {
        return true;
    }
    let compact_haystack: String = chunks
        .iter()
        .flat_map(|s| s.chars())
        .filter(|c| !c.is_whitespace())
        .collect();
    let compact_needle: String = needle.chars().filter(|c| !c.is_whitespace()).collect();
    compact_haystack.contains(&compact_needle)
}

#[test]
fn pdf_and_export_path_privacy_toggles_omit_drive_paths_and_folder_names() {
    let dir = TempTestDir::new("pdf_privacy");
    let album_dir = dir
        .path()
        .join("SecretUser")
        .join("PrivateMusicArchiveLongSegment")
        .join("Visible Album Folder");
    fs::create_dir_all(&album_dir).unwrap();

    let tracks = vec![json!({
        "indice_original": 0,
        "archivo": "01 - Track One.flac",
        "veredicto": "GENUINE LOSSLESS",
        "score": 0.96,
        "meta": {
            "sample_rate": 44100,
            "bits_per_sample": 16,
            "canales": 2,
            "duracion": 180.0,
            "album_tag": "Tagged Album Title"
        },
        "md5": {"estado": "match"},
        "dr": 11.0,
        "esp": {"techo_hz": 22050.0, "clase_corte": "no_cutoff"},
        "problemas": [],
        "notes": []
    })];

    // 1. Default privacy (`include_drive_path: false, include_folder_names: true`):
    //    omits local drive root & parent user folders, keeps album folder name.
    let out_default = dir.path().join("out_default");
    let res_default = generate_pdf_report(&album_dir, &tracks, Some(&out_default), |_| None);
    assert!(res_default.ok, "{:?}", res_default.error);
    let bytes_default = fs::read(res_default.ruta.unwrap()).unwrap();
    assert!(
        pdf_contains_text(&bytes_default, "Visible Album Folder"),
        "default PDF should keep album folder name"
    );
    assert!(
        !pdf_contains_text(&bytes_default, "SecretUser"),
        "default PDF must omit parent user/drive path"
    );
    assert!(
        !pdf_contains_text(&bytes_default, "PrivateMusicArchiveLongSegment"),
        "default PDF must omit ancestor folders"
    );

    // 2. Folder names OFF (`include_folder_names: false`):
    //    hides the folder name too and falls back to the album tag instead of disk folder name.
    let out_nofolder = dir.path().join("out_nofolder");
    let res_nofolder = generate_pdf_report_with_options(
        &album_dir,
        &tracks,
        Some(&out_nofolder),
        PathPrivacyOptions {
            include_drive_path: false,
            include_folder_names: false,
        },
        |_| None,
    );
    assert!(res_nofolder.ok, "{:?}", res_nofolder.error);
    let bytes_nofolder = fs::read(res_nofolder.ruta.unwrap()).unwrap();
    assert!(
        !pdf_contains_text(&bytes_nofolder, "Visible Album Folder"),
        "folder name must be hidden when toggled off"
    );
    assert!(
        !pdf_contains_text(&bytes_nofolder, "SecretUser"),
        "drive/user path must remain hidden"
    );
    assert!(
        pdf_contains_text(&bytes_nofolder, "Tagged Album Title"),
        "album tag should be used when folder names are off"
    );

    // 3. Drive path ON (`include_drive_path: true, include_folder_names: true`):
    //    preserves full local path for users who explicitly opt in (even across PDF line wraps).
    let out_full = dir.path().join("out_full");
    let res_full = generate_pdf_report_with_options(
        &album_dir,
        &tracks,
        Some(&out_full),
        PathPrivacyOptions {
            include_drive_path: true,
            include_folder_names: true,
        },
        |_| None,
    );
    assert!(res_full.ok, "{:?}", res_full.error);
    let bytes_full = fs::read(res_full.ruta.unwrap()).unwrap();
    assert!(
        pdf_contains_text(&bytes_full, "SecretUser")
            && pdf_contains_text(&bytes_full, "PrivateMusicArchiveLongSegment")
            && pdf_contains_text(&bytes_full, "Visible Album Folder"),
        "full-path PDF should preserve parent segments and folder name across line wraps"
    );

    // 4. Shared export path sanitizer handles Windows, UNC, POSIX, and Unicode safely.
    let priv_default = PathPrivacyOptions::default();
    let priv_nofolder = PathPrivacyOptions {
        include_drive_path: false,
        include_folder_names: false,
    };
    let priv_full = PathPrivacyOptions {
        include_drive_path: true,
        include_folder_names: true,
    };
    assert_eq!(
        format_export_path(r"C:\Users\Alice\Music\Album\01 - Song.flac", priv_default),
        "Album/01 - Song.flac"
    );
    assert_eq!(
        format_export_path(r"C:\Users\Alice\Music\Album\01 - Song.flac", priv_nofolder),
        "01 - Song.flac"
    );
    assert_eq!(
        format_export_path(r"C:\Users\Alice\Music\Album\01 - Song.flac", priv_full),
        r"C:\Users\Alice\Music\Album\01 - Song.flac"
    );
    assert_eq!(
        format_export_path(r"\\nas\share\Música\Álbum 日本語\02 - Canción.flac", priv_default),
        "Álbum 日本語/02 - Canción.flac"
    );
    assert_eq!(
        format_export_path("/Users/alice/Music/Album/03.flac", priv_nofolder),
        "03.flac"
    );
}

#[test]
fn pdf_and_png_forensic_coherence_for_indeterminate_error_and_exempted_flags() {
    let dir = TempTestDir::new("pdf_png_coherence");
    let single_flac = dir.path().join("01 - SingleTrack.flac");
    fs::write(&single_flac, b"fLaC").unwrap();

    let tracks = vec![
        json!({
            "indice_original": 0,
            "archivo": "01 - Silence.flac",
            "veredicto": "indeterminate",
            "score": 0.0,
            "meta": {"sample_rate": 96000, "bits_per_sample": 24, "canales": 2, "duracion": 3.0},
            "md5": {"estado": "match"},
            "bdi": {"aplica": true, "lsbs": "indeterminate"},
            "esp": {"error": "Digital silence"},
            "problemas": [],
            "notes": []
        }),
        json!({
            "indice_original": 1,
            "archivo": "02 - Corrupt.flac",
            "error": "Truncated FLAC frame",
            "meta": {"sample_rate": 44100, "bits_per_sample": 16, "canales": 2, "duracion": 10.0}
        }),
    ];

    let out_dir = dir.path().join("out");
    let res = generate_pdf_report(&single_flac, &tracks, Some(&out_dir), |_| None);
    assert!(res.ok, "{:?}", res.error);
    let bytes = fs::read(res.ruta.unwrap()).unwrap();

    // B-03: Single file report uses "Track analyzed:" instead of "Album analyzed:"
    assert!(pdf_contains_text(&bytes, "Track analyzed:"));
    // A-05 & A-09: Honest AccurateRip + blocking defect methodology text
    assert!(pdf_contains_text(&bytes, "Offline AccurateRip CRCs are reported separately"));
    assert!(pdf_contains_text(&bytes, "confirmed blocking defect"));
    // A-04: Indeterminate track must not show "score 0 %" or "No issues detected."
    assert!(!pdf_contains_text(&bytes, "score 0 %"));
    assert!(pdf_contains_text(&bytes, "Indeterminate: insufficient analyzable audio"));
    // A-08: Missing bdi/esp show "not evaluated" and indeterminate LSB shows no "?/24"
    assert!(pdf_contains_text(&bytes, "not evaluated"));
    assert!(pdf_contains_text(&bytes, "indeterminate (insufficient signal)"));
    assert!(!pdf_contains_text(&bytes, "?/24"));
    // R3: Two-axis clarity labels and provenance caveat
    assert!(pdf_contains_text(&bytes, "ORIGIN ANALYSIS - VERDICT"));
    assert!(pdf_contains_text(&bytes, "STREAM INTEGRITY (MD5)"));
    assert!(pdf_contains_text(&bytes, "ORIGIN EVIDENCE"));
    assert!(pdf_contains_text(&bytes, "lossless provenance"));
    assert!(pdf_contains_text(&bytes, "Verified (MD5 match)"));
    assert!(pdf_contains_text(&bytes, "Inconclusive"));

    // A-02: Clean track with exempted sub-ceiling acoustic folding and a separate clean track
    // with an uncorroborated 20 kHz shelf must NOT draw false red/orange markers onto PNGs.
    let grid = SpectrogramGrid {
        width: 180,
        height: 90,
        sample_rate: 44100,
        nyquist_hz: 22050.0,
        duration_s: 120.0,
        min_db: -130.0,
        max_db: 0.0,
        grid_bytes: (0..(180 * 90)).map(|i| ((i * 11) % 256) as u8).collect(),
    };
    let clean_render = render_spectrogram_rgb(&grid, None);
    let exempted_folding_res = json!({
        "veredicto": "PROBABLY LOSSLESS",
        "esp": {
            "techo_hz": 12100.0,
            "clase_corte": "no_cutoff",
            "decaimiento_acustico_suave": true,
            "rolloff_banda_limitada_genuina": true,
            "spectral_folding_detected": true,
            "spectral_folding_pivot_hz": 12000.0,
            "finding_codes": []
        }
    });
    assert_eq!(
        clean_render.rgb,
        render_spectrogram_rgb(&grid, Some(&exempted_folding_res)).rgb,
        "exempted sub-ceiling acoustic folding must not paint false alarm markers"
    );

    let uncorroborated_20k_res = json!({
        "veredicto": "GENUINE LOSSLESS",
        "esp": {
            "techo_hz": 20000.0,
            "clase_corte": "no_cutoff",
            "sospecha_corte_opus_20k": true,
            "caida_opus_20k_db": 28.0,
            "finding_codes": []
        }
    });
    assert_eq!(
        clean_render.rgb,
        render_spectrogram_rgb(&grid, Some(&uncorroborated_20k_res)).rgb,
        "uncorroborated 20 kHz shelf on GENUINE LOSSLESS must not paint false red markers"
    );
}

fn extract_decompressed_page_streams(pdf_bytes: &[u8]) -> Vec<Vec<u8>> {
    let mut streams = Vec::new();
    let mut pos = 0usize;
    while let Some(st_rel) = pdf_bytes[pos..].windows(7).position(|w| w == b"stream\n") {
        let stream_start = pos + st_rel + 7;
        let Some(en_rel) = pdf_bytes[stream_start..]
            .windows(10)
            .position(|w| w == b"\nendstream")
        else {
            break;
        };
        let stream_end = stream_start + en_rel;
        let header_slice = &pdf_bytes[pos..stream_start];
        if !header_slice.windows(15).any(|w| w == b"/Subtype /Image") {
            let mut decompressed = Vec::new();
            if ZlibDecoder::new(&pdf_bytes[stream_start..stream_end])
                .read_to_end(&mut decompressed)
                .is_ok()
            {
                streams.push(decompressed);
            }
        }
        pos = stream_end + 10;
    }
    streams
}

#[test]
fn pdf_report_polish_audit_conclusion_headers_and_zero_em_dash() {
    let dir = TempTestDir::new("pdf_polish");
    let album_dir = dir.path().join("Clean Lossless Album");
    fs::create_dir_all(&album_dir).unwrap();

    let single_track = vec![json!({
        "indice_original": 0,
        "archivo": "01 - Clean Opening.flac",
        "veredicto": "GENUINE LOSSLESS",
        "score": 0.99,
        "meta": {"sample_rate": 44100, "bits_per_sample": 16, "canales": 2, "duracion": 210.0},
        "md5": {"estado": "match", "calculado": "f8faaac81234567890abcdef12345678"},
        "dr": 12.0,
        "esp": {"techo_hz": 22050.0, "clase_corte": "no_cutoff"},
        "problemas": [],
        "notes": ["Clean acoustic decay verified."]
    })];

    let out_single = dir.path().join("single");
    let res_single = generate_pdf_report(&album_dir, &single_track, Some(&out_single), |_| None);
    assert!(res_single.ok, "single PDF failed: {:?}", res_single.error);
    let single_bytes = fs::read(res_single.ruta.unwrap()).unwrap();

    assert!(
        pdf_contains_text(
            &single_bytes,
            "The submitted track passes bit-exact stream integrity and spectral origin checks with zero lossy codec artifacts detected."
        ),
        "missing updated single-track AUDIT CONCLUSION wording"
    );
    assert!(
        pdf_contains_text(&single_bytes, "TRACK 01 - FORENSIC TELEMETRY"),
        "missing hyphenated per-track running header"
    );
    let single_streams = extract_decompressed_page_streams(&single_bytes);
    assert!(!single_streams.is_empty());
    for (idx, stream) in single_streams.iter().enumerate() {
        assert!(
            !stream.windows(4).any(|w| w == b"\\227"),
            "single-track PDF stream #{idx} unexpectedly contains WinAnsi em dash \\227"
        );
    }

    let multi_tracks = vec![
        single_track[0].clone(),
        json!({
            "indice_original": 1,
            "archivo": "02 - Clean Finale.flac",
            "veredicto": "GENUINE LOSSLESS",
            "score": 0.98,
            "meta": {"sample_rate": 44100, "bits_per_sample": 16, "canales": 2, "duracion": 195.0},
            "md5": {"estado": "match"},
            "esp": {"techo_hz": 22050.0, "clase_corte": "no_cutoff"},
            "problemas": [],
            "notes": []
        }),
    ];

    let out_multi = dir.path().join("multi");
    let res_multi = generate_pdf_report(&album_dir, &multi_tracks, Some(&out_multi), |_| None);
    assert!(res_multi.ok, "multi PDF failed: {:?}", res_multi.error);
    let multi_bytes = fs::read(res_multi.ruta.unwrap()).unwrap();

    assert!(
        pdf_contains_text(
            &multi_bytes,
            "All 2 submitted tracks pass bit-exact stream integrity and spectral origin checks with zero lossy codec artifacts detected."
        ),
        "missing updated multi-track AUDIT CONCLUSION wording"
    );
    assert!(pdf_contains_text(&multi_bytes, "TRACK 01 - FORENSIC TELEMETRY"));
    assert!(pdf_contains_text(&multi_bytes, "TRACK 02 - FORENSIC TELEMETRY"));
    let multi_streams = extract_decompressed_page_streams(&multi_bytes);
    assert!(!multi_streams.is_empty());
    for (idx, stream) in multi_streams.iter().enumerate() {
        assert!(
            !stream.windows(4).any(|w| w == b"\\227"),
            "multi-track PDF stream #{idx} unexpectedly contains WinAnsi em dash \\227"
        );
    }
}

#[test]
fn pdf_report_uses_accurate_container_labels_for_non_flac_and_preserves_flac_labels() {
    let dir = TempTestDir::new("pdf_multifmt_labels");
    let make_res = |file: &str, fmt: Option<&str>, md5_state: &str| -> serde_json::Value {
        let mut meta = json!({
            "sample_rate": 44100,
            "bits_per_sample": 16,
            "canales": 2,
            "duracion": 12.0,
            "tamano_bytes": 100_000
        });
        if let Some(f) = fmt {
            meta["format"] = json!(f);
        }
        json!({
            "archivo": file,
            "ruta": dir.path().join(file).to_string_lossy().to_string(),
            "veredicto": "GENUINE LOSSLESS",
            "score": 0.98,
            "meta": meta,
            "md5": { "estado": md5_state },
            "dr": { "dr": 10.0, "rms_db": -14.0, "peak_db": -1.0 },
            "bdi": { "aplica": false },
            "esp": { "techo_hz": 22050.0, "techo_rel_nyquist": 1.0, "clase_corte": "no_cutoff" },
            "problemas": [],
            "notes": [],
            "evidencias_forenses": []
        })
    };

    let flac_out = dir.path().join("flac_only");
    let wav_out = dir.path().join("wav_only");
    let wv_out = dir.path().join("wv_only");
    fs::create_dir_all(&flac_out).unwrap();
    fs::create_dir_all(&wav_out).unwrap();
    fs::create_dir_all(&wv_out).unwrap();

    let r_flac = generate_pdf_report(
        dir.path(),
        &[make_res("01.flac", None, "match")],
        Some(&flac_out),
        |_| None,
    );
    assert!(r_flac.ok, "{r_flac:?}");
    let flac_bytes = fs::read(r_flac.ruta.unwrap()).unwrap();
    assert!(pdf_contains_text(&flac_bytes, "1 FLAC Track"));
    assert!(pdf_contains_text(&flac_bytes, "FLAC Authenticity Verification"));
    assert!(pdf_contains_text(&flac_bytes, "STREAMINFO MD5"));

    let r_wav = generate_pdf_report(
        dir.path(),
        &[make_res("01.wav", Some("WAV"), "not_supported")],
        Some(&wav_out),
        |_| None,
    );
    assert!(r_wav.ok, "{r_wav:?}");
    let wav_bytes = fs::read(r_wav.ruta.unwrap()).unwrap();
    assert!(pdf_contains_text(&wav_bytes, "1 Audio Track"));
    assert!(pdf_contains_text(&wav_bytes, "Lossless Audio Authenticity Verification"));
    assert!(pdf_contains_text(&wav_bytes, "CONTAINER INTEGRITY (MD5)"));

    let r_wv = generate_pdf_report(
        dir.path(),
        &[make_res("01.wv", Some("WavPack"), "match")],
        Some(&wv_out),
        |_| None,
    );
    assert!(r_wv.ok, "{r_wv:?}");
    let wv_bytes = fs::read(r_wv.ruta.unwrap()).unwrap();
    assert!(pdf_contains_text(&wv_bytes, "1 Audio Track"));
    assert!(pdf_contains_text(&wv_bytes, "WAVPACK MD5"));
}
