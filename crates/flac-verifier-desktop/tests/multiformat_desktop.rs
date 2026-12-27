// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 FLAC VERIFIER Contributors
//! Desktop integration tests for Stage 1 multi-format support (WAV + AIFF):
//! - `discover_albums` across `.flac`, `.wav`, `.aif`, `.aiff` (and AppleDouble skip)
//! - `LibraryDb` indexing of WAV (`LIST/INFO`) and AIFF (`ID3 `) tags + `not_supported` MD5
//! - `covers::extract_album_cover` from embedded ID3v2 `APIC` in WAV and AIFF
//! - `spectrogram_bridge::get_interactive_spectrogram` on WAV/AIFF with bit-exact FLAC parity.

#[path = "../../flac-verifier-core/tests/common/mod.rs"]
mod common;

use std::fs;

use flac_verifier_core::analyze_file_full;
use flac_verifier_core::report_png::encode_png_rgb;
use flac_verifier_core::spectral::SpectralMode;
use flac_verifier_desktop::covers::{cover_file_path, cover_hash_for_bytes, extract_album_cover};
use flac_verifier_desktop::library_db::{LibraryDb, TrackQuery};
use flac_verifier_desktop::paths::discover_albums;
use flac_verifier_desktop::spectrogram_bridge::get_interactive_spectrogram;

use common::{encode_flac_i32, gen_clean_stereo_program, FlacEncodeOptions, TempTestDir};

fn make_colored_png(r: u8, g: u8, b: u8) -> Vec<u8> {
    let mut rgb = Vec::with_capacity(16 * 16 * 3);
    for _ in 0..(16 * 16) {
        rgb.extend_from_slice(&[r, g, b]);
    }
    encode_png_rgb(16, 16, &rgb).expect("encode 16x16 png")
}

fn push_riff_chunk(buf: &mut Vec<u8>, id: &[u8; 4], payload: &[u8]) {
    buf.extend_from_slice(id);
    buf.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    buf.extend_from_slice(payload);
    if payload.len() % 2 == 1 {
        buf.push(0);
    }
}

fn push_iff_chunk(buf: &mut Vec<u8>, id: &[u8; 4], payload: &[u8]) {
    buf.extend_from_slice(id);
    buf.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    buf.extend_from_slice(payload);
    if payload.len() % 2 == 1 {
        buf.push(0);
    }
}

fn encode_ieee754_extended_80(sr: u32) -> [u8; 10] {
    let val = sr as u64;
    let msb = 63 - val.leading_zeros();
    let exp: u16 = 16_383 + (msb as u16);
    let mant: u64 = val << (63 - msb);
    let mut out = [0u8; 10];
    out[0..2].copy_from_slice(&exp.to_be_bytes());
    out[2..10].copy_from_slice(&mant.to_be_bytes());
    out
}

fn encode_syncsafe_u32(v: u32) -> [u8; 4] {
    [
        ((v >> 21) & 0x7F) as u8,
        ((v >> 14) & 0x7F) as u8,
        ((v >> 7) & 0x7F) as u8,
        (v & 0x7F) as u8,
    ]
}

fn build_id3v23(title: &str, artist: &str, album: &str, year: &str, track: &str, png: Option<&[u8]>) -> Vec<u8> {
    let mut frames = Vec::new();
    let push_t = |dst: &mut Vec<u8>, id: &[u8; 4], s: &str| {
        if s.is_empty() {
            return;
        }
        let mut p = Vec::with_capacity(1 + s.len());
        p.push(0u8);
        p.extend_from_slice(s.as_bytes());
        dst.extend_from_slice(id);
        dst.extend_from_slice(&(p.len() as u32).to_be_bytes());
        dst.extend_from_slice(&[0, 0]);
        dst.extend_from_slice(&p);
    };
    push_t(&mut frames, b"TIT2", title);
    push_t(&mut frames, b"TPE1", artist);
    push_t(&mut frames, b"TALB", album);
    push_t(&mut frames, b"TYER", year);
    push_t(&mut frames, b"TRCK", track);
    if let Some(img) = png {
        let mut p = Vec::new();
        p.push(0u8);
        p.extend_from_slice(b"image/png");
        p.push(0u8);
        p.push(3u8); // Front Cover
        p.push(0u8); // empty description
        p.extend_from_slice(img);
        frames.extend_from_slice(b"APIC");
        frames.extend_from_slice(&(p.len() as u32).to_be_bytes());
        frames.extend_from_slice(&[0, 0]);
        frames.extend_from_slice(&p);
    }
    let mut id3 = Vec::with_capacity(10 + frames.len());
    id3.extend_from_slice(b"ID3");
    id3.extend_from_slice(&[3, 0, 0]);
    id3.extend_from_slice(&encode_syncsafe_u32(frames.len() as u32));
    id3.extend_from_slice(&frames);
    id3
}

fn f64_interleaved_to_i16(sig: &[f64]) -> Vec<i16> {
    sig.iter()
        .map(|&v| (v.clamp(-1.0, 1.0) * 32767.0).round().clamp(-32768.0, 32767.0) as i16)
        .collect()
}

fn encode_wav_16(sr: u32, samples: &[i16], extra: &[(&[u8; 4], Vec<u8>)]) -> Vec<u8> {
    let mut fmt = Vec::new();
    fmt.extend_from_slice(&1u16.to_le_bytes());
    fmt.extend_from_slice(&2u16.to_le_bytes());
    fmt.extend_from_slice(&sr.to_le_bytes());
    fmt.extend_from_slice(&(sr * 4).to_le_bytes());
    fmt.extend_from_slice(&4u16.to_le_bytes());
    fmt.extend_from_slice(&16u16.to_le_bytes());

    let mut data = Vec::with_capacity(samples.len() * 2);
    for &s in samples {
        data.extend_from_slice(&s.to_le_bytes());
    }

    let mut body = Vec::new();
    body.extend_from_slice(b"WAVE");
    push_riff_chunk(&mut body, b"fmt ", &fmt);
    push_riff_chunk(&mut body, b"data", &data);
    for (id, payload) in extra {
        push_riff_chunk(&mut body, id, payload);
    }
    let mut out = Vec::with_capacity(8 + body.len());
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(&body);
    out
}

fn encode_aiff_16(sr: u32, samples: &[i16], extra: &[(&[u8; 4], Vec<u8>)]) -> Vec<u8> {
    let n_frames = (samples.len() / 2) as u32;
    let mut comm = Vec::new();
    comm.extend_from_slice(&2u16.to_be_bytes());
    comm.extend_from_slice(&n_frames.to_be_bytes());
    comm.extend_from_slice(&16u16.to_be_bytes());
    comm.extend_from_slice(&encode_ieee754_extended_80(sr));

    let mut ssnd = Vec::with_capacity(8 + samples.len() * 2);
    ssnd.extend_from_slice(&0u32.to_be_bytes());
    ssnd.extend_from_slice(&0u32.to_be_bytes());
    for &s in samples {
        ssnd.extend_from_slice(&s.to_be_bytes());
    }

    let mut body = Vec::new();
    body.extend_from_slice(b"AIFF");
    for (id, payload) in extra {
        push_iff_chunk(&mut body, id, payload);
    }
    push_iff_chunk(&mut body, b"COMM", &comm);
    push_iff_chunk(&mut body, b"SSND", &ssnd);
    let mut out = Vec::with_capacity(8 + body.len());
    out.extend_from_slice(b"FORM");
    out.extend_from_slice(&(body.len() as u32).to_be_bytes());
    out.extend_from_slice(&body);
    out
}

#[test]
fn desktop_discovers_indexes_extracts_covers_and_renders_spectrograms_for_mixed_wav_aiff_albums() {
    let dir = TempTestDir::new("desktop_multiformat");
    let sig = gen_clean_stereo_program(44100, 1.0, 7701);
    let pcm16 = f64_interleaved_to_i16(&sig);
    let pcm_i32: Vec<i32> = pcm16.iter().map(|&s| s as i32).collect();

    let png_wav = make_colored_png(210, 80, 40);
    let png_aiff = make_colored_png(40, 140, 220);

    // 1. Mixed Album containing .flac + .wav + .aiff + ignored AppleDouble ._ghost.wav
    let flac_bytes = encode_flac_i32(&pcm_i32, &FlacEncodeOptions::new(44100, 2, 16));
    let mut list_info = b"INFO".to_vec();
    push_riff_chunk(&mut list_info, b"INAM", b"Studio WAV Track\0");
    push_riff_chunk(&mut list_info, b"IART", b"Studio Artist\0");
    push_riff_chunk(&mut list_info, b"IPRD", b"Mixed Lossless Album\0");
    push_riff_chunk(&mut list_info, b"ICRD", b"2025\0");
    push_riff_chunk(&mut list_info, b"ITRK", b"02\0");
    let wav_id3 = build_id3v23("", "", "", "", "", Some(&png_wav));
    let wav_bytes = encode_wav_16(44100, &pcm16, &[(b"LIST", list_info), (b"id3 ", wav_id3)]);

    let aiff_id3 = build_id3v23(
        "Studio AIFF Track",
        "Studio Artist",
        "Mixed Lossless Album",
        "2025",
        "03",
        Some(&png_aiff),
    );
    let aiff_bytes = encode_aiff_16(44100, &pcm16, &[(b"ID3 ", aiff_id3)]);

    let mixed_dir = dir.path().join("MixedLossless");
    let wav_only_dir = dir.path().join("WavCoverOnly");
    let aiff_only_dir = dir.path().join("AiffCoverOnly");
    fs::create_dir_all(&mixed_dir).unwrap();
    fs::create_dir_all(&wav_only_dir).unwrap();
    fs::create_dir_all(&aiff_only_dir).unwrap();

    let p_flac = dir.write_file("MixedLossless/01.flac", &flac_bytes);
    let p_wav = dir.write_file("MixedLossless/02.wav", &wav_bytes);
    let p_aiff = dir.write_file("MixedLossless/03.aiff", &aiff_bytes);
    dir.write_file("MixedLossless/._02.wav", &[0x00, 0x05, 0x16, 0x07, 0, 0, 0, 0]);

    let p_wav_cov = dir.write_file("WavCoverOnly/01.wav", &wav_bytes);
    let p_aiff_cov = dir.write_file("AiffCoverOnly/01.aif", &aiff_bytes);

    // Discover albums across .flac, .wav, .aif, .aiff
    let albums = discover_albums(&dir.path().to_string_lossy());
    assert_eq!(albums.len(), 3, "expected 3 albums, got {albums:?}");
    let mixed_alb = albums
        .iter()
        .find(|a| a.folder_path.ends_with("MixedLossless"))
        .expect("MixedLossless album discovered");
    assert_eq!(
        mixed_alb.flac_files.len(),
        3,
        "expected 3 audio tracks (.flac, .wav, .aiff) ignoring ._02.wav: {:?}",
        mixed_alb.flac_files
    );

    // Analyze tracks with real Core engine and upsert into LibraryDb
    let r_flac = analyze_file_full(&p_flac, SpectralMode::Full, None);
    let r_wav = analyze_file_full(&p_wav, SpectralMode::Full, None);
    let r_aiff = analyze_file_full(&p_aiff, SpectralMode::Full, None);

    assert_eq!(r_wav["meta"]["format"].as_str(), Some("WAV"));
    assert_eq!(r_aiff["meta"]["format"].as_str(), Some("AIFF"));
    assert_eq!(r_wav["md5"]["estado"].as_str(), Some("not_supported"));
    assert_eq!(r_aiff["md5"]["estado"].as_str(), Some("not_supported"));

    let db_path = dir.path().join("library.db");
    let db = LibraryDb::open(Some(&db_path.to_string_lossy())).expect("open db");
    let alb_row = db
        .upsert_album_results(
            &mixed_dir.to_string_lossy(),
            &[r_flac, r_wav, r_aiff],
            "18.0",
            None,
            None,
            true,
            true,
        )
        .expect("upsert mixed album");
    assert_eq!(alb_row["track_count"], 3);

    // `md5_status = "not_supported"` must NEVER increment `corrupt_md5`
    let counts = db.get_sidebar_counts();
    assert_eq!(counts["tracks"], 3);
    assert_eq!(counts["corrupt_md5"], 0);

    let tracks = db.query_tracks(&TrackQuery {
        album_id: alb_row["id"].as_i64(),
        ..Default::default()
    });
    assert_eq!(tracks.len(), 3);
    let wav_row = tracks.iter().find(|t| t["filename"] == "02.wav").unwrap();
    assert_eq!(wav_row["title"], "Studio WAV Track");
    assert_eq!(wav_row["artist"], "Studio Artist");
    assert_eq!(wav_row["md5_status"], "not_supported");

    let aiff_row = tracks.iter().find(|t| t["filename"] == "03.aiff").unwrap();
    assert_eq!(aiff_row["title"], "Studio AIFF Track");
    assert_eq!(aiff_row["md5_status"], "not_supported");

    // Covers: embedded ID3v2 APIC extracted cleanly from standalone WAV and AIFF albums
    let covers_cache = dir.path().join("covers");
    let covers_str = covers_cache.to_string_lossy().into_owned();
    let h_wav = extract_album_cover(
        &wav_only_dir.to_string_lossy(),
        Some(&[p_wav_cov.to_string_lossy().into_owned()]),
        Some(&covers_str),
    )
    .expect("extract cover from WAV ID3v2 APIC");
    assert_eq!(h_wav, cover_hash_for_bytes(&png_wav));
    assert!(cover_file_path(&h_wav, Some(&covers_str)).is_some());

    let h_aiff = extract_album_cover(
        &aiff_only_dir.to_string_lossy(),
        Some(&[p_aiff_cov.to_string_lossy().into_owned()]),
        Some(&covers_str),
    )
    .expect("extract cover from AIFF ID3v2 APIC");
    assert_eq!(h_aiff, cover_hash_for_bytes(&png_aiff));
    assert!(cover_file_path(&h_aiff, Some(&covers_str)).is_some());

    // Spectrogram bridge renders WAV & AIFF and caches `.specz` cleanly, matching FLAC bit-for-bit
    let specs_dir = dir.path().join("specs");
    let specs_str = specs_dir.to_string_lossy().into_owned();
    let s_flac = get_interactive_spectrogram(
        &p_flac.to_string_lossy(),
        None,
        Some(&specs_str),
        true,
        None,
        None,
        None,
        None,
    );
    let s_wav = get_interactive_spectrogram(
        &p_wav.to_string_lossy(),
        None,
        Some(&specs_str),
        true,
        None,
        None,
        None,
        None,
    );
    let s_aiff = get_interactive_spectrogram(
        &p_aiff.to_string_lossy(),
        None,
        Some(&specs_str),
        true,
        None,
        None,
        None,
        None,
    );
    assert_eq!(s_flac.meta["ok"], true);
    assert_eq!(s_wav.meta["ok"], true);
    assert_eq!(s_aiff.meta["ok"], true);
    assert_eq!(s_wav.grid_bytes.as_ref().unwrap(), s_flac.grid_bytes.as_ref().unwrap());
    assert_eq!(s_aiff.grid_bytes.as_ref().unwrap(), s_flac.grid_bytes.as_ref().unwrap());
}
