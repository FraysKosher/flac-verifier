// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 FLAC VERIFIER Contributors
//! Systematic tests for the Engine 17.6 verdict tree, Rules 1-6, exemptions,
//! finding attribution, banker's rounding, and all 5 album-coherence scenarios.

use serde_json::{json, Map, Value};

use flac_verifier_core::bits::round_half_even;
use flac_verifier_core::verdict::{
    apply_album_coherence, calculate_score, finalize_track_verdict, FindingCode, Verdict,
};

fn cd_meta() -> Map<String, Value> {
    serde_json::from_value(json!({
        "sample_rate": 44100,
        "bits_per_sample": 16,
        "canales": 2,
        "duracion": 180.0
    }))
    .unwrap()
}

fn hires_meta(sr: i64, bits: i64) -> Map<String, Value> {
    serde_json::from_value(json!({
        "sample_rate": sr,
        "bits_per_sample": bits,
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

fn bdi_na() -> Map<String, Value> {
    serde_json::from_value(json!({"aplica": false})).unwrap()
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

fn make_track_result(
    path: &str,
    meta: Map<String, Value>,
    esp: Map<String, Value>,
    bdi: Map<String, Value>,
) -> Value {
    let mut obj: Map<String, Value> = serde_json::from_value(json!({
        "archivo": path.rsplit(['/', '\\']).next().unwrap_or(path),
        "ruta": path,
        "meta": meta,
        "esp": esp,
        "bdi": bdi,
        "md5": {"estado": "match"},
    }))
    .unwrap();
    finalize_track_verdict(&mut obj);
    Value::Object(obj)
}

#[test]
fn exemptions_acoustic_band_limited_analog_hires_and_dsd() {
    // 1. Acoustic smooth decay exemption on low-ceiling CD track
    let meta_cd = cd_meta();
    let mut esp_ac = clean_spectrum(44100);
    esp_ac.insert("techo_hz".into(), json!(12500.0));
    esp_ac.insert("techo_rel_nyquist".into(), json!(12500.0 / 22050.0));
    esp_ac.insert("decaimiento_acustico_suave".into(), json!(true));
    let ev_ac = calculate_score(&meta_cd, &mut esp_ac, &bdi_na());
    assert!(
        matches!(ev_ac.verdict, Verdict::GenuineLossless | Verdict::ProbablyLossless),
        "smooth acoustic decay must pass: {ev_ac:?}"
    );
    assert!(ev_ac.problems.is_empty());
    assert!(ev_ac.notes.iter().any(|n| n.contains("Acoustic")));

    // 2. Genuine band-limited archival / tape roll-off exemption
    let mut esp_bl = clean_spectrum(44100);
    esp_bl.insert("techo_hz".into(), json!(13000.0));
    esp_bl.insert("techo_rel_nyquist".into(), json!(13000.0 / 22050.0));
    esp_bl.insert("rolloff_banda_limitada_genuina".into(), json!(true));
    let ev_bl = calculate_score(&meta_cd, &mut esp_bl, &bdi_na());
    assert!(
        matches!(ev_bl.verdict, Verdict::GenuineLossless | Verdict::ProbablyLossless),
        "band-limited archival rolloff must pass: {ev_bl:?}"
    );
    assert!(ev_bl.problems.is_empty());
    assert!(ev_bl.notes.iter().any(|n| n.contains("analogue/archival")));

    // 3. Genuine analog Hi-Res master (96 kHz with smooth ultrasonic roll-off)
    let meta_hr = hires_meta(96000, 24);
    let mut esp_ana = clean_spectrum(96000);
    esp_ana.insert("techo_hz".into(), json!(21500.0));
    esp_ana.insert("techo_rel_nyquist".into(), json!(21500.0 / 48000.0));
    esp_ana.insert("clase_corte".into(), json!("far_cutoff"));
    esp_ana.insert("frecuencia_corte".into(), json!(21000.0));
    esp_ana.insert("distancia_nyquist".into(), json!(21000.0 / 48000.0));
    esp_ana.insert("rolloff_analogico_genuino".into(), json!(true));
    let ev_ana = calculate_score(&meta_hr, &mut esp_ana, &bdi_active_24());
    assert!(
        matches!(ev_ana.verdict, Verdict::GenuineLossless | Verdict::ProbablyLossless),
        "genuine analog Hi-Res rolloff must be exempted: {ev_ana:?}"
    );
    assert!(ev_ana.problems.is_empty());

    // 4. Genuine DSD/SACD transfer exemption
    let mut esp_dsd = clean_spectrum(88200);
    esp_dsd.insert("techo_hz".into(), json!(21200.0));
    esp_dsd.insert("techo_rel_nyquist".into(), json!(21200.0 / 44100.0));
    esp_dsd.insert("clase_corte".into(), json!("far_cutoff"));
    esp_dsd.insert("frecuencia_corte".into(), json!(21000.0));
    esp_dsd.insert("distancia_nyquist".into(), json!(21000.0 / 44100.0));
    esp_dsd.insert("es_transferencia_dsd".into(), json!(true));
    let ev_dsd = calculate_score(&hires_meta(88200, 24), &mut esp_dsd, &bdi_active_24());
    assert!(
        matches!(ev_dsd.verdict, Verdict::GenuineLossless | Verdict::ProbablyLossless),
        "DSD/SACD transfer must be exempted: {ev_dsd:?}"
    );
    assert!(ev_dsd.notes.iter().any(|n| n.contains("DSD/SACD")));

    // 5. Genuine Hi-Res 96 kHz with ultrasonic content >= 23 kHz
    let mut esp_hr = clean_spectrum(96000);
    esp_hr.insert("techo_hz".into(), json!(38000.0));
    esp_hr.insert("techo_rel_nyquist".into(), json!(38000.0 / 48000.0));
    let ev_hr = calculate_score(&meta_hr, &mut esp_hr, &bdi_active_24());
    assert_eq!(ev_hr.verdict, Verdict::GenuineLossless);
    assert!(ev_hr.problems.is_empty());
}

#[test]
fn cutoff_attribution_distinguishes_hires_upscale_cutoff_from_artificial_cutoff() {
    let meta_hr = hires_meta(96000, 24);

    // Source Nyquist boundary (22.05 kHz) in 96 kHz without lossy codec proof -> HiresUpscaleCutoff
    let mut esp_up = clean_spectrum(96000);
    esp_up.insert("techo_hz".into(), json!(22050.0));
    esp_up.insert("techo_rel_nyquist".into(), json!(22050.0 / 48000.0));
    esp_up.insert("clase_corte".into(), json!("far_cutoff"));
    esp_up.insert("frecuencia_corte".into(), json!(21800.0));
    esp_up.insert("distancia_nyquist".into(), json!(21800.0 / 48000.0));
    esp_up.insert("muro_brickwall_nyquist".into(), json!(true));
    esp_up.insert("gradiente_nyquist_db_khz".into(), json!(55.0));
    esp_up.insert("salto_ultrasonico_db".into(), json!(45.0));
    let ev_up = calculate_score(&meta_hr, &mut esp_up, &bdi_active_24());
    assert_eq!(ev_up.verdict, Verdict::ProbableUpscale);
    assert!(ev_up
        .finding_codes
        .contains(&FindingCode::HiresUpscaleCutoff.as_str().to_string()));
    assert!(!ev_up
        .finding_codes
        .contains(&FindingCode::ArtificialCutoff.as_str().to_string()));

    // Clear 16 kHz lossy cutoff in 44.1 kHz -> ArtificialCutoff
    let meta_cd = cd_meta();
    let mut esp_lossy = clean_spectrum(44100);
    esp_lossy.insert("techo_hz".into(), json!(16000.0));
    esp_lossy.insert("techo_rel_nyquist".into(), json!(16000.0 / 22050.0));
    esp_lossy.insert("clase_corte".into(), json!("far_cutoff"));
    esp_lossy.insert("frecuencia_corte".into(), json!(16000.0));
    esp_lossy.insert("distancia_nyquist".into(), json!(16000.0 / 22050.0));
    esp_lossy.insert("corte_artificial".into(), json!(true));
    let ev_lossy = calculate_score(&meta_cd, &mut esp_lossy, &bdi_na());
    assert!(ev_lossy
        .finding_codes
        .contains(&FindingCode::ArtificialCutoff.as_str().to_string()));
    assert!(!ev_lossy
        .finding_codes
        .contains(&FindingCode::HiresUpscaleCutoff.as_str().to_string()));
}

#[test]
fn bankers_rounding_to_4_decimals_and_multi_family_corroboration() {
    // Banker's rounding checks (round half to even)
    assert_eq!(round_half_even(0.12345, 4), 0.1234);
    assert_eq!(round_half_even(0.12355, 4), 0.1236);
    assert_eq!(round_half_even(0.5, 0), 0.0);
    assert_eq!(round_half_even(1.5, 0), 2.0);
    assert_eq!(round_half_even(2.5, 0), 2.0);

    // Two independent soft-blocking families corroborate -> allows PROBABLE UPSCALE
    let meta = cd_meta();
    let mut esp = clean_spectrum(44100);
    esp.insert("sospecha_joint_stereo".into(), json!(true));
    esp.insert("caida_side_agudos_db".into(), json!(14.0));
    esp.insert("ratio_huecos_mdct".into(), json!(0.25));
    let ev = calculate_score(&meta, &mut esp, &bdi_na());
    assert!(ev.corroborated, "2 independent families must corroborate: {ev:?}");
    assert!(ev.families.len() >= 2);
    // Score is rounded to <= 4 decimal places
    assert!((ev.score - round_half_even(ev.score, 4)).abs() < 1e-12);
}

#[test]
fn hard_proof_lattice_and_bit_depth_container_rules() {
    // Pillar 1 MDCT lattice hard proof forces PROBABLE UPSCALE
    let meta = cd_meta();
    let mut esp = clean_spectrum(44100);
    esp.insert("mdct_lattice_detected".into(), json!(true));
    esp.insert("mdct_lattice_family".into(), json!("MDCT-1024 (Vorbis/AAC)"));
    esp.insert("mdct_lattice_snr".into(), json!(14.5));
    let ev = calculate_score(&meta, &mut esp, &bdi_na());
    assert_eq!(ev.verdict, Verdict::ProbableUpscale);
    assert!(ev
        .finding_codes
        .contains(&FindingCode::LappedCodecLattice.as_str().to_string()));

    // 16-bit zero-padded inside 24-bit container triggers Padded16In24
    let mut esp24 = clean_spectrum(48000);
    let bdi_pad: Map<String, Value> = serde_json::from_value(json!({
        "aplica": true,
        "lsbs": "empty",
        "resolucion_efectiva_bits": 16,
        "forense_bits": {
            "aplica": true,
            "es_padded_16_en_24": true,
            "trailing_zeros_lsb": 8,
            "es_16bit_dither_en_24": false,
            "es_24bit_escalado_en_peine": false,
            "es_flujo_dop": false
        }
    }))
    .unwrap();
    let ev_pad = calculate_score(&hires_meta(48000, 24), &mut esp24, &bdi_pad);
    assert!(ev_pad
        .finding_codes
        .contains(&FindingCode::Padded16In24.as_str().to_string()));
    assert_ne!(ev_pad.verdict, Verdict::GenuineLossless);
}

#[test]
fn album_coherence_scenario_1_clean_standard_rescues_dark_acoustic_track() {
    let mut batch = Vec::new();
    // 5 clean GENUINE LOSSLESS tracks in the same album folder
    for i in 1..=5 {
        batch.push(make_track_result(
            &format!("/music/AlbumA/0{i}_clean.flac"),
            cd_meta(),
            clean_spectrum(44100),
            bdi_na(),
        ));
    }
    // 1 dark acoustic outlier (low spectral ceiling without hard lossy proof)
    let mut esp_dark = clean_spectrum(44100);
    esp_dark.insert("techo_hz".into(), json!(13200.0));
    esp_dark.insert("techo_rel_nyquist".into(), json!(13200.0 / 22050.0));
    batch.push(make_track_result(
        "/music/AlbumA/06_interlude.flac",
        cd_meta(),
        esp_dark,
        bdi_na(),
    ));
    assert_eq!(batch[5]["veredicto"], "SUSPICIOUS");

    let updated = apply_album_coherence(&mut batch);
    assert_eq!(updated, 1);
    assert_eq!(batch[5]["veredicto"], "PROBABLY LOSSLESS");
    assert_eq!(batch[5]["coherencia_album"], true);

    // Idempotency: running a second time must update 0 tracks
    assert_eq!(apply_album_coherence(&mut batch), 0);
}

#[test]
fn album_coherence_scenario_2_clean_mixed_vhs_rescues_dark_tracks() {
    // 6-track 16/44.1 album: 3 clean full-band GENUINE LOSSLESS anchors (50%, below 75% standard quorum)
    // + 3 dark acoustic/VHS tracks (all eligible for coherence rescue) => triggers CleanMixedVhs!
    let mut batch = Vec::new();
    for i in 1..=3 {
        batch.push(make_track_result(
            &format!("/music/MixedVHS/0{i}_bright.flac"),
            cd_meta(),
            clean_spectrum(44100),
            bdi_na(),
        ));
    }
    for i in 4..=6 {
        let mut esp_dark = clean_spectrum(44100);
        esp_dark.insert("techo_hz".into(), json!(13200.0));
        esp_dark.insert("techo_rel_nyquist".into(), json!(13200.0 / 22050.0));
        batch.push(make_track_result(
            &format!("/music/MixedVHS/0{i}_dark.flac"),
            cd_meta(),
            esp_dark,
            bdi_na(),
        ));
    }
    for track in &batch[3..6] {
        assert_eq!(track["veredicto"], "SUSPICIOUS");
    }

    let updated = apply_album_coherence(&mut batch);
    assert_eq!(updated, 3, "CleanMixedVhs must rescue all 3 dark tracks");
    for track in &batch[3..6] {
        assert_eq!(track["veredicto"], "PROBABLY LOSSLESS");
        assert_eq!(track["coherencia_album"], true);
    }
}

#[test]
fn album_coherence_scenario_3_lossy_codec_quorum_convicts_borderline_track() {
    let mut batch = Vec::new();
    // 4 tracks with confirmed MDCT-1024 lossy lattice (80% >= 75% quorum)
    for i in 1..=4 {
        let mut esp = clean_spectrum(44100);
        esp.insert("mdct_lattice_detected".into(), json!(true));
        esp.insert("mdct_lattice_family".into(), json!("MDCT-1024 (Vorbis/AAC)"));
        esp.insert("mdct_lattice_snr".into(), json!(14.0));
        batch.push(make_track_result(
            &format!("/music/LossyAlbum/0{i}_aac.flac"),
            cd_meta(),
            esp,
            bdi_na(),
        ));
    }
    // 1 quieter track on the same album that slipped through as GENUINE/PROBABLY LOSSLESS
    // but has low ceiling (< 0.72 Nyquist) and sub-threshold MDCT SNR >= 3.5
    let mut esp_slip = clean_spectrum(44100);
    esp_slip.insert("techo_hz".into(), json!(14500.0));
    esp_slip.insert("techo_rel_nyquist".into(), json!(14500.0 / 22050.0));
    esp_slip.insert("decaimiento_acustico_suave".into(), json!(true));
    esp_slip.insert("mdct_lattice_snr".into(), json!(4.2));
    batch.push(make_track_result(
        "/music/LossyAlbum/05_acoustic_aac.flac",
        cd_meta(),
        esp_slip,
        bdi_na(),
    ));
    assert!(matches!(
        batch[4]["veredicto"].as_str(),
        Some("GENUINE LOSSLESS" | "PROBABLY LOSSLESS")
    ));

    let updated = apply_album_coherence(&mut batch);
    assert_eq!(updated, 1);
    assert_eq!(batch[4]["veredicto"], "PROBABLE UPSCALE");
    assert_eq!(batch[4]["coherencia_album"], true);
    assert!(batch[4]["esp"]["finding_codes"]
        .as_array()
        .unwrap()
        .iter()
        .any(|v| v == "album_lossy_consistency"));
}

#[test]
fn album_coherence_scenario_4_hires_brickwall_quorum_convicts_borderline_22k_track() {
    let mut batch = Vec::new();
    let m96 = hires_meta(96000, 24);
    // 4 tracks with confirmed 22.05 kHz Nyquist brickwall in 96 kHz (80% quorum)
    for i in 1..=4 {
        let mut esp = clean_spectrum(96000);
        esp.insert("techo_hz".into(), json!(22050.0));
        esp.insert("techo_rel_nyquist".into(), json!(22050.0 / 48000.0));
        esp.insert("muro_brickwall_nyquist".into(), json!(true));
        esp.insert("gradiente_nyquist_db_khz".into(), json!(52.0));
        esp.insert("salto_ultrasonico_db".into(), json!(44.0));
        batch.push(make_track_result(
            &format!("/music/FakeHiRes/0{i}_brick.flac"),
            m96.clone(),
            esp,
            bdi_active_24(),
        ));
    }
    // 1 borderline track at 22.4 kHz with >= 25 dB ultrasonic drop that escaped individual brickwall
    let mut esp_border = clean_spectrum(96000);
    esp_border.insert("techo_hz".into(), json!(22400.0));
    esp_border.insert("techo_rel_nyquist".into(), json!(22400.0 / 48000.0));
    esp_border.insert("salto_ultrasonico_db".into(), json!(31.0));
    batch.push(make_track_result(
        "/music/FakeHiRes/05_border.flac",
        m96,
        esp_border,
        bdi_active_24(),
    ));
    assert!(matches!(
        batch[4]["veredicto"].as_str(),
        Some("GENUINE LOSSLESS" | "PROBABLY LOSSLESS")
    ));

    let updated = apply_album_coherence(&mut batch);
    assert_eq!(updated, 1);
    assert_eq!(batch[4]["veredicto"], "PROBABLE UPSCALE");
    assert_eq!(batch[4]["coherencia_album"], true);
}

#[test]
fn album_coherence_scenario_5_never_rescues_hard_proof_and_normalizes_mixed_paths() {
    // A track with hard lossy proof (`mdct_lattice_detected`) must NEVER be rescued even
    // when surrounded by 5 clean tracks in the same folder (with mixed path separators).
    let mut batch = Vec::new();
    for i in 1..=5 {
        batch.push(make_track_result(
            &format!(r"C:\Music\MixedAlbum\0{i}_clean.flac"),
            cd_meta(),
            clean_spectrum(44100),
            bdi_na(),
        ));
    }
    let mut esp_hard = clean_spectrum(44100);
    esp_hard.insert("mdct_lattice_detected".into(), json!(true));
    esp_hard.insert("mdct_lattice_family".into(), json!("PQMF-576 (MP3)"));
    esp_hard.insert("mdct_lattice_snr".into(), json!(18.0));
    batch.push(make_track_result(
        "c:/music/mixedalbum/06_mp3_sneak.flac",
        cd_meta(),
        esp_hard,
        bdi_na(),
    ));

    let updated = apply_album_coherence(&mut batch);
    assert_eq!(updated, 0, "hard lossy proof must never be rescued");
    assert_eq!(batch[5]["veredicto"], "PROBABLE UPSCALE");

    // Different folders must NOT leak coherence across albums
    let mut split = Vec::new();
    for i in 1..=4 {
        split.push(make_track_result(
            &format!("/music/AlbumOne/0{i}.flac"),
            cd_meta(),
            clean_spectrum(44100),
            bdi_na(),
        ));
    }
    let mut esp_dark = clean_spectrum(44100);
    esp_dark.insert("techo_hz".into(), json!(13200.0));
    esp_dark.insert("techo_rel_nyquist".into(), json!(13200.0 / 22050.0));
    split.push(make_track_result(
        "/music/AlbumTwo/01_dark.flac",
        cd_meta(),
        esp_dark,
        bdi_na(),
    ));
    assert_eq!(apply_album_coherence(&mut split), 0);
    assert_eq!(split[4]["veredicto"], "SUSPICIOUS");
}

#[test]
fn album_coherence_isolates_distinct_album_tags_inside_same_flat_folder() {
    // 1. Clean quorum in "Album A" must NOT rescue a dark track from "Album B" in the same folder.
    let mut flat_rescue = Vec::new();
    for i in 1..=5 {
        let mut m = cd_meta();
        m.insert("album_tag".into(), json!("Album A"));
        flat_rescue.push(make_track_result(
            &format!("/music/FlatSingles/a_{i:02}.flac"),
            m,
            clean_spectrum(44100),
            bdi_na(),
        ));
    }
    let mut m_b = cd_meta();
    m_b.insert("album_tag".into(), json!("Album B"));
    let mut esp_dark = clean_spectrum(44100);
    esp_dark.insert("techo_hz".into(), json!(13200.0));
    esp_dark.insert("techo_rel_nyquist".into(), json!(13200.0 / 22050.0));
    flat_rescue.push(make_track_result(
        "/music/FlatSingles/b_01_dark.flac",
        m_b,
        esp_dark,
        bdi_na(),
    ));
    assert_eq!(
        apply_album_coherence(&mut flat_rescue),
        0,
        "clean tracks from Album A must not rescue Album B inside a flat folder"
    );
    assert_eq!(flat_rescue[5]["veredicto"], "SUSPICIOUS");

    // 2. Lossy quorum in "Album A" must NOT convict a clean low-ceiling track from "Album B"
    //    or an untagged track sitting in the same flat directory.
    let mut flat_convict = Vec::new();
    for i in 1..=4 {
        let mut m = cd_meta();
        m.insert("album_tag".into(), json!("Lossy Album A"));
        let mut esp_lossy = clean_spectrum(44100);
        esp_lossy.insert("mdct_lattice_detected".into(), json!(true));
        esp_lossy.insert("mdct_lattice_family".into(), json!("PQMF-576 (MP3)"));
        esp_lossy.insert("mdct_lattice_snr".into(), json!(16.0));
        flat_convict.push(make_track_result(
            &format!("/music/FlatMixed/lossy_{i:02}.flac"),
            m,
            esp_lossy,
            bdi_na(),
        ));
    }
    let mut m_clean_b = cd_meta();
    m_clean_b.insert("album_tag".into(), json!("Clean Album B"));
    let mut esp_border = clean_spectrum(44100);
    esp_border.insert("techo_hz".into(), json!(14500.0));
    esp_border.insert("techo_rel_nyquist".into(), json!(14500.0 / 22050.0));
    esp_border.insert("decaimiento_acustico_suave".into(), json!(true));
    esp_border.insert("mdct_lattice_snr".into(), json!(4.2));
    flat_convict.push(make_track_result(
        "/music/FlatMixed/clean_b_01.flac",
        m_clean_b,
        esp_border.clone(),
        bdi_na(),
    ));
    // Untagged track in same folder must also stay isolated from tagged "Lossy Album A".
    flat_convict.push(make_track_result(
        "/music/FlatMixed/untagged_single.flac",
        cd_meta(),
        esp_border,
        bdi_na(),
    ));

    assert_eq!(
        apply_album_coherence(&mut flat_convict),
        0,
        "lossy quorum from Album A must never convict Album B or untagged tracks in same folder"
    );
    assert_ne!(flat_convict[4]["veredicto"], "PROBABLE UPSCALE");
    assert_ne!(flat_convict[5]["veredicto"], "PROBABLE UPSCALE");
}

#[test]
fn issue26_sub_ceiling_acoustic_folding_is_not_convicted_while_global_bwe_still_fails() {
    // 1. Reproduce Daughter - The Wild Youth EP ("Medicine" & "Youth") metrics from #26:
    //    sub-ceiling 12.02 kHz vocal reverb mirroring on genuine acoustic roll-off tracks
    //    with zero other codec signatures must NOT trigger PROBABLE UPSCALE or form a
    //    LossyCodec album quorum that convicts sibling tracks.
    let mut ep_tracks = Vec::new();

    // Track 01 - Home (clean acoustic pass)
    let mut m_home = cd_meta();
    m_home.insert("album_tag".into(), json!("The Wild Youth"));
    let mut esp_home = clean_spectrum(44100);
    esp_home.insert("techo_hz".into(), json!(14000.0));
    esp_home.insert("techo_rel_nyquist".into(), json!(14000.0 / 22050.0));
    esp_home.insert("decaimiento_acustico_suave".into(), json!(true));
    esp_home.insert("mdct_lattice_snr".into(), json!(4.5));
    ep_tracks.push(make_track_result(
        "/music/WildYouth/01 - Home.flac",
        m_home,
        esp_home,
        bdi_na(),
    ));

    // Tracks 02..04 with exact sub-ceiling 12.02 kHz mirroring profile
    for (name, ceil_hz, corr, z) in [
        ("02 - Medicine.flac", 11553.0, 0.4523, 34.29),
        ("03 - Youth.flac", 11994.0, 0.2621, 23.09),
        ("04 - Love.flac", 11800.0, 0.3100, 26.50),
    ] {
        let mut m = cd_meta();
        m.insert("album_tag".into(), json!("The Wild Youth"));
        let mut esp = clean_spectrum(44100);
        esp.insert("techo_hz".into(), json!(ceil_hz));
        esp.insert("techo_rel_nyquist".into(), json!(ceil_hz / 22050.0));
        esp.insert("centroide_hz".into(), json!(390.0));
        esp.insert("decaimiento_acustico_suave".into(), json!(true));
        esp.insert("rolloff_banda_limitada_genuina".into(), json!(true));
        esp.insert("spectral_folding_detected".into(), json!(true));
        esp.insert("spectral_folding_pivot_hz".into(), json!(12015.5));
        esp.insert("spectral_folding_corr".into(), json!(corr));
        esp.insert("spectral_folding_z".into(), json!(z));
        esp.insert("mdct_lattice_snr".into(), json!(5.4));
        let res = make_track_result(&format!("/music/WildYouth/{name}"), m, esp, bdi_na());
        assert!(
            matches!(
                res["veredicto"].as_str(),
                Some("GENUINE LOSSLESS" | "PROBABLY LOSSLESS")
            ),
            "sub-ceiling acoustic studio mirroring on {name} must not be condemned: {res:?}"
        );
        let codes: Vec<&str> = res["esp"]["finding_codes"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|v| v.as_str())
            .collect();
        assert!(!codes.contains(&"spectral_folding_bwe"));
        assert!(!codes.contains(&"low_spectral_ceiling"));
        ep_tracks.push(res);
    }

    // Album coherence across the EP must NOT convict "01 - Home.flac".
    let updated = apply_album_coherence(&mut ep_tracks);
    assert_eq!(updated, 0);
    assert!(matches!(
        ep_tracks[0]["veredicto"].as_str(),
        Some("GENUINE LOSSLESS" | "PROBABLY LOSSLESS")
    ));

    // 2. Real global AI BWE / unfiltered low-rate sampler attack (even on a dark acoustic
    //    track where BWE extends the upper band above the pivot, e.g. pivot 10 kHz -> ceiling 17.5 kHz)
    //    MUST still be caught as HardProof PROBABLE UPSCALE with `spectral_folding_bwe`.
    let mut esp_real_bwe = clean_spectrum(44100);
    esp_real_bwe.insert("techo_hz".into(), json!(17500.0));
    esp_real_bwe.insert("techo_rel_nyquist".into(), json!(17500.0 / 22050.0));
    esp_real_bwe.insert("decaimiento_acustico_suave".into(), json!(true));
    esp_real_bwe.insert("rolloff_banda_limitada_genuina".into(), json!(true));
    esp_real_bwe.insert("spectral_folding_detected".into(), json!(true));
    esp_real_bwe.insert("spectral_folding_pivot_hz".into(), json!(10000.0));
    esp_real_bwe.insert("spectral_folding_corr".into(), json!(0.52));
    esp_real_bwe.insert("spectral_folding_z".into(), json!(28.4));
    let ev_bwe = calculate_score(&cd_meta(), &mut esp_real_bwe, &bdi_na());
    assert_eq!(
        ev_bwe.verdict,
        Verdict::ProbableUpscale,
        "real global spectral folding BWE above pivot must remain PROBABLE UPSCALE: {ev_bwe:?}"
    );
    assert!(ev_bwe
        .finding_codes
        .contains(&FindingCode::SpectralFoldingBwe.as_str().to_string()));
}

#[test]
fn forensic_evidence_coherence_guards_and_honest_phrasing() {
    // 1. Uncorroborated 20 kHz shelf on a GENUINE LOSSLESS track must NOT claim "libopus fullband signature"
    let mut track_20k: Map<String, Value> = serde_json::from_value(json!({
        "archivo": "01 - Master20k.flac",
        "meta": cd_meta(),
        "esp": clean_spectrum(44100),
        "bdi": bdi_na(),
        "md5": {"estado": "match"}
    }))
    .unwrap();
    {
        let esp = track_20k["esp"].as_object_mut().unwrap();
        esp.insert("sospecha_corte_opus_20k".into(), json!(true));
        esp.insert("caida_opus_20k_db".into(), json!(32.0));
    }
    finalize_track_verdict(&mut track_20k);
    assert_eq!(track_20k["veredicto"], "GENUINE LOSSLESS");
    let evid_20k: Vec<&str> = track_20k["evidencias_forenses"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v.as_str())
        .collect();
    assert!(
        evid_20k.iter().any(|s| s.contains("inconclusive")),
        "uncorroborated 20 kHz shelf evidence must say inconclusive: {evid_20k:?}"
    );
    assert!(
        !evid_20k.iter().any(|s| s.contains("libopus fullband signature")),
        "uncorroborated 20 kHz shelf must not claim libopus fullband signature: {evid_20k:?}"
    );

    // 2. Stationary guard note/evidence must NOT appear on convicted PROBABLE UPSCALE tracks
    let mut track_stat_bad: Map<String, Value> = serde_json::from_value(json!({
        "archivo": "02 - DroneLossy.flac",
        "meta": cd_meta(),
        "esp": clean_spectrum(44100),
        "bdi": bdi_na(),
        "md5": {"estado": "match"}
    }))
    .unwrap();
    {
        let esp = track_stat_bad["esp"].as_object_mut().unwrap();
        esp.insert("es_estacionario".into(), json!(true));
        esp.insert("mdct_lattice_detected".into(), json!(true));
        esp.insert("mdct_lattice_family".into(), json!("PQMF-576 (MP3)"));
        esp.insert("mdct_lattice_snr".into(), json!(14.0));
    }
    finalize_track_verdict(&mut track_stat_bad);
    assert_eq!(track_stat_bad["veredicto"], "PROBABLE UPSCALE");
    let evid_stat_bad = track_stat_bad["evidencias_forenses"].to_string();
    assert!(
        !evid_stat_bad.contains("Stationary harmonic/tonal"),
        "convicted track must not emit stationary guard in forensic_evidence: {evid_stat_bad}"
    );

    // 3. Neural vocoder with negative phase_coh_diff (EnCodec comb path) must NOT emit "+-0.10" or "phase-locked"
    let mut esp_encodec = clean_spectrum(44100);
    esp_encodec.insert("neural_vocoder_detected".into(), json!(true));
    esp_encodec.insert("vocoder_comb_spacing_hz".into(), json!(1200.0));
    esp_encodec.insert("vocoder_hf_comb_z".into(), json!(24.5));
    esp_encodec.insert("vocoder_phase_coh_diff".into(), json!(-0.10));
    let mut track_enc: Map<String, Value> = serde_json::from_value(json!({
        "archivo": "03 - EnCodec.flac",
        "meta": cd_meta(),
        "esp": esp_encodec,
        "bdi": bdi_na(),
        "md5": {"estado": "match"}
    }))
    .unwrap();
    finalize_track_verdict(&mut track_enc);
    let enc_probs = track_enc["problemas"].to_string();
    let enc_evid = track_enc["evidencias_forenses"].to_string();
    assert!(!enc_probs.contains("+-") && !enc_probs.contains("phase-locked"), "{enc_probs}");
    assert!(!enc_evid.contains("+-") && !enc_evid.contains("phase coherence"), "{enc_evid}");

    // 4. DSD128 profile reports 40-80 kHz (not hardcoded 24-40 kHz)
    let mut esp_dsd128 = clean_spectrum(176400);
    esp_dsd128.insert("es_transferencia_dsd".into(), json!(true));
    esp_dsd128.insert("perfil_dsd".into(), json!("dsd128_40_80k"));
    let mut track_dsd: Map<String, Value> = serde_json::from_value(json!({
        "archivo": "04 - DSD128.flac",
        "meta": {"sample_rate": 176400, "bits_per_sample": 24, "canales": 2, "duracion": 200.0},
        "esp": esp_dsd128,
        "bdi": bdi_active_24(),
        "md5": {"estado": "match"}
    }))
    .unwrap();
    finalize_track_verdict(&mut track_dsd);
    assert!(track_dsd["notes"].to_string().contains("40-80 kHz"));
    assert!(track_dsd["evidencias_forenses"].to_string().contains("40-80 kHz"));

    // 5. GainComb24 with missing optional fields never prints literal "None"
    let mut bdi_comb = bdi_active_24();
    bdi_comb.insert(
        "forense_bits".into(),
        json!({
            "es_24bit_escalado_en_peine": true,
            "paso_reticula_mediano": null,
            "lsb8_cajones_ocupados": 64,
            "lsb8_entropia_bits": null
        }),
    );
    let mut track_comb: Map<String, Value> = serde_json::from_value(json!({
        "archivo": "05 - GainComb.flac",
        "meta": hires_meta(96000, 24),
        "esp": clean_spectrum(96000),
        "bdi": bdi_comb,
        "md5": {"estado": "match"}
    }))
    .unwrap();
    finalize_track_verdict(&mut track_comb);
    assert!(!track_comb["problemas"].to_string().contains("None"));
    assert!(!track_comb["evidencias_forenses"].to_string().contains("None"));

    // 6. Spectral error produces indeterminate verdict with explicit explanatory note & evidence
    let mut track_short: Map<String, Value> = serde_json::from_value(json!({
        "archivo": "06 - TooShort.flac",
        "meta": cd_meta(),
        "esp": {"error": "Audio too short (< 0.5s)"},
        "bdi": bdi_na(),
        "md5": {"estado": "match"}
    }))
    .unwrap();
    finalize_track_verdict(&mut track_short);
    assert_eq!(track_short["veredicto"], "indeterminate");
    assert!(track_short["notes"].to_string().contains("Spectral analysis skipped: Audio too short"));
    assert!(track_short["evidencias_forenses"].to_string().contains("Spectral analysis skipped: Audio too short"));

    // 7. SoftAdvisory non-extreme CutoffJitter & PartialLsbs preserve Option 1 scoring/verdict with advisory wording
    let mut esp_mild_iqr = clean_spectrum(44100);
    esp_mild_iqr.insert("iqr_corte_hz".into(), json!(720.0));
    let ev_iqr = calculate_score(&cd_meta(), &mut esp_mild_iqr, &bdi_na());
    assert_eq!(ev_iqr.verdict, Verdict::GenuineLossless);
    assert!(
        ev_iqr.problems.iter().any(|p| p.contains("(advisory)")),
        "non-extreme CutoffJitter should use advisory phrasing: {:?}",
        ev_iqr.problems
    );

    // 8. 8-bit audio zero-padded inside 24-bit does not contradict itself as "16-bit audio ... 8 bits"
    let mut bdi_8in24 = bdi_active_24();
    bdi_8in24.insert("lsbs".into(), json!("empty"));
    bdi_8in24.insert("fraccion_16bit_grid".into(), json!(100.0));
    bdi_8in24.insert("resolucion_efectiva_bits".into(), json!(8));
    bdi_8in24.insert(
        "forense_bits".into(),
        json!({"es_padded_16_en_24": true, "trailing_zeros_lsb": 16}),
    );
    let ev_8in24 = calculate_score(&hires_meta(96000, 24), &mut clean_spectrum(96000), &bdi_8in24);
    assert!(
        ev_8in24.problems.iter().any(|p| p.contains("Lower-bit-depth audio")),
        "expected Lower-bit-depth wording, got {:?}",
        ev_8in24.problems
    );
}

#[test]
fn album_coherence_notes_and_evidence_stay_contradiction_free() {
    // 1. RescuedLossless must NOT copy raw accusatory problems into notes
    let mut tracks = Vec::new();
    for i in 1..=3 {
        let mut r: Map<String, Value> = serde_json::from_value(json!({
            "archivo": format!("0{i} - Clean.flac"),
            "ruta": format!("/music/AlbumClean/0{i} - Clean.flac"),
            "meta": cd_meta(),
            "esp": clean_spectrum(44100),
            "bdi": bdi_na(),
            "md5": {"estado": "match"}
        }))
        .unwrap();
        finalize_track_verdict(&mut r);
        tracks.push(Value::Object(r));
    }
    let mut dark_esp = clean_spectrum(44100);
    dark_esp.insert("techo_hz".into(), json!(11000.0));
    dark_esp.insert("techo_rel_nyquist".into(), json!(11000.0 / 22050.0));
    let mut dark: Map<String, Value> = serde_json::from_value(json!({
        "archivo": "04 - DarkInterlude.flac",
        "ruta": "/music/AlbumClean/04 - DarkInterlude.flac",
        "meta": cd_meta(),
        "esp": dark_esp,
        "bdi": bdi_na(),
        "md5": {"estado": "match"}
    }))
    .unwrap();
    finalize_track_verdict(&mut dark);
    assert_eq!(dark["veredicto"], "SUSPICIOUS");
    tracks.push(Value::Object(dark));

    let updated = apply_album_coherence(&mut tracks);
    assert_eq!(updated, 1);
    assert_eq!(tracks[3]["veredicto"], "PROBABLY LOSSLESS");
    assert!(tracks[3]["problemas"].as_array().unwrap().is_empty());
    let rescued_notes = tracks[3]["notes"].to_string();
    assert!(rescued_notes.contains("Pre-coherence observation:"));
    assert!(!rescued_notes.contains("high band is destroyed"));
    assert!(!rescued_notes.contains("Unexplained low spectral ceiling"));

    // 2. ConvictedLossy must strip contradictory "Inconclusive 20.00 kHz shelf" note and refresh evidence
    let mut lossy_batch = Vec::new();
    for i in 1..=3 {
        let mut esp = clean_spectrum(44100);
        esp.insert("mdct_lattice_detected".into(), json!(true));
        esp.insert("mdct_lattice_family".into(), json!("CELT-960 (Opus)"));
        esp.insert("mdct_lattice_snr".into(), json!(12.0));
        let mut r: Map<String, Value> = serde_json::from_value(json!({
            "archivo": format!("0{i} - Opus.flac"),
            "ruta": format!("/music/AlbumOpus/0{i} - Opus.flac"),
            "meta": cd_meta(),
            "esp": esp,
            "bdi": bdi_na(),
            "md5": {"estado": "match"}
        }))
        .unwrap();
        finalize_track_verdict(&mut r);
        lossy_batch.push(Value::Object(r));
    }
    let mut shelf_esp = clean_spectrum(44100);
    shelf_esp.insert("sospecha_corte_opus_20k".into(), json!(true));
    shelf_esp.insert("caida_opus_20k_db".into(), json!(34.0));
    shelf_esp.insert("brecha_modulacion_20k_db".into(), json!(28.0));
    let mut shelf: Map<String, Value> = serde_json::from_value(json!({
        "archivo": "04 - ShelfOnly.flac",
        "ruta": "/music/AlbumOpus/04 - ShelfOnly.flac",
        "meta": cd_meta(),
        "esp": shelf_esp,
        "bdi": bdi_na(),
        "md5": {"estado": "match"}
    }))
    .unwrap();
    finalize_track_verdict(&mut shelf);
    assert_eq!(shelf["veredicto"], "GENUINE LOSSLESS");
    assert!(shelf["notes"].to_string().contains("Inconclusive 20.00 kHz shelf"));
    lossy_batch.push(Value::Object(shelf));

    let upd_lossy = apply_album_coherence(&mut lossy_batch);
    assert_eq!(upd_lossy, 1);
    assert_eq!(lossy_batch[3]["veredicto"], "PROBABLE UPSCALE");
    assert!(
        !lossy_batch[3]["notes"].to_string().contains("Inconclusive 20.00 kHz shelf"),
        "convicted track must not keep stale inconclusive 20 kHz note: {}",
        lossy_batch[3]["notes"]
    );
    assert!(
        !lossy_batch[3]["evidencias_forenses"].to_string().contains("inconclusive"),
        "convicted track forensic_evidence must not still say inconclusive: {}",
        lossy_batch[3]["evidencias_forenses"]
    );
}

#[test]
fn sub_ceiling_acoustic_folding_does_not_block_album_coherence_quorum_while_real_bwe_does() {
    // 1. Acoustic album where 4 support tracks carry sub-ceiling acoustic folding
    //    (e.g. 24 kHz studio reverb on a dark acoustic record, pivot 12 kHz, ceiling 12.1 kHz)
    //    and 1 track is SUSPICIOUS with LowSpectralCeiling.
    //    Before M-11 fix, raw `spectral_folding_detected` in COHERENCE_FORBIDDEN_SPEC_KEYS
    //    blocked the pure-acoustic quorum (`is_clean_batch_track` returned false).
    let mut acoustic_album = Vec::new();
    for i in 1..=4 {
        let mut esp = clean_spectrum(44100);
        esp.insert("techo_hz".into(), json!(12100.0));
        esp.insert("techo_rel_nyquist".into(), json!(12100.0 / 22050.0));
        esp.insert("decaimiento_acustico_suave".into(), json!(true));
        esp.insert("rolloff_banda_limitada_genuina".into(), json!(true));
        esp.insert("spectral_folding_detected".into(), json!(true));
        esp.insert("spectral_folding_pivot_hz".into(), json!(12000.0));
        esp.insert("spectral_folding_corr".into(), json!(0.35));
        esp.insert("spectral_folding_z".into(), json!(11.0));
        let mut r: Map<String, Value> = serde_json::from_value(json!({
            "archivo": format!("0{i} - Acoustic.flac"),
            "ruta": format!("/music/AcousticFolk/0{i} - Acoustic.flac"),
            "meta": cd_meta(),
            "esp": esp,
            "bdi": bdi_na(),
            "md5": {"estado": "match"}
        }))
        .unwrap();
        finalize_track_verdict(&mut r);
        assert_eq!(r["veredicto"], "PROBABLY LOSSLESS");
        acoustic_album.push(Value::Object(r));
    }
    let mut dark_esp = clean_spectrum(44100);
    dark_esp.insert("techo_hz".into(), json!(11000.0));
    dark_esp.insert("techo_rel_nyquist".into(), json!(11000.0 / 22050.0));
    let mut dark: Map<String, Value> = serde_json::from_value(json!({
        "archivo": "05 - DarkTrack.flac",
        "ruta": "/music/AcousticFolk/05 - DarkTrack.flac",
        "meta": cd_meta(),
        "esp": dark_esp,
        "bdi": bdi_na(),
        "md5": {"estado": "match"}
    }))
    .unwrap();
    finalize_track_verdict(&mut dark);
    assert_eq!(dark["veredicto"], "SUSPICIOUS");
    acoustic_album.push(Value::Object(dark));

    let updated = apply_album_coherence(&mut acoustic_album);
    assert_eq!(
        updated, 1,
        "sub-ceiling acoustic folding must not block pure-acoustic coherence quorum"
    );
    assert_eq!(acoustic_album[4]["veredicto"], "PROBABLY LOSSLESS");

    // 2. Real global BWE folding (ceiling 17.5 kHz > pivot 10 kHz) MUST still block rescue
    let mut real_bwe_track: Map<String, Value> = serde_json::from_value(json!({
        "archivo": "06 - FakeBWE.flac",
        "ruta": "/music/RealBweAlbum/06 - FakeBWE.flac",
        "meta": cd_meta(),
        "esp": {
            "error": null,
            "techo_hz": 17500.0,
            "techo_rel_nyquist": 17500.0 / 22050.0,
            "clase_corte": "no_cutoff",
            "corte_detectado": false,
            "corte_artificial": false,
            "decaimiento_acustico_suave": true,
            "rolloff_banda_limitada_genuina": true,
            "spectral_folding_detected": true,
            "spectral_folding_pivot_hz": 10000.0,
            "spectral_folding_corr": 0.55,
            "spectral_folding_z": 26.0
        },
        "bdi": bdi_na(),
        "md5": {"estado": "match"}
    }))
    .unwrap();
    finalize_track_verdict(&mut real_bwe_track);
    assert_eq!(real_bwe_track["veredicto"], "PROBABLE UPSCALE");
    assert!(
        !flac_verifier_core::verdict::deserves_album_coherence(&real_bwe_track),
        "real global spectral folding BWE must remain forbidden from coherence rescue"
    );
}

#[test]
fn native_24bit_analog_floor_exempts_clean_analog_tape_and_blocks_adversarial_attacks() {
    let meta_24_441: Map<String, Value> = serde_json::from_value(json!({
        "sample_rate": 44100,
        "bits_per_sample": 24,
        "canales": 2,
        "duracion": 147.0
    }))
    .unwrap();

    // Helper: clean warm 24/44.1 analog-tape track with continuous broadband floor
    let base_analog_esp = |ceiling_hz: f64, sep: f64| -> Map<String, Value> {
        let mut esp = clean_spectrum(44100);
        esp.insert("techo_hz".into(), json!(ceiling_hz));
        esp.insert("techo_rel_nyquist".into(), json!(ceiling_hz / 22050.0));
        esp.insert("decaimiento_acustico_suave".into(), json!(true));
        esp.insert("native_24bit_analog_floor".into(), json!(true));
        esp.insert("ratio".into(), json!(0.35));
        esp.insert("var_alta_db".into(), json!(1.2));
        esp.insert("separacion_stereo".into(), json!(sep));
        esp.insert("mdct_lattice_snr".into(), json!(3.4));
        esp
    };

    // 1. Clean warm 24/44.1 analog-tape track (14.8 kHz, low stereo sep) MUST clear with 0 issues
    let mut clean_esp = base_analog_esp(14826.0, 0.039);
    let ev_clean = calculate_score(&meta_24_441, &mut clean_esp, &bdi_active_24());
    assert_eq!(ev_clean.verdict, Verdict::ProbablyLossless);
    assert!(ev_clean.problems.is_empty(), "expected 0 issues: {:?}", ev_clean.problems);
    assert!(ev_clean
        .notes
        .iter()
        .any(|n| n.contains("Genuine 24-bit analogue/tape master")));

    // 2. Real-world anonymous regression (24/44.1 analog synth/tape master):
    //    techo_hz=9604, gradiente_borde_db_khz=20.35, mdct_lattice_snr=6.34
    //    (mdct_lattice_detected=false), ratio=0.8996, var_alta_db=0.295,
    //    quiet_hf_floor_dbfs=-127.02, lsb8_entropia_bits=8.0 -> PROBABLY LOSSLESS (0 issues).
    let mut dark_esp = base_analog_esp(9604.0, 0.7133);
    dark_esp.insert("gradiente_borde_db_khz".into(), json!(20.35));
    dark_esp.insert("mdct_lattice_detected".into(), json!(false));
    dark_esp.insert("mdct_lattice_family".into(), Value::Null);
    dark_esp.insert("mdct_lattice_snr".into(), json!(6.34));
    dark_esp.insert("ratio".into(), json!(0.8996));
    dark_esp.insert("var_alta_db".into(), json!(0.295));
    dark_esp.insert("quiet_hf_floor_dbfs".into(), json!(-127.02));
    let mut dark_bdi = bdi_active_24();
    dark_bdi["forense_bits"]
        .as_object_mut()
        .unwrap()
        .insert("lsb8_entropia_bits".into(), json!(8.0));
    let ev_dark = calculate_score(&meta_24_441, &mut dark_esp, &dark_bdi);
    assert_eq!(ev_dark.verdict, Verdict::ProbablyLossless);
    assert!(ev_dark.problems.is_empty(), "expected 0 issues: {:?}", ev_dark.problems);

    // 3. Adversarial: confirmed codec lattice (mdct_lattice_detected = true) MUST reject exemption
    let mut adv_lat = base_analog_esp(14800.0, 0.4);
    adv_lat.insert("mdct_lattice_detected".into(), json!(true));
    adv_lat.insert("mdct_lattice_family".into(), json!("PQMF-576 (MP3)"));
    adv_lat.insert("mdct_lattice_snr".into(), json!(12.5));
    let ev_lat = calculate_score(&meta_24_441, &mut adv_lat, &bdi_active_24());
    assert_eq!(ev_lat.verdict, Verdict::ProbableUpscale);
    assert!(ev_lat
        .finding_codes
        .contains(&FindingCode::LappedCodecLattice.as_str().to_string()));
    assert!(ev_lat
        .finding_codes
        .contains(&FindingCode::ContainerNotBacked.as_str().to_string()));

    // 4. Adversarial: stereo_phase_coupling MUST reject exemption and condemn
    let mut adv_spc = base_analog_esp(14800.0, 0.4);
    adv_spc.insert("stereo_phase_coupling".into(), json!(true));
    adv_spc.insert("msc_lo".into(), json!(0.20));
    adv_spc.insert("msc_hi".into(), json!(0.92));
    adv_spc.insert("msc_step_hf".into(), json!(0.72));
    adv_spc.insert("ipd_phase_lock_hf".into(), json!(0.96));
    let ev_spc = calculate_score(&meta_24_441, &mut adv_spc, &bdi_active_24());
    assert_eq!(ev_spc.verdict, Verdict::ProbableUpscale);
    assert!(ev_spc
        .finding_codes
        .contains(&FindingCode::ContainerNotBacked.as_str().to_string()));

    // 5. Adversarial: noise_shaped_16_in_24 MUST reject exemption and condemn
    let mut adv_ns = base_analog_esp(14800.0, 0.4);
    adv_ns.insert("noise_shaped_16_in_24".into(), json!(true));
    adv_ns.insert("quiet_hf_floor_dbfs".into(), json!(-86.0));
    adv_ns.insert("quiet_hf_slope_db".into(), json!(8.5));
    adv_ns.insert("quiet_hf_flatness".into(), json!(0.95));
    let ev_ns = calculate_score(&meta_24_441, &mut adv_ns, &bdi_active_24());
    assert!(matches!(
        ev_ns.verdict,
        Verdict::Suspicious | Verdict::ProbableUpscale
    ));
    assert!(ev_ns
        .finding_codes
        .contains(&FindingCode::NoiseShaped16In24.as_str().to_string()));
    assert!(ev_ns
        .finding_codes
        .contains(&FindingCode::ContainerNotBacked.as_str().to_string()));

    // 6. Adversarial: far_cutoff MUST reject exemption and keep HardProof -> PROBABLE UPSCALE
    let mut adv_cut = base_analog_esp(16500.0, 0.4);
    adv_cut.insert("clase_corte".into(), json!("far_cutoff"));
    adv_cut.insert("corte_detectado".into(), json!(true));
    adv_cut.insert("corte_artificial".into(), json!(true));
    adv_cut.insert("frecuencia_corte".into(), json!(16500.0));
    adv_cut.insert("distancia_nyquist".into(), json!(16500.0 / 22050.0));
    let ev_cut = calculate_score(&meta_24_441, &mut adv_cut, &bdi_active_24());
    assert_eq!(ev_cut.verdict, Verdict::ProbableUpscale);
    assert!(ev_cut.corroborated);

    // 7. Adversarial: 16-in-24 zero-padded, gain-comb, micro-dither MUST remain condemned
    for (flag, code) in [
        ("es_padded_16_en_24", FindingCode::Padded16In24),
        ("es_24bit_escalado_en_peine", FindingCode::GainComb24),
        ("es_16bit_dither_en_24", FindingCode::Dither16In24),
    ] {
        let mut esp_case = base_analog_esp(14800.0, 0.4);
        let mut bdi_case = bdi_active_24();
        bdi_case["forense_bits"]
            .as_object_mut()
            .unwrap()
            .insert(flag.into(), json!(true));
        let ev_case = calculate_score(&meta_24_441, &mut esp_case, &bdi_case);
        assert_eq!(
            ev_case.verdict,
            Verdict::ProbableUpscale,
            "16-in-24 attack `{flag}` must stay PROBABLE UPSCALE"
        );
        assert!(ev_case.finding_codes.contains(&code.as_str().to_string()));
    }

    // 8. ContainerNotBacked without far_cutoff is SoftBlocking (caps at SUSPICIOUS 0.50
    //    instead of jumping uncorroborated to PROBABLE UPSCALE when sep <= 0.1).
    let mut no_analog_esp = base_analog_esp(14826.0, 0.039);
    no_analog_esp.insert("native_24bit_analog_floor".into(), json!(false));
    let ev_soft = calculate_score(&meta_24_441, &mut no_analog_esp, &bdi_active_24());
    assert_eq!(ev_soft.verdict, Verdict::Suspicious);
    assert!(!ev_soft.corroborated);
    assert!((ev_soft.score - 0.50).abs() < 1e-9);
}

#[test]
fn stage01_unverified_ultrasonic_abstains_cleanly_without_fraud_or_favorable_bias() {
    let meta_96 = hires_meta(96000, 24);

    // 1. Insufficient support with high ceiling -> abstains as Indeterminate (never GENUINE LOSSLESS).
    for state in ["insufficient_support", "not_evaluable"] {
        let mut esp_hi = clean_spectrum(96000);
        esp_hi.insert("techo_hz".into(), json!(46000.0));
        esp_hi.insert("ultrasonic_support_state".into(), json!(state));
        let ev_hi = calculate_score(&meta_96, &mut esp_hi, &bdi_active_24());
        assert_eq!(ev_hi.verdict, Verdict::Indeterminate, "state={state}: {ev_hi:?}");
        assert_eq!(ev_hi.score, 0.0);
        assert!(ev_hi.problems.is_empty(), "state={state}: {ev_hi:?}");
        assert!(ev_hi.finding_codes.is_empty(), "state={state}: {ev_hi:?}");
        assert!(ev_hi.families.is_empty(), "state={state}: {ev_hi:?}");
        assert!(ev_hi.notes.iter().any(|n| n.contains("abstained")));

        // 2. Insufficient support with low ceiling (< 22.05 kHz) -> abstains as Indeterminate
        //    (never fabricates hires_no_ultrasonic or hires_below_cd penalty).
        let mut esp_lo = clean_spectrum(96000);
        esp_lo.insert("techo_hz".into(), json!(15800.0));
        esp_lo.insert("techo_rel_nyquist".into(), json!(15800.0 / 48000.0));
        esp_lo.insert("ultrasonic_support_state".into(), json!(state));
        let ev_lo = calculate_score(&meta_96, &mut esp_lo, &bdi_active_24());
        assert_eq!(ev_lo.verdict, Verdict::Indeterminate, "low ceiling state={state}: {ev_lo:?}");
        assert!(ev_lo.problems.is_empty(), "low ceiling state={state}: {ev_lo:?}");
        assert!(ev_lo.finding_codes.is_empty(), "low ceiling state={state}: {ev_lo:?}");

        // 2b. Unverified Hi-Res source-Nyquist cutoff (20.5-24.8 kHz) without lossy proof
        //     must also abstain rather than fabricating HardProof hires_upscale_cutoff.
        let mut esp_nyq = clean_spectrum(96000);
        esp_nyq.insert("techo_hz".into(), json!(15800.0));
        esp_nyq.insert("clase_corte".into(), json!("far_cutoff"));
        esp_nyq.insert("frecuencia_corte".into(), json!(22050.0));
        esp_nyq.insert("distancia_nyquist".into(), json!(22050.0 / 48000.0));
        esp_nyq.insert("ultrasonic_support_state".into(), json!(state));
        let ev_nyq = calculate_score(&meta_96, &mut esp_nyq, &bdi_active_24());
        assert_eq!(ev_nyq.verdict, Verdict::Indeterminate, "nyq cut state={state}: {ev_nyq:?}");
        assert!(ev_nyq.finding_codes.is_empty(), "nyq cut state={state}: {ev_nyq:?}");
    }

    // 3. Valid ultrasonic support keeps normal Engine 17.7 scoring untouched.
    let mut esp_valid = clean_spectrum(96000);
    esp_valid.insert("techo_hz".into(), json!(38000.0));
    esp_valid.insert("ultrasonic_support_state".into(), json!("valid"));
    let ev_valid = calculate_score(&meta_96, &mut esp_valid, &bdi_active_24());
    assert_eq!(ev_valid.verdict, Verdict::GenuineLossless);
    assert!(ev_valid.problems.is_empty());

    // 4. Independent non-ultrasonic HardProof (dither_16_in_24) still blocks and flags
    //    even when ultrasonic support is insufficient (active LSBs -> 0.40 penalty -> Suspicious;
    //    empty LSBs -> 0.80 penalty -> ProbableUpscale).
    let mut esp_bdi = clean_spectrum(96000);
    esp_bdi.insert("ultrasonic_support_state".into(), json!("insufficient_support"));
    let mut bdi_dither = bdi_active_24();
    bdi_dither["forense_bits"]
        .as_object_mut()
        .unwrap()
        .insert("es_16bit_dither_en_24".into(), json!(true));
    let ev_bdi = calculate_score(&meta_96, &mut esp_bdi, &bdi_dither);
    assert_eq!(ev_bdi.verdict, Verdict::Suspicious);
    assert!(ev_bdi.corroborated);
    assert!(ev_bdi
        .finding_codes
        .contains(&FindingCode::Dither16In24.as_str().to_string()));

    let mut esp_bdi_empty = clean_spectrum(96000);
    esp_bdi_empty.insert("ultrasonic_support_state".into(), json!("insufficient_support"));
    let mut bdi_dither_empty = bdi_dither.clone();
    bdi_dither_empty.insert("lsbs".into(), json!("empty"));
    let ev_bdi_empty = calculate_score(&meta_96, &mut esp_bdi_empty, &bdi_dither_empty);
    assert_eq!(ev_bdi_empty.verdict, Verdict::ProbableUpscale);
    assert!(ev_bdi_empty.corroborated);
    assert!(ev_bdi_empty
        .finding_codes
        .contains(&FindingCode::Dither16In24.as_str().to_string()));

    // 5. Unverified ultrasonic abstention with low high/mid energy balance and ZERO
    //    identifiable adverse findings (Organ Donors Kaiser12 pattern) must resolve to
    //    Indeterminate (0.0) rather than an unmotivated zero-code Suspicious verdict.
    let mut esp_unmotivated = clean_spectrum(96000);
    esp_unmotivated.insert("ultrasonic_support_state".into(), json!("insufficient_support"));
    esp_unmotivated.insert("ratio".into(), json!(0.0001));
    esp_unmotivated.insert("var_alta_db".into(), json!(0.5));
    let ev_unmotivated = calculate_score(&meta_96, &mut esp_unmotivated, &bdi_active_24());
    assert_eq!(
        ev_unmotivated.verdict,
        Verdict::Indeterminate,
        "zero-finding abstention must not emit unmotivated Suspicious: {ev_unmotivated:?}"
    );
    assert_eq!(ev_unmotivated.score, 0.0);
    assert!(ev_unmotivated.finding_codes.is_empty());
    assert!(ev_unmotivated.problems.is_empty());

    // 6. Audible-band lossy cutoff (< 20.5 kHz) must NEVER be suppressed or hidden
    //    behind Indeterminate even when ultrasonic support is insufficient.
    let mut esp_aud = clean_spectrum(96000);
    esp_aud.insert("ultrasonic_support_state".into(), json!("insufficient_support"));
    esp_aud.insert("techo_hz".into(), json!(15500.0));
    esp_aud.insert("clase_corte".into(), json!("far_cutoff"));
    esp_aud.insert("frecuencia_corte".into(), json!(15500.0));
    esp_aud.insert("distancia_nyquist".into(), json!(15500.0 / 48000.0));
    let ev_aud = calculate_score(&meta_96, &mut esp_aud, &bdi_active_24());
    assert_eq!(ev_aud.verdict, Verdict::ProbableUpscale);
    assert!(ev_aud
        .finding_codes
        .contains(&FindingCode::ArtificialCutoff.as_str().to_string()));
}
