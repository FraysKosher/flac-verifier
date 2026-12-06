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
use crate::fft::{cached_radix2_plan, cached_rfft_plan, Complex32};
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
    if values.len() == 1 {
        return values[0];
    }
    let mut buf = values.to_vec();
    percentile_in_place(&mut buf, p)
}

#[inline]
pub(crate) fn percentile_in_place(values: &mut [f64], p: f64) -> f64 {
    let n = values.len();
    if n == 0 {
        return 0.0;
    }
    if n == 1 {
        return values[0];
    }
    let pos = (p / 100.0).clamp(0.0, 1.0) * ((n - 1) as f64);
    let lo = pos.floor() as usize;
    let hi = pos.ceil() as usize;
    let frac = pos - (lo as f64);
    let (_, lo_ref, right) = values.select_nth_unstable_by(lo, f64::total_cmp);
    let lo_val = *lo_ref;
    if hi == lo || right.is_empty() {
        return lo_val;
    }
    let hi_val = right
        .iter()
        .copied()
        .min_by(f64::total_cmp)
        .unwrap_or(lo_val);
    lo_val + (hi_val - lo_val) * frac
}

#[inline]
fn percentile_linear_with_scratch(values: &[f64], p: f64, scratch: &mut Vec<f64>) -> f64 {
    let n = values.len();
    if n == 0 {
        return 0.0;
    }
    if n == 1 {
        return values[0];
    }
    scratch.clear();
    scratch.extend_from_slice(values);
    percentile_in_place(scratch, p)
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

fn activity_score_planar_i32(
    channels: &[&[i32]],
    n_frames: usize,
    n_ch: usize,
    scale_f: f64,
    last_sample: Option<f64>,
) -> (f64, f64, f64) {
    let eff_ch = n_ch.max(1).min(channels.len());
    if n_frames == 0 || eff_ch == 0 {
        return (f64::NEG_INFINITY, 0.0, 0.0);
    }

    let mut sumsq = 0.0_f64;
    let mut diff_sumsq = 0.0_f64;
    let mut prev = last_sample;
    let mut last_mono = 0.0_f64;

    match eff_ch {
        1 => {
            let ch0 = &channels[0][..n_frames];
            for &s in ch0 {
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
            let ch0 = &channels[0][..n_frames];
            let ch1 = &channels[1][..n_frames];
            let half = 0.5 * scale_f;
            for i in 0..n_frames {
                let m = ((ch0[i] as f64) + (ch1[i] as f64)) * half;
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
            let inv = scale_f / (eff_ch as f64);
            for i in 0..n_frames {
                let mut sum = 0.0_f64;
                for ch in 0..eff_ch {
                    sum += channels[ch][i] as f64;
                }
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

    if eff_ch > 2 {
        let mut best_ch = 0usize;
        let mut best_raw = 0.0_f64;
        for ch in 0..eff_ch {
            let mut s_ch = 0.0_f64;
            for &v in &channels[ch][..n_frames] {
                let fv = v as f64;
                s_ch += fv * fv;
            }
            if ch == 0 || s_ch > best_raw {
                best_raw = s_ch;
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
                for &v_i in &channels[best_ch][..n_frames] {
                    let v = (v_i as f64) * scale_f;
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

    if eff_ch == 2 && (rms_db <= ACTIVE_RMS_THRESHOLD_DB || e_diff <= 1e-12) {
        let ch0 = &channels[0][..n_frames];
        let ch1 = &channels[1][..n_frames];
        let half = 0.5 * scale_f;
        let mut side_sumsq = 0.0_f64;
        let mut side_diff_sq = 0.0_f64;
        let mut prev_s: Option<f64> = None;
        for i in 0..n_frames {
            let s = ((ch0[i] as f64) - (ch1[i] as f64)) * half;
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
    let mut pct_scratch = Vec::with_capacity(128);
    while lo + 2.0 * band_hz <= hi_lim {
        let (a0, a1) = freq_slice(freqs, lo, Some(lo + band_hz), true);
        let (b0, b1) = freq_slice(freqs, lo + band_hz, Some(lo + 2.0 * band_hz), true);
        if a1 > a0 && b1 > b0 {
            let seg_a = &power_db[a0..a1];
            let seg_b = &power_db[b0..b1];
            if seg_a.iter().all(|v| v.is_finite()) && seg_b.iter().all(|v| v.is_finite()) {
                let va = percentile_linear_with_scratch(seg_a, percentile, &mut pct_scratch);
                let vb = percentile_linear_with_scratch(seg_b, percentile, &mut pct_scratch);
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
        let mean_dh = (ma0..ma1)
            .map(|i| (power_l[i] - power_r[i]).abs())
            .sum::<f64>()
            / ((ma1 - ma0) as f64);
        let mean_dm = (mm0..mm1)
            .map(|i| (power_l[i] - power_r[i]).abs())
            .sum::<f64>()
            / ((mm1 - mm0) as f64);
        let mh = if mean_dh.is_finite() { mean_dh } else { 0.0 };
        let mm = if mean_dm.is_finite() { mean_dm } else { 0.0 };
        Some(mh / (mm + 1e-30))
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
    if slice.is_empty() {
        return 0.0;
    }
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    if slice.len() >= 8 && crate::fft::cpu_has_avx2_fma() {
        // SAFETY: `slice.len() >= 8` and runtime `avx2` + `fma` verified.
        return unsafe { mean_db_prod8_avx2(slice) };
    }
    #[cfg(target_arch = "aarch64")]
    if slice.len() >= 8 && crate::fft::cpu_has_neon() {
        // SAFETY: `slice.len() >= 8` and runtime `neon` verified.
        return unsafe { mean_db_prod8_neon(slice) };
    }
    #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
    if slice.len() >= 8 {
        // SAFETY: `slice.len() >= 8` and `simd128` active.
        return unsafe { mean_db_prod8_wasm_simd128(slice) };
    }
    mean_db_prod8_scalar(slice)
}

#[inline]
fn mean_db_prod8_scalar(slice: &[f32]) -> f64 {
    if slice.is_empty() {
        return 0.0;
    }
    let mut sum_log10 = 0.0_f64;
    let (chunks, rem) = slice.as_chunks::<8>();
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

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
#[target_feature(enable = "avx2")]
unsafe fn mean_db_prod8_avx2(slice: &[f32]) -> f64 {
    #[cfg(target_arch = "x86")]
    use std::arch::x86::*;
    #[cfg(target_arch = "x86_64")]
    use std::arch::x86_64::*;

    let floor_v = _mm256_set1_ps(FLOOR_F32);
    let mut sum_log10 = 0.0_f64;
    let (chunks, rem) = slice.as_chunks::<8>();
    for ch in chunks {
        let v = _mm256_max_ps(_mm256_loadu_ps(ch.as_ptr()), floor_v);
        let lo = _mm256_cvtps_pd(_mm256_castps256_ps128(v));
        let hi = _mm256_cvtps_pd(_mm256_extractf128_ps(v, 1));
        let prod4 = _mm256_mul_pd(lo, hi);
        let mut p = [0.0_f64; 4];
        _mm256_storeu_pd(p.as_mut_ptr(), prod4);
        let prod = (p[0] * p[1]) * (p[2] * p[3]);
        if prod > 1e-300 && prod < 1e300 {
            sum_log10 += prod.log10();
        } else {
            for &x in ch {
                sum_log10 += (x.max(FLOOR_F32) as f64).log10();
            }
        }
    }
    for &p in rem {
        sum_log10 += (p.max(FLOOR_F32) as f64).log10();
    }
    (10.0 * sum_log10) / (slice.len() as f64)
}

#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "neon")]
unsafe fn mean_db_prod8_neon(slice: &[f32]) -> f64 {
    use std::arch::aarch64::*;

    let floor_v = vdupq_n_f32(FLOOR_F32);
    let mut sum_log10 = 0.0_f64;
    let (chunks, rem) = slice.as_chunks::<8>();
    for ch in chunks {
        let v0 = vmaxq_f32(vld1q_f32(ch.as_ptr()), floor_v);
        let v1 = vmaxq_f32(vld1q_f32(ch.as_ptr().add(4)), floor_v);
        let d0 = vcvt_f64_f32(vget_low_f32(v0));
        let d1 = vcvt_high_f64_f32(v0);
        let d2 = vcvt_f64_f32(vget_low_f32(v1));
        let d3 = vcvt_high_f64_f32(v1);
        let p01 = vmulq_f64(d0, d1);
        let p23 = vmulq_f64(d2, d3);
        let p4 = vmulq_f64(p01, p23);
        let prod = vgetq_lane_f64(p4, 0) * vgetq_lane_f64(p4, 1);
        if prod > 1e-300 && prod < 1e300 {
            sum_log10 += prod.log10();
        } else {
            for &x in ch {
                sum_log10 += (x.max(FLOOR_F32) as f64).log10();
            }
        }
    }
    for &p in rem {
        sum_log10 += (p.max(FLOOR_F32) as f64).log10();
    }
    (10.0 * sum_log10) / (slice.len() as f64)
}

#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
unsafe fn mean_db_prod8_wasm_simd128(slice: &[f32]) -> f64 {
    use core::arch::wasm32::*;

    let floor_v = f32x4_splat(FLOOR_F32);
    let mut sum_log10 = 0.0_f64;
    let (chunks, rem) = slice.as_chunks::<8>();
    for ch in chunks {
        let v0 = f32x4_pmax(floor_v, v128_load(ch.as_ptr() as *const v128));
        let v1 = f32x4_pmax(floor_v, v128_load(ch.as_ptr().add(4) as *const v128));
        let d0 = f64x2_promote_low_f32x4(v0);
        let d1 = f64x2_promote_low_f32x4(i32x4_shuffle::<2, 3, 0, 1>(v0, v0));
        let d2 = f64x2_promote_low_f32x4(v1);
        let d3 = f64x2_promote_low_f32x4(i32x4_shuffle::<2, 3, 0, 1>(v1, v1));
        let p01 = f64x2_mul(d0, d1);
        let p23 = f64x2_mul(d2, d3);
        let p4 = f64x2_mul(p01, p23);
        let prod = f64x2_extract_lane::<0>(p4) * f64x2_extract_lane::<1>(p4);
        if prod > 1e-300 && prod < 1e300 {
            sum_log10 += prod.log10();
        } else {
            for &x in ch {
                sum_log10 += (x.max(FLOOR_F32) as f64).log10();
            }
        }
    }
    for &p in rem {
        sum_log10 += (p.max(FLOOR_F32) as f64).log10();
    }
    (10.0 * sum_log10) / (slice.len() as f64)
}

#[inline]
fn add_f32_to_f64_slice(acc: &mut [f64], src: &[f32]) {
    let n = acc.len().min(src.len());
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    if n >= 4 && crate::fft::cpu_has_avx2_fma() {
        // SAFETY: `n <= acc.len()` and `n <= src.len()`; runtime `avx2` verified.
        unsafe {
            add_f32_to_f64_slice_avx2(&mut acc[..n], &src[..n]);
        }
        return;
    }
    #[cfg(target_arch = "aarch64")]
    if n >= 4 && crate::fft::cpu_has_neon() {
        // SAFETY: `n <= acc.len()` and `n <= src.len()`; runtime `neon` verified.
        unsafe {
            add_f32_to_f64_slice_neon(&mut acc[..n], &src[..n]);
        }
        return;
    }
    #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
    if n >= 4 {
        // SAFETY: `n <= acc.len()` and `n <= src.len()`; `simd128` active.
        unsafe {
            add_f32_to_f64_slice_wasm_simd128(&mut acc[..n], &src[..n]);
        }
        return;
    }
    for i in 0..n {
        acc[i] += src[i] as f64;
    }
}

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
#[target_feature(enable = "avx2")]
unsafe fn add_f32_to_f64_slice_avx2(acc: &mut [f64], src: &[f32]) {
    #[cfg(target_arch = "x86")]
    use std::arch::x86::*;
    #[cfg(target_arch = "x86_64")]
    use std::arch::x86_64::*;

    let n = acc.len().min(src.len());
    let mut i = 0usize;
    let acc_ptr = acc.as_mut_ptr();
    let src_ptr = src.as_ptr();
    while i + 4 <= n {
        let v = _mm256_cvtps_pd(_mm_loadu_ps(src_ptr.add(i)));
        let cur = _mm256_loadu_pd(acc_ptr.add(i));
        _mm256_storeu_pd(acc_ptr.add(i), _mm256_add_pd(cur, v));
        i += 4;
    }
    while i < n {
        *acc_ptr.add(i) += *src_ptr.add(i) as f64;
        i += 1;
    }
}

#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "neon")]
unsafe fn add_f32_to_f64_slice_neon(acc: &mut [f64], src: &[f32]) {
    use std::arch::aarch64::*;

    let n = acc.len().min(src.len());
    let mut i = 0usize;
    let acc_ptr = acc.as_mut_ptr();
    let src_ptr = src.as_ptr();
    while i + 4 <= n {
        let s = vld1q_f32(src_ptr.add(i));
        let d0 = vcvt_f64_f32(vget_low_f32(s));
        let d1 = vcvt_high_f64_f32(s);
        vst1q_f64(acc_ptr.add(i), vaddq_f64(vld1q_f64(acc_ptr.add(i)), d0));
        vst1q_f64(acc_ptr.add(i + 2), vaddq_f64(vld1q_f64(acc_ptr.add(i + 2)), d1));
        i += 4;
    }
    while i < n {
        *acc_ptr.add(i) += *src_ptr.add(i) as f64;
        i += 1;
    }
}

#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
unsafe fn add_f32_to_f64_slice_wasm_simd128(acc: &mut [f64], src: &[f32]) {
    use core::arch::wasm32::*;

    let n = acc.len().min(src.len());
    let mut i = 0usize;
    let acc_ptr = acc.as_mut_ptr();
    let src_ptr = src.as_ptr();
    while i + 4 <= n {
        let s = v128_load(src_ptr.add(i) as *const v128);
        let d0 = f64x2_promote_low_f32x4(s);
        let d1 = f64x2_promote_low_f32x4(i32x4_shuffle::<2, 3, 0, 1>(s, s));
        v128_store(
            acc_ptr.add(i) as *mut v128,
            f64x2_add(v128_load(acc_ptr.add(i) as *const v128), d0),
        );
        v128_store(
            acc_ptr.add(i + 2) as *mut v128,
            f64x2_add(v128_load(acc_ptr.add(i + 2) as *const v128), d1),
        );
        i += 4;
    }
    while i < n {
        *acc_ptr.add(i) += *src_ptr.add(i) as f64;
        i += 1;
    }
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

    fn reserve_frames(&mut self, n: usize) {
        self.fc.reserve(n);
        self.e_sfb21.reserve(n);
        self.env_8_14.reserve(n);
        self.env_16_20.reserve(n);
        self.e_16_195.reserve(n);
        self.e_202_218.reserve(n);
        self.ms_excess.reserve(n);
        self.env_4_11.reserve(n);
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
        add_f32_to_f64_slice(&mut self.sum_power, power);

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

/// Separates complex DFT output `Z = DFT(L + i*R)` of even length `N` into `ZL[0..=N/2]` and `ZR[0..=N/2]`.
#[inline]
pub(crate) fn unpack_stereo_complex_to_lr(
    packed: &[Complex32],
    zl: &mut [Complex32],
    zr: &mut [Complex32],
) {
    let n = packed.len();
    assert!(n >= 2 && n.is_multiple_of(2), "unpack_stereo_complex_to_lr requires even N >= 2");
    let half = n / 2;
    assert!(zl.len() > half && zr.len() > half, "unpack_stereo_complex_to_lr output too small");

    let z0 = packed[0];
    zl[0] = Complex32::new(z0.re, 0.0);
    zr[0] = Complex32::new(z0.im, 0.0);
    let zh = packed[half];
    zl[half] = Complex32::new(zh.re, 0.0);
    zr[half] = Complex32::new(zh.im, 0.0);

    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    if half >= 8 && crate::fft::cpu_has_avx2_fma() {
        // SAFETY: `n >= 16`, `zl.len() > half`, `zr.len() > half`, runtime `avx2` verified.
        unsafe {
            unpack_stereo_complex_to_lr_avx2(packed, zl, zr);
        }
        return;
    }
    #[cfg(target_arch = "aarch64")]
    if half >= 4 && crate::fft::cpu_has_neon() {
        // SAFETY: `n >= 8`, `zl.len() > half`, `zr.len() > half`, runtime `neon` verified.
        unsafe {
            unpack_stereo_complex_to_lr_neon(packed, zl, zr);
        }
        return;
    }
    #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
    if half >= 4 {
        // SAFETY: `n >= 8`, `zl.len() > half`, `zr.len() > half`, `simd128` active.
        unsafe {
            unpack_stereo_complex_to_lr_wasm_simd128(packed, zl, zr);
        }
        return;
    }

    for b in 1..half {
        let zp = packed[b];
        let zm = packed[n - b];
        zl[b] = Complex32::new(0.5 * (zp.re + zm.re), 0.5 * (zp.im - zm.im));
        zr[b] = Complex32::new(0.5 * (zp.im + zm.im), 0.5 * (zm.re - zp.re));
    }
}

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
#[target_feature(enable = "avx2")]
unsafe fn unpack_stereo_complex_to_lr_avx2(
    packed: &[Complex32],
    zl: &mut [Complex32],
    zr: &mut [Complex32],
) {
    #[cfg(target_arch = "x86")]
    use std::arch::x86::*;
    #[cfg(target_arch = "x86_64")]
    use std::arch::x86_64::*;

    let n = packed.len();
    let half = n / 2;
    let p_ptr = packed.as_ptr() as *const f32;
    let l_ptr = zl.as_mut_ptr() as *mut f32;
    let r_ptr = zr.as_mut_ptr() as *mut f32;
    let half_v = _mm256_set1_ps(0.5_f32);
    let conj_mask = _mm256_setr_ps(0.0, -0.0, 0.0, -0.0, 0.0, -0.0, 0.0, -0.0);

    let mut b = 1usize;
    while b + 4 <= half {
        let zp = _mm256_loadu_ps(p_ptr.add(b * 2));
        let raw_m = _mm256_loadu_ps(p_ptr.add((n - b - 3) * 2));
        let h_swap = _mm256_permute2f128_ps(raw_m, raw_m, 0x01);
        let zm = _mm256_permute_ps(h_swap, 0x4E);
        let zm_conj = _mm256_xor_ps(zm, conj_mask);
        let zl_v = _mm256_mul_ps(half_v, _mm256_add_ps(zp, zm_conj));
        let diff = _mm256_mul_ps(half_v, _mm256_sub_ps(zp, zm_conj));
        let zr_v = _mm256_xor_ps(_mm256_permute_ps(diff, 0xB1), conj_mask);
        _mm256_storeu_ps(l_ptr.add(b * 2), zl_v);
        _mm256_storeu_ps(r_ptr.add(b * 2), zr_v);
        b += 4;
    }
    while b < half {
        let zp = *packed.get_unchecked(b);
        let zm = *packed.get_unchecked(n - b);
        *zl.get_unchecked_mut(b) = Complex32::new(0.5 * (zp.re + zm.re), 0.5 * (zp.im - zm.im));
        *zr.get_unchecked_mut(b) = Complex32::new(0.5 * (zp.im + zm.im), 0.5 * (zm.re - zp.re));
        b += 1;
    }
}

#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "neon")]
unsafe fn unpack_stereo_complex_to_lr_neon(
    packed: &[Complex32],
    zl: &mut [Complex32],
    zr: &mut [Complex32],
) {
    use std::arch::aarch64::*;

    let n = packed.len();
    let half = n / 2;
    let p_ptr = packed.as_ptr() as *const f32;
    let l_ptr = zl.as_mut_ptr() as *mut f32;
    let r_ptr = zr.as_mut_ptr() as *mut f32;
    let half_v = vdupq_n_f32(0.5_f32);
    let conj_arr: [u32; 4] = [0, 0x8000_0000, 0, 0x8000_0000];
    let conj_mask = vld1q_u32(conj_arr.as_ptr());

    let mut b = 1usize;
    while b + 2 <= half {
        let zp = vld1q_f32(p_ptr.add(b * 2));
        let raw_m = vld1q_f32(p_ptr.add((n - b - 1) * 2));
        let zm = vextq_f32(raw_m, raw_m, 2);
        let zm_conj = vreinterpretq_f32_u32(veorq_u32(vreinterpretq_u32_f32(zm), conj_mask));
        let zl_v = vmulq_f32(half_v, vaddq_f32(zp, zm_conj));
        let diff = vmulq_f32(half_v, vsubq_f32(zp, zm_conj));
        let zr_v = vreinterpretq_f32_u32(veorq_u32(
            vreinterpretq_u32_f32(vrev64q_f32(diff)),
            conj_mask,
        ));
        vst1q_f32(l_ptr.add(b * 2), zl_v);
        vst1q_f32(r_ptr.add(b * 2), zr_v);
        b += 2;
    }
    while b < half {
        let zp = *packed.get_unchecked(b);
        let zm = *packed.get_unchecked(n - b);
        *zl.get_unchecked_mut(b) = Complex32::new(0.5 * (zp.re + zm.re), 0.5 * (zp.im - zm.im));
        *zr.get_unchecked_mut(b) = Complex32::new(0.5 * (zp.im + zm.im), 0.5 * (zm.re - zp.re));
        b += 1;
    }
}

#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
unsafe fn unpack_stereo_complex_to_lr_wasm_simd128(
    packed: &[Complex32],
    zl: &mut [Complex32],
    zr: &mut [Complex32],
) {
    use core::arch::wasm32::*;

    let n = packed.len();
    let half = n / 2;
    let p_ptr = packed.as_ptr() as *const f32;
    let l_ptr = zl.as_mut_ptr() as *mut f32;
    let r_ptr = zr.as_mut_ptr() as *mut f32;
    let half_v = f32x4_splat(0.5_f32);
    let conj_mask = f32x4(0.0, -0.0, 0.0, -0.0);

    let mut b = 1usize;
    while b + 2 <= half {
        let zp = v128_load(p_ptr.add(b * 2) as *const v128);
        let raw_m = v128_load(p_ptr.add((n - b - 1) * 2) as *const v128);
        let zm = i32x4_shuffle::<2, 3, 0, 1>(raw_m, raw_m);
        let zm_conj = v128_xor(zm, conj_mask);
        let zl_v = f32x4_mul(half_v, f32x4_add(zp, zm_conj));
        let diff = f32x4_mul(half_v, f32x4_sub(zp, zm_conj));
        let zr_v = v128_xor(i32x4_shuffle::<1, 0, 3, 2>(diff, diff), conj_mask);
        v128_store(l_ptr.add(b * 2) as *mut v128, zl_v);
        v128_store(r_ptr.add(b * 2) as *mut v128, zr_v);
        b += 2;
    }
    while b < half {
        let zp = *packed.get_unchecked(b);
        let zm = *packed.get_unchecked(n - b);
        *zl.get_unchecked_mut(b) = Complex32::new(0.5 * (zp.re + zm.re), 0.5 * (zp.im - zm.im));
        *zr.get_unchecked_mut(b) = Complex32::new(0.5 * (zp.im + zm.im), 0.5 * (zm.re - zp.re));
        b += 1;
    }
}

#[allow(clippy::too_many_arguments)]
#[inline]
fn accumulate_stereo_power_cross(
    zl: &[Complex32],
    zr: &[Complex32],
    sum_l: &mut [f64],
    sum_r: &mut [f64],
    sum_total: &mut [f64],
    sum_mid: &mut [f64],
    sum_side: &mut [f64],
    sum_l64: &mut [f64],
    sum_r64: &mut [f64],
    sum_cross_re: &mut [f64],
    sum_cross_im: &mut [f64],
    p_total_buf: &mut [f32],
    p_side_buf: &mut [f32],
) {
    let n_bins = zl.len();
    assert!(
        zr.len() >= n_bins
            && sum_l.len() >= n_bins
            && sum_r.len() >= n_bins
            && sum_total.len() >= n_bins
            && sum_mid.len() >= n_bins
            && sum_side.len() >= n_bins
            && sum_l64.len() >= n_bins
            && sum_r64.len() >= n_bins
            && sum_cross_re.len() >= n_bins
            && sum_cross_im.len() >= n_bins
            && p_total_buf.len() >= n_bins
            && p_side_buf.len() >= n_bins,
        "accumulate_stereo_power_cross buffer length invariant violated"
    );

    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    if n_bins >= 4 && crate::fft::cpu_has_avx2_fma() {
        // SAFETY: all slice lengths >= `n_bins` asserted above; runtime `avx2` + `fma` verified.
        unsafe {
            accumulate_stereo_power_cross_avx2(
                zl,
                zr,
                sum_l,
                sum_r,
                sum_total,
                sum_mid,
                sum_side,
                sum_l64,
                sum_r64,
                sum_cross_re,
                sum_cross_im,
                p_total_buf,
                p_side_buf,
            );
        }
        return;
    }
    #[cfg(target_arch = "aarch64")]
    if n_bins >= 4 && crate::fft::cpu_has_neon() {
        // SAFETY: all slice lengths >= `n_bins` asserted above; runtime `neon` verified.
        unsafe {
            accumulate_stereo_power_cross_neon(
                zl,
                zr,
                sum_l,
                sum_r,
                sum_total,
                sum_mid,
                sum_side,
                sum_l64,
                sum_r64,
                sum_cross_re,
                sum_cross_im,
                p_total_buf,
                p_side_buf,
            );
        }
        return;
    }
    #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
    if n_bins >= 4 {
        // SAFETY: all slice lengths >= `n_bins` asserted above; `simd128` active.
        unsafe {
            accumulate_stereo_power_cross_wasm_simd128(
                zl,
                zr,
                sum_l,
                sum_r,
                sum_total,
                sum_mid,
                sum_side,
                sum_l64,
                sum_r64,
                sum_cross_re,
                sum_cross_im,
                p_total_buf,
                p_side_buf,
            );
        }
        return;
    }

    accumulate_stereo_power_cross_scalar(
        zl,
        zr,
        sum_l,
        sum_r,
        sum_total,
        sum_mid,
        sum_side,
        sum_l64,
        sum_r64,
        sum_cross_re,
        sum_cross_im,
        p_total_buf,
        p_side_buf,
    );
}

#[allow(clippy::too_many_arguments)]
#[inline]
fn accumulate_stereo_power_cross_scalar(
    zl: &[Complex32],
    zr: &[Complex32],
    sum_l: &mut [f64],
    sum_r: &mut [f64],
    sum_total: &mut [f64],
    sum_mid: &mut [f64],
    sum_side: &mut [f64],
    sum_l64: &mut [f64],
    sum_r64: &mut [f64],
    sum_cross_re: &mut [f64],
    sum_cross_im: &mut [f64],
    p_total_buf: &mut [f32],
    p_side_buf: &mut [f32],
) {
    for b in 0..zl.len() {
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
}

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
#[target_feature(enable = "avx2", enable = "fma")]
#[allow(clippy::too_many_arguments)]
unsafe fn accumulate_stereo_power_cross_avx2(
    zl: &[Complex32],
    zr: &[Complex32],
    sum_l: &mut [f64],
    sum_r: &mut [f64],
    sum_total: &mut [f64],
    sum_mid: &mut [f64],
    sum_side: &mut [f64],
    sum_l64: &mut [f64],
    sum_r64: &mut [f64],
    sum_cross_re: &mut [f64],
    sum_cross_im: &mut [f64],
    p_total_buf: &mut [f32],
    p_side_buf: &mut [f32],
) {
    #[cfg(target_arch = "x86")]
    use std::arch::x86::*;
    #[cfg(target_arch = "x86_64")]
    use std::arch::x86_64::*;

    #[inline(always)]
    unsafe fn add_m128_to_f64(dst: *mut f64, v: __m128) {
        let d = _mm256_cvtps_pd(v);
        let cur = _mm256_loadu_pd(dst);
        _mm256_storeu_pd(dst, _mm256_add_pd(cur, d));
    }

    let n_bins = zl.len();
    let l_ptr = zl.as_ptr() as *const f32;
    let r_ptr = zr.as_ptr() as *const f32;
    let half_v = _mm_set1_ps(0.5_f32);
    let floor_v = _mm_set1_ps(FLOOR_F32);

    let mut b = 0usize;
    while b + 4 <= n_bins {
        let l_lo = _mm_loadu_ps(l_ptr.add(b * 2));
        let l_hi = _mm_loadu_ps(l_ptr.add((b + 2) * 2));
        let l_re = _mm_shuffle_ps(l_lo, l_hi, 0x88);
        let l_im = _mm_shuffle_ps(l_lo, l_hi, 0xDD);

        let r_lo = _mm_loadu_ps(r_ptr.add(b * 2));
        let r_hi = _mm_loadu_ps(r_ptr.add((b + 2) * 2));
        let r_re = _mm_shuffle_ps(r_lo, r_hi, 0x88);
        let r_im = _mm_shuffle_ps(r_lo, r_hi, 0xDD);

        let rl = _mm_fmadd_ps(l_re, l_re, _mm_mul_ps(l_im, l_im));
        let rr = _mm_fmadd_ps(r_re, r_re, _mm_mul_ps(r_im, r_im));
        let cre = _mm_fmadd_ps(l_re, r_re, _mm_mul_ps(l_im, r_im));
        let cim = _mm_fmsub_ps(l_im, r_re, _mm_mul_ps(l_re, r_im));

        let s_re = _mm_mul_ps(half_v, _mm_sub_ps(l_re, r_re));
        let s_im = _mm_mul_ps(half_v, _mm_sub_ps(l_im, r_im));
        let rs = _mm_fmadd_ps(s_re, s_re, _mm_mul_ps(s_im, s_im));
        let rm = _mm_max_ps(_mm_sub_ps(_mm_mul_ps(half_v, _mm_add_ps(rl, rr)), rs), floor_v);
        let rs_f = _mm_max_ps(rs, floor_v);
        let pt = _mm_add_ps(rm, rs_f);
        let rl_f = _mm_max_ps(rl, floor_v);
        let rr_f = _mm_max_ps(rr, floor_v);

        _mm_storeu_ps(p_total_buf.as_mut_ptr().add(b), pt);
        _mm_storeu_ps(p_side_buf.as_mut_ptr().add(b), rs_f);

        add_m128_to_f64(sum_l.as_mut_ptr().add(b), rl_f);
        add_m128_to_f64(sum_r.as_mut_ptr().add(b), rr_f);
        add_m128_to_f64(sum_l64.as_mut_ptr().add(b), rl);
        add_m128_to_f64(sum_r64.as_mut_ptr().add(b), rr);
        add_m128_to_f64(sum_cross_re.as_mut_ptr().add(b), cre);
        add_m128_to_f64(sum_cross_im.as_mut_ptr().add(b), cim);
        add_m128_to_f64(sum_mid.as_mut_ptr().add(b), rm);
        add_m128_to_f64(sum_side.as_mut_ptr().add(b), rs_f);
        add_m128_to_f64(sum_total.as_mut_ptr().add(b), pt);

        b += 4;
    }
    if b < n_bins {
        accumulate_stereo_power_cross_scalar(
            &zl[b..],
            &zr[b..],
            &mut sum_l[b..],
            &mut sum_r[b..],
            &mut sum_total[b..],
            &mut sum_mid[b..],
            &mut sum_side[b..],
            &mut sum_l64[b..],
            &mut sum_r64[b..],
            &mut sum_cross_re[b..],
            &mut sum_cross_im[b..],
            &mut p_total_buf[b..],
            &mut p_side_buf[b..],
        );
    }
}

#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "neon")]
#[allow(clippy::too_many_arguments)]
unsafe fn accumulate_stereo_power_cross_neon(
    zl: &[Complex32],
    zr: &[Complex32],
    sum_l: &mut [f64],
    sum_r: &mut [f64],
    sum_total: &mut [f64],
    sum_mid: &mut [f64],
    sum_side: &mut [f64],
    sum_l64: &mut [f64],
    sum_r64: &mut [f64],
    sum_cross_re: &mut [f64],
    sum_cross_im: &mut [f64],
    p_total_buf: &mut [f32],
    p_side_buf: &mut [f32],
) {
    use std::arch::aarch64::*;

    #[inline(always)]
    unsafe fn add_f32x4_to_f64(dst: *mut f64, v: float32x4_t) {
        let d0 = vcvt_f64_f32(vget_low_f32(v));
        let d1 = vcvt_high_f64_f32(v);
        vst1q_f64(dst, vaddq_f64(vld1q_f64(dst), d0));
        vst1q_f64(dst.add(2), vaddq_f64(vld1q_f64(dst.add(2)), d1));
    }

    let n_bins = zl.len();
    let l_ptr = zl.as_ptr() as *const f32;
    let r_ptr = zr.as_ptr() as *const f32;
    let half_v = vdupq_n_f32(0.5_f32);
    let floor_v = vdupq_n_f32(FLOOR_F32);

    let mut b = 0usize;
    while b + 4 <= n_bins {
        let lp = vld2q_f32(l_ptr.add(b * 2));
        let rp = vld2q_f32(r_ptr.add(b * 2));
        let l_re = lp.0;
        let l_im = lp.1;
        let r_re = rp.0;
        let r_im = rp.1;

        let rl = vfmaq_f32(vmulq_f32(l_re, l_re), l_im, l_im);
        let rr = vfmaq_f32(vmulq_f32(r_re, r_re), r_im, r_im);
        let cre = vfmaq_f32(vmulq_f32(l_re, r_re), l_im, r_im);
        let cim = vfmsq_f32(vmulq_f32(l_im, r_re), l_re, r_im);

        let s_re = vmulq_f32(half_v, vsubq_f32(l_re, r_re));
        let s_im = vmulq_f32(half_v, vsubq_f32(l_im, r_im));
        let rs = vfmaq_f32(vmulq_f32(s_re, s_re), s_im, s_im);
        let rm = vmaxq_f32(vsubq_f32(vmulq_f32(half_v, vaddq_f32(rl, rr)), rs), floor_v);
        let rs_f = vmaxq_f32(rs, floor_v);
        let pt = vaddq_f32(rm, rs_f);
        let rl_f = vmaxq_f32(rl, floor_v);
        let rr_f = vmaxq_f32(rr, floor_v);

        vst1q_f32(p_total_buf.as_mut_ptr().add(b), pt);
        vst1q_f32(p_side_buf.as_mut_ptr().add(b), rs_f);

        add_f32x4_to_f64(sum_l.as_mut_ptr().add(b), rl_f);
        add_f32x4_to_f64(sum_r.as_mut_ptr().add(b), rr_f);
        add_f32x4_to_f64(sum_l64.as_mut_ptr().add(b), rl);
        add_f32x4_to_f64(sum_r64.as_mut_ptr().add(b), rr);
        add_f32x4_to_f64(sum_cross_re.as_mut_ptr().add(b), cre);
        add_f32x4_to_f64(sum_cross_im.as_mut_ptr().add(b), cim);
        add_f32x4_to_f64(sum_mid.as_mut_ptr().add(b), rm);
        add_f32x4_to_f64(sum_side.as_mut_ptr().add(b), rs_f);
        add_f32x4_to_f64(sum_total.as_mut_ptr().add(b), pt);

        b += 4;
    }
    if b < n_bins {
        accumulate_stereo_power_cross_scalar(
            &zl[b..],
            &zr[b..],
            &mut sum_l[b..],
            &mut sum_r[b..],
            &mut sum_total[b..],
            &mut sum_mid[b..],
            &mut sum_side[b..],
            &mut sum_l64[b..],
            &mut sum_r64[b..],
            &mut sum_cross_re[b..],
            &mut sum_cross_im[b..],
            &mut p_total_buf[b..],
            &mut p_side_buf[b..],
        );
    }
}

#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
#[allow(clippy::too_many_arguments)]
unsafe fn accumulate_stereo_power_cross_wasm_simd128(
    zl: &[Complex32],
    zr: &[Complex32],
    sum_l: &mut [f64],
    sum_r: &mut [f64],
    sum_total: &mut [f64],
    sum_mid: &mut [f64],
    sum_side: &mut [f64],
    sum_l64: &mut [f64],
    sum_r64: &mut [f64],
    sum_cross_re: &mut [f64],
    sum_cross_im: &mut [f64],
    p_total_buf: &mut [f32],
    p_side_buf: &mut [f32],
) {
    use core::arch::wasm32::*;

    #[inline(always)]
    unsafe fn add_v128_to_f64(dst: *mut f64, v: v128) {
        let d0 = f64x2_promote_low_f32x4(v);
        let d1 = f64x2_promote_low_f32x4(i32x4_shuffle::<2, 3, 0, 1>(v, v));
        v128_store(dst as *mut v128, f64x2_add(v128_load(dst as *const v128), d0));
        v128_store(
            dst.add(2) as *mut v128,
            f64x2_add(v128_load(dst.add(2) as *const v128), d1),
        );
    }

    let n_bins = zl.len();
    let l_ptr = zl.as_ptr() as *const f32;
    let r_ptr = zr.as_ptr() as *const f32;
    let half_v = f32x4_splat(0.5_f32);
    let floor_v = f32x4_splat(FLOOR_F32);

    let mut b = 0usize;
    while b + 4 <= n_bins {
        let l_lo = v128_load(l_ptr.add(b * 2) as *const v128);
        let l_hi = v128_load(l_ptr.add((b + 2) * 2) as *const v128);
        let l_re = i32x4_shuffle::<0, 2, 4, 6>(l_lo, l_hi);
        let l_im = i32x4_shuffle::<1, 3, 5, 7>(l_lo, l_hi);

        let r_lo = v128_load(r_ptr.add(b * 2) as *const v128);
        let r_hi = v128_load(r_ptr.add((b + 2) * 2) as *const v128);
        let r_re = i32x4_shuffle::<0, 2, 4, 6>(r_lo, r_hi);
        let r_im = i32x4_shuffle::<1, 3, 5, 7>(r_lo, r_hi);

        let rl = f32x4_add(f32x4_mul(l_re, l_re), f32x4_mul(l_im, l_im));
        let rr = f32x4_add(f32x4_mul(r_re, r_re), f32x4_mul(r_im, r_im));
        let cre = f32x4_add(f32x4_mul(l_re, r_re), f32x4_mul(l_im, r_im));
        let cim = f32x4_sub(f32x4_mul(l_im, r_re), f32x4_mul(l_re, r_im));

        let s_re = f32x4_mul(half_v, f32x4_sub(l_re, r_re));
        let s_im = f32x4_mul(half_v, f32x4_sub(l_im, r_im));
        let rs = f32x4_add(f32x4_mul(s_re, s_re), f32x4_mul(s_im, s_im));
        let rm = f32x4_pmax(
            floor_v,
            f32x4_sub(f32x4_mul(half_v, f32x4_add(rl, rr)), rs),
        );
        let rs_f = f32x4_pmax(floor_v, rs);
        let pt = f32x4_add(rm, rs_f);
        let rl_f = f32x4_pmax(floor_v, rl);
        let rr_f = f32x4_pmax(floor_v, rr);

        v128_store(p_total_buf.as_mut_ptr().add(b) as *mut v128, pt);
        v128_store(p_side_buf.as_mut_ptr().add(b) as *mut v128, rs_f);

        add_v128_to_f64(sum_l.as_mut_ptr().add(b), rl_f);
        add_v128_to_f64(sum_r.as_mut_ptr().add(b), rr_f);
        add_v128_to_f64(sum_l64.as_mut_ptr().add(b), rl);
        add_v128_to_f64(sum_r64.as_mut_ptr().add(b), rr);
        add_v128_to_f64(sum_cross_re.as_mut_ptr().add(b), cre);
        add_v128_to_f64(sum_cross_im.as_mut_ptr().add(b), cim);
        add_v128_to_f64(sum_mid.as_mut_ptr().add(b), rm);
        add_v128_to_f64(sum_side.as_mut_ptr().add(b), rs_f);
        add_v128_to_f64(sum_total.as_mut_ptr().add(b), pt);

        b += 4;
    }
    if b < n_bins {
        accumulate_stereo_power_cross_scalar(
            &zl[b..],
            &zr[b..],
            &mut sum_l[b..],
            &mut sum_r[b..],
            &mut sum_total[b..],
            &mut sum_mid[b..],
            &mut sum_side[b..],
            &mut sum_l64[b..],
            &mut sum_r64[b..],
            &mut sum_cross_re[b..],
            &mut sum_cross_im[b..],
            &mut p_total_buf[b..],
            &mut p_side_buf[b..],
        );
    }
}

#[allow(clippy::too_many_arguments)]
#[inline]
fn stereo_batch8_unpack_and_accum(
    batch_re: &[[f32; 8]],
    batch_im: &[[f32; 8]],
    batch_pt: &mut [f32],
    batch_ps: &mut [f32],
    sum_l: &mut [f64],
    sum_r: &mut [f64],
    sum_total: &mut [f64],
    sum_mid: &mut [f64],
    sum_side: &mut [f64],
    sum_l64: &mut [f64],
    sum_r64: &mut [f64],
    sum_cross_re: &mut [f64],
    sum_cross_im: &mut [f64],
) {
    let n = batch_re.len();
    assert!(n >= 2 && n.is_multiple_of(2) && batch_im.len() == n);
    let half = n / 2;
    let n_bins = half + 1;
    assert!(
        batch_pt.len() >= 8 * n_bins
            && batch_ps.len() >= 8 * n_bins
            && sum_l.len() >= n_bins
            && sum_r.len() >= n_bins
            && sum_total.len() >= n_bins
            && sum_mid.len() >= n_bins
            && sum_side.len() >= n_bins
            && sum_l64.len() >= n_bins
            && sum_r64.len() >= n_bins
            && sum_cross_re.len() >= n_bins
            && sum_cross_im.len() >= n_bins,
        "stereo_batch8_unpack_and_accum buffer length invariant violated"
    );

    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    if crate::fft::cpu_has_avx2_fma() {
        // SAFETY: all slice lengths >= `n_bins` / `n` / `8 * n_bins` asserted above; runtime `avx2` + `fma` verified.
        unsafe {
            stereo_batch8_unpack_and_accum_avx2(
                batch_re,
                batch_im,
                batch_pt,
                batch_ps,
                sum_l,
                sum_r,
                sum_total,
                sum_mid,
                sum_side,
                sum_l64,
                sum_r64,
                sum_cross_re,
                sum_cross_im,
            );
        }
        return;
    }
    #[cfg(target_arch = "aarch64")]
    if crate::fft::cpu_has_neon() {
        // SAFETY: all slice lengths >= `n_bins` / `n` / `8 * n_bins` asserted above; runtime `neon` verified.
        unsafe {
            stereo_batch8_unpack_and_accum_neon(
                batch_re,
                batch_im,
                batch_pt,
                batch_ps,
                sum_l,
                sum_r,
                sum_total,
                sum_mid,
                sum_side,
                sum_l64,
                sum_r64,
                sum_cross_re,
                sum_cross_im,
            );
        }
        return;
    }
    #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
    {
        // SAFETY: all slice lengths >= `n_bins` / `n` / `8 * n_bins` asserted above; `simd128` active.
        unsafe {
            stereo_batch8_unpack_and_accum_wasm_simd128(
                batch_re,
                batch_im,
                batch_pt,
                batch_ps,
                sum_l,
                sum_r,
                sum_total,
                sum_mid,
                sum_side,
                sum_l64,
                sum_r64,
                sum_cross_re,
                sum_cross_im,
            );
        }
        return;
    }

    #[allow(unreachable_code)]
    for b in 0..n_bins {
        let (cl_r, cl_i, cr_r, cr_i) = if b == 0 {
            (batch_re[0], [0.0_f32; 8], batch_im[0], [0.0_f32; 8])
        } else if b == half {
            (batch_re[half], [0.0_f32; 8], batch_im[half], [0.0_f32; 8])
        } else {
            let zr_p = batch_re[b];
            let zi_p = batch_im[b];
            let zr_m = batch_re[n - b];
            let zi_m = batch_im[n - b];
            let mut clr = [0.0_f32; 8];
            let mut cli = [0.0_f32; 8];
            let mut crr = [0.0_f32; 8];
            let mut cri = [0.0_f32; 8];
            for lane in 0..8 {
                clr[lane] = 0.5 * (zr_p[lane] + zr_m[lane]);
                cli[lane] = 0.5 * (zi_p[lane] - zi_m[lane]);
                crr[lane] = 0.5 * (zi_p[lane] + zi_m[lane]);
                cri[lane] = 0.5 * (zr_m[lane] - zr_p[lane]);
            }
            (clr, cli, crr, cri)
        };

        let mut acc_l = 0.0_f64;
        let mut acc_r = 0.0_f64;
        let mut acc_l64 = 0.0_f64;
        let mut acc_r64 = 0.0_f64;
        let mut acc_cre = 0.0_f64;
        let mut acc_cim = 0.0_f64;
        let mut acc_m = 0.0_f64;
        let mut acc_s = 0.0_f64;
        let mut acc_t = 0.0_f64;
        for lane in 0..8 {
            let lr = cl_r[lane];
            let li = cl_i[lane];
            let rr_v = cr_r[lane];
            let ri_v = cr_i[lane];
            let rl = lr * lr + li * li;
            let rr = rr_v * rr_v + ri_v * ri_v;
            let s_re = 0.5_f32 * (lr - rr_v);
            let s_im = 0.5_f32 * (li - ri_v);
            let rs = s_re * s_re + s_im * s_im;
            let rm = (0.5_f32 * (rl + rr) - rs).max(0.0_f32).max(FLOOR_F32);
            let rs_f = rs.max(FLOOR_F32);
            let pt = rm + rs_f;
            acc_l += rl.max(FLOOR_F32) as f64;
            acc_r += rr.max(FLOOR_F32) as f64;
            acc_l64 += rl as f64;
            acc_r64 += rr as f64;
            acc_cre += (lr * rr_v + li * ri_v) as f64;
            acc_cim += (li * rr_v - lr * ri_v) as f64;
            acc_m += rm as f64;
            acc_s += rs_f as f64;
            acc_t += pt as f64;
            batch_pt[lane * n_bins + b] = pt;
            batch_ps[lane * n_bins + b] = rs_f;
        }
        sum_l[b] += acc_l;
        sum_r[b] += acc_r;
        sum_l64[b] += acc_l64;
        sum_r64[b] += acc_r64;
        sum_cross_re[b] += acc_cre;
        sum_cross_im[b] += acc_cim;
        sum_mid[b] += acc_m;
        sum_side[b] += acc_s;
        sum_total[b] += acc_t;
    }
}

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
#[target_feature(enable = "avx2", enable = "fma")]
#[allow(clippy::too_many_arguments)]
unsafe fn stereo_batch8_unpack_and_accum_avx2(
    batch_re: &[[f32; 8]],
    batch_im: &[[f32; 8]],
    batch_pt: &mut [f32],
    batch_ps: &mut [f32],
    sum_l: &mut [f64],
    sum_r: &mut [f64],
    sum_total: &mut [f64],
    sum_mid: &mut [f64],
    sum_side: &mut [f64],
    sum_l64: &mut [f64],
    sum_r64: &mut [f64],
    sum_cross_re: &mut [f64],
    sum_cross_im: &mut [f64],
) {
    #[cfg(target_arch = "x86")]
    use std::arch::x86::*;
    #[cfg(target_arch = "x86_64")]
    use std::arch::x86_64::*;

    #[inline(always)]
    unsafe fn sum8_f32_to_f64(v: __m256) -> f64 {
        let lo = _mm256_cvtps_pd(_mm256_castps256_ps128(v));
        let hi = _mm256_cvtps_pd(_mm256_extractf128_ps(v, 1));
        let s4 = _mm256_add_pd(lo, hi);
        let lo2 = _mm256_castpd256_pd128(s4);
        let hi2 = _mm256_extractf128_pd(s4, 1);
        let s2 = _mm_add_pd(lo2, hi2);
        let shuf = _mm_unpackhi_pd(s2, s2);
        _mm_cvtsd_f64(_mm_add_sd(s2, shuf))
    }

    let n = batch_re.len();
    let half = n / 2;
    let n_bins = half + 1;
    let re_ptr = batch_re.as_ptr() as *const f32;
    let im_ptr = batch_im.as_ptr() as *const f32;
    let pt_ptr = batch_pt.as_mut_ptr();
    let ps_ptr = batch_ps.as_mut_ptr();
    let half_v = _mm256_set1_ps(0.5_f32);
    let floor_v = _mm256_set1_ps(FLOOR_F32);
    let zero_v = _mm256_setzero_ps();

    for b in 0..n_bins {
        let (cl_re, cl_im, cr_re, cr_im) = if b == 0 {
            (
                _mm256_loadu_ps(re_ptr),
                zero_v,
                _mm256_loadu_ps(im_ptr),
                zero_v,
            )
        } else if b == half {
            (
                _mm256_loadu_ps(re_ptr.add(half * 8)),
                zero_v,
                _mm256_loadu_ps(im_ptr.add(half * 8)),
                zero_v,
            )
        } else {
            let zr_p = _mm256_loadu_ps(re_ptr.add(b * 8));
            let zi_p = _mm256_loadu_ps(im_ptr.add(b * 8));
            let zr_m = _mm256_loadu_ps(re_ptr.add((n - b) * 8));
            let zi_m = _mm256_loadu_ps(im_ptr.add((n - b) * 8));
            (
                _mm256_mul_ps(half_v, _mm256_add_ps(zr_p, zr_m)),
                _mm256_mul_ps(half_v, _mm256_sub_ps(zi_p, zi_m)),
                _mm256_mul_ps(half_v, _mm256_add_ps(zi_p, zi_m)),
                _mm256_mul_ps(half_v, _mm256_sub_ps(zr_m, zr_p)),
            )
        };

        let rl = _mm256_fmadd_ps(cl_re, cl_re, _mm256_mul_ps(cl_im, cl_im));
        let rr = _mm256_fmadd_ps(cr_re, cr_re, _mm256_mul_ps(cr_im, cr_im));
        let cre = _mm256_fmadd_ps(cl_re, cr_re, _mm256_mul_ps(cl_im, cr_im));
        let cim = _mm256_fmsub_ps(cl_im, cr_re, _mm256_mul_ps(cl_re, cr_im));

        let s_re = _mm256_mul_ps(half_v, _mm256_sub_ps(cl_re, cr_re));
        let s_im = _mm256_mul_ps(half_v, _mm256_sub_ps(cl_im, cr_im));
        let rs = _mm256_fmadd_ps(s_re, s_re, _mm256_mul_ps(s_im, s_im));
        let rm = _mm256_max_ps(
            _mm256_sub_ps(_mm256_mul_ps(half_v, _mm256_add_ps(rl, rr)), rs),
            floor_v,
        );
        let rs_f = _mm256_max_ps(rs, floor_v);
        let pt = _mm256_add_ps(rm, rs_f);
        let rl_f = _mm256_max_ps(rl, floor_v);
        let rr_f = _mm256_max_ps(rr, floor_v);

        let mut pt_lanes = [0.0_f32; 8];
        let mut ps_lanes = [0.0_f32; 8];
        _mm256_storeu_ps(pt_lanes.as_mut_ptr(), pt);
        _mm256_storeu_ps(ps_lanes.as_mut_ptr(), rs_f);
        for lane in 0..8 {
            *pt_ptr.add(lane * n_bins + b) = pt_lanes[lane];
            *ps_ptr.add(lane * n_bins + b) = ps_lanes[lane];
        }

        *sum_l.get_unchecked_mut(b) += sum8_f32_to_f64(rl_f);
        *sum_r.get_unchecked_mut(b) += sum8_f32_to_f64(rr_f);
        *sum_l64.get_unchecked_mut(b) += sum8_f32_to_f64(rl);
        *sum_r64.get_unchecked_mut(b) += sum8_f32_to_f64(rr);
        *sum_cross_re.get_unchecked_mut(b) += sum8_f32_to_f64(cre);
        *sum_cross_im.get_unchecked_mut(b) += sum8_f32_to_f64(cim);
        *sum_mid.get_unchecked_mut(b) += sum8_f32_to_f64(rm);
        *sum_side.get_unchecked_mut(b) += sum8_f32_to_f64(rs_f);
        *sum_total.get_unchecked_mut(b) += sum8_f32_to_f64(pt);
    }
}

#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "neon")]
#[allow(clippy::too_many_arguments)]
unsafe fn stereo_batch8_unpack_and_accum_neon(
    batch_re: &[[f32; 8]],
    batch_im: &[[f32; 8]],
    batch_pt: &mut [f32],
    batch_ps: &mut [f32],
    sum_l: &mut [f64],
    sum_r: &mut [f64],
    sum_total: &mut [f64],
    sum_mid: &mut [f64],
    sum_side: &mut [f64],
    sum_l64: &mut [f64],
    sum_r64: &mut [f64],
    sum_cross_re: &mut [f64],
    sum_cross_im: &mut [f64],
) {
    use std::arch::aarch64::*;

    #[inline(always)]
    unsafe fn sum4_f32_to_f64(v: float32x4_t) -> f64 {
        let d0 = vcvt_f64_f32(vget_low_f32(v));
        let d1 = vcvt_high_f64_f32(v);
        let s = vaddq_f64(d0, d1);
        vgetq_lane_f64(s, 0) + vgetq_lane_f64(s, 1)
    }

    let n = batch_re.len();
    let half = n / 2;
    let n_bins = half + 1;
    let re_ptr = batch_re.as_ptr() as *const f32;
    let im_ptr = batch_im.as_ptr() as *const f32;
    let pt_ptr = batch_pt.as_mut_ptr();
    let ps_ptr = batch_ps.as_mut_ptr();
    let half_v = vdupq_n_f32(0.5_f32);
    let floor_v = vdupq_n_f32(FLOOR_F32);
    let zero_v = vdupq_n_f32(0.0_f32);

    for b in 0..n_bins {
        let mut acc_l = 0.0_f64;
        let mut acc_r = 0.0_f64;
        let mut acc_l64 = 0.0_f64;
        let mut acc_r64 = 0.0_f64;
        let mut acc_cre = 0.0_f64;
        let mut acc_cim = 0.0_f64;
        let mut acc_m = 0.0_f64;
        let mut acc_s = 0.0_f64;
        let mut acc_t = 0.0_f64;

        for h in [0usize, 4usize] {
            let (cl_re, cl_im, cr_re, cr_im) = if b == 0 {
                (
                    vld1q_f32(re_ptr.add(h)),
                    zero_v,
                    vld1q_f32(im_ptr.add(h)),
                    zero_v,
                )
            } else if b == half {
                (
                    vld1q_f32(re_ptr.add(half * 8 + h)),
                    zero_v,
                    vld1q_f32(im_ptr.add(half * 8 + h)),
                    zero_v,
                )
            } else {
                let zr_p = vld1q_f32(re_ptr.add(b * 8 + h));
                let zi_p = vld1q_f32(im_ptr.add(b * 8 + h));
                let zr_m = vld1q_f32(re_ptr.add((n - b) * 8 + h));
                let zi_m = vld1q_f32(im_ptr.add((n - b) * 8 + h));
                (
                    vmulq_f32(half_v, vaddq_f32(zr_p, zr_m)),
                    vmulq_f32(half_v, vsubq_f32(zi_p, zi_m)),
                    vmulq_f32(half_v, vaddq_f32(zi_p, zi_m)),
                    vmulq_f32(half_v, vsubq_f32(zr_m, zr_p)),
                )
            };

            let rl = vfmaq_f32(vmulq_f32(cl_re, cl_re), cl_im, cl_im);
            let rr = vfmaq_f32(vmulq_f32(cr_re, cr_re), cr_im, cr_im);
            let cre = vfmaq_f32(vmulq_f32(cl_re, cr_re), cl_im, cr_im);
            let cim = vfmsq_f32(vmulq_f32(cl_im, cr_re), cl_re, cr_im);

            let s_re = vmulq_f32(half_v, vsubq_f32(cl_re, cr_re));
            let s_im = vmulq_f32(half_v, vsubq_f32(cl_im, cr_im));
            let rs = vfmaq_f32(vmulq_f32(s_re, s_re), s_im, s_im);
            let rm = vmaxq_f32(vsubq_f32(vmulq_f32(half_v, vaddq_f32(rl, rr)), rs), floor_v);
            let rs_f = vmaxq_f32(rs, floor_v);
            let pt = vaddq_f32(rm, rs_f);
            let rl_f = vmaxq_f32(rl, floor_v);
            let rr_f = vmaxq_f32(rr, floor_v);

            let mut pt_lanes = [0.0_f32; 4];
            let mut ps_lanes = [0.0_f32; 4];
            vst1q_f32(pt_lanes.as_mut_ptr(), pt);
            vst1q_f32(ps_lanes.as_mut_ptr(), rs_f);
            for lane in 0..4 {
                *pt_ptr.add((h + lane) * n_bins + b) = pt_lanes[lane];
                *ps_ptr.add((h + lane) * n_bins + b) = ps_lanes[lane];
            }

            acc_l += sum4_f32_to_f64(rl_f);
            acc_r += sum4_f32_to_f64(rr_f);
            acc_l64 += sum4_f32_to_f64(rl);
            acc_r64 += sum4_f32_to_f64(rr);
            acc_cre += sum4_f32_to_f64(cre);
            acc_cim += sum4_f32_to_f64(cim);
            acc_m += sum4_f32_to_f64(rm);
            acc_s += sum4_f32_to_f64(rs_f);
            acc_t += sum4_f32_to_f64(pt);
        }

        *sum_l.get_unchecked_mut(b) += acc_l;
        *sum_r.get_unchecked_mut(b) += acc_r;
        *sum_l64.get_unchecked_mut(b) += acc_l64;
        *sum_r64.get_unchecked_mut(b) += acc_r64;
        *sum_cross_re.get_unchecked_mut(b) += acc_cre;
        *sum_cross_im.get_unchecked_mut(b) += acc_cim;
        *sum_mid.get_unchecked_mut(b) += acc_m;
        *sum_side.get_unchecked_mut(b) += acc_s;
        *sum_total.get_unchecked_mut(b) += acc_t;
    }
}

#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
#[allow(clippy::too_many_arguments)]
unsafe fn stereo_batch8_unpack_and_accum_wasm_simd128(
    batch_re: &[[f32; 8]],
    batch_im: &[[f32; 8]],
    batch_pt: &mut [f32],
    batch_ps: &mut [f32],
    sum_l: &mut [f64],
    sum_r: &mut [f64],
    sum_total: &mut [f64],
    sum_mid: &mut [f64],
    sum_side: &mut [f64],
    sum_l64: &mut [f64],
    sum_r64: &mut [f64],
    sum_cross_re: &mut [f64],
    sum_cross_im: &mut [f64],
) {
    use core::arch::wasm32::*;

    #[inline(always)]
    unsafe fn sum4_f32_to_f64(v: v128) -> f64 {
        let d0 = f64x2_promote_low_f32x4(v);
        let d1 = f64x2_promote_low_f32x4(i32x4_shuffle::<2, 3, 0, 1>(v, v));
        let s = f64x2_add(d0, d1);
        f64x2_extract_lane::<0>(s) + f64x2_extract_lane::<1>(s)
    }

    let n = batch_re.len();
    let half = n / 2;
    let n_bins = half + 1;
    let re_ptr = batch_re.as_ptr() as *const v128;
    let im_ptr = batch_im.as_ptr() as *const v128;
    let pt_ptr = batch_pt.as_mut_ptr();
    let ps_ptr = batch_ps.as_mut_ptr();
    let half_v = f32x4_splat(0.5_f32);
    let floor_v = f32x4_splat(FLOOR_F32);
    let zero_v = f32x4_splat(0.0_f32);

    for b in 0..n_bins {
        let mut acc_l = 0.0_f64;
        let mut acc_r = 0.0_f64;
        let mut acc_l64 = 0.0_f64;
        let mut acc_r64 = 0.0_f64;
        let mut acc_cre = 0.0_f64;
        let mut acc_cim = 0.0_f64;
        let mut acc_m = 0.0_f64;
        let mut acc_s = 0.0_f64;
        let mut acc_t = 0.0_f64;

        for h in 0..2usize {
            let (cl_re, cl_im, cr_re, cr_im) = if b == 0 {
                (v128_load(re_ptr.add(h)), zero_v, v128_load(im_ptr.add(h)), zero_v)
            } else if b == half {
                (
                    v128_load(re_ptr.add(half * 2 + h)),
                    zero_v,
                    v128_load(im_ptr.add(half * 2 + h)),
                    zero_v,
                )
            } else {
                let zr_p = v128_load(re_ptr.add(b * 2 + h));
                let zi_p = v128_load(im_ptr.add(b * 2 + h));
                let zr_m = v128_load(re_ptr.add((n - b) * 2 + h));
                let zi_m = v128_load(im_ptr.add((n - b) * 2 + h));
                (
                    f32x4_mul(half_v, f32x4_add(zr_p, zr_m)),
                    f32x4_mul(half_v, f32x4_sub(zi_p, zi_m)),
                    f32x4_mul(half_v, f32x4_add(zi_p, zi_m)),
                    f32x4_mul(half_v, f32x4_sub(zr_m, zr_p)),
                )
            };

            let rl = f32x4_add(f32x4_mul(cl_re, cl_re), f32x4_mul(cl_im, cl_im));
            let rr = f32x4_add(f32x4_mul(cr_re, cr_re), f32x4_mul(cr_im, cr_im));
            let cre = f32x4_add(f32x4_mul(cl_re, cr_re), f32x4_mul(cl_im, cr_im));
            let cim = f32x4_sub(f32x4_mul(cl_im, cr_re), f32x4_mul(cl_re, cr_im));

            let s_re = f32x4_mul(half_v, f32x4_sub(cl_re, cr_re));
            let s_im = f32x4_mul(half_v, f32x4_sub(cl_im, cr_im));
            let rs = f32x4_add(f32x4_mul(s_re, s_re), f32x4_mul(s_im, s_im));
            let rm = f32x4_pmax(
                floor_v,
                f32x4_sub(f32x4_mul(half_v, f32x4_add(rl, rr)), rs),
            );
            let rs_f = f32x4_pmax(floor_v, rs);
            let pt = f32x4_add(rm, rs_f);
            let rl_f = f32x4_pmax(floor_v, rl);
            let rr_f = f32x4_pmax(floor_v, rr);

            let mut pt_lanes = [0.0_f32; 4];
            let mut ps_lanes = [0.0_f32; 4];
            v128_store(pt_lanes.as_mut_ptr() as *mut v128, pt);
            v128_store(ps_lanes.as_mut_ptr() as *mut v128, rs_f);
            let lane_base = h * 4;
            for lane in 0..4 {
                *pt_ptr.add((lane_base + lane) * n_bins + b) = pt_lanes[lane];
                *ps_ptr.add((lane_base + lane) * n_bins + b) = ps_lanes[lane];
            }

            acc_l += sum4_f32_to_f64(rl_f);
            acc_r += sum4_f32_to_f64(rr_f);
            acc_l64 += sum4_f32_to_f64(rl);
            acc_r64 += sum4_f32_to_f64(rr);
            acc_cre += sum4_f32_to_f64(cre);
            acc_cim += sum4_f32_to_f64(cim);
            acc_m += sum4_f32_to_f64(rm);
            acc_s += sum4_f32_to_f64(rs_f);
            acc_t += sum4_f32_to_f64(pt);
        }

        *sum_l.get_unchecked_mut(b) += acc_l;
        *sum_r.get_unchecked_mut(b) += acc_r;
        *sum_l64.get_unchecked_mut(b) += acc_l64;
        *sum_r64.get_unchecked_mut(b) += acc_r64;
        *sum_cross_re.get_unchecked_mut(b) += acc_cre;
        *sum_cross_im.get_unchecked_mut(b) += acc_cim;
        *sum_mid.get_unchecked_mut(b) += acc_m;
        *sum_side.get_unchecked_mut(b) += acc_s;
        *sum_total.get_unchecked_mut(b) += acc_t;
    }
}

#[inline]
fn accumulate_mono_power(zl: &[Complex32], sum_l: &mut [f64], p_total_buf: &mut [f32]) {
    let n_bins = zl.len();
    assert!(sum_l.len() >= n_bins && p_total_buf.len() >= n_bins);
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    if n_bins >= 4 && crate::fft::cpu_has_avx2_fma() {
        // SAFETY: slice lengths >= `n_bins` asserted above; runtime `avx2` + `fma` verified.
        unsafe {
            accumulate_mono_power_avx2(zl, sum_l, p_total_buf);
        }
        return;
    }
    #[cfg(target_arch = "aarch64")]
    if n_bins >= 4 && crate::fft::cpu_has_neon() {
        // SAFETY: slice lengths >= `n_bins` asserted above; runtime `neon` verified.
        unsafe {
            accumulate_mono_power_neon(zl, sum_l, p_total_buf);
        }
        return;
    }
    #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
    if n_bins >= 4 {
        // SAFETY: slice lengths >= `n_bins` asserted above; `simd128` active.
        unsafe {
            accumulate_mono_power_wasm_simd128(zl, sum_l, p_total_buf);
        }
        return;
    }
    for b in 0..n_bins {
        let c = zl[b];
        let p = (c.re * c.re + c.im * c.im).max(FLOOR_F32);
        sum_l[b] += p as f64;
        p_total_buf[b] = p;
    }
}

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
#[target_feature(enable = "avx2", enable = "fma")]
unsafe fn accumulate_mono_power_avx2(zl: &[Complex32], sum_l: &mut [f64], p_total_buf: &mut [f32]) {
    #[cfg(target_arch = "x86")]
    use std::arch::x86::*;
    #[cfg(target_arch = "x86_64")]
    use std::arch::x86_64::*;

    let n_bins = zl.len();
    let l_ptr = zl.as_ptr() as *const f32;
    let floor_v = _mm_set1_ps(FLOOR_F32);
    let mut b = 0usize;
    while b + 4 <= n_bins {
        let lo = _mm_loadu_ps(l_ptr.add(b * 2));
        let hi = _mm_loadu_ps(l_ptr.add((b + 2) * 2));
        let re = _mm_shuffle_ps(lo, hi, 0x88);
        let im = _mm_shuffle_ps(lo, hi, 0xDD);
        let p = _mm_max_ps(_mm_fmadd_ps(re, re, _mm_mul_ps(im, im)), floor_v);
        _mm_storeu_ps(p_total_buf.as_mut_ptr().add(b), p);
        let pd = _mm256_cvtps_pd(p);
        let cur = _mm256_loadu_pd(sum_l.as_ptr().add(b));
        _mm256_storeu_pd(sum_l.as_mut_ptr().add(b), _mm256_add_pd(cur, pd));
        b += 4;
    }
    while b < n_bins {
        let c = *zl.get_unchecked(b);
        let p = (c.re * c.re + c.im * c.im).max(FLOOR_F32);
        *sum_l.get_unchecked_mut(b) += p as f64;
        *p_total_buf.get_unchecked_mut(b) = p;
        b += 1;
    }
}

#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "neon")]
unsafe fn accumulate_mono_power_neon(zl: &[Complex32], sum_l: &mut [f64], p_total_buf: &mut [f32]) {
    use std::arch::aarch64::*;

    let n_bins = zl.len();
    let l_ptr = zl.as_ptr() as *const f32;
    let floor_v = vdupq_n_f32(FLOOR_F32);
    let mut b = 0usize;
    while b + 4 <= n_bins {
        let lp = vld2q_f32(l_ptr.add(b * 2));
        let p = vmaxq_f32(vfmaq_f32(vmulq_f32(lp.0, lp.0), lp.1, lp.1), floor_v);
        vst1q_f32(p_total_buf.as_mut_ptr().add(b), p);
        let d0 = vcvt_f64_f32(vget_low_f32(p));
        let d1 = vcvt_high_f64_f32(p);
        vst1q_f64(
            sum_l.as_mut_ptr().add(b),
            vaddq_f64(vld1q_f64(sum_l.as_ptr().add(b)), d0),
        );
        vst1q_f64(
            sum_l.as_mut_ptr().add(b + 2),
            vaddq_f64(vld1q_f64(sum_l.as_ptr().add(b + 2)), d1),
        );
        b += 4;
    }
    while b < n_bins {
        let c = *zl.get_unchecked(b);
        let p = (c.re * c.re + c.im * c.im).max(FLOOR_F32);
        *sum_l.get_unchecked_mut(b) += p as f64;
        *p_total_buf.get_unchecked_mut(b) = p;
        b += 1;
    }
}

#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
unsafe fn accumulate_mono_power_wasm_simd128(
    zl: &[Complex32],
    sum_l: &mut [f64],
    p_total_buf: &mut [f32],
) {
    use core::arch::wasm32::*;

    let n_bins = zl.len();
    let l_ptr = zl.as_ptr() as *const f32;
    let floor_v = f32x4_splat(FLOOR_F32);
    let mut b = 0usize;
    while b + 4 <= n_bins {
        let lo = v128_load(l_ptr.add(b * 2) as *const v128);
        let hi = v128_load(l_ptr.add((b + 2) * 2) as *const v128);
        let re = i32x4_shuffle::<0, 2, 4, 6>(lo, hi);
        let im = i32x4_shuffle::<1, 3, 5, 7>(lo, hi);
        let p = f32x4_pmax(floor_v, f32x4_add(f32x4_mul(re, re), f32x4_mul(im, im)));
        v128_store(p_total_buf.as_mut_ptr().add(b) as *mut v128, p);
        let d0 = f64x2_promote_low_f32x4(p);
        let d1 = f64x2_promote_low_f32x4(i32x4_shuffle::<2, 3, 0, 1>(p, p));
        let sp = sum_l.as_mut_ptr().add(b) as *mut v128;
        v128_store(sp, f64x2_add(v128_load(sp), d0));
        v128_store(sp.add(1), f64x2_add(v128_load(sp.add(1)), d1));
        b += 4;
    }
    while b < n_bins {
        let c = *zl.get_unchecked(b);
        let p = (c.re * c.re + c.im * c.im).max(FLOOR_F32);
        *sum_l.get_unchecked_mut(b) += p as f64;
        *p_total_buf.get_unchecked_mut(b) = p;
        b += 1;
    }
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
        let mut audio = if needs_heap {
            if let Some(wp) = worst_pos {
                std::mem::take(&mut self.selected[wp].audio)
            } else {
                Vec::new()
            }
        } else {
            Vec::new()
        };
        audio.resize(slice.len(), 0.0);
        for (dst, &s) in audio.iter_mut().zip(slice.iter()) {
            *dst = (s as f32) * sf32;
        }

        self.store_selected_block(
            needs_backup,
            needs_heap,
            needs_quiet,
            needs_unclip,
            unclip_cand,
            worst_pos,
            rms_db,
            e_diff,
            idx,
            start,
            n_ch,
            audio,
        );
    }

    /// Accumulates spectral activity directly from planar `i32` channel slices without
    /// requiring callers to interleave every decoded block into a staging slab.
    pub fn add_planar_i32(&mut self, channels: &[&[i32]], n_frames: usize, offset: u64) {
        let eff_ch = self.channels.min(channels.len());
        if n_frames == 0 || eff_ch == 0 {
            return;
        }
        let mut min_ch_len = n_frames;
        for ch in 0..eff_ch {
            min_ch_len = min_ch_len.min(channels[ch].len());
        }
        if min_ch_len == 0 {
            return;
        }
        let effective_frames = if let Some(max_s) = self.max_sample {
            if offset >= max_s {
                return;
            }
            ((max_s - offset) as usize).min(min_ch_len)
        } else {
            min_ch_len
        };
        if effective_frames == 0 {
            return;
        }

        let n_ch = self.channels;
        let (rms_db, e_diff, last_m) = activity_score_planar_i32(
            channels,
            effective_frames,
            eff_ch,
            self.scale_f64,
            self.last_mono,
        );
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
            let thr_clip_u32 = thr_clip.ceil().min(u32::MAX as f64) as u32;
            let mut n_clip = 0usize;
            for ch in 0..eff_ch {
                for &s in &channels[ch][..effective_frames] {
                    if s.unsigned_abs() >= thr_clip_u32 {
                        n_clip += 1;
                    }
                }
            }
            let denom = (effective_frames * n_ch).max(1) as f64;
            let clip_frac = (n_clip as f64) / denom;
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
        let mut audio = if needs_heap {
            if let Some(wp) = worst_pos {
                std::mem::take(&mut self.selected[wp].audio)
            } else {
                Vec::new()
            }
        } else {
            Vec::new()
        };
        audio.resize(effective_frames * n_ch, 0.0);
        match (n_ch, eff_ch) {
            (1, 1) => {
                let ch0 = &channels[0][..effective_frames];
                for (dst, &s) in audio.iter_mut().zip(ch0.iter()) {
                    *dst = (s as f32) * sf32;
                }
            }
            (2, 2) => {
                let ch0 = &channels[0][..effective_frames];
                let ch1 = &channels[1][..effective_frames];
                for (i, dst) in audio.as_chunks_mut::<2>().0.iter_mut().enumerate() {
                    dst[0] = (ch0[i] as f32) * sf32;
                    dst[1] = (ch1[i] as f32) * sf32;
                }
            }
            _ => {
                for i in 0..effective_frames {
                    let base = i * n_ch;
                    for ch in 0..eff_ch {
                        audio[base + ch] = (channels[ch][i] as f32) * sf32;
                    }
                    for ch in eff_ch..n_ch {
                        audio[base + ch] = 0.0;
                    }
                }
            }
        }

        self.store_selected_block(
            needs_backup,
            needs_heap,
            needs_quiet,
            needs_unclip,
            unclip_cand,
            worst_pos,
            rms_db,
            e_diff,
            idx,
            offset,
            n_ch,
            audio,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn store_selected_block(
        &mut self,
        needs_backup: bool,
        needs_heap: bool,
        needs_quiet: bool,
        needs_unclip: bool,
        unclip_cand: Option<(u8, f64, f64, usize)>,
        worst_pos: Option<usize>,
        rms_db: f64,
        e_diff: f64,
        idx: usize,
        start: u64,
        n_ch: usize,
        audio: Vec<f32>,
    ) {
        let mut audio_opt = Some(audio);
        if needs_backup {
            let buf = if needs_heap || needs_quiet || needs_unclip {
                audio_opt.as_ref().unwrap().clone()
            } else {
                audio_opt.take().unwrap()
            };
            self.backup = Some((
                rms_db,
                SelectedBlock {
                    e_diff,
                    index: idx,
                    start,
                    channels: n_ch,
                    audio: buf,
                },
            ));
        }
        if needs_quiet {
            let buf = if needs_heap || needs_unclip {
                audio_opt.as_ref().unwrap().clone()
            } else {
                audio_opt.take().unwrap()
            };
            self.quiet_block = Some((rms_db, buf));
        }
        if needs_unclip {
            if let Some((tier, neg_cf, ed, i)) = unclip_cand {
                let buf = if needs_heap {
                    audio_opt.as_ref().unwrap().clone()
                } else {
                    audio_opt.take().unwrap()
                };
                self.unclipped_block = Some(UnclippedBlock {
                    tier,
                    neg_clip_frac: neg_cf,
                    e_diff: ed,
                    index: i,
                    _start: start,
                    channels: n_ch,
                    audio: buf,
                });
            }
        }
        if needs_heap {
            let entry = SelectedBlock {
                e_diff,
                index: idx,
                start,
                channels: n_ch,
                audio: audio_opt.take().unwrap(),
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

        let r2c = cached_rfft_plan(nperseg);
        let c2c_opt = if nperseg.is_power_of_two() {
            Some(cached_radix2_plan(nperseg))
        } else {
            None
        };
        let mut fft_in = vec![0.0_f32; nperseg];
        let mut fft_in_r = Vec::new();
        let mut fft_scratch = r2c.make_scratch();

        let mut sum_l = vec![0.0_f64; n_bins];
        let mut sum_r = if effective_stereo {
            vec![0.0_f64; n_bins]
        } else {
            Vec::new()
        };
        let mut sum_total = if effective_stereo {
            vec![0.0_f64; n_bins]
        } else {
            Vec::new()
        };
        let mut sum_mid = if effective_stereo {
            vec![0.0_f64; n_bins]
        } else {
            Vec::new()
        };
        let mut sum_side = if effective_stereo {
            vec![0.0_f64; n_bins]
        } else {
            Vec::new()
        };
        let mut sum_l64 = if effective_stereo {
            vec![0.0_f64; n_bins]
        } else {
            Vec::new()
        };
        let mut sum_r64 = if effective_stereo {
            vec![0.0_f64; n_bins]
        } else {
            Vec::new()
        };
        let mut sum_cross_re = if effective_stereo {
            vec![0.0_f64; n_bins]
        } else {
            Vec::new()
        };
        let mut sum_cross_im = if effective_stereo {
            vec![0.0_f64; n_bins]
        } else {
            Vec::new()
        };

        let track_hires_unclip = self.sr >= 88200;
        let mut sum_mid_unclip = if track_hires_unclip {
            vec![0.0_f64; n_bins]
        } else {
            Vec::new()
        };
        let mut frames_unclip = 0usize;
        let mut frames_clipped = 0usize;

        let mut psycho = PsychoacousticStftAccumulator::new(self.sr);
        psycho.reserve_frames(frames_est);
        let mut frames = 0usize;

        let mut zl = vec![Complex32::new(0.0, 0.0); n_bins];
        let mut zr = if effective_stereo {
            vec![Complex32::new(0.0, 0.0); n_bins]
        } else {
            Vec::new()
        };
        let mut p_total_buf = vec![0.0_f32; n_bins];
        let mut p_side_buf = if effective_stereo {
            vec![0.0_f32; n_bins]
        } else {
            Vec::new()
        };

        let mut z_ch_flat: Vec<Complex32> = Vec::new();
        let mut stereo_buf: Vec<Complex32> = Vec::new();
        let mut batch_re: Vec<[f32; 8]> = Vec::new();
        let mut batch_im: Vec<[f32; 8]> = Vec::new();
        let mut batch_pt: Vec<f32> = Vec::new();
        let mut batch_ps: Vec<f32> = Vec::new();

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
                z_ch_flat.resize(n_act * n_bins, Complex32::new(0.0, 0.0));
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
                        let z_dst = &mut z_ch_flat[pos * n_bins..(pos + 1) * n_bins];
                        r2c.process(&fft_in, z_dst, &mut fft_scratch);
                        for b in 0..n_bins {
                            let c = z_dst[b];
                            let p = (c.re * c.re + c.im * c.im).max(FLOOR_F32);
                            p_total_buf[b] += p;
                        }
                    }
                    for b in 0..n_bins {
                        p_total_buf[b] *= inv_act;
                    }

                    if effective_stereo {
                        let (i0, i1) = (p0_pos.unwrap(), p1_pos.unwrap());
                        let zl_s = &z_ch_flat[i0 * n_bins..(i0 + 1) * n_bins];
                        let zr_s = &z_ch_flat[i1 * n_bins..(i1 + 1) * n_bins];
                        for b in 0..n_bins {
                            let cl = zl_s[b];
                            let cr = zr_s[b];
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
                let mut f_idx = 0usize;

                if let Some(ref c2c) = c2c_opt {
                    if n_frames_blk >= 8 {
                        batch_re.resize(nperseg, [0.0_f32; 8]);
                        batch_im.resize(nperseg, [0.0_f32; 8]);
                        batch_pt.resize(8 * n_bins, 0.0_f32);
                        batch_ps.resize(8 * n_bins, 0.0_f32);

                        while f_idx + 8 <= n_frames_blk {
                            let mut unclip_mask = 0u8;
                            if n_ch == 2 {
                                if track_hires_unclip {
                                    for lane in 0..8usize {
                                        let base = (f_idx + lane) * hop;
                                        let frame_slice = &blk.audio[base * 2..(base + nperseg) * 2];
                                        let mut pk = 0.0_f32;
                                        let mut sum_sq_l = 0.0_f32;
                                        let mut sum_sq_r = 0.0_f32;
                                        for (k, pair) in frame_slice.as_chunks::<2>().0.iter().enumerate() {
                                            let sl = pair[0];
                                            let sr_s = pair[1];
                                            let w = scaled_window[k];
                                            batch_re[k][lane] = sl * w;
                                            batch_im[k][lane] = sr_s * w;
                                            pk = pk.max(sl.abs()).max(sr_s.abs());
                                            sum_sq_l += sl * sl;
                                            sum_sq_r += sr_s * sr_s;
                                        }
                                        if pk >= 0.995_f32 {
                                            frames_clipped += 1;
                                        } else {
                                            let rms_u = 0.5_f32
                                                * ((sum_sq_l * inv_nperseg) + (sum_sq_r * inv_nperseg));
                                            if rms_u > 1e-4_f32 {
                                                unclip_mask |= 1u8 << lane;
                                            }
                                        }
                                    }
                                } else {
                                    for lane in 0..8usize {
                                        let base = (f_idx + lane) * hop;
                                        let frame_slice = &blk.audio[base * 2..(base + nperseg) * 2];
                                        for (k, pair) in frame_slice.as_chunks::<2>().0.iter().enumerate() {
                                            let w = scaled_window[k];
                                            batch_re[k][lane] = pair[0] * w;
                                            batch_im[k][lane] = pair[1] * w;
                                        }
                                    }
                                }
                            } else {
                                for lane in 0..8usize {
                                    let base = (f_idx + lane) * hop;
                                    let mut pk = 0.0_f32;
                                    let mut sum_sq_l = 0.0_f32;
                                    let mut sum_sq_r = 0.0_f32;
                                    for k in 0..nperseg {
                                        let sl = blk.audio[(base + k) * n_ch];
                                        let sr_s = blk.audio[(base + k) * n_ch + 1];
                                        let w = scaled_window[k];
                                        batch_re[k][lane] = sl * w;
                                        batch_im[k][lane] = sr_s * w;
                                        if track_hires_unclip {
                                            pk = pk.max(sl.abs()).max(sr_s.abs());
                                            sum_sq_l += sl * sl;
                                            sum_sq_r += sr_s * sr_s;
                                        }
                                    }
                                    if track_hires_unclip {
                                        if pk >= 0.995_f32 {
                                            frames_clipped += 1;
                                        } else {
                                            let rms_u = 0.5_f32
                                                * ((sum_sq_l * inv_nperseg) + (sum_sq_r * inv_nperseg));
                                            if rms_u > 1e-4_f32 {
                                                unclip_mask |= 1u8 << lane;
                                            }
                                        }
                                    }
                                }
                            }

                            c2c.process_batch8_fwd(&mut batch_re, &mut batch_im);
                            stereo_batch8_unpack_and_accum(
                                &batch_re,
                                &batch_im,
                                &mut batch_pt,
                                &mut batch_ps,
                                &mut sum_l,
                                &mut sum_r,
                                &mut sum_total,
                                &mut sum_mid,
                                &mut sum_side,
                                &mut sum_l64,
                                &mut sum_r64,
                                &mut sum_cross_re,
                                &mut sum_cross_im,
                            );
                            if unclip_mask != 0 {
                                for lane in 0..8usize {
                                    if (unclip_mask & (1u8 << lane)) != 0 {
                                        let pt_s = &batch_pt[lane * n_bins..(lane + 1) * n_bins];
                                        let ps_s = &batch_ps[lane * n_bins..(lane + 1) * n_bins];
                                        for b in 0..n_bins {
                                            let rm = (pt_s[b] - ps_s[b]).max(FLOOR_F32);
                                            sum_mid_unclip[b] += rm as f64;
                                        }
                                        frames_unclip += 1;
                                    }
                                }
                            }
                            for lane in 0..8usize {
                                let pt_s = &batch_pt[lane * n_bins..(lane + 1) * n_bins];
                                let ps_s = &batch_ps[lane * n_bins..(lane + 1) * n_bins];
                                psycho.add_frame(pt_s, &freqs, &window, Some(ps_s));
                            }
                            f_idx += 8;
                        }
                    }

                    if f_idx < n_frames_blk {
                        stereo_buf.resize(nperseg, Complex32::new(0.0, 0.0));
                        while f_idx < n_frames_blk {
                            let base = f_idx * hop;
                            let mut pk = 0.0_f32;
                            let mut sum_sq_l = 0.0_f32;
                            let mut sum_sq_r = 0.0_f32;
                            if n_ch == 2 {
                                let frame_slice = &blk.audio[base * 2..(base + nperseg) * 2];
                                if track_hires_unclip {
                                    for (k, pair) in frame_slice.as_chunks::<2>().0.iter().enumerate() {
                                        let sl = pair[0];
                                        let sr_s = pair[1];
                                        let w = scaled_window[k];
                                        stereo_buf[k] = Complex32::new(sl * w, sr_s * w);
                                        pk = pk.max(sl.abs()).max(sr_s.abs());
                                        sum_sq_l += sl * sl;
                                        sum_sq_r += sr_s * sr_s;
                                    }
                                } else {
                                    for (k, pair) in frame_slice.as_chunks::<2>().0.iter().enumerate() {
                                        let w = scaled_window[k];
                                        stereo_buf[k] = Complex32::new(pair[0] * w, pair[1] * w);
                                    }
                                }
                            } else {
                                for k in 0..nperseg {
                                    let sl = blk.audio[(base + k) * n_ch];
                                    let sr_s = blk.audio[(base + k) * n_ch + 1];
                                    let w = scaled_window[k];
                                    stereo_buf[k] = Complex32::new(sl * w, sr_s * w);
                                    if track_hires_unclip {
                                        pk = pk.max(sl.abs()).max(sr_s.abs());
                                        sum_sq_l += sl * sl;
                                        sum_sq_r += sr_s * sr_s;
                                    }
                                }
                            }

                            c2c.process_in_place(&mut stereo_buf, false);
                            unpack_stereo_complex_to_lr(&stereo_buf, &mut zl, &mut zr);
                            accumulate_stereo_power_cross(
                                &zl,
                                &zr,
                                &mut sum_l,
                                &mut sum_r,
                                &mut sum_total,
                                &mut sum_mid,
                                &mut sum_side,
                                &mut sum_l64,
                                &mut sum_r64,
                                &mut sum_cross_re,
                                &mut sum_cross_im,
                                &mut p_total_buf,
                                &mut p_side_buf,
                            );
                            if track_hires_unclip {
                                if pk >= 0.995_f32 {
                                    frames_clipped += 1;
                                } else {
                                    let rms_u = 0.5_f32
                                        * ((sum_sq_l * inv_nperseg) + (sum_sq_r * inv_nperseg));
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
                            f_idx += 1;
                        }
                    }
                } else {
                    fft_in_r.resize(nperseg, 0.0_f32);
                    while f_idx < n_frames_blk {
                        let base = f_idx * hop;
                        let mut pk = 0.0_f32;
                        let mut sum_sq_l = 0.0_f32;
                        let mut sum_sq_r = 0.0_f32;
                        if n_ch == 2 {
                            let frame_slice = &blk.audio[base * 2..(base + nperseg) * 2];
                            if track_hires_unclip {
                                for (k, pair) in frame_slice.as_chunks::<2>().0.iter().enumerate() {
                                    let sl = pair[0];
                                    let sr_s = pair[1];
                                    let w = scaled_window[k];
                                    fft_in[k] = sl * w;
                                    fft_in_r[k] = sr_s * w;
                                    pk = pk.max(sl.abs()).max(sr_s.abs());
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
                                    pk = pk.max(sl.abs()).max(sr_s.abs());
                                    sum_sq_l += sl * sl;
                                    sum_sq_r += sr_s * sr_s;
                                }
                            }
                        }

                        r2c.process(&fft_in, &mut zl, &mut fft_scratch);
                        r2c.process(&fft_in_r, &mut zr, &mut fft_scratch);
                        accumulate_stereo_power_cross(
                            &zl,
                            &zr,
                            &mut sum_l,
                            &mut sum_r,
                            &mut sum_total,
                            &mut sum_mid,
                            &mut sum_side,
                            &mut sum_l64,
                            &mut sum_r64,
                            &mut sum_cross_re,
                            &mut sum_cross_im,
                            &mut p_total_buf,
                            &mut p_side_buf,
                        );
                        if track_hires_unclip {
                            if pk >= 0.995_f32 {
                                frames_clipped += 1;
                            } else {
                                let rms_u = 0.5_f32
                                    * ((sum_sq_l * inv_nperseg) + (sum_sq_r * inv_nperseg));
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
                        f_idx += 1;
                    }
                }
            } else {
                for f_idx in 0..n_frames_blk {
                    let base = f_idx * hop;
                    for k in 0..nperseg {
                        fft_in[k] = blk.audio[(base + k) * n_ch] * scaled_window[k];
                    }
                    r2c.process(&fft_in, &mut zl, &mut fft_scratch);
                    accumulate_mono_power(&zl, &mut sum_l, &mut p_total_buf);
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
                            add_f32_to_f64_slice(&mut sum_mid_unclip, &p_total_buf);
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
        let mean_r_opt: Option<Vec<f64>> = if effective_stereo {
            Some(sum_r.iter().map(|&s| s * inv_frames).collect())
        } else {
            None
        };
        let mean_total_opt: Option<Vec<f64>> = if effective_stereo {
            Some(sum_total.iter().map(|&s| s * inv_frames).collect())
        } else {
            None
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
            mean_r_opt.as_deref().unwrap_or(&mean_l),
            self.sr,
            effective_stereo,
            mean_total_opt.as_deref().unwrap_or(&mean_l),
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

    #[test]
    fn mean_db_prod8_and_add_slice_boundary_lengths_and_unaligned() {
        let base_pow: Vec<f32> = (0..96)
            .map(|i| 10.0_f32.powf(-12.0 + (i as f32) * 0.09))
            .collect();
        for &len in &[0usize, 1, 3, 7, 8, 15, 17, 64, 65] {
            for &off in &[0usize, 1, 3] {
                let s = &base_pow[off..off + len];
                let got = mean_db_prod8(s);
                let exp = mean_db_prod8_scalar(s);
                assert!(
                    (got - exp).abs() < 1e-11,
                    "mean_db_prod8 len={len} off={off}: got={got}, exp={exp}"
                );

                let mut acc_simd = vec![1.25_f64; len + off];
                let mut acc_ref = acc_simd.clone();
                add_f32_to_f64_slice(&mut acc_simd[off..off + len], s);
                for i in 0..len {
                    acc_ref[off + i] += s[i] as f64;
                }
                assert_eq!(acc_simd, acc_ref, "add_f32_to_f64_slice len={len} off={off}");
            }
        }
    }

    #[test]
    fn percentile_in_place_matches_sort_on_boundary_lengths() {
        let src = [42.0_f64, -3.5, 19.25, 0.0, 100.0, 7.5, -18.0, 3.25, 11.0, 9.5, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0];
        for &len in &[0usize, 1, 3, 7, 8, 15, 17] {
            for &p in &[0.0_f64, 10.0, 25.0, 50.0, 75.0, 95.0, 100.0] {
                let mut work = src[..len].to_vec();
                let got = percentile_in_place(&mut work, p);
                let mut sorted = src[..len].to_vec();
                sorted.sort_by(f64::total_cmp);
                let exp = if len == 0 {
                    0.0
                } else if len == 1 {
                    sorted[0]
                } else {
                    let pos = (p / 100.0).clamp(0.0, 1.0) * ((len - 1) as f64);
                    let lo = pos.floor() as usize;
                    let hi = pos.ceil() as usize;
                    sorted[lo] + (sorted[hi] - sorted[lo]) * (pos - (lo as f64))
                };
                assert!((got - exp).abs() < 1e-12, "len={len} p={p}: got={got}, exp={exp}");
            }
        }
    }

    #[test]
    fn stereo_packed_stft_and_batch8_match_separate_rfft_within_1e6() {
        for &nperseg in &[256usize, 512, 1024, 4096] {
            let n_bins = nperseg / 2 + 1;
            let r2c = cached_rfft_plan(nperseg);
            let c2c = cached_radix2_plan(nperseg);
            let mut r2c_sc = r2c.make_scratch();

            let mut l_frames = vec![vec![0.0_f32; nperseg]; 8];
            let mut r_frames = vec![vec![0.0_f32; nperseg]; 8];
            for lane in 0..8 {
                let win = periodic_hann_f32(nperseg);
                let inv_sum = 2.0_f32 / (nperseg as f32);
                for k in 0..nperseg {
                    let t = (k as f32) * 0.031 + (lane as f32) * 0.17;
                    let w = win[k] * inv_sum;
                    l_frames[lane][k] = (t.sin() + 0.35 * (3.7 * t).cos()) * w;
                    r_frames[lane][k] = ((1.4 * t).cos() - 0.25 * (2.9 * t).sin()) * w;
                }
            }

            // Reference: separate RFFT + scalar power/cross accumulation
            let mut ref_l = vec![0.0_f64; n_bins];
            let mut ref_r = vec![0.0_f64; n_bins];
            let mut ref_tot = vec![0.0_f64; n_bins];
            let mut ref_mid = vec![0.0_f64; n_bins];
            let mut ref_side = vec![0.0_f64; n_bins];
            let mut ref_l64 = vec![0.0_f64; n_bins];
            let mut ref_r64 = vec![0.0_f64; n_bins];
            let mut ref_cre = vec![0.0_f64; n_bins];
            let mut ref_cim = vec![0.0_f64; n_bins];
            let mut ref_pt = vec![0.0_f32; n_bins];
            let mut ref_ps = vec![0.0_f32; n_bins];
            let mut zl_ref = vec![Complex32::default(); n_bins];
            let mut zr_ref = vec![Complex32::default(); n_bins];

            for lane in 0..8 {
                r2c.process(&l_frames[lane], &mut zl_ref, &mut r2c_sc);
                r2c.process(&r_frames[lane], &mut zr_ref, &mut r2c_sc);
                accumulate_stereo_power_cross_scalar(
                    &zl_ref,
                    &zr_ref,
                    &mut ref_l,
                    &mut ref_r,
                    &mut ref_tot,
                    &mut ref_mid,
                    &mut ref_side,
                    &mut ref_l64,
                    &mut ref_r64,
                    &mut ref_cre,
                    &mut ref_cim,
                    &mut ref_pt,
                    &mut ref_ps,
                );
            }

            // Candidate 1: single-frame L+iR complex-packed STFT + SIMD power/cross
            let mut p1_l = vec![0.0_f64; n_bins];
            let mut p1_r = vec![0.0_f64; n_bins];
            let mut p1_tot = vec![0.0_f64; n_bins];
            let mut p1_mid = vec![0.0_f64; n_bins];
            let mut p1_side = vec![0.0_f64; n_bins];
            let mut p1_l64 = vec![0.0_f64; n_bins];
            let mut p1_r64 = vec![0.0_f64; n_bins];
            let mut p1_cre = vec![0.0_f64; n_bins];
            let mut p1_cim = vec![0.0_f64; n_bins];
            let mut p1_pt = vec![0.0_f32; n_bins];
            let mut p1_ps = vec![0.0_f32; n_bins];
            let mut packed = vec![Complex32::default(); nperseg];
            let mut zl_1 = vec![Complex32::default(); n_bins];
            let mut zr_1 = vec![Complex32::default(); n_bins];

            for lane in 0..8 {
                for k in 0..nperseg {
                    packed[k] = Complex32::new(l_frames[lane][k], r_frames[lane][k]);
                }
                c2c.process_in_place(&mut packed, false);
                unpack_stereo_complex_to_lr(&packed, &mut zl_1, &mut zr_1);
                accumulate_stereo_power_cross(
                    &zl_1,
                    &zr_1,
                    &mut p1_l,
                    &mut p1_r,
                    &mut p1_tot,
                    &mut p1_mid,
                    &mut p1_side,
                    &mut p1_l64,
                    &mut p1_r64,
                    &mut p1_cre,
                    &mut p1_cim,
                    &mut p1_pt,
                    &mut p1_ps,
                );
            }

            // Candidate 2: 8-frame batched L+iR complex-packed STFT
            let mut b_re = vec![[0.0_f32; 8]; nperseg];
            let mut b_im = vec![[0.0_f32; 8]; nperseg];
            for k in 0..nperseg {
                for lane in 0..8 {
                    b_re[k][lane] = l_frames[lane][k];
                    b_im[k][lane] = r_frames[lane][k];
                }
            }
            c2c.process_batch8_fwd(&mut b_re, &mut b_im);
            let mut b_pt = vec![0.0_f32; 8 * n_bins];
            let mut b_ps = vec![0.0_f32; 8 * n_bins];
            let mut p8_l = vec![0.0_f64; n_bins];
            let mut p8_r = vec![0.0_f64; n_bins];
            let mut p8_tot = vec![0.0_f64; n_bins];
            let mut p8_mid = vec![0.0_f64; n_bins];
            let mut p8_side = vec![0.0_f64; n_bins];
            let mut p8_l64 = vec![0.0_f64; n_bins];
            let mut p8_r64 = vec![0.0_f64; n_bins];
            let mut p8_cre = vec![0.0_f64; n_bins];
            let mut p8_cim = vec![0.0_f64; n_bins];
            stereo_batch8_unpack_and_accum(
                &b_re,
                &b_im,
                &mut b_pt,
                &mut b_ps,
                &mut p8_l,
                &mut p8_r,
                &mut p8_tot,
                &mut p8_mid,
                &mut p8_side,
                &mut p8_l64,
                &mut p8_r64,
                &mut p8_cre,
                &mut p8_cim,
            );

            for b in 0..n_bins {
                for (name, a, c) in [
                    ("l_1", p1_l[b], ref_l[b]),
                    ("r_1", p1_r[b], ref_r[b]),
                    ("tot_1", p1_tot[b], ref_tot[b]),
                    ("mid_1", p1_mid[b], ref_mid[b]),
                    ("side_1", p1_side[b], ref_side[b]),
                    ("cre_1", p1_cre[b], ref_cre[b]),
                    ("cim_1", p1_cim[b], ref_cim[b]),
                    ("l_8", p8_l[b], ref_l[b]),
                    ("r_8", p8_r[b], ref_r[b]),
                    ("tot_8", p8_tot[b], ref_tot[b]),
                    ("mid_8", p8_mid[b], ref_mid[b]),
                    ("side_8", p8_side[b], ref_side[b]),
                    ("cre_8", p8_cre[b], ref_cre[b]),
                    ("cim_8", p8_cim[b], ref_cim[b]),
                ] {
                    assert!(
                        (a - c).abs() < 1e-6,
                        "nperseg={nperseg} bin={b} {name}: got={a}, ref={c}"
                    );
                }
            }
        }
    }

    #[test]
    fn accumulate_power_helpers_handle_boundary_and_unaligned_lengths() {
        for &len in &[0usize, 1, 3, 7, 8, 15, 17] {
            for &off in &[0usize, 1] {
                let zl_full: Vec<Complex32> = (0..len + off)
                    .map(|i| Complex32::new((i as f32) * 0.1 - 0.5, (i as f32) * 0.07))
                    .collect();
                let zr_full: Vec<Complex32> = (0..len + off)
                    .map(|i| Complex32::new((i as f32) * 0.05, -(i as f32) * 0.11 + 0.3))
                    .collect();
                let zl = &zl_full[off..off + len];
                let zr = &zr_full[off..off + len];

                let mut s_l = vec![0.0_f64; len];
                let mut s_r = vec![0.0_f64; len];
                let mut s_tot = vec![0.0_f64; len];
                let mut s_mid = vec![0.0_f64; len];
                let mut s_side = vec![0.0_f64; len];
                let mut s_l64 = vec![0.0_f64; len];
                let mut s_r64 = vec![0.0_f64; len];
                let mut s_cre = vec![0.0_f64; len];
                let mut s_cim = vec![0.0_f64; len];
                let mut pt = vec![0.0_f32; len];
                let mut ps = vec![0.0_f32; len];
                accumulate_stereo_power_cross(
                    zl, zr, &mut s_l, &mut s_r, &mut s_tot, &mut s_mid, &mut s_side,
                    &mut s_l64, &mut s_r64, &mut s_cre, &mut s_cim, &mut pt, &mut ps,
                );

                let mut r_l = vec![0.0_f64; len];
                let mut r_r = vec![0.0_f64; len];
                let mut r_tot = vec![0.0_f64; len];
                let mut r_mid = vec![0.0_f64; len];
                let mut r_side = vec![0.0_f64; len];
                let mut r_l64 = vec![0.0_f64; len];
                let mut r_r64 = vec![0.0_f64; len];
                let mut r_cre = vec![0.0_f64; len];
                let mut r_cim = vec![0.0_f64; len];
                let mut r_pt = vec![0.0_f32; len];
                let mut r_ps = vec![0.0_f32; len];
                accumulate_stereo_power_cross_scalar(
                    zl, zr, &mut r_l, &mut r_r, &mut r_tot, &mut r_mid, &mut r_side,
                    &mut r_l64, &mut r_r64, &mut r_cre, &mut r_cim, &mut r_pt, &mut r_ps,
                );

                for b in 0..len {
                    assert!((s_l[b] - r_l[b]).abs() < 1e-6);
                    assert!((s_r[b] - r_r[b]).abs() < 1e-6);
                    assert!((s_tot[b] - r_tot[b]).abs() < 1e-6);
                    assert!((s_cre[b] - r_cre[b]).abs() < 1e-6);
                    assert!((s_cim[b] - r_cim[b]).abs() < 1e-6);
                }

                let mut m_sum = vec![0.0_f64; len];
                let mut m_pt = vec![0.0_f32; len];
                accumulate_mono_power(zl, &mut m_sum, &mut m_pt);
                for b in 0..len {
                    let c = zl[b];
                    let exp = (c.re * c.re + c.im * c.im).max(FLOOR_F32);
                    assert!((m_pt[b] - exp).abs() < 1e-6);
                    assert!((m_sum[b] - exp as f64).abs() < 1e-6);
                }
            }
        }
    }

    #[test]
    fn planar_vs_interleaved_spectral_accumulator_is_bit_exact() {
        let sr = 44100u32;
        for &(channels, bits) in &[(1usize, 16u32), (2, 16), (2, 24), (6, 24), (8, 16)] {
            let scale = ((1u64 << (bits - 1)) as f64) * 0.45;
            let mut acc_inter =
                SpectralAccumulator::new(sr, channels, bits, SpectralMode::Full, None);
            let mut acc_planar =
                SpectralAccumulator::new(sr, channels, bits, SpectralMode::Full, None);

            // Include boundary/truncated block sizes + full active blocks.
            let block_sizes = [0usize, 1, 3, 7, 8, 15, 17, 16384, 32768];
            let mut offset = 0u64;
            for &nf in &block_sizes {
                let mut planar: Vec<Vec<i32>> = vec![vec![0; nf]; channels];
                let mut inter = vec![0i32; nf * channels];
                for i in 0..nf {
                    let t = ((offset as usize + i) as f64) / (sr as f64);
                    for ch in 0..channels {
                        let freq = 440.0 + (ch as f64) * 211.0;
                        let val = (scale
                            * (0.6 * (2.0 * PI * freq * t).sin()
                                + 0.3 * (2.0 * PI * (freq * 3.1) * t).cos()))
                            .round() as i32;
                        planar[ch][i] = val;
                        inter[i * channels + ch] = val;
                    }
                }
                let refs: Vec<&[i32]> = planar.iter().map(|v| v.as_slice()).collect();
                acc_inter.add_interleaved_i32(&inter, nf, offset);
                acc_planar.add_planar_i32(&refs, nf, offset);
                offset += nf as u64;
            }

            assert_eq!(acc_inter.finalize_3a(), acc_planar.finalize_3a());
        }
    }
}
