// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 FLAC VERIFIER Contributors
//! Engine 17.6 / 17.7 deterministic characterization and regression tests.
//!
//! Positive and negative controls stay intact while fixed Engine 17.7 invariants
//! are asserted explicitly per milestone.

mod common;

use std::f64::consts::PI;

use flac_verifier_core::{
    analyze_flac_bytes,
    bits::{classify_from_clip_stats, DrAccumulator, ForensicBitsAccumulator},
    fft::{Complex32, Dct4Plan, RealFftPlan},
    hires::analyze_quiet_24bit_floor,
    model::ClipStats,
    pillars::{decim_fir_f32, robust_z_peak},
    spectral::SpectralMode,
    verdict::{apply_album_coherence, EvidenceFamily as F, ScoreLedger, Verdict},
};
use serde_json::json;

use common::{
    encode_flac_f64, gen_24bit_gain_comb_i32, gen_clean_stereo_program, quantize_f64_to_i32,
    DeterministicRng, FlacEncodeOptions,
};

#[test]
fn overlapping_clipping_classifications() {
    let s = ClipStats {
        events: 10,
        short_events: 8,
        total_samples: 40,
        max_streak: 16,
        clip_runs: 2,
    };
    let x = classify_from_clip_stats(
        s,
        Some(23500.0),
        Some(19000.0),
        Some(24000.0),
        Some(40.0),
        true,
        false,
    );
    assert_eq!(x["clipping_reconstruccion_lossy"], true);
    assert_eq!(x["clipping_mastering_limitador"], true);
}

#[test]
fn grid17_through_19_not_labeled_as_gain_comb() {
    // 1. Integer bit grids 16..=20 in 24-bit container:
    //    - 16-bit zero-padded -> is_padded_16_in_24 = true, comb = false
    //    - 17..=19-bit integer grids -> is_padded_16_in_24 = false, comb = false, dither = false
    //    - 20-bit grid -> comb = false
    for b in 16..=20 {
        let mut a = ForensicBitsAccumulator::new(24, 48000, 1);
        let x: Vec<i32> = (1..=8192).map(|v| v << (24 - b)).collect();
        a.add_interleaved_i32(&x);
        let r = a.finalize();
        assert_eq!(r.is_padded_16_in_24, Some(b == 16), "b={b}: {r:?}");
        assert_eq!(r.is_24bit_scaled_comb, Some(false), "b={b}: {r:?}");
        if (17..=19).contains(&b) {
            assert_eq!(r.is_16bit_dither_in_24, Some(false), "b={b}: {r:?}");
            assert_eq!(r.trailing_zeros_lsb, Some(24 - b), "b={b}: {r:?}");
        }
    }

    // 2. Fractional gain combs (-0.5 dB and 0.73) on 16-bit audio in 24-bit container:
    //    Must always trigger is_24bit_scaled_comb = true and not look like zero-padded 16-bit.
    let gain_minus_0_5_db = 10.0_f64.powf(-0.5 / 20.0);
    for (label, gain, seed) in [
        ("-0.5 dB", gain_minus_0_5_db, 17601u64),
        ("0.73", 0.73_f64, 17602u64),
    ] {
        let pcm = gen_24bit_gain_comb_i32(48000, 2.0, gain, seed);
        let mut a = ForensicBitsAccumulator::new(24, 48000, 2);
        a.add_interleaved_i32(&pcm);
        let r = a.finalize();
        assert_eq!(
            r.is_padded_16_in_24,
            Some(false),
            "fractional gain {label}: {r:?}"
        );
        assert_eq!(
            r.is_24bit_scaled_comb,
            Some(true),
            "fractional gain {label}: {r:?}"
        );
        assert_eq!(
            r.trailing_zeros_lsb,
            Some(0),
            "fractional gain {label}: {r:?}"
        );
    }

    // 3. 16-bit grid + +/-1 LSB boundary micro-dither in 24-bit container:
    //    Must trigger is_16bit_dither_in_24 = true and is_24bit_scaled_comb = false.
    let base = gen_clean_stereo_program(48000, 2.0, 17603);
    let q16 = quantize_f64_to_i32(&base, 16);
    let mut rng = DeterministicRng::new(17604);
    let dithered_24: Vec<i32> = q16
        .iter()
        .map(|&s| {
            let jitter = (rng.next_u64() % 3) as i32 - 1;
            (s << 8).saturating_add(jitter).clamp(-8_388_608, 8_388_607)
        })
        .collect();
    let mut a_dith = ForensicBitsAccumulator::new(24, 48000, 2);
    a_dith.add_interleaved_i32(&dithered_24);
    let r_dith = a_dith.finalize();
    assert_eq!(r_dith.is_padded_16_in_24, Some(false), "{r_dith:?}");
    assert_eq!(r_dith.is_16bit_dither_in_24, Some(true), "{r_dith:?}");
    assert_eq!(r_dith.is_24bit_scaled_comb, Some(false), "{r_dith:?}");
}

#[test]
fn hard_alone_is_corroborated() {
    let mut a = ScoreLedger::new();
    a.add_votes(7.0, 10.0);
    a.penalize("edge", 0.4, true, Some(F::SpectralCutoff), None, None);
    let z = a.evaluate();
    assert_eq!(z.families.len(), 1);
    assert!(z.corroborated);
    assert_eq!(z.verdict, Verdict::ProbableUpscale);
}

#[test]
fn advisory_can_unlock_soft_blocker() {
    let mut a = ScoreLedger::new();
    a.add_votes(6.0, 10.0);
    a.penalize("MS", 0.3, true, Some(F::StereoCollapse), None, None);
    assert_eq!(a.evaluate().score, 0.5);
    a.penalize(
        "jitter",
        0.2,
        false,
        Some(F::TemporalModulation),
        None,
        None,
    );
    assert_eq!(a.evaluate().verdict, Verdict::ProbableUpscale);
}

#[test]
fn linked_quorum_does_not_name_minority_codec() {
    // Case A: 1 MP3 + 2 neural vocoder + 1 track with 20 kHz Opus cut suspicion.
    // Mixed cross-family quorum must not condemn track 3 or attribute "MP3" / "neural".
    let mut tracks = Vec::new();
    for i in 0..4 {
        let mut t = json!({
            "meta": { "sample_rate": 48000, "bits_per_sample": 16, "album_tag": "A" },
            "ruta": format!("album/{i}.flac"),
            "veredicto": "PROBABLE UPSCALE",
            "score": 0.15,
            "esp": {}
        });
        if i == 0 {
            t["esp"] = json!({
                "mdct_lattice_detected": true,
                "mdct_lattice_family": "PQMF-576 (MP3)"
            });
        } else if i < 3 {
            t["esp"] = json!({ "neural_vocoder_detected": true });
        } else {
            t["veredicto"] = json!("GENUINE LOSSLESS");
            t["score"] = json!(0.9);
            t["esp"] = json!({
                "sospecha_corte_opus_20k": true,
                "brecha_modulacion_20k_db": 26.0
            });
        }
        tracks.push(t);
    }
    assert_eq!(apply_album_coherence(&mut tracks), 0);
    assert_eq!(tracks[3]["veredicto"], "GENUINE LOSSLESS");
    assert!(
        tracks[3].get("album_coherence_note").is_none(),
        "unexpected album_coherence_note: {:?}",
        tracks[3]
    );

    // Case B: 3 neural vocoder + 1 20 kHz Opus / mdct_lattice_snr = 4.5 track.
    // Neural vocoder quorum must not condemn an incompatible Opus/MDCT hint track.
    let mut neural_tracks = Vec::new();
    for i in 0..4 {
        let mut t = json!({
            "meta": { "sample_rate": 48000, "bits_per_sample": 16, "album_tag": "B" },
            "ruta": format!("album_b/{i}.flac"),
            "veredicto": "PROBABLE UPSCALE",
            "score": 0.15,
            "esp": {}
        });
        if i < 3 {
            t["esp"] = json!({ "neural_vocoder_detected": true });
        } else {
            t["veredicto"] = json!("GENUINE LOSSLESS");
            t["score"] = json!(0.9);
            t["esp"] = json!({
                "sospecha_corte_opus_20k": true,
                "brecha_modulacion_20k_db": 26.0,
                "mdct_lattice_snr": 4.5
            });
        }
        neural_tracks.push(t);
    }
    assert_eq!(apply_album_coherence(&mut neural_tracks), 0);
    assert_eq!(neural_tracks[3]["veredicto"], "GENUINE LOSSLESS");
    assert!(neural_tracks[3].get("album_coherence_note").is_none());
}

#[test]
fn mono_dr_cancels_antiphase() {
    let mut a = DrAccumulator::new(48000, 2, 16);
    let v = [4000, -4000, -2300, 2300].repeat(144000);
    a.add_interleaved_i32(&v);
    assert_eq!(a.finalize(), None);
}

#[test]
fn dr_interleaved_planar_and_lr_swap_parity() {
    let sr = 44100u32;
    let sig = gen_clean_stereo_program(sr, 10.0, 17605);
    let pcm = quantize_f64_to_i32(&sig, 16);
    let n_frames = pcm.len() / 2;

    let mut left = Vec::with_capacity(n_frames);
    let mut right = Vec::with_capacity(n_frames);
    let mut swapped = Vec::with_capacity(pcm.len());
    for pair in pcm.as_chunks::<2>().0 {
        left.push(pair[0]);
        right.push(pair[1]);
        swapped.push(pair[1]);
        swapped.push(pair[0]);
    }

    let mut dr_int = DrAccumulator::new(sr, 2, 16);
    dr_int.add_interleaved_i32(&pcm);

    let mut dr_swap = DrAccumulator::new(sr, 2, 16);
    dr_swap.add_interleaved_i32(&swapped);

    let mut dr_pln = DrAccumulator::new(sr, 2, 16);
    let splits = [1usize, 7, 513, 4096, 33_333, 65_536];
    let mut pos = 0usize;
    let mut si = 0usize;
    while pos < n_frames {
        let take = splits[si % splits.len()].min(n_frames - pos);
        dr_pln.update_planar(&[&left[pos..pos + take], &right[pos..pos + take]], take);
        pos += take;
        si += 1;
    }

    let v_int = dr_int.finalize();
    let v_pln = dr_pln.finalize();
    let v_swap = dr_swap.finalize();
    assert!(v_int.is_some());
    assert_eq!(v_int, v_pln, "interleaved vs planar DR mismatch");
    assert_eq!(v_int, v_swap, "L/R swap DR mismatch");
}

#[test]
fn spike_on_constant_background() {
    let mut v = [0.2; 128];
    v[82] = 0.22;
    let z = robust_z_peak(&v, 0.001).0;
    assert!((z - 20.0).abs() < 1e-10);
}

#[test]
fn numerical_oracles_rfft_and_dct4() {
    let mut seed = 176u32;
    for n in [18usize, 128, 256, 960, 1024, 2048, 4096, 8192, 16384, 32768] {
        let x: Vec<f32> = (0..n)
            .map(|_| {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                (seed as i32) as f32 / 2147483648.0
            })
            .collect();
        let plan = RealFftPlan::new(n);
        let mut tmp = plan.make_scratch();
        let mut y = vec![Complex32::new(0.0, 0.0); n / 2 + 1];
        let mut rec = vec![0.0_f32; n];
        plan.process(&x, &mut y, &mut tmp);
        plan.process_inverse(&y, &mut rec, &mut tmp);
        let err = x
            .iter()
            .zip(&rec)
            .map(|(a, b)| (a - b).abs())
            .fold(0.0_f32, f32::max);
        assert!(err < 1e-4, "RFFT roundtrip error too large for N={n}: {err}");

        let mut dct_err = 0.0_f64;
        if n <= 2048 {
            let dct = Dct4Plan::new(n);
            let mut work = dct.make_scratch();
            dct.process(&x, &mut rec, &mut work);
            for (k, actual) in rec.iter().enumerate() {
                let v = x
                    .iter()
                    .enumerate()
                    .map(|(i, s)| {
                        *s as f64 * (PI / (n as f64) * (i as f64 + 0.5) * (k as f64 + 0.5)).cos()
                    })
                    .sum::<f64>()
                    * (2.0 / n as f64).sqrt();
                dct_err = dct_err.max((v - *actual as f64).abs());
            }
            assert!(dct_err < 1e-4, "DCT-IV error too large for N={n}: {dct_err}");
        }
        println!(
            "N={n}: max_RFFT_roundtrip={err:e}, max_DCT_vs_f64={:?}",
            (n <= 2048).then_some(dct_err)
        );
    }
}

#[test]
fn decimator_response_factor_2_and_4() {
    for m in [2usize, 4] {
        let h = decim_fir_f32(m);
        for f in [
            18000.0, 20000.0, 22050.0, 23040.0, 24000.0, 25000.0, 26000.0, 28000.0,
        ] {
            let g: f64 = h
                .iter()
                .enumerate()
                .map(|(i, s)| {
                    *s as f64
                        * (2.0 * PI * (i as f64 - (16 * m) as f64) * f / (48000.0 * m as f64))
                            .cos()
                })
                .sum();
            let db = 20.0 * g.abs().log10();
            println!("factor={m}, f={f}, gain_db={db:.4}");
            if f == 24000.0 {
                assert!(db > -20.0 && db < -6.0, "unexpected 24 kHz gain_db={db}");
            }
        }
    }
}

#[test]
fn lr_swap_invariance_quiet_floor_preecho_mgd_and_lattice() {
    // Part A: analyze_quiet_24bit_floor must be strictly L/R swap invariant and require
    // strict channel majority consensus (2/2 on stereo).
    let sr = 44100u32;
    let n_frames = 4096 + 512 * 120;
    let mut rng = DeterministicRng::new(17606);
    let mut p1 = 0.0_f64;
    let mut p2 = 0.0_f64;
    let mut p1_r = 0.0_f64;
    let mut p2_r = 0.0_f64;
    let mut lr_quiet = Vec::with_capacity(n_frames * 2);
    let mut rl_quiet = Vec::with_capacity(n_frames * 2);
    let mut both_lr_quiet = Vec::with_capacity(n_frames * 2);
    let mut both_rl_quiet = Vec::with_capacity(n_frames * 2);
    let minus_10db = 10.0_f64.powf(-10.0 / 20.0);
    for _ in 0..n_frames {
        let w_shaped = rng.next_normal() * 1.4e-4;
        let d1 = w_shaped - p1;
        p1 = w_shaped;
        let d2 = d1 - p2;
        p2 = d1;
        let ch_shaped = d2 as f32;
        let ch_lower_flat = (rng.next_normal() * 1.4e-4 * minus_10db) as f32;

        let w_shaped_r = rng.next_normal() * 1.4e-4;
        let d1_r = w_shaped_r - p1_r;
        p1_r = w_shaped_r;
        let d2_r = d1_r - p2_r;
        p2_r = d1_r;
        let ch_shaped_r = d2_r as f32;

        lr_quiet.push(ch_shaped);
        lr_quiet.push(ch_lower_flat);
        rl_quiet.push(ch_lower_flat);
        rl_quiet.push(ch_shaped);

        both_lr_quiet.push(ch_shaped);
        both_lr_quiet.push(ch_shaped_r);
        both_rl_quiet.push(ch_shaped_r);
        both_rl_quiet.push(ch_shaped);
    }

    let res_lr = analyze_quiet_24bit_floor(&lr_quiet, 2, sr, false);
    let res_rl = analyze_quiet_24bit_floor(&rl_quiet, 2, sr, false);
    assert_eq!(res_lr, res_rl, "quiet 24-bit floor must be L/R invariant");
    assert_eq!(res_lr["noise_shaped_16_in_24"], false, "LR: {res_lr:?}");

    let res_both_lr = analyze_quiet_24bit_floor(&both_lr_quiet, 2, sr, false);
    let res_both_rl = analyze_quiet_24bit_floor(&both_rl_quiet, 2, sr, false);
    assert_eq!(res_both_lr, res_both_rl);
    assert_eq!(res_both_lr["noise_shaped_16_in_24"], true, "both shaped: {res_both_lr:?}");

    // Part B: compute_preecho_and_mgd (via analyze_flac_bytes) must evaluate active channels
    // symmetrically so L/R swap yields bit-exact pre_echo_ratio_db and mgd_hf_dispersion.
    let total_frames = (sr as usize) * 4;
    let sr_f = sr as f64;
    let mut rng_pe = DeterministicRng::new(17607);
    let mut transient_ch = vec![0.0_f64; total_frames];
    let mut flat_ch = vec![0.0_f64; total_frames];

    for i in 0..total_frames {
        let t = (i as f64) / sr_f;
        flat_ch[i] = 0.25 * (2.0 * PI * 330.0 * t).sin();
        transient_ch[i] = 0.25 * (2.0 * PI * 330.0 * t).sin() + 1.5e-4 * rng_pe.next_normal();
    }

    for burst_idx in 0..5usize {
        let center_ms = 500 + burst_idx * 600;
        let center = (center_ms * sr as usize) / 1000;
        let pre_start = center.saturating_sub((12 * sr as usize) / 1000);
        let pre_end = center.saturating_sub((2 * sr as usize) / 1000);
        for slot in &mut transient_ch[pre_start..pre_end] {
            *slot += 0.004 * rng_pe.next_normal();
        }
        let atk_end = (center + (3 * sr as usize) / 1000).min(total_frames);
        for (offset, slot) in transient_ch[center..atk_end].iter_mut().enumerate() {
            let phase = offset as f64;
            let chirp = (2.0 * PI * (11000.0 + 1800.0 * phase / 132.0) * (phase / sr_f)).sin();
            *slot += 0.45 * chirp + 0.15 * rng_pe.next_normal();
        }
    }
    for (i, slot) in transient_ch.iter_mut().enumerate() {
        let t = (i as f64) / sr_f;
        let chirp_sweep = 0.0003 * (2.0 * PI * (12000.0 * t + 1800.0 * (2.0 * PI * 3.0 * t).sin())).sin();
        *slot = (*slot + chirp_sweep).clamp(-0.95, 0.95);
    }

    let mut lr_pe = Vec::with_capacity(total_frames * 2);
    let mut rl_pe = Vec::with_capacity(total_frames * 2);
    for i in 0..total_frames {
        lr_pe.push(transient_ch[i]);
        lr_pe.push(flat_ch[i]);
        rl_pe.push(flat_ch[i]);
        rl_pe.push(transient_ch[i]);
    }
    let opts = FlacEncodeOptions::new(sr, 2, 16);
    let res_pe_lr = analyze_flac_bytes(
        &encode_flac_f64(&lr_pe, &opts),
        "pe_lr.flac",
        SpectralMode::Full,
        None,
    );
    let res_pe_rl = analyze_flac_bytes(
        &encode_flac_f64(&rl_pe, &opts),
        "pe_rl.flac",
        SpectralMode::Full,
        None,
    );

    let pe_lr = res_pe_lr["esp"]["pre_echo_ratio_db"].as_f64().unwrap();
    let pe_rl = res_pe_rl["esp"]["pre_echo_ratio_db"].as_f64().unwrap();
    let mgd_lr = res_pe_lr["esp"]["mgd_hf_dispersion"].as_f64().unwrap();
    let mgd_rl = res_pe_rl["esp"]["mgd_hf_dispersion"].as_f64().unwrap();

    assert_eq!(pe_lr, pe_rl, "pre_echo_ratio_db must be L/R invariant");
    assert!(pe_lr > 5.0, "expected pre_echo_ratio_db > 5.0, got {pe_lr}");
    assert_eq!(mgd_lr, mgd_rl, "mgd_hf_dispersion must be L/R invariant");
    assert!(mgd_lr > 0.0, "expected mgd_hf_dispersion > 0.0, got {mgd_lr}");
}

#[test]
fn lr_antiphase_and_tiebreak_lattice_invariance() {
    let sr = 44100u32;
    let total_frames = sr as usize * 3;
    let sr_f = sr as f64;
    let mut rng = DeterministicRng::new(17608);

    // 1. Exact antiphase stereo (R = -L): canonical channel ordering and symmetric
    //    Side fallback must yield bit-exact verdict, score, and lattice metrics under L/R swap.
    let mut ch_base = Vec::with_capacity(total_frames);
    for i in 0..total_frames {
        let t = (i as f64) / sr_f;
        let env = 0.4 + 0.4 * (2.0 * PI * 0.9 * t).sin();
        let s = (env * (0.25 * (2.0 * PI * 440.0 * t).sin() + 0.08 * rng.next_normal()))
            .clamp(-0.92, 0.92);
        ch_base.push(s);
    }

    let mut anti_lr = Vec::with_capacity(total_frames * 2);
    let mut anti_rl = Vec::with_capacity(total_frames * 2);
    // 2. Equal-diff-energy distinct channels (R = reversed L): diff_energy ties within 1e-12,
    //    exercising symmetric tie-breaking and secondary channel probing under L/R swap.
    let mut tie_lr = Vec::with_capacity(total_frames * 2);
    let mut tie_rl = Vec::with_capacity(total_frames * 2);

    for i in 0..total_frames {
        let l = ch_base[i];
        let r_anti = -l;
        let r_rev = ch_base[total_frames - 1 - i];
        anti_lr.push(l);
        anti_lr.push(r_anti);
        anti_rl.push(r_anti);
        anti_rl.push(l);

        tie_lr.push(l);
        tie_lr.push(r_rev);
        tie_rl.push(r_rev);
        tie_rl.push(l);
    }

    let opts = FlacEncodeOptions::new(sr, 2, 16);
    for (name, buf_lr, buf_rl) in [
        ("antiphase", &anti_lr, &anti_rl),
        ("equal_diff_tie", &tie_lr, &tie_rl),
    ] {
        let r_lr = analyze_flac_bytes(
            &encode_flac_f64(buf_lr, &opts),
            &format!("{name}_lr.flac"),
            SpectralMode::Full,
            None,
        );
        let r_rl = analyze_flac_bytes(
            &encode_flac_f64(buf_rl, &opts),
            &format!("{name}_rl.flac"),
            SpectralMode::Full,
            None,
        );
        assert_eq!(r_lr["veredicto"], r_rl["veredicto"], "{name} veredicto");
        assert_eq!(r_lr["score"], r_rl["score"], "{name} score");
        for key in [
            "mdct_lattice_detected",
            "mdct_lattice_family",
            "mdct_lattice_snr",
            "celt_lattice_snr",
        ] {
            assert_eq!(
                r_lr["esp"][key], r_rl["esp"][key],
                "{name} esp.{key} mismatch"
            );
        }
    }
}
