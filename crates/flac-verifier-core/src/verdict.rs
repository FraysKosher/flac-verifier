// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 FLAC VERIFIER Contributors
//! Verdict tree, scoring ledger, album-level coherence, and forensic evidence.
//!
//! Direct port of `_motor_veredicto.py` (Engine 17.6) with strict parity for:
//! - Exact `f64` accumulation order in `ScoreLedger` (thresholds evaluated on raw
//!   floats before 4-decimal rounding);
//! - Insertion-order tie-breaking matching Python `collections.Counter.most_common(1)`;
//! - Exact `finding_codes`, `problemas`, `notes`, and `evidencias_forenses` contracts.

use std::collections::HashMap;
use std::path::Path;

use serde::Serialize;
use serde_json::{json, Map, Value};

use crate::bits::round_half_even;
use crate::flac_io::normalize_album_tag;

pub const LIMIT_CD_HZ: f64 = 22050.0;
pub const ALBUM_COHERENCE_NOTE: &str =
    "Acoustic/low-HF track validated by album-level master consistency";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum Verdict {
    #[serde(rename = "GENUINE LOSSLESS")]
    GenuineLossless,
    #[serde(rename = "PROBABLY LOSSLESS")]
    ProbablyLossless,
    #[serde(rename = "SUSPICIOUS")]
    Suspicious,
    #[serde(rename = "PROBABLE UPSCALE")]
    ProbableUpscale,
    #[serde(rename = "indeterminate")]
    Indeterminate,
}

impl Verdict {
    pub fn as_str(self) -> &'static str {
        match self {
            Verdict::GenuineLossless => "GENUINE LOSSLESS",
            Verdict::ProbablyLossless => "PROBABLY LOSSLESS",
            Verdict::Suspicious => "SUSPICIOUS",
            Verdict::ProbableUpscale => "PROBABLE UPSCALE",
            Verdict::Indeterminate => "indeterminate",
        }
    }

    fn cap_rank(self) -> Option<VerdictCap> {
        match self {
            Verdict::GenuineLossless => Some(VerdictCap::GenuineLossless),
            Verdict::ProbablyLossless => Some(VerdictCap::ProbablyLossless),
            Verdict::Suspicious => Some(VerdictCap::Suspicious),
            Verdict::ProbableUpscale => Some(VerdictCap::ProbableUpscale),
            Verdict::Indeterminate => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EvidenceTier {
    HardProof,
    SoftBlocking,
    SoftAdvisory,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EvidenceFamily {
    FilterbankLattice,
    SpectralCutoff,
    BitDepthContainer,
    TemporalModulation,
    StereoCollapse,
    SpectralEnvelope,
}

impl EvidenceFamily {
    pub fn as_str(self) -> &'static str {
        match self {
            EvidenceFamily::FilterbankLattice => "filterbank_lattice",
            EvidenceFamily::SpectralCutoff => "spectral_cutoff",
            EvidenceFamily::BitDepthContainer => "bit_depth_container",
            EvidenceFamily::TemporalModulation => "temporal_modulation",
            EvidenceFamily::StereoCollapse => "stereo_collapse",
            EvidenceFamily::SpectralEnvelope => "spectral_envelope",
        }
    }

    pub fn is_hard_proof_family(self) -> bool {
        matches!(
            self,
            EvidenceFamily::FilterbankLattice
                | EvidenceFamily::SpectralCutoff
                | EvidenceFamily::BitDepthContainer
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FindingCode {
    HiresBelowCd,
    HiresNoUltrasonic,
    LowSpectralCeiling,
    NyquistBrickwall,
    AliasingMirror,
    HiresUpscaleCutoff,
    ArtificialCutoff,
    JointStereoCollapse,
    StereoPhaseCoupling,
    CutoffJitter,
    MdctSpectralHoles,
    Mp3Sfb21Islands,
    ExciterRectification,
    SbrReplica,
    PsychoacousticMod20k,
    LappedCodecLattice,
    Opus20kCutoff,
    GibbsLossyClipping,
    ContainerNotBacked,
    Padded16In24,
    Dither16In24,
    EmptyLsbs,
    PartialLsbs,
    GainComb24,
    NoiseShaped16In24,
    NeuralVocoderArtifacts,
    SpectralFoldingBwe,
    AlbumLossyConsistency,
}

impl FindingCode {
    pub fn as_str(self) -> &'static str {
        match self {
            FindingCode::HiresBelowCd => "hires_below_cd",
            FindingCode::HiresNoUltrasonic => "hires_no_ultrasonic",
            FindingCode::LowSpectralCeiling => "low_spectral_ceiling",
            FindingCode::NyquistBrickwall => "nyquist_brickwall",
            FindingCode::AliasingMirror => "aliasing_mirror",
            FindingCode::HiresUpscaleCutoff => "hires_upscale_cutoff",
            FindingCode::ArtificialCutoff => "artificial_cutoff",
            FindingCode::JointStereoCollapse => "joint_stereo_collapse",
            FindingCode::StereoPhaseCoupling => "stereo_phase_coupling",
            FindingCode::CutoffJitter => "cutoff_jitter",
            FindingCode::MdctSpectralHoles => "mdct_spectral_holes",
            FindingCode::Mp3Sfb21Islands => "mp3_sfb21_islands",
            FindingCode::ExciterRectification => "exciter_rectification",
            FindingCode::SbrReplica => "sbr_replica",
            FindingCode::PsychoacousticMod20k => "psychoacoustic_mod_20k",
            FindingCode::LappedCodecLattice => "lapped_codec_lattice",
            FindingCode::Opus20kCutoff => "opus_20k_cutoff",
            FindingCode::GibbsLossyClipping => "gibbs_lossy_clipping",
            FindingCode::ContainerNotBacked => "container_not_backed",
            FindingCode::Padded16In24 => "padded_16_in_24",
            FindingCode::Dither16In24 => "dither_16_in_24",
            FindingCode::EmptyLsbs => "empty_lsbs",
            FindingCode::PartialLsbs => "partial_lsbs",
            FindingCode::GainComb24 => "gain_comb_24",
            FindingCode::NoiseShaped16In24 => "noise_shaped_16_in_24",
            FindingCode::NeuralVocoderArtifacts => "neural_vocoder_artifacts",
            FindingCode::SpectralFoldingBwe => "spectral_folding_bwe",
            FindingCode::AlbumLossyConsistency => "album_lossy_consistency",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum VerdictCap {
    ProbableUpscale = 1,
    Suspicious = 2,
    ProbablyLossless = 3,
    GenuineLossless = 4,
}

impl VerdictCap {
    fn to_verdict(self) -> Verdict {
        match self {
            VerdictCap::GenuineLossless => Verdict::GenuineLossless,
            VerdictCap::ProbablyLossless => Verdict::ProbablyLossless,
            VerdictCap::Suspicious => Verdict::Suspicious,
            VerdictCap::ProbableUpscale => Verdict::ProbableUpscale,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AlbumCoherenceAction {
    None,
    RescuedLossless,
    ConvictedLossy,
    ConvictedHiresUpscale,
}

impl AlbumCoherenceAction {
    pub fn as_str(self) -> &'static str {
        match self {
            AlbumCoherenceAction::None => "none",
            AlbumCoherenceAction::RescuedLossless => "rescued_lossless",
            AlbumCoherenceAction::ConvictedLossy => "convicted_lossy",
            AlbumCoherenceAction::ConvictedHiresUpscale => "convicted_hires_upscale",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AlbumQuorumKind {
    None,
    CleanStandard,
    CleanMixedVhs,
    LossyCodec,
    HiresUpscaled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BatchDisposition {
    Immediate,
    Deferred,
}

#[derive(Debug, Clone, Serialize)]
pub struct ScoreEvaluation {
    pub score: f64,
    pub verdict: Verdict,
    pub problems: Vec<String>,
    pub notes: Vec<String>,
    pub families: Vec<String>,
    pub finding_codes: Vec<String>,
    pub corroborated: bool,
}

/// Deterministic score and verdict ceiling accumulator.
pub struct ScoreLedger {
    votes: f64,
    max_votes: f64,
    penalty: f64,
    cap: VerdictCap,
    has_hard_proof: bool,
    problems: Vec<String>,
    notes: Vec<String>,
    families: Vec<String>,
    finding_codes: Vec<String>,
}

impl Default for ScoreLedger {
    fn default() -> Self {
        Self::new()
    }
}

impl ScoreLedger {
    pub fn new() -> Self {
        Self {
            votes: 0.0,
            max_votes: 0.0,
            penalty: 0.0,
            cap: VerdictCap::GenuineLossless,
            has_hard_proof: false,
            problems: Vec::new(),
            notes: Vec::new(),
            families: Vec::new(),
            finding_codes: Vec::new(),
        }
    }

    pub fn is_blocked(&self) -> bool {
        self.cap <= VerdictCap::Suspicious
    }

    pub fn add_votes(&mut self, votes_val: f64, max_val: f64) {
        self.votes += votes_val;
        self.max_votes += max_val;
    }

    pub fn note(&mut self, text: impl Into<String>) {
        self.notes.push(text.into());
    }

    pub fn add_family(&mut self, family: EvidenceFamily) {
        let name = family.as_str();
        if !self.families.iter().any(|f| f == name) {
            self.families.push(name.to_string());
        }
    }

    pub fn lower_cap(&mut self, target_cap: VerdictCap) {
        if target_cap < self.cap {
            self.cap = target_cap;
        }
    }

    pub fn penalize(
        &mut self,
        text: impl Into<String>,
        amount: f64,
        blocks_max_verdict: bool,
        family: Option<EvidenceFamily>,
        tier: Option<EvidenceTier>,
        code: Option<FindingCode>,
    ) {
        self.problems.push(text.into());
        if let Some(c) = code {
            self.finding_codes.push(c.as_str().to_string());
        }
        if !amount.is_finite() || amount < 0.0 {
            self.penalty = f64::NAN;
        } else {
            self.penalty += amount;
        }
        if let Some(f) = family {
            self.add_family(f);
        }
        let resolved_tier = match tier {
            Some(t) => t,
            None => {
                if !blocks_max_verdict {
                    EvidenceTier::SoftAdvisory
                } else if family.is_some_and(EvidenceFamily::is_hard_proof_family) {
                    EvidenceTier::HardProof
                } else {
                    EvidenceTier::SoftBlocking
                }
            }
        };
        if resolved_tier == EvidenceTier::HardProof {
            self.has_hard_proof = true;
        }
        if blocks_max_verdict
            || matches!(
                resolved_tier,
                EvidenceTier::HardProof | EvidenceTier::SoftBlocking
            )
        {
            self.lower_cap(VerdictCap::Suspicious);
        }
    }

    pub fn evaluate(&self) -> ScoreEvaluation {
        let corroborated = self.families.len() >= 2 || self.has_hard_proof;

        let raw_score = if !self.max_votes.is_finite()
            || self.max_votes <= 0.0
            || !self.votes.is_finite()
            || !self.penalty.is_finite()
            || self.penalty < 0.0
        {
            f64::NAN
        } else {
            self.votes / self.max_votes - self.penalty
        };
        if !raw_score.is_finite() {
            return ScoreEvaluation {
                score: 0.0,
                verdict: Verdict::Indeterminate,
                problems: self.problems.clone(),
                notes: self.notes.clone(),
                families: self.families.clone(),
                finding_codes: self.finding_codes.clone(),
                corroborated,
            };
        }

        let mut score = raw_score.max(0.0);
        if self.is_blocked() && !corroborated && score < 0.50 {
            score = 0.50;
        }

        let verdict = match self.cap {
            VerdictCap::ProbableUpscale => {
                if corroborated {
                    Verdict::ProbableUpscale
                } else {
                    Verdict::Suspicious
                }
            }
            VerdictCap::Suspicious => {
                if score >= 0.50 || !corroborated {
                    Verdict::Suspicious
                } else {
                    Verdict::ProbableUpscale
                }
            }
            _ => {
                let mut v = if score >= 0.80 {
                    Verdict::GenuineLossless
                } else if score >= 0.60 {
                    Verdict::ProbablyLossless
                } else if score >= 0.40 {
                    Verdict::Suspicious
                } else if corroborated {
                    Verdict::ProbableUpscale
                } else {
                    Verdict::Suspicious
                };
                if let Some(rank) = v.cap_rank() {
                    if rank > self.cap {
                        v = self.cap.to_verdict();
                    }
                }
                v
            }
        };

        ScoreEvaluation {
            score,
            verdict,
            problems: self.problems.clone(),
            notes: self.notes.clone(),
            families: self.families.clone(),
            finding_codes: self.finding_codes.clone(),
            corroborated,
        }
    }
}

// ─── JSON VALUE HELPERS (matching Python truthiness & formatting) ────────────

fn is_truthy(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().is_some_and(|f| f != 0.0),
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(a)) => !a.is_empty(),
        Some(Value::Object(o)) => !o.is_empty(),
    }
}

fn get_bool(map: &Map<String, Value>, key: &str) -> bool {
    is_truthy(map.get(key))
}

fn get_f64_opt(map: &Map<String, Value>, key: &str) -> Option<f64> {
    match map.get(key) {
        Some(Value::Number(n)) => n.as_f64(),
        _ => None,
    }
}

fn get_f64_or(map: &Map<String, Value>, key: &str, default: f64) -> f64 {
    get_f64_opt(map, key).unwrap_or(default)
}

fn get_i64_or(map: &Map<String, Value>, key: &str, default: i64) -> i64 {
    match map.get(key) {
        Some(Value::Number(n)) => n
            .as_i64()
            .or_else(|| n.as_f64().map(|f| f as i64))
            .unwrap_or(default),
        _ => default,
    }
}

fn get_str<'a>(map: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    map.get(key).and_then(|v| v.as_str())
}

fn get_obj<'a>(map: &'a Map<String, Value>, key: &str) -> Option<&'a Map<String, Value>> {
    map.get(key).and_then(|v| v.as_object())
}

fn get_str_list(map: &Map<String, Value>, key: &str) -> Vec<String> {
    map.get(key)
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|item| item.as_str().map(ToString::to_string))
                .collect()
        })
        .unwrap_or_default()
}

fn is_str_list_empty(map: &Map<String, Value>, key: &str) -> bool {
    map.get(key)
        .and_then(|v| v.as_array())
        .is_none_or(|arr| !arr.iter().any(|item| item.is_string()))
}

/// Formats a `serde_json::Value` the same way Python's `f"{val}"` does.
fn fmt_py_value(val: Option<&Value>, missing: &str) -> String {
    match val {
        None => missing.to_string(),
        Some(Value::Null) => "None".to_string(),
        Some(Value::Bool(true)) => "True".to_string(),
        Some(Value::Bool(false)) => "False".to_string(),
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => {
            if let Some(i) = n.as_i64() {
                i.to_string()
            } else if let Some(u) = n.as_u64() {
                u.to_string()
            } else if let Some(f) = n.as_f64() {
                let s = f.to_string();
                if !s.contains('.') && !s.contains('e') && !s.contains('E') {
                    format!("{s}.0")
                } else {
                    s
                }
            } else {
                n.to_string()
            }
        }
        Some(other) => other.to_string(),
    }
}

#[inline]
fn clean_zero(v: f64) -> f64 {
    if v == 0.0 {
        0.0
    } else {
        v
    }
}

/// Insertion-order tie-breaking equivalent to Python `collections.Counter(...).most_common(1)[0][0]`.
fn most_common_first<T: PartialEq>(items: impl IntoIterator<Item = T>) -> Option<T> {
    let mut counts: Vec<(T, usize)> = Vec::new();
    for item in items {
        if let Some(entry) = counts.iter_mut().find(|(k, _)| *k == item) {
            entry.1 += 1;
        } else {
            counts.push((item, 1));
        }
    }
    let mut best_idx = None;
    let mut best_count = 0usize;
    for (idx, (_, c)) in counts.iter().enumerate() {
        if *c > best_count {
            best_count = *c;
            best_idx = Some(idx);
        }
    }
    best_idx.map(|i| counts.swap_remove(i).0)
}

// ─── SHARED PREDICATES ───────────────────────────────────────────────────────

/// Returns `true` when spectral folding sits at or below the track's own
/// spectral ceiling on a genuine acoustic/archival smooth roll-off track with
/// zero other codec or cutoff signatures (typical of a 24 kHz studio vocal
/// reverb/effect mixed into a dark acoustic master rather than global AI BWE).
pub fn is_sub_ceiling_acoustic_folding(spectrum: &Map<String, Value>) -> bool {
    if !get_bool(spectrum, "spectral_folding_detected") {
        return false;
    }
    if get_str(spectrum, "clase_corte") != Some("no_cutoff") {
        return false;
    }
    if !(get_bool(spectrum, "decaimiento_acustico_suave")
        && get_bool(spectrum, "rolloff_banda_limitada_genuina"))
    {
        return false;
    }
    let pivot = get_f64_or(spectrum, "spectral_folding_pivot_hz", 0.0);
    let ceiling = get_f64_or(spectrum, "techo_hz", 0.0);
    if pivot <= 0.0 || ceiling <= 0.0 || ceiling > pivot + 500.0 {
        return false;
    }
    !get_bool(spectrum, "mdct_lattice_detected")
        && !get_bool(spectrum, "sbr_qmf_detectado")
        && !get_bool(spectrum, "islas_mdct_sfb21")
        && !get_bool(spectrum, "sospecha_excitador_armonico")
        && !get_bool(spectrum, "neural_vocoder_detected")
        && !get_bool(spectrum, "sospecha_corte_opus_20k")
        && !get_bool(spectrum, "modulacion_psicoacustica_20k")
        && !get_bool(spectrum, "sospecha_joint_stereo")
        && !get_bool(spectrum, "stereo_phase_coupling")
        && !get_bool(spectrum, "clipping_reconstruccion_lossy")
        && get_f64_or(spectrum, "iqr_corte_hz", 0.0) <= 550.0
        && get_f64_or(spectrum, "ratio_huecos_mdct", 0.0) <= 0.10
}

/// Returns `true` when `spectral_folding_detected` represents confirmed BWE /
/// unfiltered-sampler aliasing (excluding isolated sub-ceiling studio effects
/// on smooth acoustic roll-off masters).
pub fn has_confirmed_spectral_folding(spectrum: &Map<String, Value>) -> bool {
    get_bool(spectrum, "spectral_folding_detected") && !is_sub_ceiling_acoustic_folding(spectrum)
}

pub fn has_lossy_codec_proof(spectrum: &Map<String, Value>) -> bool {
    get_bool(spectrum, "mdct_lattice_detected")
        || get_bool(spectrum, "sbr_qmf_detectado")
        || get_bool(spectrum, "islas_mdct_sfb21")
        || get_bool(spectrum, "sospecha_excitador_armonico")
        || get_bool(spectrum, "neural_vocoder_detected")
        || has_confirmed_spectral_folding(spectrum)
        || get_bool(spectrum, "sospecha_corte_opus_20k")
        || get_bool(spectrum, "modulacion_psicoacustica_20k")
}

pub fn is_hires_source_nyquist_cutoff(sr: i64, spectrum: &Map<String, Value>) -> bool {
    if sr < 88200 {
        return false;
    }
    if get_str(spectrum, "clase_corte") != Some("far_cutoff") {
        return false;
    }
    if has_lossy_codec_proof(spectrum) {
        return false;
    }
    matches!(get_f64_opt(spectrum, "frecuencia_corte"), Some(fc) if (20500.0..=24800.0).contains(&fc))
}

pub fn has_non_opus_codec_signature(spectrum: &Map<String, Value>) -> bool {
    let lattice_family = get_str(spectrum, "mdct_lattice_family").unwrap_or("");
    let non_opus_lattice = get_bool(spectrum, "mdct_lattice_detected")
        && !lattice_family.is_empty()
        && lattice_family != "CELT-960 (Opus)"
        && !lattice_family.contains("Opus");
    non_opus_lattice
        || get_bool(spectrum, "islas_mdct_sfb21")
        || get_bool(spectrum, "sbr_qmf_detectado")
        || get_bool(spectrum, "neural_vocoder_detected")
        || has_confirmed_spectral_folding(spectrum)
}

pub fn has_celt_opus_signature(spectrum: &Map<String, Value>) -> bool {
    let family = get_str(spectrum, "mdct_lattice_family").unwrap_or("");
    if get_bool(spectrum, "mdct_lattice_detected")
        && (family == "CELT-960 (Opus)" || family.contains("Opus"))
    {
        return true;
    }
    get_f64_or(spectrum, "celt_lattice_snr", 0.0) >= 3.8
}

fn dsd_band_label(spectrum: &Map<String, Value>) -> &'static str {
    match get_str(spectrum, "perfil_dsd") {
        Some("dsd128_40_80k") => "40-80 kHz",
        Some("scarlet_30k") => "23-40 kHz",
        _ => "24-40 kHz",
    }
}

fn format_comb_detail(forensic: &Map<String, Value>) -> String {
    let step_opt = forensic.get("paso_reticula_mediano").filter(|v| !v.is_null());
    let entropy_opt = forensic.get("lsb8_entropia_bits").filter(|v| !v.is_null());
    let bins_int = forensic.get("lsb8_cajones_ocupados").and_then(|v| v.as_i64());
    let has_partial_bins = bins_int.is_some_and(|b| b > 0 && b < 256);
    let mut parts: Vec<String> = Vec::new();
    if let Some(step) = step_opt {
        let step_s = fmt_py_value(Some(step), "");
        if !step_s.is_empty() {
            if has_partial_bins {
                parts.push(format!("lattice step {step_s}"));
            } else {
                parts.push(format!("global lattice step {step_s} integers"));
            }
        }
    }
    if let Some(ent) = entropy_opt {
        let ent_s = fmt_py_value(Some(ent), "");
        if !ent_s.is_empty() {
            parts.push(format!("entropy {ent_s} bits"));
        }
    }
    if let Some(b) = bins_int.filter(|&b| b > 0 && b < 256) {
        parts.push(format!("{b}/256 bins occupied"));
    }
    if parts.is_empty() {
        "periodic LSB quantisation grid".to_string()
    } else {
        parts.join(", ")
    }
}

fn is_contradictory_clean_note(note: &str) -> bool {
    let low = note.to_lowercase();
    low.starts_with("inconclusive 20.00 khz shelf")
        || low.starts_with("stationary harmonic/tonal programme")
        || low.starts_with("borderline high-res bandwidth")
        || low.starts_with("acoustic or low-brightness mix")
        || low.starts_with("genuine analogue/archival transfer")
        || low.starts_with("genuine analogue high-res master")
        || low.starts_with("genuine 24-bit")
        || low.starts_with("genuine 32-bit")
}

pub fn opus_corroboration_flags(spectrum: &Map<String, Value>) -> (bool, bool, bool) {
    let opus_eligible = get_bool(spectrum, "sospecha_corte_opus_20k")
        && !(get_bool(spectrum, "es_transferencia_dsd")
            || get_bool(spectrum, "rolloff_analogico_genuino"));
    if !opus_eligible {
        return (false, false, false);
    }
    let iqr = get_f64_or(spectrum, "iqr_corte_hz", 0.0);
    let holes = get_f64_or(spectrum, "ratio_huecos_mdct", 0.0);
    let iqr_suppressed_by_opus =
        get_bool(spectrum, "sospecha_joint_stereo") || iqr > 550.0 || holes > 0.10;
    let other_corroboration = iqr_suppressed_by_opus
        || get_bool(spectrum, "modulacion_psicoacustica_20k")
        || get_bool(spectrum, "mdct_lattice_detected");
    let ceiling_hz = get_f64_opt(spectrum, "techo_hz");
    let has_sub_peak = if spectrum.contains_key("celt_lattice_snr") {
        let celt_snr = get_f64_or(spectrum, "celt_lattice_snr", 0.0);
        let lat_snr = get_f64_or(spectrum, "mdct_lattice_snr", 0.0);
        let drop_20k = get_f64_or(spectrum, "caida_opus_20k_db", 0.0);
        celt_snr >= 3.8 || (lat_snr >= 4.8 && drop_20k >= 25.0)
    } else {
        get_f64_or(spectrum, "mdct_lattice_snr", 0.0) >= 3.8
    };
    let sub_lattice = !other_corroboration
        && ceiling_hz.is_none_or(|c| c <= 20600.0)
        && has_sub_peak;
    (iqr_suppressed_by_opus, other_corroboration, sub_lattice)
}

fn has_clean_active_24bit_lattice(bdi: Option<&Map<String, Value>>) -> bool {
    let Some(bdi) = bdi else {
        return false;
    };
    let forensic = get_obj(bdi, "forense_bits");
    get_str(bdi, "lsbs") == Some("active")
        && !forensic.is_some_and(|f| get_bool(f, "es_padded_16_en_24"))
        && !forensic.is_some_and(|f| get_bool(f, "es_24bit_escalado_en_peine"))
        && !forensic.is_some_and(|f| get_bool(f, "es_16bit_dither_en_24"))
}

fn is_codec_clean_core(
    spectrum: &Map<String, Value>,
    category: &str,
    rel_cutoff: Option<f64>,
) -> bool {
    let near_adc_edge = category == "no_cutoff"
        || (category == "near_nyquist_cutoff" && rel_cutoff.unwrap_or(0.0) >= 0.94);
    near_adc_edge
        && !get_bool(spectrum, "sospecha_joint_stereo")
        && !get_bool(spectrum, "sospecha_corte_opus_20k")
        && !get_bool(spectrum, "sbr_qmf_detectado")
        && !get_bool(spectrum, "modulacion_psicoacustica_20k")
        && !get_bool(spectrum, "mdct_lattice_detected")
        && !get_bool(spectrum, "neural_vocoder_detected")
        && !has_confirmed_spectral_folding(spectrum)
        && get_f64_or(spectrum, "iqr_corte_hz", 0.0) <= 550.0
        && get_f64_or(spectrum, "ratio_huecos_mdct", 0.0) <= 0.10
}

fn allows_dark_sparse_iqr_rescue(
    sr: i64,
    spectrum: &Map<String, Value>,
    md5_state: Option<&str>,
) -> bool {
    let centroid = get_f64_or(spectrum, "centroide_hz", 0.0);
    md5_state == Some("match")
        && sr <= 48000
        && get_str(spectrum, "clase_corte") == Some("no_cutoff")
        && centroid > 0.0
        && centroid < 460.0
        && ((get_f64_or(spectrum, "iqr_corte_hz", 0.0) <= 950.0
            && get_f64_or(spectrum, "ratio_huecos_mdct", 0.0) <= 0.01
            && get_f64_or(spectrum, "mdct_lattice_snr", 0.0) < 5.5)
            || (get_f64_or(spectrum, "techo_hz", 0.0) < 12500.0
                && get_f64_or(spectrum, "gradiente_borde_db_khz", 0.0) < 25.0
                && get_f64_or(spectrum, "ratio_huecos_mdct", 0.0) <= 0.05))
}

fn allows_24b_dark_vhs_rescue(
    sr: i64,
    bits: i64,
    is_float_pcm: bool,
    bdi: Option<&Map<String, Value>>,
    spectrum: &Map<String, Value>,
) -> bool {
    let centroid = get_f64_or(spectrum, "centroide_hz", 0.0);
    sr <= 48000
        && bits > 16
        && (is_float_pcm || bdi.and_then(|b| get_str(b, "lsbs")) == Some("active"))
        && centroid > 0.0
        && centroid < 1800.0
}

// ─── MAIN SCORING ENGINE (`calculate_score`) ─────────────────────────────────

/// Computes score, verdict, problems, notes, families, and finding_codes, and
/// stamps `familias_evidencia_lossy`, `corroboracion_multifamilia`, and
/// `finding_codes` onto `spectrum` when `spectrum` has no error (exact Python contract).
pub fn calculate_score(
    meta: &Map<String, Value>,
    spectrum: &mut Map<String, Value>,
    bdi: &Map<String, Value>,
) -> ScoreEvaluation {
    let mut ledger = ScoreLedger::new();

    let sr = get_i64_or(meta, "sample_rate", 0);
    let bits = get_i64_or(meta, "bits_per_sample", 0);
    let nyquist = sr / 2;
    let is_hires = sr >= 88200;

    if !get_bool(spectrum, "error") {
        let ceiling = get_f64_or(spectrum, "techo_hz", 0.0);
        let category = get_str(spectrum, "clase_corte").unwrap_or("no_cutoff");
        let rel_cutoff = get_f64_opt(spectrum, "distancia_nyquist");
        let rel_ceiling = match get_f64_opt(spectrum, "techo_rel_nyquist") {
            Some(v) => v,
            None => {
                if nyquist != 0 {
                    ceiling / (nyquist as f64)
                } else {
                    0.0
                }
            }
        };
        let nyq_txt = format!("{:.1} kHz", (nyquist as f64) / 1000.0);

        // 1. Content above the CD band (Hi-Res >= 88.2 kHz).
        let ultrasonic_support = get_str(spectrum, "ultrasonic_support_state");
        let hires_ultrasonic_unverified = is_hires
            && matches!(
                ultrasonic_support,
                Some("insufficient_support" | "not_evaluable")
            );
        let has_lossy_proof = has_lossy_codec_proof(spectrum);
        let hires_source_nyquist_cut = is_hires_source_nyquist_cutoff(sr, spectrum);
        let has_hires_upscale_proof = get_bool(spectrum, "muro_brickwall_nyquist")
            || get_bool(spectrum, "espejo_aliasing_detectado")
            || category == "far_cutoff"
            || has_lossy_proof;
        let hires_analog_or_dsd = get_bool(spectrum, "rolloff_analogico_genuino")
            || get_bool(spectrum, "es_transferencia_dsd");
        let hires_borderline_22k =
            sr > 48000 && (LIMIT_CD_HZ..23000.0).contains(&ceiling) && !hires_analog_or_dsd;

        if is_hires {
            if hires_ultrasonic_unverified {
                if ultrasonic_support == Some("insufficient_support") {
                    ledger.note(
                        "High-res ultrasonic verification abstained: insufficient active \
                         passband frame support in 4-20.8 kHz (requires >= 8 active frames)",
                    );
                } else {
                    ledger.note(
                        "High-res ultrasonic verification abstained: ultrasonic band is \
                         not evaluable",
                    );
                }
            } else {
                ledger.add_votes(0.0, 3.0);
                if ceiling >= 23000.0 || hires_analog_or_dsd {
                    ledger.add_votes(3.0, 0.0);
                    if ceiling < LIMIT_CD_HZ && !get_bool(spectrum, "es_transferencia_dsd") {
                        ledger.note(
                            "Genuine analogue high-res master: smooth ultrasonic \
                             roll-off with a continuous floor",
                        );
                    }
                } else if ceiling >= LIMIT_CD_HZ {
                    ledger.add_votes(1.5, 0.0);
                    ledger.note(format!(
                        "Borderline high-res bandwidth: spectral ceiling at \
                         {:.1} kHz sits just above the 22.05 kHz CD \
                         limit with limited ultrasonic extension",
                        ceiling / 1000.0
                    ));
                } else if ceiling >= 18000.0 {
                    ledger.add_votes(1.5, 0.0);
                } else if has_hires_upscale_proof {
                    ledger.penalize(
                        format!(
                            "Audible band truncated inside a {:.1} kHz high-res container: \
                             spectral ceiling sits at {:.1} kHz (well below the CD band)",
                            (sr as f64) / 1000.0,
                            ceiling / 1000.0
                        ),
                        0.40,
                        true,
                        Some(EvidenceFamily::SpectralCutoff),
                        None,
                        Some(FindingCode::HiresBelowCd),
                    );
                }
            }
        }

        // 2. High band.
        let bits_ok_acoustic = !get_bool(bdi, "aplica") || has_clean_active_24bit_lattice(Some(bdi));
        let codec_clean_core = is_codec_clean_core(spectrum, category, rel_cutoff);
        let without_signatures_lossy = codec_clean_core
            && !get_bool(spectrum, "clipping_reconstruccion_lossy")
            && !get_bool(spectrum, "islas_mdct_sfb21")
            && !get_bool(spectrum, "sospecha_excitador_armonico");
        let acoustic_exemption = get_bool(spectrum, "decaimiento_acustico_suave")
            && bits_ok_acoustic
            && without_signatures_lossy;
        let band_limited_exemption = !acoustic_exemption
            && get_bool(spectrum, "rolloff_banda_limitada_genuina")
            && bits_ok_acoustic
            && without_signatures_lossy;

        if !hires_ultrasonic_unverified {
            ledger.add_votes(0.0, 3.0);
            if sr > 48000 {
                let fmt_lbl = if is_hires { "high-res" } else { "container" };
                if ceiling >= 23000.0 || hires_analog_or_dsd {
                    ledger.add_votes(3.0, 0.0);
                } else if hires_borderline_22k {
                    ledger.add_votes(1.5, 0.0);
                } else if has_hires_upscale_proof {
                    ledger.penalize(
                        format!(
                            "No ultrasonic content for {:.1} kHz {fmt_lbl}: \
                             spectral ceiling is {:.1} kHz (below the \
                             {:.2} kHz CD limit, so the declared \
                             {:.1} kHz band is not backed by content)",
                            (sr as f64) / 1000.0,
                            ceiling / 1000.0,
                            LIMIT_CD_HZ / 1000.0,
                            (sr as f64) / 1000.0
                        ),
                        0.40,
                        true,
                        Some(EvidenceFamily::SpectralCutoff),
                        Some(EvidenceTier::HardProof),
                        Some(FindingCode::HiresNoUltrasonic),
                    );
                } else {
                    ledger.penalize(
                        format!(
                            "No verified ultrasonic content for {:.1} kHz {fmt_lbl}: \
                             spectral ceiling sits at {:.1} kHz (below the \
                             {:.2} kHz CD limit, so the declared \
                             {:.1} kHz band is not backed by content; no brickwall \
                             or lossy codec signature detected)",
                            (sr as f64) / 1000.0,
                            ceiling / 1000.0,
                            LIMIT_CD_HZ / 1000.0,
                            (sr as f64) / 1000.0
                        ),
                        0.30,
                        true,
                        Some(EvidenceFamily::SpectralCutoff),
                        Some(EvidenceTier::SoftBlocking),
                        Some(FindingCode::HiresNoUltrasonic),
                    );
                }
            } else if rel_ceiling >= 0.88 {
                ledger.add_votes(3.0, 0.0);
            } else if rel_ceiling >= 0.70 {
                ledger.add_votes(1.5, 0.0);
                if acoustic_exemption {
                    ledger.note(format!(
                        "Acoustic or low-brightness mix: spectral ceiling \
                         at {:.1} kHz ({:.0}% of Nyquist \
                         of {nyq_txt}), consistent with solo \
                         acoustic/low-centroid instrumentation",
                        ceiling / 1000.0,
                        rel_ceiling * 100.0
                    ));
                } else {
                    ledger.note(format!(
                        "Reduced high-frequency band: spectral ceiling at \
                         {:.1} kHz ({:.0}% of Nyquist of {nyq_txt})",
                        ceiling / 1000.0,
                        rel_ceiling * 100.0
                    ));
                }
            } else if acoustic_exemption {
                ledger.add_votes(1.5, 0.0);
                ledger.note(format!(
                    "Acoustic or low-brightness mix: low spectral ceiling \
                     at {:.1} kHz ({:.0}% of Nyquist \
                     of {nyq_txt}), consistent with solo \
                     acoustic/low-centroid instrumentation",
                    ceiling / 1000.0,
                    rel_ceiling * 100.0
                ));
            } else if band_limited_exemption {
                ledger.add_votes(1.5, 0.0);
                ledger.note(format!(
                    "Genuine analogue/archival transfer: smooth high-frequency \
                     roll-off with no codec signature (spectral ceiling \
                     {:.1} kHz, {:.0}% of Nyquist of {nyq_txt})",
                    ceiling / 1000.0,
                    rel_ceiling * 100.0
                ));
            } else {
                ledger.penalize(
                    format!(
                        "Unexplained low spectral ceiling: upper band drops off at \
                         {:.1} kHz ({:.0}% of Nyquist of {nyq_txt}) with no acoustic \
                         roll-off profile",
                        ceiling / 1000.0,
                        rel_ceiling * 100.0
                    ),
                    0.40,
                    true,
                    Some(EvidenceFamily::SpectralCutoff),
                    Some(EvidenceTier::SoftBlocking),
                    Some(FindingCode::LowSpectralCeiling),
                );
            }
        }

        // 3b. Morphology that no legitimate master produces.
        if get_bool(spectrum, "muro_brickwall_nyquist") {
            let src_desc = if has_lossy_proof {
                "a 44.1/48 kHz lossy source"
            } else {
                "a 44.1/48 kHz lossless master (no lossy codec signature detected)"
            };
            ledger.penalize(
                format!(
                    "Upscaled from {src_desc} into a high-res container: \
                     abrupt brickwall drop at the CD/DAT Nyquist \
                     ({:.1} dB/kHz, {:.1} dB step into silence)",
                    clean_zero(get_f64_or(spectrum, "gradiente_nyquist_db_khz", 0.0)),
                    clean_zero(get_f64_or(spectrum, "salto_ultrasonico_db", 0.0))
                ),
                0.55,
                true,
                Some(EvidenceFamily::SpectralCutoff),
                None,
                Some(FindingCode::NyquistBrickwall),
            );
        }
        if get_bool(spectrum, "espejo_aliasing_detectado") {
            ledger.penalize(
                format!(
                    "Unfiltered-interpolator upscale (spectral aliasing): \
                     ultrasonic band mirrors content below 22.05 kHz \
                     (r = {:.2})",
                    clean_zero(get_f64_or(spectrum, "correlacion_espejo_22k", 0.0))
                ),
                0.40,
                true,
                Some(EvidenceFamily::SpectralCutoff),
                None,
                Some(FindingCode::AliasingMirror),
            );
        }
        if get_bool(spectrum, "es_transferencia_dsd") {
            let dsd_band = dsd_band_label(spectrum);
            ledger.note(format!(
                "Genuine DSD/SACD transfer: characteristic ultrasonic \
                 noise-shaping profile detected in {dsd_band}"
            ));
        }

        // 3. Cut-off.
        let abstain_hires_nyq_cut =
            category == "far_cutoff" && hires_source_nyquist_cut && hires_ultrasonic_unverified;
        if !abstain_hires_nyq_cut {
            ledger.add_votes(0.0, 3.0);
        }
        if abstain_hires_nyq_cut {
            // Stage 0.1 abstention: do not turn an unverified Hi-Res source-Nyquist
            // boundary (20.5-24.8 kHz) into a HardProof upscale penalty on < 8 active frames.
        } else if category == "far_cutoff" {
            let fc = get_f64_or(spectrum, "frecuencia_corte", 0.0);
            let rc_pct = rel_cutoff.unwrap_or(0.0) * 100.0;
            if get_bool(spectrum, "es_transferencia_dsd")
                || get_bool(spectrum, "rolloff_analogico_genuino")
            {
                let master_kind = if get_bool(spectrum, "es_transferencia_dsd") {
                    "DSD/SACD transfer"
                } else {
                    "analogue high-res master"
                };
                ledger.note(format!(
                    "Genuine {master_kind} roll-off: musical \
                     band ends naturally at {:.1} kHz ({:.0}% of Nyquist)",
                    fc / 1000.0,
                    rc_pct
                ));
            } else if hires_source_nyquist_cut {
                ledger.penalize(
                    format!(
                        "Source sample-rate Nyquist limit (artificial cut-off at \
                         {:.1} kHz, {:.0}% of Nyquist of {nyq_txt}): \
                         high frequencies stop at a 44.1/48 kHz master boundary \
                         (no lossy codec signature detected)",
                        fc / 1000.0,
                        rc_pct
                    ),
                    0.40,
                    true,
                    Some(EvidenceFamily::SpectralCutoff),
                    None,
                    Some(FindingCode::HiresUpscaleCutoff),
                );
            } else if is_hires && get_bool(spectrum, "muro_brickwall_nyquist") {
                ledger.penalize(
                    format!(
                        "Upscaled lower-rate source (artificial cut-off at \
                         {:.1} kHz, {:.0}% of Nyquist of {nyq_txt}): \
                         high frequencies stop at the source Nyquist",
                        fc / 1000.0,
                        rc_pct
                    ),
                    0.40,
                    true,
                    Some(EvidenceFamily::SpectralCutoff),
                    None,
                    Some(FindingCode::HiresUpscaleCutoff),
                );
            } else {
                ledger.penalize(
                    format!(
                        "Lossy codec signature (artificial cut-off at \
                         {:.1} kHz, {:.0}% of Nyquist of {nyq_txt}): \
                         high frequencies are sharply cut off",
                        fc / 1000.0,
                        rc_pct
                    ),
                    0.40,
                    true,
                    Some(EvidenceFamily::SpectralCutoff),
                    None,
                    Some(FindingCode::ArtificialCutoff),
                );
            }
        } else if category == "near_nyquist_cutoff" {
            let backed_24b_adc = bits > 16
                && sr <= 48000
                && (acoustic_exemption || band_limited_exemption)
                && get_bool(spectrum, "native_24bit_hf_tail");
            if (((0.75..0.88).contains(&rel_ceiling)) || backed_24b_adc)
                && rel_cutoff.unwrap_or(0.0) >= 0.95
                && without_signatures_lossy
            {
                ledger.add_votes(1.5, 0.0);
            }
            let fc = get_f64_or(spectrum, "frecuencia_corte", 0.0);
            let rc_pct = rel_cutoff.unwrap_or(0.0) * 100.0;
            ledger.note(format!(
                "Ambiguous near-Nyquist transition at \
                 {:.1} kHz ({:.0}% of Nyquist): consistent with the \
                 anti-alias filter of a legitimate master AND with a \
                 high-rate codec — inconclusive",
                fc / 1000.0,
                rc_pct
            ));
        } else {
            ledger.add_votes(3.0, 0.0);
        }

        // 4. High-band metrics.
        let skip_high_band = band_limited_exemption
            || (acoustic_exemption && rel_ceiling < 0.70)
            || (acoustic_exemption
                && rel_ceiling < 0.88
                && get_f64_or(spectrum, "ratio", 0.0) <= 0.01);
        if get_bool(spectrum, "ratio_aplica") && !skip_high_band {
            ledger.add_votes(0.0, 2.0);
            let r = get_f64_or(spectrum, "ratio", 0.0);
            if r > 0.05 {
                ledger.add_votes(2.0, 0.0);
            } else if r > 0.01 {
                ledger.add_votes(1.0, 0.0);
            } else {
                ledger.note(format!(
                    "Very low high-to-mid energy balance (high/mid ratio {:.5})",
                    clean_zero(r)
                ));
            }

            ledger.add_votes(0.0, 1.0);
            if get_f64_or(spectrum, "var_alta_db", 0.0) > 3.0 {
                ledger.add_votes(1.0, 0.0);
            }
        }

        if let Some(sep) = get_f64_opt(spectrum, "separacion_stereo") {
            if !get_bool(spectrum, "es_dual_mono") {
                ledger.add_votes(0.0, 1.0);
                if sep > 0.1 {
                    ledger.add_votes(1.0, 0.0);
                }
            }
        }

        // 4b. Mid/Side, cut-off jitter, MDCT subband holes, and forensic pillars.
        if get_bool(spectrum, "es_dual_mono") {
            ledger.note(
                "Dual-mono programme: left and right channels carry the same \
                 audio, so stereo separation is not informative",
            );
        }
        if get_bool(spectrum, "sospecha_joint_stereo") {
            let delta_ms = get_f64_or(spectrum, "delta_corte_ms_hz", 0.0);
            let delta_part = if delta_ms >= 100.0 {
                format!(", cut-off delta {:.0} Hz", delta_ms)
            } else {
                String::new()
            };
            ledger.penalize(
                format!(
                    "Lossy joint-stereo signature (e.g. MP3/AAC/Vorbis): Side channel (L-R) \
                     collapses at high frequencies (Mid-Side drop {:.1} dB{delta_part})",
                    clean_zero(get_f64_or(spectrum, "caida_side_agudos_db", 0.0))
                ),
                0.30,
                true,
                Some(EvidenceFamily::StereoCollapse),
                None,
                Some(FindingCode::JointStereoCollapse),
            );
        } else if get_bool(spectrum, "stereo_phase_coupling") {
            ledger.penalize(
                format!(
                    "Lossy intensity-stereo / channel-coupling signature: \
                     inter-channel coherence snaps from {:.2} \
                     to {:.2} (step +{:.2}) \
                     with {:.0}% IPD phase lock",
                    clean_zero(get_f64_or(spectrum, "msc_lo", 0.0)),
                    clean_zero(get_f64_or(spectrum, "msc_hi", 0.0)),
                    clean_zero(get_f64_or(spectrum, "msc_step_hf", 0.0)),
                    clean_zero(get_f64_or(spectrum, "ipd_phase_lock_hf", 0.0) * 100.0)
                ),
                0.25,
                true,
                Some(EvidenceFamily::StereoCollapse),
                Some(EvidenceTier::SoftBlocking),
                Some(FindingCode::StereoPhaseCoupling),
            );
        }

        let iqr = get_f64_or(spectrum, "iqr_corte_hz", 0.0);
        let (iqr_suppressed_by_opus, opus_other_corroboration, opus_sub_lattice) =
            opus_corroboration_flags(spectrum);
        if iqr > 550.0 && !iqr_suppressed_by_opus {
            let extreme_jitter = iqr > 1800.0
                && !get_bool(spectrum, "es_estacionario")
                && !get_bool(spectrum, "rolloff_analogico_genuino")
                && !get_bool(spectrum, "es_transferencia_dsd");
            if extreme_jitter {
                ledger.penalize(
                    format!(
                        "Severe frame-adaptive lossy codec signature: instantaneous \
                         cut-off jitters strongly across frames (IQR {:.0} Hz)",
                        iqr
                    ),
                    0.30,
                    true,
                    Some(EvidenceFamily::TemporalModulation),
                    None,
                    Some(FindingCode::CutoffJitter),
                );
            } else {
                ledger.penalize(
                    format!(
                        "Mild frame-to-frame cut-off variation (advisory): instantaneous \
                         cut-off shifts across frames (IQR {:.0} Hz)",
                        iqr
                    ),
                    0.20,
                    false,
                    Some(EvidenceFamily::TemporalModulation),
                    None,
                    Some(FindingCode::CutoffJitter),
                );
            }
        }

        let holes_ratio = get_f64_or(spectrum, "ratio_huecos_mdct", 0.0);
        if holes_ratio > 0.10 {
            ledger.penalize(
                format!(
                    "Lossy codec MDCT spectral holes: zeroed-out high-frequency \
                     subbands in {:.0}% of loud frames",
                    holes_ratio * 100.0
                ),
                0.25,
                false,
                Some(EvidenceFamily::TemporalModulation),
                None,
                Some(FindingCode::MdctSpectralHoles),
            );
        }

        if get_bool(spectrum, "islas_mdct_sfb21") {
            let sfb_ratio = get_f64_opt(spectrum, "ratio_huecos_sfb21")
                .filter(|&v| v != 0.0)
                .or_else(|| get_f64_opt(spectrum, "ratio_apagado_sfb21").filter(|&v| v != 0.0))
                .unwrap_or(0.0);
            ledger.penalize(
                format!(
                    "Intermittent high-frequency spectral islands (16-20.5 kHz, \
                     typical of lowpass-disabled MP3 sfb21): \
                     P90-P10 gap {:.1} dB, {:.0}% of frames zeroed",
                    clean_zero(get_f64_or(spectrum, "brecha_p90_p10_agudos_db", 0.0)),
                    clean_zero(sfb_ratio * 100.0)
                ),
                0.25,
                true,
                Some(EvidenceFamily::TemporalModulation),
                None,
                Some(FindingCode::Mp3Sfb21Islands),
            );
        }

        if get_bool(spectrum, "sospecha_excitador_armonico") {
            ledger.penalize(
                format!(
                    "Artificial high-frequency reconstruction (harmonic exciter / SBR): \
                     synthetic upper band tracks lower-band envelope \
                     (r = {:.2}, {:.1} dB notch)",
                    clean_zero(get_f64_or(spectrum, "corr_env_excitador", 0.0)),
                    clean_zero(get_f64_or(spectrum, "muesca_excitador_db", 0.0))
                ),
                0.30,
                true,
                Some(EvidenceFamily::SpectralEnvelope),
                None,
                Some(FindingCode::ExciterRectification),
            );
        } else if get_bool(spectrum, "sbr_qmf_detectado") {
            ledger.penalize(
                format!(
                    "HE-AAC / SBR bandwidth extension transcode: seamless QMF \
                     subband replication detected (patch correlation \
                     r = {:.2}, Z = {:.1} sigma)",
                    clean_zero(get_f64_or(spectrum, "sbr_qmf_correlacion", 0.0)),
                    clean_zero(get_f64_or(spectrum, "sbr_qmf_z", 0.0))
                ),
                0.55,
                true,
                Some(EvidenceFamily::FilterbankLattice),
                None,
                Some(FindingCode::SbrReplica),
            );
        }

        if get_bool(spectrum, "modulacion_psicoacustica_20k")
            && !(get_bool(spectrum, "sospecha_corte_opus_20k") && iqr > 550.0)
        {
            ledger.penalize(
                format!(
                    "Frame-adaptive lossy codec modulation above 20 kHz: \
                     upper band pumps with signal frames (median drop \
                     {:.1} dB, P95-P05 spread {:.1} dB)",
                    clean_zero(get_f64_or(spectrum, "caida_modulacion_20k_db", 0.0)),
                    clean_zero(get_f64_or(spectrum, "brecha_modulacion_20k_db", 0.0))
                ),
                0.30,
                true,
                Some(EvidenceFamily::TemporalModulation),
                None,
                Some(FindingCode::PsychoacousticMod20k),
            );
        }

        if get_bool(spectrum, "mdct_lattice_detected") {
            let family = get_str(spectrum, "mdct_lattice_family")
                .filter(|s| !s.is_empty())
                .unwrap_or("MDCT");
            let snr_grid = get_f64_or(spectrum, "mdct_lattice_snr", 0.0);
            ledger.penalize(
                format!(
                    "Full-bandwidth lossy transcode signature: phase-locked lapped \
                     transform quantization lattice detected \
                     ({family}, Z = {:.1} sigma)",
                    clean_zero(snr_grid)
                ),
                0.55,
                true,
                Some(EvidenceFamily::FilterbankLattice),
                None,
                Some(FindingCode::LappedCodecLattice),
            );
        }

        if get_bool(spectrum, "neural_vocoder_detected") {
            let spacing = clean_zero(get_f64_or(spectrum, "vocoder_comb_spacing_hz", 0.0));
            let comb_z = clean_zero(get_f64_or(spectrum, "vocoder_hf_comb_z", 0.0));
            let ph_diff = clean_zero(get_f64_or(spectrum, "vocoder_phase_coh_diff", 0.0));
            let vocoder_msg = if ph_diff >= 0.12 {
                format!(
                    "AI super-resolution / neural vocoder synthesis signature: \
                     periodic high-frequency spectral comb ({spacing:.1} Hz spacing, \
                     Z = {comb_z:.1} sigma) with phase-locked upper band \
                     (phase coherence delta +{ph_diff:.2})"
                )
            } else {
                format!(
                    "Neural audio codec synthesis signature: periodic high-frequency \
                     harmonic comb ({spacing:.1} Hz spacing, Z = {comb_z:.1} sigma)"
                )
            };
            ledger.penalize(
                vocoder_msg,
                0.55,
                true,
                Some(EvidenceFamily::FilterbankLattice),
                Some(EvidenceTier::HardProof),
                Some(FindingCode::NeuralVocoderArtifacts),
            );
        }

        if has_confirmed_spectral_folding(spectrum)
            && !get_bool(spectrum, "sbr_qmf_detectado")
            && !get_bool(spectrum, "sospecha_excitador_armonico")
        {
            ledger.penalize(
                format!(
                    "Time-domain spectral folding / aliasing (AI bandwidth extension \
                     or unfiltered low-rate sampler): upper band mirrors lower-band \
                     trajectories around {:.2} kHz \
                     (r = {:.2}, Z = {:.1} sigma)",
                    clean_zero(get_f64_or(spectrum, "spectral_folding_pivot_hz", 0.0) / 1000.0),
                    clean_zero(get_f64_or(spectrum, "spectral_folding_corr", 0.0)),
                    clean_zero(get_f64_or(spectrum, "spectral_folding_z", 0.0))
                ),
                0.55,
                true,
                Some(EvidenceFamily::SpectralEnvelope),
                Some(EvidenceTier::HardProof),
                Some(FindingCode::SpectralFoldingBwe),
            );
        } else if is_sub_ceiling_acoustic_folding(spectrum)
            && !get_bool(spectrum, "sbr_qmf_detectado")
            && !get_bool(spectrum, "sospecha_excitador_armonico")
        {
            ledger.note(format!(
                "Sub-ceiling spectral mirroring around {:.2} kHz (r = {:.2}, \
                 Z = {:.1} sigma) on an acoustic roll-off track: consistent with \
                 a band-limited studio effect or reverb (no lossy codec signature detected)",
                clean_zero(get_f64_or(spectrum, "spectral_folding_pivot_hz", 0.0) / 1000.0),
                clean_zero(get_f64_or(spectrum, "spectral_folding_corr", 0.0)),
                clean_zero(get_f64_or(spectrum, "spectral_folding_z", 0.0))
            ));
        }

        // Steep 20.00 kHz shelf (libopus fullband or high-rate codec low-pass).
        if get_bool(spectrum, "sospecha_corte_opus_20k")
            && !(get_bool(spectrum, "es_transferencia_dsd")
                || get_bool(spectrum, "rolloff_analogico_genuino"))
        {
            let corroborated_20k = opus_other_corroboration || opus_sub_lattice;
            if corroborated_20k {
                let drop_20k = clean_zero(get_f64_or(spectrum, "caida_opus_20k_db", 0.0));
                let msg_20k = if has_non_opus_codec_signature(spectrum) {
                    format!(
                        "Steep 20.00 kHz codec low-pass shelf \
                         ({drop_20k:.0} dB) corroborated by filterbank evidence"
                    )
                } else if has_celt_opus_signature(spectrum) {
                    format!(
                        "Opus (libopus) fullband transcode signature: steep 20.00 kHz \
                         shelf ({drop_20k:.0} dB) corroborated by CELT/codec evidence"
                    )
                } else {
                    format!(
                        "Steep 20.00 kHz codec low-pass shelf ({drop_20k:.0} dB, \
                         consistent with fullband Opus/high-rate codec) corroborated \
                         by codec evidence"
                    )
                };
                ledger.penalize(
                    msg_20k,
                    if opus_sub_lattice { 0.45 } else { 0.20 },
                    opus_sub_lattice,
                    Some(EvidenceFamily::SpectralCutoff),
                    None,
                    Some(FindingCode::Opus20kCutoff),
                );
            } else if category != "far_cutoff" {
                ledger.note(
                    "Inconclusive 20.00 kHz shelf: consistent with both a \
                     libopus fullband encode and a mastering low-pass filter \
                     (no other codec signature found)",
                );
            }
        }

        // Nature of the clipping.
        if get_bool(spectrum, "clipping_reconstruccion_lossy") {
            ledger.penalize(
                format!(
                    "Lossy decoding overshoot (Gibbs ringing): \
                     {:.0}% of clipping \
                     events are isolated 1-2 sample spikes under a <20.5 kHz band limit",
                    clean_zero(get_f64_or(spectrum, "clipping_fraccion_cortos", 0.0) * 100.0)
                ),
                0.25,
                false,
                Some(EvidenceFamily::TemporalModulation),
                None,
                Some(FindingCode::GibbsLossyClipping),
            );
        }
        if get_bool(spectrum, "clipping_mastering_limitador") {
            ledger.note(
                "Mastering brickwall limiter peaks: 4+ consecutive clipped \
                 samples with full-bandwidth content up to Nyquist \
                 (loudness mastering observation, not an authenticity defect)",
            );
        }

        // 5. Format/content coherence for >16-bit at <= 48 kHz.
        if bits > 16 && sr <= 48000 {
            let cutoff_txt = if get_bool(spectrum, "frecuencia_corte") {
                format!(
                    "cut at {:.1} kHz",
                    get_f64_or(spectrum, "frecuencia_corte", 0.0) / 1000.0
                )
            } else {
                format!(
                    "limited to {:.0}% of Nyquist ({:.1} kHz)",
                    rel_ceiling * 100.0,
                    ceiling / 1000.0
                )
            };
            let native_24b_tail_ok = category != "far_cutoff"
                && (acoustic_exemption || band_limited_exemption)
                && get_bool(spectrum, "native_24bit_hf_tail");
            let native_24b_analog_ok = category == "no_cutoff"
                && (acoustic_exemption || band_limited_exemption)
                && get_bool(spectrum, "native_24bit_analog_floor")
                && !get_bool(spectrum, "mdct_lattice_detected")
                && !get_bool(spectrum, "stereo_phase_coupling")
                && !get_bool(spectrum, "noise_shaped_16_in_24");

            if native_24b_tail_ok {
                ledger.note(format!(
                    "Genuine {bits}-bit high-headroom master: continuous sub-ceiling \
                     converter roll-off up to Nyquist backs the declared \
                     {bits}-bit/{:.1} kHz format",
                    (sr as f64) / 1000.0
                ));
            } else if native_24b_analog_ok {
                ledger.note(format!(
                    "Genuine {bits}-bit analogue/tape master: continuous broadband floor \
                     up to Nyquist backs the declared {bits}-bit/{:.1} kHz format",
                    (sr as f64) / 1000.0
                ));
            } else if category == "far_cutoff" || rel_ceiling < 0.88 {
                let container_tier = if category == "far_cutoff" {
                    EvidenceTier::HardProof
                } else {
                    EvidenceTier::SoftBlocking
                };
                ledger.penalize(
                    format!(
                        "Band-limited audio inside a {bits}-bit/{:.1} kHz container: \
                         high frequencies are {cutoff_txt} \
                         (declared format is not backed by spectral bandwidth)",
                        (sr as f64) / 1000.0
                    ),
                    0.25,
                    true,
                    Some(EvidenceFamily::BitDepthContainer),
                    Some(container_tier),
                    Some(FindingCode::ContainerNotBacked),
                );
            } else if (0.88..0.95).contains(&rel_ceiling) {
                let is_float_pcm = get_bool(meta, "is_float_pcm");
                let bits_clean = is_float_pcm || has_clean_active_24bit_lattice(Some(bdi));
                let without_codec_nor_brickwall = codec_clean_core
                    && (get_f64_or(spectrum, "gradiente_borde_db_khz", 0.0) < 35.0
                        || (rel_ceiling >= 0.94
                            && rel_cutoff.unwrap_or(0.0) >= 0.96
                            && get_f64_or(spectrum, "iqr_corte_hz", 0.0) <= 150.0));
                if !(bits_clean && without_codec_nor_brickwall) {
                    ledger.penalize(
                        format!(
                            "Band-limited audio inside a {bits}-bit/{:.1} kHz container: \
                             high frequencies are {cutoff_txt} \
                             (declared format is not backed by spectral bandwidth)",
                            (sr as f64) / 1000.0
                        ),
                        0.25,
                        true,
                        Some(EvidenceFamily::BitDepthContainer),
                        Some(EvidenceTier::SoftBlocking),
                        Some(FindingCode::ContainerNotBacked),
                    );
                } else if is_float_pcm {
                    ledger.note(format!(
                        "Genuine 32-bit float master with studio anti-aliasing filter: \
                         smooth transition band ({:.0}% of Nyquist, no lossy signature)",
                        rel_ceiling * 100.0
                    ));
                } else {
                    ledger.note(format!(
                        "Genuine {bits}-bit master with studio anti-aliasing filter: \
                         smooth transition band ({:.0}% of Nyquist, \
                         active LSB lattice and no lossy signature)",
                        rel_ceiling * 100.0
                    ));
                }
            }
        }
    } else if let Some(err) = get_str(spectrum, "error").filter(|s| !s.trim().is_empty()) {
        ledger.note(format!(
            "Spectral analysis skipped: {err} (no authenticity verdict can be issued)"
        ));
    }

    // 6. LSB utilisation: it ONLY penalises (Block 4).
    if get_bool(bdi, "aplica") {
        let lsbs = get_str(bdi, "lsbs");
        let empty_map = Map::new();
        let forensic = get_obj(bdi, "forense_bits").unwrap_or(&empty_map);

        if lsbs == Some("empty") {
            let frac_s = fmt_py_value(bdi.get("fraccion_16bit_grid"), "?");
            let eff_s = fmt_py_value(bdi.get("resolucion_efectiva_bits"), "?");
            let eff_lt_16 = bdi
                .get("resolucion_efectiva_bits")
                .and_then(|v| v.as_f64())
                .is_some_and(|e| e < 16.0);
            if get_bool(forensic, "es_padded_16_en_24") {
                let tz_s = fmt_py_value(forensic.get("trailing_zeros_lsb"), "8");
                let src_lbl = if eff_lt_16 {
                    "Lower-bit-depth audio"
                } else {
                    "16-bit audio"
                };
                ledger.penalize(
                    format!(
                        "{src_lbl} zero-padded inside a {bits}-bit container \
                         (LSBs are empty: {frac_s}% of samples \
                         on the 16-bit grid, {tz_s} \
                         trailing zero bits; effective resolution \
                         {eff_s} bits)"
                    ),
                    0.40,
                    true,
                    Some(EvidenceFamily::BitDepthContainer),
                    None,
                    Some(FindingCode::Padded16In24),
                );
            } else if get_bool(forensic, "es_16bit_dither_en_24") {
                let occ = clean_zero(get_f64_or(forensic, "lsb8_ocupacion_interior", 0.0) * 100.0);
                ledger.penalize(
                    format!(
                        "16-bit source padded with synthetic boundary micro-dither \
                         inside a {bits}-bit container ({frac_s}% \
                         of samples hug the 16-bit grid, interior LSB8 occupancy {occ:.2}%; \
                         effective resolution ~16 bits)"
                    ),
                    0.80,
                    true,
                    Some(EvidenceFamily::BitDepthContainer),
                    None,
                    Some(FindingCode::Dither16In24),
                );
            } else {
                ledger.penalize(
                    format!(
                        "Bit-depth upscale from a 16-bit source (LSBs are empty: \
                         {frac_s}% of samples on the 16-bit grid; \
                         effective resolution {eff_s} bits \
                         in a {bits}-bit container)"
                    ),
                    0.40,
                    true,
                    Some(EvidenceFamily::BitDepthContainer),
                    None,
                    Some(FindingCode::EmptyLsbs),
                );
            }
        } else if lsbs == Some("partial") {
            let frac_s = fmt_py_value(bdi.get("fraccion_16bit_grid"), "?");
            let eff_s = fmt_py_value(bdi.get("resolucion_efectiva_bits"), "?");
            ledger.penalize(
                format!(
                    "Partially inactive LSBs (advisory): {frac_s}% of samples align \
                     with the 16-bit grid (effective resolution ~{eff_s} bits \
                     in a {bits}-bit container)"
                ),
                0.15,
                false,
                Some(EvidenceFamily::BitDepthContainer),
                None,
                Some(FindingCode::PartialLsbs),
            );
        } else if lsbs == Some("indeterminate") && get_bool(bdi, "error") {
            let err_s = fmt_py_value(bdi.get("error"), "");
            ledger.note(format!("Bit-depth LSB check skipped: {err_s}"));
        }

        // Native-integer audit (zero padding and quantisation comb).
        if get_bool(forensic, "es_padded_16_en_24") && lsbs != Some("empty") {
            let tz_s = fmt_py_value(forensic.get("trailing_zeros_lsb"), "8");
            let eff_lt_16 = bdi
                .get("resolucion_efectiva_bits")
                .and_then(|v| v.as_f64())
                .is_some_and(|e| e < 16.0);
            let src_lbl = if eff_lt_16 {
                "Lower-bit-depth audio"
            } else {
                "16-bit audio"
            };
            ledger.penalize(
                format!(
                    "{src_lbl} zero-padded inside a {bits}-bit container \
                     (the lowest {tz_s} bits are always \
                     zero across the whole file)"
                ),
                0.40,
                true,
                Some(EvidenceFamily::BitDepthContainer),
                None,
                Some(FindingCode::Padded16In24),
            );
        }
        if get_bool(forensic, "es_24bit_escalado_en_peine") {
            let comb_detail = format_comb_detail(forensic);
            ledger.penalize(
                format!(
                    "16-bit source gain-scaled into a {bits}-bit container \
                     (quantisation comb in the lowest 8 bits: {comb_detail})"
                ),
                0.40,
                true,
                Some(EvidenceFamily::BitDepthContainer),
                None,
                Some(FindingCode::GainComb24),
            );
        }
        if get_bool(forensic, "es_16bit_dither_en_24") && lsbs != Some("empty") {
            let occ = clean_zero(get_f64_or(forensic, "lsb8_ocupacion_interior", 0.0) * 100.0);
            ledger.penalize(
                format!(
                    "16-bit source padded with synthetic boundary micro-dither \
                     inside a {bits}-bit container (interior LSB8 occupancy {occ:.2}%)"
                ),
                0.40,
                true,
                Some(EvidenceFamily::BitDepthContainer),
                None,
                Some(FindingCode::Dither16In24),
            );
        }
        if get_bool(spectrum, "noise_shaped_16_in_24")
            && lsbs != Some("empty")
            && !get_bool(forensic, "es_padded_16_en_24")
            && !get_bool(forensic, "es_24bit_escalado_en_peine")
            && !get_bool(forensic, "es_16bit_dither_en_24")
        {
            let floor_txt = match get_f64_opt(spectrum, "quiet_hf_floor_dbfs") {
                Some(fq) => format!("{:.1} dBFS", clean_zero(fq)),
                None => "elevated".to_string(),
            };
            ledger.penalize(
                format!(
                    "Noise-shaped 16-bit dither floor inside a {bits}-bit container \
                     (quiet 19-21.5 kHz floor {floor_txt}, \
                     +{:.1} dB upper-band rise, flatness {:.2})",
                    clean_zero(get_f64_or(spectrum, "quiet_hf_slope_db", 0.0)),
                    clean_zero(get_f64_or(spectrum, "quiet_hf_flatness", 0.0))
                ),
                0.30,
                true,
                Some(EvidenceFamily::BitDepthContainer),
                Some(EvidenceTier::SoftBlocking),
                Some(FindingCode::NoiseShaped16In24),
            );
        }
    }

    let hires_ultrasonic_unverified = is_hires
        && !get_bool(spectrum, "error")
        && matches!(
            get_str(spectrum, "ultrasonic_support_state"),
            Some("insufficient_support" | "not_evaluable")
        );
    let sep_inband_invalid = !get_bool(spectrum, "error")
        && get_str(spectrum, "separacion_stereo_estado") == Some("not_evaluable");
    if sep_inband_invalid {
        ledger.note(
            "Stereo separation verification abstained: invalid channel data in separation bands",
        );
    }
    let ratio_not_evaluable = !get_bool(spectrum, "error")
        && get_str(spectrum, "ratio_estado") == Some("not_evaluable");
    if ratio_not_evaluable {
        ledger.note(
            "High-to-mid ratio verification abstained: unrepresentable energy ratio",
        );
    }

    let mut eval = ledger.evaluate();
    let has_identifiable_adverse = !eval.finding_codes.is_empty() || !eval.problems.is_empty();
    if (hires_ultrasonic_unverified || sep_inband_invalid || ratio_not_evaluable)
        && !eval.corroborated
        && (matches!(
            eval.verdict,
            Verdict::GenuineLossless | Verdict::ProbablyLossless
        ) || (hires_ultrasonic_unverified && !has_identifiable_adverse))
    {
        eval.verdict = Verdict::Indeterminate;
        eval.score = 0.0;
    }
    if !get_bool(spectrum, "error") {
        spectrum.insert(
            "familias_evidencia_lossy".to_string(),
            json!(eval.families),
        );
        spectrum.insert(
            "corroboracion_multifamilia".to_string(),
            json!(eval.corroborated),
        );
        spectrum.insert("finding_codes".to_string(), json!(eval.finding_codes));
    }
    eval
}

/// Applies `calculate_score` plus the facade post-notes (`DoP 1.0`, `es_estacionario`),
/// rounds `score` to 4 decimals, and computes `evidencias_forenses` in place.
pub fn finalize_track_verdict(result: &mut Map<String, Value>) {
    let mut esp = match result.get_mut("esp") {
        Some(Value::Object(m)) => std::mem::take(m),
        _ => Map::new(),
    };

    let (eval, is_dop) = {
        let empty = Map::new();
        let meta = get_obj(result, "meta").unwrap_or(&empty);
        let bdi = get_obj(result, "bdi").unwrap_or(&empty);
        let eval = calculate_score(meta, &mut esp, bdi);
        let is_dop = get_obj(bdi, "forense_bits").is_some_and(|f| get_bool(f, "es_flujo_dop"));
        (eval, is_dop)
    };

    const DOP_NOTE: &str =
        "DSD over PCM (DoP 1.0) stream: 0x05/0xFA framing markers detected in top byte";
    const STATIONARY_NOTE: &str =
        "Stationary harmonic/tonal programme: sustained drone/synth guard active";

    let mut notes: Vec<String> = get_str_list(result, "notes")
        .into_iter()
        .filter(|n| n != DOP_NOTE && n != STATIONARY_NOTE)
        .collect();
    for note in eval.notes {
        if !notes.contains(&note) {
            notes.push(note);
        }
    }
    if is_dop && !notes.iter().any(|n| n == DOP_NOTE) {
        notes.push(DOP_NOTE.to_string());
    }
    if get_bool(&esp, "es_estacionario")
        && matches!(
            eval.verdict,
            Verdict::GenuineLossless | Verdict::ProbablyLossless
        )
        && !notes.iter().any(|n| n == STATIONARY_NOTE)
    {
        notes.push(STATIONARY_NOTE.to_string());
    }

    if let Some(Value::Object(slot)) = result.get_mut("esp") {
        *slot = esp;
    } else {
        result.insert("esp".to_string(), Value::Object(esp));
    }
    result.insert("score".to_string(), json!(round_half_even(eval.score, 4)));
    result.insert("veredicto".to_string(), json!(eval.verdict.as_str()));
    result.insert("problemas".to_string(), json!(eval.problems));
    result.insert("notes".to_string(), json!(notes));
    let evidence = forensic_evidence(result);
    result.insert("evidencias_forenses".to_string(), json!(evidence));
}

// ─── ALBUM COHERENCE & BATCH DISPOSITION ─────────────────────────────────────

const COHERENCE_FORBIDDEN_SPEC_KEYS: &[&str] = &[
    "muro_brickwall_nyquist",
    "espejo_aliasing_detectado",
    "sospecha_joint_stereo",
    "stereo_phase_coupling",
    "sospecha_corte_opus_20k",
    "clipping_reconstruccion_lossy",
    "islas_mdct_sfb21",
    "sospecha_excitador_armonico",
    "sbr_qmf_detectado",
    "modulacion_psicoacustica_20k",
    "mdct_lattice_detected",
    "neural_vocoder_detected",
    "noise_shaped_16_in_24",
];

pub fn deserves_album_coherence(result: &Map<String, Value>) -> bool {
    let empty = Map::new();
    let meta = get_obj(result, "meta").unwrap_or(&empty);
    let sr = get_i64_or(meta, "sample_rate", 0);
    let bits = get_i64_or(meta, "bits_per_sample", 0);
    let spectrum = get_obj(result, "esp").unwrap_or(&empty);
    let bdi = get_obj(result, "bdi").unwrap_or(&empty);

    if get_bool(spectrum, "error") {
        return false;
    }
    let md5_state = get_obj(result, "md5").and_then(|m| get_str(m, "estado"));
    if !matches!(md5_state, Some("match" | "absent" | "not_supported")) {
        return false;
    }
    if get_bool(spectrum, "corte_artificial")
        || get_str(spectrum, "clase_corte") == Some("far_cutoff")
    {
        return false;
    }
    let max_coh_rel = if bits > 16 && sr <= 48000 { 0.95 } else { 0.88 };
    let rel = get_f64_opt(spectrum, "techo_rel_nyquist")
        .filter(|&v| v != 0.0)
        .unwrap_or(1.0);
    if rel >= max_coh_rel {
        return false;
    }
    for &key in COHERENCE_FORBIDDEN_SPEC_KEYS {
        if get_bool(spectrum, key) {
            return false;
        }
    }
    if has_confirmed_spectral_folding(spectrum) {
        return false;
    }
    let dark_sparse_iqr_ok = allows_dark_sparse_iqr_rescue(sr, spectrum, md5_state);
    if get_f64_or(spectrum, "iqr_corte_hz", 0.0) > 550.0 && !dark_sparse_iqr_ok {
        return false;
    }
    if get_f64_or(spectrum, "ratio_huecos_mdct", 0.0) > 0.10 {
        return false;
    }
    let is_float_pcm = get_bool(meta, "is_float_pcm");
    if sr >= 88200
        && !is_float_pcm
        && (bits > 16 || get_bool(bdi, "aplica"))
        && get_str(bdi, "lsbs") != Some("active")
    {
        return false;
    }
    let forensic = get_obj(bdi, "forense_bits").unwrap_or(&empty);
    if get_bool(forensic, "es_padded_16_en_24")
        || get_bool(forensic, "es_24bit_escalado_en_peine")
        || get_bool(forensic, "es_16bit_dither_en_24")
        || get_str(bdi, "lsbs") == Some("empty")
    {
        return false;
    }

    let allow_24b_dark_vhs =
        allows_24b_dark_vhs_rescue(sr, bits, is_float_pcm, Some(bdi), spectrum);
    let problems_arr = result.get("problemas").and_then(|v| v.as_array());
    let problems_str_count = problems_arr
        .map(|arr| arr.iter().filter(|item| item.as_str().is_some()).count())
        .unwrap_or(0);

    if let Some(Value::Array(codes)) = spectrum.get("finding_codes") {
        if codes.len() == problems_str_count {
            let hires_clean_bits =
                !get_bool(bdi, "aplica") || get_str(bdi, "lsbs") == Some("active");
            for raw_code in codes {
                let code_val = raw_code.as_str().unwrap_or("");
                if code_val == FindingCode::LowSpectralCeiling.as_str() {
                    continue;
                }
                if code_val == FindingCode::HiresBelowCd.as_str()
                    && sr >= 88200
                    && hires_clean_bits
                {
                    continue;
                }
                if code_val == FindingCode::HiresNoUltrasonic.as_str()
                    && sr > 48000
                    && hires_clean_bits
                {
                    continue;
                }
                if code_val == FindingCode::ContainerNotBacked.as_str() && allow_24b_dark_vhs {
                    continue;
                }
                if code_val == FindingCode::CutoffJitter.as_str() && dark_sparse_iqr_ok {
                    continue;
                }
                return false;
            }
            return true;
        }
    }

    let mut allowed: Vec<&str> = vec![
        "spectral ceiling",
        "partial hi-res content",
        "partial high-res content",
        "reduced high band",
        "reduced high-frequency band",
        "high band is destroyed",
        "severely truncated high frequencies",
        "smooth analogue/archival roll-off",
        "smooth high-frequency roll-off",
        "dual-mono",
        "high/mid ratio",
        "mastering brickwall limiter",
        "studio anti-aliasing",
        "anti-alias filter of a legitimate master",
        "analogue/dsd master",
        "dsd/sacd noise-shaping",
        "dsd/sacd transfer",
    ];
    if sr >= 88200 && (!get_bool(bdi, "aplica") || get_str(bdi, "lsbs") == Some("active")) {
        allowed.push("below the cd band");
        allowed.push("not backed by content");
    }
    if let Some(arr) = problems_arr {
        for item in arr {
            let Some(problem) = item.as_str() else {
                continue;
            };
            let low = problem.to_lowercase();
            if allowed.iter().any(|t| low.contains(t)) {
                continue;
            }
            if allow_24b_dark_vhs
                && (low.contains("not backed by the content")
                    || low.contains("not backed by spectral bandwidth"))
            {
                continue;
            }
            if dark_sparse_iqr_ok
                && (low.contains("cut-off jitters") || low.contains("cut-off shifts"))
            {
                continue;
            }
            return false;
        }
    }
    true
}

pub fn deserves_album_lossy_coherence(result: &Map<String, Value>) -> bool {
    if get_bool(result, "error") {
        return false;
    }
    if !matches!(
        get_str(result, "veredicto"),
        Some("GENUINE LOSSLESS" | "PROBABLY LOSSLESS")
    ) {
        return false;
    }
    let empty = Map::new();
    let meta = get_obj(result, "meta").unwrap_or(&empty);
    let sr = get_i64_or(meta, "sample_rate", 0);
    if !(41000..=48000).contains(&sr) {
        return false;
    }
    let spectrum = get_obj(result, "esp").unwrap_or(&empty);
    if get_bool(spectrum, "error") || get_bool(spectrum, "mdct_lattice_detected") {
        return false;
    }
    if get_bool(spectrum, "sospecha_corte_opus_20k")
        && get_f64_or(spectrum, "brecha_modulacion_20k_db", 0.0) >= 25.0
    {
        return true;
    }
    let Some(rel) = get_f64_opt(spectrum, "techo_rel_nyquist") else {
        return false;
    };
    if rel >= 0.72 {
        return false;
    }
    get_f64_or(spectrum, "mdct_lattice_snr", 0.0) >= 3.5
}

fn is_lossy_codec_quorum_track(result: &Map<String, Value>) -> bool {
    let empty = Map::new();
    let spectrum = get_obj(result, "esp").unwrap_or(&empty);
    if get_bool(spectrum, "mdct_lattice_detected")
        || get_bool(spectrum, "neural_vocoder_detected")
        || has_confirmed_spectral_folding(spectrum)
    {
        return true;
    }
    if get_bool(spectrum, "sospecha_corte_opus_20k")
        && matches!(
            get_str(result, "veredicto"),
            Some("SUSPICIOUS" | "PROBABLE UPSCALE")
        )
    {
        return true;
    }
    if get_str(result, "veredicto") != Some("PROBABLE UPSCALE") {
        return false;
    }
    let sr = get_obj(result, "meta")
        .map(|m| get_i64_or(m, "sample_rate", 0))
        .unwrap_or(0);
    let rel = get_f64_or(spectrum, "techo_rel_nyquist", 0.0);
    sr == 48000 && get_bool(spectrum, "corte_artificial") && (0.78..=0.87).contains(&rel)
}

pub fn deserves_album_hires_upscale_coherence(result: &Map<String, Value>) -> bool {
    if get_bool(result, "error") {
        return false;
    }
    if !matches!(
        get_str(result, "veredicto"),
        Some("GENUINE LOSSLESS" | "PROBABLY LOSSLESS")
    ) {
        return false;
    }
    let empty = Map::new();
    let meta = get_obj(result, "meta").unwrap_or(&empty);
    let sr = get_i64_or(meta, "sample_rate", 0);
    if sr < 88200 {
        return false;
    }
    let spectrum = get_obj(result, "esp").unwrap_or(&empty);
    if get_bool(spectrum, "error")
        || get_bool(spectrum, "muro_brickwall_nyquist")
        || get_bool(spectrum, "rolloff_analogico_genuino")
        || get_bool(spectrum, "es_transferencia_dsd")
    {
        return false;
    }
    let ceiling = get_f64_or(spectrum, "techo_hz", 0.0);
    let jump_db = get_f64_or(spectrum, "salto_ultrasonico_db", 0.0);
    (LIMIT_CD_HZ..23500.0).contains(&ceiling) && jump_db >= 25.0
}

fn is_hires_brickwall_quorum_track(result: &Map<String, Value>) -> bool {
    let empty = Map::new();
    let meta = get_obj(result, "meta").unwrap_or(&empty);
    let sr = get_i64_or(meta, "sample_rate", 0);
    if sr < 88200 {
        return false;
    }
    let spectrum = get_obj(result, "esp").unwrap_or(&empty);
    get_bool(spectrum, "muro_brickwall_nyquist") && !get_bool(spectrum, "es_transferencia_dsd")
}

pub fn is_clean_quorum_track(result: &Map<String, Value>) -> bool {
    let verdict = get_str(result, "veredicto");
    if verdict == Some("GENUINE LOSSLESS") {
        return true;
    }
    if verdict != Some("PROBABLY LOSSLESS") {
        return false;
    }
    if deserves_album_coherence(result) {
        return false;
    }
    let empty = Map::new();
    let spectrum = get_obj(result, "esp").unwrap_or(&empty);
    let sr = get_obj(result, "meta")
        .map(|m| get_i64_or(m, "sample_rate", 0))
        .unwrap_or(0);
    let full_band = if sr <= 48000 {
        get_f64_or(spectrum, "techo_rel_nyquist", 0.0) >= 0.88
    } else {
        get_f64_or(spectrum, "techo_hz", 0.0) >= LIMIT_CD_HZ
            || get_bool(spectrum, "rolloff_analogico_genuino")
            || get_bool(spectrum, "es_transferencia_dsd")
            || get_f64_or(spectrum, "techo_rel_nyquist", 0.0) >= 0.88
    };
    let score = get_f64_or(result, "score", 0.0);
    full_band && score >= 0.60 && is_str_list_empty(spectrum, "familias_evidencia_lossy")
}

fn format_key(result: &Map<String, Value>) -> (Option<i64>, Option<i64>) {
    let Some(meta) = get_obj(result, "meta") else {
        return (None, None);
    };
    let sr = meta.get("sample_rate").and_then(|v| v.as_i64());
    let bits = meta.get("bits_per_sample").and_then(|v| v.as_i64());
    (sr, bits)
}

fn is_clean_album_support_track(
    result: &Map<String, Value>,
    reference: (Option<i64>, Option<i64>),
) -> bool {
    if format_key(result) != reference {
        return false;
    }
    if is_clean_quorum_track(result) {
        return true;
    }
    if get_str(result, "veredicto") != Some("PROBABLY LOSSLESS") {
        return false;
    }
    let md5_state = get_obj(result, "md5").and_then(|m| get_str(m, "estado"));
    if !matches!(md5_state, Some("match" | "absent" | "not_supported")) {
        return false;
    }
    let empty = Map::new();
    let spectrum = get_obj(result, "esp").unwrap_or(&empty);
    if !is_str_list_empty(spectrum, "familias_evidencia_lossy") {
        return false;
    }
    if get_f64_or(result, "score", 0.0) < 0.64 {
        return false;
    }
    let sr = reference.0.unwrap_or(0);
    let rel = get_f64_or(spectrum, "techo_rel_nyquist", 0.0);
    if sr <= 48000 {
        rel >= 0.80
            || (get_bool(spectrum, "decaimiento_acustico_suave")
                && (rel >= 0.25 || get_bool(spectrum, "native_24bit_hf_tail")))
    } else {
        get_f64_or(spectrum, "techo_hz", 0.0) >= LIMIT_CD_HZ
            || get_bool(spectrum, "rolloff_analogico_genuino")
            || get_bool(spectrum, "es_transferencia_dsd")
            || rel >= 0.80
    }
}

fn is_clean_batch_track(result: &Map<String, Value>) -> bool {
    let empty = Map::new();
    let spectrum = get_obj(result, "esp").unwrap_or(&empty);
    if get_bool(spectrum, "error") {
        return false;
    }
    if !is_str_list_empty(spectrum, "familias_evidencia_lossy") {
        return false;
    }
    if get_bool(spectrum, "corte_artificial")
        || get_str(spectrum, "clase_corte") == Some("far_cutoff")
    {
        return false;
    }
    for &key in COHERENCE_FORBIDDEN_SPEC_KEYS {
        if get_bool(spectrum, key) {
            return false;
        }
    }
    if has_confirmed_spectral_folding(spectrum) {
        return false;
    }
    let bdi = get_obj(result, "bdi").unwrap_or(&empty);
    let forensic = get_obj(bdi, "forense_bits").unwrap_or(&empty);
    !(get_bool(forensic, "es_padded_16_en_24")
        || get_bool(forensic, "es_24bit_escalado_en_peine")
        || get_bool(forensic, "es_16bit_dither_en_24")
        || get_str(bdi, "lsbs") == Some("empty"))
}

pub fn classify_batch_disposition(result: &Map<String, Value>) -> BatchDisposition {
    if matches!(
        get_str(result, "veredicto"),
        Some("SUSPICIOUS" | "PROBABLE UPSCALE" | "PROBABLY LOSSLESS")
    ) && deserves_album_coherence(result)
    {
        return BatchDisposition::Deferred;
    }
    if deserves_album_lossy_coherence(result) {
        return BatchDisposition::Deferred;
    }
    if deserves_album_hires_upscale_coherence(result) {
        return BatchDisposition::Deferred;
    }
    BatchDisposition::Immediate
}

struct QuorumDecision {
    kind: AlbumQuorumKind,
    candidate_indices: Vec<usize>,
    dominant_family: Option<String>,
}

impl QuorumDecision {
    fn none() -> Self {
        Self {
            kind: AlbumQuorumKind::None,
            candidate_indices: Vec::new(),
            dominant_family: None,
        }
    }
}

fn is_non_explicit_cutoff_quorum_track(result: &Map<String, Value>) -> bool {
    let empty = Map::new();
    let spectrum = get_obj(result, "esp").unwrap_or(&empty);
    let has_explicit_family =
        get_str(spectrum, "mdct_lattice_family").is_some_and(|s| !s.is_empty());
    if has_explicit_family
        || get_bool(spectrum, "mdct_lattice_detected")
        || get_bool(spectrum, "neural_vocoder_detected")
        || has_confirmed_spectral_folding(spectrum)
    {
        return false;
    }
    if get_bool(spectrum, "sospecha_corte_opus_20k")
        && matches!(
            get_str(result, "veredicto"),
            Some("SUSPICIOUS" | "PROBABLE UPSCALE")
        )
    {
        return true;
    }
    if get_str(result, "veredicto") != Some("PROBABLE UPSCALE") {
        return false;
    }
    let sr = get_obj(result, "meta")
        .map(|m| get_i64_or(m, "sample_rate", 0))
        .unwrap_or(0);
    let rel = get_f64_or(spectrum, "techo_rel_nyquist", 0.0);
    sr == 48000 && get_bool(spectrum, "corte_artificial") && (0.78..=0.87).contains(&rel)
}

fn select_lossy_dominant_family(ref_tracks: &[&Map<String, Value>]) -> Option<String> {
    let total = ref_tracks.len();
    if total == 0 {
        return None;
    }

    let mut family_counts: Vec<(&str, usize)> = Vec::new();
    for r in ref_tracks {
        if let Some(fam) = get_obj(r, "esp")
            .and_then(|e| get_str(e, "mdct_lattice_family"))
            .filter(|s| !s.is_empty())
        {
            if let Some(entry) = family_counts.iter_mut().find(|(k, _)| *k == fam) {
                entry.1 += 1;
            } else {
                family_counts.push((fam, 1));
            }
        }
    }
    if let Some(&(_, max_count)) = family_counts.iter().max_by_key(|(_, c)| *c) {
        let top_count = family_counts
            .iter()
            .filter(|(_, c)| *c == max_count)
            .count();
        if top_count == 1 && max_count * 2 > total {
            if let Some(&(best_fam, _)) = family_counts.iter().find(|(_, c)| *c == max_count) {
                return Some(best_fam.to_string());
            }
        }
    }

    let neural_count = ref_tracks
        .iter()
        .filter(|r| {
            get_obj(r, "esp").is_some_and(|e| {
                get_bool(e, "neural_vocoder_detected") || has_confirmed_spectral_folding(e)
            })
        })
        .count();
    if neural_count * 2 > total {
        return Some("neural vocoder/BWE".to_string());
    }

    let non_explicit_cutoff_count = ref_tracks
        .iter()
        .filter(|r| is_non_explicit_cutoff_quorum_track(r))
        .count();
    if non_explicit_cutoff_count * 2 > total {
        return Some("20 kHz lossy codec".to_string());
    }

    None
}

fn is_candidate_compatible_with_lossy_family(
    dominant_family: &str,
    result: &Map<String, Value>,
) -> bool {
    if dominant_family == "neural vocoder/BWE" {
        return false;
    }
    let empty = Map::new();
    let spectrum = get_obj(result, "esp").unwrap_or(&empty);
    let has_opus_20k_hint = get_bool(spectrum, "sospecha_corte_opus_20k")
        && get_f64_or(spectrum, "brecha_modulacion_20k_db", 0.0) >= 25.0;
    let lattice_snr = get_f64_or(spectrum, "mdct_lattice_snr", 0.0);
    let has_sub_lattice_hint =
        get_f64_opt(spectrum, "techo_rel_nyquist").is_some_and(|rel| rel < 0.72)
            && lattice_snr >= 3.5;

    if dominant_family == "20 kHz lossy codec" {
        return has_opus_20k_hint;
    }
    if dominant_family == "CELT-960 (Opus)" || dominant_family.contains("Opus") {
        return has_opus_20k_hint || has_sub_lattice_hint;
    }
    has_sub_lattice_hint || (has_opus_20k_hint && lattice_snr >= 3.5)
}

fn evaluate_album_quorum(valid_tracks: &[(usize, &Map<String, Value>)]) -> QuorumDecision {
    if valid_tracks.len() < 2 {
        return QuorumDecision::none();
    }

    let quorum_tracks: Vec<(usize, &Map<String, Value>)> = valid_tracks
        .iter()
        .copied()
        .filter(|(_, r)| is_clean_quorum_track(r))
        .collect();

    if !quorum_tracks.is_empty() {
        let reference = most_common_first(quorum_tracks.iter().map(|(_, r)| format_key(r)))
            .expect("quorum_tracks is non-empty");
        let quorum_ref: Vec<&Map<String, Value>> = quorum_tracks
            .iter()
            .filter(|(_, r)| format_key(r) == reference)
            .map(|(_, r)| *r)
            .collect();
        let support_ref_count = valid_tracks
            .iter()
            .filter(|(_, r)| is_clean_album_support_track(r, reference))
            .count();

        let has_strong_anchor = quorum_ref.iter().any(|r| {
            let empty = Map::new();
            let esp = get_obj(r, "esp").unwrap_or(&empty);
            let md5_state = get_obj(r, "md5").and_then(|m| get_str(m, "estado"));
            get_str(r, "veredicto") == Some("GENUINE LOSSLESS")
                || get_f64_or(r, "score", 0.0) >= 0.75
                || (matches!(md5_state, Some("absent" | "not_supported"))
                    && get_f64_or(r, "score", 0.0) >= 0.70
                    && get_f64_or(esp, "techo_rel_nyquist", 0.0) >= 0.90
                    && is_str_list_empty(esp, "familias_evidencia_lossy"))
        });

        let support_ratio = (support_ref_count as f64) / (valid_tracks.len() as f64);
        let standard_clean_ok = has_strong_anchor && support_ratio >= 0.75;
        let mut mixed_vhs_ok = false;

        if !standard_clean_ok {
            let non_green: Vec<&Map<String, Value>> = valid_tracks
                .iter()
                .filter(|(_, r)| {
                    !matches!(
                        get_str(r, "veredicto"),
                        Some("GENUINE LOSSLESS" | "PROBABLY LOSSLESS")
                    )
                })
                .map(|(_, r)| *r)
                .collect();
            let green: Vec<&Map<String, Value>> = valid_tracks
                .iter()
                .filter(|(_, r)| {
                    matches!(
                        get_str(r, "veredicto"),
                        Some("GENUINE LOSSLESS" | "PROBABLY LOSSLESS")
                    )
                })
                .map(|(_, r)| *r)
                .collect();

            mixed_vhs_ok = has_strong_anchor
                && valid_tracks.len() >= 6
                && support_ref_count >= 3
                && support_ratio >= 0.40
                && !non_green.is_empty()
                && green.iter().all(|r| is_clean_batch_track(r))
                && non_green
                    .iter()
                    .all(|r| format_key(r) == reference && deserves_album_coherence(r));
        }

        if standard_clean_ok || mixed_vhs_ok {
            let mut candidates: Vec<(usize, &Map<String, Value>)> = Vec::new();
            for &(idx, r) in valid_tracks {
                if r.get("coherencia_album") == Some(&Value::Bool(true))
                    && get_str(r, "veredicto") == Some("PROBABLY LOSSLESS")
                {
                    continue;
                }
                if !matches!(
                    get_str(r, "veredicto"),
                    Some("SUSPICIOUS" | "PROBABLE UPSCALE" | "PROBABLY LOSSLESS")
                ) {
                    continue;
                }
                if format_key(r) != reference {
                    continue;
                }
                if deserves_album_coherence(r) {
                    candidates.push((idx, r));
                }
            }
            let rescue_count = candidates
                .iter()
                .filter(|(_, r)| {
                    matches!(
                        get_str(r, "veredicto"),
                        Some("SUSPICIOUS" | "PROBABLE UPSCALE")
                    )
                })
                .count();
            let max_candidates = 2usize.max(valid_tracks.len() / 4);
            let within_cap = if mixed_vhs_ok {
                true
            } else {
                rescue_count <= max_candidates
            };
            if !candidates.is_empty() && within_cap {
                return QuorumDecision {
                    kind: if standard_clean_ok {
                        AlbumQuorumKind::CleanStandard
                    } else {
                        AlbumQuorumKind::CleanMixedVhs
                    },
                    candidate_indices: candidates.into_iter().map(|(i, _)| i).collect(),
                    dominant_family: None,
                };
            }
        }
    }

    // Pure-acoustic / vintage album clean quorum.
    if quorum_tracks.is_empty() && valid_tracks.len() >= 4 {
        let acoustic_ref = most_common_first(valid_tracks.iter().map(|(_, r)| format_key(r)))
            .expect("valid_tracks >= 4");
        if acoustic_ref.0.unwrap_or(0) <= 48000 {
            let acoustic_support = valid_tracks
                .iter()
                .filter(|(_, r)| {
                    let empty = Map::new();
                    let esp = get_obj(r, "esp").unwrap_or(&empty);
                    let md5_state = get_obj(r, "md5").and_then(|m| get_str(m, "estado"));
                    format_key(r) == acoustic_ref
                        && get_str(r, "veredicto") == Some("PROBABLY LOSSLESS")
                        && get_f64_or(r, "score", 0.0) >= 0.70
                        && md5_state == Some("match")
                        && get_bool(esp, "decaimiento_acustico_suave")
                        && get_str(esp, "clase_corte") == Some("no_cutoff")
                        && is_clean_batch_track(r)
                })
                .count();
            if acoustic_support >= 4
                && (acoustic_support as f64) / (valid_tracks.len() as f64) >= 0.75
            {
                let mut ac_candidates = Vec::new();
                for &(idx, r) in valid_tracks {
                    if get_str(r, "veredicto") != Some("SUSPICIOUS") {
                        continue;
                    }
                    if format_key(r) != acoustic_ref {
                        continue;
                    }
                    let empty = Map::new();
                    let esp = get_obj(r, "esp").unwrap_or(&empty);
                    let has_other_code = esp
                        .get("finding_codes")
                        .and_then(|v| v.as_array())
                        .is_some_and(|arr| {
                            arr.iter().filter_map(|item| item.as_str()).any(|c| {
                                c != FindingCode::LowSpectralCeiling.as_str()
                            })
                        });
                    if has_other_code {
                        continue;
                    }
                    if deserves_album_coherence(r) {
                        ac_candidates.push(idx);
                    }
                }
                let max_ac = 2usize.max(valid_tracks.len() / 4);
                if (1..=max_ac).contains(&ac_candidates.len()) {
                    return QuorumDecision {
                        kind: AlbumQuorumKind::CleanStandard,
                        candidate_indices: ac_candidates,
                        dominant_family: None,
                    };
                }
            }
        }
    }

    if valid_tracks.len() < 3 {
        return QuorumDecision::none();
    }

    // Hi-Res brickwall upscale quorum.
    let hires_bw_tracks: Vec<(usize, &Map<String, Value>)> = valid_tracks
        .iter()
        .copied()
        .filter(|(_, r)| is_hires_brickwall_quorum_track(r))
        .collect();
    if !hires_bw_tracks.is_empty() {
        let hr_ref_key = most_common_first(hires_bw_tracks.iter().map(|(_, r)| format_key(r)))
            .expect("hires_bw_tracks is non-empty");
        let hr_ref_count = hires_bw_tracks
            .iter()
            .filter(|(_, r)| format_key(r) == hr_ref_key)
            .count();
        if (hr_ref_count as f64) / (valid_tracks.len() as f64) >= 0.75 {
            let hr_candidates: Vec<usize> = valid_tracks
                .iter()
                .filter(|(_, r)| {
                    format_key(r) == hr_ref_key
                        && !(r.get("coherencia_album") == Some(&Value::Bool(true))
                            && get_str(r, "veredicto") == Some("PROBABLE UPSCALE"))
                        && deserves_album_hires_upscale_coherence(r)
                })
                .map(|(idx, _)| *idx)
                .collect();
            let max_hr = 2usize.max(valid_tracks.len() / 4);
            if (1..=max_hr).contains(&hr_candidates.len()) {
                return QuorumDecision {
                    kind: AlbumQuorumKind::HiresUpscaled,
                    candidate_indices: hr_candidates,
                    dominant_family: None,
                };
            }
        }
    }

    // Lossy codec quorum.
    let lattice_tracks: Vec<(usize, &Map<String, Value>)> = valid_tracks
        .iter()
        .copied()
        .filter(|(_, r)| is_lossy_codec_quorum_track(r))
        .collect();
    if lattice_tracks.is_empty() {
        return QuorumDecision::none();
    }
    let lossy_ref_key = most_common_first(lattice_tracks.iter().map(|(_, r)| format_key(r)))
        .expect("lattice_tracks is non-empty");
    let lattice_ref_tracks: Vec<(usize, &Map<String, Value>)> = lattice_tracks
        .iter()
        .copied()
        .filter(|(_, r)| format_key(r) == lossy_ref_key)
        .collect();
    let lattice_ref: Vec<&Map<String, Value>> =
        lattice_ref_tracks.iter().map(|(_, r)| *r).collect();
    if lattice_ref.len() < 3 || (lattice_ref.len() as f64) / (valid_tracks.len() as f64) < 0.75 {
        return QuorumDecision::none();
    }
    let Some(dominant_family) = select_lossy_dominant_family(&lattice_ref) else {
        return QuorumDecision::none();
    };

    let mut lossy_candidates = Vec::new();
    for &(idx, r) in valid_tracks {
        if r.get("coherencia_album") == Some(&Value::Bool(true))
            && get_str(r, "veredicto") == Some("PROBABLE UPSCALE")
        {
            continue;
        }
        if format_key(r) != lossy_ref_key {
            continue;
        }
        if !deserves_album_lossy_coherence(r) {
            continue;
        }
        let other_valid_count = valid_tracks.len() - 1;
        let other_lattice_ref: Vec<&Map<String, Value>> = lattice_ref_tracks
            .iter()
            .filter(|(q_idx, _)| *q_idx != idx)
            .map(|(_, q)| *q)
            .collect();
        if other_valid_count < 3
            || other_lattice_ref.len() < 3
            || (other_lattice_ref.len() as f64) / (other_valid_count as f64) < 0.75
        {
            continue;
        }
        let Some(other_family) = select_lossy_dominant_family(&other_lattice_ref) else {
            continue;
        };
        if other_family != dominant_family {
            continue;
        }
        if is_candidate_compatible_with_lossy_family(&other_family, r) {
            lossy_candidates.push(idx);
        }
    }
    let max_lossy = 2usize.max(valid_tracks.len() / 4);
    if !(1..=max_lossy).contains(&lossy_candidates.len()) {
        return QuorumDecision::none();
    }
    QuorumDecision {
        kind: AlbumQuorumKind::LossyCodec,
        candidate_indices: lossy_candidates,
        dominant_family: Some(dominant_family),
    }
}

/// Normalizes a parent directory path to mirror Python's
/// `os.path.normcase(os.path.normpath(os.path.abspath(os.path.dirname(os.path.abspath(path)))))`.
fn normalized_folder_key(raw_path: &str) -> String {
    let p = Path::new(raw_path);
    let abs = if p.is_absolute() {
        p.to_path_buf()
    } else if let Ok(cwd) = std::env::current_dir() {
        cwd.join(p)
    } else {
        p.to_path_buf()
    };
    let parent = abs.parent().unwrap_or(&abs);
    // Clean lexical `.` / `..` components without touching the filesystem.
    let mut normalized = std::path::PathBuf::new();
    for comp in parent.components() {
        match comp {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                normalized.pop();
            }
            other => normalized.push(other.as_os_str()),
        }
    }
    let s = normalized.to_string_lossy();
    if cfg!(windows) {
        s.replace('/', "\\").to_lowercase()
    } else {
        s.into_owned()
    }
}

/// Extracts a normalized Vorbis `ALBUM` tag from a track result, if present.
fn track_album_coherence_tag(obj: &Map<String, Value>) -> String {
    let raw = get_obj(obj, "meta")
        .and_then(|m| get_str(m, "album_tag"))
        .or_else(|| get_str(obj, "album_tag"))
        .unwrap_or("");
    normalize_album_tag(raw)
}

/// Applies Vector 6 album-level coherence across a batch of track results in place.
/// Returns the count of tracks updated.
///
/// Tracks are grouped by `(normalized_folder_key, normalized_album_tag)` when
/// Vorbis `ALBUM` tags are present so flat folders containing multiple unrelated
/// albums never cross-contaminate coherence quorums. Tracks lacking an `ALBUM`
/// tag are grouped together only with other untagged tracks in the same folder.
pub fn apply_album_coherence(results: &mut [Value]) -> usize {
    // Preserve album group insertion order deterministically using O(1) HashMap indexing.
    let mut group_map: HashMap<String, usize> = HashMap::new();
    let mut groups: Vec<Vec<usize>> = Vec::new();

    for (idx, val) in results.iter().enumerate() {
        let Some(obj) = val.as_object() else {
            continue;
        };
        if get_bool(obj, "error") {
            continue;
        }
        let Some(path) = get_str(obj, "ruta").filter(|s| !s.is_empty()) else {
            continue;
        };
        let folder_key = normalized_folder_key(path);
        let album_tag = track_album_coherence_tag(obj);
        let key = if album_tag.is_empty() {
            format!("{folder_key}\0untagged")
        } else {
            format!("{folder_key}\0album:{album_tag}")
        };
        if let Some(&pos) = group_map.get(&key) {
            groups[pos].push(idx);
        } else {
            let pos = groups.len();
            group_map.insert(key, pos);
            groups.push(vec![idx]);
        }
    }

    let mut updated = 0usize;
    for member_indices in groups {
        let decision = {
            let valid_tracks: Vec<(usize, &Map<String, Value>)> = member_indices
                .iter()
                .filter_map(|&idx| {
                    let obj = results[idx].as_object()?;
                    let sr = get_obj(obj, "meta")
                        .map(|m| get_i64_or(m, "sample_rate", 0))
                        .unwrap_or(0);
                    let has_verdict = get_str(obj, "veredicto").is_some_and(|s| !s.is_empty());
                    if sr != 0 && has_verdict {
                        Some((idx, obj))
                    } else {
                        None
                    }
                })
                .collect();
            evaluate_album_quorum(&valid_tracks)
        };

        match decision.kind {
            AlbumQuorumKind::CleanStandard | AlbumQuorumKind::CleanMixedVhs => {
                for idx in decision.candidate_indices {
                    let Some(r) = results[idx].as_object_mut() else {
                        continue;
                    };
                    let old_score = get_f64_or(r, "score", 0.0);
                    let had_old_problems = !is_str_list_empty(r, "problemas");
                    let mut notes = get_str_list(r, "notes");
                    if had_old_problems {
                        let pre_note = {
                            let empty = Map::new();
                            let spec = get_obj(r, "esp").unwrap_or(&empty);
                            let ceiling = get_f64_or(spec, "techo_hz", 0.0);
                            if ceiling > 0.0 {
                                let rel = get_f64_opt(spec, "techo_rel_nyquist")
                                    .map(|v| format!(" ({:.0}% of Nyquist)", clean_zero(v * 100.0)))
                                    .unwrap_or_default();
                                format!(
                                    "Pre-coherence observation: low spectral ceiling at {:.1} kHz{rel} \
                                     — cleared by lossless album quorum",
                                    ceiling / 1000.0
                                )
                            } else {
                                "Pre-coherence spectral/container observation cleared by lossless album quorum"
                                    .to_string()
                            }
                        };
                        if !notes.contains(&pre_note) {
                            notes.push(pre_note);
                        }
                    }
                    if !notes.iter().any(|n| n == ALBUM_COHERENCE_NOTE) {
                        notes.push(ALBUM_COHERENCE_NOTE.to_string());
                    }
                    r.insert(
                        "veredicto".to_string(),
                        json!(Verdict::ProbablyLossless.as_str()),
                    );
                    r.insert("score".to_string(), json!(old_score.max(0.60)));
                    r.insert("problemas".to_string(), json!([]));
                    if let Some(Value::Object(esp)) = r.get_mut("esp") {
                        if esp.contains_key("finding_codes") {
                            esp.insert("finding_codes".to_string(), json!([]));
                        }
                    }
                    r.insert("notes".to_string(), json!(notes));
                    r.insert("coherencia_album".to_string(), json!(true));
                    r.insert(
                        "album_coherence_note".to_string(),
                        json!(ALBUM_COHERENCE_NOTE),
                    );
                    r.insert(
                        "album_coherence_action".to_string(),
                        json!(AlbumCoherenceAction::RescuedLossless.as_str()),
                    );
                    let evid = forensic_evidence(r);
                    r.insert("evidencias_forenses".to_string(), json!(evid));
                    updated += 1;
                }
            }
            AlbumQuorumKind::HiresUpscaled => {
                for idx in decision.candidate_indices {
                    let Some(r) = results[idx].as_object_mut() else {
                        continue;
                    };
                    if r.get("coherencia_album") == Some(&Value::Bool(true))
                        && get_str(r, "veredicto") == Some("PROBABLE UPSCALE")
                    {
                        continue;
                    }
                    let (ceil_khz, jump_db) = {
                        let empty = Map::new();
                        let spec = get_obj(r, "esp").unwrap_or(&empty);
                        (
                            get_f64_or(spec, "techo_hz", 0.0) / 1000.0,
                            get_f64_or(spec, "salto_ultrasonico_db", 0.0),
                        )
                    };
                    let note = format!(
                        "Likely 44.1/48 kHz master upscaled into high-res by album \
                         consistency: borderline {:.1} kHz ceiling \
                         ({:.1} dB ultrasonic drop) in a brickwall-upscaled \
                         album (no lossy codec signature detected)",
                        clean_zero(ceil_khz),
                        clean_zero(jump_db)
                    );
                    let old_score = get_f64_or(r, "score", 0.0);
                    let mut problems = get_str_list(r, "problemas");
                    problems.push(note.clone());
                    let notes: Vec<String> = get_str_list(r, "notes")
                        .into_iter()
                        .filter(|n| !is_contradictory_clean_note(n))
                        .collect();

                    r.insert(
                        "veredicto".to_string(),
                        json!(Verdict::ProbableUpscale.as_str()),
                    );
                    r.insert("score".to_string(), json!(old_score.min(0.35)));
                    r.insert("problemas".to_string(), json!(problems));
                    r.insert("notes".to_string(), json!(notes));
                    if let Some(Value::Object(esp)) = r.get_mut("esp") {
                        let mut codes = get_str_list(esp, "finding_codes");
                        codes.push(FindingCode::HiresNoUltrasonic.as_str().to_string());
                        esp.insert("finding_codes".to_string(), json!(codes));
                    }
                    r.insert("coherencia_album".to_string(), json!(true));
                    r.insert("album_coherence_note".to_string(), json!(note));
                    r.insert(
                        "album_coherence_action".to_string(),
                        json!(AlbumCoherenceAction::ConvictedHiresUpscale.as_str()),
                    );
                    let evid = forensic_evidence(r);
                    r.insert("evidencias_forenses".to_string(), json!(evid));
                    updated += 1;
                }
            }
            AlbumQuorumKind::LossyCodec => {
                let dominant_family = decision
                    .dominant_family
                    .unwrap_or_else(|| "20 kHz lossy codec".to_string());
                for idx in decision.candidate_indices {
                    let Some(r) = results[idx].as_object_mut() else {
                        continue;
                    };
                    if r.get("coherencia_album") == Some(&Value::Bool(true))
                        && get_str(r, "veredicto") == Some("PROBABLE UPSCALE")
                    {
                        continue;
                    }
                    let note = {
                        let empty = Map::new();
                        let spec = get_obj(r, "esp").unwrap_or(&empty);
                        if get_bool(spec, "sospecha_corte_opus_20k") {
                            let spread_db = get_f64_or(spec, "brecha_modulacion_20k_db", 0.0);
                            format!(
                                "Likely {dominant_family} transcode by album consistency: \
                                 20.00 kHz shelf track in a confirmed lossy batch \
                                 (upper-band spread {:.1} dB)",
                                clean_zero(spread_db)
                            )
                        } else {
                            let snr_val = get_f64_or(spec, "mdct_lattice_snr", 0.0);
                            format!(
                                "Likely {dominant_family} transcode by album consistency: \
                                 low-ceiling track in a confirmed lossy batch \
                                 (sub-threshold lattice Z = {:.1} sigma)",
                                clean_zero(snr_val)
                            )
                        }
                    };
                    let old_score = get_f64_or(r, "score", 0.0);
                    let mut problems = get_str_list(r, "problemas");
                    problems.push(note.clone());
                    let notes: Vec<String> = get_str_list(r, "notes")
                        .into_iter()
                        .filter(|n| !is_contradictory_clean_note(n))
                        .collect();

                    r.insert(
                        "veredicto".to_string(),
                        json!(Verdict::ProbableUpscale.as_str()),
                    );
                    r.insert("score".to_string(), json!(old_score.min(0.35)));
                    r.insert("problemas".to_string(), json!(problems));
                    r.insert("notes".to_string(), json!(notes));
                    if let Some(Value::Object(esp)) = r.get_mut("esp") {
                        let mut codes = get_str_list(esp, "finding_codes");
                        codes.push(FindingCode::AlbumLossyConsistency.as_str().to_string());
                        esp.insert("finding_codes".to_string(), json!(codes));
                    }
                    r.insert("coherencia_album".to_string(), json!(true));
                    r.insert("album_coherence_note".to_string(), json!(note));
                    r.insert(
                        "album_coherence_action".to_string(),
                        json!(AlbumCoherenceAction::ConvictedLossy.as_str()),
                    );
                    let evid = forensic_evidence(r);
                    r.insert("evidencias_forenses".to_string(), json!(evid));
                    updated += 1;
                }
            }
            AlbumQuorumKind::None => {}
        }
    }

    updated
}

// ─── FORENSIC EVIDENCE LINES (`forensic_evidence`) ───────────────────────────

pub fn forensic_evidence(result: &Map<String, Value>) -> Vec<String> {
    let empty = Map::new();
    let spectrum = get_obj(result, "esp").unwrap_or(&empty);
    let bdi = get_obj(result, "bdi").unwrap_or(&empty);
    let mut evidence = Vec::new();
    if get_bool(spectrum, "error") {
        if let Some(err) = get_str(spectrum, "error").filter(|s| !s.trim().is_empty()) {
            evidence.push(format!(
                "Spectral analysis skipped: {err} (no authenticity verdict can be issued)"
            ));
        }
        if get_obj(result, "md5").and_then(|m| get_str(m, "estado")) == Some("match") {
            let is_wv =
                get_obj(result, "meta").and_then(|m| get_str(m, "format")) == Some("WavPack");
            evidence.push(if is_wv {
                "WavPack MD5 verified (match)".to_string()
            } else {
                "STREAMINFO MD5 verified (match)".to_string()
            });
        }
        return evidence;
    }

    let verdict_str = get_str(result, "veredicto").unwrap_or("");
    let coherence_action = get_str(result, "album_coherence_action").unwrap_or("");
    let rescued_by_album = coherence_action == AlbumCoherenceAction::RescuedLossless.as_str();
    let convicted_lossy_by_album =
        coherence_action == AlbumCoherenceAction::ConvictedLossy.as_str();
    let is_good_verdict = matches!(verdict_str, "GENUINE LOSSLESS" | "PROBABLY LOSSLESS");

    if let Some(ceiling) = get_f64_opt(spectrum, "techo_hz") {
        if ceiling > 0.0 {
            let suffix = match get_f64_opt(spectrum, "techo_rel_nyquist") {
                Some(rel) => format!(" ({:.0}% of Nyquist)", clean_zero(rel * 100.0)),
                None => String::new(),
            };
            evidence.push(format!("Spectral ceiling {:.1} kHz{suffix}", ceiling / 1000.0));
        }
    }
    if get_bool(spectrum, "muro_brickwall_nyquist") {
        evidence.push(format!(
            "Hi-Res brickwall at the 44.1/48 kHz source Nyquist ({:.1} dB/kHz)",
            clean_zero(get_f64_or(spectrum, "gradiente_nyquist_db_khz", 0.0))
        ));
    }
    if get_bool(spectrum, "espejo_aliasing_detectado") {
        evidence.push(format!(
            "Spectral mirror around 22.05 kHz (r = {:.2})",
            clean_zero(get_f64_or(spectrum, "correlacion_espejo_22k", 0.0))
        ));
    }
    if get_bool(spectrum, "es_transferencia_dsd") {
        let dsd_band = dsd_band_label(spectrum);
        evidence.push(format!("DSD/SACD noise-shaping profile in {dsd_band}"));
    } else if get_bool(spectrum, "rolloff_analogico_genuino") {
        evidence.push("Analogue high-res roll-off with a continuous ultrasonic floor".to_string());
    } else if get_bool(spectrum, "rolloff_banda_limitada_genuina") {
        evidence.push("Genuine analogue/archival high-frequency roll-off".to_string());
    }
    if get_bool(spectrum, "es_estacionario") && is_good_verdict {
        evidence.push("Stationary harmonic/tonal programme (sustained drone/synth guard)".to_string());
    }
    if get_bool(spectrum, "sospecha_joint_stereo") {
        let delta_ms = get_f64_or(spectrum, "delta_corte_ms_hz", 0.0);
        let delta_ev = if delta_ms >= 100.0 {
            format!(", cut-off delta {:.0} Hz", delta_ms)
        } else {
            String::new()
        };
        evidence.push(format!(
            "Side channel (L-R) collapse: {:.1} dB{delta_ev}",
            clean_zero(get_f64_or(spectrum, "caida_side_agudos_db", 0.0))
        ));
    } else if get_bool(spectrum, "stereo_phase_coupling") {
        evidence.push(format!(
            "Inter-channel stereo coupling (MSC {:.2} -> {:.2}, IPD lock {:.0}%)",
            clean_zero(get_f64_or(spectrum, "msc_lo", 0.0)),
            clean_zero(get_f64_or(spectrum, "msc_hi", 0.0)),
            clean_zero(get_f64_or(spectrum, "ipd_phase_lock_hf", 0.0) * 100.0)
        ));
    }
    if get_bool(spectrum, "es_dual_mono") {
        evidence.push("Dual-mono: left and right carry the same programme".to_string());
    }
    let iqr = get_f64_or(spectrum, "iqr_corte_hz", 0.0);
    let (iqr_suppressed_by_opus, opus_other_corroboration, opus_sub_lattice) =
        opus_corroboration_flags(spectrum);
    if iqr > 550.0 && !iqr_suppressed_by_opus && !rescued_by_album {
        evidence.push(format!("Instantaneous cut-off jitter: IQR {:.0} Hz", iqr));
    }
    let holes_ratio = get_f64_or(spectrum, "ratio_huecos_mdct", 0.0);
    if holes_ratio > 0.10 {
        evidence.push(format!(
            "MDCT spectral holes in {:.0}% of the frames",
            holes_ratio * 100.0
        ));
    }
    if get_bool(spectrum, "sospecha_corte_opus_20k")
        && !(get_bool(spectrum, "es_transferencia_dsd")
            || get_bool(spectrum, "rolloff_analogico_genuino"))
    {
        let drop_20k = clean_zero(get_f64_or(spectrum, "caida_opus_20k_db", 0.0));
        let corroborated_20k =
            opus_other_corroboration || opus_sub_lattice || convicted_lossy_by_album;
        if !corroborated_20k {
            evidence.push(format!(
                "20.00 kHz shelf ({drop_20k:.0} dB): inconclusive (consistent with libopus or mastering low-pass)"
            ));
        } else if has_non_opus_codec_signature(spectrum) {
            evidence.push(format!(
                "20.00 kHz cliff ({drop_20k:.0} dB): steep codec low-pass shelf"
            ));
        } else if has_celt_opus_signature(spectrum) {
            evidence.push(format!(
                "20.00 kHz cliff ({drop_20k:.0} dB): libopus fullband signature"
            ));
        } else {
            evidence.push(format!(
                "20.00 kHz cliff ({drop_20k:.0} dB): steep codec low-pass shelf (consistent with fullband Opus/high-rate codec)"
            ));
        }
    }
    if get_bool(spectrum, "clipping_reconstruccion_lossy") {
        evidence.push("Clipping: isolated 1-2 sample Gibbs overshoot".to_string());
    }
    if get_bool(spectrum, "clipping_mastering_limitador") {
        evidence.push("Clipping: 4+ sample mastering limiter plateaus".to_string());
    }
    if get_bool(spectrum, "islas_mdct_sfb21") {
        evidence.push(format!(
            "Intermittent sfb21 MDCT islands: {:.1} dB P90-P10 gap",
            clean_zero(get_f64_or(spectrum, "brecha_p90_p10_agudos_db", 0.0))
        ));
    }
    let has_exciter = get_bool(spectrum, "sospecha_excitador_armonico");
    let has_sbr = get_bool(spectrum, "sbr_qmf_detectado");
    if has_exciter {
        evidence.push(format!(
            "Harmonic exciter / SBR signature: r = {:.2}, {:.1} dB notch",
            clean_zero(get_f64_or(spectrum, "corr_env_excitador", 0.0)),
            clean_zero(get_f64_or(spectrum, "muesca_excitador_db", 0.0))
        ));
    } else if has_sbr {
        evidence.push(format!(
            "Seamless QMF subband replication (HE-AAC SBR): r = {:.2}, Z = {:.1} sigma",
            clean_zero(get_f64_or(spectrum, "sbr_qmf_correlacion", 0.0)),
            clean_zero(get_f64_or(spectrum, "sbr_qmf_z", 0.0))
        ));
    }
    if get_bool(spectrum, "modulacion_psicoacustica_20k")
        && !(get_bool(spectrum, "sospecha_corte_opus_20k") && iqr > 550.0)
    {
        evidence.push(format!(
            "Upper-band psychoacoustic modulation (>20 kHz): {:.1} dB median drop, {:.1} dB P95-P05 spread",
            clean_zero(get_f64_or(spectrum, "caida_modulacion_20k_db", 0.0)),
            clean_zero(get_f64_or(spectrum, "brecha_modulacion_20k_db", 0.0))
        ));
    }
    if get_bool(spectrum, "mdct_lattice_detected") {
        let family = get_str(spectrum, "mdct_lattice_family")
            .filter(|s| !s.is_empty())
            .unwrap_or("MDCT");
        evidence.push(format!(
            "Lapped transform quantization lattice ({family}): Z = {:.1} sigma",
            clean_zero(get_f64_or(spectrum, "mdct_lattice_snr", 0.0))
        ));
    }
    if get_bool(spectrum, "neural_vocoder_detected") {
        let spacing = clean_zero(get_f64_or(spectrum, "vocoder_comb_spacing_hz", 0.0));
        let comb_z = clean_zero(get_f64_or(spectrum, "vocoder_hf_comb_z", 0.0));
        let ph_diff = clean_zero(get_f64_or(spectrum, "vocoder_phase_coh_diff", 0.0));
        if ph_diff >= 0.12 {
            evidence.push(format!(
                "Neural vocoder synthesis comb ({spacing:.1} Hz, Z = {comb_z:.1} sigma, phase coherence +{ph_diff:.2})"
            ));
        } else {
            evidence.push(format!(
                "Neural audio codec harmonic comb ({spacing:.1} Hz, Z = {comb_z:.1} sigma)"
            ));
        }
    }
    if has_confirmed_spectral_folding(spectrum) && !has_sbr && !has_exciter {
        evidence.push(format!(
            "Time-domain spectral folding BWE around {:.2} kHz (r = {:.2}, Z = {:.1} sigma)",
            clean_zero(get_f64_or(spectrum, "spectral_folding_pivot_hz", 0.0) / 1000.0),
            clean_zero(get_f64_or(spectrum, "spectral_folding_corr", 0.0)),
            clean_zero(get_f64_or(spectrum, "spectral_folding_z", 0.0))
        ));
    } else if is_sub_ceiling_acoustic_folding(spectrum) && !has_sbr && !has_exciter {
        evidence.push(format!(
            "Sub-ceiling spectral mirroring around {:.2} kHz (r = {:.2}, Z = {:.1} sigma; studio effect on acoustic roll-off)",
            clean_zero(get_f64_or(spectrum, "spectral_folding_pivot_hz", 0.0) / 1000.0),
            clean_zero(get_f64_or(spectrum, "spectral_folding_corr", 0.0)),
            clean_zero(get_f64_or(spectrum, "spectral_folding_z", 0.0))
        ));
    }

    let forensic = get_obj(bdi, "forense_bits").unwrap_or(&empty);
    let bits_container = get_obj(result, "meta")
        .map(|m| get_i64_or(m, "bits_per_sample", 24))
        .filter(|&b| b != 0)
        .unwrap_or(24);
    let lsbs_state = get_str(bdi, "lsbs");
    let padded_flag = get_bool(forensic, "es_padded_16_en_24");
    let comb_flag = get_bool(forensic, "es_24bit_escalado_en_peine");
    let dither_flag = get_bool(forensic, "es_16bit_dither_en_24");
    if padded_flag {
        let eff_lt_16 = bdi
            .get("resolucion_efectiva_bits")
            .and_then(|v| v.as_f64())
            .is_some_and(|e| e < 16.0);
        let src_lbl = if eff_lt_16 {
            "Lower-bit-depth content"
        } else {
            "16-bit content"
        };
        evidence.push(format!(
            "{src_lbl} zero-padded into a {bits_container}-bit container"
        ));
    }
    if comb_flag {
        let comb_detail = format_comb_detail(forensic);
        evidence.push(format!(
            "{bits_container}-bit quantisation comb: {comb_detail}"
        ));
    }
    if dither_flag {
        let occ = clean_zero(get_f64_or(forensic, "lsb8_ocupacion_interior", 0.0) * 100.0);
        evidence.push(format!(
            "16-bit grid with boundary micro-dither in {bits_container}-bit \
             (interior LSB8 occupancy {occ:.2}%)"
        ));
    }
    if get_bool(spectrum, "noise_shaped_16_in_24")
        && get_bool(bdi, "aplica")
        && lsbs_state != Some("empty")
        && !padded_flag
        && !comb_flag
        && !dither_flag
    {
        let floor_txt = match get_f64_opt(spectrum, "quiet_hf_floor_dbfs") {
            Some(fq) => format!("{:.1} dBFS", clean_zero(fq)),
            None => "elevated".to_string(),
        };
        evidence.push(format!(
            "Noise-shaped 16-bit dither floor in {bits_container}-bit \
             ({floor_txt}, +{:.1} dB rise)",
            clean_zero(get_f64_or(spectrum, "quiet_hf_slope_db", 0.0))
        ));
    }
    if get_bool(forensic, "es_flujo_dop") {
        evidence.push("DoP 1.0 framing markers (0x05/0xFA) detected in top byte".to_string());
    }
    let fams = get_str_list(spectrum, "familias_evidencia_lossy");
    if fams.len() >= 2 {
        evidence.push(format!(
            "Multi-family corroboration ({} families: {})",
            fams.len(),
            fams.join(", ")
        ));
    }
    match get_obj(result, "md5").and_then(|m| get_str(m, "estado")) {
        Some("match") => {
            let is_wv =
                get_obj(result, "meta").and_then(|m| get_str(m, "format")) == Some("WavPack");
            evidence.push(if is_wv {
                "WavPack MD5 verified (match)".to_string()
            } else {
                "STREAMINFO MD5 verified (match)".to_string()
            });
        }
        Some("not_supported") => {
            let fmt = get_obj(result, "meta")
                .and_then(|m| get_str(m, "format"))
                .unwrap_or("PCM");
            evidence.push(format!("Not supported by container ({fmt})"));
        }
        _ => {}
    }
    if get_bool(result, "coherencia_album") {
        let note = get_str(result, "album_coherence_note")
            .filter(|s| !s.is_empty())
            .unwrap_or(ALBUM_COHERENCE_NOTE);
        evidence.push(note.to_string());
    }
    evidence
}

#[cfg(test)]
mod tests {
    use super::*;

    fn perfect_cd_meta() -> Map<String, Value> {
        serde_json::from_value(json!({
            "sample_rate": 44100,
            "bits_per_sample": 16,
            "canales": 2,
            "duracion": 100.0
        }))
        .unwrap()
    }

    fn perfect_spectrum() -> Map<String, Value> {
        serde_json::from_value(json!({
            "error": null,
            "techo_hz": 22050,
            "techo_rel_nyquist": 1.0,
            "clase_corte": "no_cutoff",
            "corte_detectado": false,
            "frecuencia_corte": null,
            "distancia_nyquist": null,
            "corte_artificial": false,
            "ratio": 1.0,
            "ratio_aplica": true,
            "var_alta_db": 50.0,
            "separacion_stereo": 1.0
        }))
        .unwrap()
    }

    #[test]
    fn most_common_first_breaks_ties_by_insertion_order() {
        assert_eq!(most_common_first([(48000, 24), (44100, 16)]), Some((48000, 24)));
        assert_eq!(
            most_common_first(["PQMF-576 (MP3)", "MDCT-1024 (Vorbis/AAC)", "MDCT-1024 (Vorbis/AAC)", "PQMF-576 (MP3)"]),
            Some("PQMF-576 (MP3)")
        );
    }

    #[test]
    fn perfect_cd_scores_genuine_lossless() {
        let meta = perfect_cd_meta();
        let mut esp = perfect_spectrum();
        let bdi: Map<String, Value> = serde_json::from_value(json!({"aplica": false})).unwrap();
        let eval = calculate_score(&meta, &mut esp, &bdi);
        assert_eq!(eval.verdict, Verdict::GenuineLossless);
        assert_eq!(eval.score, 1.0);
        assert!(eval.problems.is_empty());
    }

    #[test]
    fn uncorroborated_soft_blocking_caps_at_suspicious_floor_050() {
        let meta = perfect_cd_meta();
        let mut esp = perfect_spectrum();
        esp.insert("sospecha_joint_stereo".into(), json!(true));
        esp.insert("caida_side_agudos_db".into(), json!(12.5));
        let bdi: Map<String, Value> = serde_json::from_value(json!({"aplica": false})).unwrap();
        let eval = calculate_score(&meta, &mut esp, &bdi);
        assert_eq!(eval.verdict, Verdict::Suspicious);
        assert!(!eval.corroborated);
        assert_eq!(eval.families, vec!["stereo_collapse"]);
    }

    #[test]
    fn stationary_note_only_added_for_good_verdicts() {
        let mut good: Map<String, Value> = serde_json::from_value(json!({
            "meta": perfect_cd_meta(),
            "esp": perfect_spectrum(),
            "bdi": {"aplica": false},
            "md5": {"estado": "match"}
        }))
        .unwrap();
        good["esp"]
            .as_object_mut()
            .unwrap()
            .insert("es_estacionario".into(), json!(true));
        finalize_track_verdict(&mut good);
        assert!(good["notes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v.as_str().unwrap().contains("Stationary harmonic/tonal")));

        let mut bad = good.clone();
        bad["esp"]
            .as_object_mut()
            .unwrap()
            .insert("mdct_lattice_detected".into(), json!(true));
        finalize_track_verdict(&mut bad);
        assert!(!bad["notes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v.as_str().unwrap().contains("Stationary harmonic/tonal")));
    }

    #[test]
    fn apply_album_coherence_hashmap_grouping_preserves_group_isolation_and_order() {
        let make_track = |ruta: &str, album_tag: Option<&str>, ceiling: i64, rel: f64| -> Value {
            let mut esp = perfect_spectrum();
            esp.insert("techo_hz".into(), json!(ceiling));
            esp.insert("techo_rel_nyquist".into(), json!(rel));
            let mut meta = perfect_cd_meta();
            if let Some(tag) = album_tag {
                meta.insert("album_tag".into(), json!(tag));
            }
            let mut obj = Map::new();
            obj.insert("archivo".into(), json!(ruta));
            obj.insert("ruta".into(), json!(ruta));
            obj.insert("meta".into(), Value::Object(meta));
            obj.insert("esp".into(), Value::Object(esp));
            obj.insert("bdi".into(), json!({"aplica": false}));
            obj.insert("md5".into(), json!({"estado": "match"}));
            finalize_track_verdict(&mut obj);
            Value::Object(obj)
        };

        // Interleaved albums inside one flat folder + untagged tracks + second folder
        let mut results = vec![
            make_track("/flat/a1.flac", Some("Album A"), 22050, 1.0),
            make_track("/flat/b1.flac", Some("Album B"), 14000, 0.635),
            make_track("/flat/a2.flac", Some("Album A"), 22050, 1.0),
            make_track("/flat/u1.flac", None, 14000, 0.635),
            make_track("/flat/a3.flac", Some("Album A"), 22050, 1.0),
            make_track("/flat/a4.flac", Some("Album A"), 14000, 0.635),
        ];

        let updated = apply_album_coherence(&mut results);
        assert_eq!(updated, 1, "only Album A's low-ceiling track must be rescued");
        assert_eq!(results[5]["veredicto"], "PROBABLY LOSSLESS");
        assert_eq!(results[5]["coherencia_album"], true);
        // Album B (1 track) and untagged (1 track) must remain untouched
        assert_eq!(results[1]["veredicto"], "SUSPICIOUS");
        assert_eq!(results[3]["veredicto"], "SUSPICIOUS");
    }

    #[test]
    fn finalize_track_verdict_and_album_coherence_preserve_preexisting_wrapper_notes() {
        let wrapper_note = "Non-standard FLAC wrapper detected (ID3v2 header 128 bytes): metadata wrapper skipped, audio stream analyzed without penalty.";
        let make_track = |ruta: &str, ceiling: i64, rel: f64, with_wrapper_note: bool| -> Value {
            let mut esp = perfect_spectrum();
            esp.insert("techo_hz".into(), json!(ceiling));
            esp.insert("techo_rel_nyquist".into(), json!(rel));
            let mut meta = perfect_cd_meta();
            meta.insert("album_tag".into(), json!("Wrapper Album"));
            let mut obj = Map::new();
            obj.insert("archivo".into(), json!(ruta));
            obj.insert("ruta".into(), json!(ruta));
            obj.insert("meta".into(), Value::Object(meta));
            obj.insert("esp".into(), Value::Object(esp));
            obj.insert("bdi".into(), json!({"aplica": false}));
            obj.insert("md5".into(), json!({"estado": "match"}));
            if with_wrapper_note {
                obj.insert("notes".into(), json!([wrapper_note]));
            }
            finalize_track_verdict(&mut obj);
            Value::Object(obj)
        };

        let mut results = vec![
            make_track("/alb/01.flac", 22050, 1.0, true),
            make_track("/alb/02.flac", 22050, 1.0, false),
            make_track("/alb/03.flac", 22050, 1.0, false),
            make_track("/alb/04.flac", 14000, 0.635, true),
        ];

        assert!(results[0]["notes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v.as_str() == Some(wrapper_note)));
        assert!(results[3]["notes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v.as_str() == Some(wrapper_note)));

        let updated = apply_album_coherence(&mut results);
        assert_eq!(updated, 1);
        assert_eq!(results[3]["veredicto"], "PROBABLY LOSSLESS");
        let rescued_notes: Vec<&str> = results[3]["notes"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|v| v.as_str())
            .collect();
        assert!(
            rescued_notes.contains(&wrapper_note),
            "wrapper note must survive both finalize_track_verdict and apply_album_coherence: {rescued_notes:?}"
        );
        assert!(
            rescued_notes.contains(&ALBUM_COHERENCE_NOTE),
            "album coherence note must also be present: {rescued_notes:?}"
        );
    }

    fn make_lossy_test_track(ruta: &str, sr: i64, esp_overrides: Value) -> Value {
        let mut esp = perfect_spectrum();
        let nyq = (sr as f64) / 2.0;
        esp.insert("techo_hz".into(), json!(nyq));
        esp.insert("techo_rel_nyquist".into(), json!(1.0));
        if let Value::Object(map) = esp_overrides {
            for (k, v) in map {
                esp.insert(k, v);
            }
        }
        let mut meta = perfect_cd_meta();
        meta.insert("sample_rate".into(), json!(sr));
        meta.insert("album_tag".into(), json!("Test Album"));
        let mut obj = Map::new();
        obj.insert("archivo".into(), json!(ruta));
        obj.insert("ruta".into(), json!(ruta));
        obj.insert("meta".into(), Value::Object(meta));
        obj.insert("esp".into(), Value::Object(esp));
        obj.insert("bdi".into(), json!({"aplica": false}));
        obj.insert("md5".into(), json!({"estado": "match"}));
        finalize_track_verdict(&mut obj);
        Value::Object(obj)
    }

    fn collect_permutations(n: usize) -> Vec<Vec<usize>> {
        fn permute(cur: &mut Vec<usize>, start: usize, out: &mut Vec<Vec<usize>>) {
            if start == cur.len() {
                out.push(cur.clone());
                return;
            }
            for i in start..cur.len() {
                cur.swap(start, i);
                permute(cur, start + 1, out);
                cur.swap(start, i);
            }
        }
        let mut base: Vec<usize> = (0..n).collect();
        let mut out = Vec::new();
        permute(&mut base, 0, &mut out);
        out
    }

    #[test]
    fn lossy_quorum_rejects_heterogeneous_album_and_ties() {
        // 1. 1 MP3 + 2 neural vocoder + 1 20 kHz Opus shelf -> 0 updates, no MP3 or neural attribution.
        let mut hetero = vec![
            make_lossy_test_track(
                "/hetero/01_mp3.flac",
                48000,
                json!({
                    "mdct_lattice_detected": true,
                    "mdct_lattice_family": "PQMF-576 (MP3)",
                    "mdct_lattice_snr": 15.0
                }),
            ),
            make_lossy_test_track(
                "/hetero/02_neural.flac",
                48000,
                json!({"neural_vocoder_detected": true}),
            ),
            make_lossy_test_track(
                "/hetero/03_neural.flac",
                48000,
                json!({"neural_vocoder_detected": true}),
            ),
            make_lossy_test_track(
                "/hetero/04_opus_shelf.flac",
                48000,
                json!({
                    "sospecha_corte_opus_20k": true,
                    "caida_opus_20k_db": 32.0,
                    "brecha_modulacion_20k_db": 26.0
                }),
            ),
        ];
        assert_eq!(hetero[3]["veredicto"], "GENUINE LOSSLESS");
        assert_eq!(apply_album_coherence(&mut hetero), 0);
        assert_eq!(hetero[3]["veredicto"], "GENUINE LOSSLESS");
        assert!(hetero[3].get("album_coherence_note").is_none());
        let probs = hetero[3]["problemas"].to_string();
        let evid = hetero[3]["evidencias_forenses"].to_string();
        assert!(!probs.contains("MP3") && !probs.contains("neural"));
        assert!(!evid.contains("MP3") && !evid.contains("neural"));

        // Order invariance over all 24 permutations of the heterogeneous album.
        for perm in collect_permutations(hetero.len()) {
            let mut permuted: Vec<Value> = perm.iter().map(|&i| hetero[i].clone()).collect();
            assert_eq!(apply_album_coherence(&mut permuted), 0);
        }

        // 2. 1 MP3 + 1 AAC + 1 neural + 1 borderline SNR=4.5 -> no strict majority -> 0 updates.
        let mut all_different = vec![
            make_lossy_test_track(
                "/mix/01_mp3.flac",
                44100,
                json!({
                    "mdct_lattice_detected": true,
                    "mdct_lattice_family": "PQMF-576 (MP3)",
                    "mdct_lattice_snr": 14.0
                }),
            ),
            make_lossy_test_track(
                "/mix/02_aac.flac",
                44100,
                json!({
                    "mdct_lattice_detected": true,
                    "mdct_lattice_family": "MDCT-1024 (Vorbis/AAC)",
                    "mdct_lattice_snr": 14.0
                }),
            ),
            make_lossy_test_track(
                "/mix/03_neural.flac",
                44100,
                json!({"neural_vocoder_detected": true}),
            ),
            make_lossy_test_track(
                "/mix/04_border.flac",
                44100,
                json!({
                    "techo_hz": 14500.0,
                    "techo_rel_nyquist": 14500.0 / 22050.0,
                    "decaimiento_acustico_suave": true,
                    "mdct_lattice_snr": 4.5
                }),
            ),
        ];
        assert_eq!(apply_album_coherence(&mut all_different), 0);

        // 3. Tied explicit families (2 MP3 + 2 MDCT-1024 + 1 borderline) -> 0 updates.
        let mut tied = vec![
            make_lossy_test_track(
                "/tied/01_mp3.flac",
                44100,
                json!({
                    "mdct_lattice_detected": true,
                    "mdct_lattice_family": "PQMF-576 (MP3)",
                    "mdct_lattice_snr": 14.0
                }),
            ),
            make_lossy_test_track(
                "/tied/02_mp3.flac",
                44100,
                json!({
                    "mdct_lattice_detected": true,
                    "mdct_lattice_family": "PQMF-576 (MP3)",
                    "mdct_lattice_snr": 14.0
                }),
            ),
            make_lossy_test_track(
                "/tied/03_aac.flac",
                44100,
                json!({
                    "mdct_lattice_detected": true,
                    "mdct_lattice_family": "MDCT-1024 (Vorbis/AAC)",
                    "mdct_lattice_snr": 14.0
                }),
            ),
            make_lossy_test_track(
                "/tied/04_aac.flac",
                44100,
                json!({
                    "mdct_lattice_detected": true,
                    "mdct_lattice_family": "MDCT-1024 (Vorbis/AAC)",
                    "mdct_lattice_snr": 14.0
                }),
            ),
            make_lossy_test_track(
                "/tied/05_border.flac",
                44100,
                json!({
                    "techo_hz": 14500.0,
                    "techo_rel_nyquist": 14500.0 / 22050.0,
                    "decaimiento_acustico_suave": true,
                    "mdct_lattice_snr": 4.5
                }),
            ),
        ];
        assert_eq!(apply_album_coherence(&mut tied), 0);
    }

    #[test]
    fn lossy_quorum_neural_majority_never_convicts_incompatible_candidates() {
        // 3 neural vocoder + 1 track with 20 kHz Opus shelf AND mdct_lattice_snr = 4.5.
        let mut tracks_opus = vec![
            make_lossy_test_track(
                "/neural1/01.flac",
                48000,
                json!({"neural_vocoder_detected": true}),
            ),
            make_lossy_test_track(
                "/neural1/02.flac",
                48000,
                json!({"neural_vocoder_detected": true}),
            ),
            make_lossy_test_track(
                "/neural1/03.flac",
                48000,
                json!({"neural_vocoder_detected": true}),
            ),
            make_lossy_test_track(
                "/neural1/04.flac",
                48000,
                json!({
                    "sospecha_corte_opus_20k": true,
                    "caida_opus_20k_db": 31.0,
                    "brecha_modulacion_20k_db": 27.0,
                    "mdct_lattice_snr": 4.5
                }),
            ),
        ];
        assert_eq!(apply_album_coherence(&mut tracks_opus), 0);
        assert_eq!(tracks_opus[3]["veredicto"], "GENUINE LOSSLESS");
        assert!(tracks_opus[3].get("album_coherence_note").is_none());
        assert!(!tracks_opus[3]["problemas"].to_string().contains("neural"));
        assert!(!tracks_opus[3]["evidencias_forenses"]
            .to_string()
            .contains("neural"));

        // 3 neural vocoder + 1 low-ceiling track with mdct_lattice_snr = 4.5.
        let mut tracks_snr = vec![
            make_lossy_test_track(
                "/neural2/01.flac",
                44100,
                json!({"neural_vocoder_detected": true}),
            ),
            make_lossy_test_track(
                "/neural2/02.flac",
                44100,
                json!({"neural_vocoder_detected": true}),
            ),
            make_lossy_test_track(
                "/neural2/03.flac",
                44100,
                json!({"neural_vocoder_detected": true}),
            ),
            make_lossy_test_track(
                "/neural2/04.flac",
                44100,
                json!({
                    "techo_hz": 14500.0,
                    "techo_rel_nyquist": 14500.0 / 22050.0,
                    "decaimiento_acustico_suave": true,
                    "mdct_lattice_snr": 4.5
                }),
            ),
        ];
        assert_eq!(apply_album_coherence(&mut tracks_snr), 0);
        assert_eq!(tracks_snr[3]["veredicto"], "PROBABLY LOSSLESS");
        assert!(tracks_snr[3].get("album_coherence_note").is_none());
        assert!(!tracks_snr[3]["problemas"].to_string().contains("neural"));
        assert!(!tracks_snr[3]["evidencias_forenses"]
            .to_string()
            .contains("neural"));
    }

    #[test]
    fn lossy_quorum_explicit_family_evidence_compatibility_and_20k_quorum() {
        // Non-Opus explicit filterbank (PQMF-576 MP3) must NOT convict a 20 kHz Opus shelf-only track.
        let mut mp3_vs_20k = vec![
            make_lossy_test_track(
                "/mp3_20k/01.flac",
                48000,
                json!({
                    "mdct_lattice_detected": true,
                    "mdct_lattice_family": "PQMF-576 (MP3)",
                    "mdct_lattice_snr": 15.0
                }),
            ),
            make_lossy_test_track(
                "/mp3_20k/02.flac",
                48000,
                json!({
                    "mdct_lattice_detected": true,
                    "mdct_lattice_family": "PQMF-576 (MP3)",
                    "mdct_lattice_snr": 15.0
                }),
            ),
            make_lossy_test_track(
                "/mp3_20k/03.flac",
                48000,
                json!({
                    "mdct_lattice_detected": true,
                    "mdct_lattice_family": "PQMF-576 (MP3)",
                    "mdct_lattice_snr": 15.0
                }),
            ),
            make_lossy_test_track(
                "/mp3_20k/04.flac",
                48000,
                json!({
                    "sospecha_corte_opus_20k": true,
                    "caida_opus_20k_db": 32.0,
                    "brecha_modulacion_20k_db": 27.0
                }),
            ),
        ];
        assert_eq!(apply_album_coherence(&mut mp3_vs_20k), 0);

        // 20 kHz lossy codec quorum (3x PROBABLE UPSCALE 20 kHz shelf) convicts compatible 20 kHz shelf track,
        // but NOT an unrelated mdct_lattice_snr track without 20 kHz shelf.
        let mut opus_quorum = vec![
            make_lossy_test_track(
                "/q20k/01.flac",
                48000,
                json!({
                    "sospecha_corte_opus_20k": true,
                    "caida_opus_20k_db": 32.0,
                    "brecha_modulacion_20k_db": 28.0,
                    "sospecha_joint_stereo": true,
                    "caida_side_agudos_db": 14.0,
                    "iqr_corte_hz": 900.0
                }),
            ),
            make_lossy_test_track(
                "/q20k/02.flac",
                48000,
                json!({
                    "sospecha_corte_opus_20k": true,
                    "caida_opus_20k_db": 32.0,
                    "brecha_modulacion_20k_db": 28.0,
                    "sospecha_joint_stereo": true,
                    "caida_side_agudos_db": 14.0,
                    "iqr_corte_hz": 900.0
                }),
            ),
            make_lossy_test_track(
                "/q20k/03.flac",
                48000,
                json!({
                    "sospecha_corte_opus_20k": true,
                    "caida_opus_20k_db": 32.0,
                    "brecha_modulacion_20k_db": 28.0,
                    "sospecha_joint_stereo": true,
                    "caida_side_agudos_db": 14.0,
                    "iqr_corte_hz": 900.0
                }),
            ),
            make_lossy_test_track(
                "/q20k/04.flac",
                48000,
                json!({
                    "sospecha_corte_opus_20k": true,
                    "caida_opus_20k_db": 31.0,
                    "brecha_modulacion_20k_db": 27.0
                }),
            ),
        ];
        assert_eq!(opus_quorum[0]["veredicto"], "SUSPICIOUS");
        assert_eq!(opus_quorum[3]["veredicto"], "GENUINE LOSSLESS");
        assert_eq!(apply_album_coherence(&mut opus_quorum), 1);
        assert_eq!(opus_quorum[3]["veredicto"], "PROBABLE UPSCALE");
        assert!(opus_quorum[3]["album_coherence_note"]
            .as_str()
            .unwrap()
            .contains("20 kHz lossy codec"));
        assert_eq!(apply_album_coherence(&mut opus_quorum), 0);

        let mut q20k_vs_snr = vec![
            opus_quorum[0].clone(),
            opus_quorum[1].clone(),
            opus_quorum[2].clone(),
            make_lossy_test_track(
                "/q20k/04_snr_only.flac",
                48000,
                json!({
                    "techo_hz": 14500.0,
                    "techo_rel_nyquist": 14500.0 / 24000.0,
                    "decaimiento_acustico_suave": true,
                    "mdct_lattice_snr": 4.5
                }),
            ),
        ];
        assert_eq!(apply_album_coherence(&mut q20k_vs_snr), 0);
    }

    #[test]
    fn lossy_quorum_homogeneous_mdct_1024_order_invariance_idempotency_and_leave_one_out() {
        let base_tracks = [
            make_lossy_test_track(
                "/mdct/01.flac",
                44100,
                json!({
                    "mdct_lattice_detected": true,
                    "mdct_lattice_family": "MDCT-1024 (Vorbis/AAC)",
                    "mdct_lattice_snr": 14.0
                }),
            ),
            make_lossy_test_track(
                "/mdct/02.flac",
                44100,
                json!({
                    "mdct_lattice_detected": true,
                    "mdct_lattice_family": "MDCT-1024 (Vorbis/AAC)",
                    "mdct_lattice_snr": 14.0
                }),
            ),
            make_lossy_test_track(
                "/mdct/03.flac",
                44100,
                json!({
                    "mdct_lattice_detected": true,
                    "mdct_lattice_family": "MDCT-1024 (Vorbis/AAC)",
                    "mdct_lattice_snr": 14.0
                }),
            ),
            make_lossy_test_track(
                "/mdct/04_border.flac",
                44100,
                json!({
                    "techo_hz": 14500.0,
                    "techo_rel_nyquist": 14500.0 / 22050.0,
                    "decaimiento_acustico_suave": true,
                    "mdct_lattice_snr": 4.2
                }),
            ),
        ];

        let mut expected_note: Option<String> = None;
        for perm in collect_permutations(base_tracks.len()) {
            let mut batch: Vec<Value> = perm.iter().map(|&i| base_tracks[i].clone()).collect();
            assert_eq!(apply_album_coherence(&mut batch), 1);
            assert_eq!(
                apply_album_coherence(&mut batch),
                0,
                "second pass must be idempotent"
            );

            let border = batch
                .iter()
                .find(|v| v["ruta"] == "/mdct/04_border.flac")
                .unwrap();
            assert_eq!(border["veredicto"], "PROBABLE UPSCALE");
            assert_eq!(border["coherencia_album"], true);
            let note = border["album_coherence_note"].as_str().unwrap().to_string();
            assert!(note.contains("MDCT-1024 (Vorbis/AAC)"));
            if let Some(ref prev) = expected_note {
                assert_eq!(&note, prev);
            } else {
                expected_note = Some(note);
            }
        }

        // Leave-one-out: if candidate itself were somehow in `lattice_tracks` (e.g. a malformed
        // synthetic record with `PROBABLY LOSSLESS` + `neural_vocoder_detected`), excluding self
        // drops quorum below 3 tracks, so it must NOT convict.
        let mut self_quorum = vec![
            base_tracks[0].clone(),
            base_tracks[1].clone(),
            {
                let mut t = make_lossy_test_track(
                    "/mdct/03_self.flac",
                    44100,
                    json!({
                        "techo_hz": 14500.0,
                        "techo_rel_nyquist": 14500.0 / 22050.0,
                        "decaimiento_acustico_suave": true,
                        "mdct_lattice_snr": 4.2,
                        "neural_vocoder_detected": true
                    }),
                );
                // Force synthetic PROBABLY LOSSLESS verdict to test leave-one-out isolation.
                t["veredicto"] = json!("PROBABLY LOSSLESS");
                t
            },
            make_lossy_test_track("/mdct/04_clean.flac", 44100, json!({})),
        ];
        assert_eq!(apply_album_coherence(&mut self_quorum), 0);
    }
}
