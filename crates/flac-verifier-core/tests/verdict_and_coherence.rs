// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 FLAC VERIFIER Contributors
//! Systematic tests for the Engine 17.3 verdict tree, Rules 1-6, exemptions,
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
