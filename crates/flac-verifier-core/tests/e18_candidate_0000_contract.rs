// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 FLAC VERIFIER Contributors
//! Permanent Engine 18 Phase 5 contract regression tests for candidate `0000`
//! (`H02.1 + NH1.1`, branched from `52c9b1fbfce4e940e4664279a9b77106875eab06`).
//!
//! These tests enforce the non-negotiable baseline invariants of configuration
//! `0000`: CE2 `partial_lsbs` preservation, `HardProof` and monofamily lattice
//! sensitivity, H04-A splice distinction (`empty` + `gain_comb_24`), inactive
//! factor `D` (`LSC` + soft `CNB` corroboration), NH1.1 C4 ledger finiteness,
//! and strict exclusion of factorial flags and `cluster_gap` from `verdict.rs`.

use std::fs;
use std::path::PathBuf;

use serde_json::{json, Map, Value};

use flac_verifier_core::verdict::{
    calculate_score, EvidenceFamily, EvidenceTier, FindingCode, ScoreLedger, Verdict,
};

fn meta_24bit(sr: i64) -> Map<String, Value> {
    serde_json::from_value(json!({
        "sample_rate": sr,
        "bits_per_sample": 24,
        "canales": 2,
        "duracion": 180.0
    }))
    .unwrap()
}

fn meta_cd_16bit() -> Map<String, Value> {
    serde_json::from_value(json!({
        "sample_rate": 44100,
        "bits_per_sample": 16,
        "canales": 2,
        "duracion": 180.0
    }))
    .unwrap()
}

fn clean_spectrum(sr: i64) -> Map<String, Value> {
    let nyq = (sr as f64) / 2.0;
    serde_json::from_value(json!({
        "error": null,
        "techo_hz": nyq,
        "techo_rel_nyquist": 1.0,
        "clase_corte": "no_cutoff",
        "corte_detectado": false,
        "frecuencia_corte": null,
        "distancia_nyquist": null,
        "corte_artificial": false,
        "ratio": 1.0,
        "ratio_aplica": true,
        "var_alta_db": 45.0,
        "separacion_stereo": 0.95
    }))
    .unwrap()
}

fn bdi_active_24() -> Map<String, Value> {
    serde_json::from_value(json!({
        "aplica": true,
        "lsbs": "active",
        "resolucion_efectiva_bits": 24,
        "forense_bits": {
            "aplica": true,
            "es_padded_16_en_24": false,
            "es_16bit_dither_en_24": false,
            "es_24bit_escalado_en_peine": false,
            "es_flujo_dop": false
        }
    }))
    .unwrap()
}

fn bdi_na() -> Map<String, Value> {
    serde_json::from_value(json!({"aplica": false})).unwrap()
}

#[test]
fn ce2_partial_lsbs_and_gain_comb_preserves_probable_upscale() {
    let meta = meta_24bit(44100);
    let mut esp = clean_spectrum(44100);
    esp.insert("techo_hz".into(), json!(21500.0));
    esp.insert("techo_rel_nyquist".into(), json!(21500.0 / 22050.0));
    let bdi: Map<String, Value> = serde_json::from_value(json!({
        "aplica": true,
        "lsbs": "partial",
        "fraccion_16bit_grid": 85.0,
        "resolucion_efectiva_bits": 16,
        "forense_bits": {
            "aplica": true,
            "es_padded_16_en_24": false,
            "es_16bit_dither_en_24": false,
            "es_24bit_escalado_en_peine": true,
            "paso_reticula_mediano": 256.0
        }
    }))
    .unwrap();

    let ev = calculate_score(&meta, &mut esp, &bdi);
    assert_eq!(
        ev.finding_codes,
        vec!["partial_lsbs".to_string(), "gain_comb_24".to_string()]
    );
    assert!(ev.corroborated);
    assert!((ev.score - 0.45).abs() < 1e-12, "got score {}", ev.score);
    assert_eq!(ev.verdict, Verdict::ProbableUpscale);
}

#[test]
fn baseline_0000_preserves_empty_lsbs_gain_comb_and_splice_distinction() {
    let meta = meta_24bit(44100);

    // 1. Spliced grid (empty LSBs + gain_comb_24): candidate 0000 preserves both findings and
    //    additive severity (PROBABLE UPSCALE 0.20), proving factors G and A are inactive.
    let mut esp_grid = clean_spectrum(44100);
    esp_grid.insert("techo_hz".into(), json!(21500.0));
    esp_grid.insert("techo_rel_nyquist".into(), json!(21500.0 / 22050.0));
    let bdi_grid: Map<String, Value> = serde_json::from_value(json!({
        "aplica": true,
        "lsbs": "empty",
        "fraccion_16bit_grid": 97.77,
        "resolucion_efectiva_bits": 16,
        "forense_bits": {
            "aplica": true,
            "es_padded_16_en_24": false,
            "es_16bit_dither_en_24": false,
            "es_24bit_escalado_en_peine": true,
            "paso_reticula_mediano": 241.68,
            "lsb8_ocupacion_interior": 0.01
        }
    }))
    .unwrap();
    let ev_grid = calculate_score(&meta, &mut esp_grid, &bdi_grid);
    assert_eq!(
        ev_grid.finding_codes,
        vec!["empty_lsbs".to_string(), "gain_comb_24".to_string()]
    );
    assert!(ev_grid.corroborated);
    assert!(
        (ev_grid.score - 0.20).abs() < 1e-12,
        "got score {}",
        ev_grid.score
    );
    assert_eq!(ev_grid.verdict, Verdict::ProbableUpscale);

    // 2. Random splice (empty LSBs without gain_comb_24): remains distinct at SUSPICIOUS 0.60.
    let mut esp_rand = clean_spectrum(44100);
    esp_rand.insert("techo_hz".into(), json!(21500.0));
    esp_rand.insert("techo_rel_nyquist".into(), json!(21500.0 / 22050.0));
    let bdi_rand: Map<String, Value> = serde_json::from_value(json!({
        "aplica": true,
        "lsbs": "empty",
        "fraccion_16bit_grid": 97.77,
        "resolucion_efectiva_bits": 16,
        "forense_bits": {
            "aplica": true,
            "es_padded_16_en_24": false,
            "es_16bit_dither_en_24": false,
            "es_24bit_escalado_en_peine": false,
            "lsb8_ocupacion_interior": 0.01
        }
    }))
    .unwrap();
    let ev_rand = calculate_score(&meta, &mut esp_rand, &bdi_rand);
    assert_eq!(ev_rand.finding_codes, vec!["empty_lsbs".to_string()]);
    assert!(
        (ev_rand.score - 0.60).abs() < 1e-12,
        "got score {}",
        ev_rand.score
    );
    assert_eq!(ev_rand.verdict, Verdict::Suspicious);
}

#[test]
fn baseline_0000_preserves_lsc_and_soft_cnb_corroboration_without_factor_d() {
    let mut ledger = ScoreLedger::new();
    ledger.add_votes(5.0, 10.0);
    ledger.penalize(
        "low spectral ceiling",
        0.40,
        true,
        Some(EvidenceFamily::SpectralCutoff),
        Some(EvidenceTier::SoftBlocking),
        Some(FindingCode::LowSpectralCeiling),
    );
    ledger.penalize(
        "container not backed",
        0.25,
        true,
        Some(EvidenceFamily::BitDepthContainer),
        Some(EvidenceTier::SoftBlocking),
        Some(FindingCode::ContainerNotBacked),
    );

    let ev = ledger.evaluate();
    assert!(
        ev.corroborated,
        "candidate 0000 must retain soft CNB family corroboration (factor D deferred): {ev:?}"
    );
    assert_eq!(
        ev.families,
        vec![
            "spectral_cutoff".to_string(),
            "bit_depth_container".to_string()
        ]
    );
    assert_eq!(
        ev.finding_codes,
        vec![
            "low_spectral_ceiling".to_string(),
            "container_not_backed".to_string()
        ]
    );
    assert_eq!(ev.verdict, Verdict::ProbableUpscale);
}

#[test]
fn baseline_0000_preserves_hard_proof_and_monofamily_lattice_sensitivity() {
    // 1. Monofamily filterbank_lattice hard proof remains PROBABLE UPSCALE.
    let mut esp_lat = clean_spectrum(44100);
    esp_lat.insert("mdct_lattice_detected".into(), json!(true));
    esp_lat.insert("mdct_lattice_family".into(), json!("MDCT-1024 (Vorbis/AAC)"));
    esp_lat.insert("mdct_lattice_snr".into(), json!(14.0));
    let ev_lat = calculate_score(&meta_cd_16bit(), &mut esp_lat, &bdi_na());
    assert_eq!(ev_lat.verdict, Verdict::ProbableUpscale);
    assert!(ev_lat.corroborated);
    assert_eq!(ev_lat.families, vec!["filterbank_lattice".to_string()]);
    assert!(ev_lat
        .finding_codes
        .contains(&FindingCode::LappedCodecLattice.as_str().to_string()));

    // 2. HardProof far_cutoff + container_not_backed on 24-bit remains PROBABLE UPSCALE.
    let mut esp_far = clean_spectrum(48000);
    esp_far.insert("techo_hz".into(), json!(11000.0));
    esp_far.insert("techo_rel_nyquist".into(), json!(11000.0 / 24000.0));
    esp_far.insert("clase_corte".into(), json!("far_cutoff"));
    esp_far.insert("corte_detectado".into(), json!(true));
    esp_far.insert("frecuencia_corte".into(), json!(11000.0));
    esp_far.insert("distancia_nyquist".into(), json!(13000.0));
    esp_far.insert("corte_artificial".into(), json!(true));
    let ev_far = calculate_score(&meta_24bit(48000), &mut esp_far, &bdi_active_24());
    assert_eq!(ev_far.verdict, Verdict::ProbableUpscale);
    assert!(ev_far.corroborated);
    assert!(ev_far
        .finding_codes
        .contains(&FindingCode::ContainerNotBacked.as_str().to_string()));
}

#[test]
fn baseline_0000_preserves_nh11_c4_ledger_finiteness_and_non_negativity() {
    for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -0.01] {
        for bad_first in [false, true] {
            for (code, fam) in [
                (FindingCode::HiresNoUltrasonic, EvidenceFamily::SpectralCutoff),
                (FindingCode::Padded16In24, EvidenceFamily::BitDepthContainer),
                (FindingCode::CutoffJitter, EvidenceFamily::TemporalModulation),
            ] {
                let mut ledger = ScoreLedger::new();
                ledger.add_votes(10.0, 10.0);
                if bad_first {
                    ledger.penalize("bad", bad, true, Some(fam), None, Some(code));
                    ledger.penalize("valid", 0.40, true, Some(fam), None, Some(code));
                } else {
                    ledger.penalize("valid", 0.40, true, Some(fam), None, Some(code));
                    ledger.penalize("bad", bad, true, Some(fam), None, Some(code));
                }
                let ev = ledger.evaluate();
                assert_eq!(
                    ev.verdict,
                    Verdict::Indeterminate,
                    "bad={bad:?} bad_first={bad_first} code={code:?}: {ev:?}"
                );
                assert_eq!(ev.score, 0.0);
            }
        }
    }
}

#[test]
fn candidate_0000_hygiene_excludes_factorial_flags_and_cluster_gap() {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let core_toml =
        fs::read_to_string(manifest_dir.join("Cargo.toml")).expect("read core Cargo.toml");
    let verdict_rs =
        fs::read_to_string(manifest_dir.join("src").join("verdict.rs")).expect("read verdict.rs");

    for forbidden_feature in [
        "factor-g-ceil",
        "factor-cnb-dedup",
        "factor-g-bits",
        "factor-h04-a",
    ] {
        assert!(
            !core_toml.contains(forbidden_feature),
            "candidate 0000 Cargo.toml must not define {forbidden_feature}"
        );
        assert!(
            !verdict_rs.contains(forbidden_feature),
            "candidate 0000 verdict.rs must not reference {forbidden_feature}"
        );
    }

    assert!(
        !verdict_rs.contains("cluster_gap") && !verdict_rs.contains("cluster-gap"),
        "candidate 0000 verdict.rs must not reference cluster_gap"
    );
}
