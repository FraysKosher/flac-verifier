// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 FLAC VERIFIER Contributors
//! Integration tests for bit-level forensics, RFC 9639 32-bit decoding,
//! channel topologies, Vector 6 clipping, and hostile I/O resilience.

mod common;

use std::f64::consts::PI;

use flac_verifier_core::batch::run_batch_two_phase;
use flac_verifier_core::bits::classify_from_clip_stats;
use flac_verifier_core::flac_io::{
    classify_flac_io_error, detect_flac_wrapper_for_header, parse_flac_header_reader,
    parse_id3v2_total_bytes, stream_flac_blocks_reader_cancellable,
    stream_flac_planar_cancellable, verify_signature, FlacIoError, MAX_ID3V2_TAG_BYTES,
};
use flac_verifier_core::model::{ClipStats, LsbStatus, Md5Status};
use flac_verifier_core::spectral::SpectralMode;
use flac_verifier_core::spectrogram::{compute_spectrogram_grid_bytes, compute_spectrogram_grid_file};
use flac_verifier_core::{
    analyze_file_full, analyze_file_phase1, analyze_file_phase3a, analyze_flac_bytes,
};
use md5::{Digest, Md5};

use common::{
    corrupt_flac_mid_frame, encode_flac_f64, encode_flac_i32, gen_24bit_gain_comb_i32,
    gen_clean_stereo_program, gen_clipping_stereo_i32, gen_multichannel_51_active_center,
    minimal_valid_png_bytes, quantize_f64_to_i32, DeterministicRng, FlacEncodeOptions, StereoMode,
    TempTestDir,
};

#[test]
fn md5_match_mismatch_absent_and_metadata_blocks() {
    let sig = gen_clean_stereo_program(44100, 1.5, 101);

    // 1. Valid MD5 + Vorbis comments + embedded picture
    let mut opts_ok = FlacEncodeOptions::new(44100, 2, 16);
    opts_ok.vorbis_comments = vec![
        ("ARTIST".into(), "Reference Ensemble".into()),
        ("ALBUM".into(), "Lossless Test Suite".into()),
    ];
    opts_ok.pictures = vec![(3, "image/png".into(), minimal_valid_png_bytes())];
    let bytes_ok = encode_flac_f64(&sig, &opts_ok);
    let res_ok = analyze_flac_bytes(&bytes_ok, "01_match.flac", SpectralMode::Full, None);
    assert!(res_ok.get("error").is_none(), "unexpected error: {res_ok}");
    assert_eq!(res_ok["md5"]["estado"], "match");
    assert_eq!(res_ok["meta"]["sample_rate"], 44100);
    assert_eq!(res_ok["meta"]["bits_per_sample"], 16);
    assert_eq!(res_ok["meta"]["canales"], 2);
    assert_eq!(res_ok["meta"]["vendor"], "FLAC VERIFIER Test Encoder 1.0");

    // 2. Corrupted STREAMINFO MD5 must abort with integrity error and NO lossless verdict
    let mut opts_bad = FlacEncodeOptions::new(44100, 2, 16);
    opts_bad.corrupt_md5 = true;
    let bytes_bad = encode_flac_f64(&sig, &opts_bad);
    let res_bad = analyze_flac_bytes(&bytes_bad, "02_mismatch.flac", SpectralMode::Full, None);
    assert_eq!(res_bad["md5"]["estado"], "mismatch");
    assert!(
        res_bad.get("error").and_then(|v| v.as_str()).is_some(),
        "MD5 mismatch must emit an error"
    );
    assert!(
        res_bad.get("veredicto").is_none(),
        "MD5 mismatch must not issue a verdict"
    );

    // 3. Absent (all-zero) MD5 is reported as absent without aborting analysis
    let mut opts_absent = FlacEncodeOptions::new(44100, 2, 16);
    opts_absent.write_md5 = false;
    let bytes_absent = encode_flac_f64(&sig, &opts_absent);
    let res_absent = analyze_flac_bytes(&bytes_absent, "03_absent.flac", SpectralMode::Full, None);
    assert!(res_absent.get("error").is_none());
    assert_eq!(res_absent["md5"]["estado"], "absent");
}

#[test]
fn accuraterip_applies_only_to_red_book_and_tracks_sector_alignment() {
    let dir = TempTestDir::new("ar_cdda");

    // Exact CDDA sector multiple: 588 * 100 = 58_800 frames (~1.333 s at 44.1 kHz)
    let mut rng = DeterministicRng::new(202);
    let mut aligned_pcm = Vec::with_capacity(58_800 * 2);
    for _ in 0..58_800 * 2 {
        aligned_pcm.push((rng.next_f64_signed() * 20000.0) as i32);
    }
    let opts_cd = FlacEncodeOptions::new(44100, 2, 16);
    let p_aligned = dir.write_file("aligned.flac", &encode_flac_i32(&aligned_pcm, &opts_cd));
    let r1 = analyze_file_phase1(&p_aligned);
    let r2 = analyze_file_phase1(&p_aligned);
    assert!(r1.error.is_none());
    let ar1 = r1.accuraterip.as_ref().expect("accuraterip report");
    let ar2 = r2.accuraterip.as_ref().expect("accuraterip report");
    assert!(ar1.applies);
    assert_eq!(ar1.sector_aligned, Some(true));
    assert_eq!(ar1.v1, ar2.v1, "AccurateRip v1 must be deterministic");
    assert_eq!(ar1.v2, ar2.v2, "AccurateRip v2 must be deterministic");
    assert_eq!(ar1.v1.as_deref().map(str::len), Some(8));
    assert_eq!(ar1.v2.as_deref().map(str::len), Some(8));

    // Non-sector-aligned CDDA (58_800 + 13 frames)
    let mut unaligned_pcm = aligned_pcm;
    unaligned_pcm.extend(std::iter::repeat_n(1234i32, 13 * 2));
    let p_unaligned = dir.write_file("unaligned.flac", &encode_flac_i32(&unaligned_pcm, &opts_cd));
    let r_un = analyze_file_phase1(&p_unaligned);
    let ar_un = r_un.accuraterip.as_ref().expect("accuraterip report");
    assert!(ar_un.applies);
    assert_eq!(ar_un.sector_aligned, Some(false));

    // Non-Red-Book (24-bit / 48 kHz) must report `applies == false`
    let opts_hr = FlacEncodeOptions::new(48000, 2, 24);
    let p_hr = dir.write_file(
        "hr.flac",
        &encode_flac_f64(&gen_clean_stereo_program(48000, 1.0, 203), &opts_hr),
    );
    let r_hr = analyze_file_phase1(&p_hr);
    assert!(!r_hr.accuraterip.as_ref().unwrap().applies);
}

#[test]
fn dr_distinguishes_dynamic_program_from_brickwalled_tone() {
    let dir = TempTestDir::new("dr_meter");
    let opts = FlacEncodeOptions::new(44100, 2, 16);

    // Dynamic program (7 seconds so multiple 3-second DR windows exist)
    let dyn_sig = gen_clean_stereo_program(44100, 7.0, 303);
    let p_dyn = dir.write_file("dynamic.flac", &encode_flac_f64(&dyn_sig, &opts));
    let r_dyn = analyze_file_phase1(&p_dyn);
    let dr_dyn = r_dyn.dr.flatten().expect("dynamic DR value");

    // Constant-amplitude square-ish tone (very low DR ~ 0-3 dB)
    let n = 44100 * 7;
    let mut flat = Vec::with_capacity(n * 2);
    for i in 0..n {
        let s = if (i / 50) % 2 == 0 { 0.9 } else { -0.9 };
        flat.push(s);
        flat.push(s);
    }
    let p_flat = dir.write_file("flat.flac", &encode_flac_f64(&flat, &opts));
    let r_flat = analyze_file_phase1(&p_flat);
    let dr_flat = r_flat.dr.flatten().expect("flat DR value");

    assert!(
        dr_dyn > dr_flat + 4.0,
        "dynamic program DR ({dr_dyn}) must significantly exceed flat square wave DR ({dr_flat})"
    );
}

#[test]
fn lattice_detects_padded_16_in_24_dither_comb_and_24_in_32() {
    let dir = TempTestDir::new("lattice_bits");

    // 1. Exact 16-bit zero-padded into 24-bit
    let base = gen_clean_stereo_program(48000, 2.5, 401);
    let q16 = quantize_f64_to_i32(&base, 16);
    let padded_24: Vec<i32> = q16.iter().map(|&s| s << 8).collect();
    let opts24 = FlacEncodeOptions::new(48000, 2, 24);
    let p_pad = dir.write_file("padded16in24.flac", &encode_flac_i32(&padded_24, &opts24));
    let r_pad = analyze_file_phase1(&p_pad);
    let bdi_pad = r_pad.bdi.as_ref().unwrap();
    assert!(bdi_pad.applies);
    assert_eq!(bdi_pad.lsbs, Some(LsbStatus::Empty));
    let fb_pad = bdi_pad.forensic_bits.as_ref().unwrap();
    assert_eq!(fb_pad.is_padded_16_in_24, Some(true));
    assert_eq!(fb_pad.trailing_zeros_lsb, Some(8));

    // 2. 16-bit grid with +/-1 LSB boundary micro-dither in 24-bit
    let mut rng = DeterministicRng::new(402);
    let dithered_24: Vec<i32> = q16
        .iter()
        .map(|&s| {
            let jitter = (rng.next_u64() % 3) as i32 - 1; // -1, 0, +1
            (s << 8).saturating_add(jitter).clamp(-8_388_608, 8_388_607)
        })
        .collect();
    let p_dith = dir.write_file("dither16in24.flac", &encode_flac_i32(&dithered_24, &opts24));
    let r_dith = analyze_file_phase1(&p_dith);
    let fb_dith = r_dith.bdi.as_ref().unwrap().forensic_bits.as_ref().unwrap();
    assert_eq!(
        fb_dith.is_16bit_dither_in_24,
        Some(true),
        "boundary micro-dither on 16-bit grid must be flagged: {fb_dith:?}"
    );

    // 3. 16-bit audio with non-power-of-two gain factor inside 24-bit (quantization comb)
    let comb_24 = gen_24bit_gain_comb_i32(48000, 3.0, 0.73, 403);
    let p_comb = dir.write_file("comb24.flac", &encode_flac_i32(&comb_24, &opts24));
    let r_comb = analyze_file_phase1(&p_comb);
    let fb_comb = r_comb.bdi.as_ref().unwrap().forensic_bits.as_ref().unwrap();
    assert_eq!(
        fb_comb.is_24bit_scaled_comb,
        Some(true),
        "24-bit gain comb must be detected: {fb_comb:?}"
    );

    // 4. 24-bit zero-padded into RFC 9639 32-bit container
    let q24 = quantize_f64_to_i32(&base, 24);
    let padded_32: Vec<i32> = q24.iter().map(|&s| s << 8).collect();
    let opts32 = FlacEncodeOptions::new(48000, 2, 32);
    let p_32 = dir.write_file("padded24in32.flac", &encode_flac_i32(&padded_32, &opts32));
    let r_32 = analyze_file_phase1(&p_32);
    assert!(r_32.error.is_none(), "32-bit decode failed: {:?}", r_32.error);
    assert_eq!(r_32.md5.as_ref().unwrap().status, Md5Status::Match);
    let fb_32 = r_32.bdi.as_ref().unwrap().forensic_bits.as_ref().unwrap();
    assert!(fb_32.trailing_zeros_lsb.unwrap_or(0) >= 8);
}

#[test]
fn rfc9639_pcm32_decodes_independent_left_side_and_mid_side_33bit_side_channel() {
    // Include extreme opposite-polarity stereo samples so L - R genuinely requires 33 bits!
    let mut rng = DeterministicRng::new(501);
    let n_frames = 44100; // 1.0 s
    let mut pcm32 = Vec::with_capacity(n_frames * 2);
    for i in 0..n_frames {
        if i % 97 == 0 {
            // L = +2^31 - 1, R = -2^31 => L - R = 2^32 - 1 (requires full 33-bit signed side channel)
            pcm32.push(i32::MAX - 5);
            pcm32.push(i32::MIN + 5);
        } else if i % 97 == 1 {
            pcm32.push(i32::MIN + 7);
            pcm32.push(i32::MAX - 7);
        } else {
            let l = (rng.next_f64_signed() * 1.6e9) as i32;
            let r = (rng.next_f64_signed() * 1.6e9) as i32;
            pcm32.push(l);
            pcm32.push(r);
        }
    }

    for mode in [StereoMode::Independent, StereoMode::LeftSide, StereoMode::MidSide] {
        let mut opts = FlacEncodeOptions::new(44100, 2, 32);
        opts.stereo_mode = mode;
        opts.block_size = 4096;
        let flac = encode_flac_i32(&pcm32, &opts);
        let res = analyze_flac_bytes(&flac, "pcm32_test.flac", SpectralMode::Full, None);
        assert!(
            res.get("error").is_none(),
            "RFC 9639 32-bit {mode:?} failed: {res}"
        );
        assert_eq!(
            res["md5"]["estado"], "match",
            "32-bit {mode:?} MD5 mismatch proves sample corruption in 33-bit side decode"
        );
        assert_eq!(res["meta"]["bits_per_sample"], 32);
    }
}

#[test]
fn wasted_bits_per_sample_decodes_bit_exact() {
    let base = gen_clean_stereo_program(48000, 1.5, 601);
    // Clear bottom 4 bits so wasted_bits = 4 is valid on every subframe
    let ints: Vec<i32> = quantize_f64_to_i32(&base, 24)
        .into_iter()
        .map(|s| s & !0xF)
        .collect();
    let mut opts = FlacEncodeOptions::new(48000, 2, 24);
    opts.wasted_bits = 4;
    let bytes = encode_flac_i32(&ints, &opts);
    let res = analyze_flac_bytes(&bytes, "wasted4.flac", SpectralMode::Full, None);
    assert!(res.get("error").is_none(), "wasted_bits decode failed: {res}");
    assert_eq!(res["md5"]["estado"], "match");
}

#[test]
fn vector6_clipping_distinguishes_mastering_plateaus_from_isolated_peaks() {
    let dir = TempTestDir::new("vec6_clip");
    let opts = FlacEncodeOptions::new(44100, 2, 16);

    // Mastering limiter plateaus (runs of 8 full-scale samples)
    let lim = gen_clipping_stereo_i32(44100, 2.0, true, 701);
    let p_lim = dir.write_file("limiter.flac", &encode_flac_i32(&lim, &opts));
    let r_lim = analyze_file_phase1(&p_lim);
    let stats_lim = r_lim.clip_stats.unwrap();
    let cls_lim = classify_from_clip_stats(
        stats_lim,
        Some(22050.0),
        None,
        Some(22050.0),
        Some(10.0),
        false,
        false,
    );
    assert_eq!(
        cls_lim["clipping_mastering_limitador"], true,
        "8-sample plateaus must classify as mastering limiter: {stats_lim:?} -> {cls_lim:?}"
    );
    assert_eq!(cls_lim["clipping_reconstruccion_lossy"], false);

    // Isolated 1-sample Gibbs peaks (with codec/cutoff context so gentle_fullband_crests does not exempt)
    let iso = gen_clipping_stereo_i32(44100, 2.0, false, 702);
    let p_iso = dir.write_file("isolated.flac", &encode_flac_i32(&iso, &opts));
    let r_iso = analyze_file_phase1(&p_iso);
    let stats_iso = r_iso.clip_stats.unwrap();
    let cls_iso = classify_from_clip_stats(
        stats_iso,
        Some(16500.0),
        Some(16500.0),
        Some(22050.0),
        Some(45.0),
        true,
        false,
    );
    assert_eq!(
        cls_iso["clipping_reconstruccion_lossy"], true,
        "24 isolated 1-sample overshoots must flag lossy reconstruction clipping: {stats_iso:?} -> {cls_iso:?}"
    );
    assert_eq!(cls_iso["clipping_mastering_limitador"], false);

    // Sanity check on zero stats
    let cls_zero = classify_from_clip_stats(
        ClipStats::default(),
        None,
        None,
        None,
        None,
        false,
        false,
    );
    assert_eq!(cls_zero["clipping_reconstruccion_lossy"], false);
    assert_eq!(cls_zero["clipping_mastering_limitador"], false);
}

#[test]
fn channel_topologies_mono_dual_mono_antiphase_and_51_active_center() {
    // 1. Mono wideband
    let stereo = gen_clean_stereo_program(44100, 2.5, 801);
    let mono: Vec<f64> = stereo.iter().step_by(2).copied().collect();
    let bytes_mono = encode_flac_f64(&mono, &FlacEncodeOptions::new(44100, 1, 16));
    let res_mono = analyze_flac_bytes(&bytes_mono, "mono.flac", SpectralMode::Full, None);
    assert!(res_mono.get("error").is_none());
    assert_eq!(res_mono["meta"]["canales"], 1);
    assert_eq!(res_mono["veredicto"], "GENUINE LOSSLESS");

    // 2. Dual-mono (L == R)
    let mut dual_mono = Vec::with_capacity(mono.len() * 2);
    for &s in &mono {
        dual_mono.push(s);
        dual_mono.push(s);
    }
    let bytes_dm = encode_flac_f64(&dual_mono, &FlacEncodeOptions::new(44100, 2, 16));
    let res_dm = analyze_flac_bytes(&bytes_dm, "dual_mono.flac", SpectralMode::Full, None);
    assert!(res_dm.get("error").is_none());
    assert_eq!(res_dm["esp"]["es_dual_mono"], true);
    assert_eq!(res_dm["esp"]["sospecha_joint_stereo"], false);

    // 3. Anti-phase stereo (L = -R): M = (L + R)/2 is zero, engine must NOT collapse to silence
    let mut antiphase = Vec::with_capacity(mono.len() * 2);
    for &s in &mono {
        antiphase.push(s);
        antiphase.push(-s);
    }
    let bytes_ap = encode_flac_f64(&antiphase, &FlacEncodeOptions::new(44100, 2, 16));
    let res_ap = analyze_flac_bytes(&bytes_ap, "antiphase.flac", SpectralMode::Full, None);
    assert!(res_ap.get("error").is_none(), "anti-phase must not error: {res_ap}");
    assert!(res_ap["esp"]["techo_hz"].as_f64().unwrap_or(0.0) > 15000.0);

    // 4. 5.1 surround with silent L/R and active Center channel
    let ch51 = gen_multichannel_51_active_center(48000, 2.5, 802);
    let bytes_51 = encode_flac_f64(&ch51, &FlacEncodeOptions::new(48000, 6, 16));
    let res_51 = analyze_flac_bytes(&bytes_51, "surround_51.flac", SpectralMode::Full, None);
    assert!(res_51.get("error").is_none(), "5.1 must not fail: {res_51}");
    assert_eq!(res_51["meta"]["canales"], 6);
    assert!(
        res_51["esp"]["techo_hz"].as_f64().unwrap_or(0.0) > 18000.0,
        "5.1 active center must be analyzed, not silent L/R: {}",
        res_51["esp"]
    );
}

#[test]
fn hostile_inputs_id3v2_silence_corrupt_frames_and_unicode_paths_never_panic() {
    let dir = TempTestDir::new("hostile_io");

    // 1. Digital silence emits clean error and no verdict
    let silence = vec![0i32; 44100 * 2];
    let b_sil = encode_flac_i32(&silence, &FlacEncodeOptions::new(44100, 2, 16));
    let r_sil = analyze_flac_bytes(&b_sil, "silence.flac", SpectralMode::Full, None);
    assert!(r_sil["error"].as_str().unwrap().contains("digital silence"));
    assert!(r_sil.get("veredicto").is_none());

    // 2. 0-byte empty file
    let p_empty = dir.write_file("empty.flac", b"");
    let r_empty = analyze_file_full(&p_empty, SpectralMode::Full, None);
    assert!(r_empty.get("error").is_some());

    // 3. Truncated header ("fLaC" + 4 bytes)
    let p_trunc = dir.write_file("truncated.flac", b"fLaC\x80\x00\x00\x22");
    let r_trunc = analyze_file_full(&p_trunc, SpectralMode::Full, None);
    assert!(r_trunc.get("error").is_some());

    // 4. Mid-track corrupt frame (broken CRC-16)
    let clean = gen_clean_stereo_program(44100, 1.5, 901);
    let corrupt_bytes = corrupt_flac_mid_frame(encode_flac_f64(
        &clean,
        &FlacEncodeOptions::new(44100, 2, 16),
    ));
    let p_corrupt = dir.write_file("corrupt_mid.flac", &corrupt_bytes);
    let r_corrupt = analyze_file_full(&p_corrupt, SpectralMode::Full, None);
    assert!(
        r_corrupt.get("error").is_some(),
        "mid-frame corruption must return error, got: {r_corrupt}"
    );

    // 5. Crafted 16 MB truncated VORBIS_COMMENT metadata block (must fail cleanly without 16 MB alloc)
    let mut crafted = b"fLaC".to_vec();
    // Valid 34-byte STREAMINFO (not last)
    crafted.extend_from_slice(&[0x00, 0x00, 0x00, 0x22]);
    let mut si = [0u8; 34];
    let packed: u64 = (44100u64 << 44) | (1u64 << 41) | (15u64 << 36) | 44100u64;
    si[10..18].copy_from_slice(&packed.to_be_bytes());
    crafted.extend_from_slice(&si);
    // VORBIS_COMMENT (type 4, last=1) claiming 16_777_215 bytes (0xFFFFFF) with only 12 bytes present
    crafted.extend_from_slice(&[0x84, 0xFF, 0xFF, 0xFF, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    let r_crafted = analyze_flac_bytes(&crafted, "crafted_16mb.flac", SpectralMode::Full, None);
    assert!(r_crafted.get("error").is_some());

    // 6. ID3v2 prefix before `fLaC`: analysis skips non-standard wrapper cleanly
    //    without penalty, verifies MD5, surfaces wrapper note in `notes`, and
    //    metadata/picture readers skip the optional ID3v2 wrapper without panicking.
    let mut opts_id3 = FlacEncodeOptions::new(44100, 2, 16);
    opts_id3.id3v2_prefix = true;
    opts_id3.vorbis_comments = vec![("TITLE".into(), "ID3 Prefixed Song".into())];
    opts_id3.pictures = vec![(3, "image/png".into(), minimal_valid_png_bytes())];
    let b_id3 = encode_flac_f64(&clean, &opts_id3);
    assert!(b_id3.starts_with(b"ID3"));
    let p_id3 = dir.write_file("with_id3v2.flac", &b_id3);
    assert!(verify_signature(&p_id3));
    let r_id3 = analyze_file_full(&p_id3, SpectralMode::Full, None);
    assert!(
        r_id3.get("error").is_none(),
        "ID3v2-prefixed valid FLAC must decode cleanly: {r_id3}"
    );
    assert_eq!(r_id3["md5"]["estado"], "match");
    assert_eq!(r_id3["veredicto"], "GENUINE LOSSLESS");
    assert!(
        r_id3["notes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v.as_str().is_some_and(|s| s.contains("Non-standard FLAC wrapper detected") && s.contains("ID3v2 header"))),
        "wrapper note must surface in notes: {}",
        r_id3["notes"]
    );
    let tags_id3 = flac_verifier_core::flac_io::read_flac_vorbis_tags(&p_id3)
        .expect("Vorbis tag reader must skip optional ID3v2 prefix");
    assert_eq!(tags_id3.title, "ID3 Prefixed Song");
    let pics_id3 = flac_verifier_core::flac_io::read_flac_pictures(&p_id3, 1024 * 1024);
    assert_eq!(pics_id3.len(), 1);

    // 7. Unicode + spaces in directory and filename
    let p_uni = dir.write_file(
        "Álbum 日本語 (Live 2026)/01 - Café Кириллица Track.flac",
        &encode_flac_f64(&clean, &FlacEncodeOptions::new(44100, 2, 16)),
    );
    let r_uni = analyze_file_full(&p_uni, SpectralMode::Full, None);
    assert!(r_uni.get("error").is_none(), "Unicode path failed: {r_uni}");
    assert_eq!(r_uni["veredicto"], "GENUINE LOSSLESS");

    // 8. Pure stationary 1 kHz sine tone must not panic or crash
    let n = 44100 * 2;
    let mut sine = Vec::with_capacity(n * 2);
    for i in 0..n {
        let s = 0.5 * (2.0 * PI * 1000.0 * (i as f64) / 44100.0).sin();
        sine.push(s);
        sine.push(s);
    }
    let b_sine = encode_flac_f64(&sine, &FlacEncodeOptions::new(44100, 2, 16));
    let r_sine = analyze_flac_bytes(&b_sine, "pure_1khz.flac", SpectralMode::Full, None);
    assert!(r_sine.get("error").is_none());
    assert!(r_sine.get("veredicto").is_some());
}

fn crc8_test(data: &[u8]) -> u8 {
    let mut crc = 0u8;
    for &b in data {
        crc ^= b;
        for _ in 0..8 {
            crc = if (crc & 0x80) != 0 {
                (crc << 1) ^ 0x07
            } else {
                crc << 1
            };
        }
    }
    crc
}

fn crc16_test(data: &[u8]) -> u16 {
    let mut crc = 0u16;
    for &b in data {
        crc ^= (b as u16) << 8;
        for _ in 0..8 {
            crc = if (crc & 0x8000) != 0 {
                (crc << 1) ^ 0x8005
            } else {
                crc << 1
            };
        }
    }
    crc
}

struct TestBitWriter {
    out: Vec<u8>,
    acc: u64,
    bits: u32,
}

impl TestBitWriter {
    fn new() -> Self {
        Self {
            out: Vec::new(),
            acc: 0,
            bits: 0,
        }
    }

    fn write_bits(&mut self, val: u64, n: u32) {
        if n == 0 {
            return;
        }
        if n > 32 {
            self.write_bits(val >> 32, n - 32);
            self.write_bits(val & 0xFFFF_FFFF, 32);
            return;
        }
        let mask = if n == 32 { 0xFFFF_FFFF } else { (1u64 << n) - 1 };
        self.acc = (self.acc << n) | (val & mask);
        self.bits += n;
        while self.bits >= 8 {
            self.bits -= 8;
            self.out.push(((self.acc >> self.bits) & 0xFF) as u8);
        }
    }

    fn write_signed(&mut self, val: i64, n: u32) {
        let mask = if n == 64 { !0u64 } else { (1u64 << n) - 1 };
        self.write_bits((val as u64) & mask, n);
    }

    fn write_unary_zeros(&mut self, mut zeros: u64) {
        while zeros >= 32 {
            self.write_bits(0, 32);
            zeros -= 32;
        }
        if zeros > 0 {
            self.write_bits(0, zeros as u32);
        }
        self.write_bits(1, 1);
    }

    fn write_rice(&mut self, signed: i64, k: u32) {
        let u: u64 = if signed >= 0 {
            (signed as u64) << 1
        } else {
            (((-signed - 1) as u64) << 1) | 1
        };
        self.write_unary_zeros(u >> k);
        if k > 0 {
            self.write_bits(u & ((1u64 << k) - 1), k);
        }
    }

    fn align_zero(&mut self) {
        if self.bits > 0 {
            let pad = 8 - self.bits;
            self.write_bits(0, pad);
        }
    }
}

fn encode_mono_16_fixed1_frame(
    frame_no: u8,
    samples: &[i16],
    use_rice_escape: bool,
) -> Vec<u8> {
    let bs = samples.len();
    let mut bw = TestBitWriter::new();
    bw.write_bits(0x3FFE, 14);
    bw.write_bits(0, 1); // reserved
    bw.write_bits(0, 1); // fixed blocksize
    bw.write_bits(7, 4); // 16-bit explicit block_size - 1
    bw.write_bits(9, 4); // 44100 Hz
    bw.write_bits(0, 4); // mono
    bw.write_bits(4, 3); // 16-bit
    bw.write_bits(0, 1); // reserved
    bw.write_bits(frame_no as u64, 8);
    bw.write_bits((bs - 1) as u64, 16);
    let crc8 = crc8_test(&bw.out);
    bw.write_bits(crc8 as u64, 8);

    // Subframe: 0 pad, stype = 9 (FIXED order 1), 0 wasted
    bw.write_bits(0, 1);
    bw.write_bits(9, 6);
    bw.write_bits(0, 1);
    bw.write_signed(samples[0] as i64, 16);

    bw.write_bits(0, 2); // Rice method 0
    bw.write_bits(0, 4); // partition_order = 0
    if use_rice_escape {
        bw.write_bits(15, 4); // escape code
        bw.write_bits(16, 5); // 16-bit raw signed residuals
        for i in 1..bs {
            let res = (samples[i] as i64) - (samples[i - 1] as i64);
            bw.write_signed(res, 16);
        }
    } else {
        bw.write_bits(6, 4); // Rice k = 6
        for i in 1..bs {
            let res = (samples[i] as i64) - (samples[i - 1] as i64);
            bw.write_rice(res, 6);
        }
    }

    bw.align_zero();
    let crc16 = crc16_test(&bw.out);
    bw.out.push((crc16 >> 8) as u8);
    bw.out.push((crc16 & 0xFF) as u8);
    bw.out
}

#[test]
fn id3v2_with_footer_and_id3v1_trailer_decode_identically_and_ignore_tag_inside_small_metadata() {
    // 1. Validate ID3v2 header parser edge cases (footer flag, syncsafe bits, 64 MiB cap)
    assert_eq!(
        parse_id3v2_total_bytes(b"ID3\x04\x00\x10\x00\x00\x00\x20"),
        Some(10 + 32 + 10)
    );
    assert_eq!(
        parse_id3v2_total_bytes(b"ID3\x03\x00\x00\x00\x00\x00\x20"),
        Some(10 + 32)
    );
    assert_eq!(parse_id3v2_total_bytes(b"ID3\x04\x00\x00\x80\x00\x00\x00"), None);
    assert_eq!(parse_id3v2_total_bytes(b"ID3\xFF\x00\x00\x00\x00\x00\x00"), None);
    assert_eq!(
        parse_id3v2_total_bytes(b"ID3\x04\x00\x10\x7F\x7F\x7F\x7F"),
        None,
        "ID3v2 exceeding MAX_ID3V2_TAG_BYTES ({MAX_ID3V2_TAG_BYTES}) must reject"
    );

    // 2. Clean reference FLAC vs ID3v2.4 (with 10-byte footer) + trailing 128-byte ID3v1
    let dir = TempTestDir::new("id3v2_footer_id3v1");
    let clean_sig = gen_clean_stereo_program(44100, 1.5, 1101);
    let clean_flac = encode_flac_f64(&clean_sig, &FlacEncodeOptions::new(44100, 2, 16));
    let ref_res = analyze_flac_bytes(&clean_flac, "ref.flac", SpectralMode::Full, None);
    assert!(ref_res.get("error").is_none());
    let ref_grid = compute_spectrogram_grid_bytes(&clean_flac, 64, 32).unwrap();

    let mut wrapped = Vec::new();
    // ID3v2.4 header with flags = 0x10 (footer present), payload = 32 bytes -> total 52 bytes
    wrapped.extend_from_slice(b"ID3\x04\x00\x10\x00\x00\x00\x20");
    wrapped.extend_from_slice(&[0x55u8; 32]);
    wrapped.extend_from_slice(b"3DI\x04\x00\x10\x00\x00\x00\x20");
    wrapped.extend_from_slice(&clean_flac);
    let mut id3v1 = [0u8; 128];
    id3v1[0..3].copy_from_slice(b"TAG");
    id3v1[3..8].copy_from_slice(b"Title");
    wrapped.extend_from_slice(&id3v1);

    let p_wrapped = dir.write_file("wrapped.flac", &wrapped);
    assert!(verify_signature(&p_wrapped));

    let r_phase3a = analyze_file_phase3a(&p_wrapped, SpectralMode::Full, None);
    assert!(r_phase3a.get("error").is_none(), "phase3a failed: {r_phase3a}");
    assert_eq!(r_phase3a["md5"]["estado"], "match");

    let r_full = analyze_file_full(&p_wrapped, SpectralMode::Full, None);
    assert!(r_full.get("error").is_none(), "full failed: {r_full}");
    assert_eq!(r_full["veredicto"], ref_res["veredicto"]);
    assert_eq!(r_full["score"], ref_res["score"]);
    assert_eq!(r_full["md5"], ref_res["md5"]);
    assert_eq!(r_full["esp"], ref_res["esp"]);
    let expected_note = "Non-standard FLAC wrapper detected (ID3v2 header 52 bytes + trailing 128-byte ID3v1 tag): metadata wrapper skipped, audio stream analyzed without penalty.";
    assert!(
        r_full["notes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v.as_str() == Some(expected_note)),
        "expected combined wrapper note in file analysis: {}",
        r_full["notes"]
    );

    let r_bytes = analyze_flac_bytes(&wrapped, "wrapped.flac", SpectralMode::Full, None);
    assert!(r_bytes.get("error").is_none(), "bytes failed: {r_bytes}");
    assert_eq!(r_bytes["veredicto"], ref_res["veredicto"]);
    assert_eq!(r_bytes["score"], ref_res["score"]);
    assert_eq!(r_bytes["md5"], ref_res["md5"]);
    assert_eq!(r_bytes["esp"], ref_res["esp"]);
    assert!(
        r_bytes["notes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v.as_str() == Some(expected_note)),
        "expected combined wrapper note in bytes analysis: {}",
        r_bytes["notes"]
    );

    let wrapped_grid = compute_spectrogram_grid_file(&p_wrapped, 64, 32, None)
        .unwrap()
        .unwrap();
    assert_eq!(wrapped_grid.grid_bytes, ref_grid.grid_bytes);

    // 3. Small (<128 B audio) FLAC containing "TAG" inside metadata/padding MUST NOT be truncated.
    let small_samples: Vec<i16> = (0..16).map(|i| (i * 120) as i16).collect();
    let frame_bytes = encode_mono_16_fixed1_frame(0, &small_samples, false);
    assert!(frame_bytes.len() < 128, "frame must be < 128 B for test");
    let mut small_md5 = Md5::new();
    for &s in &small_samples {
        small_md5.update(s.to_le_bytes());
    }
    let small_md5_bytes: [u8; 16] = small_md5.finalize().into();

    let mut small_flac = Vec::new();
    small_flac.extend_from_slice(b"fLaC");
    small_flac.push(0x00); // STREAMINFO, not last
    small_flac.extend_from_slice(&34u32.to_be_bytes()[1..4]);
    let mut si = [0u8; 34];
    si[0..2].copy_from_slice(&16u16.to_be_bytes());
    si[2..4].copy_from_slice(&16u16.to_be_bytes());
    let packed = (44100u64 << 44) | (15u64 << 36) | 16u64;
    si[10..18].copy_from_slice(&packed.to_be_bytes());
    si[18..34].copy_from_slice(&small_md5_bytes);
    small_flac.extend_from_slice(&si);

    // PADDING block (type 1, is_last = true) of 160 bytes containing "TAG" placed right at file_len - 128
    let mut pad = vec![0u8; 160];
    let audio_len = frame_bytes.len();
    let tag_pos_in_pad = pad.len() - (128 - audio_len);
    pad[tag_pos_in_pad..tag_pos_in_pad + 3].copy_from_slice(b"TAG");
    small_flac.push(0x81); // last block, PADDING
    small_flac.extend_from_slice(&(pad.len() as u32).to_be_bytes()[1..4]);
    small_flac.extend_from_slice(&pad);
    small_flac.extend_from_slice(&frame_bytes);

    let mut hdr_cur = std::io::Cursor::new(&small_flac);
    let parsed_small = parse_flac_header_reader(&mut hdr_cur).unwrap();
    let wrapper_small =
        detect_flac_wrapper_for_header(&mut std::io::Cursor::new(&small_flac), &parsed_small)
            .unwrap();
    assert_eq!(wrapper_small.id3v1_bytes, 0);
    assert_eq!(wrapper_small.stream_end_offset, small_flac.len() as u64);

    let mut decoded_small = Vec::new();
    let n_small = stream_flac_planar_cancellable(
        std::io::Cursor::new(&small_flac),
        &parsed_small,
        None,
        |ch, nf, _| decoded_small.extend_from_slice(&ch[0][..nf]),
    )
    .unwrap();
    assert_eq!(n_small, 16);
    assert_eq!(
        decoded_small,
        small_samples.iter().map(|&s| s as i32).collect::<Vec<_>>()
    );
}

#[test]
fn mid_stream_claxon_unsupported_rice_escape_hands_off_cleanly_and_exposes_real_corruption() {
    // Frame 0: 4096 samples (standard Rice -> claxon decodes cleanly)
    // Frame 1: 512 samples (Rice escape -> claxon returns Error::Unsupported, triggers RFC 9639 handoff)
    // Frame 2: 512 samples (standard Rice -> decoded by RFC 9639 after handoff)
    let mut all_samples: Vec<i16> = Vec::with_capacity(5120);
    for i in 0..5120usize {
        let v = (12000.0 * (2.0 * PI * 440.0 * (i as f64) / 44100.0).sin()).round() as i16;
        all_samples.push(v);
    }
    let f0 = encode_mono_16_fixed1_frame(0, &all_samples[0..4096], false);
    let f1 = encode_mono_16_fixed1_frame(1, &all_samples[4096..4608], true);
    let f2 = encode_mono_16_fixed1_frame(2, &all_samples[4608..5120], false);

    let mut hasher = Md5::new();
    for &s in &all_samples {
        hasher.update(s.to_le_bytes());
    }
    let md5_bytes: [u8; 16] = hasher.finalize().into();

    let mut flac = Vec::new();
    flac.extend_from_slice(b"fLaC");
    flac.push(0x80); // STREAMINFO, last
    flac.extend_from_slice(&34u32.to_be_bytes()[1..4]);
    let mut si = [0u8; 34];
    si[0..2].copy_from_slice(&512u16.to_be_bytes());
    si[2..4].copy_from_slice(&4096u16.to_be_bytes());
    let packed = (44100u64 << 44) | (15u64 << 36) | 5120u64;
    si[10..18].copy_from_slice(&packed.to_be_bytes());
    si[18..34].copy_from_slice(&md5_bytes);
    flac.extend_from_slice(&si);
    let f0_len = f0.len();
    let f1_len = f1.len();
    let f2_start = flac.len() + f0_len + f1_len;
    flac.extend_from_slice(&f0);
    flac.extend_from_slice(&f1);
    flac.extend_from_slice(&f2);

    // Verify `claxon` itself hits `Unsupported` mid-stream after decoding Frame 0
    {
        let mut r = claxon::FlacReader::new(std::io::Cursor::new(&flac)).unwrap();
        let mut blocks = r.blocks();
        let b0 = blocks.read_next_or_eof(Vec::new()).unwrap().unwrap();
        assert_eq!(b0.duration(), 4096);
        match blocks.read_next_or_eof(b0.into_buffer()) {
            Err(err) => assert!(matches!(err, claxon::Error::Unsupported(_))),
            Ok(_) => panic!("expected claxon::Error::Unsupported on Rice escape frame"),
        }
    }

    // 1. Planar and interleaved streams decode all 5120 samples with ZERO double-counting
    let header = parse_flac_header_reader(&mut std::io::Cursor::new(&flac)).unwrap();
    let expected_i32: Vec<i32> = all_samples.iter().map(|&s| s as i32).collect();

    let mut planar_out = Vec::new();
    let mut expected_off = 0u64;
    let n_planar = stream_flac_planar_cancellable(
        std::io::Cursor::new(&flac),
        &header,
        None,
        |ch, nf, off| {
            assert_eq!(off, expected_off);
            expected_off += nf as u64;
            planar_out.extend_from_slice(&ch[0][..nf]);
        },
    )
    .unwrap();
    assert_eq!(n_planar, 5120);
    assert_eq!(planar_out, expected_i32);

    let mut blocks_out = Vec::new();
    let n_blocks = stream_flac_blocks_reader_cancellable(
        std::io::Cursor::new(&flac),
        &header,
        None,
        |slab, nf, off| {
            assert_eq!(off, 0);
            assert_eq!(nf, 5120);
            blocks_out.extend_from_slice(slab);
        },
    )
    .unwrap();
    assert_eq!(n_blocks, 5120);
    assert_eq!(blocks_out, expected_i32);

    let res_ok = analyze_flac_bytes(&flac, "rice_escape_valid.flac", SpectralMode::Full, None);
    assert!(res_ok.get("error").is_none(), "valid Rice-escape FLAC failed: {res_ok}");
    assert_eq!(res_ok["md5"]["estado"], "match");

    // 2. Corrupt frame 2 after the Rice escape frame -> real corruption must surface (not Unsupported)
    let mut corrupt_after_escape = flac.clone();
    let last_idx = corrupt_after_escape.len() - 1;
    assert!(last_idx > f2_start);
    corrupt_after_escape[last_idx] ^= 0xFF;
    let res_corrupt = analyze_flac_bytes(
        &corrupt_after_escape,
        "rice_escape_then_corrupt.flac",
        SpectralMode::Full,
        None,
    );
    let err_str = res_corrupt["error"].as_str().unwrap();
    assert!(
        err_str.contains("corrupt FLAC bitstream"),
        "expected corrupt bitstream classification, got: {err_str}"
    );
    assert!(
        !err_str.contains("unencoded binary is not yet implemented"),
        "must not mask real corruption with Unsupported: {err_str}"
    );
}

#[test]
fn corrupt_and_truncated_flac_streams_classify_clearly_across_file_bytes_and_batch() {
    let dir = TempTestDir::new("error_classification");
    let clean = gen_clean_stereo_program(44100, 1.5, 1201);
    let flac_ok = encode_flac_f64(&clean, &FlacEncodeOptions::new(44100, 2, 16));

    // 1. Corrupt frame CRC -> `corrupt FLAC bitstream`
    let corrupt_bytes = corrupt_flac_mid_frame(flac_ok.clone());
    let p_corrupt = dir.write_file("01_corrupt.flac", &corrupt_bytes);
    let r_corrupt_bytes = analyze_flac_bytes(&corrupt_bytes, "01_corrupt.flac", SpectralMode::Full, None);
    let r_corrupt_p3a = analyze_file_phase3a(&p_corrupt, SpectralMode::Full, None);
    assert!(r_corrupt_bytes["error"].as_str().unwrap().contains("corrupt FLAC bitstream"));
    assert!(r_corrupt_p3a["error"].as_str().unwrap().contains("corrupt FLAC bitstream"));

    // 2. Truncated mid-frame (claxon UnexpectedEof) -> `truncated FLAC stream`
    let trunc_bytes = flac_ok[..flac_ok.len() - 500].to_vec();
    let p_trunc = dir.write_file("02_trunc.flac", &trunc_bytes);
    let r_trunc_bytes = analyze_flac_bytes(&trunc_bytes, "02_trunc.flac", SpectralMode::Full, None);
    let r_trunc_p3a = analyze_file_phase3a(&p_trunc, SpectralMode::Full, None);
    assert!(
        r_trunc_bytes["error"].as_str().unwrap().contains("truncated FLAC stream"),
        "got: {}",
        r_trunc_bytes["error"]
    );
    assert!(
        r_trunc_p3a["error"].as_str().unwrap().contains("truncated FLAC stream"),
        "got: {}",
        r_trunc_p3a["error"]
    );

    // 3. FlacBitReader EOF strings + TruncatedStream classification
    assert!(classify_flac_io_error(&FlacIoError::Decode("truncated frame sync header".into()))
        .contains("truncated FLAC stream"));
    assert!(classify_flac_io_error(&FlacIoError::Decode("unexpected EOF in FLAC bitstream".into()))
        .contains("truncated FLAC stream"));
    assert!(classify_flac_io_error(&FlacIoError::Decode("unexpected EOF in unary code".into()))
        .contains("truncated FLAC stream"));
    assert!(classify_flac_io_error(&FlacIoError::TruncatedStream {
        decoded: 4096,
        declared: 8192,
    })
    .contains("truncated FLAC stream"));

    // 4. Batch propagation preserves clear classifications
    let summary = run_batch_two_phase(
        &[p_corrupt, p_trunc],
        SpectralMode::Full,
        None,
        1,
        false,
        |_, _, _| {},
        |_| {},
    );
    assert_eq!(summary.results.len(), 2);
    assert!(summary.results[0]["error"]
        .as_str()
        .unwrap()
        .contains("corrupt FLAC bitstream"));
    assert!(summary.results[1]["error"]
        .as_str()
        .unwrap()
        .contains("truncated FLAC stream"));
}

fn assert_no_nested_parens(msg: &str) {
    assert!(
        !msg.contains("((") && !msg.contains("))"),
        "error message must not contain double parentheses: {msg:?}"
    );
    let mut depth = 0i32;
    for ch in msg.chars() {
        match ch {
            '(' => {
                depth += 1;
                assert!(
                    depth <= 1,
                    "parenthesis nesting depth exceeded 1 ({depth}) in: {msg:?}"
                );
            }
            ')' => {
                depth -= 1;
                assert!(
                    depth >= 0,
                    "unmatched closing parenthesis in: {msg:?}"
                );
            }
            _ => {}
        }
    }
    assert_eq!(depth, 0, "unclosed parenthesis in: {msg:?}");
}

#[test]
fn decode_and_metadata_error_messages_never_nest_parentheses() {
    // 1. Direct classify_flac_io_error formatting, including inner messages that
    //    already contain single-level parentheses (e.g. `lost FLAC frame sync (got 0x1234)`).
    let cases = [
        (
            FlacIoError::Decode("lost FLAC frame sync (got 0x1234)".into()),
            "corrupt FLAC bitstream: ",
        ),
        (
            FlacIoError::Decode("unexpected EOF in FLAC bitstream (frame 3)".into()),
            "truncated FLAC stream: ",
        ),
        (
            FlacIoError::TruncatedStream {
                decoded: 4096,
                declared: 8192,
            },
            "truncated FLAC stream: ",
        ),
        (
            FlacIoError::Io(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "unexpected eof (partial read)",
            )),
            "truncated FLAC stream: ",
        ),
        (
            FlacIoError::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "stream failure (os error 22)",
            )),
            "I/O error: ",
        ),
    ];

    for (err, expected_prefix) in cases {
        let formatted = classify_flac_io_error(&err);
        assert!(
            formatted.starts_with(expected_prefix),
            "expected prefix {expected_prefix:?}, got: {formatted:?}"
        );
        assert_no_nested_parens(&formatted);
    }

    // 2. End-to-end decode, metadata, and spectrogram errors from hostile FLAC inputs.
    let dir = TempTestDir::new("no_nested_parens");
    let clean = gen_clean_stereo_program(44100, 1.5, 1301);
    let flac_ok = encode_flac_f64(&clean, &FlacEncodeOptions::new(44100, 2, 16));
    let corrupt_bytes = corrupt_flac_mid_frame(flac_ok.clone());
    let trunc_bytes = flac_ok[..flac_ok.len() - 500].to_vec();
    let bad_meta = b"fLaC\x80\x00\x00\x22";

    let p_corrupt = dir.write_file("corrupt.flac", &corrupt_bytes);
    let p_trunc = dir.write_file("trunc.flac", &trunc_bytes);
    let p_bad_meta = dir.write_file("bad_meta.flac", bad_meta);
    let p_empty = dir.write_file("empty.flac", b"");

    let mut observed_errors = Vec::new();
    for (bytes, name) in [
        (&corrupt_bytes[..], "corrupt.flac"),
        (&trunc_bytes[..], "trunc.flac"),
        (&bad_meta[..], "bad_meta.flac"),
        (&b""[..], "empty.flac"),
    ] {
        let res = analyze_flac_bytes(bytes, name, SpectralMode::Full, None);
        if let Some(msg) = res["error"].as_str() {
            observed_errors.push(msg.to_string());
        }
        if let Err(msg) = compute_spectrogram_grid_bytes(bytes, 64, 32) {
            observed_errors.push(msg);
        }
    }

    for path in [&p_corrupt, &p_trunc, &p_bad_meta, &p_empty] {
        if let Some(msg) = analyze_file_phase1(path).error {
            observed_errors.push(msg);
        }
        if let Some(msg) = analyze_file_phase3a(path, SpectralMode::Full, None)["error"].as_str() {
            observed_errors.push(msg.to_string());
        }
        if let Some(msg) = analyze_file_full(path, SpectralMode::Full, None)["error"].as_str() {
            observed_errors.push(msg.to_string());
        }
        if let Err(msg) = compute_spectrogram_grid_file(path, 64, 32, None) {
            observed_errors.push(msg);
        }
    }

    assert!(
        observed_errors
            .iter()
            .any(|m| m.starts_with("Could not decode the audio: ") && m.contains("corrupt FLAC bitstream: ")),
        "expected decode error with corrupt FLAC bitstream classification in {observed_errors:?}"
    );
    assert!(
        observed_errors
            .iter()
            .any(|m| m.starts_with("Could not decode the audio: ") && m.contains("truncated FLAC stream: ")),
        "expected decode error with truncated FLAC stream classification in {observed_errors:?}"
    );
    assert!(
        observed_errors
            .iter()
            .any(|m| m.starts_with("Could not read FLAC metadata: ")),
        "expected metadata error in {observed_errors:?}"
    );

    for msg in &observed_errors {
        assert_no_nested_parens(msg);
    }
}
