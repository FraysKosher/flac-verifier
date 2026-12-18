// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 FLAC VERIFIER Contributors
//! Phase NH1 focused adversarial numerical hardening tests.
//!
//! Strictly separated into three independent layers:
//! 1. `internal_api_injection`: direct Rust API calls with synthetic/corrupted float slices.
//!    These tests prove API containment and NEVER claim reachability from valid integer FLACs.
//! 2. `ledger_invariants`: direct `ScoreLedger` / `calculate_score` invariants including
//!    non-finite votes/penalties and preservation of independent valid BDI evidence.
//! 3. `valid_flac_audio`: end-to-end tests on real RFC 9639 valid integer FLAC streams
//!    (silence, DC, zero-energy ultrasonic bands, ultra-low amplitude, full-scale extremes,
//!    short and 6-channel streams, and Stage 0.1 / V1 decision boundaries).

mod common;

use std::f64::consts::PI;

use flac_verifier_core::analyze_flac_bytes;
use flac_verifier_core::bits::round_half_even;
use flac_verifier_core::hires::{
    analyze_quiet_24bit_floor, assess_hires_authenticity, HiresMorphology,
};
use flac_verifier_core::spectral::{
    periodic_hann_f32, spectral_metrics_3a, spectrum_dbfs, white_noise_gain, SpectralMode,
};
use flac_verifier_core::verdict::{
    calculate_score, EvidenceFamily, EvidenceTier, FindingCode, ScoreLedger, Verdict,
};
use serde_json::{json, Map, Value};

use common::{
    encode_flac_f64, encode_flac_i32, gen_clean_stereo_program, DeterministicRng, FlacEncodeOptions,
};

// ─── 1. INTERNAL RUST API INJECTION TESTS (NOT VALID FLAC REPRODUCTION) ─────

mod internal_api_injection {
    use super::*;

    fn linear_freqs(sr: u32, nperseg: usize) -> Vec<f64> {
        let n_bins = nperseg / 2 + 1;
        (0..n_bins)
            .map(|i| (i as f64) * (sr as f64) / (nperseg as f64))
            .collect()
    }

    #[test]
    fn isolated_nan_inf_and_negative_power_injection_never_fabricates_cutoff_or_favorable_verdict() {
        let f = linear_freqs(96000, 4096);
        let w = periodic_hann_f32(4096);
        let g = white_noise_gain(4096, &w);
        let clean = vec![1e-6_f64; f.len()];

        for (label, bad_val, idx) in [
            ("single_nan_low", f64::NAN, 100usize),
            ("single_nan_audible", f64::NAN, 700usize),
            ("single_nan_ultrasonic", f64::NAN, 1400usize),
            ("single_pos_inf", f64::INFINITY, 1400usize),
            ("single_neg_inf", f64::NEG_INFINITY, 1400usize),
            ("single_negative_power", -1e-20_f64, 700usize),
        ] {
            let mut p = clean.clone();
            p[idx] = bad_val;
            let mut esp = spectral_metrics_3a(&f, &p, &p, 96000, true, &p, Some(&p), Some(&p), g);
            let err = esp.get("error").and_then(Value::as_str).unwrap_or("");
            assert!(
                err.starts_with("invalid "),
                "{label}: expected invalid error, got {err:?}"
            );
            assert_eq!(
                esp.get("ultrasonic_support_state").and_then(Value::as_str),
                Some("not_evaluable"),
                "{label}: expected not_evaluable"
            );
            let meta = json!({"sample_rate": 96000, "bits_per_sample": 24});
            let ev = calculate_score(meta.as_object().unwrap(), &mut esp, &Map::new());
            assert_eq!(ev.verdict, Verdict::Indeterminate, "{label}");
            assert_eq!(ev.score, 0.0, "{label}");
            assert!(ev.finding_codes.is_empty(), "{label}: {:?}", ev.finding_codes);
        }
    }

    #[test]
    fn mixed_valid_total_and_invalid_auxiliary_channels_preserves_independent_audible_evidence() {
        // Valid 44.1 kHz power_total with a genuine 15.5 kHz sharp brickwall cutoff,
        // paired with corrupted (NaN / negative) power_side and power_r.
        // The valid audible cutoff from power_total must survive while corrupted
        // Mid/Side and stereo separation must abstain neutrally (never fabricate
        // joint_stereo_collapse or favorable stereo separation votes).
        let f = linear_freqs(44100, 4096);
        let w = periodic_hann_f32(4096);
        let g = white_noise_gain(4096, &w);

        let mut p_tot = vec![1e-4_f64; f.len()];
        for (i, &hz) in f.iter().enumerate() {
            if hz > 15500.0 {
                p_tot[i] = 0.0; // Legitimate zero power above cutoff.
            }
        }
        // Out-of-band R corruption (bin 400 ~ 4.3 kHz, outside >15 kHz separation bands):
        // preserves both valid audible cutoff and valid stereo separation (0.0).
        let mut p_bad_oob = p_tot.clone();
        p_bad_oob[400] = f64::NAN;
        let esp_oob = spectral_metrics_3a(
            &f,
            &p_tot,
            &p_bad_oob,
            44100,
            true,
            &p_tot,
            Some(&p_tot),
            Some(&p_bad_oob),
            g,
        );
        assert!(esp_oob.get("error").is_some_and(Value::is_null));
        assert_eq!(esp_oob["corte_artificial"], true);
        assert_eq!(esp_oob["separacion_stereo"].as_f64(), Some(0.0));
        assert_eq!(esp_oob["sospecha_joint_stereo"], false);

        // In-band R corruption (bin 1550 ~ 16.7 kHz, inside (15, 18) kHz separation band):
        // marks stereo separation not_evaluable while STILL preserving valid audible cutoff.
        let mut p_bad_in = p_tot.clone();
        p_bad_in[1550] = f64::NAN;
        let mut esp = spectral_metrics_3a(
            &f,
            &p_tot,
            &p_bad_in,
            44100,
            true,
            &p_tot,
            Some(&p_tot),
            Some(&p_bad_in),
            g,
        );
        assert!(esp.get("error").is_some_and(Value::is_null));
        assert_eq!(esp["corte_artificial"], true);
        assert!(esp["separacion_stereo"].is_null());
        assert_eq!(esp["separacion_stereo_estado"], "not_evaluable");
        assert_eq!(esp["sospecha_joint_stereo"], false);

        let meta = json!({"sample_rate": 44100, "bits_per_sample": 16});
        let ev = calculate_score(meta.as_object().unwrap(), &mut esp, &Map::new());
        assert!(
            ev.finding_codes.iter().any(|c| c == "artificial_cutoff"),
            "valid audible cutoff must survive invalid side/R slices: {:?}",
            ev.finding_codes
        );
        assert!(
            !ev.finding_codes.iter().any(|c| c == "joint_stereo_collapse"),
            "invalid side slice must not fabricate joint_stereo_collapse"
        );
    }

    #[test]
    fn nh11_c7_out_of_band_right_nan_never_promotes_verdict_and_inband_abstains() {
        // Reproduce Astra C7: stereo 96 kHz spectrum with high/mid ratio = 0.03
        // (clean control: ProbablyLossless 10/13 = 0.7692307692307693).
        let f = linear_freqs(96000, 4096);
        let w = periodic_hann_f32(4096);
        let g = white_noise_gain(4096, &w);
        let meta = json!({"sample_rate": 96000, "bits_per_sample": 24});

        for ratio_val in [0.03_f64, 0.10_f64, 1.0_f64] {
            let t: Vec<f64> = f
                .iter()
                .map(|&hz| if hz > 18000.0 { 1e-6 * ratio_val } else { 1e-6 })
                .collect();
            let mut esp_clean =
                spectral_metrics_3a(&f, &t, &t, 96000, true, &t, Some(&t), Some(&t), g);
            let ev_clean = calculate_score(meta.as_object().unwrap(), &mut esp_clean, &Map::new());

            // Out-of-band perturbations (DC bin 0 and 10 kHz) must leave separation, votes,
            // score, and verdict bit-identical to the clean control.
            for oob_idx in [0usize, 427usize] {
                let mut r_oob = t.clone();
                r_oob[oob_idx] = f64::NAN;
                let mut esp_oob =
                    spectral_metrics_3a(&f, &t, &r_oob, 96000, true, &t, Some(&t), Some(&t), g);
                let ev_oob = calculate_score(meta.as_object().unwrap(), &mut esp_oob, &Map::new());
                assert_eq!(esp_oob["separacion_stereo"], esp_clean["separacion_stereo"]);
                assert!(esp_oob.get("separacion_stereo_estado").is_none());
                assert_eq!(ev_oob.verdict, ev_clean.verdict);
                assert_eq!(ev_oob.score, ev_clean.score);
            }

            // In-band perturbations (16 kHz and 20 kHz, inside separation bands) must NEVER
            // impute 0.0 and must NEVER promote ProbablyLossless -> GenuineLossless.
            for in_idx in [683usize, 854usize] {
                let mut r_in = t.clone();
                r_in[in_idx] = f64::NAN;
                let mut esp_in =
                    spectral_metrics_3a(&f, &t, &r_in, 96000, true, &t, Some(&t), Some(&t), g);
                let ev_in = calculate_score(meta.as_object().unwrap(), &mut esp_in, &Map::new());
                assert!(esp_in["separacion_stereo"].is_null());
                assert_eq!(esp_in["separacion_stereo_estado"], "not_evaluable");
                assert_eq!(ev_in.verdict, Verdict::Indeterminate);
                assert_eq!(ev_in.score, 0.0);
            }
        }

        // Fallback to L when power_mid is None must depend only on power_l, not power_r (out-of-band).
        let clean = vec![1e-6_f64; f.len()];
        let mut r_dc_bad = clean.clone();
        r_dc_bad[0] = f64::NAN;
        let mut esp_nomid =
            spectral_metrics_3a(&f, &clean, &r_dc_bad, 96000, true, &clean, None, Some(&clean), g);
        let ev_nomid = calculate_score(meta.as_object().unwrap(), &mut esp_nomid, &Map::new());
        assert_eq!(esp_nomid["separacion_stereo"].as_f64(), Some(0.0));
        assert_eq!(ev_nomid.verdict, Verdict::GenuineLossless);
    }

    #[test]
    fn mixed_valid_total_and_invalid_mid_on_hires_marks_ultrasonic_not_evaluable() {
        // Valid 96 kHz power_total, corrupted power_mid: even via direct public
        // spectral_metrics_3a (stage01_support = None), Hi-Res ultrasonic verification
        // must become not_evaluable so invalid mid power never produces GENUINE LOSSLESS.
        let f = linear_freqs(96000, 4096);
        let w = periodic_hann_f32(4096);
        let g = white_noise_gain(4096, &w);
        let p_tot = vec![1e-6_f64; f.len()];
        let mut p_mid_bad = p_tot.clone();
        p_mid_bad[1500] = -1e-9_f64;

        let mut esp = spectral_metrics_3a(
            &f,
            &p_tot,
            &p_tot,
            96000,
            true,
            &p_tot,
            Some(&p_mid_bad),
            Some(&p_tot),
            g,
        );
        assert!(esp.get("error").is_some_and(Value::is_null));
        assert_eq!(
            esp.get("ultrasonic_support_state").and_then(Value::as_str),
            Some("not_evaluable")
        );
        let meta = json!({"sample_rate": 96000, "bits_per_sample": 24});
        let ev = calculate_score(meta.as_object().unwrap(), &mut esp, &Map::new());
        assert_eq!(ev.verdict, Verdict::Indeterminate);
        assert_eq!(ev.score, 0.0);
    }

    #[test]
    fn legitimate_zero_ultrasonic_energy_remains_distinct_from_invalid_data() {
        // Exact 0.0 linear power above 22 kHz is legitimate zero power, NOT invalid data.
        let f = linear_freqs(96000, 4096);
        let w = periodic_hann_f32(4096);
        let g = white_noise_gain(4096, &w);
        let mut p = vec![1e-4_f64; f.len()];
        for (i, &hz) in f.iter().enumerate() {
            if hz > 22050.0 {
                p[i] = 0.0;
            }
        }
        let mut esp = spectral_metrics_3a(&f, &p, &p, 96000, true, &p, Some(&p), Some(&p), g);
        assert!(esp.get("error").is_some_and(Value::is_null));
        assert_eq!(esp["muro_brickwall_nyquist"], true);
        let meta = json!({"sample_rate": 96000, "bits_per_sample": 24});
        let ev = calculate_score(meta.as_object().unwrap(), &mut esp, &Map::new());
        assert_eq!(ev.verdict, Verdict::ProbableUpscale);
    }

    #[test]
    fn extreme_finite_amplitudes_subnormals_and_bad_freq_grids_stay_finite_and_safe() {
        let f = linear_freqs(96000, 4096);
        let w = periodic_hann_f32(4096);
        let g = white_noise_gain(4096, &w);

        // Overflow-safe spectrum_dbfs and spectral_metrics_3a on huge finite power (1e305, 1e306, f64::MAX).
        // C3 magnitude oracle: uniform spectrum must produce ratio ~ 1.0 and centroid ~ 24000 Hz.
        for huge_val in [1e305_f64, 1e306_f64, f64::MAX] {
            let huge = vec![huge_val; f.len()];
            let db = spectrum_dbfs(&huge, g);
            assert!(db.iter().all(|v| v.is_finite()));
            let esp_huge = spectral_metrics_3a(
                &f,
                &huge,
                &huge,
                96000,
                true,
                &huge,
                Some(&huge),
                Some(&huge),
                g,
            );
            assert!(esp_huge.get("error").is_some_and(Value::is_null));
            let r = esp_huge["ratio"].as_f64().unwrap();
            assert!(
                (r - 1.0).abs() < 1e-6,
                "uniform {huge_val:e}: expected ratio ~ 1.0, got {r}"
            );
            assert_eq!(esp_huge["ratio_aplica"], true);
            let c = esp_huge["centroide_hz"].as_f64().unwrap();
            assert!(
                (c - 24000.0).abs() < 1.0,
                "uniform {huge_val:e}: expected centroid ~ 24000 Hz, got {c}"
            );
        }

        // Unrepresentable ratio (> f64::MAX, e.g. 1e290 / 0.0 -> 1e320) must set ratio_aplica = false
        // instead of inverting physical meaning to ratio = 0.0 with ratio_aplica = true (C3).
        let t_ov: Vec<f64> = f
            .iter()
            .map(|&hz| if hz > 18000.0 { 1e290 } else { 0.0 })
            .collect();
        let clean_aux = vec![1e-6_f64; f.len()];
        let mut esp_ov = spectral_metrics_3a(
            &f,
            &clean_aux,
            &clean_aux,
            96000,
            true,
            &t_ov,
            Some(&clean_aux),
            Some(&clean_aux),
            g,
        );
        assert!(esp_ov["ratio"].is_null());
        assert_eq!(esp_ov["ratio_aplica"], false);
        assert_eq!(esp_ov["ratio_estado"], "not_evaluable");
        let meta_ov = json!({"sample_rate": 96000, "bits_per_sample": 24});
        let ev_ov = calculate_score(meta_ov.as_object().unwrap(), &mut esp_ov, &Map::new());
        assert_eq!(ev_ov.verdict, Verdict::Indeterminate);
        assert_eq!(ev_ov.score, 0.0);

        // C6: degenerate windows must return NaN gain (never 1.0); round_half_even must not
        // wrap ndigits as i32 when ndigits > 308.
        assert!(white_noise_gain(0, &[]).is_nan());
        assert!(white_noise_gain(4096, &vec![0.0_f32; 4096]).is_nan());
        assert!(white_noise_gain(2, &[1.0_f32, -1.0_f32]).is_nan());
        assert!(white_noise_gain(96000, &w).is_nan());
        assert_eq!(round_half_even(0.75, 2_147_483_648), 0.75);
        assert!(round_half_even(1e306_f64, 4).is_finite());
        assert!(round_half_even(f64::NAN, 4).is_nan());

        // C5: Zero-step or duplicate frequency grid must be rejected consistently by both
        // spectral_metrics_3a and assess_hires_authenticity.
        let dup_freqs = vec![1000.0_f64; 32];
        let spec = vec![-60.0_f64; 32];
        let res_dup = assess_hires_authenticity(&dup_freqs, &spec, 96000, Some(f64::NAN), Some(f64::INFINITY));
        assert_eq!(res_dup.morphology, HiresMorphology::NotApplicable);

        let mut dup_bin1 = linear_freqs(96000, 4096);
        dup_bin1[1] = 0.0;
        let esp_dup1 = spectral_metrics_3a(
            &dup_bin1,
            &clean_aux,
            &clean_aux,
            96000,
            true,
            &clean_aux,
            Some(&clean_aux),
            Some(&clean_aux),
            g,
        );
        assert!(esp_dup1
            .get("error")
            .and_then(Value::as_str)
            .is_some_and(|s| s.starts_with("invalid ")));

        let mut nan_freqs = linear_freqs(96000, 4096);
        nan_freqs[50] = f64::NAN;
        let esp_nan_f = spectral_metrics_3a(&nan_freqs, &clean_aux, &clean_aux, 96000, true, &clean_aux, None, None, g);
        assert!(esp_nan_f.get("error").and_then(Value::as_str).is_some_and(|s| s.starts_with("invalid ")));

        // Non-finite samples passed directly to analyze_quiet_24bit_floor must stay neutral.
        let mut q_audio = vec![1e-4_f32; 48000];
        q_audio[1000] = f32::NAN;
        let q_res = analyze_quiet_24bit_floor(&q_audio, 1, 44100, false);
        assert_eq!(q_res["noise_shaped_16_in_24"], false);
    }
}

// ─── 2. LEDGER & SCORING INVARIANTS ──────────────────────────────────────────

mod ledger_invariants {
    use super::*;

    #[test]
    fn score_ledger_never_turns_non_finite_votes_or_penalties_into_favorable_or_adverse_verdict() {
        for (votes, max_votes, pen) in [
            (f64::NAN, 10.0, 0.0),
            (10.0, f64::NAN, 0.0),
            (10.0, 10.0, f64::NAN),
            (f64::INFINITY, 10.0, 0.0),
            (10.0, f64::INFINITY, 0.0),
            (10.0, 10.0, f64::INFINITY),
            (10.0, 10.0, f64::NEG_INFINITY),
            (0.0, 1.0, -1.0),
            (1.0, 1.0, -1.0),
            (0.0, 0.0, 0.0),
            (1.0, -5.0, 0.0),
        ] {
            let mut ledger = ScoreLedger::new();
            ledger.add_votes(votes, max_votes);
            if pen != 0.0 || pen.is_nan() {
                ledger.penalize(
                    "synthetic non-finite penalty check",
                    pen,
                    true,
                    Some(EvidenceFamily::SpectralCutoff),
                    Some(EvidenceTier::HardProof),
                    Some(FindingCode::ArtificialCutoff),
                );
            }
            let ev = ledger.evaluate();
            assert_eq!(
                ev.verdict,
                Verdict::Indeterminate,
                "votes={votes} max={max_votes} pen={pen}"
            );
            assert_eq!(ev.score, 0.0);
        }
    }

    #[test]
    fn invalid_spectral_error_preserves_independent_bdi_findings_in_calculate_score() {
        let meta = json!({"sample_rate": 96000, "bits_per_sample": 24});
        let mut esp = Map::new();
        esp.insert(
            "error".into(),
            json!("invalid non-finite or negative spectral input data"),
        );
        esp.insert("ultrasonic_support_state".into(), json!("not_evaluable"));

        let bdi = json!({
            "aplica": true,
            "lsbs": "empty",
            "fraccion_16bit_grid": 100.0,
            "resolucion_efectiva_bits": 16,
            "forense_bits": {
                "es_padded_16_en_24": true,
                "trailing_zeros_lsb": 8,
                "es_24bit_escalado_en_peine": false,
                "es_16bit_dither_en_24": false
            }
        });
        let ev = calculate_score(
            meta.as_object().unwrap(),
            &mut esp,
            bdi.as_object().unwrap(),
        );
        assert_eq!(ev.verdict, Verdict::Indeterminate);
        assert_eq!(ev.score, 0.0);
        assert!(ev.corroborated);
        assert!(
            ev.finding_codes.iter().any(|c| c == "padded_16_in_24"),
            "independent BDI proof must remain recorded even when spectrum is invalid: {:?}",
            ev.finding_codes
        );
        assert!(ev.families.iter().any(|f| f == "bit_depth_container"));
    }
}

// ─── 3. VALID INTEGER FLAC AUDIO TESTS ───────────────────────────────────────

mod valid_flac_audio {
    use super::*;

    fn assert_all_numbers_finite_json(v: &Value) {
        match v {
            Value::Number(n) => {
                assert!(n.as_f64().is_some_and(f64::is_finite), "non-finite JSON number: {n}");
            }
            Value::Array(arr) => {
                for item in arr {
                    assert_all_numbers_finite_json(item);
                }
            }
            Value::Object(map) => {
                for val in map.values() {
                    assert_all_numbers_finite_json(val);
                }
            }
            _ => {}
        }
    }

    #[test]
    fn valid_flac_digital_silence_dc_ultralow_and_fullscale_extremes_stay_well_defined() {
        // 1. Absolute digital silence (16-bit & 24-bit Hi-Res).
        let silence_16 = vec![0i32; 44100 * 2 * 2];
        let res_sil = analyze_flac_bytes(
            &encode_flac_i32(&silence_16, &FlacEncodeOptions::new(44100, 2, 16)),
            "silence_16.flac",
            SpectralMode::Full,
            None,
        );
        assert_all_numbers_finite_json(&res_sil);
        assert!(
            res_sil.get("error").and_then(Value::as_str).is_some()
                || res_sil["veredicto"] == "indeterminate",
            "digital silence must never certify lossless or upscale: {res_sil}"
        );

        // 2. Pure DC signal (constant non-zero integer value across all frames).
        let dc_24 = vec![100_000i32; 96000 * 2];
        let res_dc = analyze_flac_bytes(
            &encode_flac_i32(&dc_24, &FlacEncodeOptions::new(96000, 2, 24)),
            "dc_96k.flac",
            SpectralMode::Full,
            None,
        );
        assert_all_numbers_finite_json(&res_dc);
        assert_ne!(res_dc["veredicto"], "GENUINE LOSSLESS");
        assert_ne!(res_dc["veredicto"], "PROBABLY LOSSLESS");

        // 3. Extremely low amplitude (1-LSB alternating +/-1 in 24-bit 96 kHz).
        let mut tiny_24 = Vec::with_capacity(96000 * 2 * 2);
        let mut rng = DeterministicRng::new(180501);
        for _ in 0..(96000 * 2) {
            let s = if (rng.next_u64() & 1) == 0 { 1i32 } else { -1i32 };
            tiny_24.push(s);
            tiny_24.push(-s);
        }
        let res_tiny = analyze_flac_bytes(
            &encode_flac_i32(&tiny_24, &FlacEncodeOptions::new(96000, 2, 24)),
            "tiny_1lsb_96k.flac",
            SpectralMode::Full,
            None,
        );
        assert_all_numbers_finite_json(&res_tiny);
        assert_eq!(res_tiny["esp"]["ultrasonic_support_state"], "insufficient_support");
        assert_eq!(res_tiny["veredicto"], "indeterminate");

        // 4. Maximum representable full-scale integer extremes (24-bit and 32-bit).
        let mut max_24 = Vec::with_capacity(48000 * 2 * 2);
        let mut rng2 = DeterministicRng::new(180502);
        for i in 0..(48000 * 2) {
            let sign = if (rng2.next_u64() & 1) == 0 { 1 } else { -1 };
            let v = if sign > 0 { (1 << 23) - 1 } else { -(1 << 23) };
            let v_r = if (i % 3) == 0 { -v } else { v };
            max_24.push(v);
            max_24.push(v_r);
        }
        let res_max24 = analyze_flac_bytes(
            &encode_flac_i32(&max_24, &FlacEncodeOptions::new(48000, 2, 24)),
            "max_24b_48k.flac",
            SpectralMode::Full,
            None,
        );
        assert_all_numbers_finite_json(&res_max24);
        assert!(res_max24["esp"]["error"].is_null());

        let mut max_32 = Vec::with_capacity(48000 * 2);
        for i in 0..48000 {
            let v = if (i & 1) == 0 { i32::MAX } else { i32::MIN };
            max_32.push(v);
            max_32.push(if (i % 5) == 0 { i32::MIN } else { i32::MAX });
        }
        let res_max32 = analyze_flac_bytes(
            &encode_flac_i32(&max_32, &FlacEncodeOptions::new(48000, 2, 32)),
            "max_32b_48k.flac",
            SpectralMode::Full,
            None,
        );
        assert_all_numbers_finite_json(&res_max32);
        assert!(res_max32["esp"]["error"].is_null());
    }

    #[test]
    fn valid_flac_short_and_multichannel_6ch_streams_are_finite_and_stable() {
        // Short signal (200 frames, shorter than 4096 STFT).
        let mut short_sig = Vec::with_capacity(200 * 2);
        for i in 0..200 {
            let s = (0.3 * (2.0 * PI * 1000.0 * (i as f64) / 44100.0).sin() * 32767.0) as i32;
            short_sig.push(s);
            short_sig.push(-s);
        }
        let res_short = analyze_flac_bytes(
            &encode_flac_i32(&short_sig, &FlacEncodeOptions::new(44100, 2, 16)),
            "short_200f.flac",
            SpectralMode::Full,
            None,
        );
        assert_all_numbers_finite_json(&res_short);

        // 6-channel 96 kHz / 24-bit stream with quiet LFE channel (ch 3) and active 5.0 channels.
        let sr = 96000u32;
        let n = sr as usize; // 1.0 s
        let mut mc = Vec::with_capacity(n * 6);
        let mut rng = DeterministicRng::new(180503);
        for i in 0..n {
            let t = (i as f64) / (sr as f64);
            let base = 0.20 * (2.0 * PI * 1200.0 * t).sin() + 0.08 * (2.0 * PI * 6500.0 * t).sin();
            for ch in 0..6 {
                let sample = if ch == 3 {
                    // LFE low-frequency only.
                    0.05 * (2.0 * PI * 60.0 * t).sin()
                } else {
                    (base + 0.04 * rng.next_f64_signed()).clamp(-0.95, 0.95)
                };
                mc.push(sample);
            }
        }
        let res_mc = analyze_flac_bytes(
            &encode_flac_f64(&mc, &FlacEncodeOptions::new(sr, 6, 24)),
            "mc_6ch_96k.flac",
            SpectralMode::Full,
            None,
        );
        assert_all_numbers_finite_json(&res_mc);
        assert_eq!(res_mc["esp"]["ultrasonic_support_state"], "valid");
        assert!(res_mc["esp"]["error"].is_null());

        // Clean standard 44.1 kHz / 16-bit regression anchor.
        let cd = gen_clean_stereo_program(44100, 2.0, 180504);
        let res_cd = analyze_flac_bytes(
            &encode_flac_f64(&cd, &FlacEncodeOptions::new(44100, 2, 16)),
            "clean_cd_anchor.flac",
            SpectralMode::Full,
            None,
        );
        assert_all_numbers_finite_json(&res_cd);
        assert_eq!(res_cd["veredicto"], "GENUINE LOSSLESS");
    }
}
