// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 FLAC VERIFIER Contributors
//! Phase 3A streaming spectral analysis and psychoacoustic detectors.
//!
//! Direct port of the core STFT, ceiling/cutoff, Mid/Side asymmetry, stereo
//! phase coupling, and `PsychoacousticSTFTAccumulator` from `_motor_espectral.py`
//! (Engine 17.6). Preserves exact periodic Hann windowing, `f32` STFT scaling,
//! energy-guided block selection tie-breaking, population variance (`ddof=0`),
//! and linear percentile interpolation.

#![allow(clippy::needless_range_loop, clippy::too_many_arguments)]

use std::f64::consts::PI;

use serde_json::{json, Map, Value};

use crate::bits::{round_half_even, FRAMES_BY_BLOCK};
use crate::fft::{Complex32, RealFftPlan};
use crate::hires::{analyze_quiet_24bit_floor, assess_hires_authenticity};
use crate::lattice::{probe_hires_lapped_codec_lattice, probe_lapped_codec_lattice};
use crate::pillars::{
    compute_preecho_and_mgd, probe_neural_vocoder_from_chosen, probe_sbr_qmf_from_chosen,
    probe_spectral_folding_from_chosen,
};

pub const ACTIVE_RMS_THRESHOLD_DB: f64 = -65.0;
pub const SPECTRO_SECONDS: usize = 45;
pub const FLOOR_F32: f32 = 1e-28_f32;
const FLOOR_F64: f64 = 1e-28_f64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpectralMode {
    Center,
    Full,
    Seconds,
}

impl SpectralMode {
    pub fn parse(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "full" => SpectralMode::Full,
            "seconds" => SpectralMode::Seconds,
            _ => SpectralMode::Center,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CutoffClass {
    NoCutoff,
    NearNyquist,
    FarCutoff,
}

impl CutoffClass {
    pub fn as_str(self) -> &'static str {
        match self {
            CutoffClass::NoCutoff => "no_cutoff",
            CutoffClass::NearNyquist => "near_nyquist_cutoff",
            CutoffClass::FarCutoff => "far_cutoff",
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct CutoffAssessment {
    pub cutoff_hz: Option<i64>,
    pub distance_nyquist: Option<f64>,
    pub cutoff_class: CutoffClass,
}

impl CutoffAssessment {
    pub fn none() -> Self {
        Self {
            cutoff_hz: None,
            distance_nyquist: None,
            cutoff_class: CutoffClass::NoCutoff,
        }
    }

    pub fn from_cutoff(cutoff_hz: Option<f64>, nyquist: f64) -> Self {
        let Some(fc) = cutoff_hz else {
            return Self::none();
        };
        if fc <= 0.0 || nyquist <= 0.0 {
            return Self::none();
        }
        let distance = fc / nyquist;
        let cutoff_class = if distance >= 0.88 {
            CutoffClass::NearNyquist
        } else {
            CutoffClass::FarCutoff
        };
        Self {
            cutoff_hz: Some(fc.round_ties_even() as i64),
            distance_nyquist: Some(distance),
            cutoff_class,
        }
    }

    pub fn detected(&self) -> bool {
        self.cutoff_hz.is_some()
    }

    pub fn is_artificial(&self) -> bool {
        self.cutoff_class == CutoffClass::FarCutoff
    }

    pub fn write_to_map(&self, out: &mut Map<String, Value>) {
        out.insert("clase_corte".into(), json!(self.cutoff_class.as_str()));
        out.insert("corte_detectado".into(), json!(self.detected()));
        out.insert("frecuencia_corte".into(), json!(self.cutoff_hz));
        out.insert(
            "distancia_nyquist".into(),
            match self.distance_nyquist {
                Some(d) => json!(round_half_even(d, 4)),
                None => Value::Null,
            },
        );
        out.insert("corte_artificial".into(), json!(self.is_artificial()));
    }
}

// ─── MATH & NUMPY-COMPATIBLE STATISTICS HELPERS ──────────────────────────────

#[inline]
fn mean_safe(values: &[f64]) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    let m = values.iter().sum::<f64>() / (values.len() as f64);
    if m.is_finite() {
        m
    } else {
        0.0
    }
}

#[inline]
fn var_ddof0(values: &[f64]) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    let mean = values.iter().sum::<f64>() / (values.len() as f64);
    let ss: f64 = values.iter().map(|&v| (v - mean) * (v - mean)).sum();
    ss / (values.len() as f64)
}

#[inline]
fn std_ddof0(values: &[f64]) -> f64 {
    var_ddof0(values).sqrt()
}

/// Standard NumPy linear-interpolation percentile (`np.percentile(a, p)`).
pub fn percentile_linear(values: &[f64], p: f64) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    percentile_sorted(&sorted, p)
}

#[inline]
fn percentile_sorted(sorted: &[f64], p: f64) -> f64 {
    let n = sorted.len();
    if n == 0 {
        return 0.0;
    }
    if n == 1 {
        return sorted[0];
    }
    let pos = (p / 100.0).clamp(0.0, 1.0) * ((n - 1) as f64);
    let lo = pos.floor() as usize;
    let hi = pos.ceil() as usize;
    let frac = pos - (lo as f64);
    sorted[lo] + (sorted[hi] - sorted[lo]) * frac
}

#[inline]
pub fn median_f64(values: &[f64]) -> f64 {
    percentile_linear(values, 50.0)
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

/// Contiguous slice `[start..end)` on a sorted frequency vector matching `_freq_slice`.
pub fn freq_slice(freqs: &[f64], lo: f64, hi: Option<f64>, hi_inclusive: bool) -> (usize, usize) {
    let i0 = freqs.partition_point(|&f| f < lo);
    let i1 = match hi {
        None => freqs.len(),
        Some(h) => {
            if hi_inclusive {
                freqs.partition_point(|&f| f <= h)
            } else {
                freqs.partition_point(|&f| f < h)
            }
        }
    };
    (i0, i1.max(i0))
}

/// Exact `f32` linear power threshold equivalent to `10 * log10(max(p, 1e-28)) > thr`.
#[inline]
fn exact_linear_threshold(thr: f32) -> f32 {
    let mut thr_lin = (10.0_f64.powf((thr as f64) / 10.0)) as f32;
    for _ in 0..16 {
        let db = 10.0_f64 * (thr_lin.max(FLOOR_F32) as f64).log10();
        if db > (thr as f64) {
            thr_lin = thr_lin.next_down();
            if thr_lin < 0.0 {
                thr_lin = 0.0;
                break;
            }
        } else {
            break;
        }
    }
    for _ in 0..16 {
        let nxt = thr_lin.next_up();
        let db = 10.0_f64 * (nxt.max(FLOOR_F32) as f64).log10();
        if db <= (thr as f64) {
            thr_lin = nxt;
        } else {
            break;
        }
    }
    thr_lin
}

/// Periodic Hann window matching `np.hanning(nperseg + 1)[:-1].astype(np.float32)`.
pub fn periodic_hann_f32(nperseg: usize) -> Vec<f32> {
    let nf = nperseg as f64;
    (0..nperseg)
        .map(|i| (0.5 - 0.5 * (2.0 * PI * (i as f64) / nf).cos()) as f32)
        .collect()
}

/// Mean bin power of unit-variance white noise through the normalized float32 STFT.
pub fn white_noise_gain(nperseg: usize, window: &[f32]) -> f64 {
    if nperseg == 0 {
        return 1.0;
    }
    let sum_w: f64 = window.iter().map(|&w| w as f64).sum();
    if sum_w <= 0.0 {
        return 1.0;
    }
    let sum_w2: f64 = window.iter().map(|&w| (w as f64) * (w as f64)).sum();
    let n = nperseg as f64;
    n * sum_w2 / (2.0 * sum_w * sum_w * (n / 2.0 + 1.0))
}

pub fn spectrum_dbfs(power: &[f64], gain_noise: f64) -> Vec<f64> {
    let gain = if gain_noise > 0.0 { gain_noise } else { 1.0 };
    power
        .iter()
        .map(|&p| 10.0 * (p.max(FLOOR_F64) / gain).log10())
        .collect()
}

pub fn needed_active_blocks(samplerate: u32, mode: SpectralMode, seconds: Option<f64>) -> usize {
    let target_sec = match mode {
        SpectralMode::Full => (SPECTRO_SECONDS + 15) as f64,
        SpectralMode::Seconds => seconds.unwrap_or(SPECTRO_SECONDS as f64).max(1.0),
        SpectralMode::Center => SPECTRO_SECONDS as f64,
    };
    let blocks = (target_sec * (samplerate as f64) / (FRAMES_BY_BLOCK as f64)).ceil() as usize;
    blocks.max(1)
}

// ─── ACTIVITY SCORING ────────────────────────────────────────────────────────

fn activity_score_i32(
    samples: &[i32],
    channels: usize,
    scale_f: f64,
    last_sample: Option<f64>,
) -> (f64, f64, f64) {
    let n_ch = channels.max(1);
    let n_frames = samples.len() / n_ch;
    if n_frames == 0 {
        return (f64::NEG_INFINITY, 0.0, 0.0);
    }

    // Zero-allocation single-pass streaming computation of RMS energy and
    // first-difference mean square (mathematically identical to materializing `mono`).
    let mut sumsq = 0.0_f64;
    let mut diff_sumsq = 0.0_f64;
    let mut prev = last_sample;
    let mut last_mono = 0.0_f64;

    match n_ch {
        1 => {
            for &s in samples {
                let m = (s as f64) * scale_f;
                sumsq += m * m;
                if let Some(p) = prev {
                    let d = m - p;
                    diff_sumsq += d * d;
                }
                prev = Some(m);
                last_mono = m;
            }
        }
        2 => {
            let half = 0.5 * scale_f;
            for f in samples.as_chunks::<2>().0 {
                let m = ((f[0] as f64) + (f[1] as f64)) * half;
                sumsq += m * m;
                if let Some(p) = prev {
                    let d = m - p;
                    diff_sumsq += d * d;
                }
                prev = Some(m);
                last_mono = m;
            }
        }
        _ => {
            let inv = scale_f / (n_ch as f64);
            for f in samples.chunks_exact(n_ch) {
                let sum: f64 = f.iter().map(|&v| v as f64).sum();
                let m = sum * inv;
                sumsq += m * m;
                if let Some(p) = prev {
                    let d = m - p;
                    diff_sumsq += d * d;
                }
                prev = Some(m);
                last_mono = m;
            }
        }
    }

    let mut rms_db = if sumsq > 0.0 {
        10.0 * (sumsq / (n_frames as f64)).log10()
    } else {
        f64::NEG_INFINITY
    };
    let mut e_diff = if n_frames <= 1 {
        0.0
    } else {
        let denom = if last_sample.is_some() {
            n_frames as f64
        } else {
            (n_frames - 1) as f64
        };
        diff_sumsq / denom
    };

    if n_ch > 2 {
        let mut sumsq_ch = vec![0.0_f64; n_ch];
        for f in samples.chunks_exact(n_ch) {
            for (ch, &v) in f.iter().enumerate() {
                let fv = v as f64;
                sumsq_ch[ch] += fv * fv;
            }
        }
        let mut best_ch = 0usize;
        let mut best_raw = sumsq_ch[0];
        for (ch, &v) in sumsq_ch.iter().enumerate().skip(1) {
            if v > best_raw {
                best_raw = v;
                best_ch = ch;
            }
        }
        let best_sumsq = best_raw * (scale_f * scale_f);
        if best_sumsq > 0.0 {
            let ch_rms = 10.0 * (best_sumsq / (n_frames as f64)).log10();
            let ch_diff = if n_frames <= 1 {
                0.0
            } else {
                let mut d_sq = 0.0_f64;
                let mut p: Option<f64> = None;
                for f in samples.chunks_exact(n_ch) {
                    let v = (f[best_ch] as f64) * scale_f;
                    if let Some(pv) = p {
                        let d = v - pv;
                        d_sq += d * d;
                    }
                    p = Some(v);
                }
                d_sq / ((n_frames - 1) as f64)
            };
            if ch_rms > rms_db {
                rms_db = ch_rms;
            }
            if ch_diff > e_diff {
                e_diff = ch_diff;
            }
        }
        return (rms_db, e_diff, last_mono);
    }

    if n_ch == 2 && (rms_db <= ACTIVE_RMS_THRESHOLD_DB || e_diff <= 1e-12) {
        let half = 0.5 * scale_f;
        let mut side_sumsq = 0.0_f64;
        let mut side_diff_sq = 0.0_f64;
        let mut prev_s: Option<f64> = None;
        for f in samples.as_chunks::<2>().0 {
            let s = ((f[0] as f64) - (f[1] as f64)) * half;
            side_sumsq += s * s;
            if let Some(p) = prev_s {
                let d = s - p;
                side_diff_sq += d * d;
            }
            prev_s = Some(s);
        }
        if side_sumsq > sumsq && side_sumsq > 0.0 {
            let side_rms = 10.0 * (side_sumsq / (n_frames as f64)).log10();
            let side_diff = if n_frames <= 1 {
                0.0
            } else {
                side_diff_sq / ((n_frames - 1) as f64)
            };
            if side_rms > rms_db {
                rms_db = side_rms;
            }
            if side_diff > e_diff {
                e_diff = side_diff;
            }
        }
    }

    (rms_db, e_diff, last_mono)
}

// ─── MID/SIDE ASYMMETRY & EDGE GRADIENT HELPERS ──────────────────────────────

fn has_centered_upper_mid_vocal(freqs: &[f64], diff_db: &[f64]) -> bool {
    let (u0, u1) = freq_slice(freqs, 9000.0, Some(13000.0), true);
    let (h0, h1) = freq_slice(freqs, 15500.0, Some(19800.0), true);
    if u1 <= u0 || h1 <= h0 {
        return false;
    }
    let diff_um = median_f64(&diff_db[u0..u1]);
    let diff_hi = median_f64(&diff_db[h0..h1]);
    diff_um.is_finite() && diff_hi.is_finite() && diff_um >= 22.0 && (diff_hi - diff_um) < 4.0
}

#[derive(Debug, Clone, Default)]
struct MidSideAsymmetry {
    side_hf_drop_db: f64,
    ms_cutoff_delta_hz: f64,
    joint_stereo_suspect: bool,
    is_dual_mono: bool,
}

fn analyze_mid_side_asymmetry(
    mid_db: &[f64],
    side_db: &[f64],
    freqs: &[f64],
    sample_rate: u32,
    is_mono_real: bool,
) -> MidSideAsymmetry {
    let mut out = MidSideAsymmetry::default();
    if is_mono_real
        || sample_rate < 44100
        || freqs.len() < 2
        || mid_db.len() != freqs.len()
        || side_db.len() != freqs.len()
    {
        return out;
    }
    if !mid_db.iter().all(|v| v.is_finite()) || !side_db.iter().all(|v| v.is_finite()) {
        return out;
    }

    let diff: Vec<f64> = mid_db
        .iter()
        .zip(side_db.iter())
        .map(|(&m, &s)| m - s)
        .collect();
    if diff.iter().all(|v| v.is_finite()) {
        out.is_dual_mono = median_f64(&diff) > 45.0;
    }

    let (m0, m1) = freq_slice(freqs, 2000.0, Some(8000.0), true);
    let (h0, h1) = freq_slice(freqs, 15500.0, Some(19800.0), true);
    if m1 <= m0 || h1 <= h0 {
        return out;
    }
    let diff_mean_db = median_f64(&diff[m0..m1]);
    let diff_high_db = median_f64(&diff[h0..h1]);
    if diff_mean_db.is_finite()
        && diff_high_db.is_finite()
        && diff_mean_db > 24.0
        && diff_high_db > 20.0
    {
        out.is_dual_mono = true;
    }
    let collapse = diff_high_db - diff_mean_db;
    let centered_upper_mid = has_centered_upper_mid_vocal(freqs, &diff);

    let (hi0, hi1) = freq_slice(freqs, 13000.0, Some(21000.0), true);
    let (p0, p1) = freq_slice(freqs, 6000.0, Some(10000.0), true);
    if hi1 <= hi0 || p1 <= p0 {
        return out;
    }

    let mid_threshold = (percentile_linear(&mid_db[p0..p1], 75.0) - 38.0).max(-92.0);
    let side_threshold = (percentile_linear(&side_db[p0..p1], 75.0) - 38.0).max(-95.0);

    let mid_ceiling_hz = (hi0..hi1)
        .rev()
        .find(|&i| mid_db[i] > mid_threshold)
        .map(|i| freqs[i])
        .unwrap_or(13000.0);
    let side_ceiling_hz = (hi0..hi1)
        .rev()
        .find(|&i| side_db[i] > side_threshold)
        .map(|i| freqs[i])
        .unwrap_or(13000.0);
    let delta_cutoff = (mid_ceiling_hz - side_ceiling_hz).max(0.0);

    let suspicion = !out.is_dual_mono
        && diff_mean_db < 14.0
        && mid_ceiling_hz >= 17500.0
        && ((collapse > 11.5 && delta_cutoff > 1100.0)
            || (collapse > 16.5
                && (delta_cutoff >= 900.0 || (side_ceiling_hz < 17500.0 && !centered_upper_mid))));

    out.side_hf_drop_db = if collapse.is_finite() {
        round_half_even(collapse, 2)
    } else {
        0.0
    };
    out.ms_cutoff_delta_hz = if delta_cutoff.is_finite() {
        round_half_even(delta_cutoff, 1)
    } else {
        0.0
    };
    out.joint_stereo_suspect = suspicion;
    out
}

/// Steepest 500 Hz moving-average descent (dB/kHz) inside `[f_min, f_max]`.
/// Uses `mode="valid"` convolution + 1-step `diff` matching `_max_smoothed_descent_db_khz`.
pub fn max_smoothed_descent_db_khz(
    freqs: &[f64],
    power_db: &[f64],
    f_min: f64,
    f_max: f64,
) -> f64 {
    if freqs.len() < 8 || power_db.len() != freqs.len() || f_max <= f_min {
        return 0.0;
    }
    let (i0, i1) = freq_slice(freqs, f_min, Some(f_max), true);
    let n = i1 - i0;
    if n < 8 {
        return 0.0;
    }
    let f_seg = &freqs[i0..i1];
    let d_seg = &power_db[i0..i1];
    if !d_seg.iter().all(|v| v.is_finite()) {
        return 0.0;
    }
    let step_hz = f_seg[1] - f_seg[0];
    if step_hz <= 0.0 {
        return 0.0;
    }

    let window = ((500.0 / step_hz).round_ties_even() as usize).max(1);
    let (d_sm, f_sm): (Vec<f64>, &[f64]) = if window > 1 && window <= n {
        let out_len = n - window + 1;
        let inv_w = 1.0 / (window as f64);
        let mut sm = Vec::with_capacity(out_len);
        let mut run: f64 = d_seg[..window].iter().sum();
        sm.push(run * inv_w);
        for k in 1..out_len {
            run += d_seg[k + window - 1] - d_seg[k - 1];
            sm.push(run * inv_w);
        }
        let off = (window - 1) / 2;
        (sm, &f_seg[off..off + out_len])
    } else {
        (d_seg.to_vec(), f_seg)
    };

    if d_sm.len() < 2 {
        return 0.0;
    }
    let mut max_grad = f64::NEG_INFINITY;
    for i in 0..d_sm.len() - 1 {
        let slope = -(d_sm[i + 1] - d_sm[i]) / (f_sm[i + 1] - f_sm[i]) * 1000.0;
        if slope > max_grad {
            max_grad = slope;
        }
    }
    if !max_grad.is_finite() {
        return 0.0;
    }
    round_half_even(max_grad.max(0.0), 2)
}

fn coarse_envelope_descent_db_khz(
    freqs: &[f64],
    power_db: &[f64],
    f_min: f64,
    f_max: f64,
    band_hz: f64,
    step_hz: f64,
    percentile: f64,
) -> f64 {
    if freqs.len() < 8
        || power_db.len() != freqs.len()
        || band_hz <= 0.0
        || step_hz <= 0.0
        || (f_max - f_min) < 2.0 * band_hz
    {
        return 0.0;
    }
    let mut max_slope = 0.0_f64;
    let mut lo = f_min;
    let hi_lim = f_max + 1e-6;
    let inv_b_khz = 1000.0 / band_hz;
    while lo + 2.0 * band_hz <= hi_lim {
        let (a0, a1) = freq_slice(freqs, lo, Some(lo + band_hz), true);
        let (b0, b1) = freq_slice(freqs, lo + band_hz, Some(lo + 2.0 * band_hz), true);
        if a1 > a0 && b1 > b0 {
            let seg_a = &power_db[a0..a1];
            let seg_b = &power_db[b0..b1];
            if seg_a.iter().all(|v| v.is_finite()) && seg_b.iter().all(|v| v.is_finite()) {
                let va = percentile_linear(seg_a, percentile);
                let vb = percentile_linear(seg_b, percentile);
                let slope = (va - vb) * inv_b_khz;
                if slope.is_finite() && slope > max_slope {
                    max_slope = slope;
                }
            }
        }
        lo += step_hz;
    }
    round_half_even(max_slope.max(0.0), 2)
}

fn gradient_edge_db_khz(freqs: &[f64], power_db: &[f64], ceiling_hz: f64, nyquist: f64) -> f64 {
    if ceiling_hz == 0.0 {
        return 0.0;
    }
    let f_min = 4000.0_f64.max(ceiling_hz - 1500.0);
    let f_max = nyquist.min(ceiling_hz + 500.0);
    max_smoothed_descent_db_khz(freqs, power_db, f_min, f_max)
}

fn ceiling_without_isolated_spike(
    freqs: &[f64],
    power_db_n: &[f64],
    nyquist: f64,
    samplerate: u32,
) -> f64 {
    let mut mask_act: Vec<bool> = power_db_n.iter().map(|&v| v > -60.0).collect();
    if !mask_act.iter().any(|&b| b) {
        return 0.0;
    }
    if samplerate <= 48000 && freqs.len() > 1 {
        let df_hz = freqs[1] - freqs[0];
        if df_hz > 0.0 {
            let cluster_bins = (300.0 / df_hz).round_ties_even() as usize;
            let gap_bins = (1500.0 / df_hz).round_ties_even() as usize;
            for _ in 0..2 {
                let Some(last_idx) = mask_act.iter().rposition(|&b| b) else {
                    return 0.0;
                };
                let f_top = freqs[last_idx];
                if !(10000.0..0.88 * nyquist).contains(&f_top) {
                    break;
                }
                let lo_cl = last_idx.saturating_sub(cluster_bins);
                let gap_end = lo_cl;
                let gap_start = gap_end.saturating_sub(gap_bins);
                if gap_end <= gap_start + 8 || mask_act[gap_start..gap_end].iter().any(|&b| b) {
                    break;
                }
                let peak_cl = power_db_n[lo_cl..=last_idx]
                    .iter()
                    .copied()
                    .fold(f64::NEG_INFINITY, f64::max);
                let med_gap = median_f64(&power_db_n[gap_start..gap_end]);
                if (peak_cl - med_gap) < 12.0 {
                    break;
                }
                for m in &mut mask_act[lo_cl..=last_idx] {
                    *m = false;
                }
            }
        }
    }
    mask_act
        .iter()
        .rposition(|&b| b)
        .map(|idx| freqs[idx])
        .unwrap_or(0.0)
}

// ─── CORE SPECTRAL METRICS (`_spectral_metrics`) ─────────────────────────────

pub fn spectral_metrics_3a(
    freqs: &[f64],
    power_l: &[f64],
    power_r: &[f64],
    samplerate: u32,
    is_stereo: bool,
    power_total: &[f64],
    power_mid: Option<&[f64]>,
    power_side: Option<&[f64]>,
    gain_noise: f64,
) -> Map<String, Value> {
    let n_bins = freqs.len();
    let power_db: Vec<f64> = power_total
        .iter()
        .map(|&p| 10.0 * p.max(FLOOR_F64).log10())
        .collect();

    let mut idx_max = 0usize;
    let mut max_global = f64::NEG_INFINITY;
    let mut min_global = f64::INFINITY;
    for (i, &v) in power_db.iter().enumerate() {
        if v > max_global {
            max_global = v;
            idx_max = i;
        }
        if v < min_global {
            min_global = v;
        }
    }
    let floor_db = 10.0 * (FLOOR_F32 as f64).max(FLOOR_F64).log10();
    let dynamic_span = max_global - min_global;
    if !max_global.is_finite()
        || max_global <= floor_db + 10.0
        || (max_global < -200.0 && dynamic_span <= 1e-3)
    {
        let mut err = Map::new();
        err.insert(
            "error".into(),
            json!("insufficient signal energy for spectral analysis"),
        );
        return err;
    }

    let peak_freq = if n_bins > 0 { freqs[idx_max] } else { 0.0 };
    let (sb0, sb1) = freq_slice(freqs, 150.0, Some(6000.0), true);
    let peak_bass = peak_freq > 0.0 && peak_freq < 150.0;
    let ref_ceiling_db = if peak_bass && sb1 > sb0 {
        let ref_without_subbass = power_db[sb0..sb1]
            .iter()
            .copied()
            .fold(f64::NEG_INFINITY, f64::max);
        if (max_global - ref_without_subbass) > 6.0 {
            ref_without_subbass
        } else {
            max_global
        }
    } else {
        max_global
    };

    let power_db_n: Vec<f64> = power_db.iter().map(|&v| v - ref_ceiling_db).collect();
    let nyquist = (samplerate as f64) / 2.0;
    let ceiling_hz = ceiling_without_isolated_spike(freqs, &power_db_n, nyquist, samplerate);

    // Primary cutoff detection (12-25 kHz).
    let mut cutoff_hz: Option<f64> = None;
    let (ms0, ms1) = freq_slice(freqs, 12000.0, Some(25000.0), true);
    let n_pr = ms1 - ms0;
    if n_pr > 10 {
        let pr = &power_db_n[ms0..ms1];
        let fr = &freqs[ms0..ms1];
        let step_size = (n_pr / 20).max(1);
        if n_pr > 2 * step_size {
            let mut cs = vec![0.0_f64; n_pr + 1];
            for i in 0..n_pr {
                cs[i + 1] = cs[i] + pr[i];
            }
            let inv_step = 1.0 / (step_size as f64);
            let limit = n_pr - 2 * step_size;
            for i in 0..limit {
                let before = (cs[i + step_size] - cs[i]) * inv_step;
                let after = (cs[i + 2 * step_size] - cs[i + step_size]) * inv_step;
                if (before - after) > 25.0 && after < -45.0 {
                    cutoff_hz = Some(fr[i + step_size]);
                    break;
                }
            }
            if cutoff_hz.is_none() {
                let step_med = (n_pr / 14).max(1);
                if n_pr > 2 * step_med {
                    let inv_med = 1.0 / (step_med as f64);
                    let lim_m = n_pr - 2 * step_med;
                    for i in 0..lim_m {
                        let bef_m = (cs[i + step_med] - cs[i]) * inv_med;
                        let aft_m = (cs[i + 2 * step_med] - cs[i + step_med]) * inv_med;
                        if (bef_m - aft_m) > 18.5 && aft_m < -42.0 && bef_m > -52.0 {
                            let cand_hz = fr[i + step_med];
                            if gradient_edge_db_khz(freqs, &power_db_n, cand_hz, nyquist) > 38.0 {
                                cutoff_hz = Some(cand_hz);
                            }
                            break;
                        }
                    }
                }
            }
        }
    }

    // Dedicated low-band brickwall pass (4.5-12.5 kHz).
    if cutoff_hz.is_none() && samplerate <= 48000 && (4500.0..12500.0).contains(&ceiling_hz) {
        let (ml0, ml1) = freq_slice(freqs, 4000.0, Some(13500.0), true);
        let n_lo = ml1 - ml0;
        if n_lo > 10 {
            let pr_lo = &power_db_n[ml0..ml1];
            let fr_lo = &freqs[ml0..ml1];
            let df_lo = if n_lo > 1 { fr_lo[1] - fr_lo[0] } else { 0.0 };
            let step_lo = if df_lo > 0.0 {
                ((500.0 / df_lo).round_ties_even() as usize).max(1)
            } else {
                0
            };
            if step_lo > 0 && n_lo > 2 * step_lo {
                let mut cs_lo = vec![0.0_f64; n_lo + 1];
                for i in 0..n_lo {
                    cs_lo[i + 1] = cs_lo[i] + pr_lo[i];
                }
                let inv_lo = 1.0 / (step_lo as f64);
                let lim_lo = n_lo - 2 * step_lo;
                for i in 0..lim_lo {
                    let bef_lo = (cs_lo[i + step_lo] - cs_lo[i]) * inv_lo;
                    let aft_lo = (cs_lo[i + 2 * step_lo] - cs_lo[i + step_lo]) * inv_lo;
                    let cond_primary = (bef_lo - aft_lo) > 25.0 && aft_lo < -45.0;
                    let cond_medium = (bef_lo - aft_lo) > 18.5 && aft_lo < -42.0 && bef_lo > -52.0;
                    let cond_steep_sub = (bef_lo - aft_lo) > 16.5 && aft_lo < -55.0;
                    if !(cond_primary || cond_medium || cond_steep_sub) {
                        continue;
                    }
                    let cand_hz = fr_lo[i + step_lo];
                    let grad_c = gradient_edge_db_khz(freqs, &power_db_n, cand_hz, nyquist);
                    let min_grad = if cond_primary || cond_medium { 28.0 } else { 36.0 };
                    if grad_c <= min_grad {
                        continue;
                    }
                    let coarse_c = coarse_envelope_descent_db_khz(
                        freqs,
                        &power_db_n,
                        2500.0_f64.max(cand_hz - 1800.0),
                        (nyquist - 200.0).min(cand_hz + 1800.0),
                        1000.0,
                        250.0,
                        75.0,
                    );
                    if coarse_c < 16.0 {
                        continue;
                    }
                    let post_lo = cand_hz + 1000.0;
                    let post_hi = (nyquist - 500.0).min(cand_hz + 4000.0);
                    if post_hi <= post_lo {
                        continue;
                    }
                    let (po0, po1) = freq_slice(freqs, post_lo, Some(post_hi), true);
                    if po1 <= po0 {
                        continue;
                    }
                    let (pr0, pr1) = freq_slice(freqs, 4000.0_f64.max(cand_hz - 1000.0), Some(cand_hz), true);
                    let pre_med = if pr1 > pr0 {
                        median_f64(&power_db_n[pr0..pr1])
                    } else {
                        -300.0
                    };
                    let pre_ref = bef_lo.max(pre_med);
                    if (pre_ref - median_f64(&power_db_n[po0..po1])) >= 25.0 {
                        cutoff_hz = Some(cand_hz);
                        break;
                    }
                }
            }
        }
    }

    let mut cutoff = CutoffAssessment::from_cutoff(cutoff_hz, nyquist);

    // High-band ratio, variance, and stereo separation.
    let ma0 = freqs.partition_point(|&f| f <= 18000.0);
    let ma1 = n_bins;
    let mm0 = freqs.partition_point(|&f| f <= 15000.0);
    let mm1 = freqs.partition_point(|&f| f < 18000.0);
    let has_a = ma1 > ma0;
    let ratio_applies = has_a && mm1 > mm0;
    let ratio = if ratio_applies {
        mean_safe(&power_total[ma0..ma1]) / (mean_safe(&power_total[mm0..mm1]) + 1e-30)
    } else {
        0.0
    };
    let var_high = if has_a {
        var_ddof0(&power_db_n[ma0..ma1])
    } else {
        0.0
    };

    let sep: Option<f64> = if is_stereo && ratio_applies {
        let dh: Vec<f64> = (ma0..ma1).map(|i| (power_l[i] - power_r[i]).abs()).collect();
        let dm: Vec<f64> = (mm0..mm1).map(|i| (power_l[i] - power_r[i]).abs()).collect();
        Some(mean_safe(&dh) / (mean_safe(&dm) + 1e-30))
    } else {
        None
    };

    // Vector 1: Mid/Side asymmetry + calibrated Mid dBFS spectrum.
    let (asymmetry, spectrum_mid_db) = match (power_mid, power_side) {
        (Some(pm), Some(ps)) => {
            let mid_db = spectrum_dbfs(pm, gain_noise);
            let side_db = spectrum_dbfs(ps, gain_noise);
            let asym = analyze_mid_side_asymmetry(&mid_db, &side_db, freqs, samplerate, !is_stereo);
            let max_pm = pm.iter().copied().fold(f64::NEG_INFINITY, f64::max);
            let spec_mid = if max_pm <= (FLOOR_F32 as f64) * 2.0 {
                spectrum_dbfs(power_total, gain_noise)
            } else {
                mid_db
            };
            (asym, spec_mid)
        }
        _ => {
            let l_db = spectrum_dbfs(power_l, gain_noise);
            let r_db = spectrum_dbfs(power_r, gain_noise);
            let asym = analyze_mid_side_asymmetry(&l_db, &r_db, freqs, samplerate, true);
            let spec_mid = match power_mid {
                Some(pm) => spectrum_dbfs(pm, gain_noise),
                None => l_db,
            };
            (asym, spec_mid)
        }
    };

    let hires = assess_hires_authenticity(
        freqs,
        &spectrum_mid_db,
        samplerate,
        cutoff_hz,
        Some(ceiling_hz),
    );
    if hires.is_dsd() && cutoff.detected() {
        cutoff = CutoffAssessment::none();
    }

    let gradient_edge = gradient_edge_db_khz(freqs, &power_db_n, ceiling_hz, nyquist);

    let sum_power: f64 = power_total.iter().sum();
    let centroid_hz = if sum_power > 1e-30 {
        let num: f64 = freqs
            .iter()
            .zip(power_total.iter())
            .map(|(&f, &p)| f * p)
            .sum();
        num / sum_power
    } else {
        0.0
    };

    let near_nyq_high = !cutoff.detected()
        || (cutoff.cutoff_class == CutoffClass::NearNyquist
            && cutoff.distance_nyquist.is_some_and(|d| d >= 0.94));

    let mut gentle_post_ceiling = false;
    if samplerate <= 48000
        && near_nyq_high
        && (13500.0..0.80 * nyquist).contains(&ceiling_hz)
        && gradient_edge < 33.0
    {
        let (a0, a1) = freq_slice(freqs, 4000.0_f64.max(ceiling_hz - 800.0), Some(ceiling_hz), true);
        let (b0, b1) = freq_slice(
            freqs,
            ceiling_hz + 300.0,
            Some((nyquist - 200.0).min(ceiling_hz + 1300.0)),
            true,
        );
        let (c0, c1) = freq_slice(
            freqs,
            (nyquist - 600.0).min(ceiling_hz + 2000.0),
            Some((nyquist - 100.0).min(ceiling_hz + 4000.0)),
            true,
        );
        if a1 > a0 && b1 > b0 && c1 > c0 {
            let med_a = median_f64(&power_db_n[a0..a1]);
            let med_b = median_f64(&power_db_n[b0..b1]);
            let med_c = median_f64(&power_db_n[c0..c1]);
            let step_p1 = med_a - med_b;
            let step_p3 = med_b - med_c;
            gentle_post_ceiling = (-3.0..12.0).contains(&step_p1) && (-3.0..18.0).contains(&step_p3);
        }
    }

    let mut subceiling_analog_floor = false;
    if samplerate <= 48000
        && near_nyq_high
        && (7500.0..10500.0).contains(&ceiling_hz)
        && centroid_hz > 0.0
        && centroid_hz < 1200.0
        && gradient_edge < 18.0
    {
        let (s1a, s1b) = freq_slice(freqs, 0.55 * nyquist, Some(0.70 * nyquist), true);
        let (s2a, s2b) = freq_slice(freqs, 0.70 * nyquist, Some(0.84 * nyquist), true);
        let (s3a, s3b) = freq_slice(freqs, 0.84 * nyquist, Some(0.93 * nyquist), true);
        let (s4a, s4b) = freq_slice(freqs, 0.93 * nyquist, Some(0.985 * nyquist), true);
        if s1b > s1a && s2b > s2a && s3b > s3a && s4b > s4a {
            let e_m1 = median_f64(&spectrum_mid_db[s1a..s1b]);
            let e_m2 = median_f64(&spectrum_mid_db[s2a..s2b]);
            let e_m3 = median_f64(&spectrum_mid_db[s3a..s3b]);
            let e_m4 = median_f64(&spectrum_mid_db[s4a..s4b]);
            subceiling_analog_floor = e_m4 > -82.0
                && e_m4 <= -45.0
                && e_m1 >= e_m2 - 1.5
                && e_m2 >= e_m3 - 1.5
                && e_m3 >= e_m4 - 1.5
                && (1.5..=18.0).contains(&(e_m1 - e_m4))
                && (e_m3 - e_m4) <= 8.0;
        }
    }

    let mut subceiling_clean_acoustic_decay = false;
    if samplerate <= 48000
        && near_nyq_high
        && (4500.0..0.88 * nyquist).contains(&ceiling_hz)
        && gradient_edge >= 0.5
    {
        let max_cent_sub = if ceiling_hz < 5800.0 {
            650.0
        } else if !(7500.0..13500.0).contains(&ceiling_hz) {
            950.0
        } else {
            1100.0
        };
        if centroid_hz > 0.0 && centroid_hz < max_cent_sub {
            if ceiling_hz >= 17500.0 {
                let cg_hi = coarse_envelope_descent_db_khz(
                    freqs,
                    &power_db_n,
                    3500.0_f64.max(ceiling_hz - 2200.0),
                    (nyquist - 200.0).min(ceiling_hz + 2200.0),
                    1000.0,
                    250.0,
                    75.0,
                );
                subceiling_clean_acoustic_decay = gradient_edge < 30.0 && (0.5..12.0).contains(&cg_hi);
            } else {
                let hi_post_cap = (if ceiling_hz >= 13500.0 { 19500.0_f64 } else { 17500.0_f64 })
                    .min(nyquist - 300.0);
                let (pre_lo_start, pre_lo_end, pre_hi_start, edge_lo) = if ceiling_hz < 5800.0 {
                    (
                        1200.0_f64.max(ceiling_hz - 3500.0),
                        2400.0_f64.max(ceiling_hz - 1500.0),
                        2800.0_f64.max(ceiling_hz - 1200.0),
                        2200.0_f64.max(ceiling_hz - 2200.0),
                    )
                } else {
                    (
                        1800.0_f64.max(ceiling_hz - 4000.0),
                        3200.0_f64.max(ceiling_hz - 1800.0),
                        4000.0_f64.max(ceiling_hz - 1200.0),
                        3500.0_f64.max(ceiling_hz - 2200.0),
                    )
                };
                let (pl0, pl1) = freq_slice(freqs, pre_lo_start, Some(pre_lo_end), true);
                let (ph0, ph1) = freq_slice(freqs, pre_hi_start, Some(ceiling_hz), true);
                let (p1a, p1b) = freq_slice(
                    freqs,
                    ceiling_hz + 250.0,
                    Some(hi_post_cap.min(ceiling_hz + 1500.0)),
                    true,
                );
                let (p2a, p2b) = freq_slice(
                    freqs,
                    ceiling_hz + 1500.0,
                    Some(hi_post_cap.min(ceiling_hz + 3500.0)),
                    true,
                );
                if pl1 > pl0 && ph1 > ph0 && p1b > p1a && p2b > p2a {
                    let e_pre_lo = percentile_linear(&power_db_n[pl0..pl1], 75.0);
                    let e_pre_hi = percentile_linear(&power_db_n[ph0..ph1], 75.0);
                    let e_p1 = percentile_linear(&power_db_n[p1a..p1b], 75.0);
                    let e_p2 = percentile_linear(&power_db_n[p2a..p2b], 75.0);
                    let pre_drop = e_pre_lo - e_pre_hi;
                    let step_p1 = e_pre_hi - e_p1;
                    let step_p2 = e_p1 - e_p2;
                    let coarse_edge_grad = coarse_envelope_descent_db_khz(
                        freqs,
                        &power_db_n,
                        edge_lo,
                        hi_post_cap.min(ceiling_hz + 2200.0),
                        1000.0,
                        250.0,
                        75.0,
                    );
                    let coarse_post_grad = coarse_envelope_descent_db_khz(
                        freqs,
                        &power_db_n,
                        ceiling_hz,
                        hi_post_cap,
                        750.0,
                        200.0,
                        50.0,
                    );
                    subceiling_clean_acoustic_decay = if ceiling_hz < 5800.0 {
                        (6.0..=45.0).contains(&pre_drop)
                            && step_p1 < 14.0
                            && step_p2 < 18.0
                            && coarse_edge_grad < 15.0
                            && coarse_post_grad < 11.0
                    } else if ceiling_hz < 13500.0 {
                        ((4.0..=45.0).contains(&pre_drop)
                            && step_p1 < 16.0
                            && step_p2 < 24.0
                            && ((pre_drop >= 6.0
                                && coarse_edge_grad < 18.0
                                && coarse_post_grad < 11.0)
                                || (coarse_edge_grad < 15.0 && coarse_post_grad < 13.5)))
                            || (centroid_hz < 700.0
                                && (2.0..=45.0).contains(&pre_drop)
                                && step_p1 < 6.0
                                && step_p2 < 6.0
                                && coarse_edge_grad < 8.0
                                && coarse_post_grad < 6.0)
                    } else {
                        (6.0..=45.0).contains(&pre_drop)
                            && step_p1 < 16.0
                            && step_p2 < 24.0
                            && coarse_edge_grad < 15.0
                            && coarse_post_grad < 16.0
                    };
                }
            }
        }
    }

    let smooth_acoustic_decay = (centroid_hz > 0.0
        && centroid_hz < 1800.0
        && near_nyq_high
        && ceiling_hz >= 10500.0
        && (gradient_edge < 20.0 || gentle_post_ceiling))
        || subceiling_analog_floor
        || subceiling_clean_acoustic_decay;

    let mut smooth_band_limited_rolloff = false;
    if samplerate <= 48000
        && near_nyq_high
        && (10000.0..0.72 * nyquist).contains(&ceiling_hz)
        && ((0.5..18.0).contains(&gradient_edge) || gentle_post_ceiling)
    {
        let (pl0, pl1) = freq_slice(
            freqs,
            5000.0_f64.max(ceiling_hz - 4500.0),
            Some(6500.0_f64.max(ceiling_hz - 2200.0)),
            true,
        );
        let (ph0, ph1) = freq_slice(
            freqs,
            7500.0_f64.max(ceiling_hz - 1400.0),
            Some(ceiling_hz),
            true,
        );
        let (pf0, pf1) = freq_slice(freqs, ceiling_hz + 1500.0, Some(nyquist * 0.96), true);
        if pl1 > pl0 && ph1 > ph0 && pf1 > pf0 {
            let drop_pre = mean_safe(&power_db_n[pl0..pl1]) - mean_safe(&power_db_n[ph0..ph1]);
            let floor_post = mean_safe(&power_db_n[pf0..pf1]);
            smooth_band_limited_rolloff = (3.5..=42.0).contains(&drop_pre) && floor_post > -125.0;
        }
    }

    let mut native_24bit_hf_tail = false;
    if (44100..=48000).contains(&samplerate) && near_nyq_high && ceiling_hz >= 10500.0 {
        let (hi0, hi1) = freq_slice(freqs, 0.84 * nyquist, Some(0.90 * nyquist), true);
        let (vh0, vh1) = freq_slice(freqs, 0.90 * nyquist, Some(0.94 * nyquist), true);
        let (ac0, ac1) = freq_slice(freqs, 0.925 * nyquist, Some(0.958 * nyquist), true);
        let (st0, st1) = freq_slice(freqs, 0.975 * nyquist, Some(0.995 * nyquist), true);
        if hi1 > hi0 && vh1 > vh0 && ac1 > ac0 && st1 > st0 {
            let e_hi = median_f64(&spectrum_mid_db[hi0..hi1]);
            let e_vhi = median_f64(&spectrum_mid_db[vh0..vh1]);
            let e_acd = median_f64(&spectrum_mid_db[ac0..ac1]);
            let e_stop = median_f64(&spectrum_mid_db[st0..st1]);
            let (stop_lo, stop_hi) = if samplerate == 44100 {
                (-130.0, -105.0)
            } else {
                (-125.0, -90.0)
            };
            native_24bit_hf_tail = (stop_lo..=stop_hi).contains(&e_stop)
                && (e_hi - e_stop) >= 12.0
                && (e_vhi - e_stop) >= 6.0
                && (e_acd - e_stop) >= 2.8
                && e_hi > e_vhi
                && e_vhi > (e_stop + 5.0);
        }
    }

    // Genuine continuous analog-tape / studio high-frequency floor up to Nyquist
    // on 44.1-48 kHz streams: on warm / high-DR analog master transfers, the -60 dB
    // relative ceiling contour can cross early (e.g. 9.6-19 kHz) while real analog
    // tape hiss continues smoothly up to 0.975-0.995 of Nyquist (well above the
    // -93..-96 dBFS 16-bit TPDF floor and lossy stopbands, with no cutoff, no
    // rising noise-shaping ramp, and no sfb21/MDCT sparsification).
    let mut native_24bit_analog_floor = false;
    if (44100..=48000).contains(&samplerate)
        && cutoff.cutoff_class == CutoffClass::NoCutoff
        && ceiling_hz >= 7500.0
        && gradient_edge < 35.0
        && ratio_applies
        && ratio >= 0.15
        && var_high <= 12.0
    {
        let (b1a, b1b) = freq_slice(freqs, 0.72 * nyquist, Some(0.84 * nyquist), true);
        let (b2a, b2b) = freq_slice(freqs, 0.84 * nyquist, Some(0.90 * nyquist), true);
        let (b3a, b3b) = freq_slice(freqs, 0.90 * nyquist, Some(0.94 * nyquist), true);
        let (b4a, b4b) = freq_slice(freqs, 0.975 * nyquist, Some(0.995 * nyquist), true);
        if b1b > b1a && b2b > b2a && b3b > b3a && b4b > b4a {
            let e_b1 = median_f64(&spectrum_mid_db[b1a..b1b]);
            let e_b2 = median_f64(&spectrum_mid_db[b2a..b2b]);
            let e_b3 = median_f64(&spectrum_mid_db[b3a..b3b]);
            let e_b4 = median_f64(&spectrum_mid_db[b4a..b4b]);
            native_24bit_analog_floor = e_b4 > -85.0
                && e_b4 <= -45.0
                && e_b1 >= e_b2 - 1.5
                && e_b2 >= e_b3 - 1.5
                && e_b3 >= e_b4 - 1.5
                && (e_b1 - e_b4) <= 14.0
                && (e_b2 - e_b4) <= 8.0
                && (e_b3 - e_b4) <= 5.0;
        }
    }

    let mut out = Map::new();
    out.insert("error".into(), Value::Null);
    out.insert("techo_hz".into(), json!(ceiling_hz.round_ties_even() as i64));
    out.insert(
        "techo_rel_nyquist".into(),
        json!(if nyquist > 0.0 {
            round_half_even(ceiling_hz / nyquist, 4)
        } else {
            0.0
        }),
    );
    cutoff.write_to_map(&mut out);
    out.insert("ratio".into(), json!(ratio));
    out.insert("ratio_aplica".into(), json!(ratio_applies));
    out.insert("var_alta_db".into(), json!(var_high));
    out.insert("separacion_stereo".into(), json!(sep));
    out.insert("caida_side_agudos_db".into(), json!(asymmetry.side_hf_drop_db));
    out.insert("delta_corte_ms_hz".into(), json!(asymmetry.ms_cutoff_delta_hz));
    out.insert("sospecha_joint_stereo".into(), json!(asymmetry.joint_stereo_suspect));
    out.insert("es_dual_mono".into(), json!(asymmetry.is_dual_mono));
    out.insert("msc_lo".into(), json!(0.0));
    out.insert("msc_hi".into(), json!(0.0));
    out.insert("msc_step_hf".into(), json!(0.0));
    out.insert("ipd_phase_lock_hf".into(), json!(0.0));
    out.insert("stereo_phase_coupling".into(), json!(false));
    hires.write_to_map(&mut out);
    out.insert("gradiente_borde_db_khz".into(), json!(gradient_edge));
    out.insert(
        "centroide_hz".into(),
        json!(if centroid_hz.is_finite() {
            round_half_even(centroid_hz, 1)
        } else {
            0.0
        }),
    );
    out.insert("decaimiento_acustico_suave".into(), json!(smooth_acoustic_decay));
    out.insert("rolloff_banda_limitada_genuina".into(), json!(smooth_band_limited_rolloff));
    out.insert("native_24bit_hf_tail".into(), json!(native_24bit_hf_tail));
    out.insert("native_24bit_analog_floor".into(), json!(native_24bit_analog_floor));
    out.insert("noise_shaped_16_in_24".into(), json!(false));
    out.insert("quiet_hf_slope_db".into(), json!(0.0));
    out.insert("quiet_hf_flatness".into(), json!(0.0));
    out.insert("quiet_hf_floor_dbfs".into(), Value::Null);
    out.insert("nyquist".into(), json!(samplerate / 2));
    out.insert("espectrograma".into(), Value::Null);
    out
}

// ─── PSYCHOACOUSTIC STFT ACCUMULATOR (Vector 2 + sfb21 + exciter + mod20k) ──

struct PsychoSlices {
    gain: f64,
    band_mod_gate_lin: f64,
    band_thr_lin: f64,
    band: (usize, usize),
    mod_sl: Option<((usize, usize), (usize, usize))>,
    sfb_sl: Option<((usize, usize), (usize, usize))>,
    ms_sl: Option<((usize, usize), (usize, usize))>,
    pres_sl: Option<((usize, usize), (usize, usize))>,
    sb_slices: Option<Vec<(usize, usize)>>,
}

/// Computes `mean(10 * log10(max(p, FLOOR_F32)))` using 8-way product grouping
/// (`sum(log10(p_i)) == log10(prod(p_i))`), with automatic per-element fallback
/// if any 8-element product leaves the normal `f64` range `(1e-300, 1e300)`.
#[inline]
fn mean_db_prod8(slice: &[f32]) -> f64 {
    let mut sum_log10 = 0.0_f64;
    let chunks = slice.chunks_exact(8);
    let rem = chunks.remainder();
    for ch in chunks {
        let p0 = ch[0].max(FLOOR_F32) as f64;
        let p1 = ch[1].max(FLOOR_F32) as f64;
        let p2 = ch[2].max(FLOOR_F32) as f64;
        let p3 = ch[3].max(FLOOR_F32) as f64;
        let p4 = ch[4].max(FLOOR_F32) as f64;
        let p5 = ch[5].max(FLOOR_F32) as f64;
        let p6 = ch[6].max(FLOOR_F32) as f64;
        let p7 = ch[7].max(FLOOR_F32) as f64;
        let prod = ((p0 * p1) * (p2 * p3)) * ((p4 * p5) * (p6 * p7));
        if prod > 1e-300 && prod < 1e300 {
            sum_log10 += prod.log10();
        } else {
            sum_log10 += p0.log10()
                + p1.log10()
                + p2.log10()
                + p3.log10()
                + p4.log10()
                + p5.log10()
                + p6.log10()
                + p7.log10();
        }
    }
    for &p in rem {
        sum_log10 += (p.max(FLOOR_F32) as f64).log10();
    }
    (10.0 * sum_log10) / (slice.len() as f64)
}

struct PsychoSummary {
    metrics: Map<String, Value>,
    ms_p95_db: f64,
    ms_dynamic_collapse: bool,
}

struct PsychoacousticStftAccumulator {
    sr: u32,
    fc: Vec<f64>,
    frames: usize,
    frames_with_gap: usize,
    sum_power: Vec<f64>,
    freqs: Vec<f64>,
    e_sfb21: Vec<f64>,
    env_8_14: Vec<f64>,
    env_16_20: Vec<f64>,
    e_16_195: Vec<f64>,
    e_202_218: Vec<f64>,
    ms_excess: Vec<f64>,
    env_4_11: Vec<f64>,
    slices: Option<PsychoSlices>,
}

impl PsychoacousticStftAccumulator {
    const BAND_THRESHOLD_DBFS: f64 = -52.0;
    const START_SUBBAND_HZ: f64 = 13500.0;
    const WIDTH_SUBBAND_HZ: f64 = 600.0;
    const N_SUBBANDS: usize = 10;
    const FALL_GAP_DB: f64 = 22.0;
    const MIN_FRAMES_FC: usize = 8;

    fn new(samplerate: u32) -> Self {
        Self {
            sr: samplerate,
            fc: Vec::new(),
            frames: 0,
            frames_with_gap: 0,
            sum_power: Vec::new(),
            freqs: Vec::new(),
            e_sfb21: Vec::new(),
            env_8_14: Vec::new(),
            env_16_20: Vec::new(),
            e_16_195: Vec::new(),
            e_202_218: Vec::new(),
            ms_excess: Vec::new(),
            env_4_11: Vec::new(),
            slices: None,
        }
    }

    fn init_slices(&mut self, freqs: &[f64], window: &[f32]) -> bool {
        if self.slices.is_some() {
            return true;
        }
        let gain = white_noise_gain(window.len(), window);
        let band = freq_slice(freqs, 4000.0, Some(11000.0), true);
        if band.1 <= band.0 || gain <= 0.0 {
            return false;
        }
        let s16 = freq_slice(freqs, 16000.0, Some(19500.0), true);
        let hi_20 = 21800.0_f64.min((self.sr as f64) * 0.495);
        let s20 = freq_slice(freqs, 20200.0, Some(hi_20), true);
        let mod_sl = if s16.1 > s16.0 && s20.1 > s20.0 {
            Some((s16, s20))
        } else {
            None
        };
        let s8 = freq_slice(freqs, 8000.0, Some(14000.0), true);
        let ssfb = freq_slice(freqs, 16000.0, Some(20500.0), true);
        let sfb_sl = if s8.1 > s8.0 && ssfb.1 > ssfb.0 {
            Some((s8, ssfb))
        } else {
            None
        };
        let smlo = freq_slice(freqs, 2000.0, Some(8000.0), true);
        let smhi = freq_slice(freqs, 13500.0, Some(16500.0), true);
        let ms_sl = if smlo.1 > smlo.0 && smhi.1 > smhi.0 {
            Some((smlo, smhi))
        } else {
            None
        };
        let spres = freq_slice(freqs, 10000.0, Some(14000.0), true);
        let shf = freq_slice(freqs, 11000.0, Some(22050.0_f64.min((self.sr as f64) * 0.49)), true);
        let pres_sl = if spres.1 > spres.0 && shf.1 > shf.0 {
            Some((spres, shf))
        } else {
            None
        };

        let sb_slices = if self.sr >= 39000 {
            let mut v = Vec::with_capacity(Self::N_SUBBANDS);
            let mut ok = true;
            for i in 0..Self::N_SUBBANDS {
                let lo = Self::START_SUBBAND_HZ + (i as f64) * Self::WIDTH_SUBBAND_HZ;
                let hi = lo + Self::WIDTH_SUBBAND_HZ;
                let sl = freq_slice(freqs, lo, Some(hi), false);
                if sl.1 <= sl.0 {
                    ok = false;
                    break;
                }
                v.push(sl);
            }
            if ok {
                Some(v)
            } else {
                None
            }
        } else {
            None
        };

        self.freqs = freqs.to_vec();
        self.sum_power = vec![0.0_f64; freqs.len()];
        self.slices = Some(PsychoSlices {
            gain,
            band_mod_gate_lin: 10.0_f64.powf(-78.0 / 10.0),
            band_thr_lin: 10.0_f64.powf(Self::BAND_THRESHOLD_DBFS / 10.0),
            band,
            mod_sl,
            sfb_sl,
            ms_sl,
            pres_sl,
            sb_slices,
        });
        true
    }

    fn add_frame(
        &mut self,
        power: &[f32],
        freqs: &[f64],
        window: &[f32],
        power_side: Option<&[f32]>,
    ) {
        if !self.init_slices(freqs, window) {
            return;
        }
        let sl = self.slices.as_ref().unwrap();
        let (b0, b1) = sl.band;
        let band_mean_f32: f32 =
            power[b0..b1].iter().copied().sum::<f32>() / ((b1 - b0) as f32);
        let band = (band_mean_f32 as f64) / sl.gain;

        // Upper-band psychoacoustic modulation (-78 dBFS gate).
        if (41000..=48000).contains(&self.sr) {
            if let Some(((a0, a1), (c0, c1))) = sl.mod_sl {
                if band > sl.band_mod_gate_lin {
                    let e16 = mean_db_prod8(&power[a0..a1]);
                    let e20 = mean_db_prod8(&power[c0..c1]);
                    self.e_16_195.push(e16);
                    self.e_202_218.push(e20);
                }
            }
        }

        if band <= sl.band_thr_lin {
            return;
        }

        self.frames += 1;
        for (acc, &p) in self.sum_power.iter_mut().zip(power.iter()) {
            *acc += p as f64;
        }

        let ref_db_f32 = 10.0_f32 * band_mean_f32.max(FLOOR_F32).log10();
        let ref_db_f64 = ref_db_f32 as f64;
        self.env_4_11.push(ref_db_f64);

        if self.sr >= 41000 {
            if let Some(((l0, l1), (h0, h1))) = sl.sfb_sl {
                let m_lo = power[l0..l1].iter().map(|&p| p as f64).sum::<f64>()
                    / ((l1 - l0) as f64);
                let m_hi = power[h0..h1].iter().map(|&p| p as f64).sum::<f64>()
                    / ((h1 - h0) as f64);
                let db_8_14 = 10.0 * m_lo.max(FLOOR_F64).log10();
                let db_16_20 = 10.0 * m_hi.max(FLOOR_F64).log10();
                self.e_sfb21.push(db_16_20 - ref_db_f64);
                self.env_8_14.push(db_8_14);
                self.env_16_20.push(db_16_20);
            }
        }

        if let (Some(ps), Some(((ml0, ml1), (mh0, mh1)))) = (power_side, sl.ms_sl) {
            if self.sr >= 41000 {
                let mut m_lo_sum = 0.0_f64;
                let mut s_lo_sum = 0.0_f64;
                for i in ml0..ml1 {
                    let pm = (power[i] - ps[i]).max(FLOOR_F32) as f64;
                    m_lo_sum += pm;
                    s_lo_sum += ps[i] as f64;
                }
                let mut m_hi_sum = 0.0_f64;
                let mut s_hi_sum = 0.0_f64;
                for i in mh0..mh1 {
                    let pm = (power[i] - ps[i]).max(FLOOR_F32) as f64;
                    m_hi_sum += pm;
                    s_hi_sum += ps[i] as f64;
                }
                let m_lo = 10.0 * (m_lo_sum / ((ml1 - ml0) as f64)).max(FLOOR_F64).log10();
                let s_lo = 10.0 * (s_lo_sum / ((ml1 - ml0) as f64)).max(FLOOR_F64).log10();
                let m_hi = 10.0 * (m_hi_sum / ((mh1 - mh0) as f64)).max(FLOOR_F64).log10();
                let s_hi = 10.0 * (s_hi_sum / ((mh1 - mh0) as f64)).max(FLOOR_F64).log10();
                if m_hi > (ref_db_f64 - 35.0) && (m_lo - s_lo) < 20.0 {
                    self.ms_excess.push((m_hi - s_hi) - (m_lo - s_lo));
                }
            }
        }

        if let Some(((p0, p1), (hf0, hf1))) = sl.pres_sl {
            let pres_mean_f32: f32 =
                power[p0..p1].iter().copied().sum::<f32>() / ((p1 - p0) as f32);
            let pres_db = 10.0_f32 * pres_mean_f32.max(FLOOR_F32).log10();
            if pres_db > (ref_db_f32 - 25.0_f32) {
                let thr_lin = exact_linear_threshold(ref_db_f32 - 60.0_f32);
                if let Some(last_rel) = power[hf0..hf1].iter().rposition(|&p| p > thr_lin) {
                    self.fc.push(freqs[hf0 + last_rel]);
                }
            }
        }

        if let Some(ref sb_slices) = sl.sb_slices {
            let mut sb_db = [0.0_f64; Self::N_SUBBANDS];
            for (j, &(s0, s1)) in sb_slices.iter().enumerate() {
                let m = power[s0..s1].iter().copied().sum::<f32>() / ((s1 - s0) as f32);
                sb_db[j] = 10.0 * (m as f64).max(FLOOR_F64).log10();
            }
            let mut has_gap = false;
            for j in 1..Self::N_SUBBANDS - 1 {
                if sb_db[j] < sb_db[j - 1] - Self::FALL_GAP_DB
                    && sb_db[j] < sb_db[j + 1] - Self::FALL_GAP_DB
                {
                    has_gap = true;
                    break;
                }
            }
            if has_gap {
                self.frames_with_gap += 1;
            }
        }
    }

    fn summary(&self) -> PsychoSummary {
        let mut iqr = if self.fc.len() >= Self::MIN_FRAMES_FC
            && self.fc.iter().all(|v| v.is_finite())
        {
            percentile_linear(&self.fc, 75.0) - percentile_linear(&self.fc, 25.0)
        } else {
            0.0
        };
        let mut ratio = if self.frames > 0 {
            (self.frames_with_gap as f64) / (self.frames as f64)
        } else {
            0.0
        };

        // Vector 5: libopus 20.00 kHz cliff.
        let mut fall_opus = 0.0_f64;
        let mut opus_suspicion = false;
        if !self.sum_power.is_empty()
            && !self.freqs.is_empty()
            && self.frames >= Self::MIN_FRAMES_FC
            && self.sr >= 41000
        {
            let mean: Vec<f64> = self
                .sum_power
                .iter()
                .map(|&s| s / (self.frames as f64))
                .collect();
            let level_db = |lo: f64, hi: f64| -> f64 {
                let (a, b) = freq_slice(&self.freqs, lo, Some(hi), false);
                if b <= a {
                    return -300.0;
                }
                let m = mean[a..b].iter().sum::<f64>() / ((b - a) as f64);
                10.0 * m.max(FLOOR_F64).log10()
            };
            let low = level_db(18000.0, 19700.0);
            let before = level_db(19700.0, 19850.0);
            let after = level_db(20150.0, 20300.0);
            fall_opus = before - after;
            let (pl0, pl1) = freq_slice(&self.freqs, 18000.0, Some(19700.0), true);
            let is_flat = if pl1 - pl0 > 8 {
                let curve: Vec<f64> = mean[pl0..pl1]
                    .iter()
                    .map(|&m| 10.0 * m.max(FLOOR_F64).log10())
                    .collect();
                (percentile_linear(&curve, 95.0) - percentile_linear(&curve, 5.0)) < 6.0
            } else {
                false
            };
            opus_suspicion = fall_opus > 45.0 && is_flat && after < low - 40.0;
            if !opus_suspicion && (41000..=48000).contains(&self.sr) {
                let pre_drop_20k = level_db(18000.0, 19000.0) - level_db(19650.0, 19850.0);
                let cliff_20k = level_db(19650.0, 19850.0) - level_db(20200.0, 20450.0);
                let post_drop_20k = level_db(20450.0, 20900.0) - level_db(21100.0, 21850.0);
                let opus_flat_shelf = pre_drop_20k <= 4.2
                    && cliff_20k >= 10.5
                    && cliff_20k >= 3.0 * pre_drop_20k.max(0.8)
                    && (post_drop_20k.abs() <= 1.8
                        || (cliff_20k >= 27.0
                            && (0.0..=9.0).contains(&post_drop_20k)
                            && cliff_20k >= 3.3 * post_drop_20k));
                if opus_flat_shelf {
                    opus_suspicion = true;
                    fall_opus = fall_opus.max(cliff_20k);
                }
            }
        }

        // sfb21 islands.
        let mut sfb21_gap_db = 0.0_f64;
        let mut ratio_off = 0.0_f64;
        let mut islands_sfb21 = false;
        if self.e_sfb21.len() >= 24
            && self.e_sfb21.iter().all(|v| v.is_finite())
            && self.env_16_20.iter().all(|v| v.is_finite())
        {
            sfb21_gap_db =
                percentile_linear(&self.e_sfb21, 90.0) - percentile_linear(&self.e_sfb21, 10.0);
            let abs_gap_sfb21 = if self.env_16_20.len() >= 24 {
                percentile_linear(&self.env_16_20, 90.0)
                    - percentile_linear(&self.env_16_20, 10.0)
            } else {
                sfb21_gap_db
            };
            let n_off = self.e_sfb21.iter().filter(|&&v| v < -55.0).count();
            ratio_off = (n_off as f64) / (self.e_sfb21.len() as f64);
            islands_sfb21 =
                sfb21_gap_db > 28.0 && abs_gap_sfb21 >= 12.0 && (0.25..=0.85).contains(&ratio_off);
        }

        // Harmonic exciter / SBR.
        let mut corr_env = 0.0_f64;
        let mut notch_db = 0.0_f64;
        let mut exciter_suspicion = false;
        if self.env_8_14.len() >= 24
            && !self.sum_power.is_empty()
            && !self.freqs.is_empty()
            && self.sr >= 41000
        {
            if self.env_8_14.iter().all(|v| v.is_finite())
                && self.env_16_20.iter().all(|v| v.is_finite())
                && std_ddof0(&self.env_8_14) > 1.5
                && std_ddof0(&self.env_16_20) > 1.5
            {
                corr_env = pearson_corrcoef(&self.env_8_14, &self.env_16_20);
            }
            let curve_db: Vec<f64> = self
                .sum_power
                .iter()
                .map(|&s| 10.0 * (s / (self.frames as f64)).max(FLOOR_F64).log10())
                .collect();
            let (pre0, pre1) = freq_slice(&self.freqs, 14500.0, Some(15800.0), true);
            let (post0, post1) = freq_slice(&self.freqs, 16200.0, Some(17500.0), true);
            let (n0, n1) = freq_slice(&self.freqs, 14800.0, Some(16500.0), true);
            let (fl0, fl1) = freq_slice(&self.freqs, 13500.0, Some(14800.0), false);
            let fh0 = self.freqs.partition_point(|&f| f <= 16500.0);
            let fh1 = self.freqs.partition_point(|&f| f <= 18500.0);
            let jump_band = if pre1 > pre0 && post1 > post0 {
                mean_safe(&curve_db[pre0..pre1]) - mean_safe(&curve_db[post0..post1])
            } else {
                0.0
            };
            let prof_notch = if n1 > n0 && fl1 > fl0 && fh1 > fh0 {
                let flank_level =
                    0.5 * (mean_safe(&curve_db[fl0..fl1]) + mean_safe(&curve_db[fh0..fh1]));
                let min_n = curve_db[n0..n1]
                    .iter()
                    .copied()
                    .fold(f64::INFINITY, f64::min);
                flank_level - min_n
            } else {
                0.0
            };
            notch_db = 0.0_f64.max(jump_band).max(prof_notch);
            exciter_suspicion = corr_env > 0.92 && notch_db >= 15.0;
        }

        // Upper-band psychoacoustic modulation (>20 kHz).
        let mut drp_med = 0.0_f64;
        let mut drp_iqr = 0.0_f64;
        let mut psycho_mod_20k = false;
        if self.e_16_195.len() >= 16 && (41000..=48000).contains(&self.sr)
            && self.e_16_195.iter().all(|v| v.is_finite())
                && self.e_202_218.iter().all(|v| v.is_finite())
            {
                let drp: Vec<f64> = self
                    .e_16_195
                    .iter()
                    .zip(self.e_202_218.iter())
                    .map(|(&a, &b)| a - b)
                    .collect();
                drp_med = median_f64(&drp);
                drp_iqr = percentile_linear(&drp, 95.0) - percentile_linear(&drp, 5.0);
                let top_iqr = percentile_linear(&self.e_202_218, 95.0)
                    - percentile_linear(&self.e_202_218, 5.0);
                let drp_mean = mean_safe(&drp);
                psycho_mod_20k = (drp_iqr >= 16.0 && top_iqr >= 16.0 && drp_med >= 42.0)
                    || (drp_iqr >= 10.0 && top_iqr >= 5.0 && drp_med >= 52.0)
                    || (drp_iqr >= 34.0 && top_iqr >= 34.0 && drp_med.max(drp_mean) >= 24.0)
                    || (drp_med >= 48.0 && drp_iqr >= 12.0 && iqr > 550.0);

                if psycho_mod_20k
                    && iqr <= 350.0
                    && !islands_sfb21
                    && ratio <= 0.05
                    && drp_med < 48.0
                    && drp_iqr < 28.0
                {
                    if !opus_suspicion && median_f64(&self.e_202_218) < -122.0 && drp_iqr < 27.5 {
                        psycho_mod_20k = false;
                    } else {
                        let med16 = median_f64(&self.e_16_195);
                        let drp_hi: Vec<f64> = self
                            .e_16_195
                            .iter()
                            .zip(drp.iter())
                            .filter(|&(&a, _)| a >= med16)
                            .map(|(_, &d)| d)
                            .collect();
                        if drp_hi.len() >= 8
                            && std_ddof0(&self.e_16_195) > 1.5
                            && std_ddof0(&drp) > 1.5
                        {
                            let loud_spread = percentile_linear(&drp_hi, 90.0)
                                - percentile_linear(&drp_hi, 10.0);
                            let corr_16_drp = pearson_corrcoef(&self.e_16_195, &drp);
                            if loud_spread < 13.0 && corr_16_drp.is_finite() && corr_16_drp > 0.40 {
                                psycho_mod_20k = false;
                            }
                        }
                    }
                }
            }

        // Dynamic M/S collapse.
        let mut ms_p95_db = 0.0_f64;
        let mut ms_dynamic_collapse = false;
        if self.ms_excess.len() >= 16 && self.ms_excess.iter().all(|v| v.is_finite()) {
            let ms_p95 = percentile_linear(&self.ms_excess, 95.0);
            let ms_iqr =
                percentile_linear(&self.ms_excess, 90.0) - percentile_linear(&self.ms_excess, 10.0);
            ms_p95_db = ms_p95;
            ms_dynamic_collapse = ms_p95 > 20.0 && ms_iqr > 10.0;
        }

        // Phase 13: Spectral stationarity guard.
        let mut is_stationary = false;
        if self.env_4_11.len() >= 16
            && !self.sum_power.is_empty()
            && !self.freqs.is_empty()
            && self.frames >= 16
        {
            let std_env = if self.env_4_11.iter().all(|v| v.is_finite()) {
                std_ddof0(&self.env_4_11)
            } else {
                99.0
            };
            if std_env < 5.5 {
                let (hb0, hb1) = freq_slice(
                    &self.freqs,
                    13500.0,
                    Some(19500.0_f64.min((self.sr as f64) * 0.45)),
                    true,
                );
                if hb1 - hb0 >= 16 {
                    let hb_db: Vec<f64> = self.sum_power[hb0..hb1]
                        .iter()
                        .map(|&s| 10.0 * (s / (self.frames as f64)).max(FLOOR_F64).log10())
                        .collect();
                    let crest_hb =
                        percentile_linear(&hb_db, 95.0) - percentile_linear(&hb_db, 50.0);
                    if (std_env < 1.8 && crest_hb >= 12.0) || crest_hb >= 14.5 {
                        is_stationary = true;
                        ratio = 0.0;
                        islands_sfb21 = false;
                        psycho_mod_20k = false;
                        iqr = iqr.min(350.0);
                        ms_dynamic_collapse = false;
                    }
                }
            }
        }

        let mut metrics = Map::new();
        metrics.insert(
            "iqr_corte_hz".into(),
            json!(if iqr.is_finite() { round_half_even(iqr, 1) } else { 0.0 }),
        );
        metrics.insert(
            "ratio_huecos_mdct".into(),
            json!(if ratio.is_finite() { round_half_even(ratio, 4) } else { 0.0 }),
        );
        metrics.insert(
            "caida_opus_20k_db".into(),
            json!(if fall_opus.is_finite() { round_half_even(fall_opus, 2) } else { 0.0 }),
        );
        metrics.insert("sospecha_corte_opus_20k".into(), json!(opus_suspicion));
        metrics.insert(
            "brecha_p90_p10_agudos_db".into(),
            json!(if sfb21_gap_db.is_finite() { round_half_even(sfb21_gap_db, 2) } else { 0.0 }),
        );
        metrics.insert(
            "ratio_apagado_sfb21".into(),
            json!(if ratio_off.is_finite() { round_half_even(ratio_off, 4) } else { 0.0 }),
        );
        metrics.insert("islas_mdct_sfb21".into(), json!(islands_sfb21));
        metrics.insert(
            "corr_env_excitador".into(),
            json!(if corr_env.is_finite() { round_half_even(corr_env, 4) } else { 0.0 }),
        );
        metrics.insert(
            "muesca_excitador_db".into(),
            json!(if notch_db.is_finite() { round_half_even(notch_db, 2) } else { 0.0 }),
        );
        metrics.insert("sospecha_excitador_armonico".into(), json!(exciter_suspicion));
        metrics.insert(
            "caida_modulacion_20k_db".into(),
            json!(if drp_med.is_finite() { round_half_even(drp_med, 2) } else { 0.0 }),
        );
        metrics.insert(
            "brecha_modulacion_20k_db".into(),
            json!(if drp_iqr.is_finite() { round_half_even(drp_iqr, 2) } else { 0.0 }),
        );
        metrics.insert("modulacion_psicoacustica_20k".into(), json!(psycho_mod_20k));
        metrics.insert("es_estacionario".into(), json!(is_stationary));

        PsychoSummary {
            metrics,
            ms_p95_db,
            ms_dynamic_collapse,
        }
    }
}

// ─── STEREO PHASE COUPLING (`_analyze_stereo_phase_coupling`) ────────────────

fn analyze_stereo_phase_coupling(
    freqs: &[f64],
    sum_l64: &[f64],
    sum_r64: &[f64],
    sum_cross_re: &[f64],
    sum_cross_im: &[f64],
    samplerate: u32,
    is_dual_mono: bool,
    is_stationary: bool,
) -> Map<String, Value> {
    let mut neutral = Map::new();
    neutral.insert("msc_lo".into(), json!(0.0));
    neutral.insert("msc_hi".into(), json!(0.0));
    neutral.insert("msc_step_hf".into(), json!(0.0));
    neutral.insert("ipd_phase_lock_hf".into(), json!(0.0));
    neutral.insert("stereo_phase_coupling".into(), json!(false));

    if samplerate < 32000 || freqs.len() < 32 {
        return neutral;
    }
    let df = freqs[1] - freqs[0];
    if df <= 0.0 {
        return neutral;
    }
    let (lo0, lo1) = freq_slice(freqs, 2000.0, Some(6000.0), true);
    let (hd0, hd1) = freq_slice(
        freqs,
        10000.0,
        Some(16000.0_f64.min((samplerate as f64) * 0.42)),
        true,
    );
    if lo1 <= lo0 || hd1 <= hd0 {
        return neutral;
    }

    let n = freqs.len();
    let mut msc = Vec::with_capacity(n);
    for i in 0..n {
        let denom = (sum_l64[i] * sum_r64[i]).max(1e-30);
        let num = sum_cross_re[i] * sum_cross_re[i] + sum_cross_im[i] * sum_cross_im[i];
        msc.push((num / denom).clamp(0.0, 1.0));
    }
    let msc_lo_2_6 = median_f64(&msc[lo0..lo1]);

    let w_bins = ((1000.0 / df).round_ties_even() as usize).max(4);
    let gap_bins = ((1500.0 / df).round_ties_even() as usize).max(w_bins);
    let f_scan_hi = 18500.0_f64.min((samplerate as f64) * 0.43);
    let k_lo = (6000.0 / df).round_ties_even() as usize;
    let k_hi_raw = ((f_scan_hi / df).round_ties_even() as usize).saturating_sub(w_bins);
    let k_hi = k_hi_raw.min(n.saturating_sub(w_bins));
    if k_hi <= k_lo + gap_bins {
        return neutral;
    }

    let mut cs = vec![0.0_f64; n + 1];
    for i in 0..n {
        cs[i + 1] = cs[i] + msc[i];
    }
    let inv_w = 1.0 / (w_bins as f64);
    let avg_len = n - w_bins + 1;
    let avg_1k: Vec<f64> = (0..avg_len).map(|i| (cs[i + w_bins] - cs[i]) * inv_w).collect();

    let n_steps = k_hi - gap_bins - k_lo;
    if n_steps == 0 || k_hi > avg_len {
        return neutral;
    }

    let mut best_idx = 0usize;
    let mut best_step = f64::NEG_INFINITY;
    for i in 0..n_steps {
        let step = avg_1k[k_lo + gap_bins + i] - avg_1k[k_lo + i];
        if step > best_step {
            best_step = step;
            best_idx = i;
        }
    }
    let pre_msc = avg_1k[k_lo + best_idx];
    let post_msc = avg_1k[k_lo + gap_bins + best_idx];
    let k_post_start = k_lo + best_idx + gap_bins;
    let post_span = ((2000.0 / df).round_ties_even() as usize).max(w_bins);
    let k_post_end = (k_post_start + post_span).min(n);
    if k_post_end <= k_post_start + 2 {
        return neutral;
    }

    let sine_vals: Vec<f64> = (k_post_start..k_post_end)
        .map(|i| sum_cross_im[i].atan2(sum_cross_re[i]).sin().abs())
        .collect();
    let sine_ipd_med = median_f64(&sine_vals);
    let phase_lock = (1.0 - sine_ipd_med).clamp(0.0, 1.0);
    if !(msc_lo_2_6.is_finite()
        && post_msc.is_finite()
        && best_step.is_finite()
        && sine_ipd_med.is_finite())
    {
        return neutral;
    }

    let detected = !is_dual_mono
        && !is_stationary
        && msc_lo_2_6 < 0.35
        && pre_msc < 0.35
        && post_msc > 0.85
        && best_step > 0.60
        && sine_ipd_med < 0.08;

    let mut out = Map::new();
    out.insert("msc_lo".into(), json!(round_half_even(pre_msc, 4)));
    out.insert("msc_hi".into(), json!(round_half_even(post_msc, 4)));
    out.insert("msc_step_hf".into(), json!(round_half_even(best_step, 4)));
    out.insert("ipd_phase_lock_hf".into(), json!(round_half_even(phase_lock, 4)));
    out.insert("stereo_phase_coupling".into(), json!(detected));
    out
}

// ─── STREAMING SPECTRAL ACCUMULATOR (`_SpectralAccumulator`) ─────────────────

#[derive(Clone)]
pub(crate) struct SelectedBlock {
    pub(crate) e_diff: f64,
    pub(crate) index: usize,
    pub(crate) start: u64,
    pub(crate) channels: usize,
    /// Interleaved `f32` audio scaled by `int_scale as f32`.
    pub(crate) audio: Vec<f32>,
}

impl SelectedBlock {
    pub(crate) fn n_frames(&self) -> usize {
        self.audio.len() / self.channels.max(1)
    }

    /// Tuple order matching Python `(e_diff, -index)`.
    fn heap_key_gt(&self, other_e_diff: f64, other_index: usize) -> bool {
        if self.e_diff != other_e_diff {
            self.e_diff > other_e_diff
        } else {
            // Larger -index means smaller index wins.
            self.index < other_index
        }
    }
}

struct UnclippedBlock {
    tier: u8,
    neg_clip_frac: f64,
    e_diff: f64,
    index: usize,
    _start: u64,
    channels: usize,
    audio: Vec<f32>,
}

impl UnclippedBlock {
    fn key_gt(&self, other: &(u8, f64, f64, usize)) -> bool {
        if self.tier != other.0 {
            return self.tier > other.0;
        }
        if self.neg_clip_frac != other.1 {
            return self.neg_clip_frac > other.1;
        }
        if self.e_diff != other.2 {
            return self.e_diff > other.2;
        }
        self.index < other.3
    }
}

fn select_multichannel_layout(chosen: &[SelectedBlock]) -> (Vec<usize>, Vec<usize>) {
    let n_ch = chosen.iter().map(|b| b.channels).max().unwrap_or(1);
    let mut ch_energy = vec![0.0_f64; n_ch];
    let mut total_frames = 0usize;
    for blk in chosen {
        let nf = blk.n_frames();
        let cols = n_ch.min(blk.channels);
        for frame in blk.audio.chunks_exact(blk.channels) {
            for ch in 0..cols {
                let v = frame[ch] as f64;
                ch_energy[ch] += v * v;
            }
        }
        total_frames += nf;
    }
    if total_frames > 0 {
        for e in &mut ch_energy {
            *e /= total_frames as f64;
        }
    }
    let max_e = ch_energy.iter().copied().fold(0.0_f64, f64::max);
    if max_e <= 1e-26 {
        let pair = if n_ch >= 2 { vec![0, 1] } else { vec![0] };
        return (Vec::new(), pair);
    }

    let mut candidates: Vec<usize> = (0..n_ch).collect();
    if matches!(n_ch, 6..=8) {
        let non_lfe: Vec<usize> = candidates.iter().copied().filter(|&c| c != 3).collect();
        let non_lfe_max = non_lfe
            .iter()
            .map(|&c| ch_energy[c])
            .fold(0.0_f64, f64::max);
        if non_lfe_max > 1e-24 && non_lfe_max >= 1e-4 * max_e {
            candidates = non_lfe;
        }
    }
    let cand_max = candidates
        .iter()
        .map(|&c| ch_energy[c])
        .fold(0.0_f64, f64::max);
    let thresh = 1e-26_f64.max(1e-7 * cand_max);
    let mut active: Vec<usize> = candidates
        .iter()
        .copied()
        .filter(|&c| ch_energy[c] >= thresh)
        .collect();
    if active.is_empty() {
        let mut best = 0;
        for i in 1..n_ch {
            if ch_energy[i] > ch_energy[best] {
                best = i;
            }
        }
        active.push(best);
    }

    let pair = if active.len() == 1 {
        vec![active[0]]
    } else if active.contains(&0)
        && active.contains(&1)
        && ch_energy[0].min(ch_energy[1]) >= 1e-4 * cand_max
    {
        vec![0, 1]
    } else {
        let mut ranked = active.clone();
        ranked.sort_by(|&a, &b| ch_energy[b].total_cmp(&ch_energy[a]));
        vec![ranked[0], ranked[1]]
    };
    (active, pair)
}

pub struct SpectralAccumulator {
    sr: u32,
    channels: usize,
    bits: u32,
    scale_f64: f64,
    scale_f32: f32,
    k: usize,
    max_sample: Option<u64>,
    track_quiet_24: bool,
    selected: Vec<SelectedBlock>,
    backup: Option<(f64, SelectedBlock)>,
    quiet_block: Option<(f64, Vec<f32>)>,
    unclipped_block: Option<UnclippedBlock>,
    saw_clipping: bool,
    index: usize,
    last_mono: Option<f64>,
}

impl SpectralAccumulator {
    pub fn new(
        samplerate: u32,
        channels: usize,
        bits_per_sample: u32,
        mode: SpectralMode,
        seconds: Option<f64>,
    ) -> Self {
        let scale_f64 = 1.0 / ((1u64 << bits_per_sample.saturating_sub(1)) as f64);
        let max_sample = if mode == SpectralMode::Seconds {
            let s = seconds.unwrap_or(15.0).max(1.0);
            Some((s * (samplerate as f64)).round_ties_even() as u64)
        } else {
            None
        };
        Self {
            sr: samplerate,
            channels: channels.max(1),
            bits: bits_per_sample,
            scale_f64,
            scale_f32: scale_f64 as f32,
            k: needed_active_blocks(samplerate, mode, seconds),
            max_sample,
            track_quiet_24: bits_per_sample > 16 && (41000..=48000).contains(&samplerate),
            selected: Vec::new(),
            backup: None,
            quiet_block: None,
            unclipped_block: None,
            saw_clipping: false,
            index: 0,
            last_mono: None,
        }
    }

    pub fn add_interleaved_i32(&mut self, samples: &[i32], n_frames: usize, start: u64) {
        if n_frames == 0 {
            return;
        }
        let n_ch = self.channels;
        let effective_frames = if let Some(max_s) = self.max_sample {
            if start >= max_s {
                return;
            }
            ((max_s - start) as usize).min(n_frames)
        } else {
            n_frames
        };
        if effective_frames == 0 {
            return;
        }
        let slice = &samples[..effective_frames * n_ch];

        let (rms_db, e_diff, last_m) =
            activity_score_i32(slice, n_ch, self.scale_f64, self.last_mono);
        self.last_mono = Some(last_m);

        let idx = self.index;
        self.index += 1;

        let needs_backup = match &self.backup {
            None => true,
            Some((best_rms, _)) => rms_db > *best_rms,
        };
        let above_gate = rms_db > ACTIVE_RMS_THRESHOLD_DB;
        let worst_pos = if self.selected.len() >= self.k {
            let mut wp = 0usize;
            for i in 1..self.selected.len() {
                // Find minimum by (e_diff, -index) -> smallest e_diff, or largest index on tie.
                if self.selected[wp].heap_key_gt(self.selected[i].e_diff, self.selected[i].index) {
                    wp = i;
                }
            }
            Some(wp)
        } else {
            None
        };
        let needs_heap = above_gate
            && match worst_pos {
                None => true,
                Some(wp) => {
                    let w = &self.selected[wp];
                    if e_diff != w.e_diff {
                        e_diff > w.e_diff
                    } else {
                        idx < w.index
                    }
                }
            };

        let needs_quiet = self.track_quiet_24
            && effective_frames >= 8192
            && (-92.0..=-40.0).contains(&rms_db)
            && match &self.quiet_block {
                None => true,
                Some((q_rms, _)) => rms_db < *q_rms,
            };

        let mut needs_unclip = false;
        let mut unclip_cand: Option<(u8, f64, f64, usize)> = None;
        if self.sr >= 41000 && effective_frames >= 24576 && rms_db > -38.0 {
            let thr_clip = 0.995 / self.scale_f64.abs();
            // Exact integer threshold matching `|s as f64| >= thr_clip`.
            let thr_clip_u32 = thr_clip.ceil().min(u32::MAX as f64) as u32;
            let mut n_clip = 0usize;
            for &s in slice {
                if s.unsigned_abs() >= thr_clip_u32 {
                    n_clip += 1;
                }
            }
            let clip_frac = (n_clip as f64) / (slice.len().max(1) as f64);
            if clip_frac >= 0.0005 {
                self.saw_clipping = true;
            }
            if clip_frac < 0.08 {
                let tier = if n_clip == 0 {
                    2
                } else if clip_frac < 0.01 {
                    1
                } else {
                    0
                };
                let cand = (tier, -clip_frac, e_diff, idx);
                let better = match &self.unclipped_block {
                    None => true,
                    Some(prev) => !prev.key_gt(&cand),
                };
                if better {
                    needs_unclip = true;
                    unclip_cand = Some(cand);
                }
            }
        }

        if !needs_backup && !needs_heap && !needs_quiet && !needs_unclip {
            return;
        }

        let sf32 = self.scale_f32;
        let audio: Vec<f32> = slice.iter().map(|&s| (s as f32) * sf32).collect();

        if needs_backup {
            self.backup = Some((
                rms_db,
                SelectedBlock {
                    e_diff,
                    index: idx,
                    start,
                    channels: n_ch,
                    audio: audio.clone(),
                },
            ));
        }
        if needs_quiet {
            self.quiet_block = Some((rms_db, audio.clone()));
        }
        if needs_unclip {
            if let Some((tier, neg_cf, ed, i)) = unclip_cand {
                self.unclipped_block = Some(UnclippedBlock {
                    tier,
                    neg_clip_frac: neg_cf,
                    e_diff: ed,
                    index: i,
                    _start: start,
                    channels: n_ch,
                    audio: audio.clone(),
                });
            }
        }
        if needs_heap {
            let entry = SelectedBlock {
                e_diff,
                index: idx,
                start,
                channels: n_ch,
                audio,
            };
            if let Some(wp) = worst_pos {
                self.selected[wp] = entry;
            } else {
                self.selected.push(entry);
            }
        }
    }

    pub fn finalize_3a(&mut self) -> Map<String, Value> {
        let mut chosen: Vec<SelectedBlock> = if !self.selected.is_empty() {
            std::mem::take(&mut self.selected)
        } else if let Some((_, b)) = self.backup.take() {
            vec![b]
        } else {
            let mut err = Map::new();
            err.insert("error".into(), json!("could not analyze the spectrum"));
            return err;
        };
        chosen.sort_by_key(|b| b.index);

        let is_multichannel = chosen.iter().any(|b| b.channels > 2);
        let (mc_active, mc_pair, effective_stereo) = if is_multichannel {
            let (act, pair) = select_multichannel_layout(&chosen);
            if act.is_empty() {
                let mut err = Map::new();
                err.insert(
                    "error".into(),
                    json!("insufficient signal energy for spectral analysis"),
                );
                return err;
            }
            let st = act.len() >= 2;
            (act, pair, st)
        } else {
            let st = self.channels >= 2;
            let pair = if st { vec![0, 1] } else { vec![0] };
            (Vec::new(), pair, st)
        };

        let lengths: Vec<usize> = chosen.iter().map(|b| b.n_frames()).collect();
        let total_samples: usize = lengths.iter().sum();
        let max_len = lengths.iter().copied().max().unwrap_or(0);
        let mut nperseg = (total_samples / 8).clamp(256, 4096);
        nperseg = nperseg.min(max_len).max(32);
        let hop = (nperseg / 8).max(1);

        let window = periodic_hann_f32(nperseg);
        let sum_w: f64 = window.iter().map(|&w| w as f64).sum();
        let scale = (1.0 / sum_w) as f32;
        let scaled_window: Vec<f32> = window.iter().map(|&w| w * scale).collect();
        let gain_noise = white_noise_gain(nperseg, &window);

        let frames_est: usize = lengths
            .iter()
            .filter(|&&n| n >= nperseg)
            .map(|&n| (n - nperseg) / hop + 1)
            .sum();
        if frames_est == 0 {
            let mut err = Map::new();
            err.insert("error".into(), json!("could not analyze the spectrum"));
            return err;
        }

        let n_bins = nperseg / 2 + 1;
        let freqs: Vec<f64> = (0..n_bins)
            .map(|k| (k as f64) * (self.sr as f64) / (nperseg as f64))
            .collect();

        let r2c = RealFftPlan::new(nperseg);
        let mut fft_in = vec![0.0_f32; nperseg];
        let mut fft_in_r = vec![0.0_f32; nperseg];
        let mut fft_scratch = r2c.make_scratch();

        let mut sum_l = vec![0.0_f64; n_bins];
        let mut sum_r = vec![0.0_f64; n_bins];
        let mut sum_total = vec![0.0_f64; n_bins];
        let mut sum_mid = vec![0.0_f64; n_bins];
        let mut sum_side = vec![0.0_f64; n_bins];
        let mut sum_l64 = vec![0.0_f64; n_bins];
        let mut sum_r64 = vec![0.0_f64; n_bins];
        let mut sum_cross_re = vec![0.0_f64; n_bins];
        let mut sum_cross_im = vec![0.0_f64; n_bins];

        let track_hires_unclip = self.sr >= 88200;
        let mut sum_mid_unclip = if track_hires_unclip {
            vec![0.0_f64; n_bins]
        } else {
            Vec::new()
        };
        let mut frames_unclip = 0usize;
        let mut frames_clipped = 0usize;

        let mut psycho = PsychoacousticStftAccumulator::new(self.sr);
        let mut frames = 0usize;

        let mut zl = vec![Complex32::new(0.0, 0.0); n_bins];
        let mut zr = vec![Complex32::new(0.0, 0.0); n_bins];
        let mut p_total_buf = vec![0.0_f32; n_bins];
        let mut p_side_buf = vec![0.0_f32; n_bins];

        for blk in &chosen {
            let nf = blk.n_frames();
            if nf < nperseg {
                continue;
            }
            let n_frames_blk = (nf - nperseg) / hop + 1;
            let n_ch = blk.channels;

            if is_multichannel {
                let n_act = mc_active.len();
                let inv_act = 1.0_f32 / (n_act as f32);
                let mut z_ch: Vec<Vec<Complex32>> =
                    (0..n_act).map(|_| vec![Complex32::new(0.0, 0.0); n_bins]).collect();
                let p0_pos = mc_active.iter().position(|&c| c == mc_pair[0]);
                let p1_pos = if effective_stereo {
                    mc_active.iter().position(|&c| c == mc_pair[1])
                } else {
                    None
                };

                for f_idx in 0..n_frames_blk {
                    let base = f_idx * hop;
                    p_total_buf.fill(0.0);
                    for (pos, &ch) in mc_active.iter().enumerate() {
                        for k in 0..nperseg {
                            fft_in[k] = blk.audio[(base + k) * n_ch + ch] * scaled_window[k];
                        }
                        r2c.process(&fft_in, &mut z_ch[pos], &mut fft_scratch);
                        for b in 0..n_bins {
                            let c = z_ch[pos][b];
                            let p = (c.re * c.re + c.im * c.im).max(FLOOR_F32);
                            p_total_buf[b] += p;
                        }
                    }
                    for b in 0..n_bins {
                        p_total_buf[b] *= inv_act;
                    }

                    if effective_stereo {
                        let (i0, i1) = (p0_pos.unwrap(), p1_pos.unwrap());
                        for b in 0..n_bins {
                            let cl = z_ch[i0][b];
                            let cr = z_ch[i1][b];
                            let rl = cl.re * cl.re + cl.im * cl.im;
                            let rr = cr.re * cr.re + cr.im * cr.im;
                            sum_l[b] += rl.max(FLOOR_F32) as f64;
                            sum_r[b] += rr.max(FLOOR_F32) as f64;
                            sum_l64[b] += rl as f64;
                            sum_r64[b] += rr as f64;
                            sum_cross_re[b] += (cl.re * cr.re + cl.im * cr.im) as f64;
                            sum_cross_im[b] += (cl.im * cr.re - cl.re * cr.im) as f64;

                            let s_re = 0.5_f32 * (cl.re - cr.re);
                            let s_im = 0.5_f32 * (cl.im - cr.im);
                            let rs = s_re * s_re + s_im * s_im;
                            let rm = (0.5_f32 * (rl + rr) - rs).max(0.0_f32).max(FLOOR_F32);
                            let rs_f = rs.max(FLOOR_F32);
                            sum_mid[b] += rm as f64;
                            sum_side[b] += rs_f as f64;
                            p_side_buf[b] = rs_f;
                            sum_total[b] += p_total_buf[b] as f64;
                        }
                        psycho.add_frame(&p_total_buf, &freqs, &window, Some(&p_side_buf));
                    } else {
                        for b in 0..n_bins {
                            sum_l[b] += p_total_buf[b] as f64;
                        }
                        psycho.add_frame(&p_total_buf, &freqs, &window, None);
                    }
                }
            } else if effective_stereo && n_ch >= 2 {
                let inv_nperseg = 1.0_f32 / (nperseg as f32);
                for f_idx in 0..n_frames_blk {
                    let base = f_idx * hop;
                    let mut pk = 0.0_f32;
                    let mut sum_sq_l = 0.0_f32;
                    let mut sum_sq_r = 0.0_f32;

                    // Single contiguous pass over the interleaved frame: deinterleaves & windows
                    // both L and R while tracking peak + RMS for Hi-Res unclipped detection.
                    if n_ch == 2 {
                        let frame_slice = &blk.audio[base * 2..(base + nperseg) * 2];
                        if track_hires_unclip {
                            for (k, pair) in frame_slice.as_chunks::<2>().0.iter().enumerate() {
                                let sl = pair[0];
                                let sr_s = pair[1];
                                let w = scaled_window[k];
                                fft_in[k] = sl * w;
                                fft_in_r[k] = sr_s * w;
                                let al = sl.abs();
                                let ar = sr_s.abs();
                                if al > pk {
                                    pk = al;
                                }
                                if ar > pk {
                                    pk = ar;
                                }
                                sum_sq_l += sl * sl;
                                sum_sq_r += sr_s * sr_s;
                            }
                        } else {
                            for (k, pair) in frame_slice.as_chunks::<2>().0.iter().enumerate() {
                                let w = scaled_window[k];
                                fft_in[k] = pair[0] * w;
                                fft_in_r[k] = pair[1] * w;
                            }
                        }
                    } else {
                        for k in 0..nperseg {
                            let sl = blk.audio[(base + k) * n_ch];
                            let sr_s = blk.audio[(base + k) * n_ch + 1];
                            let w = scaled_window[k];
                            fft_in[k] = sl * w;
                            fft_in_r[k] = sr_s * w;
                            if track_hires_unclip {
                                let al = sl.abs();
                                let ar = sr_s.abs();
                                if al > pk {
                                    pk = al;
                                }
                                if ar > pk {
                                    pk = ar;
                                }
                                sum_sq_l += sl * sl;
                                sum_sq_r += sr_s * sr_s;
                            }
                        }
                    }

                    r2c.process(&fft_in, &mut zl, &mut fft_scratch);
                    r2c.process(&fft_in_r, &mut zr, &mut fft_scratch);

                    for b in 0..n_bins {
                        let cl = zl[b];
                        let cr = zr[b];
                        let rl = cl.re * cl.re + cl.im * cl.im;
                        let rr = cr.re * cr.re + cr.im * cr.im;
                        sum_l[b] += rl.max(FLOOR_F32) as f64;
                        sum_r[b] += rr.max(FLOOR_F32) as f64;
                        sum_l64[b] += rl as f64;
                        sum_r64[b] += rr as f64;
                        sum_cross_re[b] += (cl.re * cr.re + cl.im * cr.im) as f64;
                        sum_cross_im[b] += (cl.im * cr.re - cl.re * cr.im) as f64;

                        let s_re = 0.5_f32 * (cl.re - cr.re);
                        let s_im = 0.5_f32 * (cl.im - cr.im);
                        let rs = s_re * s_re + s_im * s_im;
                        let rm = (0.5_f32 * (rl + rr) - rs).max(0.0_f32).max(FLOOR_F32);
                        let rs_f = rs.max(FLOOR_F32);
                        let pt = rm + rs_f;
                        sum_mid[b] += rm as f64;
                        sum_side[b] += rs_f as f64;
                        sum_total[b] += pt as f64;
                        p_total_buf[b] = pt;
                        p_side_buf[b] = rs_f;
                    }
                    if track_hires_unclip {
                        if pk >= 0.995_f32 {
                            frames_clipped += 1;
                        } else {
                            let rms_u = 0.5_f32 * ((sum_sq_l * inv_nperseg) + (sum_sq_r * inv_nperseg));
                            if rms_u > 1e-4_f32 {
                                for b in 0..n_bins {
                                    let rm = (p_total_buf[b] - p_side_buf[b]).max(FLOOR_F32);
                                    sum_mid_unclip[b] += rm as f64;
                                }
                                frames_unclip += 1;
                            }
                        }
                    }
                    psycho.add_frame(&p_total_buf, &freqs, &window, Some(&p_side_buf));
                }
            } else {
                for f_idx in 0..n_frames_blk {
                    let base = f_idx * hop;
                    for k in 0..nperseg {
                        fft_in[k] = blk.audio[(base + k) * n_ch] * scaled_window[k];
                    }
                    r2c.process(&fft_in, &mut zl, &mut fft_scratch);
                    for b in 0..n_bins {
                        let c = zl[b];
                        let p = (c.re * c.re + c.im * c.im).max(FLOOR_F32);
                        sum_l[b] += p as f64;
                        p_total_buf[b] = p;
                    }
                    if track_hires_unclip {
                        let mut pk = 0.0_f32;
                        let mut sum_sq = 0.0_f32;
                        for k in 0..nperseg {
                            let s = blk.audio[(base + k) * n_ch];
                            let a = s.abs();
                            if a > pk {
                                pk = a;
                            }
                            sum_sq += s * s;
                        }
                        if pk >= 0.995_f32 {
                            frames_clipped += 1;
                        } else if (sum_sq / (nperseg as f32)) > 1e-4_f32 {
                            for b in 0..n_bins {
                                sum_mid_unclip[b] += p_total_buf[b] as f64;
                            }
                            frames_unclip += 1;
                        }
                    }
                    psycho.add_frame(&p_total_buf, &freqs, &window, None);
                }
            }
            frames += n_frames_blk;
        }

        if frames == 0 {
            let mut err = Map::new();
            err.insert("error".into(), json!("could not analyze the spectrum"));
            return err;
        }

        let inv_frames = 1.0 / (frames as f64);
        let mean_l: Vec<f64> = sum_l.iter().map(|&s| s * inv_frames).collect();
        let mean_r: Vec<f64> = if effective_stereo {
            sum_r.iter().map(|&s| s * inv_frames).collect()
        } else {
            mean_l.clone()
        };
        let mean_total: Vec<f64> = if effective_stereo {
            sum_total.iter().map(|&s| s * inv_frames).collect()
        } else {
            mean_l.clone()
        };
        let mean_mid: Option<Vec<f64>> = if effective_stereo {
            Some(sum_mid.iter().map(|&s| s * inv_frames).collect())
        } else {
            None
        };
        let mean_side: Option<Vec<f64>> = if effective_stereo {
            Some(sum_side.iter().map(|&s| s * inv_frames).collect())
        } else {
            None
        };

        let mut spectrum = spectral_metrics_3a(
            &freqs,
            &mean_l,
            &mean_r,
            self.sr,
            effective_stereo,
            &mean_total,
            mean_mid.as_deref(),
            mean_side.as_deref(),
            gain_noise,
        );
        if spectrum.get("error").is_some_and(|v| !v.is_null()) {
            return spectrum;
        }

        // Unclipped-frame Hi-Res brickwall probe (loudness-war CDs upsampled to >= 88.2 kHz).
        let already_bw = spectrum
            .get("muro_brickwall_nyquist")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let already_dsd = spectrum
            .get("es_transferencia_dsd")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        if track_hires_unclip
            && !already_bw
            && !already_dsd
            && ((frames_clipped as f64) / (frames.max(1) as f64)) >= 0.05
        {
            if frames_unclip < 32 {
                if let Some(ref ub) = self.unclipped_block {
                    let u_ch = ub.channels;
                    let u_nf = ub.audio.len() / u_ch.max(1);
                    if u_nf >= nperseg {
                        let u_hop = (nperseg / 2).max(1);
                        let n_u_frames = (u_nf - nperseg) / u_hop + 1;
                        let ch0 = mc_pair[0];
                        let use_stereo_u = effective_stereo && u_ch >= 2 && mc_pair.len() >= 2;
                        let ch1 = if use_stereo_u { mc_pair[1] } else { ch0 };
                        for f_idx in 0..n_u_frames {
                            let base = f_idx * u_hop;
                            let mut pk = 0.0_f32;
                            let rms_u = if use_stereo_u {
                                let mut sql = 0.0_f32;
                                let mut sqr = 0.0_f32;
                                for k in 0..nperseg {
                                    let sl = ub.audio[(base + k) * u_ch + ch0];
                                    let sr_s = ub.audio[(base + k) * u_ch + ch1];
                                    pk = pk.max(sl.abs()).max(sr_s.abs());
                                    sql += sl * sl;
                                    sqr += sr_s * sr_s;
                                    fft_in[k] = 0.5_f32 * (sl + sr_s) * scaled_window[k];
                                }
                                0.5_f32 * ((sql / (nperseg as f32)) + (sqr / (nperseg as f32)))
                            } else {
                                let mut sq = 0.0_f32;
                                for k in 0..nperseg {
                                    let s = ub.audio[(base + k) * u_ch + ch0];
                                    pk = pk.max(s.abs());
                                    sq += s * s;
                                    fft_in[k] = s * scaled_window[k];
                                }
                                sq / (nperseg as f32)
                            };
                            if pk < 0.995_f32 && rms_u > 1e-4_f32 {
                                r2c.process(&fft_in, &mut zl, &mut fft_scratch);
                                for b in 0..n_bins {
                                    let c = zl[b];
                                    let p = (c.re * c.re + c.im * c.im).max(FLOOR_F32);
                                    sum_mid_unclip[b] += p as f64;
                                }
                                frames_unclip += 1;
                            }
                        }
                    }
                }
            }
            if frames_unclip >= 24 {
                let mean_u: Vec<f64> = sum_mid_unclip
                    .iter()
                    .map(|&s| s / (frames_unclip as f64))
                    .collect();
                let spec_mid_u_db = spectrum_dbfs(&mean_u, gain_noise);
                let (hfa, hfb) = freq_slice(&freqs, 10000.0, Some(18000.0), true);
                let (sta, stb) = freq_slice(
                    &freqs,
                    28500.0,
                    Some(38500.0_f64.min((self.sr as f64) * 0.44)),
                    true,
                );
                if hfb > hfa && stb > sta {
                    let med_hf_u = median_f64(&spec_mid_u_db[hfa..hfb]);
                    let med_st_u = median_f64(&spec_mid_u_db[sta..stb]);
                    if med_hf_u > -65.0 && med_st_u < -100.0 {
                        let fc_opt = spectrum.get("frecuencia_corte").and_then(|v| v.as_f64());
                        let ceil_opt = spectrum.get("techo_hz").and_then(|v| v.as_f64());
                        let hires_u = assess_hires_authenticity(
                            &freqs,
                            &spec_mid_u_db,
                            self.sr,
                            fc_opt,
                            ceil_opt,
                        );
                        let jump_u = round_half_even(hires_u.ultrasonic_jump_db, 2);
                        if hires_u.is_brickwall() && jump_u >= 40.0 {
                            spectrum.insert("muro_brickwall_nyquist".into(), json!(true));
                            spectrum.insert("rolloff_analogico_genuino".into(), json!(false));
                            spectrum.insert(
                                "gradiente_nyquist_db_khz".into(),
                                json!(round_half_even(hires_u.nyquist_gradient_db_khz.abs(), 2)),
                            );
                            spectrum.insert("salto_ultrasonico_db".into(), json!(jump_u));
                        }
                    }
                }
            }
        }

        // Fuse psychoacoustic summary, stationarity, and M/S guards.
        let psycho_sum = psycho.summary();
        for (k, v) in psycho_sum.metrics {
            spectrum.insert(k, v);
        }
        apply_stationary_and_ms_guards(
            &mut spectrum,
            psycho_sum.ms_p95_db,
            psycho_sum.ms_dynamic_collapse,
            &freqs,
            mean_mid.as_deref(),
            mean_side.as_deref(),
            gain_noise,
            self.sr,
        );

        if effective_stereo {
            let is_dm = spectrum
                .get("es_dual_mono")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let is_st = spectrum
                .get("es_estacionario")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let spc = analyze_stereo_phase_coupling(
                &freqs,
                &sum_l64,
                &sum_r64,
                &sum_cross_re,
                &sum_cross_im,
                self.sr,
                is_dm,
                is_st,
            );
            for (k, v) in spc {
                spectrum.insert(k, v);
            }
        }

        // Pillar 1 neutral defaults so every protocol key always exists (matches _spectral_metrics).
        spectrum.insert("mdct_lattice_detected".into(), json!(false));
        spectrum.insert("mdct_lattice_snr".into(), json!(0.0));
        spectrum.insert("mdct_lattice_family".into(), Value::Null);
        spectrum.insert("celt_lattice_snr".into(), json!(0.0));

        // Pillar 1: Lapped codec transform lattice (before post-lattice sfb21/IQR guards and SBR-QMF).
        let ceiling_val = spectrum.get("techo_hz").and_then(|v| v.as_i64()).unwrap_or(0);
        if (41000..=48000).contains(&self.sr) && ceiling_val >= 4500 {
            let unclip_blk = if self.saw_clipping {
                self.unclipped_block
                    .as_ref()
                    .map(|ub| (ub.audio.as_slice(), ub.channels))
            } else {
                None
            };
            let lat = probe_lapped_codec_lattice(
                &chosen,
                &mc_pair,
                self.sr,
                ceiling_val,
                unclip_blk,
            );
            for (k, v) in lat {
                spectrum.insert(k, v);
            }
        } else if self.sr >= 88200 && ceiling_val >= 4500 {
            let lat = probe_hires_lapped_codec_lattice(&chosen, &mc_pair, self.sr, ceiling_val);
            for (k, v) in lat {
                spectrum.insert(k, v);
            }
        }

        // Acoustic low-centroid smooth IQR & sfb21 suppression (post-lattice, pre-Pillars 2/3/4).
        let smooth_ac = spectrum
            .get("decaimiento_acustico_suave")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let sfb21_gap_db = spectrum
            .get("brecha_p90_p10_agudos_db")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0);
        let lat_det = spectrum
            .get("mdct_lattice_detected")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        if ceiling_val < 12000 && smooth_ac && sfb21_gap_db < 42.0 && !lat_det {
            spectrum.insert("islas_mdct_sfb21".into(), json!(false));
        }

        let cent = spectrum
            .get("centroide_hz")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0);
        let cur_iqr = spectrum
            .get("iqr_corte_hz")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0);
        let grad_edge = spectrum
            .get("gradiente_borde_db_khz")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0);
        let flag = |k: &str| {
            spectrum
                .get(k)
                .and_then(|v| v.as_bool())
                .unwrap_or(false)
        };
        let low_centroid_smooth_iqr = self.sr <= 48000
            && !flag("corte_detectado")
            && !flag("islas_mdct_sfb21")
            && !flag("sospecha_corte_opus_20k")
            && !flag("sospecha_joint_stereo")
            && !flag("stereo_phase_coupling")
            && !flag("modulacion_psicoacustica_20k")
            && !flag("sbr_qmf_detectado")
            && !flag("neural_vocoder_detected")
            && !flag("spectral_folding_detected")
            && spectrum
                .get("ratio_huecos_mdct")
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0)
                <= 0.01
            && !lat_det
            && ((ceiling_val >= 14000 && cent > 0.0 && cent < 750.0 && cur_iqr <= 680.0)
                || (smooth_ac && cent > 0.0 && cent < 950.0 && cur_iqr <= 900.0)
                || (smooth_ac
                    && cent > 0.0
                    && cent < 750.0
                    && grad_edge < 18.0
                    && cur_iqr <= 1350.0));
        if low_centroid_smooth_iqr && cur_iqr > 350.0 {
            spectrum.insert("iqr_corte_hz".into(), json!(350.0));
        }

        // Phase 3C-1 neutral defaults so every protocol key always exists.
        spectrum.insert("sbr_qmf_detectado".into(), json!(false));
        spectrum.insert("sbr_qmf_correlacion".into(), json!(0.0));
        spectrum.insert("sbr_qmf_z".into(), json!(0.0));
        spectrum.insert("neural_vocoder_detected".into(), json!(false));
        spectrum.insert("vocoder_phase_coh_diff".into(), json!(0.0));
        spectrum.insert("vocoder_hf_comb_z".into(), json!(0.0));
        spectrum.insert("vocoder_comb_spacing_hz".into(), json!(0.0));
        spectrum.insert("spectral_folding_detected".into(), json!(false));
        spectrum.insert("spectral_folding_corr".into(), json!(0.0));
        spectrum.insert("spectral_folding_z".into(), json!(0.0));
        spectrum.insert("spectral_folding_pivot_hz".into(), json!(0.0));

        // Pillar 2: Seamless HE-AAC SBR QMF replication.
        let is_far_cutoff = spectrum.get("clase_corte").and_then(|v| v.as_str()) == Some("far_cutoff");
        if self.sr >= 32000 && ceiling_val >= 5500 && !is_far_cutoff && !lat_det {
            let sbr = probe_sbr_qmf_from_chosen(&chosen, &mc_pair, self.sr, ceiling_val);
            for (k, v) in sbr {
                spectrum.insert(k, v);
            }
        }

        // Pillar 3: Neural vocoder artifacts (+ EnCodec 48 kHz 1,200 Hz comb).
        let is_dsd = spectrum
            .get("es_transferencia_dsd")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let is_stat = spectrum
            .get("es_estacionario")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        if self.sr >= 41000 && ceiling_val >= 4500 && !is_dsd {
            let voc = probe_neural_vocoder_from_chosen(&chosen, &mc_pair, self.sr, is_dsd, is_stat);
            for (k, v) in voc {
                spectrum.insert(k, v);
            }
        }

        // Pillar 4: 2D spectral folding / time-domain AI BWE.
        let sbr_det = spectrum
            .get("sbr_qmf_detectado")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let exc_det = spectrum
            .get("sospecha_excitador_armonico")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        if self.sr >= 41000
            && ceiling_val >= 8500
            && !is_dsd
            && !is_stat
            && !sbr_det
            && !exc_det
        {
            let fold =
                probe_spectral_folding_from_chosen(&chosen, &mc_pair, self.sr, is_dsd, is_stat);
            for (k, v) in fold {
                spectrum.insert(k, v);
            }
        }

        if self.track_quiet_24 {
            if let Some((_, ref q_audio)) = self.quiet_block {
                let q_res = analyze_quiet_24bit_floor(q_audio, self.channels, self.sr, is_stat);
                for (k, v) in q_res {
                    spectrum.insert(k, v);
                }
            }
        }

        let pe_mgd = compute_preecho_and_mgd(&chosen, &mc_pair, self.sr);
        for (k, v) in pe_mgd {
            spectrum.insert(k, v);
        }

        spectrum
    }

    pub fn bits(&self) -> u32 {
        self.bits
    }
}

fn apply_stationary_and_ms_guards(
    spectrum: &mut Map<String, Value>,
    ms_p95: f64,
    ms_dynamic_collapse: bool,
    freqs: &[f64],
    mean_mid: Option<&[f64]>,
    mean_side: Option<&[f64]>,
    gain_noise: f64,
    sr: u32,
) {
    let is_stat = spectrum
        .get("es_estacionario")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    if is_stat {
        let js = spectrum
            .get("sospecha_joint_stereo")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let d_ms = spectrum
            .get("delta_corte_ms_hz")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0);
        if js && d_ms < 2500.0 {
            spectrum.insert("sospecha_joint_stereo".into(), json!(false));
        }
        let rel = spectrum
            .get("techo_rel_nyquist")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0);
        let cls = spectrum.get("clase_corte").and_then(|v| v.as_str());
        let fc = spectrum
            .get("frecuencia_corte")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0);
        let ceil = spectrum
            .get("techo_hz")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0);
        if rel >= 0.88 && cls == Some("far_cutoff") && fc < 0.85 * ceil {
            CutoffAssessment::none().write_to_map(spectrum);
        }
    }

    let ceiling_val = spectrum.get("techo_hz").and_then(|v| v.as_i64()).unwrap_or(0);
    let opus_20k = spectrum
        .get("sospecha_corte_opus_20k")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let drop_opus = spectrum
        .get("caida_opus_20k_db")
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0);
    if opus_20k && ceiling_val > 20600 && drop_opus < 20.0 {
        spectrum.insert("sospecha_corte_opus_20k".into(), json!(false));
    }

    let hires_clean_rolloff = sr >= 88200
        && spectrum.get("clase_corte").and_then(|v| v.as_str()) == Some("no_cutoff")
        && (spectrum
            .get("rolloff_analogico_genuino")
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
            || spectrum
                .get("es_transferencia_dsd")
                .and_then(|v| v.as_bool())
                .unwrap_or(false));
    if hires_clean_rolloff && ceiling_val < 13500 {
        let cur_iqr = spectrum
            .get("iqr_corte_hz")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0);
        if cur_iqr > 350.0 {
            spectrum.insert("iqr_corte_hz".into(), json!(350.0));
        }
    }

    let delta_cutoff = spectrum
        .get("delta_corte_ms_hz")
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0);
    let collapse = spectrum
        .get("caida_side_agudos_db")
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0);

    let mut centered_hf_vocal = false;
    let mut hires_ultrasonic_stereo = false;
    let mut narrow_midrange_stereo = false;

    if let (Some(mm), Some(ms)) = (mean_mid, mean_side) {
        let diff_ms_db: Vec<f64> = mm
            .iter()
            .zip(ms.iter())
            .map(|(&m, &s)| 10.0 * (m.max(FLOOR_F64) / s.max(FLOOR_F64)).log10())
            .collect();
        let (mr0, mr1) = freq_slice(freqs, 2000.0, Some(8000.0), true);
        if mr1 > mr0 {
            let med_mr = median_f64(&diff_ms_db[mr0..mr1]);
            narrow_midrange_stereo = med_mr.is_finite() && med_mr >= 14.5;
        }
        if delta_cutoff < 800.0 && ms_p95.is_finite() && ms_p95 < 42.0 {
            centered_hf_vocal = has_centered_upper_mid_vocal(freqs, &diff_ms_db);
        }
        if hires_clean_rolloff && delta_cutoff < 500.0 {
            let (u0, u1) =
                freq_slice(freqs, 24000.0, Some(36000.0_f64.min((sr as f64) * 0.42)), true);
            if u1 > u0 {
                let mid_us = spectrum_dbfs(&mm[u0..u1], gain_noise);
                let side_us = spectrum_dbfs(&ms[u0..u1], gain_noise);
                let diff_us: Vec<f64> = mid_us
                    .iter()
                    .zip(side_us.iter())
                    .map(|(&m, &s)| m - s)
                    .collect();
                hires_ultrasonic_stereo =
                    median_f64(&side_us) > -85.0 && median_f64(&diff_us) < 12.0;
            }
        }
    }

    let is_dm = spectrum
        .get("es_dual_mono")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let bw = spectrum
        .get("muro_brickwall_nyquist")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    if ms_dynamic_collapse
        && !is_dm
        && !is_stat
        && !narrow_midrange_stereo
        && !centered_hf_vocal
        && !hires_ultrasonic_stereo
        && !(hires_clean_rolloff && ceiling_val < 13500)
        && !(sr >= 88200 && bw && delta_cutoff < 1100.0)
        && (delta_cutoff >= 800.0 || (collapse >= 6.0 && ms_p95.is_finite() && ms_p95 >= 25.0))
    {
        spectrum.insert("sospecha_joint_stereo".into(), json!(true));
        if ms_p95.is_finite() && ms_p95 > collapse {
            spectrum.insert("caida_side_agudos_db".into(), json!(round_half_even(ms_p95, 2)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn periodic_hann_and_white_noise_gain_match_numpy() {
        let w = periodic_hann_f32(4096);
        assert_eq!(w.len(), 4096);
        assert_eq!(w[0], 0.0);
        assert!((w[2048] - 1.0).abs() < 1e-6);
        // Periodic Hann sums to N/2 = 2048.0 exactly.
        let sum: f64 = w.iter().map(|&v| v as f64).sum();
        assert!((sum - 2048.0).abs() < 1e-4);
        let g = white_noise_gain(4096, &w);
        assert!(g > 0.0 && g < 1e-3);
    }

    #[test]
    fn percentile_linear_matches_numpy_interpolations() {
        let data = [10.0, 20.0, 30.0, 40.0];
        assert!((percentile_linear(&data, 25.0) - 17.5).abs() < 1e-12);
        assert!((percentile_linear(&data, 50.0) - 25.0).abs() < 1e-12);
        assert!((percentile_linear(&data, 75.0) - 32.5).abs() < 1e-12);
    }

    #[test]
    fn var_uses_population_ddof0() {
        let data = [2.0, 4.0, 4.0, 4.0, 5.0, 5.0, 7.0, 9.0];
        assert!((var_ddof0(&data) - 4.0).abs() < 1e-12);
    }

    #[test]
    fn mean_db_prod8_matches_elementwise_log10_within_1e11_db() {
        // Test realistic power range, floor-clamped zeros, non-multiple-of-8 length, and extreme spikes.
        let mut pow: Vec<f32> = (0..475)
            .map(|i| {
                if i % 19 == 0 {
                    0.0_f32
                } else {
                    10.0_f32.powf(-14.0 + (i as f32) * 0.025)
                }
            })
            .collect();
        let ref_db = |s: &[f32]| -> f64 {
            s.iter()
                .map(|&p| 10.0 * (p.max(FLOOR_F32) as f64).log10())
                .sum::<f64>()
                / (s.len() as f64)
        };
        let got = mean_db_prod8(&pow);
        let exp = ref_db(&pow);
        assert!(
            (got - exp).abs() < 1e-11,
            "prod8 drift too large: got={got}, exp={exp}, diff={}",
            (got - exp).abs()
        );
        // Pathological extreme values must fall back safely without NaN/Inf.
        pow[10] = 1e35_f32;
        pow[11] = 1e35_f32;
        pow[12] = 1e35_f32;
        pow[13] = 1e35_f32;
        let got_ext = mean_db_prod8(&pow);
        let exp_ext = ref_db(&pow);
        assert!(got_ext.is_finite());
        assert!((got_ext - exp_ext).abs() < 1e-11);
    }
}
