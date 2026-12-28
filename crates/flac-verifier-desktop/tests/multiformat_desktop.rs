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

// ─── STAGE 2 HELPERS: PURE-RUST ALAC (.m4a), AAC (.m4a), WAVPACK (.wv/.wvc) ─

struct MsbBitWriter {
    bytes: Vec<u8>,
    cur: u8,
    bits_used: u8,
}

impl MsbBitWriter {
    fn new() -> Self {
        Self {
            bytes: Vec::new(),
            cur: 0,
            bits_used: 0,
        }
    }

    fn write_bits(&mut self, val: u64, n: u32) {
        for shift in (0..n).rev() {
            let bit = ((val >> shift) & 1) as u8;
            self.cur = (self.cur << 1) | bit;
            self.bits_used += 1;
            if self.bits_used == 8 {
                self.bytes.push(self.cur);
                self.cur = 0;
                self.bits_used = 0;
            }
        }
    }

    fn write_signed_bits(&mut self, val: i32, n: u32) {
        let mask = if n == 32 { u64::MAX } else { (1u64 << n) - 1 };
        self.write_bits((val as u32 as u64) & mask, n);
    }

    fn finish(mut self) -> Vec<u8> {
        if self.bits_used > 0 {
            self.cur <<= 8 - self.bits_used;
            self.bytes.push(self.cur);
        }
        self.bytes
    }
}

fn mp4_box(fourcc: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let total = (8 + payload.len()) as u32;
    let mut out = Vec::with_capacity(total as usize);
    out.extend_from_slice(&total.to_be_bytes());
    out.extend_from_slice(fourcc);
    out.extend_from_slice(payload);
    out
}

fn mp4_fullbox(fourcc: &[u8; 4], version: u8, flags: u32, payload: &[u8]) -> Vec<u8> {
    let mut body = Vec::with_capacity(4 + payload.len());
    body.push(version);
    body.extend_from_slice(&flags.to_be_bytes()[1..4]);
    body.extend_from_slice(payload);
    mp4_box(fourcc, &body)
}

fn build_ilst_item(item_id: &[u8; 4], type_ind: u32, payload: &[u8]) -> Vec<u8> {
    let mut data_body = Vec::with_capacity(8 + payload.len());
    data_body.extend_from_slice(&type_ind.to_be_bytes());
    data_body.extend_from_slice(&0u32.to_be_bytes());
    data_body.extend_from_slice(payload);
    mp4_box(item_id, &mp4_box(b"data", &data_body))
}

fn build_alac_m4a_16_stereo(
    sr: u32,
    samples_interleaved: &[i16],
    ilst_items: &[Vec<u8>],
) -> Vec<u8> {
    let frame_length = 4096usize;
    let total_frames = samples_interleaved.len() / 2;
    let mut packets = Vec::new();
    let mut pkt_durs = Vec::new();

    let mut pos = 0usize;
    while pos < total_frames {
        let nf = frame_length.min(total_frames - pos);
        let is_partial = nf != frame_length;
        let mut bw = MsbBitWriter::new();
        bw.write_bits(1, 3); // CPE
        bw.write_bits(0, 4);
        bw.write_bits(0, 12);
        bw.write_bits(u64::from(is_partial), 1);
        bw.write_bits(0, 2);
        bw.write_bits(1, 1); // is_uncompressed = 1
        if is_partial {
            bw.write_bits(nf as u64, 32);
        }
        for i in 0..nf {
            let l = samples_interleaved[(pos + i) * 2] as i32;
            let r = samples_interleaved[(pos + i) * 2 + 1] as i32;
            bw.write_signed_bits(l, 16);
            bw.write_signed_bits(r, 16);
        }
        bw.write_bits(7, 3);
        packets.push(bw.finish());
        pkt_durs.push(nf as u32);
        pos += nf;
    }

    let mut cookie = Vec::with_capacity(24);
    cookie.extend_from_slice(&(frame_length as u32).to_be_bytes());
    cookie.push(0);
    cookie.push(16);
    cookie.push(40);
    cookie.push(10);
    cookie.push(14);
    cookie.push(2);
    cookie.extend_from_slice(&255u16.to_be_bytes());
    cookie.extend_from_slice(&0u32.to_be_bytes());
    cookie.extend_from_slice(&0u32.to_be_bytes());
    cookie.extend_from_slice(&sr.to_be_bytes());
    let alac_box = mp4_fullbox(b"alac", 0, 0, &cookie);

    let mut entry_payload = Vec::new();
    entry_payload.extend_from_slice(&[0u8; 6]);
    entry_payload.extend_from_slice(&1u16.to_be_bytes());
    entry_payload.extend_from_slice(&[0u8; 8]);
    entry_payload.extend_from_slice(&2u16.to_be_bytes());
    entry_payload.extend_from_slice(&16u16.to_be_bytes());
    entry_payload.extend_from_slice(&0u32.to_be_bytes());
    entry_payload.extend_from_slice(&(sr << 16).to_be_bytes());
    entry_payload.extend_from_slice(&alac_box);
    let mut stsd_payload = Vec::new();
    stsd_payload.extend_from_slice(&1u32.to_be_bytes());
    stsd_payload.extend_from_slice(&mp4_box(b"alac", &entry_payload));
    let stsd = mp4_fullbox(b"stsd", 0, 0, &stsd_payload);

    let mut stts_runs: Vec<(u32, u32)> = Vec::new();
    for d in pkt_durs {
        if let Some(last) = stts_runs.last_mut() {
            if last.1 == d {
                last.0 += 1;
                continue;
            }
        }
        stts_runs.push((1, d));
    }
    let mut stts_p = Vec::new();
    stts_p.extend_from_slice(&(stts_runs.len() as u32).to_be_bytes());
    for (c, d) in stts_runs {
        stts_p.extend_from_slice(&c.to_be_bytes());
        stts_p.extend_from_slice(&d.to_be_bytes());
    }
    let stts = mp4_fullbox(b"stts", 0, 0, &stts_p);

    let mut stsz_p = Vec::new();
    stsz_p.extend_from_slice(&0u32.to_be_bytes());
    stsz_p.extend_from_slice(&(packets.len() as u32).to_be_bytes());
    for p in &packets {
        stsz_p.extend_from_slice(&(p.len() as u32).to_be_bytes());
    }
    let stsz = mp4_fullbox(b"stsz", 0, 0, &stsz_p);

    let mut stsc_p = Vec::new();
    stsc_p.extend_from_slice(&1u32.to_be_bytes());
    stsc_p.extend_from_slice(&1u32.to_be_bytes());
    stsc_p.extend_from_slice(&(packets.len() as u32).to_be_bytes());
    stsc_p.extend_from_slice(&1u32.to_be_bytes());
    let stsc = mp4_fullbox(b"stsc", 0, 0, &stsc_p);

    let mut mdat_payload = Vec::new();
    for p in &packets {
        mdat_payload.extend_from_slice(p);
    }

    let make_moov = |chunk_off: u32| -> Vec<u8> {
        let mut stco_p = Vec::new();
        stco_p.extend_from_slice(&1u32.to_be_bytes());
        stco_p.extend_from_slice(&chunk_off.to_be_bytes());
        let stco = mp4_fullbox(b"stco", 0, 0, &stco_p);

        let mut stbl_b = Vec::new();
        stbl_b.extend_from_slice(&stsd);
        stbl_b.extend_from_slice(&stts);
        stbl_b.extend_from_slice(&stsc);
        stbl_b.extend_from_slice(&stsz);
        stbl_b.extend_from_slice(&stco);
        let minf = mp4_box(b"minf", &mp4_box(b"stbl", &stbl_b));

        let mut mdhd_p = Vec::new();
        mdhd_p.extend_from_slice(&0u64.to_be_bytes());
        mdhd_p.extend_from_slice(&sr.to_be_bytes());
        mdhd_p.extend_from_slice(&(total_frames as u32).to_be_bytes());
        mdhd_p.extend_from_slice(&0x55C4_0000u32.to_be_bytes());
        let mdhd = mp4_fullbox(b"mdhd", 0, 0, &mdhd_p);

        let mut hdlr_p = Vec::new();
        hdlr_p.extend_from_slice(&0u32.to_be_bytes());
        hdlr_p.extend_from_slice(b"soun");
        hdlr_p.extend_from_slice(&[0u8; 12]);
        hdlr_p.extend_from_slice(b"Audio\0");
        let hdlr = mp4_fullbox(b"hdlr", 0, 0, &hdlr_p);

        let mut mdia_b = Vec::new();
        mdia_b.extend_from_slice(&mdhd);
        mdia_b.extend_from_slice(&hdlr);
        mdia_b.extend_from_slice(&minf);
        let trak = mp4_box(b"trak", &mp4_box(b"mdia", &mdia_b));

        let mut moov_b = Vec::new();
        moov_b.extend_from_slice(&trak);
        if !ilst_items.is_empty() {
            let mut ilst_b = Vec::new();
            for item in ilst_items {
                ilst_b.extend_from_slice(item);
            }
            let meta = mp4_fullbox(b"meta", 0, 0, &mp4_box(b"ilst", &ilst_b));
            moov_b.extend_from_slice(&mp4_box(b"udta", &meta));
        }
        mp4_box(b"moov", &moov_b)
    };

    let mut ftyp_b = Vec::new();
    ftyp_b.extend_from_slice(b"M4A ");
    ftyp_b.extend_from_slice(&0u32.to_be_bytes());
    ftyp_b.extend_from_slice(b"M4A isom");
    let ftyp = mp4_box(b"ftyp", &ftyp_b);
    let mdat = mp4_box(b"mdat", &mdat_payload);

    let dummy_moov = make_moov(0);
    let chunk_off = (ftyp.len() + dummy_moov.len() + 8) as u32;
    let real_moov = make_moov(chunk_off);
    let mut out = Vec::with_capacity(ftyp.len() + real_moov.len() + mdat.len());
    out.extend_from_slice(&ftyp);
    out.extend_from_slice(&real_moov);
    out.extend_from_slice(&mdat);
    out
}

fn build_aac_m4a_stub() -> Vec<u8> {
    let mut ftyp_b = Vec::new();
    ftyp_b.extend_from_slice(b"M4A ");
    ftyp_b.extend_from_slice(&0u32.to_be_bytes());
    ftyp_b.extend_from_slice(b"M4A mp42");
    let ftyp = mp4_box(b"ftyp", &ftyp_b);

    let mut entry_payload = Vec::new();
    entry_payload.extend_from_slice(&[0u8; 6]);
    entry_payload.extend_from_slice(&1u16.to_be_bytes());
    entry_payload.extend_from_slice(&[0u8; 8]);
    entry_payload.extend_from_slice(&2u16.to_be_bytes());
    entry_payload.extend_from_slice(&16u16.to_be_bytes());
    entry_payload.extend_from_slice(&0u32.to_be_bytes());
    entry_payload.extend_from_slice(&(44100u32 << 16).to_be_bytes());
    let mut stsd_p = Vec::new();
    stsd_p.extend_from_slice(&1u32.to_be_bytes());
    stsd_p.extend_from_slice(&mp4_box(b"mp4a", &entry_payload));
    let stsd = mp4_fullbox(b"stsd", 0, 0, &stsd_p);

    let mut stbl_b = Vec::new();
    stbl_b.extend_from_slice(&stsd);
    stbl_b.extend_from_slice(&mp4_fullbox(b"stts", 0, 0, &[0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 4, 0]));
    stbl_b.extend_from_slice(&mp4_fullbox(b"stsc", 0, 0, &[0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 1]));
    stbl_b.extend_from_slice(&mp4_fullbox(b"stsz", 0, 0, &[0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 16]));
    stbl_b.extend_from_slice(&mp4_fullbox(b"stco", 0, 0, &[0, 0, 0, 1, 0, 0, 0, 128]));
    let minf = mp4_box(b"minf", &mp4_box(b"stbl", &stbl_b));

    let mut hdlr_p = Vec::new();
    hdlr_p.extend_from_slice(&0u32.to_be_bytes());
    hdlr_p.extend_from_slice(b"soun");
    hdlr_p.extend_from_slice(&[0u8; 12]);
    hdlr_p.extend_from_slice(b"AAC\0");
    let mut mdia_b = Vec::new();
    mdia_b.extend_from_slice(&mp4_fullbox(b"mdhd", 0, 0, &[0; 20]));
    mdia_b.extend_from_slice(&mp4_fullbox(b"hdlr", 0, 0, &hdlr_p));
    mdia_b.extend_from_slice(&minf);
    let moov = mp4_box(b"moov", &mp4_box(b"trak", &mp4_box(b"mdia", &mdia_b)));

    let mut out = Vec::with_capacity(ftyp.len() + moov.len());
    out.extend_from_slice(&ftyp);
    out.extend_from_slice(&moov);
    out
}

struct WvBitWriter {
    out: Vec<u8>,
    sr: u32,
    bc: u32,
}

impl WvBitWriter {
    fn new() -> Self {
        Self {
            out: Vec::new(),
            sr: 0,
            bc: 0,
        }
    }

    fn put_bit(&mut self, bit: u32) {
        self.sr |= (bit & 1) << self.bc;
        self.bc += 1;
        if self.bc == 8 {
            self.out.push(self.sr as u8);
            self.sr = 0;
            self.bc = 0;
        }
    }

    fn put_bits(&mut self, val: u32, n: u32) {
        for i in 0..n {
            self.put_bit((val >> i) & 1);
        }
    }

    fn flush_to_u16_words(&mut self) -> Vec<u8> {
        if self.bc > 0 {
            self.out.push(self.sr as u8);
            self.sr = 0;
            self.bc = 0;
        }
        if self.out.len() % 2 == 1 {
            self.out.push(0);
        }
        self.out.clone()
    }
}

fn push_wv_sub_block(payload: &mut Vec<u8>, func_id: u8, data: &[u8]) {
    let odd = data.len() % 2 == 1;
    let word_count = data.len().div_ceil(2);
    let mut id = func_id & 0x3F;
    if odd {
        id |= 0x40;
    }
    if word_count > 255 {
        id |= 0x80;
        payload.push(id);
        payload.push((word_count & 0xFF) as u8);
        payload.push(((word_count >> 8) & 0xFF) as u8);
        payload.push(((word_count >> 16) & 0xFF) as u8);
    } else {
        payload.push(id);
        payload.push(word_count as u8);
    }
    payload.extend_from_slice(data);
    if odd {
        payload.push(0);
    }
}

fn build_wvpk_block(
    total_samples: u64,
    block_index: u64,
    block_samples: u32,
    flags: u32,
    crc: u32,
    payload: &[u8],
) -> Vec<u8> {
    let ck_size = (24 + payload.len()) as u32;
    let mut out = Vec::with_capacity(8 + ck_size as usize);
    out.extend_from_slice(b"wvpk");
    out.extend_from_slice(&ck_size.to_le_bytes());
    out.extend_from_slice(&0x0410u16.to_le_bytes());
    out.push(((block_index >> 32) & 0xFF) as u8);
    out.push(((total_samples >> 32) & 0xFF) as u8);
    out.extend_from_slice(&(total_samples as u32).to_le_bytes());
    out.extend_from_slice(&(block_index as u32).to_le_bytes());
    out.extend_from_slice(&block_samples.to_le_bytes());
    out.extend_from_slice(&flags.to_le_bytes());
    out.extend_from_slice(&crc.to_le_bytes());
    out.extend_from_slice(payload);
    out
}

fn encode_wv_lossless_stereo_words(ch0: &[i32], ch1: &[i32]) -> Vec<u8> {
    struct Tok {
        oc: u32,
        rem: u32,
        maxcode: u32,
        sign: u32,
    }
    let n = ch0.len();
    let mut toks = Vec::with_capacity(n * 2);
    let mut median = [[0u32; 3]; 2];
    for i in 0..n {
        for (ch, ch_med) in median.iter_mut().enumerate() {
            let w = if ch == 0 { ch0[i] } else { ch1[i] };
            let (code, sign) = if w < 0 { ((!w) as u32, 1u32) } else { (w as u32, 0u32) };
            let m0 = (ch_med[0] >> 4) + 1;
            let m1 = (ch_med[1] >> 4) + 1;
            let m2 = (ch_med[2] >> 4) + 1;
            let (oc, low, high) = if code < m0 {
                ch_med[0] = ch_med[0].saturating_sub(((ch_med[0] + 126) >> 7) * 2);
                (0u32, 0u32, m0 - 1)
            } else if code < m0 + m1 {
                ch_med[0] = ch_med[0].wrapping_add(((ch_med[0] + 128) >> 7) * 5);
                ch_med[1] = ch_med[1].saturating_sub(((ch_med[1] + 62) >> 6) * 2);
                (1u32, m0, m0 + m1 - 1)
            } else if code < m0 + m1 + m2 {
                ch_med[0] = ch_med[0].wrapping_add(((ch_med[0] + 128) >> 7) * 5);
                ch_med[1] = ch_med[1].wrapping_add(((ch_med[1] + 64) >> 6) * 5);
                ch_med[2] = ch_med[2].saturating_sub(((ch_med[2] + 30) >> 5) * 2);
                (2u32, m0 + m1, m0 + m1 + m2 - 1)
            } else {
                let oc = 2 + (code - m0 - m1) / m2;
                let l = m0 + m1 + (oc - 2) * m2;
                ch_med[0] = ch_med[0].wrapping_add(((ch_med[0] + 128) >> 7) * 5);
                ch_med[1] = ch_med[1].wrapping_add(((ch_med[1] + 64) >> 6) * 5);
                ch_med[2] = ch_med[2].wrapping_add(((ch_med[2] + 32) >> 5) * 5);
                (oc, l, l + m2 - 1)
            };
            toks.push(Tok {
                oc,
                rem: code - low,
                maxcode: high - low,
                sign,
            });
        }
    }

    let mut bw = WvBitWriter::new();
    let write_raw = |bw: &mut WvBitWriter, raw: u32| {
        if raw < 16 {
            for _ in 0..raw {
                bw.put_bit(1);
            }
            bw.put_bit(0);
        } else {
            for _ in 0..16 {
                bw.put_bit(1);
            }
            bw.put_bit(0);
            let rem = raw - 16;
            if rem < 2 {
                for _ in 0..rem {
                    bw.put_bit(1);
                }
                bw.put_bit(0);
            } else {
                let cbits = 32 - rem.leading_zeros();
                for _ in 0..cbits {
                    bw.put_bit(1);
                }
                bw.put_bit(0);
                bw.put_bits(rem, cbits - 1);
            }
        }
    };
    let write_code = |bw: &mut WvBitWriter, code: u32, maxcode: u32| {
        if maxcode == 0 {
            return;
        }
        let bitcount = 32 - maxcode.leading_zeros();
        let extras = (1u64 << bitcount) - (maxcode as u64) - 1;
        if (code as u64) < extras {
            bw.put_bits(code, bitcount - 1);
        } else {
            let shifted = code + (extras as u32);
            bw.put_bits(shifted >> 1, bitcount - 1);
            bw.put_bit(shifted & 1);
        }
    };

    let mut m_sim = [[0u32; 3]; 2];
    let mut h_zero = false;
    let mut h_one = false;
    for (idx, tok) in toks.iter().enumerate() {
        let ch = idx % 2;
        if ch == 0 && (m_sim[0][0] & !1) == 0 && !h_zero && !h_one && (m_sim[1][0] & !1) == 0 {
            bw.put_bit(0);
        }
        match tok.oc {
            0 => m_sim[ch][0] = m_sim[ch][0].saturating_sub(((m_sim[ch][0] + 126) >> 7) * 2),
            1 => {
                m_sim[ch][0] = m_sim[ch][0].wrapping_add(((m_sim[ch][0] + 128) >> 7) * 5);
                m_sim[ch][1] = m_sim[ch][1].saturating_sub(((m_sim[ch][1] + 62) >> 6) * 2);
            }
            2 => {
                m_sim[ch][0] = m_sim[ch][0].wrapping_add(((m_sim[ch][0] + 128) >> 7) * 5);
                m_sim[ch][1] = m_sim[ch][1].wrapping_add(((m_sim[ch][1] + 64) >> 6) * 5);
                m_sim[ch][2] = m_sim[ch][2].saturating_sub(((m_sim[ch][2] + 30) >> 5) * 2);
            }
            _ => {
                m_sim[ch][0] = m_sim[ch][0].wrapping_add(((m_sim[ch][0] + 128) >> 7) * 5);
                m_sim[ch][1] = m_sim[ch][1].wrapping_add(((m_sim[ch][1] + 64) >> 6) * 5);
                m_sim[ch][2] = m_sim[ch][2].wrapping_add(((m_sim[ch][2] + 32) >> 5) * 5);
            }
        }
        if h_zero {
            h_zero = false;
        } else {
            let next_nz = toks.get(idx + 1).is_some_and(|nt| nt.oc > 0);
            let base = if h_one { (tok.oc - 1) << 1 } else { tok.oc << 1 };
            let raw = base | u32::from(next_nz);
            write_raw(&mut bw, raw);
            h_one = (raw & 1) != 0;
            h_zero = !h_one;
        }
        write_code(&mut bw, tok.rem, tok.maxcode);
        bw.put_bit(tok.sign);
    }
    bw.flush_to_u16_words()
}

fn build_apev2_block(text_items: &[(&str, &str)], binary_items: &[(&str, &[u8])]) -> Vec<u8> {
    let mut items_buf = Vec::new();
    for (k, v) in text_items {
        let vb = v.as_bytes();
        items_buf.extend_from_slice(&(vb.len() as u32).to_le_bytes());
        items_buf.extend_from_slice(&0u32.to_le_bytes());
        items_buf.extend_from_slice(k.as_bytes());
        items_buf.push(0);
        items_buf.extend_from_slice(vb);
    }
    for (k, v) in binary_items {
        items_buf.extend_from_slice(&(v.len() as u32).to_le_bytes());
        items_buf.extend_from_slice(&(1u32 << 1).to_le_bytes());
        items_buf.extend_from_slice(k.as_bytes());
        items_buf.push(0);
        items_buf.extend_from_slice(v);
    }
    let count = (text_items.len() + binary_items.len()) as u32;
    let tag_size = (items_buf.len() + 32) as u32;
    let mut out = Vec::with_capacity(64 + items_buf.len());
    out.extend_from_slice(b"APETAGEX");
    out.extend_from_slice(&2000u32.to_le_bytes());
    out.extend_from_slice(&tag_size.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&0xA000_0000u32.to_le_bytes());
    out.extend_from_slice(&[0u8; 8]);
    out.extend_from_slice(&items_buf);
    out.extend_from_slice(b"APETAGEX");
    out.extend_from_slice(&2000u32.to_le_bytes());
    out.extend_from_slice(&tag_size.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&0x8000_0000u32.to_le_bytes());
    out.extend_from_slice(&[0u8; 8]);
    out
}

fn build_wavpack_16_stereo(
    sr: u32,
    samples_interleaved: &[i16],
    ape_text: &[(&str, &str)],
    ape_bin: &[(&str, &[u8])],
) -> Vec<u8> {
    let total_frames = samples_interleaved.len() / 2;
    let md5_bytes = {
        let mut acc = flac_verifier_core::bits::Md5Accumulator::new(16, [1u8; 16]);
        let mut l_vec = Vec::with_capacity(total_frames);
        let mut r_vec = Vec::with_capacity(total_frames);
        for i in 0..total_frames {
            l_vec.push(samples_interleaved[i * 2] as i32);
            r_vec.push(samples_interleaved[i * 2 + 1] as i32);
        }
        let refs: [&[i32]; 2] = [&l_vec, &r_vec];
        acc.update_planar(&refs, total_frames);
        let hex = acc.finalize().calculated.expect("md5 hex");
        let mut out = [0u8; 16];
        for (i, slot) in out.iter_mut().enumerate() {
            *slot = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).unwrap();
        }
        out
    };

    let sr_code: u32 = match sr {
        44100 => 9,
        48000 => 10,
        96000 => 13,
        _ => 9,
    };
    let block_frames = 4096usize;
    let mut out = Vec::new();
    let mut pos = 0usize;
    while pos < total_frames {
        let nf = block_frames.min(total_frames - pos);
        let mut c0 = Vec::with_capacity(nf);
        let mut c1 = Vec::with_capacity(nf);
        let mut crc = 0xFFFF_FFFFu32;
        for i in 0..nf {
            let l = samples_interleaved[(pos + i) * 2] as i32;
            let r = samples_interleaved[(pos + i) * 2 + 1] as i32;
            crc = crc.wrapping_mul(3).wrapping_add(l as u32);
            crc = crc.wrapping_mul(3).wrapping_add(r as u32);
            c0.push(l);
            c1.push(r);
        }
        let mut payload = Vec::new();
        if pos == 0 {
            push_wv_sub_block(&mut payload, 0x26, &md5_bytes);
        }
        push_wv_sub_block(&mut payload, 0x05, &[0u8; 12]);
        push_wv_sub_block(&mut payload, 0x0A, &encode_wv_lossless_stereo_words(&c0, &c1));
        let flags = 1 | 0x0800 | 0x1000 | (sr_code << 23);
        out.extend_from_slice(&build_wvpk_block(
            total_frames as u64,
            pos as u64,
            nf as u32,
            flags,
            crc,
            &payload,
        ));
        pos += nf;
    }
    if !ape_text.is_empty() || !ape_bin.is_empty() {
        out.extend_from_slice(&build_apev2_block(ape_text, ape_bin));
    }
    out
}

fn build_hybrid_wv_wvc_pair(sr: u32, samples_mono: &[i32]) -> (Vec<u8>, Vec<u8>) {
    let n = samples_mono.len();
    let mut crc_lossless = 0xFFFF_FFFFu32;
    for &s in samples_mono {
        crc_lossless = crc_lossless.wrapping_mul(3).wrapping_add(s as u32);
    }
    let med_init = 0x0600u16;
    let mut med = [32u32, 32, 0];
    let mut h_zero = false;
    let mut h_one = false;
    struct HybTok {
        oc: u32,
        rem: u32,
        maxcode: u32,
        sign: u32,
    }
    let mut toks = Vec::with_capacity(n);
    for &s in samples_mono {
        let mag = s.unsigned_abs();
        let sign = if s < 0 { 1u32 } else { 0u32 };
        let m0 = (med[0] >> 4) + 1;
        let m1 = (med[1] >> 4) + 1;
        let (oc, low, high) = if mag < m0 {
            med[0] = med[0].saturating_sub(((med[0] + 126) >> 7) * 2);
            (0, 0, m0 - 1)
        } else {
            med[0] = med[0].wrapping_add(((med[0] + 128) >> 7) * 5);
            med[1] = med[1].saturating_sub(((med[1] + 62) >> 6) * 2);
            (1, m0, m0 + m1 - 1)
        };
        assert!(mag <= high);
        toks.push(HybTok {
            oc,
            rem: mag - low,
            maxcode: high - low,
            sign,
        });
    }
    let write_raw = |bw: &mut WvBitWriter, raw: u32| {
        for _ in 0..raw {
            bw.put_bit(1);
        }
        bw.put_bit(0);
    };
    let write_code = |bw: &mut WvBitWriter, code: u32, maxcode: u32| {
        if maxcode == 0 {
            return;
        }
        let bitcount = 32 - maxcode.leading_zeros();
        let extras = (1u64 << bitcount) - (maxcode as u64) - 1;
        if (code as u64) < extras {
            bw.put_bits(code, bitcount - 1);
        } else {
            let shifted = code + (extras as u32);
            bw.put_bits(shifted >> 1, bitcount - 1);
            bw.put_bit(shifted & 1);
        }
    };
    let mut wv_bw = WvBitWriter::new();
    let mut wvc_bw = WvBitWriter::new();
    for (idx, t) in toks.iter().enumerate() {
        if h_zero {
            h_zero = false;
        } else {
            let next_nz = toks.get(idx + 1).is_some_and(|nt| nt.oc > 0);
            let base = if h_one { (t.oc - 1) << 1 } else { t.oc << 1 };
            let raw = base | u32::from(next_nz);
            write_raw(&mut wv_bw, raw);
            h_one = (raw & 1) != 0;
            h_zero = !h_one;
        }
        wv_bw.put_bit(t.sign);
        write_code(&mut wvc_bw, t.rem, t.maxcode);
    }
    let mut ev = Vec::new();
    ev.extend_from_slice(&med_init.to_le_bytes());
    ev.extend_from_slice(&med_init.to_le_bytes());
    ev.extend_from_slice(&0u16.to_le_bytes());
    let mut wv_payload = Vec::new();
    push_wv_sub_block(&mut wv_payload, 0x05, &ev);
    push_wv_sub_block(&mut wv_payload, 0x06, &0x0A00u16.to_le_bytes());
    push_wv_sub_block(&mut wv_payload, 0x0A, &wv_bw.flush_to_u16_words());
    let mut wvc_payload = Vec::new();
    push_wv_sub_block(&mut wvc_payload, 0x0B, &wvc_bw.flush_to_u16_words());
    let sr_code: u32 = if sr == 48000 { 10 } else { 9 };
    let flags = 1 | 0x04 | 0x08 | 0x0800 | 0x1000 | (sr_code << 23);
    (
        build_wvpk_block(n as u64, 0, n as u32, flags, 0x1234_5678, &wv_payload),
        build_wvpk_block(n as u64, 0, n as u32, flags, crc_lossless, &wvc_payload),
    )
}

#[test]
fn desktop_stage2_alac_wavpack_discovery_covers_db_cache_hit_and_spectrogram_parity() {
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};
    use flac_verifier_core::cache::cache_path;
    use flac_verifier_core::ENGINE_VERSION;
    use flac_verifier_desktop::paths::discover_albums_quick_drop;
    use flac_verifier_desktop::scan_manager::ScanManager;

    let dir = TempTestDir::new("desktop_stage2");
    let sig = gen_clean_stereo_program(44100, 1.0, 8801);
    let pcm16 = f64_interleaved_to_i16(&sig);
    let pcm_i32: Vec<i32> = pcm16.iter().map(|&s| s as i32).collect();

    let png_alac = make_colored_png(190, 40, 160);
    let png_wv = make_colored_png(40, 190, 90);

    let flac_bytes = encode_flac_i32(&pcm_i32, &FlacEncodeOptions::new(44100, 2, 16));
    let alac_ilst = vec![
        build_ilst_item(b"\xA9nam", 1, b"Studio ALAC Track"),
        build_ilst_item(b"\xA9ART", 1, b"Studio Artist"),
        build_ilst_item(b"\xA9alb", 1, b"Five Format Album"),
        build_ilst_item(b"\xA9day", 1, b"2026"),
        build_ilst_item(b"trkn", 0, &[0, 0, 0, 2, 0, 5, 0, 0]),
        build_ilst_item(b"covr", 14, &png_alac),
    ];
    let alac_bytes = build_alac_m4a_16_stereo(44100, &pcm16, &alac_ilst);

    let mut wv_cover_val = b"front.png\0".to_vec();
    wv_cover_val.extend_from_slice(&png_wv);
    let wv_bytes = build_wavpack_16_stereo(
        44100,
        &pcm16,
        &[
            ("Title", "Studio WavPack Track"),
            ("Artist", "Studio Artist"),
            ("Album", "Five Format Album"),
            ("Year", "2026"),
            ("Track", "3"),
        ],
        &[("Cover Art (Front)", &wv_cover_val)],
    );
    let aac_bytes = build_aac_m4a_stub();

    let mixed_dir = dir.path().join("FiveFormatMixed");
    let alac_cov_dir = dir.path().join("AlacCoverOnly");
    let wv_cov_dir = dir.path().join("WvCoverOnly");
    let aac_only_dir = dir.path().join("AacOnly");
    fs::create_dir_all(&mixed_dir).unwrap();
    fs::create_dir_all(&alac_cov_dir).unwrap();
    fs::create_dir_all(&wv_cov_dir).unwrap();
    fs::create_dir_all(&aac_only_dir).unwrap();

    let p_flac = dir.write_file("FiveFormatMixed/01.flac", &flac_bytes);
    let p_alac = dir.write_file("FiveFormatMixed/02.m4a", &alac_bytes);
    let p_wv = dir.write_file("FiveFormatMixed/03.wv", &wv_bytes);
    dir.write_file("FiveFormatMixed/03.wvc", b"ignored-sidecar");
    dir.write_file("FiveFormatMixed/04_lossy.m4a", &aac_bytes);
    dir.write_file("FiveFormatMixed/._02.m4a", &[0x00, 0x05, 0x16, 0x07, 0, 0, 0, 0]);
    dir.write_file("FiveFormatMixed/._03.wv", &[0x00, 0x05, 0x16, 0x07, 0, 0, 0, 0]);

    let p_alac_cov = dir.write_file("AlacCoverOnly/01.m4a", &alac_bytes);
    let p_wv_cov = dir.write_file("WvCoverOnly/01.wv", &wv_bytes);
    let p_aac_only = dir.write_file("AacOnly/01.m4a", &aac_bytes);

    // 1. Library discovery skips AAC `.m4a`, `.wvc`, and AppleDouble while keeping ALAC `.m4a` and `.wv`.
    let lib_albums = discover_albums(&dir.path().to_string_lossy());
    assert_eq!(lib_albums.len(), 3, "AacOnly must be skipped in library discover_albums: {lib_albums:?}");
    let mixed_alb = lib_albums
        .iter()
        .find(|a| a.folder_path.ends_with("FiveFormatMixed"))
        .expect("FiveFormatMixed discovered");
    assert_eq!(mixed_alb.flac_files.len(), 3, "got {:?}", mixed_alb.flac_files);
    assert!(discover_albums(&p_aac_only.to_string_lossy()).is_empty());

    // 2. Quick Drop discovery keeps `.m4a` in dropped folders so engine reports lossy AAC explicitly.
    let qd_albums = discover_albums_quick_drop(&aac_only_dir.to_string_lossy());
    assert_eq!(qd_albums.len(), 1);
    assert_eq!(qd_albums[0].flac_files.len(), 1);
    let r_aac = analyze_file_full(&p_aac_only, SpectralMode::Full, None);
    assert_eq!(
        r_aac["error"].as_str(),
        Some("Lossy AAC inside .m4a container (not ALAC lossless)")
    );

    // 3. Core analysis + LibraryDb indexing for ALAC & WavPack
    let r_flac = analyze_file_full(&p_flac, SpectralMode::Full, None);
    let r_alac = analyze_file_full(&p_alac, SpectralMode::Full, None);
    let r_wv = analyze_file_full(&p_wv, SpectralMode::Full, None);
    assert_eq!(r_alac["meta"]["format"].as_str(), Some("ALAC"));
    assert_eq!(r_alac["md5"]["estado"].as_str(), Some("not_supported"));
    assert_eq!(r_wv["meta"]["format"].as_str(), Some("WavPack"));
    assert_eq!(r_wv["md5"]["estado"].as_str(), Some("match"));
    assert_eq!(r_alac["veredicto"], r_flac["veredicto"]);
    assert_eq!(r_wv["veredicto"], r_flac["veredicto"]);

    let db_path = dir.path().join("library.db");
    let db = Arc::new(LibraryDb::open(Some(&db_path.to_string_lossy())).unwrap());
    let alb_row = db
        .upsert_album_results(
            &mixed_dir.to_string_lossy(),
            &[r_flac, r_alac, r_wv],
            ENGINE_VERSION,
            None,
            None,
            true,
            true,
        )
        .unwrap();
    assert_eq!(alb_row["track_count"], 3);
    assert_eq!(db.get_sidebar_counts()["corrupt_md5"], 0);
    let tracks = db.query_tracks(&TrackQuery {
        album_id: alb_row["id"].as_i64(),
        ..Default::default()
    });
    let alac_row = tracks.iter().find(|t| t["filename"] == "02.m4a").unwrap();
    assert_eq!(alac_row["title"], "Studio ALAC Track");
    assert_eq!(alac_row["md5_status"], "not_supported");
    let wv_row = tracks.iter().find(|t| t["filename"] == "03.wv").unwrap();
    assert_eq!(wv_row["title"], "Studio WavPack Track");
    assert_eq!(wv_row["md5_status"], "match");

    // 4. Covers: ALAC `covr` and WavPack APEv2 `Cover Art (Front)`
    let covers_dir = dir.path().join("covers");
    let covers_s = covers_dir.to_string_lossy().into_owned();
    let h_alac = extract_album_cover(
        &alac_cov_dir.to_string_lossy(),
        Some(&[p_alac_cov.to_string_lossy().into_owned()]),
        Some(&covers_s),
    )
    .expect("ALAC covr cover");
    assert_eq!(h_alac, cover_hash_for_bytes(&png_alac));
    assert!(cover_file_path(&h_alac, Some(&covers_s)).is_some());

    let h_wv = extract_album_cover(
        &wv_cov_dir.to_string_lossy(),
        Some(&[p_wv_cov.to_string_lossy().into_owned()]),
        Some(&covers_s),
    )
    .expect("WavPack Cover Art (Front) cover");
    assert_eq!(h_wv, cover_hash_for_bytes(&png_wv));
    assert!(cover_file_path(&h_wv, Some(&covers_s)).is_some());

    // 5. Spectrogram parity: ALAC & WavPack match FLAC bit-for-bit
    let specs_dir = dir.path().join("specs");
    let specs_s = specs_dir.to_string_lossy().into_owned();
    let s_flac = get_interactive_spectrogram(&p_flac.to_string_lossy(), None, Some(&specs_s), true, None, None, None, None);
    let s_alac = get_interactive_spectrogram(&p_alac.to_string_lossy(), None, Some(&specs_s), true, None, None, None, None);
    let s_wv = get_interactive_spectrogram(&p_wv.to_string_lossy(), None, Some(&specs_s), true, None, None, None, None);
    assert_eq!(s_alac.meta["ok"], true);
    assert_eq!(s_wv.meta["ok"], true);
    assert_eq!(s_alac.grid_bytes.as_ref().unwrap(), s_flac.grid_bytes.as_ref().unwrap());
    assert_eq!(s_wv.grid_bytes.as_ref().unwrap(), s_flac.grid_bytes.as_ref().unwrap());

    // 6. ScanManager `.wv + .wvc` hybrid rescan cache hit via `read_audio_header_bundle_from_open_file`
    let hybrid_root = dir.path().join("HybridRoot");
    let hybrid_alb = hybrid_root.join("HybridAlbum");
    fs::create_dir_all(&hybrid_alb).unwrap();
    let hybrid_samples = vec![0i32, 1, -1, 2, -2, 3, -3, 1, 0, -2, 3, -1, 2, 0, -3, 1];
    let (hyb_wv, hyb_wvc) = build_hybrid_wv_wvc_pair(44100, &hybrid_samples);
    let p_hyb_wv = dir.write_file("HybridRoot/HybridAlbum/01.wv", &hyb_wv);
    dir.write_file("HybridRoot/HybridAlbum/01.wvc", &hyb_wvc);

    let events: Arc<Mutex<Vec<serde_json::Value>>> = Arc::new(Mutex::new(Vec::new()));
    let mgr = ScanManager::new(
        Arc::clone(&db),
        ENGINE_VERSION,
        covers_s,
        specs_s,
        Arc::new(move |ev| {
            events.lock().unwrap().push(ev);
        }),
    );
    let root = db.add_root(&hybrid_root.to_string_lossy(), Some("HybRoot")).unwrap();
    let root_id = root["id"].as_i64().unwrap();

    // First scan writes cache
    let q1 = mgr.enqueue_root_scan(root_id, false, 1, false, false, "album", None).unwrap();
    assert_eq!(q1["queued"], 1);
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(15) {
        if mgr.library_status()["state"] == "idle" && db.get_sidebar_counts()["tracks"] == 4 {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(db.get_sidebar_counts()["tracks"], 4);

    // Forced rescan with `no_cache = false` exercises `process_library_track_job` cache validation
    let q2 = mgr.enqueue_root_scan(root_id, true, 1, false, false, "album", None).unwrap();
    assert_eq!(q2["queued"], 1);
    let start2 = Instant::now();
    while start2.elapsed() < Duration::from_secs(15) {
        if mgr.library_status()["state"] == "idle" {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let hyb_tracks = db.query_tracks(&TrackQuery {
        root_id: Some(root_id),
        ..Default::default()
    });
    assert_eq!(hyb_tracks.len(), 1);
    assert_ne!(hyb_tracks[0]["verdict"], "ERROR", "hybrid .wv+.wvc rescan must hit cache without error");
    let hyb_detail = db.get_track(hyb_tracks[0]["id"].as_i64().unwrap(), true).unwrap();
    assert_eq!(hyb_detail["raw_result"]["desde_cache"], true);

    mgr.shutdown();
    let _ = fs::remove_file(cache_path(&p_hyb_wv, SpectralMode::Full, None));
}

#[test]
fn desktop_query_tracks_projects_format_and_is_float_pcm_without_loading_raw_json() {
    let dir = TempTestDir::new("desktop_float32_projection");
    let sig = gen_clean_stereo_program(44_100, 1.0, 9911);

    // Encode a 32-bit IEEE float WAV (format tag 3, 2ch, 44.1 kHz)
    let mut fmt = Vec::new();
    fmt.extend_from_slice(&3u16.to_le_bytes()); // WAVE_FORMAT_IEEE_FLOAT
    fmt.extend_from_slice(&2u16.to_le_bytes());
    fmt.extend_from_slice(&44_100u32.to_le_bytes());
    fmt.extend_from_slice(&(44_100u32 * 8).to_le_bytes());
    fmt.extend_from_slice(&8u16.to_le_bytes());
    fmt.extend_from_slice(&32u16.to_le_bytes());

    let mut data = Vec::with_capacity(sig.len() * 4);
    for &s in &sig {
        data.extend_from_slice(&(s as f32).to_le_bytes());
    }
    let mut body = Vec::new();
    body.extend_from_slice(b"WAVE");
    push_riff_chunk(&mut body, b"fmt ", &fmt);
    push_riff_chunk(&mut body, b"data", &data);
    let mut wav_f32 = Vec::with_capacity(8 + body.len());
    wav_f32.extend_from_slice(b"RIFF");
    wav_f32.extend_from_slice(&(body.len() as u32).to_le_bytes());
    wav_f32.extend_from_slice(&body);

    let pcm16 = f64_interleaved_to_i16(&sig);
    let pcm_i32: Vec<i32> = pcm16.iter().map(|&s| s as i32).collect();
    let flac_bytes = encode_flac_i32(&pcm_i32, &FlacEncodeOptions::new(44_100, 2, 16));

    let alb_dir = dir.path().join("FloatProjection");
    fs::create_dir_all(&alb_dir).unwrap();
    let p_wav_f32 = dir.write_file("FloatProjection/01_master.wav", &wav_f32);
    let p_flac = dir.write_file("FloatProjection/02_cd.flac", &flac_bytes);

    let r_wav = analyze_file_full(&p_wav_f32, SpectralMode::Full, None);
    let r_flac = analyze_file_full(&p_flac, SpectralMode::Full, None);
    assert_eq!(r_wav["meta"]["format"].as_str(), Some("WAV"));
    assert_eq!(r_wav["meta"]["is_float_pcm"].as_bool(), Some(true));

    let db_path = dir.path().join("proj.db");
    let db = LibraryDb::open(Some(&db_path.to_string_lossy())).expect("open db");
    let alb = db
        .upsert_album_results(
            &alb_dir.to_string_lossy(),
            &[r_wav, r_flac],
            "18.0",
            None,
            None,
            false,
            false,
        )
        .expect("upsert album");
    let album_id = alb["id"].as_i64().unwrap();

    // query_tracks always uses include_raw = false
    let tracks = db.query_tracks(&TrackQuery {
        album_id: Some(album_id),
        ..Default::default()
    });
    assert_eq!(tracks.len(), 2);

    let wav_row = tracks
        .iter()
        .find(|t| t["filename"] == "01_master.wav")
        .expect("wav row");
    assert!(wav_row.get("raw_result").is_none());
    assert_eq!(wav_row["format"].as_str(), Some("WAV"));
    assert_eq!(wav_row["is_float_pcm"].as_bool(), Some(true));
    assert_eq!(wav_row["bit_depth"].as_i64(), Some(32));

    let flac_row = tracks
        .iter()
        .find(|t| t["filename"] == "02_cd.flac")
        .expect("flac row");
    assert!(flac_row.get("raw_result").is_none());
    assert_eq!(flac_row["format"].as_str(), Some("FLAC"));
    assert_eq!(flac_row["is_float_pcm"].as_bool(), Some(false));

    // Also verify get_track(id, false) projects both fields cleanly.
    let wav_id = wav_row["id"].as_i64().unwrap();
    let light = db.get_track(wav_id, false).expect("get_track light");
    assert!(light.get("raw_result").is_none());
    assert_eq!(light["format"].as_str(), Some("WAV"));
    assert_eq!(light["is_float_pcm"].as_bool(), Some(true));
}
