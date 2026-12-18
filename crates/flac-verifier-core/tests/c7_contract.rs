// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 FLAC VERIFIER Contributors
//! Ratified C7 semantic contract test (`C7_CONTRACT_RECONCILIATION.md` section 6)
//! using the frozen `probe_bm_comp_e76d_mid20_kaiser12` fixture from `nlab.json`.

use serde_json::{json, Map, Value};

use flac_verifier_core::verdict::{calculate_score, Verdict};

fn frozen_probe_bm_comp_e76d_mid20_kaiser12() -> Value {
    serde_json::from_str(
        r#"{
        "meta": {
            "bits_per_sample": 24,
            "canales": 2,
            "duracion": 20.0,
            "md5_hex": "acdd3cab6b0b23a262d5753dac7bb506",
            "sample_rate": 96000,
            "total_samples": 1920000,
            "valido": true,
            "vendor": "reference libFLAC 1.4.3 20230623"
        },
        "bdi": {
            "aplica": true,
            "conclusion": "Active LSBs (~24 of 24 effective bits): rules out grid upscaling, though bit activity alone does not prove lossless origin",
            "forense_bits": {
                "aplica": true,
                "dop_pares_inspeccionados": 0,
                "dop_ratio": 0.0,
                "es_16bit_dither_en_24": false,
                "es_24bit_escalado_en_peine": false,
                "es_flujo_dop": false,
                "es_padded_16_en_24": false,
                "lsb8_cajones_ocupados": 256,
                "lsb8_entropia_bits": 8.0,
                "lsb8_ocupacion_interior": 0.875,
                "muestras_pasaje_bajo": 102534,
                "paso_reticula_mediano": 1.0,
                "trailing_zeros_lsb": 0
            },
            "fraccion_16bit_grid": 9.8,
            "lsbs": "active",
            "resolucion_efectiva_bits": 24
        },
        "esp": {
            "_lab": {
                "acoustic_guard_triggered": false,
                "active_blocks_count": 8,
                "dsd_contradictory_cutoff": false,
                "dsd_masked_by_jump": false,
                "dsd_raw_monotonic": 0.3225806451612903,
                "dsd_raw_profile": null,
                "dsd_raw_rise_db": -74.33614077178765,
                "dsd_raw_slope_db_khz": -5.786349207400228,
                "dsd_state": "negative",
                "encodec_1200_detected_raw": false,
                "encodec_1200_dom_ok": false,
                "encodec_1200_dom_ratio": -0.3981009346321315,
                "encodec_1200_evaluated": true,
                "encodec_1200_h3": 0,
                "encodec_1200_hu": 0,
                "encodec_1200_peak_db": -1.6238204104438847,
                "encodec_1200_prominence_db": -1.8117305659491059,
                "encodec_1200_promoted": false,
                "encodec_1200_raw_z": -1.8544956671490043,
                "encodec_1200_upper_prominence_db": -0.8358155883494531,
                "folding_consistent_hits": 0,
                "folding_eligible_blocks": 8,
                "folding_extra_blocks_attempted": 0,
                "folding_persistence_passed": null,
                "folding_positive_blocks": 0,
                "folding_raw_corr": 0.12045805901288986,
                "folding_raw_pivot_hz": 11765.625,
                "folding_raw_z": 3.3279329098150168,
                "folding_skip_reason": null,
                "folding_skipped": false,
                "folding_state": "negative",
                "guard_reasons": [],
                "hires_raw_jump_db": 66.3185914008881,
                "iqr_fc_frames": 3684,
                "iqr_state": "ok",
                "lab_schema_version": "18.0-lab-1",
                "lattice_best_z_unclipped": 5.56455805944676,
                "lattice_candidate_evals": 38,
                "lattice_celt_coarse_gate_passed": false,
                "lattice_celt_raw_z": null,
                "lattice_celt_reported_z": 0.0,
                "lattice_early_return": false,
                "lattice_early_return_family": null,
                "lattice_effective_blocks": 1,
                "lattice_families_attempted": [
                    "MDCT-1024",
                    "PQMF-576",
                    "PQMF-32",
                    "MDCT-512",
                    "CELT-960",
                    "MDCT-2048"
                ],
                "lattice_grid_evals": 2,
                "lattice_insufficient_len_count": 0,
                "lattice_probe_count": 2,
                "lattice_skip_reason": null,
                "lattice_state": "negative",
                "lattice_unsupported_rate_count": 0,
                "lattice_wma_eligible": true,
                "lattice_wma_guard_passed": false,
                "lattice_wma_ran": true,
                "lattice_wma_raw_z": 4.159329925186017,
                "lattice_wma_z": 0.0,
                "mod_corr_audible_ultrasonic": 0.976438127197912,
                "mod_corr_diff_audible_ultrasonic": 0.9152691669098845,
                "mod_corr_diff_pair_count": 3683,
                "mod_corr_method": "levels+contiguous_first_diff",
                "n_stft_frames": 3694,
                "non_finite_count": 0,
                "raw_cutoff_class": "no_cutoff",
                "raw_cutoff_hz": null,
                "raw_iqr_corte_hz": 0.0,
                "raw_joint_stereo": false,
                "sbr_qmf_raw_corr": 0.07599660754203796,
                "sbr_qmf_raw_z": 4.505314517606446,
                "sbr_skip_reason": null,
                "sbr_skipped": false,
                "sbr_state": "negative",
                "sbr_suppressed_by_ceiling": false,
                "stationary_guard_triggered": false,
                "ultrasonic_abs_energy_db": -167.56733440327804,
                "ultrasonic_excess_p10_db": 11.159738072311626,
                "ultrasonic_flatness": 2.93141631894052e-05,
                "ultrasonic_flatness_source": "mid",
                "ultrasonic_frame_count": 3692,
                "ultrasonic_p10_db": -172.49771205432722,
                "ultrasonic_p50_db": -168.37793799248726,
                "ultrasonic_p90_db": -161.3379739820156,
                "ultrasonic_support_state": "ok",
                "vocoder_hf_active_mask_triggered": false,
                "vocoder_hf_active_ratio": 1.0,
                "vocoder_masked_ph_diff": -0.041913953344818455,
                "vocoder_raw_cb_diff": -1.777209438383541,
                "vocoder_raw_comb_diff": 1.4392393185377865,
                "vocoder_raw_hf_comb_spacing_hz": 137.93103448275863,
                "vocoder_raw_hf_comb_z": 4.22977426849988,
                "vocoder_raw_ph_diff": -0.041913953344818455,
                "vocoder_second_block_attempted": false,
                "vocoder_second_block_encodec_z": null,
                "vocoder_second_block_outcome": "not_attempted",
                "vocoder_second_block_raw_hf_comb_z": null,
                "vocoder_second_block_raw_ph_diff": null,
                "vocoder_skip_reason": null,
                "vocoder_skipped": false,
                "vocoder_state": "negative"
            },
            "brecha_modulacion_20k_db": 0.0,
            "brecha_p90_p10_agudos_db": 23.97,
            "caida_modulacion_20k_db": 0.0,
            "caida_opus_20k_db": 2.83,
            "caida_side_agudos_db": 2.01,
            "celt_lattice_snr": 0.0,
            "centroide_hz": 235.4,
            "clase_corte": "no_cutoff",
            "clipping_eventos": 0,
            "clipping_fraccion_cortos": 0.0,
            "clipping_longitud_media": 0.0,
            "clipping_mastering_limitador": false,
            "clipping_racha_maxima": 0,
            "clipping_reconstruccion_lossy": false,
            "corr_env_excitador": 0.8789,
            "correlacion_espejo_22k": 0.946,
            "corroboracion_multifamilia": false,
            "corte_artificial": false,
            "corte_detectado": false,
            "decaimiento_acustico_suave": true,
            "delta_corte_ms_hz": 0.0,
            "distancia_nyquist": null,
            "error": null,
            "es_dual_mono": false,
            "es_estacionario": false,
            "es_transferencia_dsd": false,
            "espectrograma": null,
            "espejo_aliasing_detectado": false,
            "familias_evidencia_lossy": [
                "spectral_cutoff"
            ],
            "finding_codes": [
                "hires_no_ultrasonic"
            ],
            "frecuencia_corte": null,
            "gradiente_borde_db_khz": 11.04,
            "gradiente_nyquist_db_khz": 7.59,
            "ipd_phase_lock_hf": 0.1783,
            "iqr_corte_hz": 0.0,
            "islas_mdct_sfb21": false,
            "mdct_lattice_detected": false,
            "mdct_lattice_family": null,
            "mdct_lattice_snr": 2.9,
            "mgd_hf_dispersion": 2.4058,
            "modulacion_psicoacustica_20k": false,
            "msc_hi": 0.2238,
            "msc_lo": 0.1009,
            "msc_step_hf": 0.1229,
            "muesca_excitador_db": 3.72,
            "muro_brickwall_nyquist": false,
            "native_24bit_analog_floor": false,
            "native_24bit_hf_tail": false,
            "neural_vocoder_detected": false,
            "noise_shaped_16_in_24": false,
            "nyquist": 48000,
            "perfil_dsd": null,
            "pre_echo_ratio_db": 0.0,
            "quiet_hf_flatness": 0.0,
            "quiet_hf_floor_dbfs": null,
            "quiet_hf_slope_db": 0.0,
            "ratio": 0.007092870913705473,
            "ratio_apagado_sfb21": 0.0,
            "ratio_aplica": true,
            "ratio_huecos_mdct": 0.0,
            "rolloff_analogico_genuino": false,
            "rolloff_banda_limitada_genuina": false,
            "salto_ultrasonico_db": 66.32,
            "sbr_qmf_correlacion": 0.0,
            "sbr_qmf_detectado": false,
            "sbr_qmf_z": 0.0,
            "separacion_stereo": 0.0016652101546784156,
            "sospecha_corte_opus_20k": false,
            "sospecha_excitador_armonico": false,
            "sospecha_joint_stereo": false,
            "spectral_folding_corr": 0.1205,
            "spectral_folding_detected": false,
            "spectral_folding_pivot_hz": 11765.6,
            "spectral_folding_z": 3.33,
            "stereo_phase_coupling": false,
            "techo_hz": 19992,
            "techo_rel_nyquist": 0.4165,
            "ultrasonic_diff_pairs": 3683,
            "ultrasonic_diff_support_state": "valid",
            "ultrasonic_spectral_valid_frames": 3692,
            "ultrasonic_support_state": "valid",
            "ultrasonic_valid_frames": 3692,
            "var_alta_db": 1301.5887312880322,
            "vocoder_comb_spacing_hz": 137.93,
            "vocoder_hf_comb_z": 4.23,
            "vocoder_phase_coh_diff": -0.0419
        }
    }"#,
    )
    .expect("valid frozen probe JSON")
}

#[test]
fn c7_ratified_uncorroborated_adverse_pair() {
    let fixture = frozen_probe_bm_comp_e76d_mid20_kaiser12();
    let meta: &Map<String, Value> = fixture["meta"].as_object().unwrap();
    let bdi: &Map<String, Value> = fixture["bdi"].as_object().unwrap();
    let base_esp: &Map<String, Value> = fixture["esp"].as_object().unwrap();

    const SEP_ABSTENTION_NOTE: &str =
        "Stereo separation verification abstained: invalid channel data in separation bands";

    for invalid in [false, true] {
        let mut esp = base_esp.clone();
        if invalid {
            esp.insert("separacion_stereo".to_string(), Value::Null);
            esp.insert(
                "separacion_stereo_estado".to_string(),
                json!("not_evaluable"),
            );
        }

        let eval = calculate_score(meta, &mut esp, bdi);
        assert_eq!(eval.verdict, Verdict::Suspicious, "invalid={invalid}: {eval:?}");
        assert!(
            (eval.score - 0.50).abs() < 1e-12,
            "invalid={invalid}: expected score 0.50, got {}",
            eval.score
        );
        assert!(!eval.corroborated, "invalid={invalid}: must stay uncorroborated");
        assert_eq!(
            eval.finding_codes,
            vec!["hires_no_ultrasonic".to_string()],
            "invalid={invalid}: unexpected finding_codes"
        );

        if invalid {
            assert!(
                eval.notes.iter().any(|n| n == SEP_ABSTENTION_NOTE),
                "invalid=true must emit stereo separation abstention note: {:?}",
                eval.notes
            );
        } else {
            assert!(
                !eval.notes.iter().any(|n| n.contains("Stereo separation verification abstained")),
                "invalid=false must not emit stereo separation abstention note: {:?}",
                eval.notes
            );
        }
    }
}
