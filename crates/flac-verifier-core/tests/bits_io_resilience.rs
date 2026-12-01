// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 FLAC VERIFIER Contributors
//! Integration tests for bit-level forensics, RFC 9639 32-bit decoding,
//! channel topologies, Vector 6 clipping, and hostile I/O resilience.

mod common;

use std::f64::consts::PI;

use flac_verifier_core::bits::classify_from_clip_stats;
use flac_verifier_core::model::{ClipStats, LsbStatus, Md5Status};
use flac_verifier_core::spectral::SpectralMode;
use flac_verifier_core::{analyze_file_full, analyze_file_phase1, analyze_flac_bytes};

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

    // 6. ID3v2 prefix before `fLaC`: analysis rejects non-standard header cleanly
    //    (matching Python `verify_signature` == b"fLaC"), while metadata/picture readers
    //    skip the optional ID3v2 wrapper without panicking.
    let mut opts_id3 = FlacEncodeOptions::new(44100, 2, 16);
    opts_id3.id3v2_prefix = true;
    opts_id3.vorbis_comments = vec![("TITLE".into(), "ID3 Prefixed Song".into())];
    opts_id3.pictures = vec![(3, "image/png".into(), minimal_valid_png_bytes())];
    let b_id3 = encode_flac_f64(&clean, &opts_id3);
    assert!(b_id3.starts_with(b"ID3"));
    let p_id3 = dir.write_file("with_id3v2.flac", &b_id3);
    let r_id3 = analyze_file_full(&p_id3, SpectralMode::Full, None);
    assert!(
        r_id3.get("error").and_then(|v| v.as_str()).is_some(),
        "ID3v2-prefixed FLAC must fail signature check cleanly like Python: {r_id3}"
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
