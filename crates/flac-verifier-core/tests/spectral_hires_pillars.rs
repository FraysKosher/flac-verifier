// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 FLAC VERIFIER Contributors
//! Integration tests for spectral analysis, Hi-Res / DSD morphology,
//! quiet 24-bit floor auditing, Forensic Pillars 2-4, pre-echo/MGD,
//! and deterministic golden snapshots.

mod common;

use std::f64::consts::PI;

use flac_verifier_core::pillars::{
    detect_neural_vocoder_artifacts, detect_sbr_qmf_replication, detect_spectral_folding_2d,
};
use flac_verifier_core::spectral::SpectralMode;
use flac_verifier_core::{analyze_file_full, analyze_flac_bytes};

use common::{
    encode_flac_f64, gen_clean_stereo_program, gen_dsd_noise_shaped_stereo,
    gen_encodec_48k_comb_1200_stereo, gen_quiet_24bit_floor_stereo, lowpass_brickwall_interleaved,
    DeterministicRng, FlacEncodeOptions, TempTestDir,
};

fn split_mono_blocks(mono: &[f32], block_len: usize) -> Vec<Vec<f32>> {
    let mut blocks = Vec::new();
    let mut offset = 0usize;
    while offset + block_len <= mono.len() {
        blocks.push(mono[offset..offset + block_len].to_vec());
        offset += block_len;
    }
    blocks
}

#[test]
fn cutoff_detection_clean_cd_vs_16khz_brickwall_and_ntsc_spike_stripping() {
    let sr = 44100u32;
    let clean = gen_clean_stereo_program(sr, 4.0, 1101);
    let opts = FlacEncodeOptions::new(sr, 2, 16);

    // 1. Clean wideband CD -> no_cutoff, GENUINE LOSSLESS
    let res_clean = analyze_flac_bytes(&encode_flac_f64(&clean, &opts), "clean.flac", SpectralMode::Full, None);
    assert_eq!(res_clean["esp"]["clase_corte"], "no_cutoff");
    assert_eq!(res_clean["veredicto"], "GENUINE LOSSLESS");

    // 2. Sharp 15.5 kHz brickwall lowpass -> far_cutoff detected
    let cut15 = lowpass_brickwall_interleaved(&clean, 2, sr, 15500.0, 128);
    let res_cut = analyze_flac_bytes(&encode_flac_f64(&cut15, &opts), "cut15k.flac", SpectralMode::Full, None);
    assert_eq!(res_cut["esp"]["clase_corte"], "far_cutoff");
    assert_eq!(res_cut["esp"]["corte_artificial"], true);
    let fc = res_cut["esp"]["frecuencia_corte"].as_f64().unwrap();
    assert!((14500.0..=16500.0).contains(&fc), "expected cutoff ~15.5 kHz, got {fc}");
    assert_ne!(res_cut["veredicto"], "GENUINE LOSSLESS");

    // 3. Isolated narrowband NTSC 15,734 Hz CRT spike on top of a 14 kHz brickwall
    //    must NOT hide the underlying 14 kHz cutoff
    let mut cut14_ntsc = lowpass_brickwall_interleaved(&clean, 2, sr, 14000.0, 128);
    let n_frames = cut14_ntsc.len() / 2;
    for i in 0..n_frames {
        let spike = 0.015 * (2.0 * PI * 15734.26 * (i as f64) / (sr as f64)).sin();
        cut14_ntsc[2 * i] = (cut14_ntsc[2 * i] + spike).clamp(-0.95, 0.95);
        cut14_ntsc[2 * i + 1] = (cut14_ntsc[2 * i + 1] + spike).clamp(-0.95, 0.95);
    }
    let res_ntsc = analyze_flac_bytes(&encode_flac_f64(&cut14_ntsc, &opts), "ntsc_spike.flac", SpectralMode::Full, None);
    assert_eq!(
        res_ntsc["esp"]["clase_corte"], "far_cutoff",
        "isolated NTSC line spike must not mask underlying 14 kHz cutoff: {}",
        res_ntsc["esp"]
    );
}

#[test]
fn hires_96k_genuine_vs_22k_and_24k_brickwall_upscales_and_dsd_transfer() {
    let sr = 96000u32;
    let opts = FlacEncodeOptions::new(sr, 2, 24);

    // 1. Genuine 24/96 fullband ultrasonic program
    let clean96 = gen_clean_stereo_program(sr, 3.0, 1201);
    let res_hr = analyze_flac_bytes(&encode_flac_f64(&clean96, &opts), "genuine_96k.flac", SpectralMode::Full, None);
    assert_eq!(res_hr["veredicto"], "GENUINE LOSSLESS");
    assert_eq!(res_hr["esp"]["muro_brickwall_nyquist"], false);
    assert!(res_hr["esp"]["techo_hz"].as_f64().unwrap() > 35000.0);

    // 2. Upscaled CD (sharp 21.8 kHz brickwall inside 96 kHz container)
    let up22 = lowpass_brickwall_interleaved(&clean96, 2, sr, 21800.0, 160);
    let res_up22 = analyze_flac_bytes(&encode_flac_f64(&up22, &opts), "upscale_44k_in_96k.flac", SpectralMode::Full, None);
    assert_eq!(
        res_up22["esp"]["muro_brickwall_nyquist"], true,
        "22.05 kHz brickwall in 96 kHz must be detected: {}",
        res_up22["esp"]
    );
    assert_eq!(res_up22["veredicto"], "PROBABLE UPSCALE");

    // 3. Upscaled DAT (sharp 23.8 kHz brickwall inside 96 kHz container)
    let up24 = lowpass_brickwall_interleaved(&clean96, 2, sr, 23800.0, 160);
    let res_up24 = analyze_flac_bytes(&encode_flac_f64(&up24, &opts), "upscale_48k_in_96k.flac", SpectralMode::Full, None);
    assert_eq!(
        res_up24["esp"]["muro_brickwall_nyquist"], true,
        "24 kHz brickwall in 96 kHz must be detected: {}",
        res_up24["esp"]
    );
    assert_eq!(res_up24["veredicto"], "PROBABLE UPSCALE");

    // 4. Synthetic DSD/SACD transfer in 88.2 kHz (rising delta-sigma noise shaping >24 kHz)
    let dsd = gen_dsd_noise_shaped_stereo(88200, 3.0, 1202);
    let opts88 = FlacEncodeOptions::new(88200, 2, 24);
    let res_dsd = analyze_flac_bytes(&encode_flac_f64(&dsd, &opts88), "dsd_88k.flac", SpectralMode::Full, None);
    assert_eq!(
        res_dsd["esp"]["es_transferencia_dsd"], true,
        "rising ultrasonic delta-sigma floor must classify as DSD transfer: {}",
        res_dsd["esp"]
    );
    assert_eq!(res_dsd["esp"]["muro_brickwall_nyquist"], false);
    assert!(matches!(
        res_dsd["veredicto"].as_str(),
        Some("GENUINE LOSSLESS" | "PROBABLY LOSSLESS")
    ));
}

#[test]
fn quiet_24bit_floor_distinguishes_noise_shaped_16in24_from_flat_analog() {
    let sr = 44100u32;
    let opts = FlacEncodeOptions::new(sr, 2, 24);

    // Exact 2 * FRAMES_BY_BLOCK (524,288 frames ~ 11.8886 s at 44.1 kHz):
    // block 0 is loud, block 1 is a full 262,144-frame quiet block (~505 STFT frames).
    let two_blocks_s = (2.0 * 262_144.0) / (sr as f64);
    let shaped = gen_quiet_24bit_floor_stereo(sr, two_blocks_s, true, 1301);
    let res_shaped = analyze_flac_bytes(
        &encode_flac_f64(&shaped, &opts),
        "shaped_16in24.flac",
        SpectralMode::Full,
        None,
    );
    assert_eq!(
        res_shaped["esp"]["noise_shaped_16_in_24"], true,
        "high-pass noise-shaped 16-bit dither floor in 24-bit must be flagged: {}",
        res_shaped["esp"]
    );

    let flat = gen_quiet_24bit_floor_stereo(sr, two_blocks_s, false, 1302);
    let res_flat = analyze_flac_bytes(
        &encode_flac_f64(&flat, &opts),
        "flat_24bit.flac",
        SpectralMode::Full,
        None,
    );
    assert_eq!(
        res_flat["esp"]["noise_shaped_16_in_24"], false,
        "flat genuine 24-bit analog noise floor must NOT be flagged: {}",
        res_flat["esp"]
    );
}

#[test]
fn pillar3_encodec_48k_1200hz_comb_detected_and_clean_48k_negative() {
    let sr = 48000u32;
    let opts = FlacEncodeOptions::new(sr, 2, 16);

    // Clean 48 kHz wideband must be negative
    let clean = gen_clean_stereo_program(sr, 4.0, 1401);
    let res_clean = analyze_flac_bytes(
        &encode_flac_f64(&clean, &opts),
        "clean_48k.flac",
        SpectralMode::Full,
        None,
    );
    assert_eq!(res_clean["esp"]["neural_vocoder_detected"], false);

    // EnCodec 48 kHz 1,200 Hz harmonic comb must be detected
    let comb = gen_encodec_48k_comb_1200_stereo(4.0, 1402);
    let res_comb = analyze_flac_bytes(
        &encode_flac_f64(&comb, &opts),
        "encodec_48k.flac",
        SpectralMode::Full,
        None,
    );
    assert_eq!(
        res_comb["esp"]["neural_vocoder_detected"], true,
        "EnCodec 48 kHz 1200 Hz comb must trigger neural_vocoder_detected: {}",
        res_comb["esp"]
    );
    assert_eq!(res_comb["veredicto"], "PROBABLE UPSCALE");

    // Direct API negative check on clean mono slice
    let mono_clean: Vec<f32> = clean.iter().step_by(2).map(|&x| x as f32).collect();
    let direct_clean = detect_neural_vocoder_artifacts(&mono_clean, sr, false);
    assert_eq!(direct_clean["neural_vocoder_detected"], false);
}

#[test]
fn pillar2_sbr_qmf_and_pillar4_spectral_folding_2d_and_preecho_mgd() {
    let sr = 44100u32;
    let seconds = 4.0;
    let n = (sr as usize) * 4;
    let mut rng = DeterministicRng::new(1501);

    // 1. Clean wideband mono signal -> all pillars negative, pre-echo & MGD finite
    let clean_st = gen_clean_stereo_program(sr, seconds, 1502);
    let clean_mono: Vec<f32> = clean_st.iter().step_by(2).map(|&x| x as f32).collect();
    let clean_blks = split_mono_blocks(&clean_mono, 44100);

    let sbr_clean = detect_sbr_qmf_replication(&clean_blks, sr);
    assert_eq!(sbr_clean["sbr_qmf_detectado"], false);

    let fold_clean = detect_spectral_folding_2d(&clean_mono, sr);
    assert_eq!(fold_clean["spectral_folding_detected"], false);

    // End-to-end pre-echo & MGD diagnostics must be finite
    let clean_res = analyze_flac_bytes(
        &encode_flac_f64(&clean_st, &FlacEncodeOptions::new(sr, 2, 16)),
        "preecho_mgd.flac",
        SpectralMode::Full,
        None,
    );
    for key in ["preecho_ratio_db", "mgd_hf_std"] {
        if let Some(v) = clean_res["esp"].get(key).and_then(|x| x.as_f64()) {
            assert!(v.is_finite(), "{key} must be finite, got {v}");
        }
    }

    // 2. Synthetic Pillar 2 SBR-QMF transposition:
    //    Take a dynamic modulated baseband (2-7 kHz) and heterodyne/copy it up by +6.2 kHz
    //    into the upper band (8.2-13.2 kHz) so time-frequency residual correlation peaks sharply.
    let sr_f = sr as f64;
    let mut base_mod = vec![0.0_f64; n];
    // Generate bursty multi-tone signal inside 2.5-6.5 kHz so every frame has distinct spectral texture
    let freqs = [2800.0, 3450.0, 4120.0, 4890.0, 5610.0, 6280.0];
    for (i, slot) in base_mod.iter_mut().enumerate() {
        let t = (i as f64) / sr_f;
        let mut s = 0.0;
        for (idx, &f) in freqs.iter().enumerate() {
            // Distinct AM per partial creates rich 2D time-frequency structure
            let am = 0.5 + 0.5 * (2.0 * PI * (3.0 + (idx as f64) * 1.7) * t + (idx as f64)).sin();
            let fm = 35.0 * (2.0 * PI * (1.2 + (idx as f64) * 0.4) * t).sin();
            s += 0.08 * am * (2.0 * PI * (f + fm) * t).sin();
        }
        *slot = s + 0.012 * rng.next_normal();
    }
    let shift_hz = 6200.0;
    let mut sbr_sig = Vec::with_capacity(n);
    for (i, &bm) in base_mod.iter().enumerate() {
        let t = (i as f64) / sr_f;
        // Single-sideband-like analytic shift via modulated partials + carrier
        let mut hi = 0.0;
        for (idx, &f) in freqs.iter().enumerate() {
            let am = 0.5 + 0.5 * (2.0 * PI * (3.0 + (idx as f64) * 1.7) * t + (idx as f64)).sin();
            let fm = 35.0 * (2.0 * PI * (1.2 + (idx as f64) * 0.4) * t).sin();
            hi += 0.04 * am * (2.0 * PI * (f + shift_hz + fm) * t).sin();
        }
        sbr_sig.push((bm + hi) as f32);
    }
    let sbr_blks = split_mono_blocks(&sbr_sig, 44100);
    let sbr_det = detect_sbr_qmf_replication(&sbr_blks, sr);
    assert!(
        sbr_det["sbr_qmf_correlacion"].as_f64().unwrap_or(0.0) > 0.35,
        "SBR transposition must yield strong correlation: {sbr_det:?}"
    );

    // 3. Synthetic Pillar 4 2D Spectral Folding around pivot f_p = 10,000 Hz:
    //    Every dynamic partial f in [6.5, 9.5] kHz is mirrored to (2 * f_p - f) in [10.5, 13.5] kHz.
    let pivot = 10000.0;
    let fold_freqs = [6800.0, 7350.0, 7910.0, 8480.0, 9020.0, 9450.0];
    let mut fold_sig = Vec::with_capacity(n);
    for i in 0..n {
        let t = (i as f64) / sr_f;
        let mut s = 0.006 * rng.next_normal();
        for (idx, &f) in fold_freqs.iter().enumerate() {
            let am = 0.5 + 0.5 * (2.0 * PI * (2.7 + (idx as f64) * 1.9) * t + (idx as f64) * 0.7).sin();
            let fm = 25.0 * (2.0 * PI * (1.5 + (idx as f64) * 0.5) * t).sin();
            s += 0.08 * am * (2.0 * PI * (f + fm) * t).sin();
            let f_mir = 2.0 * pivot - (f + fm);
            s += 0.05 * am * (2.0 * PI * f_mir * t).sin();
        }
        fold_sig.push(s as f32);
    }
    let fold_det = detect_spectral_folding_2d(&fold_sig, sr);
    assert_eq!(
        fold_det["spectral_folding_detected"], true,
        "2D mirrored spectrum around 10 kHz must trigger spectral_folding_detected: {fold_det:?}"
    );
    let det_piv = fold_det["spectral_folding_pivot_hz"].as_f64().unwrap();
    assert!(
        (det_piv - pivot).abs() < 350.0,
        "detected pivot {det_piv} Hz should be close to {pivot} Hz"
    );
}

#[test]
fn spectral_modes_and_deterministic_golden_snapshot() {
    let dir = TempTestDir::new("golden_snap");
    let sig = gen_clean_stereo_program(44100, 3.0, 1601);
    let opts = FlacEncodeOptions::new(44100, 2, 16);
    let bytes = encode_flac_f64(&sig, &opts);
    let path = dir.write_file("golden_ref.flac", &bytes);

    let r_bytes_1 = analyze_flac_bytes(&bytes, "golden_ref.flac", SpectralMode::Full, None);
    let r_bytes_2 = analyze_flac_bytes(&bytes, "golden_ref.flac", SpectralMode::Full, None);
    let r_disk = analyze_file_full(&path, SpectralMode::Full, None);

    // Byte-for-byte determinism between repeated runs and between disk vs in-memory WASM path
    assert_eq!(r_bytes_1, r_bytes_2);
    assert_eq!(r_bytes_1["veredicto"], r_disk["veredicto"]);
    assert_eq!(r_bytes_1["score"], r_disk["score"]);
    assert_eq!(r_bytes_1["esp"], r_disk["esp"]);
    assert_eq!(r_bytes_1["md5"], r_disk["md5"]);
    assert_eq!(r_bytes_1["accuraterip"], r_disk["accuraterip"]);
    assert_eq!(r_bytes_1["dr"], r_disk["dr"]);

    // SpectralMode::Center and SpectralMode::Seconds run cleanly and produce GENUINE LOSSLESS
    let r_center = analyze_flac_bytes(&bytes, "golden_ref.flac", SpectralMode::Center, None);
    let r_secs = analyze_flac_bytes(&bytes, "golden_ref.flac", SpectralMode::Seconds, Some(2.0));
    assert_eq!(r_center["veredicto"], "GENUINE LOSSLESS");
    assert_eq!(r_secs["veredicto"], "GENUINE LOSSLESS");
}

#[test]
fn issue26_multiblock_folding_rejects_localized_effect_but_catches_global_attack_and_reads_album_tag() {
    let sr = 44100u32;
    let sr_f = sr as f64;

    // Helper generating `seconds` of non-stationary stereo music with strong 2D
    // spectral folding around `pivot` layered over a dynamic wideband musical bed
    // (dynamic phrase envelope > 20 dB so `std_env >= 5.5 dB` and `es_estacionario == false`).
    let make_folded_stereo = |seconds: f64, pivot: f64, seed: u64| -> Vec<f64> {
        let base = gen_clean_stereo_program(sr, seconds, seed);
        let n_frames = base.len() / 2;
        let fold_freqs = [6800.0, 7350.0, 7910.0, 8480.0, 9020.0, 9450.0];
        let mut out = Vec::with_capacity(base.len());
        for i in 0..n_frames {
            let t = (i as f64) / sr_f;
            // Realistic musical phrase dynamics (quiet vs loud beats -> ~24 dB swing)
            let beat = (t * 1.4).fract();
            let phrase_env = if beat < 0.55 {
                0.15 + 0.85 * (PI * beat / 0.55).sin()
            } else {
                0.04
            };
            let mut hi = 0.0;
            for (idx, &f) in fold_freqs.iter().enumerate() {
                let am = 0.5 + 0.5 * (2.0 * PI * (2.7 + (idx as f64) * 1.9) * t + (idx as f64) * 0.7).sin();
                let fm = 25.0 * (2.0 * PI * (1.5 + (idx as f64) * 0.5) * t).sin();
                hi += 0.14 * am * (2.0 * PI * (f + fm) * t).sin();
                let f_mir = 2.0 * pivot - (f + fm);
                hi += 0.10 * am * (2.0 * PI * f_mir * t).sin();
            }
            out.push(((base[i * 2] * 0.35 + hi) * phrase_env).clamp(-0.98, 0.98));
            out.push(((base[i * 2 + 1] * 0.35 + hi * 0.94) * phrase_env).clamp(-0.98, 0.98));
        }
        out
    };

    // 1. Global multi-block folding attack (~10s -> 3+ active blocks >= 32768 frames):
    //    MUST still trigger `spectral_folding_detected = true` and `PROBABLE UPSCALE`
    //    AND extract `meta.album_tag` from Vorbis comments in memory.
    let global_st = make_folded_stereo(10.0, 10000.0, 2601);
    let mut opts_global = FlacEncodeOptions::new(sr, 2, 16);
    opts_global
        .vorbis_comments
        .push(("ALBUM".to_string(), "Synthetic BWE Album".to_string()));
    let global_bytes = encode_flac_f64(&global_st, &opts_global);
    let global_res = analyze_flac_bytes(&global_bytes, "global_bwe.flac", SpectralMode::Full, None);
    assert_eq!(global_res["meta"]["album_tag"], "Synthetic BWE Album");
    assert_eq!(
        global_res["esp"]["spectral_folding_detected"], true,
        "global multi-block spectral folding attack must be detected: {}",
        global_res["esp"]
    );
    assert_eq!(
        global_res["veredicto"], "PROBABLE UPSCALE",
        "global spectral folding attack must yield PROBABLE UPSCALE: {global_res:?}"
    );

    // 2. Localized single-passage folding (~3s folded vocal reverb passage + ~9s clean
    //    wideband instrumental/climax blocks): multi-block persistence guard must reject
    //    the isolated passage so genuine studio masters are not falsely flagged.
    let mut localized_st = make_folded_stereo(3.0, 12000.0, 2602);
    // Append 9 seconds of higher-energy clean wideband stereo so >= 2 clean blocks enter `chosen`.
    let clean_tail = gen_clean_stereo_program(sr, 9.0, 2603);
    localized_st.extend(clean_tail);
    let localized_bytes = encode_flac_f64(&localized_st, &FlacEncodeOptions::new(sr, 2, 16));
    let localized_res =
        analyze_flac_bytes(&localized_bytes, "localized_reverb.flac", SpectralMode::Full, None);
    assert_eq!(
        localized_res["esp"]["spectral_folding_detected"], false,
        "localized 1-block mirroring must not trigger global spectral_folding_detected: {}",
        localized_res["esp"]
    );
    assert_ne!(localized_res["veredicto"], "PROBABLE UPSCALE");
}

#[test]
fn native_24bit_analog_floor_end_to_end_clean_and_adversarial_fixtures() {
    use common::DeterministicRng;
    use std::f64::consts::PI;

    // Synthesize a warm, dynamic, non-stationary stereo acoustic/synth programme
    // whose musical harmonics roll off smoothly (3rd-order analog warmth) while an
    // optional continuous broadband noise floor sits at `floor_dbfs` up to Nyquist.
    let make_warm_stereo =
        |sr: u32, dur_s: f64, lowpass_cutoff_hz: f64, floor_dbfs: f64, seed: u64| -> Vec<f64> {
            let n = (sr as f64 * dur_s).round() as usize;
            let mut rng = DeterministicRng::new(seed);
            let mut l = vec![0.0_f64; n];
            let mut r = vec![0.0_f64; n];

            let note_frames = ((sr as f64) * 0.70) as usize;
            let chords: [[f64; 5]; 4] = [
                [110.0, 164.81, 220.0, 261.63, 329.63],
                [98.0, 146.83, 196.0, 246.94, 293.66],
                [130.81, 196.0, 261.63, 329.63, 392.0],
                [87.31, 130.81, 174.61, 220.0, 261.63],
            ];
            let n_notes = n.div_ceil(note_frames);
            for idx in 0..n_notes {
                let start = idx * note_frames;
                let end = (start + note_frames).min(n);
                let amp_scale = 0.45 + 0.55 * (0.5 + 0.5 * ((idx as f64) * 1.3 + (seed as f64)).sin());
                let chord = chords[idx % chords.len()];
                for i in start..end {
                    let seg_t = ((i - start) as f64) / (sr as f64);
                    let env = (1.0 - (-seg_t / 0.008).exp()) * (-seg_t / 0.30).exp();
                    let mut sl = 0.0;
                    let mut sr_v = 0.0;
                    for (k, &f0) in chord.iter().enumerate() {
                        let pan = 0.5 + 0.30 * ((k as f64) * 1.7 + (idx as f64) * 0.6).sin();
                        for h in 1..=12 {
                            let fh = f0 * (h as f64);
                            let sig = (1.0 / (h as f64).powf(1.55))
                                * amp_scale
                                * 0.14
                                * (2.0 * PI * fh * seg_t).sin();
                            sl += sig * (1.0 - pan);
                            sr_v += sig * pan;
                        }
                    }
                    let tr_env = (-seg_t / 0.035).exp() * amp_scale * 0.16;
                    sl += tr_env * rng.next_normal();
                    sr_v += tr_env * rng.next_normal();
                    l[i] += sl * env;
                    r[i] += sr_v * env;
                }
            }

            // Smooth 5-pole cascade IIR low-pass (analog warmth, NOT brickwall) so the
            // musical spectrum decays cleanly below -95 dBFS by 18 kHz and `floor_dbfs`
            // genuinely controls the high-frequency noise floor.
            let alpha = 1.0 - (-2.0 * PI * lowpass_cutoff_hz / (sr as f64)).exp();
            for _ in 0..5 {
                let mut yl = 0.0;
                let mut yr = 0.0;
                for i in 0..n {
                    yl += alpha * (l[i] - yl);
                    yr += alpha * (r[i] - yr);
                    l[i] = yl;
                    r[i] = yr;
                }
            }

            let peak = l
                .iter()
                .chain(r.iter())
                .fold(1e-12_f64, |acc, &v| acc.max(v.abs()));
            let norm = 0.78 / peak;
            let sigma = 10.0_f64.powf(floor_dbfs / 20.0);
            let mut out = Vec::with_capacity(n * 2);
            for i in 0..n {
                let common = rng.next_normal() * (sigma * 0.35);
                let hl = common + rng.next_normal() * (sigma * 0.936);
                let hr = common + rng.next_normal() * (sigma * 0.936);
                out.push((l[i] * norm + hl).clamp(-0.999, 0.999));
                out.push((r[i] * norm + hr).clamp(-0.999, 0.999));
            }
            out
        };

    // 1. Clean 24-bit/44.1 kHz analog-tape master (-70 dBFS continuous tape hiss)
    let clean_44 = make_warm_stereo(44100, 10.0, 4800.0, -70.0, 3101);
    let res_44 = analyze_flac_bytes(
        &encode_flac_f64(&clean_44, &FlacEncodeOptions::new(44100, 2, 24)),
        "analog_tape_24_441.flac",
        SpectralMode::Full,
        None,
    );
    assert_eq!(
        res_44["esp"]["native_24bit_analog_floor"], true,
        "24/44.1 analog-tape master must set native_24bit_analog_floor: {}",
        res_44["esp"]
    );
    assert!(
        matches!(
            res_44["veredicto"].as_str(),
            Some("GENUINE LOSSLESS" | "PROBABLY LOSSLESS")
        ),
        "24/44.1 analog-tape master must pass cleanly: {res_44:?}"
    );
    assert!(res_44["problemas"].as_array().unwrap().is_empty());

    // 2. Clean 24-bit/48 kHz analog-tape master (-68 dBFS continuous tape hiss to 24 kHz)
    let clean_48 = make_warm_stereo(48000, 10.0, 5000.0, -68.0, 3102);
    let res_48 = analyze_flac_bytes(
        &encode_flac_f64(&clean_48, &FlacEncodeOptions::new(48000, 2, 24)),
        "analog_tape_24_48.flac",
        SpectralMode::Full,
        None,
    );
    assert_eq!(
        res_48["esp"]["native_24bit_analog_floor"], true,
        "24/48 analog-tape master must set native_24bit_analog_floor: {}",
        res_48["esp"]
    );
    assert!(
        matches!(
            res_48["veredicto"].as_str(),
            Some("GENUINE LOSSLESS" | "PROBABLY LOSSLESS")
        ),
        "24/48 analog-tape master must pass cleanly: {res_48:?}"
    );

    // 3. Adversarial: 16-bit flat TPDF floor (-93 dBFS) inside 24-bit/44.1 kHz MUST NOT qualify
    let tpdf_93 = make_warm_stereo(44100, 10.0, 4200.0, -93.0, 3103);
    let res_tpdf = analyze_flac_bytes(
        &encode_flac_f64(&tpdf_93, &FlacEncodeOptions::new(44100, 2, 24)),
        "flat_tpdf_93_in_24.flac",
        SpectralMode::Full,
        None,
    );
    assert_eq!(
        res_tpdf["esp"]["native_24bit_analog_floor"], false,
        "-93 dBFS 16-bit TPDF floor must NOT trigger native_24bit_analog_floor: {}",
        res_tpdf["esp"]
    );
    assert_eq!(res_tpdf["veredicto"], "SUSPICIOUS");

    // 4. Adversarial: 18 kHz brickwall cutoff inside 24-bit/44.1 kHz MUST stay PROBABLE UPSCALE
    let brick_18k = lowpass_brickwall_interleaved(&clean_44, 2, 44100, 18000.0, 64);
    let res_brick = analyze_flac_bytes(
        &encode_flac_f64(&brick_18k, &FlacEncodeOptions::new(44100, 2, 24)),
        "brickwall_18k_in_24.flac",
        SpectralMode::Full,
        None,
    );
    assert_eq!(res_brick["esp"]["native_24bit_analog_floor"], false);
    assert_eq!(res_brick["veredicto"], "PROBABLE UPSCALE");

    // 5. Adversarial: 44.1 -> 48 kHz brickwall (22.05 kHz cutoff in 48 kHz) MUST stay rejected
    let brick_44_in_48 = lowpass_brickwall_interleaved(&clean_48, 2, 48000, 22000.0, 64);
    let res_up48 = analyze_flac_bytes(
        &encode_flac_f64(&brick_44_in_48, &FlacEncodeOptions::new(48000, 2, 24)),
        "cd_441_in_24_48.flac",
        SpectralMode::Full,
        None,
    );
    assert_eq!(res_up48["esp"]["native_24bit_analog_floor"], false);
    assert!(matches!(
        res_up48["veredicto"].as_str(),
        Some("SUSPICIOUS" | "PROBABLE UPSCALE")
    ));

    // 6. Adversarial: 16-in-24 gain-comb on the exact dark analog-tape mix MUST remain PROBABLE UPSCALE
    let comb_dark_i32: Vec<i32> = clean_44
        .iter()
        .map(|&s| {
            let q16 = (s.clamp(-0.999, 0.999) * 32767.0).round() as i32;
            ((q16 as f64) * 256.0 * 0.73).round() as i32
        })
        .collect();
    let res_comb = analyze_flac_bytes(
        &common::encode_flac_i32(&comb_dark_i32, &FlacEncodeOptions::new(44100, 2, 24)),
        "gain_comb_dark_24.flac",
        SpectralMode::Full,
        None,
    );
    assert_eq!(res_comb["veredicto"], "PROBABLE UPSCALE");
    assert!(
        res_comb["esp"]["finding_codes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v == "gain_comb_24"),
        "expected gain_comb_24 finding code: {}",
        res_comb["esp"]
    );
}

#[test]
fn stage01_support_gate_abstains_on_silent_hires_without_fabricating_fraud_or_hiding_bdi() {
    let sr = 96000u32;
    let dur_s = 2.0;
    let n = (sr as f64 * dur_s).round() as usize;
    let sr_f = sr as f64;
    let mut rng = DeterministicRng::new(180201);

    // 1. Quiet low-frequency 96 kHz / 24-bit passage (zero active frames in 4-11 kHz > -52 dBFS)
    //    plus rising ultrasonic noise (>24 kHz) that previously tricked Engine 17.7 into
    //    `es_transferencia_dsd = true` and `GENUINE LOSSLESS (1.0000)`.
    let mut silent_us_hires = Vec::with_capacity(n * 2);
    let mut h_l = [0.0_f64; 5];
    let mut h_r = [0.0_f64; 5];
    for i in 0..n {
        let t = (i as f64) / sr_f;
        let bass = 0.08 * (2.0 * PI * 180.0 * t).sin();
        let mut nl = rng.next_normal();
        let mut nr = rng.next_normal();
        for k in 0..5 {
            let next_l = nl - h_l[k];
            h_l[k] = nl;
            nl = next_l;
            let next_r = nr - h_r[k];
            h_r[k] = nr;
            nr = next_r;
        }
        silent_us_hires.push((bass + nl * 0.00018).clamp(-0.95, 0.95));
        silent_us_hires.push((bass * 0.96 + nr * 0.00018).clamp(-0.95, 0.95));
    }
    let bytes_low_sup = encode_flac_f64(&silent_us_hires, &FlacEncodeOptions::new(sr, 2, 24));
    let res_low = analyze_flac_bytes(&bytes_low_sup, "low_support_96k.flac", SpectralMode::Full, None);
    assert_eq!(res_low["esp"]["ultrasonic_support_state"], "insufficient_support");
    assert!(res_low["esp"]["ultrasonic_valid_frames"].as_u64().unwrap() < 8);
    assert_eq!(res_low["esp"]["es_transferencia_dsd"], false);
    assert_eq!(res_low["esp"]["rolloff_analogico_genuino"], false);
    assert_eq!(res_low["esp"]["muro_brickwall_nyquist"], false);
    assert_eq!(res_low["veredicto"], "indeterminate");
    assert_eq!(res_low["score"], 0.0);
    assert!(
        res_low["esp"]["finding_codes"].as_array().unwrap().is_empty(),
        "insufficient support must not fabricate fraud finding codes: {}",
        res_low["esp"]
    );

    // 2. Same low-support 96 kHz signal with independent 16-in-24 zero-padding MUST STILL
    //    report the non-ultrasonic bit-depth finding (Stage 0.1 never excuses BDI fraud).
    let q16_in_24: Vec<i32> = silent_us_hires
        .iter()
        .map(|&s| ((s * 32767.0).round() as i32) << 8)
        .collect();
    let bytes_bdi = common::encode_flac_i32(&q16_in_24, &FlacEncodeOptions::new(sr, 2, 24));
    let res_bdi = analyze_flac_bytes(&bytes_bdi, "low_support_16in24_96k.flac", SpectralMode::Full, None);
    assert_eq!(res_bdi["esp"]["ultrasonic_support_state"], "insufficient_support");
    assert_ne!(res_bdi["veredicto"], "GENUINE LOSSLESS");
    assert_ne!(res_bdi["veredicto"], "PROBABLY LOSSLESS");
    assert!(
        res_bdi["esp"]["finding_codes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v == "padded_16_in_24" || v == "empty_lsbs"),
        "independent BDI proof must survive Stage 0.1: {}",
        res_bdi["esp"]
    );

    // 3. Standard 44.1 kHz PCM always reports `not_evaluable` for ultrasonic support
    //    and stays completely unaffected.
    let cd = gen_clean_stereo_program(44100, 2.0, 180202);
    let res_cd = analyze_flac_bytes(
        &encode_flac_f64(&cd, &FlacEncodeOptions::new(44100, 2, 16)),
        "std_44k.flac",
        SpectralMode::Full,
        None,
    );
    assert_eq!(res_cd["esp"]["ultrasonic_support_state"], "not_evaluable");
    assert_eq!(res_cd["veredicto"], "GENUINE LOSSLESS");
}

#[test]
fn stage01_remediation_preserves_brickwall_when_only_diff_pairs_or_4_11k_band_lacking() {
    let sr = 96000u32;
    let n = sr as usize;
    let sr_f = sr as f64;

    // Synthesize a 96 kHz / 24-bit signal with strong passband energy in 11.5-21.6 kHz
    // and sharp cutoff above 21.8 kHz, plus zero energy in 4-11 kHz (and optional 7 kHz pulses).
    // Uses a deterministic sum of dense in-band sinusoids so no external FFT crate is needed.
    let mut base_mono = vec![0.0_f64; n];
    let mut rng = DeterministicRng::new(181021);
    let mut freqs_hz: Vec<f64> = Vec::new();
    let mut f = 200.0;
    while f <= 3400.0 {
        freqs_hz.push(f);
        f += 160.0;
    }
    let mut f2 = 11600.0;
    while f2 <= 21600.0 {
        freqs_hz.push(f2);
        f2 += 125.0;
    }
    let phases: Vec<f64> = (0..freqs_hz.len())
        .map(|_| ((rng.next_u64() as f64) / (u64::MAX as f64)) * 2.0 * PI)
        .collect();
    for (i, slot) in base_mono.iter_mut().enumerate() {
        let t = (i as f64) / sr_f;
        let mut s = 0.0_f64;
        for (&hz, &ph) in freqs_hz.iter().zip(phases.iter()) {
            s += (2.0 * PI * hz * t + ph).sin();
        }
        *slot = s;
    }
    let rms = (base_mono.iter().map(|&v| v * v).sum::<f64>() / (n as f64)).sqrt();
    for v in &mut base_mono {
        *v = (*v * (0.09 / rms)).clamp(-0.95, 0.95);
    }

    let make_stereo_with_pulses = |centers: &[usize]| -> Vec<f64> {
        let mut stereo = Vec::with_capacity(n * 2);
        for (i, &b) in base_mono.iter().enumerate() {
            let mut s = b;
            for &pos in centers {
                let dt = (i as f64 - pos as f64) / sr_f;
                if dt.abs() < 0.0025 {
                    s += 0.009 * (2.0 * PI * 7000.0 * dt).cos() * (-0.5 * (dt / 0.00028).powi(2)).exp();
                }
            }
            let c = s.clamp(-0.95, 0.95);
            stereo.push(c);
            stereo.push(c);
        }
        stereo
    };

    // Case 1: 4-11 kHz notched (0 active frames in 4-11 kHz, 0 diff pairs), strong 11.6-21.6 kHz.
    let res_gap = analyze_flac_bytes(
        &encode_flac_f64(&make_stereo_with_pulses(&[]), &FlacEncodeOptions::new(sr, 2, 24)),
        "remed_edge96k_gap.flac",
        SpectralMode::Full,
        None,
    );
    assert_eq!(res_gap["esp"]["ultrasonic_support_state"], "valid");
    assert_eq!(res_gap["esp"]["ultrasonic_diff_support_state"], "insufficient_support");
    assert_eq!(res_gap["esp"]["ultrasonic_valid_frames"], 0);
    assert_eq!(res_gap["esp"]["ultrasonic_diff_pairs"], 0);
    assert!(res_gap["esp"]["ultrasonic_spectral_valid_frames"].as_u64().unwrap() >= 8);
    assert_eq!(res_gap["esp"]["muro_brickwall_nyquist"], true);
    assert_eq!(res_gap["veredicto"], "PROBABLE UPSCALE");

    // Case 2: 7 isolated pulses -> 14 active 4-11 kHz frames, 7 diff pairs (< 8).
    //         Must still retain PROBABLE UPSCALE + brickwall while diff_state stays insufficient_support.
    let p7: Vec<usize> = (0..7).map(|i| 13056 + i * 5120).collect();
    let res_p7 = analyze_flac_bytes(
        &encode_flac_f64(&make_stereo_with_pulses(&p7), &FlacEncodeOptions::new(sr, 2, 24)),
        "remed_p7_7pairs.flac",
        SpectralMode::Full,
        None,
    );
    assert_eq!(res_p7["esp"]["ultrasonic_support_state"], "valid");
    assert_eq!(res_p7["esp"]["ultrasonic_diff_support_state"], "insufficient_support");
    assert_eq!(res_p7["esp"]["ultrasonic_diff_pairs"], 7);
    assert_eq!(res_p7["esp"]["muro_brickwall_nyquist"], true);
    assert_eq!(res_p7["veredicto"], "PROBABLE UPSCALE");

    // Case 3: Move 7th pulse to merge runs -> 14 active 4-11 kHz frames, 8 diff pairs (>= 8).
    //         Verdict and spectral codes must match Case 2 identically; only diff_state turns valid.
    let mut p7_merge = p7[..6].to_vec();
    p7_merge.push(p7[5] + 1024);
    let res_merge = analyze_flac_bytes(
        &encode_flac_f64(&make_stereo_with_pulses(&p7_merge), &FlacEncodeOptions::new(sr, 2, 24)),
        "remed_p7_8pairs.flac",
        SpectralMode::Full,
        None,
    );
    assert_eq!(res_merge["esp"]["ultrasonic_support_state"], "valid");
    assert_eq!(res_merge["esp"]["ultrasonic_diff_support_state"], "valid");
    assert_eq!(res_merge["esp"]["ultrasonic_diff_pairs"], 8);
    assert_eq!(res_merge["veredicto"], res_p7["veredicto"]);
    assert_eq!(res_merge["esp"]["finding_codes"], res_p7["esp"]["finding_codes"]);
}
