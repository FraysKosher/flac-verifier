// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 FLAC VERIFIER Contributors
//! Phase 3B: Hi-Res (>= 88.2 kHz) spectral morphology, DSD/SACD profile
//! detection, aliasing mirror correlation, and 24-bit quiet-passage noise floor
//! audit (`_assess_hires_authenticity` and `_analyze_quiet_24bit_floor`).

use serde_json::{json, Map, Value};

use crate::bits::round_half_even;
use crate::fft::{cached_radix2_plan, cached_rfft_plan, Complex32};
use crate::spectral::{
    freq_slice, is_valid_freq_grid, median_f64, percentile_in_place, percentile_linear,
    periodic_hann_f32, white_noise_gain, FLOOR_F32,
};

const FLOOR_F64: f64 = 1e-28_f64;

/// Minimum active STFT frame count required by Stage 0.1 ultrasonic DSP support gates.
pub const STAGE01_MIN_VALID_FRAMES: u64 = 8;
/// Minimum contiguous active STFT frame-pair count (`4-11 kHz > -52 dBFS`) required
/// strictly by differential/temporal ultrasonic correlation estimators (`mod_corr_diff`).
pub const STAGE01_MIN_DIFF_PAIRS: u64 = 8;

/// Stage 0.1 basic DSP support state for Hi-Res (`>= 88.2 kHz`) ultrasonic evaluation.
///
/// Distinct from any spectral-leakage (`E*`) model or DSD classifier. Mean-spectrum
/// observability (`evaluate_spectral`) and differential correlation support (`evaluate_diff`)
/// are evaluated independently so lacking contiguous frame pairs never invalidates
/// mathematically evaluable mean-spectrum features.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UltrasonicSupportState {
    /// Evaluable Hi-Res ultrasonic domain with sufficient support for the target estimator.
    Valid,
    /// Evaluable Hi-Res ultrasonic domain with insufficient support for the target estimator.
    InsufficientSupport,
    /// Ultrasonic domain is not evaluable (`sr < 88.2 kHz`, missing band bins, or non-finite data).
    NotEvaluable,
}

impl UltrasonicSupportState {
    pub const fn as_str(self) -> &'static str {
        match self {
            UltrasonicSupportState::Valid => "valid",
            UltrasonicSupportState::InsufficientSupport => "insufficient_support",
            UltrasonicSupportState::NotEvaluable => "not_evaluable",
        }
    }

    /// Evaluates mean-spectrum Hi-Res ultrasonic observability (`hires.rs`, ceiling/cutoff).
    ///
    /// Depends only on sample rate, required frequency-band bins, finiteness, and observable
    /// high-audible/passband active frame count (`>= 8`). Does NOT require contiguous
    /// differential frame pairs (`diff_pairs`).
    pub const fn evaluate_spectral(
        sample_rate: u32,
        slices_valid: bool,
        data_finite: bool,
        spectral_valid_frames: u64,
    ) -> Self {
        if sample_rate < 88200 || !slices_valid || !data_finite {
            UltrasonicSupportState::NotEvaluable
        } else if spectral_valid_frames < STAGE01_MIN_VALID_FRAMES {
            UltrasonicSupportState::InsufficientSupport
        } else {
            UltrasonicSupportState::Valid
        }
    }

    /// Evaluates differential/temporal ultrasonic correlation support (`mod_corr_diff`).
    ///
    /// Requires both `valid_frames >= 8` and `diff_pairs >= 8` contiguous active pairs
    /// (`Q = F - R`, so `Q >= 8` implies `F >= 9` on any real signal with `R >= 1` runs).
    pub const fn evaluate_diff(
        sample_rate: u32,
        slices_valid: bool,
        data_finite: bool,
        valid_frames: u64,
        diff_pairs: u64,
    ) -> Self {
        if sample_rate < 88200 || !slices_valid || !data_finite {
            UltrasonicSupportState::NotEvaluable
        } else if valid_frames < STAGE01_MIN_VALID_FRAMES || diff_pairs < STAGE01_MIN_DIFF_PAIRS {
            UltrasonicSupportState::InsufficientSupport
        } else {
            UltrasonicSupportState::Valid
        }
    }

    /// Alias preserving the differential-support evaluator signature.
    pub const fn evaluate(
        sample_rate: u32,
        slices_valid: bool,
        data_finite: bool,
        valid_frames: u64,
        diff_pairs: u64,
    ) -> Self {
        Self::evaluate_diff(
            sample_rate,
            slices_valid,
            data_finite,
            valid_frames,
            diff_pairs,
        )
    }
}

/// Summary of Stage 0.1 separated mean-spectrum and differential ultrasonic support.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UltrasonicSupportReport {
    /// Mean-spectrum Hi-Res observability state (`hires.rs` morphology and Hi-Res verdict blocks).
    pub state: UltrasonicSupportState,
    /// Differential temporal ultrasonic correlation support state (`mod_corr_diff`).
    pub diff_state: UltrasonicSupportState,
    /// Active frames with observable passband signal (`max(e_4_11k, e_11_20k8) > -52 dBFS`).
    pub spectral_valid_frames: u64,
    /// Active frames in `4-11 kHz > -52 dBFS`.
    pub valid_frames: u64,
    /// Contiguous active frame pairs in `4-11 kHz > -52 dBFS`.
    pub diff_pairs: u64,
}

/// Minimum stopband level (dBFS relative to white-noise-gain reference) required
/// by Stage 0.2 V1 for `ultrasonic_studio_rolloff`.
pub const ROLLOFF_GUARD_V1_MIN_STOPBAND_DB: f64 = -115.0;
/// Maximum passband-to-ultrasonic jump (dB) permitted by Stage 0.2 V1 for
/// `ultrasonic_studio_rolloff`.
pub const ROLLOFF_GUARD_V1_MAX_JUMP_DB: f64 = 30.0;

/// Stage 0.2 V1 stopband/jump guard scoped exclusively to `ultrasonic_studio_rolloff`.
///
/// Fail-closed on non-finite values (`NaN`, `+inf`, `-inf`).
#[inline]
pub fn rolloff_guard_v1_passes(level_stopband_db: f64, jump_db: f64) -> bool {
    level_stopband_db.is_finite()
        && jump_db.is_finite()
        && level_stopband_db >= ROLLOFF_GUARD_V1_MIN_STOPBAND_DB
        && jump_db <= ROLLOFF_GUARD_V1_MAX_JUMP_DB
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DsdProfile {
    Direct24_40k,
    Scarlet30k,
    Dsd128_40_80k,
}

impl DsdProfile {
    pub fn as_str(self) -> &'static str {
        match self {
            DsdProfile::Direct24_40k => "direct_24_40k",
            DsdProfile::Scarlet30k => "scarlet_30k",
            DsdProfile::Dsd128_40_80k => "dsd128_40_80k",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HiresMorphology {
    NotApplicable,
    DsdTransfer,
    NyquistBrickwall,
    AliasingMirror,
    GenuineAnalogRolloff,
    FullbandNormal,
}

#[derive(Debug, Clone, Copy)]
pub struct HiresAssessment {
    pub morphology: HiresMorphology,
    pub nyquist_gradient_db_khz: f64,
    pub ultrasonic_jump_db: f64,
    pub mirror_correlation_22k: f64,
    pub dsd_profile: Option<DsdProfile>,
}

impl HiresAssessment {
    pub fn not_applicable() -> Self {
        Self {
            morphology: HiresMorphology::NotApplicable,
            nyquist_gradient_db_khz: 0.0,
            ultrasonic_jump_db: 0.0,
            mirror_correlation_22k: 0.0,
            dsd_profile: None,
        }
    }

    pub fn is_dsd(&self) -> bool {
        self.morphology == HiresMorphology::DsdTransfer
    }

    pub fn is_brickwall(&self) -> bool {
        self.morphology == HiresMorphology::NyquistBrickwall
    }

    pub fn write_to_map(&self, out: &mut Map<String, Value>) {
        let is_dsd = self.is_dsd();
        out.insert("muro_brickwall_nyquist".into(), json!(self.is_brickwall()));
        out.insert(
            "espejo_aliasing_detectado".into(),
            json!(self.morphology == HiresMorphology::AliasingMirror),
        );
        out.insert(
            "rolloff_analogico_genuino".into(),
            json!(self.morphology == HiresMorphology::GenuineAnalogRolloff),
        );
        out.insert(
            "gradiente_nyquist_db_khz".into(),
            json!(round_half_even(self.nyquist_gradient_db_khz.abs(), 2)),
        );
        out.insert(
            "salto_ultrasonico_db".into(),
            json!(round_half_even(self.ultrasonic_jump_db, 2)),
        );
        out.insert(
            "correlacion_espejo_22k".into(),
            json!(round_half_even(self.mirror_correlation_22k, 3)),
        );
        out.insert("es_transferencia_dsd".into(), json!(is_dsd));
        out.insert(
            "perfil_dsd".into(),
            match (is_dsd, self.dsd_profile) {
                (true, Some(p)) => json!(p.as_str()),
                _ => Value::Null,
            },
        );
    }
}

/// Uniform boxcar convolution matching `np.convolve(x, np.ones(k, dtype=np.float32) / k, mode="same")`.
fn convolve_uniform_same(x: &[f64], kernel_len: usize) -> Vec<f64> {
    let n = x.len();
    if n == 0 || kernel_len == 0 {
        return Vec::new();
    }
    let weight = (1.0_f32 / (kernel_len as f32)) as f64;
    let start = (kernel_len - 1) / 2;
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let full_idx = i + start;
        let j_lo = full_idx.saturating_sub(n - 1);
        let j_hi = full_idx.min(kernel_len - 1);
        let mut acc = 0.0_f64;
        for j in j_lo..=j_hi {
            acc += x[full_idx - j] * weight;
        }
        out.push(acc);
    }
    out
}

/// Centered finite difference matching `np.gradient(y, step)`.
fn gradient_uniform(y: &[f64], step: f64) -> Vec<f64> {
    let n = y.len();
    if n == 0 {
        return Vec::new();
    }
    if n == 1 {
        return vec![0.0];
    }
    let mut g = Vec::with_capacity(n);
    g.push((y[1] - y[0]) / step);
    let two_step = 2.0 * step;
    for i in 1..n - 1 {
        g.push((y[i + 1] - y[i - 1]) / two_step);
    }
    g.push((y[n - 1] - y[n - 2]) / step);
    g
}

/// Degree-1 OLS slope and intercept matching `np.polyfit(x, y, 1)`.
fn ols_linear_fit(x: &[f64], y: &[f64]) -> (f64, f64) {
    let n = x.len().min(y.len());
    if n < 2 {
        return (0.0, 0.0);
    }
    let nf = n as f64;
    let mx = x[..n].iter().sum::<f64>() / nf;
    let my = y[..n].iter().sum::<f64>() / nf;
    let mut sxx = 0.0_f64;
    let mut sxy = 0.0_f64;
    for i in 0..n {
        let dx = x[i] - mx;
        sxx += dx * dx;
        sxy += dx * (y[i] - my);
    }
    if sxx == 0.0 {
        return (0.0, my);
    }
    let slope = sxy / sxx;
    let intercept = my - slope * mx;
    (slope, intercept)
}

/// Linear interpolation matching `np.interp(xq, xp, fp)` on sorted `xp`.
fn interp_linear(xq: f64, xp: &[f64], fp: &[f64]) -> f64 {
    let n = xp.len();
    if n == 0 {
        return 0.0;
    }
    if xq <= xp[0] {
        return fp[0];
    }
    if xq >= xp[n - 1] {
        return fp[n - 1];
    }
    let hi = xp.partition_point(|&v| v < xq);
    if hi == 0 {
        return fp[0];
    }
    if xp[hi] == xq {
        return fp[hi];
    }
    let lo = hi - 1;
    let t = (xq - xp[lo]) / (xp[hi] - xp[lo]);
    fp[lo] + (fp[hi] - fp[lo]) * t
}

fn std_ddof0(values: &[f64]) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    let mean = values.iter().sum::<f64>() / (values.len() as f64);
    let ss: f64 = values.iter().map(|&v| (v - mean) * (v - mean)).sum();
    (ss / (values.len() as f64)).sqrt()
}

fn pearson_corrcoef(a: &[f64], b: &[f64]) -> f64 {
    let n = a.len().min(b.len());
    if n < 2 {
        return 0.0;
    }
    let nf = n as f64;
    let ma = a[..n].iter().sum::<f64>() / nf;
    let mb = b[..n].iter().sum::<f64>() / nf;
    let mut cov = 0.0_f64;
    let mut va = 0.0_f64;
    let mut vb = 0.0_f64;
    for i in 0..n {
        let da = a[i] - ma;
        let db = b[i] - mb;
        cov += da * db;
        va += da * da;
        vb += db * db;
    }
    let denom = (va * vb).sqrt();
    if denom <= 0.0 || !denom.is_finite() {
        return 0.0;
    }
    let r = cov / denom;
    if r.is_finite() {
        r
    } else {
        0.0
    }
}

fn non_decreasing_fraction(y: &[f64]) -> f64 {
    if y.len() < 2 {
        return 0.0;
    }
    let non_dec = y.windows(2).filter(|w| w[1] >= w[0]).count();
    (non_dec as f64) / ((y.len() - 1) as f64)
}

#[cfg(feature = "lab-telemetry")]
#[derive(Debug, Clone, Copy)]
pub(crate) struct HiresLabTelemetry {
    pub dsd_state: &'static str,
    pub dsd_raw_profile: Option<&'static str>,
    pub dsd_masked_by_jump: bool,
    pub dsd_raw_slope_db_khz: Option<f64>,
    pub dsd_raw_rise_db: Option<f64>,
    pub dsd_raw_monotonic: Option<f64>,
    pub hires_raw_jump_db: Option<f64>,
    pub non_finite_count: u64,
}

#[cfg(feature = "lab-telemetry")]
impl Default for HiresLabTelemetry {
    fn default() -> Self {
        Self {
            dsd_state: "not_run",
            dsd_raw_profile: None,
            dsd_masked_by_jump: false,
            dsd_raw_slope_db_khz: None,
            dsd_raw_rise_db: None,
            dsd_raw_monotonic: None,
            hires_raw_jump_db: None,
            non_finite_count: 0,
        }
    }
}

#[inline]
#[cfg(feature = "lab-telemetry")]
pub(crate) fn opt_finite(v: f64, non_finite_count: &mut u64) -> Option<f64> {
    if v.is_finite() {
        Some(v)
    } else {
        *non_finite_count += 1;
        None
    }
}

#[cfg(not(feature = "lab-telemetry"))]
type HiresLabOut = ();

#[cfg(feature = "lab-telemetry")]
type HiresLabOut = HiresLabTelemetry;

/// Vector 3: mutually exclusive morphology assessment for Hi-Res (>= 88.2 kHz).
pub fn assess_hires_authenticity(
    freqs: &[f64],
    spectrum_mid_db: &[f64],
    sample_rate: u32,
    cutoff_hz: Option<f64>,
    ceiling_hz: Option<f64>,
) -> HiresAssessment {
    assess_hires_authenticity_impl(freqs, spectrum_mid_db, sample_rate, cutoff_hz, ceiling_hz).0
}

#[cfg(feature = "lab-telemetry")]
pub(crate) fn assess_hires_authenticity_with_lab(
    freqs: &[f64],
    spectrum_mid_db: &[f64],
    sample_rate: u32,
    cutoff_hz: Option<f64>,
    ceiling_hz: Option<f64>,
) -> (HiresAssessment, HiresLabTelemetry) {
    assess_hires_authenticity_impl(freqs, spectrum_mid_db, sample_rate, cutoff_hz, ceiling_hz)
}

fn assess_hires_authenticity_impl(
    freqs: &[f64],
    spectrum_mid_db: &[f64],
    sample_rate: u32,
    cutoff_hz: Option<f64>,
    ceiling_hz: Option<f64>,
) -> (HiresAssessment, HiresLabOut) {
    if sample_rate < 88200 {
        return (HiresAssessment::not_applicable(), Default::default());
    }
    if freqs.len() < 8 || spectrum_mid_db.len() != freqs.len() {
        #[cfg(feature = "lab-telemetry")]
        return (
            HiresAssessment::not_applicable(),
            HiresLabTelemetry {
                dsd_state: "insufficient_data",
                ..Default::default()
            },
        );
        #[cfg(not(feature = "lab-telemetry"))]
        return (HiresAssessment::not_applicable(), ());
    }
    let freqs_valid = is_valid_freq_grid(freqs);
    let df = if freqs_valid { freqs[1] - freqs[0] } else { 0.0 };
    if !freqs_valid || !df.is_finite() || df <= 0.0 || !spectrum_mid_db.iter().all(|v| v.is_finite()) {
        #[cfg(feature = "lab-telemetry")]
        return (
            HiresAssessment::not_applicable(),
            HiresLabTelemetry {
                dsd_state: "invalid",
                non_finite_count: 1,
                ..Default::default()
            },
        );
        #[cfg(not(feature = "lab-telemetry"))]
        return (HiresAssessment::not_applicable(), ());
    }
    let cutoff_hz = cutoff_hz.filter(|c| c.is_finite() && *c > 0.0);
    let ceiling_hz = ceiling_hz.filter(|c| c.is_finite() && *c > 0.0);
    let smooth_bins = ((1000.0 / df).round_ties_even() as usize).max(3);
    let curve = convolve_uniform_same(spectrum_mid_db, smooth_bins);
    let grad_db_khz = gradient_uniform(&curve, df / 1000.0);

    let (m22a, m22b) = freq_slice(freqs, 19800.0, Some(22450.0), true);
    let (m24a, m24b) = freq_slice(freqs, 22500.0, Some(24400.0), true);
    let (mpa, mpb) = freq_slice(freqs, 13500.0, Some(19200.0), false);

    let slope_22k = if m22b > m22a {
        grad_db_khz[m22a..m22b]
            .iter()
            .copied()
            .fold(f64::INFINITY, f64::min)
    } else {
        0.0
    };
    let slope_24k = if m24b > m24a {
        grad_db_khz[m24a..m24b]
            .iter()
            .copied()
            .fold(f64::INFINITY, f64::min)
    } else {
        0.0
    };
    let worse_slope = slope_22k.min(slope_24k);
    let slope_base = if mpb > mpa {
        percentile_linear(&grad_db_khz[mpa..mpb], 20.0)
    } else {
        -4.0
    };

    let sr_f = sample_rate as f64;
    let (mba, mbb) = freq_slice(freqs, 18000.0, Some(20800.0), true);
    let (maa, mab) = freq_slice(freqs, 23500.0, Some(36000.0_f64.min(sr_f * 0.44)), true);
    let level_before_db = if mbb > mba {
        median_f64(&curve[mba..mbb])
    } else {
        -120.0
    };
    let level_after_db = if mab > maa {
        median_f64(&curve[maa..mab])
    } else {
        -140.0
    };
    let jump_db = level_before_db - level_after_db;

    // Stage 1: DSD64/128 rising noise-shaping ramp.
    let mut dsd_profile: Option<DsdProfile> = None;
    #[cfg(feature = "lab-telemetry")]
    let mut lab_raw_dsd_profile: Option<DsdProfile> = None;
    #[cfg(feature = "lab-telemetry")]
    let mut lab_dsd_metrics: Option<(f64, f64, f64)> = None;
    #[cfg(feature = "lab-telemetry")]
    let mut lab_any_stage_bins = false;
    let (da, db) = freq_slice(freqs, 24000.0, Some(40000.0), true);
    if db - da > 8 {
        #[cfg(feature = "lab-telemetry")]
        {
            lab_any_stage_bins = true;
        }
        let y = &curve[da..db];
        let x = &freqs[da..db];
        let (slope_hz, _) = ols_linear_fit(x, y);
        let slope = slope_hz * 1000.0;
        let rise_db = y[y.len() - 1] - y[0];
        let mono_frac = non_decreasing_fraction(y);
        let monotonic = mono_frac >= 0.6;
        let max_y = y.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        let raw_match_direct = slope > 0.8 && rise_db > 12.0 && monotonic && max_y > -90.0;
        #[cfg(feature = "lab-telemetry")]
        {
            if raw_match_direct {
                lab_raw_dsd_profile = Some(DsdProfile::Direct24_40k);
            }
            lab_dsd_metrics = Some((slope, rise_db, mono_frac));
        }
        if raw_match_direct && jump_db < 25.0 {
            dsd_profile = Some(DsdProfile::Direct24_40k);
        }
    }

    if dsd_profile.is_none() {
        let (ua, ub) = freq_slice(freqs, 23000.0, Some(31000.0), true);
        let (fa, fb) = freq_slice(freqs, 31000.0, Some(40000.0_f64.min(sr_f * 0.45)), true);
        if ub - ua >= 5 && fb - fa >= 5 {
            #[cfg(feature = "lab-telemetry")]
            {
                lab_any_stage_bins = true;
            }
            let y_up = &curve[ua..ub];
            let x_up = &freqs[ua..ub];
            let y_dn = &curve[fa..fb];
            let (slope_up_hz, _) = ols_linear_fit(x_up, y_up);
            let slope_up = slope_up_hz * 1000.0;
            let max_up = y_up.iter().copied().fold(f64::NEG_INFINITY, f64::max);
            let rise_up = max_up - y_up[0];
            let mono_up_frac = non_decreasing_fraction(y_up);
            let mono_up = mono_up_frac >= 0.60;
            let fall_post_peak = max_up - y_dn[y_dn.len() - 1];
            let raw_match_scarlet = slope_up > 0.8
                && rise_up >= 8.0
                && mono_up
                && fall_post_peak >= 6.0
                && max_up > -90.0;
            #[cfg(feature = "lab-telemetry")]
            {
                if lab_raw_dsd_profile.is_none() && raw_match_scarlet {
                    lab_raw_dsd_profile = Some(DsdProfile::Scarlet30k);
                    lab_dsd_metrics = Some((slope_up, rise_up, mono_up_frac));
                } else if lab_dsd_metrics.is_none() {
                    lab_dsd_metrics = Some((slope_up, rise_up, mono_up_frac));
                }
            }
            if raw_match_scarlet && jump_db < 25.0 {
                dsd_profile = Some(DsdProfile::Scarlet30k);
            }
        }
    }

    if dsd_profile.is_none() && sample_rate >= 176400 {
        let (ca, cb) = freq_slice(freqs, 40000.0, Some(80000.0_f64.min(sr_f * 0.45)), true);
        if cb - ca > 8 {
            #[cfg(feature = "lab-telemetry")]
            {
                lab_any_stage_bins = true;
            }
            let y_c = &curve[ca..cb];
            let x_c = &freqs[ca..cb];
            let (slope_c_hz, _) = ols_linear_fit(x_c, y_c);
            let slope_c = slope_c_hz * 1000.0;
            let rise_c = y_c[y_c.len() - 1] - y_c[0];
            let mono_c_frac = non_decreasing_fraction(y_c);
            let mono_c = mono_c_frac >= 0.60;
            let max_c = y_c.iter().copied().fold(f64::NEG_INFINITY, f64::max);
            let raw_match_128 = slope_c > 0.35 && rise_c > 12.0 && mono_c && max_c > -90.0;
            #[cfg(feature = "lab-telemetry")]
            {
                if lab_raw_dsd_profile.is_none() && raw_match_128 {
                    lab_raw_dsd_profile = Some(DsdProfile::Dsd128_40_80k);
                    lab_dsd_metrics = Some((slope_c, rise_c, mono_c_frac));
                } else if lab_raw_dsd_profile.is_none()
                    && lab_dsd_metrics.is_none_or(|(s0, r0, _)| slope_c > s0 && rise_c > r0)
                {
                    lab_dsd_metrics = Some((slope_c, rise_c, mono_c_frac));
                }
            }
            if raw_match_128 && jump_db < 25.0 {
                dsd_profile = Some(DsdProfile::Dsd128_40_80k);
            }
        }
    }

    #[cfg(feature = "lab-telemetry")]
    let lab_out: HiresLabOut = {
        let mut nfc = 0u64;
        let raw_jump = opt_finite(jump_db, &mut nfc);
        if !lab_any_stage_bins {
            HiresLabTelemetry {
                dsd_state: if raw_jump.is_none() {
                    "invalid"
                } else {
                    "insufficient_data"
                },
                dsd_raw_profile: None,
                dsd_masked_by_jump: false,
                dsd_raw_slope_db_khz: None,
                dsd_raw_rise_db: None,
                dsd_raw_monotonic: None,
                hires_raw_jump_db: raw_jump,
                non_finite_count: nfc,
            }
        } else {
            let (s, r, m) = lab_dsd_metrics.unwrap();
            let raw_slope = opt_finite(s, &mut nfc);
            let raw_rise = opt_finite(r, &mut nfc);
            let raw_mono = opt_finite(m, &mut nfc);
            let state = if raw_slope.is_none()
                || raw_rise.is_none()
                || raw_mono.is_none()
                || raw_jump.is_none()
            {
                "invalid"
            } else if dsd_profile.is_some() {
                "positive"
            } else {
                "negative"
            };
            HiresLabTelemetry {
                dsd_state: state,
                dsd_raw_profile: lab_raw_dsd_profile.map(DsdProfile::as_str),
                dsd_masked_by_jump: lab_raw_dsd_profile.is_some() && dsd_profile.is_none(),
                dsd_raw_slope_db_khz: raw_slope,
                dsd_raw_rise_db: raw_rise,
                dsd_raw_monotonic: raw_mono,
                hires_raw_jump_db: raw_jump,
                non_finite_count: nfc,
            }
        }
    };
    #[cfg(not(feature = "lab-telemetry"))]
    let lab_out: HiresLabOut = ();

    // Spectral mirror correlation around 22.05 kHz is always computed and reported.
    let fine_bins = ((250.0 / df).round_ties_even() as usize).max(3);
    let fine_curve = convolve_uniform_same(spectrum_mid_db, fine_bins);
    let mut band_lower = [0.0_f64; 48];
    let mut band_upper = [0.0_f64; 48];
    for i in 0..48 {
        let delta = 1000.0 + (6000.0 * (i as f64)) / 47.0;
        band_lower[i] = interp_linear(22050.0 - delta, freqs, &fine_curve);
        band_upper[i] = interp_linear(22050.0 + delta, freqs, &fine_curve);
    }
    let upper_mean = band_upper.iter().sum::<f64>() / 48.0;
    let mirror_correlation = if std_ddof0(&band_lower) > 0.5
        && std_ddof0(&band_upper) > 0.5
        && upper_mean > -115.0
    {
        let mut t_idx = [0.0_f64; 48];
        for (i, slot) in t_idx.iter_mut().enumerate() {
            *slot = i as f64;
        }
        let mut lower_detrend = [0.0_f64; 48];
        let mut upper_detrend = [0.0_f64; 48];
        let (sl, bl) = ols_linear_fit(&t_idx, &band_lower);
        let (su, bu) = ols_linear_fit(&t_idx, &band_upper);
        for i in 0..48 {
            lower_detrend[i] = band_lower[i] - (sl * t_idx[i] + bl);
            upper_detrend[i] = band_upper[i] - (su * t_idx[i] + bu);
        }
        pearson_corrcoef(&lower_detrend, &upper_detrend)
    } else {
        0.0
    };

    if dsd_profile.is_some() {
        return (
            HiresAssessment {
                morphology: HiresMorphology::DsdTransfer,
                nyquist_gradient_db_khz: worse_slope,
                ultrasonic_jump_db: jump_db,
                mirror_correlation_22k: mirror_correlation,
                dsd_profile,
            },
            lab_out,
        );
    }

    // Stage 2: CD/DAT Nyquist brickwall & polyphase transition-skirt detectors.
    let (p24a, p24b) = freq_slice(freqs, 19500.0, Some(22500.0), true);
    let (q24a, q24b) = freq_slice(freqs, 25000.0, Some(38000.0_f64.min(sr_f * 0.44)), true);
    let level_pre24_db = if p24b > p24a {
        median_f64(&curve[p24a..p24b])
    } else {
        -120.0
    };
    let level_post24_db = if q24b > q24a {
        median_f64(&curve[q24a..q24b])
    } else {
        -140.0
    };
    let jump_24k_db = level_pre24_db - level_post24_db;
    let brickwall_24k = slope_24k < -20.0
        && slope_22k > -12.0
        && slope_24k < slope_base * 2.0
        && jump_24k_db > 22.0;

    let (sk44a, sk44b) = freq_slice(freqs, 19800.0, Some(26200.0), true);
    let (sk48a, sk48b) = freq_slice(freqs, 22500.0, Some(28500.0), true);
    let (md44a, md44b) = freq_slice(freqs, 23800.0, Some(25800.0), true);
    let (md48a, md48b) = freq_slice(freqs, 26200.0, Some(28200.0), true);
    let (stpa, stpb) = freq_slice(freqs, 28500.0, Some(38500.0_f64.min(sr_f * 0.44)), true);

    let slope_skirt_44k = if sk44b > sk44a {
        grad_db_khz[sk44a..sk44b]
            .iter()
            .copied()
            .fold(f64::INFINITY, f64::min)
    } else {
        0.0
    };
    let slope_skirt_48k = if sk48b > sk48a {
        grad_db_khz[sk48a..sk48b]
            .iter()
            .copied()
            .fold(f64::INFINITY, f64::min)
    } else {
        0.0
    };
    let level_stopband_db = if stpb > stpa {
        median_f64(&curve[stpa..stpb])
    } else {
        level_after_db
    };
    let level_mid_44k_db = if md44b > md44a {
        median_f64(&curve[md44a..md44b])
    } else {
        level_stopband_db
    };
    let level_mid_48k_db = if md48b > md48a {
        median_f64(&curve[md48a..md48b])
    } else {
        level_stopband_db
    };
    let drop_mid_44k_db = level_before_db - level_mid_44k_db;
    let drop_mid_48k_db = level_pre24_db - level_mid_48k_db;
    let jump_stop_44k_db = level_before_db - level_stopband_db;
    let jump_stop_48k_db = level_pre24_db - level_stopband_db;

    let (ula, ulb) = freq_slice(freqs, 24500.0, Some(28000.0), true);
    let (uta, utb) = freq_slice(freqs, 34000.0, Some(42000.0_f64.min(sr_f * 0.44)), true);
    let (level_ultra_top_db, decay_ultra_24_40k_db) = if ulb > ula && utb > uta {
        let lo_db = median_f64(&curve[ula..ulb]);
        let top_db = median_f64(&curve[uta..utb]);
        (top_db, lo_db - top_db)
    } else {
        (-140.0, 0.0)
    };

    let clipped_skirt_44k = (ceiling_hz.is_some_and(|c| (21200.0..24350.0).contains(&c))
        && slope_skirt_44k < -10.0
        && slope_skirt_44k < slope_base * 2.2
        && drop_mid_44k_db > 25.0
        && jump_stop_44k_db > 29.5
        && drop_mid_44k_db >= jump_stop_44k_db * 0.68
        && decay_ultra_24_40k_db < 4.5
        && level_stopband_db < -60.0)
        || (ceiling_hz.is_some_and(|c| (21200.0..25000.0).contains(&c))
            && jump_db > 42.0
            && slope_skirt_44k < -20.0
            && decay_ultra_24_40k_db < 2.5
            && level_stopband_db < -60.0);

    let skirt_44k_brickwall = (slope_skirt_44k < -21.5
        && slope_skirt_44k < slope_base * 2.5
        && drop_mid_44k_db > 32.0
        && drop_mid_44k_db > jump_stop_44k_db * 0.38
        && jump_stop_44k_db > 40.0
        && level_stopband_db < -90.0)
        || clipped_skirt_44k;

    let skirt_48k_brickwall = slope_skirt_48k < -21.5
        && slope_skirt_48k < slope_base * 2.5
        && drop_mid_48k_db > 32.0
        && drop_mid_48k_db > jump_stop_48k_db * 0.38
        && jump_stop_48k_db > 40.0
        && level_stopband_db < -90.0;

    let is_brickwall = (worse_slope < -28.0
        && worse_slope < slope_base * 2.1
        && jump_db > 15.0
        && (level_after_db < -82.0 || jump_db > 36.0))
        || (jump_db > 21.0
            && level_after_db < -125.0
            && (level_mid_44k_db < -120.0
                || (drop_mid_44k_db > 21.0 && worse_slope.min(slope_skirt_44k) < -18.5)))
        || brickwall_24k
        || skirt_44k_brickwall
        || skirt_48k_brickwall;

    if is_brickwall {
        let mut reported_slope = worse_slope;
        let mut reported_jump = jump_db;
        if brickwall_24k {
            reported_jump = reported_jump.max(jump_24k_db);
        }
        if skirt_44k_brickwall {
            reported_slope = reported_slope.min(slope_skirt_44k);
            reported_jump = reported_jump.max(jump_stop_44k_db);
        }
        if skirt_48k_brickwall {
            reported_slope = reported_slope.min(slope_skirt_48k);
            reported_jump = reported_jump.max(jump_stop_48k_db);
        }
        return (
            HiresAssessment {
                morphology: HiresMorphology::NyquistBrickwall,
                nyquist_gradient_db_khz: reported_slope,
                ultrasonic_jump_db: reported_jump,
                mirror_correlation_22k: mirror_correlation,
                dsd_profile: None,
            },
            lab_out,
        );
    }

    // Stage 3: Spectral aliasing mirror around 22.05 kHz.
    if mirror_correlation > 0.82 && jump_db < 18.0 {
        return (
            HiresAssessment {
                morphology: HiresMorphology::AliasingMirror,
                nyquist_gradient_db_khz: worse_slope,
                ultrasonic_jump_db: jump_db,
                mirror_correlation_22k: mirror_correlation,
                dsd_profile: None,
            },
            lab_out,
        );
    }

    // Stage 4: Genuine analogue/acoustic roll-off (only if no prior cut-off).
    let (m14a, m14b) = freq_slice(freqs, 14000.0, Some(17000.0), true);
    let level_14_17k = if m14b > m14a {
        median_f64(&curve[m14a..m14b])
    } else {
        -120.0
    };
    let fall_14_17k_db = level_14_17k - level_after_db;
    let cutoff_previous = cutoff_hz.is_some_and(|c| c < 22050.0);

    let gentle_rolloff = worse_slope > -17.5
        && jump_db < 14.5
        && level_after_db > -124.0
        && fall_14_17k_db > 8.0;

    let multipole_analog_rolloff = worse_slope > -12.0
        && jump_db < 23.2
        && level_after_db > -122.0
        && fall_14_17k_db > 10.0
        && (level_14_17k - level_before_db) >= 1.5;

    let (upa, upb) = freq_slice(freqs, 25500.0, Some(27500.0), true);
    let (usa, usb) = freq_slice(freqs, 31000.0, Some(42000.0_f64.min(sr_f * 0.44)), true);
    let snr_ultra_pass_db = if upb > upa && usb > usa {
        median_f64(&curve[upa..upb]) - median_f64(&curve[usa..usb])
    } else {
        0.0
    };
    let rolloff_guard_v1_evaluable = mbb > mba && mab > maa && stpb > stpa;
    let rolloff_guard_v1 =
        rolloff_guard_v1_evaluable && rolloff_guard_v1_passes(level_stopband_db, jump_db);
    let ultrasonic_studio_rolloff = worse_slope > -12.0
        && slope_skirt_44k > -18.0
        && (2.0..21.0).contains(&drop_mid_44k_db)
        && snr_ultra_pass_db >= 20.0
        && (level_14_17k - level_before_db) >= 1.5
        && rolloff_guard_v1;

    let continuous_steep_rolloff = worse_slope > -23.0
        && slope_skirt_44k > -23.0
        && slope_skirt_48k > -23.0
        && jump_db < 40.0
        && level_after_db > -95.0
        && level_ultra_top_db > -105.0
        && decay_ultra_24_40k_db >= 7.5
        && (level_14_17k - level_before_db) >= 4.0;

    let rolloff_analog = !cutoff_previous
        && (gentle_rolloff
            || multipole_analog_rolloff
            || ultrasonic_studio_rolloff
            || continuous_steep_rolloff);

    let morphology = if rolloff_analog {
        HiresMorphology::GenuineAnalogRolloff
    } else {
        HiresMorphology::FullbandNormal
    };

    (
        HiresAssessment {
            morphology,
            nyquist_gradient_db_khz: worse_slope,
            ultrasonic_jump_db: jump_db,
            mirror_correlation_22k: mirror_correlation,
            dsd_profile: None,
        },
        lab_out,
    )
}

#[allow(clippy::too_many_arguments)]
#[inline]
fn unpack_batch8_band_power(
    batch_re: &[[f32; 8]],
    batch_im: &[[f32; 8]],
    unpack_tw: &[Complex32],
    half: usize,
    b_start: usize,
    b_end: usize,
    gain: f64,
    n_stft_frames: usize,
    f_idx: usize,
    out_mat: &mut [f64],
) {
    let n_band = b_end.saturating_sub(b_start);
    assert!(
        batch_re.len() >= half
            && batch_im.len() >= half
            && unpack_tw.len() > half
            && b_end <= half + 1
            && f_idx + 8 <= n_stft_frames
            && out_mat.len() >= n_band * n_stft_frames,
        "unpack_batch8_band_power buffer invariant violated"
    );

    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    if crate::fft::cpu_has_avx2_fma() {
        // SAFETY: all bounds asserted above; runtime `avx2` + `fma` verified.
        unsafe {
            unpack_batch8_band_power_avx2(
                batch_re,
                batch_im,
                unpack_tw,
                half,
                b_start,
                b_end,
                gain,
                n_stft_frames,
                f_idx,
                out_mat,
            );
        }
        return;
    }
    #[cfg(target_arch = "aarch64")]
    if crate::fft::cpu_has_neon() {
        // SAFETY: all bounds asserted above; runtime `neon` verified.
        unsafe {
            unpack_batch8_band_power_neon(
                batch_re,
                batch_im,
                unpack_tw,
                half,
                b_start,
                b_end,
                gain,
                n_stft_frames,
                f_idx,
                out_mat,
            );
        }
        return;
    }
    #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
    {
        // SAFETY: all bounds asserted above; `simd128` active.
        unsafe {
            unpack_batch8_band_power_wasm_simd128(
                batch_re,
                batch_im,
                unpack_tw,
                half,
                b_start,
                b_end,
                gain,
                n_stft_frames,
                f_idx,
                out_mat,
            );
        }
        return;
    }

    #[allow(unreachable_code)]
    for (j, bin) in (b_start..b_end).enumerate() {
        let dst = &mut out_mat[j * n_stft_frames + f_idx..j * n_stft_frames + f_idx + 8];
        if bin == 0 {
            for lane in 0..8 {
                let re = batch_re[0][lane] + batch_im[0][lane];
                dst[lane] = ((re * re).max(FLOOR_F32) as f64) / gain;
            }
        } else if bin == half {
            for lane in 0..8 {
                let re = batch_re[0][lane] - batch_im[0][lane];
                dst[lane] = ((re * re).max(FLOOR_F32) as f64) / gain;
            }
        } else {
            let zr_p = batch_re[bin];
            let zi_p = batch_im[bin];
            let zr_m = batch_re[half - bin];
            let zi_m = batch_im[half - bin];
            let tw = unpack_tw[bin];
            for lane in 0..8 {
                let even_r = 0.5_f32 * (zr_p[lane] + zr_m[lane]);
                let even_i = 0.5_f32 * (zi_p[lane] - zi_m[lane]);
                let odd_r = 0.5_f32 * (zi_p[lane] + zi_m[lane]);
                let odd_i = 0.5_f32 * (zr_m[lane] - zr_p[lane]);
                let out_r = even_r + (odd_r * tw.re - odd_i * tw.im);
                let out_i = even_i + (odd_r * tw.im + odd_i * tw.re);
                dst[lane] = ((out_r * out_r + out_i * out_i).max(FLOOR_F32) as f64) / gain;
            }
        }
    }
}

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
#[target_feature(enable = "avx2", enable = "fma")]
#[allow(clippy::too_many_arguments)]
unsafe fn unpack_batch8_band_power_avx2(
    batch_re: &[[f32; 8]],
    batch_im: &[[f32; 8]],
    unpack_tw: &[Complex32],
    half: usize,
    b_start: usize,
    b_end: usize,
    gain: f64,
    n_stft_frames: usize,
    f_idx: usize,
    out_mat: &mut [f64],
) {
    #[cfg(target_arch = "x86")]
    use std::arch::x86::*;
    #[cfg(target_arch = "x86_64")]
    use std::arch::x86_64::*;

    let re_ptr = batch_re.as_ptr() as *const f32;
    let im_ptr = batch_im.as_ptr() as *const f32;
    let out_ptr = out_mat.as_mut_ptr();
    let half_v = _mm256_set1_ps(0.5_f32);
    let floor_v = _mm256_set1_ps(FLOOR_F32);
    let gain_v = _mm256_set1_pd(gain);

    for (j, bin) in (b_start..b_end).enumerate() {
        let p_vec = if bin == 0 {
            let re = _mm256_add_ps(_mm256_loadu_ps(re_ptr), _mm256_loadu_ps(im_ptr));
            _mm256_max_ps(_mm256_mul_ps(re, re), floor_v)
        } else if bin == half {
            let re = _mm256_sub_ps(_mm256_loadu_ps(re_ptr), _mm256_loadu_ps(im_ptr));
            _mm256_max_ps(_mm256_mul_ps(re, re), floor_v)
        } else {
            let zr_p = _mm256_loadu_ps(re_ptr.add(bin * 8));
            let zi_p = _mm256_loadu_ps(im_ptr.add(bin * 8));
            let zr_m = _mm256_loadu_ps(re_ptr.add((half - bin) * 8));
            let zi_m = _mm256_loadu_ps(im_ptr.add((half - bin) * 8));
            let even_r = _mm256_mul_ps(half_v, _mm256_add_ps(zr_p, zr_m));
            let even_i = _mm256_mul_ps(half_v, _mm256_sub_ps(zi_p, zi_m));
            let odd_r = _mm256_mul_ps(half_v, _mm256_add_ps(zi_p, zi_m));
            let odd_i = _mm256_mul_ps(half_v, _mm256_sub_ps(zr_m, zr_p));
            let tw = *unpack_tw.get_unchecked(bin);
            let tr = _mm256_set1_ps(tw.re);
            let ti = _mm256_set1_ps(tw.im);
            let tw_r = _mm256_fmsub_ps(odd_r, tr, _mm256_mul_ps(odd_i, ti));
            let tw_i = _mm256_fmadd_ps(odd_r, ti, _mm256_mul_ps(odd_i, tr));
            let out_r = _mm256_add_ps(even_r, tw_r);
            let out_i = _mm256_add_ps(even_i, tw_i);
            _mm256_max_ps(
                _mm256_add_ps(_mm256_mul_ps(out_r, out_r), _mm256_mul_ps(out_i, out_i)),
                floor_v,
            )
        };
        let d_lo = _mm256_div_pd(_mm256_cvtps_pd(_mm256_castps256_ps128(p_vec)), gain_v);
        let d_hi = _mm256_div_pd(_mm256_cvtps_pd(_mm256_extractf128_ps(p_vec, 1)), gain_v);
        let row_ptr = out_ptr.add(j * n_stft_frames + f_idx);
        _mm256_storeu_pd(row_ptr, d_lo);
        _mm256_storeu_pd(row_ptr.add(4), d_hi);
    }
}

#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "neon")]
#[allow(clippy::too_many_arguments)]
unsafe fn unpack_batch8_band_power_neon(
    batch_re: &[[f32; 8]],
    batch_im: &[[f32; 8]],
    unpack_tw: &[Complex32],
    half: usize,
    b_start: usize,
    b_end: usize,
    gain: f64,
    n_stft_frames: usize,
    f_idx: usize,
    out_mat: &mut [f64],
) {
    use std::arch::aarch64::*;

    let re_ptr = batch_re.as_ptr() as *const f32;
    let im_ptr = batch_im.as_ptr() as *const f32;
    let out_ptr = out_mat.as_mut_ptr();
    let half_v = vdupq_n_f32(0.5_f32);
    let floor_v = vdupq_n_f32(FLOOR_F32);
    let gain_v = vdupq_n_f64(gain);

    for (j, bin) in (b_start..b_end).enumerate() {
        let row_ptr = out_ptr.add(j * n_stft_frames + f_idx);
        for h in [0usize, 4usize] {
            let p_vec = if bin == 0 {
                let re = vaddq_f32(vld1q_f32(re_ptr.add(h)), vld1q_f32(im_ptr.add(h)));
                vmaxq_f32(vmulq_f32(re, re), floor_v)
            } else if bin == half {
                let re = vsubq_f32(vld1q_f32(re_ptr.add(h)), vld1q_f32(im_ptr.add(h)));
                vmaxq_f32(vmulq_f32(re, re), floor_v)
            } else {
                let zr_p = vld1q_f32(re_ptr.add(bin * 8 + h));
                let zi_p = vld1q_f32(im_ptr.add(bin * 8 + h));
                let zr_m = vld1q_f32(re_ptr.add((half - bin) * 8 + h));
                let zi_m = vld1q_f32(im_ptr.add((half - bin) * 8 + h));
                let even_r = vmulq_f32(half_v, vaddq_f32(zr_p, zr_m));
                let even_i = vmulq_f32(half_v, vsubq_f32(zi_p, zi_m));
                let odd_r = vmulq_f32(half_v, vaddq_f32(zi_p, zi_m));
                let odd_i = vmulq_f32(half_v, vsubq_f32(zr_m, zr_p));
                let tw = *unpack_tw.get_unchecked(bin);
                let tr = vdupq_n_f32(tw.re);
                let ti = vdupq_n_f32(tw.im);
                let tw_r = vfmsq_f32(vmulq_f32(odd_r, tr), odd_i, ti);
                let tw_i = vfmaq_f32(vmulq_f32(odd_i, tr), odd_r, ti);
                let out_r = vaddq_f32(even_r, tw_r);
                let out_i = vaddq_f32(even_i, tw_i);
                vmaxq_f32(
                    vaddq_f32(vmulq_f32(out_r, out_r), vmulq_f32(out_i, out_i)),
                    floor_v,
                )
            };
            let d0 = vdivq_f64(vcvt_f64_f32(vget_low_f32(p_vec)), gain_v);
            let d1 = vdivq_f64(vcvt_high_f64_f32(p_vec), gain_v);
            vst1q_f64(row_ptr.add(h), d0);
            vst1q_f64(row_ptr.add(h + 2), d1);
        }
    }
}

#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
#[allow(clippy::too_many_arguments)]
unsafe fn unpack_batch8_band_power_wasm_simd128(
    batch_re: &[[f32; 8]],
    batch_im: &[[f32; 8]],
    unpack_tw: &[Complex32],
    half: usize,
    b_start: usize,
    b_end: usize,
    gain: f64,
    n_stft_frames: usize,
    f_idx: usize,
    out_mat: &mut [f64],
) {
    use core::arch::wasm32::*;

    let re_ptr = batch_re.as_ptr() as *const v128;
    let im_ptr = batch_im.as_ptr() as *const v128;
    let out_ptr = out_mat.as_mut_ptr();
    let half_v = f32x4_splat(0.5_f32);
    let floor_v = f32x4_splat(FLOOR_F32);
    let gain_v = f64x2_splat(gain);

    for (j, bin) in (b_start..b_end).enumerate() {
        let row_ptr = out_ptr.add(j * n_stft_frames + f_idx);
        for h in 0..2usize {
            let p_vec = if bin == 0 {
                let re = f32x4_add(v128_load(re_ptr.add(h)), v128_load(im_ptr.add(h)));
                f32x4_pmax(floor_v, f32x4_mul(re, re))
            } else if bin == half {
                let re = f32x4_sub(v128_load(re_ptr.add(h)), v128_load(im_ptr.add(h)));
                f32x4_pmax(floor_v, f32x4_mul(re, re))
            } else {
                let zr_p = v128_load(re_ptr.add(bin * 2 + h));
                let zi_p = v128_load(im_ptr.add(bin * 2 + h));
                let zr_m = v128_load(re_ptr.add((half - bin) * 2 + h));
                let zi_m = v128_load(im_ptr.add((half - bin) * 2 + h));
                let even_r = f32x4_mul(half_v, f32x4_add(zr_p, zr_m));
                let even_i = f32x4_mul(half_v, f32x4_sub(zi_p, zi_m));
                let odd_r = f32x4_mul(half_v, f32x4_add(zi_p, zi_m));
                let odd_i = f32x4_mul(half_v, f32x4_sub(zr_m, zr_p));
                let tw = *unpack_tw.get_unchecked(bin);
                let tr = f32x4_splat(tw.re);
                let ti = f32x4_splat(tw.im);
                let tw_r = f32x4_sub(f32x4_mul(odd_r, tr), f32x4_mul(odd_i, ti));
                let tw_i = f32x4_add(f32x4_mul(odd_r, ti), f32x4_mul(odd_i, tr));
                let out_r = f32x4_add(even_r, tw_r);
                let out_i = f32x4_add(even_i, tw_i);
                f32x4_pmax(
                    floor_v,
                    f32x4_add(f32x4_mul(out_r, out_r), f32x4_mul(out_i, out_i)),
                )
            };
            let d0 = f64x2_div(f64x2_promote_low_f32x4(p_vec), gain_v);
            let d1 = f64x2_div(
                f64x2_promote_low_f32x4(i32x4_shuffle::<2, 3, 0, 1>(p_vec, p_vec)),
                gain_v,
            );
            v128_store(row_ptr.add(h * 4) as *mut v128, d0);
            v128_store(row_ptr.add(h * 4 + 2) as *mut v128, d1);
        }
    }
}

fn symmetric_median_f64(values: &mut [f64]) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    if values.iter().any(|v| !v.is_finite()) {
        return f64::NAN;
    }
    values.sort_by(f64::total_cmp);
    let n = values.len();
    if n % 2 == 1 {
        values[n / 2]
    } else {
        0.5 * (values[n / 2 - 1] + values[n / 2])
    }
}

/// Audits one quiet non-silent block (`RMS` in `[-92, -40] dBFS`) of a >16-bit
/// <=48 kHz container using symmetric per-channel per-bin 10th percentile across
/// STFT frames and strict majority consensus across active channels.
pub fn analyze_quiet_24bit_floor(
    quiet_audio_interleaved: &[f32],
    channels: usize,
    samplerate: u32,
    is_stationary: bool,
) -> Map<String, Value> {
    analyze_quiet_24bit_floor_channels(
        quiet_audio_interleaved,
        channels,
        samplerate,
        is_stationary,
        None,
    )
}

pub(crate) fn analyze_quiet_24bit_floor_channels(
    quiet_audio_interleaved: &[f32],
    channels: usize,
    samplerate: u32,
    is_stationary: bool,
    active_channels: Option<&[usize]>,
) -> Map<String, Value> {
    let mut neutral = Map::new();
    neutral.insert("noise_shaped_16_in_24".into(), json!(false));
    neutral.insert("quiet_hf_slope_db".into(), json!(0.0));
    neutral.insert("quiet_hf_flatness".into(), json!(0.0));
    neutral.insert("quiet_hf_floor_dbfs".into(), Value::Null);

    if !(41000..=48000).contains(&samplerate) || channels == 0 {
        return neutral;
    }
    let active_chs: Vec<usize> = match active_channels {
        Some(chs) => {
            let mut valid = Vec::with_capacity(chs.len());
            for &ch in chs {
                if ch < channels && !valid.contains(&ch) {
                    valid.push(ch);
                }
            }
            valid
        }
        None => (0..channels).collect(),
    };
    if active_chs.is_empty() {
        return neutral;
    }

    let n_frames_audio = quiet_audio_interleaved.len() / channels;
    let nperseg = 4096usize;
    let hop = 512usize;
    if n_frames_audio < nperseg + hop * 7 {
        return neutral;
    }

    let window = periodic_hann_f32(nperseg);
    let sum_w: f64 = window.iter().map(|&w| w as f64).sum();
    let scale = (1.0 / sum_w) as f32;
    let scaled_window: Vec<f32> = window.iter().map(|&w| w * scale).collect();
    let gain = white_noise_gain(nperseg, &window);
    if !gain.is_finite() || gain <= 0.0 {
        return neutral;
    }

    let n_bins = nperseg / 2 + 1;
    let freqs: Vec<f64> = (0..n_bins)
        .map(|k| (k as f64) * (samplerate as f64) / (nperseg as f64))
        .collect();
    let (m0, m1) = freq_slice(&freqs, 8000.0, Some(12000.0), true);
    let (h0, h1) = freq_slice(
        &freqs,
        19000.0,
        Some(21500.0_f64.min((samplerate as f64) * 0.488)),
        true,
    );
    if m1 <= m0 || h1 <= h0 {
        return neutral;
    }

    let n_stft_frames = (n_frames_audio - nperseg) / hop + 1;
    if n_stft_frames < 8 {
        return neutral;
    }
    let used_frames = (n_stft_frames - 1) * hop + nperseg;

    let r2c = cached_rfft_plan(nperseg);
    let mut fft_in = vec![0.0_f32; nperseg];
    let mut fft_out = vec![Complex32::default(); n_bins];
    let mut fft_scratch = r2c.make_scratch();

    let n_mid = m1 - m0;
    let n_hi = h1 - h0;
    let mut mid_mat = vec![0.0_f64; n_mid * n_stft_frames];
    let mut hi_mat = vec![0.0_f64; n_hi * n_stft_frames];
    let mut mid_vals = Vec::with_capacity(n_mid);
    let mut hi_vals = Vec::with_capacity(n_hi);

    let kernel_half_opt = if n_stft_frames >= 8 {
        r2c.kernel_radix2()
    } else {
        None
    };
    let half = nperseg / 2;
    let radix2_half_opt = kernel_half_opt.map(|kh| cached_radix2_plan(kh.len()));
    let unpack_tw = r2c.unpack_tw();
    let mut batch_re = if radix2_half_opt.is_some() {
        vec![[0.0_f32; 8]; half]
    } else {
        Vec::new()
    };
    let mut batch_im = if radix2_half_opt.is_some() {
        vec![[0.0_f32; 8]; half]
    } else {
        Vec::new()
    };

    let inv_exp1_p10 = 1.0 / (-(0.9_f64.ln()));
    let mut ch_hi_dbs = Vec::with_capacity(active_chs.len());
    let mut ch_slope_dbs = Vec::with_capacity(active_chs.len());
    let mut ch_flatnesses = Vec::with_capacity(active_chs.len());
    let mut detected_count = 0usize;

    for &ch in &active_chs {
        // Validate strictly the samples consumed by this active channel (0..used_frames).
        // Non-finite samples in excluded channels never taint this estimator; a non-finite
        // sample in any required active channel causes explicit abstention without reducing quorum.
        let ch_finite = if channels == 1 {
            quiet_audio_interleaved[..used_frames]
                .iter()
                .all(|v| v.is_finite())
        } else {
            (0..used_frames).all(|frame| quiet_audio_interleaved[frame * channels + ch].is_finite())
        };
        if !ch_finite {
            return neutral;
        }
        let mut f_idx = 0usize;
        if let Some(radix2_half) = radix2_half_opt.as_ref() {
            while f_idx + 8 <= n_stft_frames {
                for lane in 0..8usize {
                    let base = (f_idx + lane) * hop;
                    if channels == 1 {
                        let sig_s = &quiet_audio_interleaved[base..base + nperseg];
                        for k in 0..half {
                            batch_re[k][lane] = sig_s[2 * k] * scaled_window[2 * k];
                            batch_im[k][lane] = sig_s[2 * k + 1] * scaled_window[2 * k + 1];
                        }
                    } else {
                        for k in 0..half {
                            let idx0 = (base + 2 * k) * channels + ch;
                            let idx1 = idx0 + channels;
                            batch_re[k][lane] =
                                quiet_audio_interleaved[idx0] * scaled_window[2 * k];
                            batch_im[k][lane] =
                                quiet_audio_interleaved[idx1] * scaled_window[2 * k + 1];
                        }
                    }
                }

                radix2_half.process_batch8_fwd_fma(&mut batch_re, &mut batch_im);

                unpack_batch8_band_power(
                    &batch_re,
                    &batch_im,
                    unpack_tw,
                    half,
                    m0,
                    m1,
                    gain,
                    n_stft_frames,
                    f_idx,
                    &mut mid_mat,
                );
                unpack_batch8_band_power(
                    &batch_re,
                    &batch_im,
                    unpack_tw,
                    half,
                    h0,
                    h1,
                    gain,
                    n_stft_frames,
                    f_idx,
                    &mut hi_mat,
                );

                f_idx += 8;
            }
        }

        while f_idx < n_stft_frames {
            let base = f_idx * hop;
            if channels == 1 {
                let sig_s = &quiet_audio_interleaved[base..base + nperseg];
                for k in 0..nperseg {
                    fft_in[k] = sig_s[k] * scaled_window[k];
                }
            } else {
                for k in 0..nperseg {
                    fft_in[k] =
                        quiet_audio_interleaved[(base + k) * channels + ch] * scaled_window[k];
                }
            }
            r2c.process(&fft_in, &mut fft_out, &mut fft_scratch);
            for (j, bin) in (m0..m1).enumerate() {
                let c = fft_out[bin];
                let p = (c.re * c.re + c.im * c.im).max(FLOOR_F32) as f64 / gain;
                mid_mat[j * n_stft_frames + f_idx] = p;
            }
            for (j, bin) in (h0..h1).enumerate() {
                let c = fft_out[bin];
                let p = (c.re * c.re + c.im * c.im).max(FLOOR_F32) as f64 / gain;
                hi_mat[j * n_stft_frames + f_idx] = p;
            }
            f_idx += 1;
        }

        mid_vals.clear();
        for col in mid_mat.chunks_exact_mut(n_stft_frames) {
            mid_vals.push((percentile_in_place(col, 10.0) * inv_exp1_p10).max(FLOOR_F64));
        }
        hi_vals.clear();
        for col in hi_mat.chunks_exact_mut(n_stft_frames) {
            hi_vals.push((percentile_in_place(col, 10.0) * inv_exp1_p10).max(FLOOR_F64));
        }

        let hi_mean_log = hi_vals.iter().map(|&v| v.ln()).sum::<f64>() / (hi_vals.len() as f64);
        let hi_mean = hi_vals.iter().sum::<f64>() / (hi_vals.len() as f64);
        let mid_db = 10.0 * percentile_in_place(&mut mid_vals, 50.0).max(FLOOR_F64).log10();
        let hi_db = 10.0 * percentile_in_place(&mut hi_vals, 50.0).max(FLOOR_F64).log10();
        let slope_db = hi_db - mid_db;
        let flatness = if hi_mean.is_finite() && hi_mean > 0.0 {
            hi_mean_log.exp() / hi_mean
        } else {
            f64::NAN
        };

        if slope_db.is_finite() && flatness.is_finite() && hi_db.is_finite() {
            ch_hi_dbs.push(hi_db);
            ch_slope_dbs.push(slope_db);
            ch_flatnesses.push(flatness);
            if !is_stationary && slope_db >= 3.5 && flatness >= 0.90 && hi_db >= -96.0 {
                detected_count += 1;
            }
        }
    }

    if ch_hi_dbs.is_empty() {
        return neutral;
    }

    let n_active = active_chs.len();
    let detected = detected_count * 2 > n_active;
    let slope_db = symmetric_median_f64(&mut ch_slope_dbs);
    let flatness = symmetric_median_f64(&mut ch_flatnesses);
    let hi_db = symmetric_median_f64(&mut ch_hi_dbs);

    let mut out = Map::new();
    out.insert("noise_shaped_16_in_24".into(), json!(detected));
    out.insert("quiet_hf_slope_db".into(), json!(round_half_even(slope_db, 2)));
    out.insert("quiet_hf_flatness".into(), json!(round_half_even(flatness, 4)));
    out.insert("quiet_hf_floor_dbfs".into(), json!(round_half_even(hi_db, 2)));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn convolve_uniform_same_and_gradient_match_numpy() {
        let a = [1.0, 0.0, 0.0, 0.0, 0.0, 0.0];
        let c4 = convolve_uniform_same(&a, 4);
        assert!((c4[0] - 0.25).abs() < 1e-6);
        assert!((c4[1] - 0.25).abs() < 1e-6);
        assert!((c4[2] - 0.25).abs() < 1e-6);
        assert_eq!(c4[3], 0.0);

        let g = gradient_uniform(&[10.0, 12.0, 18.0, 15.0], 2.0);
        assert_eq!(g, vec![1.0, 2.0, 0.75, -1.5]);
    }

    #[test]
    fn hires_detects_direct_dsd_ramp_before_brickwall() {
        let n = 2049;
        let sr = 96000u32;
        let freqs: Vec<f64> = (0..n).map(|k| (k as f64) * 48000.0 / 2048.0).collect();
        let spec: Vec<f64> = freqs
            .iter()
            .map(|&f| {
                if f <= 20000.0 {
                    -60.0
                } else if f <= 24000.0 {
                    -75.0
                } else {
                    -75.0 + (f - 24000.0) * (25.0 / 16000.0)
                }
            })
            .collect();
        let res = assess_hires_authenticity(&freqs, &spec, sr, None, Some(48000.0));
        assert_eq!(res.morphology, HiresMorphology::DsdTransfer);
        assert_eq!(res.dsd_profile, Some(DsdProfile::Direct24_40k));
    }

    #[test]
    fn assess_hires_authenticity_handles_boundary_lengths() {
        for &len in &[0usize, 1, 3, 7, 8, 15, 17] {
            let freqs: Vec<f64> = (0..len).map(|k| (k as f64) * 1000.0).collect();
            let spec = vec![-60.0_f64; len];
            let res = assess_hires_authenticity(&freqs, &spec, 96000, None, None);
            let expected = if len < 8 {
                HiresMorphology::NotApplicable
            } else {
                HiresMorphology::FullbandNormal
            };
            assert_eq!(res.morphology, expected, "len={len}");
        }
    }

    #[test]
    fn analyze_quiet_24bit_floor_handles_boundaries_mono_and_stereo_batch8() {
        // Hostile / short lengths must safely return neutral map.
        for &len in &[0usize, 1, 3, 7, 8, 15, 17, 4095] {
            let short = vec![0.001_f32; len * 2];
            let res = analyze_quiet_24bit_floor(&short, 2, 44100, false);
            assert_eq!(res["noise_shaped_16_in_24"], false);
            assert_eq!(res["quiet_hf_floor_dbfs"], Value::Null);
        }

        // Deterministic PRNG noise floor in mono & stereo:
        // flat broadband (-75 dBFS) must stay false; high-pass noise-shaped (+14 dB tilt > 18 kHz) must trigger true.
        let sr = 44100u32;
        let n_frames = 4096 + 512 * 403; // 404 STFT frames -> exercises 50 batch8 iterations + 4 tail frames
        let mut state = 0x9E37_79B9_7F4A_7C15_u64;
        let mut next_f32 = || -> f32 {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            let u = ((state >> 40) as f32) / ((1u32 << 24) as f32);
            u * 2.0 - 1.0
        };

        let mut flat_mono = Vec::with_capacity(n_frames);
        let mut p1 = 0.0_f32;
        let mut p2 = 0.0_f32;
        let mut shaped_stereo = Vec::with_capacity(n_frames * 2);
        for _ in 0..n_frames {
            let w = next_f32() * 1e-4_f32;
            flat_mono.push(w);
            // 2nd-order noise shaping (1 - z^-1)^2 creates a steep >3.5 dB ultrasonic rise.
            let hp = (w - 2.0_f32 * p1 + p2) * 2.5_f32;
            p2 = p1;
            p1 = w;
            shaped_stereo.push(hp);
            shaped_stereo.push(hp);
        }

        let res_flat = analyze_quiet_24bit_floor(&flat_mono, 1, sr, false);
        assert_eq!(res_flat["noise_shaped_16_in_24"], false, "{res_flat:?}");
        assert!(
            res_flat["quiet_hf_flatness"].as_f64().unwrap() > 0.75,
            "flatness too low: {res_flat:?}"
        );

        let res_shaped = analyze_quiet_24bit_floor(&shaped_stereo, 2, sr, false);
        assert_eq!(res_shaped["noise_shaped_16_in_24"], true, "{res_shaped:?}");
        assert!(res_shaped["quiet_hf_slope_db"].as_f64().unwrap() >= 3.5);

        // Verify exact scalar-vs-batch8 equivalence against RealFftPlan reference.
        let nperseg = 4096usize;
        let hop = 512usize;
        let window = periodic_hann_f32(nperseg);
        let sum_w: f64 = window.iter().map(|&w| w as f64).sum();
        let scale = (1.0 / sum_w) as f32;
        let scaled_window: Vec<f32> = window.iter().map(|&w| w * scale).collect();
        let gain = white_noise_gain(nperseg, &window);
        let n_bins = nperseg / 2 + 1;
        let freqs: Vec<f64> = (0..n_bins)
            .map(|k| (k as f64) * (sr as f64) / (nperseg as f64))
            .collect();
        let (m0, m1) = freq_slice(&freqs, 8000.0, Some(12000.0), true);
        let (h0, h1) = freq_slice(&freqs, 19000.0, Some(21500.0_f64.min((sr as f64) * 0.488)), true);
        let n_stft_frames = (n_frames - nperseg) / hop + 1;
        let r2c = crate::fft::RealFftPlan::new(nperseg);
        let mut fft_in = vec![0.0_f32; nperseg];
        let mut fft_out = vec![Complex32::default(); n_bins];
        let mut fft_sc = r2c.make_scratch();
        let mut mid_cols = vec![vec![0.0_f64; n_stft_frames]; m1 - m0];
        let mut hi_cols = vec![vec![0.0_f64; n_stft_frames]; h1 - h0];
        for f_idx in 0..n_stft_frames {
            let base = f_idx * hop;
            for k in 0..nperseg {
                fft_in[k] = shaped_stereo[(base + k) * 2] * scaled_window[k];
            }
            r2c.process(&fft_in, &mut fft_out, &mut fft_sc);
            for (j, bin) in (m0..m1).enumerate() {
                let c = fft_out[bin];
                mid_cols[j][f_idx] = (c.re * c.re + c.im * c.im).max(FLOOR_F32) as f64 / gain;
            }
            for (j, bin) in (h0..h1).enumerate() {
                let c = fft_out[bin];
                hi_cols[j][f_idx] = (c.re * c.re + c.im * c.im).max(FLOOR_F32) as f64 / gain;
            }
        }
        let inv_exp1_p10 = 1.0 / (-(0.9_f64.ln()));
        let mid_vals: Vec<f64> = mid_cols
            .iter()
            .map(|c| (percentile_linear(c, 10.0) * inv_exp1_p10).max(FLOOR_F64))
            .collect();
        let hi_vals: Vec<f64> = hi_cols
            .iter()
            .map(|c| (percentile_linear(c, 10.0) * inv_exp1_p10).max(FLOOR_F64))
            .collect();
        let ref_mid_db = 10.0 * median_f64(&mid_vals).max(FLOOR_F64).log10();
        let ref_hi_db = 10.0 * median_f64(&hi_vals).max(FLOOR_F64).log10();
        let ref_slope = round_half_even(ref_hi_db - ref_mid_db, 2);
        let ref_hi_round = round_half_even(ref_hi_db, 2);
        assert!(
            (res_shaped["quiet_hf_slope_db"].as_f64().unwrap() - ref_slope).abs() <= 0.01,
            "slope drift vs scalar: got={}, ref={ref_slope}",
            res_shaped["quiet_hf_slope_db"]
        );
        assert!(
            (res_shaped["quiet_hf_floor_dbfs"].as_f64().unwrap() - ref_hi_round).abs() <= 0.01,
            "floor drift vs scalar: got={}, ref={ref_hi_round}",
            res_shaped["quiet_hf_floor_dbfs"]
        );
    }

    #[test]
    fn analyze_quiet_24bit_floor_is_lr_swap_invariant_and_requires_consensus() {
        let sr = 44100u32;
        let n_frames = 4096 + 512 * 120;
        let mut state = 0xD1B5_4A32_D192_ED03_u64;
        let mut next_f32 = || -> f32 {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            let u = ((state >> 40) as f32) / ((1u32 << 24) as f32);
            u * 2.0 - 1.0
        };

        // 1. Asymmetric single-channel shaped noise + flat quieter channel:
        //    both L/R orders must match bit-for-bit and return false (2/2 consensus).
        let mut p1 = 0.0_f32;
        let mut p2 = 0.0_f32;
        let mut asym_lr = Vec::with_capacity(n_frames * 2);
        let mut asym_rl = Vec::with_capacity(n_frames * 2);
        for _ in 0..n_frames {
            let w1 = next_f32() * 1.4e-4_f32;
            let hp = (w1 - 2.0_f32 * p1 + p2) * 2.5_f32;
            p2 = p1;
            p1 = w1;
            let flat_low = next_f32() * 4.0e-5_f32;
            asym_lr.push(hp);
            asym_lr.push(flat_low);
            asym_rl.push(flat_low);
            asym_rl.push(hp);
        }
        let res_asym_lr = analyze_quiet_24bit_floor(&asym_lr, 2, sr, false);
        let res_asym_rl = analyze_quiet_24bit_floor(&asym_rl, 2, sr, false);
        assert_eq!(res_asym_lr, res_asym_rl, "L/R swap mismatch on asymmetric floor");
        assert_eq!(res_asym_lr["noise_shaped_16_in_24"], false);

        // 2. Both channels shaped with distinct amplitudes:
        //    both L/R orders must match bit-for-bit and return true.
        let mut q1 = 0.0_f32;
        let mut q2 = 0.0_f32;
        let mut r1 = 0.0_f32;
        let mut r2 = 0.0_f32;
        let mut dual_lr = Vec::with_capacity(n_frames * 2);
        let mut dual_rl = Vec::with_capacity(n_frames * 2);
        let mut mc4_a = Vec::with_capacity(n_frames * 4);
        for _ in 0..n_frames {
            let wa = next_f32() * 1.4e-4_f32;
            let hpa = (wa - 2.0_f32 * q1 + q2) * 2.5_f32;
            q2 = q1;
            q1 = wa;
            let wb = next_f32() * 1.0e-4_f32;
            let hpb = (wb - 2.0_f32 * r1 + r2) * 2.2_f32;
            r2 = r1;
            r1 = wb;
            dual_lr.push(hpa);
            dual_lr.push(hpb);
            dual_rl.push(hpb);
            dual_rl.push(hpa);
            mc4_a.push(hpa);
            mc4_a.push(hpb);
            mc4_a.push(0.0);
            mc4_a.push(0.0);
        }
        let res_dual_lr = analyze_quiet_24bit_floor(&dual_lr, 2, sr, false);
        let res_dual_rl = analyze_quiet_24bit_floor(&dual_rl, 2, sr, false);
        assert_eq!(res_dual_lr, res_dual_rl, "L/R swap mismatch on dual-shaped floor");
        assert_eq!(res_dual_lr["noise_shaped_16_in_24"], true);

        let res_mc_01 = analyze_quiet_24bit_floor_channels(&mc4_a, 4, sr, false, Some(&[0, 1]));
        let res_mc_10 = analyze_quiet_24bit_floor_channels(&mc4_a, 4, sr, false, Some(&[1, 0]));
        assert_eq!(res_mc_01, res_mc_10);
        assert_eq!(res_mc_01, res_dual_lr);
    }

    #[cfg(feature = "lab-telemetry")]
    #[test]
    fn lab_dsd_captures_raw_profile_before_jump_mask_and_handles_non_finite() {
        let freqs: Vec<f64> = (0..1024).map(|k| (k as f64) * 48000.0 / 1024.0).collect();
        // Rising DSD-like ramp in 24-40 kHz with jump_db >= 25.0 (high 18-20.8k relative to 23.5-36k).
        // Transition by 22.0 kHz so 1 kHz smoothing does not bleed into 24-40 kHz.
        let spec_masked: Vec<f64> = freqs
            .iter()
            .map(|&f| {
                if f <= 21200.0 {
                    -20.0
                } else if (24000.0..=40000.0).contains(&f) {
                    -95.0 + ((f - 24000.0) / 16000.0) * 35.0
                } else {
                    -95.0
                }
            })
            .collect();
        let (hires, lab) =
            assess_hires_authenticity_with_lab(&freqs, &spec_masked, 96000, None, None);
        assert_ne!(hires.morphology, HiresMorphology::DsdTransfer);
        assert_eq!(lab.dsd_raw_profile, Some("direct_24_40k"));
        assert!(lab.dsd_masked_by_jump);
        assert_eq!(lab.dsd_state, "negative");
        assert!(lab.hires_raw_jump_db.unwrap() >= 25.0);

        let mut spec_nan = spec_masked.clone();
        spec_nan[100] = f64::NAN;
        let (_, lab_nan) =
            assess_hires_authenticity_with_lab(&freqs, &spec_nan, 96000, None, None);
        assert_eq!(lab_nan.dsd_state, "invalid");
        assert!(lab_nan.dsd_raw_slope_db_khz.is_none());
        assert!(lab_nan.non_finite_count >= 1);
    }

    #[test]
    fn rolloff_guard_v1_boundaries_and_non_finite_fail_closed() {
        // Exact inclusive boundaries pass.
        assert!(rolloff_guard_v1_passes(-115.0, 30.0));
        assert!(rolloff_guard_v1_passes(-85.06, 18.01));
        assert!(rolloff_guard_v1_passes(-114.9999, 29.9999));

        // Values just beyond either threshold are vetoed.
        assert!(!rolloff_guard_v1_passes(-115.0001, 30.0));
        assert!(!rolloff_guard_v1_passes(-115.0, 30.0001));
        assert!(!rolloff_guard_v1_passes(-165.0, 65.0));

        // Non-finite inputs fail closed.
        assert!(!rolloff_guard_v1_passes(f64::NAN, 18.0));
        assert!(!rolloff_guard_v1_passes(-85.0, f64::NAN));
        assert!(!rolloff_guard_v1_passes(f64::NAN, f64::NAN));
        assert!(!rolloff_guard_v1_passes(f64::NEG_INFINITY, 18.0));
        assert!(!rolloff_guard_v1_passes(f64::INFINITY, 18.0));
        assert!(!rolloff_guard_v1_passes(-85.0, f64::INFINITY));
        assert!(!rolloff_guard_v1_passes(-85.0, f64::NEG_INFINITY));
    }

    #[test]
    fn rolloff_guard_v1_scoped_strictly_to_ultrasonic_studio_rolloff() {
        let freqs: Vec<f64> = (0..=2048).map(|k| (k as f64) * 96000.0 / 4096.0).collect();

        // Helper building a smooth piecewise-linear spectrum (dBFS) that satisfies all
        // original `ultrasonic_studio_rolloff` conditions while varying stopband level
        // and passband-to-ultrasonic jump.
        let make_u_spectrum = |stopband_db: f64, lvl_26k_db: f64| -> Vec<f64> {
            freqs
                .iter()
                .map(|&f| {
                    if f <= 17000.0 {
                        -48.0
                    } else if f <= 20800.0 {
                        // Gentle 4 dB decline into 18-20.8 kHz (level_14_17k - level_before >= 1.5).
                        -48.0 - 4.0 * ((f - 17000.0) / 3800.0)
                    } else if f <= 24800.0 {
                        // Wide Kaiser-like skirt: ~-5 dB/kHz (worse_slope > -12, slope_skirt_44k > -18,
                        // drop_mid_44k in [2, 21) dB).
                        -52.0 - 15.0 * ((f - 20800.0) / 4000.0)
                    } else if f <= 27500.0 {
                        // 25.5-27.5 kHz ultrasonic shoulder so snr_ultra_pass_db >= 20 dB.
                        let t = (f - 24800.0) / 2700.0;
                        -67.0 + t * (lvl_26k_db - (-67.0))
                    } else if f <= 29000.0 {
                        let t = (f - 27500.0) / 1500.0;
                        lvl_26k_db + t * (stopband_db - lvl_26k_db)
                    } else {
                        stopband_db
                    }
                })
                .collect()
        };

        // 1. Wide-skirt Kaiser12-like silent upscale: S ~ -160 dBFS, J ~ 108 dB.
        //    Previously accepted via `ultrasonic_studio_rolloff`; V1 must veto it.
        let spec_kaiser = make_u_spectrum(-160.0, -72.0);
        let res_kaiser = assess_hires_authenticity(&freqs, &spec_kaiser, 96000, None, Some(21500.0));
        assert_ne!(
            res_kaiser.morphology,
            HiresMorphology::GenuineAnalogRolloff,
            "V1 must veto wide-skirt silent upscale with S=-160 dBFS: {res_kaiser:?}"
        );

        // 2. Legitimate ultrasonic studio rolloff (vinyl/analog floor S = -92 dBFS,
        //    J ~ 22 dB, snr_ultra_pass >= 20 dB): V1 must preserve GenuineAnalogRolloff.
        let spec_legit_u = freqs
            .iter()
            .map(|&f| {
                if f <= 17000.0 {
                    -58.0
                } else if f <= 21000.0 {
                    -58.0 - 4.0 * ((f - 17000.0) / 4000.0)
                } else if f <= 27500.0 {
                    -62.0 - 10.0 * ((f - 21000.0) / 6500.0)
                } else if f <= 30500.0 {
                    -72.0 - 20.0 * ((f - 27500.0) / 3000.0)
                } else {
                    -92.0
                }
            })
            .collect::<Vec<f64>>();
        let res_legit_u =
            assess_hires_authenticity(&freqs, &spec_legit_u, 96000, None, Some(21500.0));
        assert_eq!(
            res_legit_u.morphology,
            HiresMorphology::GenuineAnalogRolloff,
            "V1 must preserve legitimate studio rolloff with S=-92, J<=30: {res_legit_u:?}"
        );

        // 3. `continuous_steep_rolloff` with J ~ 34 dB (> 30 dB, < 40 dB) and U = false
        //    MUST NOT be vetoed by V1 (proving guard is strictly scoped to U).
        let spec_cont_steep = freqs
            .iter()
            .map(|&f| {
                if f <= 17000.0 {
                    -40.0
                } else if f <= 21000.0 {
                    -40.0 - 11.0 * ((f - 17000.0) / 4000.0)
                } else if f <= 25500.0 {
                    -51.0 - 25.0 * ((f - 21000.0) / 4500.0)
                } else if f <= 35000.0 {
                    -76.0 - 15.0 * ((f - 25500.0) / 9500.0)
                } else {
                    -91.0
                }
            })
            .collect::<Vec<f64>>();
        let res_cont =
            assess_hires_authenticity(&freqs, &spec_cont_steep, 96000, None, Some(21500.0));
        assert_eq!(
            res_cont.morphology,
            HiresMorphology::GenuineAnalogRolloff,
            "V1 must NOT veto continuous_steep_rolloff with J > 30: {res_cont:?}"
        );
        assert!(
            res_cont.ultrasonic_jump_db > 30.0 && res_cont.ultrasonic_jump_db < 40.0,
            "expected J in (30, 40) for continuous_steep test, got {}",
            res_cont.ultrasonic_jump_db
        );

        // 4. Non-evaluable empty stopband slice fails closed for `ultrasonic_studio_rolloff`.
        let freqs_trunc: Vec<f64> = (0..=1180).map(|k| (k as f64) * 96000.0 / 4096.0).collect();
        let spec_trunc: Vec<f64> = spec_legit_u[..freqs_trunc.len()].to_vec();
        let res_trunc = assess_hires_authenticity(&freqs_trunc, &spec_trunc, 96000, None, Some(21500.0));
        // Note: `gentle_rolloff` or `multipole` could still fire if jump < 23.2; verify non-evaluable U never rescues J=35.
        let spec_trunc_hi_j: Vec<f64> = freqs_trunc
            .iter()
            .map(|&f| {
                if f <= 17000.0 {
                    -45.0
                } else if f <= 20800.0 {
                    -49.0
                } else if f <= 24800.0 {
                    -65.0
                } else {
                    -84.0
                }
            })
            .collect();
        let res_trunc_hi_j =
            assess_hires_authenticity(&freqs_trunc, &spec_trunc_hi_j, 96000, None, Some(21500.0));
        assert_ne!(
            res_trunc_hi_j.morphology,
            HiresMorphology::GenuineAnalogRolloff,
            "empty stopband slice must fail closed for V1: {res_trunc_hi_j:?} (ref={res_trunc:?})"
        );
    }

    #[test]
    fn stage01_ultrasonic_support_distinguishes_valid_insufficient_and_not_evaluable() {
        // 1. Not evaluable: standard PCM (< 88.2 kHz), invalid slices, or non-finite data.
        assert_eq!(
            UltrasonicSupportState::evaluate(44100, true, true, 1000, 999),
            UltrasonicSupportState::NotEvaluable
        );
        assert_eq!(
            UltrasonicSupportState::evaluate(48000, true, true, 1000, 999),
            UltrasonicSupportState::NotEvaluable
        );
        assert_eq!(
            UltrasonicSupportState::evaluate(96000, false, true, 1000, 999),
            UltrasonicSupportState::NotEvaluable
        );
        assert_eq!(
            UltrasonicSupportState::evaluate(96000, true, false, 1000, 999),
            UltrasonicSupportState::NotEvaluable
        );
        assert_eq!(UltrasonicSupportState::NotEvaluable.as_str(), "not_evaluable");

        // 2. Insufficient support: < 8 valid frames OR < 8 contiguous active pairs.
        assert_eq!(
            UltrasonicSupportState::evaluate(96000, true, true, 0, 0),
            UltrasonicSupportState::InsufficientSupport
        );
        assert_eq!(
            UltrasonicSupportState::evaluate(96000, true, true, 7, 6),
            UltrasonicSupportState::InsufficientSupport
        );
        // Non-contiguous frames (e.g. 9 active frames, only 6 contiguous pairs -> branch_B2 edge case).
        assert_eq!(
            UltrasonicSupportState::evaluate(176400, true, true, 9, 6),
            UltrasonicSupportState::InsufficientSupport
        );
        assert_eq!(
            UltrasonicSupportState::evaluate(96000, true, true, 8, 7),
            UltrasonicSupportState::InsufficientSupport
        );
        assert_eq!(
            UltrasonicSupportState::InsufficientSupport.as_str(),
            "insufficient_support"
        );

        // 3. Valid differential support: earliest physically reachable boundary is (9, 8)
        //    since Q = F - R <= F - 1 for R >= 1 contiguous runs; Lucifer-like (15, 11) also
        //    passes (explicitly keeping surviving Stage 0.1 threshold = 8, not 32).
        assert_eq!(
            UltrasonicSupportState::evaluate_diff(88200, true, true, 9, 8),
            UltrasonicSupportState::Valid
        );
        assert_eq!(
            UltrasonicSupportState::evaluate_diff(96000, true, true, 15, 11),
            UltrasonicSupportState::Valid
        );
        assert_eq!(
            UltrasonicSupportState::evaluate_diff(96000, true, true, 14, 7),
            UltrasonicSupportState::InsufficientSupport
        );
        assert_eq!(UltrasonicSupportState::Valid.as_str(), "valid");

        // 4. Mean-spectrum observability (`evaluate_spectral`) is strictly independent of
        //    contiguous differential pairs: 14 active frames with only 7 diff pairs (or even
        //    8 isolated frames with 0 pairs) is Valid for mean-spectrum evaluation.
        assert_eq!(
            UltrasonicSupportState::evaluate_spectral(44100, true, true, 1000),
            UltrasonicSupportState::NotEvaluable
        );
        assert_eq!(
            UltrasonicSupportState::evaluate_spectral(96000, false, true, 180),
            UltrasonicSupportState::NotEvaluable
        );
        assert_eq!(
            UltrasonicSupportState::evaluate_spectral(96000, true, false, 180),
            UltrasonicSupportState::NotEvaluable
        );
        assert_eq!(
            UltrasonicSupportState::evaluate_spectral(96000, true, true, 0),
            UltrasonicSupportState::InsufficientSupport
        );
        assert_eq!(
            UltrasonicSupportState::evaluate_spectral(96000, true, true, 7),
            UltrasonicSupportState::InsufficientSupport
        );
        assert_eq!(
            UltrasonicSupportState::evaluate_spectral(96000, true, true, 8),
            UltrasonicSupportState::Valid
        );
        assert_eq!(
            UltrasonicSupportState::evaluate_spectral(96000, true, true, 14),
            UltrasonicSupportState::Valid
        );
    }

    #[test]
    fn nh11_c1_quiet_24bit_floor_is_invariant_to_excluded_channels_and_abstains_on_active_nan() {
        // Reproduce Astra C1: 4-channel 44.1 kHz quiet audio with active_channels = Some(&[0, 1]).
        let mut state = 0xD1B5_4A32_D192_ED03_u64;
        let mut next_noise = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            ((state >> 40) as f32) / 8_388_608.0 - 1.0
        };
        let mut audio = Vec::with_capacity(65536 * 4);
        let mut prev = [0.0_f32; 2];
        let mut prev2 = [0.0_f32; 2];
        for _ in 0..65536 {
            for j in 0..2 {
                let z = next_noise() * 0.00014;
                audio.push((z - 2.0 * prev[j] + prev2[j]) * 2.5);
                prev2[j] = prev[j];
                prev[j] = z;
            }
            audio.extend([0.0, 0.0]);
        }

        let clean = analyze_quiet_24bit_floor_channels(&audio, 4, 44100, false, Some(&[0, 1]));
        assert_eq!(clean["noise_shaped_16_in_24"], true);

        // Metamorphic invariance: non-finite values in excluded channels 2 and 3 must produce
        // bit-identical metrics to the clean control.
        for &(pos, bad) in &[
            (2usize, f32::INFINITY),
            (3usize, f32::NAN),
            (4 * 10000 + 3, f32::NEG_INFINITY),
        ] {
            let mut mutated = audio.clone();
            mutated[pos] = bad;
            let got = analyze_quiet_24bit_floor_channels(&mutated, 4, 44100, false, Some(&[0, 1]));
            assert_eq!(
                got, clean,
                "excluded channel corruption at index {pos} must not alter active [0, 1] result"
            );
        }

        // Contamination inside a required active channel (0 or 1) must abstain explicitly
        // without lowering the consensus quorum.
        for &(pos, bad) in &[(0usize, f32::NAN), (1usize, f32::INFINITY)] {
            let mut mutated = audio.clone();
            mutated[pos] = bad;
            let got = analyze_quiet_24bit_floor_channels(&mutated, 4, 44100, false, Some(&[0, 1]));
            assert_eq!(got["noise_shaped_16_in_24"], false);
            assert!(got["quiet_hf_floor_dbfs"].is_null());
        }
    }
}
