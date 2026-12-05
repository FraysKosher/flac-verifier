// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 FLAC VERIFIER Contributors
//! Phase 3C-1 forensic pillars:
//! - Pillar 2: Seamless HE-AAC SBR QMF subband replication (`detect_sbr_qmf_replication`)
//! - Pillar 3: Neural vocoder comb & 2nd-order phase-acceleration coherence +
//!   EnCodec 48 kHz 1,200 Hz harmonic comb (`detect_neural_vocoder_artifacts`)
//! - Pillar 4: 2D Gram-matrix spectral folding / AI BWE (`detect_spectral_folding_2d`)
//! - Diagnostic P1-2 metrics: pre-echo ratio & HF Modified Group Delay dispersion
//!   (`compute_preecho_and_mgd`)
//! - Shared helpers: `robust_z_peak`, Kaiser window (`bessel_i0`), and integer
//!   Hi-Res FIR decimator (`decimate_int_f32`).

#![allow(clippy::needless_range_loop)]

use std::f64::consts::PI;
use std::sync::OnceLock;

use serde_json::{json, Map, Value};

use crate::bits::{round_half_even, FRAMES_BY_BLOCK};
use crate::fft::{Complex32, RealFftPlan};
use crate::spectral::{
    freq_slice, median_f64, percentile_linear, periodic_hann_f32, SelectedBlock,
};

/// Symmetric Hann window matching `np.hanning(n).astype(np.float32)`.
fn symmetric_hann_f32(n: usize) -> Vec<f32> {
    if n <= 1 {
        return vec![1.0_f32; n];
    }
    let denom = (n - 1) as f64;
    (0..n)
        .map(|i| (0.5 - 0.5 * (2.0 * PI * (i as f64) / denom).cos()) as f32)
        .collect()
}

/// Zeroth-order modified Bessel function of the first kind I_0(x).
pub fn bessel_i0(x: f64) -> f64 {
    let half_x = 0.5 * x;
    let t = half_x * half_x;
    let mut sum = 1.0_f64;
    let mut term = 1.0_f64;
    for k in 1..=40 {
        let kf = k as f64;
        term *= t / (kf * kf);
        sum += term;
        if term <= sum * 1e-16 {
            break;
        }
    }
    sum
}

/// Kaiser window matching `np.kaiser(n_taps, beta)`.
pub fn kaiser_window_f64(n_taps: usize, beta: f64) -> Vec<f64> {
    if n_taps <= 1 {
        return vec![1.0; n_taps];
    }
    let inv_i0 = 1.0 / bessel_i0(beta);
    let alpha = ((n_taps - 1) as f64) * 0.5;
    (0..n_taps)
        .map(|n| {
            let r = ((n as f64) - alpha) / alpha;
            let arg = (1.0 - r * r).max(0.0).sqrt();
            bessel_i0(beta * arg) * inv_i0
        })
        .collect()
}

#[inline]
pub fn sinc_norm(x: f64) -> f64 {
    if x == 0.0 {
        1.0
    } else {
        let px = PI * x;
        px.sin() / px
    }
}

/// Peak Z-score against a scale floor combining MAD, IQR/1.349 and `min_scale`.
pub fn robust_z_peak(values: &[f64], min_scale: f64) -> (f64, f64, f64) {
    if values.is_empty() {
        return (0.0, 0.0, 0.0);
    }
    let med = median_f64(values);
    let mx = values.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    if mx <= med {
        return (0.0, med, mx);
    }
    let abs_dev: Vec<f64> = values.iter().map(|&v| (v - med).abs()).collect();
    let mad = median_f64(&abs_dev);
    let iqr_scale = (percentile_linear(values, 75.0) - percentile_linear(values, 25.0)) / 1.349;
    let scale = (1.4826 * mad).max(0.5 * iqr_scale).max(min_scale);
    ((mx - med) / scale, med, mx)
}

fn std_ddof0_f32(values: &[f32]) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    let nf = values.len() as f64;
    let mean = values.iter().map(|&v| v as f64).sum::<f64>() / nf;
    let ss: f64 = values
        .iter()
        .map(|&v| {
            let d = (v as f64) - mean;
            d * d
        })
        .sum();
    (ss / nf).sqrt()
}

/// Sliding median with `mode="edge"` padding for odd `k_med`.
fn sliding_median_edge(data: &[f64], k_med: usize) -> Vec<f64> {
    let n = data.len();
    if n == 0 {
        return Vec::new();
    }
    let half = k_med / 2;
    let mut win = vec![0.0_f64; k_med];
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        for j in 0..k_med {
            let src = (i as isize) + (j as isize) - (half as isize);
            let clamped = src.clamp(0, (n - 1) as isize) as usize;
            win[j] = data[clamped];
        }
        win.select_nth_unstable_by(half, f64::total_cmp);
        out.push(win[half]);
    }
    out
}

/// Kaiser (beta=9.0) low-pass FIR for integer Hi-Res decimation (`_get_decim_fir_f32`).
pub fn decim_fir_f32(factor: usize) -> Vec<f32> {
    let half = 16 * factor;
    let n_taps = 2 * half + 1;
    let fc = 0.96 / (factor as f64);
    let kaiser = kaiser_window_f64(n_taps, 9.0);
    let mut h: Vec<f64> = (0..n_taps)
        .map(|i| {
            let idx = (i as f64) - (half as f64);
            fc * sinc_norm(fc * idx) * kaiser[i]
        })
        .collect();
    let sum: f64 = h.iter().sum();
    for v in &mut h {
        *v /= sum;
    }
    h.into_iter().map(|v| v as f32).collect()
}

struct PolyphaseDecimBank {
    half: usize,
    /// `phases[p]` contains `h_rev[q * factor + p]` for `q = 0..`.
    phases: Vec<Vec<f32>>,
}

impl PolyphaseDecimBank {
    fn new(factor: usize) -> Self {
        let h = decim_fir_f32(factor);
        let n_taps = h.len();
        let half = n_taps / 2;
        let mut phases = vec![Vec::new(); factor];
        // `h` is symmetric (`h[t] == h[n_taps - 1 - t]`), so indexing `h[n_taps - 1 - u]`
        // matches exact linear convolution `y[half + m*factor] = sum_u h_rev[u] * x_pad[m*factor + u]`.
        for u in 0..n_taps {
            phases[u % factor].push(h[n_taps - 1 - u]);
        }
        Self { half, phases }
    }
}

fn cached_decim_bank(factor: usize) -> Option<&'static PolyphaseDecimBank> {
    static BANK_2: OnceLock<PolyphaseDecimBank> = OnceLock::new();
    static BANK_4: OnceLock<PolyphaseDecimBank> = OnceLock::new();
    match factor {
        2 => Some(BANK_2.get_or_init(|| PolyphaseDecimBank::new(2))),
        4 => Some(BANK_4.get_or_init(|| PolyphaseDecimBank::new(4))),
        _ => None,
    }
}

/// Accumulates `y[m] += sum_q taps[q] * lane[m + q]` using runtime AVX2+FMA (32 outputs per inner block).
#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
#[target_feature(enable = "avx2", enable = "fma")]
unsafe fn fir_phase_accum_avx2(lane: &[f32], taps: &[f32], y: &mut [f32]) {
    #[cfg(target_arch = "x86")]
    use std::arch::x86::*;
    #[cfg(target_arch = "x86_64")]
    use std::arch::x86_64::*;

    let n_out = y.len();
    if n_out == 0 || taps.is_empty() {
        return;
    }
    assert!(
        lane.len() >= n_out + taps.len() - 1,
        "fir_phase_accum_avx2 lane buffer too small"
    );
    let l_ptr = lane.as_ptr();
    let y_ptr = y.as_mut_ptr();

    let mut m = 0usize;
    while m + 32 <= n_out {
        let mut a0 = _mm256_loadu_ps(y_ptr.add(m));
        let mut a1 = _mm256_loadu_ps(y_ptr.add(m + 8));
        let mut a2 = _mm256_loadu_ps(y_ptr.add(m + 16));
        let mut a3 = _mm256_loadu_ps(y_ptr.add(m + 24));
        for (q, &tap) in taps.iter().enumerate() {
            let tv = _mm256_set1_ps(tap);
            let base = m + q;
            a0 = _mm256_fmadd_ps(_mm256_loadu_ps(l_ptr.add(base)), tv, a0);
            a1 = _mm256_fmadd_ps(_mm256_loadu_ps(l_ptr.add(base + 8)), tv, a1);
            a2 = _mm256_fmadd_ps(_mm256_loadu_ps(l_ptr.add(base + 16)), tv, a2);
            a3 = _mm256_fmadd_ps(_mm256_loadu_ps(l_ptr.add(base + 24)), tv, a3);
        }
        _mm256_storeu_ps(y_ptr.add(m), a0);
        _mm256_storeu_ps(y_ptr.add(m + 8), a1);
        _mm256_storeu_ps(y_ptr.add(m + 16), a2);
        _mm256_storeu_ps(y_ptr.add(m + 24), a3);
        m += 32;
    }
    while m + 8 <= n_out {
        let mut a0 = _mm256_loadu_ps(y_ptr.add(m));
        for (q, &tap) in taps.iter().enumerate() {
            let tv = _mm256_set1_ps(tap);
            a0 = _mm256_fmadd_ps(_mm256_loadu_ps(l_ptr.add(m + q)), tv, a0);
        }
        _mm256_storeu_ps(y_ptr.add(m), a0);
        m += 8;
    }
    for i in m..n_out {
        let mut acc = y[i];
        for (q, &tap) in taps.iter().enumerate() {
            acc += lane[i + q] * tap;
        }
        y[i] = acc;
    }
}

/// Portable 8-wide tiled phase accumulator (auto-vectorizes cleanly on NEON and WASM SIMD128).
fn fir_phase_accum_scalar(lane: &[f32], taps: &[f32], y: &mut [f32]) {
    let n_out = y.len();
    let chunks8 = n_out / 8;
    for c in 0..chunks8 {
        let m = c * 8;
        let mut acc = [
            y[m], y[m + 1], y[m + 2], y[m + 3],
            y[m + 4], y[m + 5], y[m + 6], y[m + 7],
        ];
        for (q, &tap) in taps.iter().enumerate() {
            let src = &lane[m + q..m + q + 8];
            acc[0] += src[0] * tap;
            acc[1] += src[1] * tap;
            acc[2] += src[2] * tap;
            acc[3] += src[3] * tap;
            acc[4] += src[4] * tap;
            acc[5] += src[5] * tap;
            acc[6] += src[6] * tap;
            acc[7] += src[7] * tap;
        }
        y[m..m + 8].copy_from_slice(&acc);
    }
    for i in (chunks8 * 8)..n_out {
        let mut acc = y[i];
        for (q, &tap) in taps.iter().enumerate() {
            acc += lane[i + q] * tap;
        }
        y[i] = acc;
    }
}

/// Pure-Rust polyphase FIR integer-factor decimation (`_decimate_int_f32`).
///
/// Computes the exact decimated Kaiser (`beta = 9.0`) low-pass FIR convolution
/// directly on deinterleaved phase lanes, eliminating the multi-megabyte
/// 524,288-point FFT allocations and 3x FFT/IRFFT passes while matching
/// FFT-convolved output to floating-point precision (~1e-6 max diff).
pub fn decimate_int_f32(x: &[f32], factor: usize, trim_edges: bool) -> Vec<f32> {
    if factor <= 1 || x.is_empty() {
        return x.to_vec();
    }
    let owned_bank;
    let bank: &PolyphaseDecimBank = match cached_decim_bank(factor) {
        Some(b) => b,
        None => {
            owned_bank = PolyphaseDecimBank::new(factor);
            &owned_bank
        }
    };

    let n = x.len();
    let half = bank.half;
    let n_out = n.div_ceil(factor);
    let max_taps_per_phase = bank.phases.iter().map(Vec::len).max().unwrap_or(0);
    let lane_len = n_out + max_taps_per_phase + 8;

    let mut y_dec = vec![0.0_f32; n_out];
    let mut lane = vec![0.0_f32; lane_len];

    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    let use_avx2 = crate::fft::cpu_has_avx2_fma();

    // `x_pad` has `half` leading zeros followed by `x[0..n]` followed by zeros.
    // Phase `p` reads `x_pad[j * factor + p]` for `j = 0..n_out + taps_p.len()`.
    // Since `half = 16 * factor`, `half` is always an exact multiple of `factor`,
    // so `j_offset = half / factor = 16` places `x[0..]` starting cleanly at `lane[j_offset]`.
    debug_assert_eq!(half % factor, 0);
    let j_offset = half / factor;

    for (p, taps) in bank.phases.iter().enumerate() {
        if taps.is_empty() {
            continue;
        }
        lane.fill(0.0_f32);
        let max_src_j = if p < n { (n - 1 - p) / factor + 1 } else { 0 };
        let fill_count = max_src_j.min(lane_len.saturating_sub(j_offset));
        for j in 0..fill_count {
            lane[j_offset + j] = x[j * factor + p];
        }
        #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
        if use_avx2 {
            // SAFETY: guarded by runtime CPU feature detection (`avx2` + `fma`).
            unsafe {
                fir_phase_accum_avx2(&lane, taps, &mut y_dec);
            }
            continue;
        }
        fir_phase_accum_scalar(&lane, taps, &mut y_dec);
    }

    if trim_edges {
        let trim = 16usize.min(y_dec.len().saturating_sub(24576) / 2);
        if trim > 0 && 2 * trim < y_dec.len() {
            y_dec = y_dec[trim..y_dec.len() - trim].to_vec();
        }
    }
    y_dec
}

/// Extracts Mid mono (with anti-phase L-R fallback) from one interleaved `SelectedBlock`.
fn extract_mid_f32(blk: &SelectedBlock, mc_pair: &[usize]) -> Vec<f32> {
    let nf = blk.n_frames();
    let n_ch = blk.channels;
    if nf == 0 {
        return Vec::new();
    }
    if n_ch > 1 && mc_pair.len() >= 2 {
        let c0 = mc_pair[0];
        let c1 = mc_pair[1];
        let mut mid = Vec::with_capacity(nf);
        let mut dot_mid = 0.0_f64;
        let mut dot_0 = 0.0_f64;
        let mut dot_1 = 0.0_f64;
        for f in blk.audio.chunks_exact(n_ch) {
            let a = f[c0];
            let b = f[c1];
            let m = 0.5_f32 * (a + b);
            mid.push(m);
            dot_mid += (m as f64) * (m as f64);
            dot_0 += (a as f64) * (a as f64);
            dot_1 += (b as f64) * (b as f64);
        }
        if dot_mid <= 1e-6 * dot_0.max(dot_1).max(0.0) {
            for (i, f) in blk.audio.chunks_exact(n_ch).enumerate() {
                mid[i] = 0.5_f32 * (f[c0] - f[c1]);
            }
        }
        mid
    } else {
        let ch0 = if n_ch > 1 && !mc_pair.is_empty() {
            mc_pair[0]
        } else {
            0
        };
        blk.audio
            .chunks_exact(n_ch)
            .map(|f| f[ch0])
            .collect()
    }
}

fn extract_mid_and_decimate_for_probe(
    blk: &SelectedBlock,
    mc_pair: &[usize],
    sr: u32,
) -> Option<(Vec<f32>, u32)> {
    let sig = extract_mid_f32(blk, mc_pair);
    if sr >= 88200 {
        if sr.is_multiple_of(48000) {
            let factor = (sr / 48000) as usize;
            if factor == 2 || factor == 4 {
                return Some((decimate_int_f32(&sig, factor, true), 48000));
            }
        }
        if sr.is_multiple_of(44100) {
            let factor = (sr / 44100) as usize;
            if factor == 2 || factor == 4 {
                return Some((decimate_int_f32(&sig, factor, true), 44100));
            }
        }
        return None;
    }
    Some((sig, sr))
}

/// Asymmetric edge-padded moving average (`pad=(w/2, w/2+1)`, `cs[w:] - cs[:-w]`)
/// matching Python's SBR-QMF and 2D Spectral Folding residual computation verbatim.
fn subtract_asym_moving_avg_and_normalize(p_db_rows: &[Vec<f32>], w_bins: usize) -> Vec<Vec<f32>> {
    let n_frames = p_db_rows.len();
    let k_max = p_db_rows[0].len();
    let pad_lo = w_bins / 2;
    let inv_w = 1.0_f32 / (w_bins as f32);

    let mut resid = vec![vec![0.0_f32; k_max]; n_frames];
    let mut padded = vec![0.0_f32; k_max + w_bins];
    let mut cs = vec![0.0_f32; k_max + w_bins];

    for f in 0..n_frames {
        let row = &p_db_rows[f];
        for i in 0..pad_lo {
            padded[i] = row[0];
        }
        padded[pad_lo..pad_lo + k_max].copy_from_slice(row);
        for i in pad_lo + k_max..k_max + w_bins {
            padded[i] = row[k_max - 1];
        }
        let mut run = 0.0_f32;
        for i in 0..k_max + w_bins {
            run += padded[i];
            cs[i] = run;
        }
        // Note: Python computes `cs = cumsum(padded)` of length `k_max + w_bins`,
        // then `smooth = (cs[w_bins:] - cs[:-w_bins]) / w_bins` of length `k_max`.
        let mut row_mean = 0.0_f32;
        for k in 0..k_max {
            let smooth = (cs[k + w_bins] - cs[k]) * inv_w;
            let r = row[k] - smooth;
            resid[f][k] = r;
            row_mean += r;
        }
        row_mean /= k_max as f32;
        for k in 0..k_max {
            resid[f][k] -= row_mean;
        }
    }

    // Subtract per-bin mean across frames and divide by L2 norm + 1e-9; return column-major [bin][frame].
    let mut cols = vec![vec![0.0_f32; n_frames]; k_max];
    for k in 0..k_max {
        let mut col_mean = 0.0_f32;
        for f in 0..n_frames {
            col_mean += resid[f][k];
        }
        col_mean /= n_frames as f32;
        let mut norm_sq = 0.0_f32;
        for f in 0..n_frames {
            let v = resid[f][k] - col_mean;
            cols[k][f] = v;
            norm_sq += v * v;
        }
        let inv_norm = 1.0_f32 / (norm_sq.sqrt() + 1e-9_f32);
        for f in 0..n_frames {
            cols[k][f] *= inv_norm;
        }
    }
    cols
}

// ─── PILLAR 2: SEAMLESS HE-AAC SBR QMF REPLICATION ──────────────────────────

pub fn detect_sbr_qmf_replication(blocks: &[Vec<f32>], sr: u32) -> Map<String, Value> {
    let mut neutral = Map::new();
    neutral.insert("sbr_qmf_detectado".into(), json!(false));
    neutral.insert("sbr_qmf_correlacion".into(), json!(0.0));
    neutral.insert("sbr_qmf_z".into(), json!(0.0));

    if sr < 32000 {
        return neutral;
    }
    let total_samples: usize = blocks.iter().map(|b| b.len()).sum();
    if total_samples < (sr as usize) {
        return neutral;
    }

    let shift = ((sr as f64) / 46000.0).max(1.0).log2().round_ties_even() as u32;
    let n_fft = 2048usize << shift;
    let hop = n_fft / 2;
    let win = periodic_hann_f32(n_fft);
    let max_samples = (sr as usize) * 6;

    // Collect (block_idx, frame_start) descriptors without copying audio.
    let mut frame_refs: Vec<(usize, usize)> = Vec::new();
    let mut gathered_samples = 0usize;
    for (b_idx, blk) in blocks.iter().enumerate() {
        if blk.len() < n_fft || std_ddof0_f32(blk) < 1e-4 {
            continue;
        }
        let rem_samples = max_samples.saturating_sub(gathered_samples);
        if rem_samples < n_fft {
            break;
        }
        let take = blk.len().min(rem_samples);
        let s0 = (blk.len() - take) / 2;
        let n_frames_blk = (take - n_fft) / hop + 1;
        for f in 0..n_frames_blk {
            frame_refs.push((b_idx, s0 + f * hop));
        }
        gathered_samples += take;
        if gathered_samples >= max_samples {
            break;
        }
    }

    if frame_refs.len() < 24 {
        return neutral;
    }
    if frame_refs.len() > 160 {
        let stride = (frame_refs.len() / 160).max(1);
        frame_refs = frame_refs.into_iter().step_by(stride).take(160).collect();
    }

    let df = (sr as f64) / (n_fft as f64);
    let n_bins = n_fft / 2 + 1;
    let k_max = n_bins.min((20200.0 / df) as usize);

    let plan = RealFftPlan::new(n_fft);
    let mut fft_in = vec![0.0_f32; n_fft];
    let mut fft_out = vec![Complex32::default(); n_bins];
    let mut scratch = plan.make_scratch();

    let mut all_p_db: Vec<Vec<f32>> = Vec::with_capacity(frame_refs.len());
    let mut frame_e: Vec<f32> = Vec::with_capacity(frame_refs.len());
    let k_fe_lo = (1000.0 / df) as usize;
    let k_fe_hi = (9000.0 / df) as usize;

    for &(b_idx, start) in &frame_refs {
        let seg = &blocks[b_idx][start..start + n_fft];
        for k in 0..n_fft {
            fft_in[k] = seg[k] * win[k];
        }
        plan.process(&fft_in, &mut fft_out, &mut scratch);
        let mut row = Vec::with_capacity(k_max);
        for k in 0..k_max {
            let c = fft_out[k];
            let p = c.re * c.re + c.im * c.im + 1e-24_f32;
            row.push(10.0_f32 * p.log10());
        }
        let fe: f32 = row[k_fe_lo..k_fe_hi].iter().copied().sum::<f32>()
            / ((k_fe_hi - k_fe_lo).max(1) as f32);
        frame_e.push(fe);
        all_p_db.push(row);
    }

    let max_fe = frame_e.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    let active_rows: Vec<Vec<f32>> = all_p_db
        .into_iter()
        .zip(frame_e.iter())
        .filter(|(_, &fe)| fe > (max_fe - 35.0_f32))
        .map(|(row, _)| row)
        .collect();
    if active_rows.len() < 20 {
        return neutral;
    }

    let k_115 = (11500.0 / df) as usize;
    let k_185 = k_max.min((18500.0 / df) as usize);
    let k_40 = (4000.0 / df) as usize;
    let k_100 = (10000.0 / df) as usize;
    if k_185 <= k_115 + 32 {
        return neutral;
    }

    let mean_band = |k0: usize, k1: usize| -> f64 {
        let mut s = 0.0_f64;
        for row in &active_rows {
            for k in k0..k1 {
                s += row[k] as f64;
            }
        }
        s / ((active_rows.len() * (k1 - k0)) as f64)
    };
    if mean_band(k_115, k_185) < mean_band(k_40, k_100) - 45.0 {
        return neutral;
    }

    let w_bins = (((1100.0 / df).round_ties_even() as usize) | 1).max(9);
    let cols = subtract_asym_moving_avg_and_normalize(&active_rows, w_bins);

    let dk_min = (3500.0 / df) as usize;
    let dk_max = (k_115.saturating_sub(4)).min((9500.0 / df) as usize);
    if dk_max <= dk_min + 8 {
        return neutral;
    }
    let b_len = k_185 - k_115;
    let patch_bins = b_len.min(((2200.0 / df).round_ties_even() as usize).max(32));
    let inv_patch = 1.0_f32 / (patch_bins as f32);

    let n_shifts = dk_max - dk_min + 1;
    let mut shift_scores = Vec::with_capacity(n_shifts);
    let mut corr_buf = vec![0.0_f32; b_len];

    for dk in dk_min..=dk_max {
        for b in 0..b_len {
            let tc = &cols[k_115 + b];
            let sc = &cols[k_115 + b - dk];
            let mut dot = 0.0_f32;
            for f in 0..tc.len() {
                dot += tc[f] * sc[f];
            }
            corr_buf[b] = dot;
        }
        let mut run: f32 = corr_buf[..patch_bins].iter().copied().sum();
        let mut best_mean = run * inv_patch;
        for b in patch_bins..b_len {
            run += corr_buf[b] - corr_buf[b - patch_bins];
            let m = run * inv_patch;
            if m > best_mean {
                best_mean = m;
            }
        }
        shift_scores.push(best_mean as f64);
    }

    let (z_sbr, _med, mx) = robust_z_peak(&shift_scores, 1e-2);
    let detected = (mx >= 0.36 && z_sbr >= 6.5)
        || (mx >= 0.28 && z_sbr >= 11.0)
        || (mx >= 0.21 && z_sbr >= 16.0);

    let mut out = Map::new();
    out.insert("sbr_qmf_detectado".into(), json!(detected));
    out.insert(
        "sbr_qmf_correlacion".into(),
        json!(if detected && mx.is_finite() {
            round_half_even(mx, 4)
        } else {
            0.0
        }),
    );
    out.insert(
        "sbr_qmf_z".into(),
        json!(if detected && z_sbr.is_finite() {
            round_half_even(z_sbr, 2)
        } else {
            0.0
        }),
    );
    out
}

pub(crate) fn probe_sbr_qmf_from_chosen(
    chosen: &[SelectedBlock],
    mc_pair: &[usize],
    sr: u32,
    ceiling_val: i64,
) -> Map<String, Value> {
    if sr < 32000 || ceiling_val < 5500 {
        return Map::new();
    }
    let target_samples = (sr as usize) * 6;
    let mut ranked: Vec<&SelectedBlock> = chosen.iter().collect();
    ranked.sort_by(|a, b| b.e_diff.total_cmp(&a.e_diff));

    let mut mid_parts = Vec::new();
    let mut gathered = 0usize;
    for blk in ranked {
        if blk.n_frames() == 0 {
            continue;
        }
        let mid_p = extract_mid_f32(blk, mc_pair);
        gathered += mid_p.len();
        mid_parts.push(mid_p);
        if gathered >= target_samples {
            break;
        }
    }
    if mid_parts.is_empty() {
        return Map::new();
    }
    let mut res = detect_sbr_qmf_replication(&mid_parts, sr);
    let det = res
        .get("sbr_qmf_detectado")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    if ceiling_val < 14500 && det {
        let corr_v = res
            .get("sbr_qmf_correlacion")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0);
        let z_v = res
            .get("sbr_qmf_z")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0);
        if !(corr_v >= 0.34 || z_v >= 15.0) {
            res.insert("sbr_qmf_detectado".into(), json!(false));
            res.insert("sbr_qmf_correlacion".into(), json!(0.0));
            res.insert("sbr_qmf_z".into(), json!(0.0));
        }
    }
    res
}

// ─── PILLAR 3: NEURAL VOCODER ARTIFACTS & ENCODEC 48 KHZ COMB ────────────────

fn comb_quefrency_z(p_db: &[f32], freqs: &[f64], f_lo: f64, f_hi: f64) -> (f64, f64, f64) {
    let (s0, s1) = freq_slice(freqs, f_lo, Some(f_hi), true);
    if s1 <= s0 || (s1 - s0) < 256 || freqs.len() < 2 {
        return (0.0, 0.0, 0.0);
    }
    let df = freqs[1] - freqs[0];
    if df <= 0.0 {
        return (0.0, 0.0, 0.0);
    }
    let sub: Vec<f64> = p_db[s0..s1].iter().map(|&v| v as f64).collect();
    let k_med = (((170.0 / df).round_ties_even() as usize) | 1).max(21);
    let med_env = sliding_median_edge(&sub, k_med);
    let det: Vec<f64> = sub
        .iter()
        .zip(med_env.iter())
        .map(|(&a, &b)| a - b)
        .collect();
    let cb_p99 = percentile_linear(&det, 99.0);

    let r_raw: Vec<f32> = det.iter().map(|&v| (v.clamp(0.0, 20.0)) as f32).collect();
    let r_mean: f32 = r_raw.iter().copied().sum::<f32>() / (r_raw.len() as f32);
    // Exact symmetric Hann (`np.hanning(r.size)`) matching line 4722.
    let hann = symmetric_hann_f32(r_raw.len());
    let n_q = (r_raw.len() * 2).max(2048).next_power_of_two();
    let mut padded = vec![0.0_f32; n_q];
    for i in 0..r_raw.len() {
        padded[i] = (r_raw[i] - r_mean) * hann[i];
    }

    let plan = RealFftPlan::new(n_q);
    let mut scratch = plan.make_scratch();
    let mut q_fft = vec![Complex32::default(); n_q / 2 + 1];
    plan.process(&padded, &mut q_fft, &mut scratch);

    let q_mag: Vec<f64> = q_fft
        .iter()
        .map(|c| ((c.re * c.re + c.im * c.im).sqrt()) as f64)
        .collect();
    let quef_ms: Vec<f64> = (0..q_mag.len())
        .map(|k| ((k as f64) / ((n_q as f64) * df)) * 1000.0)
        .collect();
    let (q0, q1) = freq_slice(&quef_ms, 2.5, Some(22.0), true);
    if q1 <= q0 || (q1 - q0) < 32 {
        return (0.0, 0.0, cb_p99);
    }
    let qv = &q_mag[q0..q1];
    let med = median_f64(qv);
    let abs_dev: Vec<f64> = qv.iter().map(|&v| (v - med).abs()).collect();
    let mad = median_f64(&abs_dev);
    let mut idx_pk = 0usize;
    let mut best_v = qv[0];
    for (i, &v) in qv.iter().enumerate().skip(1) {
        if v > best_v {
            best_v = v;
            idx_pk = i;
        }
    }
    let z_pk = (best_v - med) / (1.4826 * mad).max(1e-6);
    let pk_q_ms = quef_ms[q0 + idx_pk];
    let spacing_hz = if pk_q_ms > 0.0 { 1000.0 / pk_q_ms } else { 0.0 };
    (z_pk, spacing_hz, cb_p99)
}

fn detect_encodec_48k_comb_1200(arr: &[f32], sr: u32) -> (bool, f64) {
    if sr != 48000 || arr.len() < 30720 {
        return (false, 0.0);
    }
    let n_w = 15360usize;
    let hop = n_w / 2;
    let n_frames = (arr.len() - n_w) / hop + 1;
    if n_frames < 2 {
        return (false, 0.0);
    }
    let win = periodic_hann_f32(n_w);
    let n_bins = n_w / 2 + 1;
    let plan = RealFftPlan::new(n_w);
    let mut scratch = plan.make_scratch();
    let mut fft_in = vec![0.0_f32; n_w];
    let mut fft_out = vec![Complex32::default(); n_bins];
    let mut pw = vec![0.0_f64; n_bins];

    for f in 0..n_frames {
        let s0 = f * hop;
        for k in 0..n_w {
            fft_in[k] = arr[s0 + k] * win[k];
        }
        plan.process(&fft_in, &mut fft_out, &mut scratch);
        for b in 0..n_bins {
            let c = fft_out[b];
            pw[b] += (c.re * c.re + c.im * c.im) as f64;
        }
    }
    let inv_f = 1.0 / (n_frames as f64);
    let pdb: Vec<f64> = pw
        .iter()
        .map(|&p| 10.0 * (p * inv_f).max(1e-28).log10())
        .collect();

    let med_env = sliding_median_edge(&pdb, 33);
    let det: Vec<f64> = pdb.iter().zip(med_env.iter()).map(|(&a, &b)| a - b).collect();

    let step_bins = 384usize;
    let k0 = 9 * step_bins;
    let n_rep = 11usize;
    if k0 + n_rep * step_bins > det.len() {
        return (false, 0.0);
    }

    let mut pk_each = [0.0_f64; 11];
    let mut sh_each = [0.0_f64; 11];
    let mut prof = [0.0_f64; 384];
    let mut prof_u = [0.0_f64; 384];

    for r in 0..n_rep {
        let seg = &det[k0 + r * step_bins..k0 + (r + 1) * step_bins];
        pk_each[r] = seg[0];
        let flank_sum: f64 =
            seg[3..7].iter().sum::<f64>() + seg[step_bins - 6..step_bins - 2].iter().sum::<f64>();
        sh_each[r] = seg[0] - flank_sum / 8.0;
        for b in 0..step_bins {
            prof[b] += seg[b];
            if r >= 4 {
                prof_u[b] += seg[b];
            }
        }
    }
    for b in 0..step_bins {
        prof[b] /= n_rep as f64;
        prof_u[b] /= (n_rep - 4) as f64;
    }

    let h3 = (0..n_rep)
        .filter(|&r| pk_each[r] >= 3.0 && sh_each[r] >= 2.8)
        .count();
    let hu = (4..n_rep)
        .filter(|&r| pk_each[r] >= 2.8 && sh_each[r] >= 2.5)
        .count();

    let bg: Vec<f64> = (0..step_bins)
        .filter(|&i| (2..=14).contains(&(i % 16)))
        .map(|i| prof[i])
        .collect();
    let med = median_f64(&bg);
    let abs_dev: Vec<f64> = bg.iter().map(|&v| (v - med).abs()).collect();
    let mad = median_f64(&abs_dev);
    let iqr = (percentile_linear(&bg, 75.0) - percentile_linear(&bg, 25.0)) / 1.349;
    let scale = (1.4826 * mad).max(0.5 * iqr).max(0.08);
    let pk_db = prof[0] - med;
    let z_val = pk_db / scale;

    let flank_prof =
        (prof[3..7].iter().sum::<f64>() + prof[step_bins - 6..step_bins - 2].iter().sum::<f64>())
            / 8.0;
    let sh_db = prof[0] - flank_prof;

    let flank_prof_u = (prof_u[3..7].iter().sum::<f64>()
        + prof_u[step_bins - 6..step_bins - 2].iter().sum::<f64>())
        / 8.0;
    let sh_u = prof_u[0] - flank_prof_u;

    let max_other = (0..step_bins)
        .filter(|&i| (3..=93).contains(&(i % 96)))
        .map(|i| prof[i])
        .fold(f64::NEG_INFINITY, f64::max)
        - med;
    let dom_ok = pk_db >= 1.35 * max_other.max(0.5);

    let detected = dom_ok
        && ((z_val >= 6.2 && pk_db >= 3.2 && sh_db >= 3.0 && h3 >= 6)
            || (z_val >= 5.8 && sh_u >= 3.4 && hu >= 5 && pk_db >= 2.6));
    (detected, z_val)
}

pub fn detect_neural_vocoder_artifacts(
    mono: &[f32],
    sr: u32,
    is_stationary: bool,
) -> Map<String, Value> {
    let mut neutral = Map::new();
    neutral.insert("neural_vocoder_detected".into(), json!(false));
    neutral.insert("vocoder_phase_coh_diff".into(), json!(0.0));
    neutral.insert("vocoder_hf_comb_z".into(), json!(0.0));
    neutral.insert("vocoder_comb_spacing_hz".into(), json!(0.0));

    if !(41000..=48000).contains(&sr) || mono.len() < 32768 || std_ddof0_f32(mono) < 1e-4 {
        return neutral;
    }

    let arr: &[f32] = if mono.len() > FRAMES_BY_BLOCK {
        let s0 = (mono.len() - FRAMES_BY_BLOCK) / 2;
        &mono[s0..s0 + FRAMES_BY_BLOCK]
    } else {
        mono
    };

    let sr_f = sr as f64;
    let f_cap = 20800.0_f64.min(0.47 * sr_f);

    // Part A: 2nd-order phase-acceleration coherence (1024/512).
    let n_m = 1024usize;
    let hop_m = 512usize;
    let n_frames_m = (arr.len() - n_m) / hop_m + 1;
    if n_frames_m < 4 {
        return neutral;
    }
    let win_m = periodic_hann_f32(n_m);
    let n_bins_m = n_m / 2 + 1;
    let plan_m = RealFftPlan::new(n_m);
    let mut scratch_m = plan_m.make_scratch();
    let mut in_m = vec![0.0_f32; n_m];
    let mut out_m = vec![Complex32::default(); n_bins_m];

    let mut mag_m = vec![vec![0.0_f32; n_bins_m]; n_frames_m];
    let mut unit_m = vec![vec![Complex32::default(); n_bins_m]; n_frames_m];

    for f in 0..n_frames_m {
        let s0 = f * hop_m;
        for k in 0..n_m {
            in_m[k] = arr[s0 + k] * win_m[k];
        }
        plan_m.process(&in_m, &mut out_m, &mut scratch_m);
        for b in 0..n_bins_m {
            let c = out_m[b];
            let mag = (c.re * c.re + c.im * c.im).sqrt();
            let denom = mag.max(1e-12_f32);
            mag_m[f][b] = mag;
            unit_m[f][b] = Complex32::new(c.re / denom, c.im / denom);
        }
    }

    let n_tri = n_frames_m - 2;
    let freqs_m: Vec<f64> = (0..n_bins_m)
        .map(|k| (k as f64) * sr_f / (n_m as f64))
        .collect();

    let band_coh = |f_lo: f64, f_hi: f64| -> (f64, f64) {
        let (b0, b1) = freq_slice(&freqs_m, f_lo, Some(f_hi), true);
        if b1 <= b0 {
            return (0.0, 0.0);
        }
        let mut max_wb = 0.0_f32;
        for f in 0..n_tri {
            for b in b0..b1 {
                let w = mag_m[f][b].min(mag_m[f + 1][b]).min(mag_m[f + 2][b]);
                if w > max_wb {
                    max_wb = w;
                }
            }
        }
        let fl = ((max_wb as f64) * 1e-3).max(1e-7) as f32;
        let mut active_bins = 0usize;
        let mut cb_sum = 0.0_f64;
        for b in b0..b1 {
            let mut ws = 0.0_f64;
            let mut sum_re = 0.0_f64;
            let mut sum_im = 0.0_f64;
            for f in 0..n_tri {
                let w = mag_m[f][b].min(mag_m[f + 1][b]).min(mag_m[f + 2][b]);
                if w > fl {
                    let u0 = unit_m[f][b];
                    let u1c = unit_m[f + 1][b].conj();
                    let u2 = unit_m[f + 2][b];
                    let pd2 = u2.mul(u0).mul(u1c.mul(u1c));
                    let wf = w as f64;
                    ws += wf;
                    sum_re += wf * (pd2.re as f64);
                    sum_im += wf * (pd2.im as f64);
                }
            }
            if ws > 0.0 {
                active_bins += 1;
                let mag_sum = (sum_re * sum_re + sum_im * sum_im).sqrt();
                cb_sum += mag_sum / ws.max(1e-18);
            }
        }
        let total_bins = b1 - b0;
        let act_r = (active_bins as f64) / (total_bins as f64);
        let mean_cb = if active_bins > 0 {
            cb_sum / (active_bins as f64)
        } else {
            0.0
        };
        (mean_cb, act_r)
    };

    let (ph_mid, _) = band_coh(4000.0, 12000.0);
    let (ph_hf, hf_act_r) = band_coh(15800.0, f_cap);
    let ph_diff = if hf_act_r >= 0.35 {
        ph_hf - ph_mid
    } else {
        -0.1
    };

    // Part B: High-resolution Welch PSD comb quefrency Z-score.
    let n_psd = 16384usize.min(arr.len());
    let hop_w = (n_psd / 2).max(1);
    let n_frames_w = (arr.len() - n_psd) / hop_w + 1;
    let win_w = periodic_hann_f32(n_psd);
    let n_bins_w = n_psd / 2 + 1;
    let plan_w = RealFftPlan::new(n_psd);
    let mut scratch_w = plan_w.make_scratch();
    let mut in_w = vec![0.0_f32; n_psd];
    let mut out_w = vec![Complex32::default(); n_bins_w];
    let mut pw = vec![0.0_f64; n_bins_w];

    for f in 0..n_frames_w {
        let s0 = f * hop_w;
        for k in 0..n_psd {
            in_w[k] = arr[s0 + k] * win_w[k];
        }
        plan_w.process(&in_w, &mut out_w, &mut scratch_w);
        for b in 0..n_bins_w {
            let c = out_w[b];
            pw[b] += (c.re * c.re + c.im * c.im) as f64;
        }
    }
    let inv_fw = 1.0 / (n_frames_w as f64);
    let p_db: Vec<f32> = pw
        .iter()
        .map(|&p| (10.0 * (p * inv_fw).max(1e-28).log10()) as f32)
        .collect();
    let freqs_w: Vec<f64> = (0..n_bins_w)
        .map(|k| (k as f64) * sr_f / (n_psd as f64))
        .collect();

    let (mid_cz, _, cb_mid) = comb_quefrency_z(&p_db, &freqs_w, 4000.0, 11500.0);
    let (mut hf_cz, mut hf_hz, cb_hf) = comb_quefrency_z(&p_db, &freqs_w, 13500.0, f_cap);
    let comb_diff = hf_cz - mid_cz;
    let cb_diff = cb_hf - cb_mid;

    let mut detected = (ph_diff >= 0.12 && hf_cz >= 11.5 && comb_diff >= 4.5)
        || (ph_diff >= 0.20 && hf_cz >= 8.5 && cb_diff >= 9.5);

    if !detected && sr == 48000 && !is_stationary {
        let (enc_det, enc_z) = detect_encodec_48k_comb_1200(arr, sr);
        if enc_det {
            detected = true;
            hf_cz = hf_cz.max(enc_z);
            hf_hz = 1200.0;
        }
    }

    let mut out = Map::new();
    out.insert("neural_vocoder_detected".into(), json!(detected));
    out.insert(
        "vocoder_phase_coh_diff".into(),
        json!(if ph_diff.is_finite() { round_half_even(ph_diff, 4) } else { 0.0 }),
    );
    out.insert(
        "vocoder_hf_comb_z".into(),
        json!(if hf_cz.is_finite() { round_half_even(hf_cz, 2) } else { 0.0 }),
    );
    out.insert(
        "vocoder_comb_spacing_hz".into(),
        json!(if hf_hz.is_finite() { round_half_even(hf_hz, 2) } else { 0.0 }),
    );
    out
}

pub(crate) fn probe_neural_vocoder_from_chosen(
    chosen: &[SelectedBlock],
    mc_pair: &[usize],
    sr: u32,
    is_dsd: bool,
    is_stationary: bool,
) -> Map<String, Value> {
    let mut neutral = Map::new();
    neutral.insert("neural_vocoder_detected".into(), json!(false));
    neutral.insert("vocoder_phase_coh_diff".into(), json!(0.0));
    neutral.insert("vocoder_hf_comb_z".into(), json!(0.0));
    neutral.insert("vocoder_comb_spacing_hz".into(), json!(0.0));

    if is_dsd || sr < 41000 || chosen.is_empty() {
        return neutral;
    }
    let mut ranked: Vec<&SelectedBlock> = chosen.iter().collect();
    ranked.sort_by(|a, b| {
        let ka = a.n_frames() >= 32768;
        let kb = b.n_frames() >= 32768;
        kb.cmp(&ka).then_with(|| b.e_diff.total_cmp(&a.e_diff))
    });

    let Some((sig0, eff_sr0)) = extract_mid_and_decimate_for_probe(ranked[0], mc_pair, sr) else {
        return neutral;
    };
    let res0 = detect_neural_vocoder_artifacts(&sig0, eff_sr0, is_stationary);
    if res0
        .get("neural_vocoder_detected")
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
    {
        return res0;
    }

    let ph0 = res0
        .get("vocoder_phase_coh_diff")
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0);
    let cz0 = res0
        .get("vocoder_hf_comb_z")
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0);
    if ranked.len() > 1 && ranked[1].n_frames() >= 32768 && (ph0 >= 0.05 || cz0 >= 7.5) {
        if let Some((sig1, eff_sr1)) = extract_mid_and_decimate_for_probe(ranked[1], mc_pair, sr) {
            let res1 = detect_neural_vocoder_artifacts(&sig1, eff_sr1, is_stationary);
            if res1
                .get("neural_vocoder_detected")
                .and_then(|v| v.as_bool())
                .unwrap_or(false)
            {
                return res1;
            }
        }
    }
    res0
}

// ─── PILLAR 4: 2D SPECTRAL FOLDING / TIME-DOMAIN AI BWE ──────────────────────

pub fn detect_spectral_folding_2d(mono: &[f32], sr: u32) -> Map<String, Value> {
    let mut neutral = Map::new();
    neutral.insert("spectral_folding_detected".into(), json!(false));
    neutral.insert("spectral_folding_corr".into(), json!(0.0));
    neutral.insert("spectral_folding_z".into(), json!(0.0));
    neutral.insert("spectral_folding_pivot_hz".into(), json!(0.0));

    if !(41000..=48000).contains(&sr) {
        return neutral;
    }
    let n_fft = 2048usize;
    let hop = 1024usize;
    if mono.len() < n_fft * 14 || std_ddof0_f32(mono) < 1e-4 {
        return neutral;
    }

    let total_frames = (mono.len() - n_fft) / hop + 1;
    let stride = if total_frames > 160 {
        (total_frames / 160).max(1)
    } else {
        1
    };
    let frame_starts: Vec<usize> = (0..total_frames)
        .step_by(stride)
        .take(160)
        .map(|f| f * hop)
        .collect();

    let win = periodic_hann_f32(n_fft);
    let df = (sr as f64) / (n_fft as f64);
    let n_bins = n_fft / 2 + 1;
    let k_max = n_bins.min((20500.0 / df) as usize);

    let plan = RealFftPlan::new(n_fft);
    let mut scratch = plan.make_scratch();
    let mut fft_in = vec![0.0_f32; n_fft];
    let mut fft_out = vec![Complex32::default(); n_bins];

    let k_fe_lo = (1000.0 / df) as usize;
    let k_fe_hi = (7500.0 / df) as usize;
    let mut all_p_db = Vec::with_capacity(frame_starts.len());
    let mut frame_e = Vec::with_capacity(frame_starts.len());

    for &s0 in &frame_starts {
        for k in 0..n_fft {
            fft_in[k] = mono[s0 + k] * win[k];
        }
        plan.process(&fft_in, &mut fft_out, &mut scratch);
        let mut row = Vec::with_capacity(k_max);
        for k in 0..k_max {
            let c = fft_out[k];
            let p = c.re * c.re + c.im * c.im + 1e-24_f32;
            row.push(10.0_f32 * p.log10());
        }
        let fe: f32 = row[k_fe_lo..k_fe_hi].iter().copied().sum::<f32>()
            / ((k_fe_hi - k_fe_lo).max(1) as f32);
        frame_e.push(fe);
        all_p_db.push(row);
    }

    let max_fe = frame_e.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    let active_rows: Vec<Vec<f32>> = all_p_db
        .into_iter()
        .zip(frame_e.iter())
        .filter(|(_, &fe)| fe > (max_fe - 35.0_f32))
        .map(|(row, _)| row)
        .collect();
    if active_rows.len() < 20 {
        return neutral;
    }

    let k_lo_a = (2500.0 / df) as usize;
    let k_hi_a = (7500.0 / df) as usize;
    let k_lo_u = (8500.0 / df) as usize;
    let k_hi_u = k_max.min((15500.0 / df) as usize);
    if k_hi_u <= k_lo_u + 8 {
        return neutral;
    }
    let mean_band = |k0: usize, k1: usize| -> f64 {
        let mut s = 0.0_f64;
        for row in &active_rows {
            for k in k0..k1 {
                s += row[k] as f64;
            }
        }
        s / ((active_rows.len() * (k1 - k0)) as f64)
    };
    if mean_band(k_lo_u, k_hi_u) < mean_band(k_lo_a, k_hi_a) - 62.0 {
        return neutral;
    }

    let w_bins = (((900.0 / df).round_ties_even() as usize) | 1).max(9);
    let cols = subtract_asym_moving_avg_and_normalize(&active_rows, w_bins);

    let gap_b = ((250.0 / df).round_ties_even() as usize).max(3);
    let span_b = ((3800.0 / df).round_ties_even() as usize).max(48);
    let k_lo_piv = (gap_b + span_b).max((6500.0 / df).round_ties_even() as usize);
    let k_hi_piv = k_max
        .saturating_sub(gap_b + span_b + 1)
        .min((13000.0 / df).round_ties_even() as usize);
    if k_hi_piv < k_lo_piv + 8 {
        return neutral;
    }

    let p_w = span_b.min(((1600.0 / df).round_ties_even() as usize).max(24));
    let inv_pw = 1.0_f32 / (p_w as f32);
    let n_pivs = k_hi_piv - k_lo_piv + 1;
    let mut piv_scores = Vec::with_capacity(n_pivs);
    let mut c_row = vec![0.0_f32; span_b];

    for piv in k_lo_piv..=k_hi_piv {
        for d in 0..span_b {
            let ca = &cols[piv - gap_b - 1 - d];
            let cb = &cols[piv + gap_b + d];
            let mut dot = 0.0_f32;
            for f in 0..ca.len() {
                dot += ca[f] * cb[f];
            }
            c_row[d] = dot;
        }
        let mut run: f32 = c_row[..p_w].iter().copied().sum();
        let mut best_m = run * inv_pw;
        for d in p_w..span_b {
            run += c_row[d] - c_row[d - p_w];
            let m = run * inv_pw;
            if m > best_m {
                best_m = m;
            }
        }
        piv_scores.push(best_m as f64);
    }

    let (z_fold, _, mx_fold) = robust_z_peak(&piv_scores, 1e-2);
    let mut best_piv_rel = 0usize;
    let mut best_val = piv_scores[0];
    for (i, &v) in piv_scores.iter().enumerate().skip(1) {
        if v > best_val {
            best_val = v;
            best_piv_rel = i;
        }
    }
    let f0_hz = ((k_lo_piv + best_piv_rel) as f64) * df;
    let detected = (mx_fold >= 0.31 && z_fold >= 8.0) || (mx_fold >= 0.22 && z_fold >= 21.0);

    let mut out = Map::new();
    out.insert("spectral_folding_detected".into(), json!(detected));
    out.insert(
        "spectral_folding_corr".into(),
        json!(if mx_fold.is_finite() { round_half_even(mx_fold, 4) } else { 0.0 }),
    );
    out.insert(
        "spectral_folding_z".into(),
        json!(if z_fold.is_finite() { round_half_even(z_fold, 2) } else { 0.0 }),
    );
    out.insert(
        "spectral_folding_pivot_hz".into(),
        json!(if mx_fold > 0.0 && f0_hz.is_finite() {
            round_half_even(f0_hz, 1)
        } else {
            0.0
        }),
    );
    out
}

pub(crate) fn probe_spectral_folding_from_chosen(
    chosen: &[SelectedBlock],
    mc_pair: &[usize],
    sr: u32,
    is_dsd: bool,
    is_stationary: bool,
) -> Map<String, Value> {
    let mut neutral = Map::new();
    neutral.insert("spectral_folding_detected".into(), json!(false));
    neutral.insert("spectral_folding_corr".into(), json!(0.0));
    neutral.insert("spectral_folding_z".into(), json!(0.0));
    neutral.insert("spectral_folding_pivot_hz".into(), json!(0.0));

    if is_dsd || is_stationary || sr < 41000 || chosen.is_empty() {
        return neutral;
    }
    let mut ranked: Vec<&SelectedBlock> = chosen.iter().collect();
    ranked.sort_by(|a, b| {
        let ka = a.n_frames() >= 32768;
        let kb = b.n_frames() >= 32768;
        kb.cmp(&ka).then_with(|| b.e_diff.total_cmp(&a.e_diff))
    });
    let Some((sig0, eff_sr0)) = extract_mid_and_decimate_for_probe(ranked[0], mc_pair, sr) else {
        return neutral;
    };
    let mut res0 = detect_spectral_folding_2d(&sig0, eff_sr0);
    let det0 = res0
        .get("spectral_folding_detected")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    if !det0 {
        return res0;
    }

    // Short clips with only 1 eligible block keep direct single-block detection.
    // On full tracks with >= 2 eligible blocks, require multi-block persistence
    // around the same pivot (+-350 Hz) so a localized studio effect/reverb on a
    // single vocal passage cannot condemn an entire lossless master while global
    // BWE / unfiltered low-rate upsampling triggers consistently across blocks.
    let eligible: Vec<&SelectedBlock> = ranked
        .iter()
        .copied()
        .filter(|b| b.n_frames() >= 32768)
        .collect();
    if eligible.len() < 2 {
        return res0;
    }

    let pivot0 = res0
        .get("spectral_folding_pivot_hz")
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0);
    let mut consistent_hits = 1usize;
    let mut probed_extra = 0usize;
    for blk in eligible.iter().skip(1).take(2) {
        let Some((sig_i, eff_sr_i)) = extract_mid_and_decimate_for_probe(blk, mc_pair, sr) else {
            continue;
        };
        probed_extra += 1;
        let res_i = detect_spectral_folding_2d(&sig_i, eff_sr_i);
        let det_i = res_i
            .get("spectral_folding_detected")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let piv_i = res_i
            .get("spectral_folding_pivot_hz")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0);
        if det_i && (piv_i - pivot0).abs() <= 350.0 {
            consistent_hits += 1;
            break;
        }
    }
    if probed_extra > 0 && consistent_hits < 2 {
        res0.insert("spectral_folding_detected".into(), json!(false));
    }
    res0
}

// ─── DIAGNOSTIC PRE-ECHO & MODIFIED GROUP DELAY DISPERSION ───────────────────

pub(crate) fn compute_preecho_and_mgd(
    chosen: &[SelectedBlock],
    mc_pair: &[usize],
    sr: u32,
) -> Map<String, Value> {
    let mut neutral = Map::new();
    neutral.insert("pre_echo_ratio_db".into(), json!(0.0));
    neutral.insert("mgd_hf_dispersion".into(), json!(0.0));

    if sr < 41000 || chosen.is_empty() {
        return neutral;
    }
    let mut ranked: Vec<&SelectedBlock> = chosen.iter().collect();
    ranked.sort_by(|a, b| b.e_diff.total_cmp(&a.e_diff));
    let best_blk = ranked[0];
    let nf = best_blk.n_frames();
    if nf < 4096 {
        return neutral;
    }
    let ch0 = if best_blk.channels > 1 && !mc_pair.is_empty() {
        mc_pair[0]
    } else {
        0
    };
    let mut sig: Vec<f32> = best_blk
        .audio
        .chunks_exact(best_blk.channels)
        .map(|f| f[ch0])
        .collect();
    let max_len = sig.len().min((sr as usize) * 6);
    if sig.len() > max_len {
        let s0 = (sig.len() - max_len) / 2;
        sig = sig[s0..s0 + max_len].to_vec();
    }

    // 1. Pre-echo ratio (1 ms high-pass 2nd-difference envelope).
    let mut pre_echo_db = 0.0_f64;
    let win_ms = (((sr as f64) * 0.001).round_ties_even() as usize).max(16);
    if sig.len() >= win_ms * 100 + 2 {
        let n_d2 = sig.len() - 2;
        let n_ms = n_d2 / win_ms;
        if n_ms >= 100 {
            let mut env_db = Vec::with_capacity(n_ms);
            for m in 0..n_ms {
                let base = m * win_ms;
                let mut sum_sq = 0.0_f32;
                for j in 0..win_ms {
                    let k = base + j;
                    let d2 = sig[k + 2] - 2.0_f32 * sig[k + 1] + sig[k];
                    sum_sq += d2 * d2;
                }
                let mean_p = (sum_sq / (win_ms as f32)) as f64;
                env_db.push(10.0 * mean_p.max(1e-24).log10());
            }
            let peak_global = env_db.iter().copied().fold(f64::NEG_INFINITY, f64::max);
            if peak_global.is_finite() && peak_global > -85.0 {
                let mut rises = Vec::new();
                let mut idx = 45usize;
                let limit = n_ms - 5;
                while idx < limit {
                    let peak_loc = env_db[idx]
                        .max(env_db[idx + 1])
                        .max(env_db[idx + 2]);
                    if peak_loc >= peak_global - 24.0 {
                        let base_db = median_f64(&env_db[idx - 45..idx - 20]);
                        if base_db < peak_global - 18.0
                            && base_db > -105.0
                            && peak_loc >= base_db + 14.0
                        {
                            let pre_db: f64 = env_db[idx - 12..idx - 2].iter().sum::<f64>() / 10.0;
                            let rise = pre_db - base_db;
                            if rise.is_finite() {
                                rises.push(rise);
                            }
                            idx += 60;
                            continue;
                        }
                    }
                    idx += 1;
                }
                if rises.len() >= 3 {
                    let med_rise = median_f64(&rises);
                    if med_rise.is_finite() {
                        pre_echo_db = round_half_even(med_rise, 2);
                    }
                }
            }
        }
    }

    // 2. HF Modified Group Delay wrapped phase-difference dispersion (10-18 kHz).
    let mut mgd_disp = 0.0_f64;
    let n_fft = if sr <= 48000 { 1024usize } else { 2048usize };
    let hop = n_fft / 2;
    if sig.len() >= n_fft + hop * 8 {
        let total_frames = (sig.len() - n_fft) / hop + 1;
        let stride = if total_frames > 96 {
            (total_frames / 96).max(1)
        } else {
            1
        };
        let starts: Vec<usize> = (0..total_frames)
            .step_by(stride)
            .take(96)
            .map(|f| f * hop)
            .collect();
        let win = periodic_hann_f32(n_fft);
        let n_bins = n_fft / 2 + 1;
        let freqs_m: Vec<f64> = (0..n_bins)
            .map(|k| (k as f64) * (sr as f64) / (n_fft as f64))
            .collect();
        let (h0, h1) = freq_slice(
            &freqs_m,
            10000.0,
            Some(18000.0_f64.min((sr as f64) * 0.44)),
            true,
        );
        if h1 >= h0 + 8 {
            let plan = RealFftPlan::new(n_fft);
            let mut scratch = plan.make_scratch();
            let mut fft_in = vec![0.0_f32; n_fft];
            let mut fft_out = vec![Complex32::default(); n_bins];
            let mut z_frames: Vec<Vec<Complex32>> = Vec::with_capacity(starts.len());
            let mut p_hf = Vec::with_capacity(starts.len());

            for &s0 in &starts {
                for k in 0..n_fft {
                    fft_in[k] = sig[s0 + k] * win[k];
                }
                plan.process(&fft_in, &mut fft_out, &mut scratch);
                let slice = fft_out[h0..h1].to_vec();
                let mean_p: f32 = slice
                    .iter()
                    .map(|c| c.re * c.re + c.im * c.im)
                    .sum::<f32>()
                    / (slice.len() as f32);
                p_hf.push(mean_p as f64);
                z_frames.push(slice);
            }
            let max_p = p_hf.iter().copied().fold(0.0_f64, f64::max);
            if max_p > 1e-12 {
                let thr = (max_p * 1e-4).max(1e-12);
                let mut frame_stds = Vec::new();
                for (zf, &pf) in z_frames.iter().zip(p_hf.iter()) {
                    if pf < thr {
                        continue;
                    }
                    let n_d = zf.len() - 1;
                    let mut dphi = Vec::with_capacity(n_d);
                    for i in 0..n_d {
                        let cross = zf[i + 1].mul(zf[i].conj());
                        dphi.push((cross.im as f64).atan2(cross.re as f64));
                    }
                    // Population std (ddof = 0) matching np.std(dphi, axis=1).
                    let m = dphi.iter().sum::<f64>() / (n_d as f64);
                    let var = dphi.iter().map(|&v| (v - m) * (v - m)).sum::<f64>() / (n_d as f64);
                    frame_stds.push(var.sqrt());
                }
                if frame_stds.len() >= 8 {
                    let disp = median_f64(&frame_stds);
                    if disp.is_finite() && disp >= 0.0 {
                        mgd_disp = round_half_even(disp, 4);
                    }
                }
            }
        }
    }

    let mut out = Map::new();
    out.insert("pre_echo_ratio_db".into(), json!(pre_echo_db));
    out.insert("mgd_hf_dispersion".into(), json!(mgd_disp));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kaiser_window_is_symmetric_and_peaks_at_center() {
        let w = kaiser_window_f64(65, 9.0);
        assert_eq!(w.len(), 65);
        assert!((w[32] - 1.0).abs() < 1e-12);
        assert!((w[0] - w[64]).abs() < 1e-12);
        assert!(w[0] > 0.0 && w[0] < 0.01);
    }

    #[test]
    fn decimate_int_preserves_low_frequency_sine() {
        let sr = 96000.0_f64;
        let n = 16384;
        let x: Vec<f32> = (0..n)
            .map(|i| (2.0 * PI * 1000.0 * (i as f64) / sr).sin() as f32)
            .collect();
        let y = decimate_int_f32(&x, 2, false);
        assert_eq!(y.len(), n / 2);
        // Interior samples away from filter edge must match 1 kHz at 48 kHz closely.
        for i in 64..512 {
            let expected = (2.0 * PI * 1000.0 * (i as f64) / 48000.0).sin() as f32;
            assert!((y[i] - expected).abs() < 5e-3, "i={i}: got={} exp={expected}", y[i]);
        }
    }

    #[test]
    fn polyphase_decimate_int_matches_fft_convolution_reference() {
        for &factor in &[2usize, 3usize, 4usize] {
            for &n in &[1usize, 2, 3, 7, 17, 33, 65, 4099] {
                let x: Vec<f32> = (0..n)
                    .map(|i| {
                        0.5 * ((i as f32) * 0.07).sin()
                            + 0.3 * ((i as f32) * 0.43).cos()
                            + 0.2 * ((i as f32) * 1.31).sin()
                    })
                    .collect();

                // Reference FFT convolution identical to the original implementation.
                let h = decim_fir_f32(factor);
                let n_taps = h.len();
                let half = n_taps / 2;
                let n_fft = (n + n_taps - 1).max(2).next_power_of_two();
                let n_bins = n_fft / 2 + 1;
                let plan = RealFftPlan::new(n_fft);
                let mut scratch = plan.make_scratch();
                let mut x_pad = vec![0.0_f32; n_fft];
                x_pad[..n].copy_from_slice(&x);
                let mut zx = vec![Complex32::default(); n_bins];
                plan.process(&x_pad, &mut zx, &mut scratch);
                let mut h_pad = vec![0.0_f32; n_fft];
                h_pad[..n_taps].copy_from_slice(&h);
                let mut zh = vec![Complex32::default(); n_bins];
                plan.process(&h_pad, &mut zh, &mut scratch);
                for k in 0..n_bins {
                    zx[k] = zx[k].mul(zh[k]);
                }
                let mut y_full = vec![0.0_f32; n_fft];
                plan.process_inverse(&zx, &mut y_full, &mut scratch);
                let y_ref: Vec<f32> = (half..half + n).step_by(factor).map(|i| y_full[i]).collect();

                let y_got = decimate_int_f32(&x, factor, false);
                assert_eq!(y_got.len(), y_ref.len());
                for (i, (&g, &r)) in y_got.iter().zip(y_ref.iter()).enumerate() {
                    let d = (g - r).abs();
                    assert!(
                        d < 5e-6,
                        "factor={factor} n={n} i={i}: polyphase={g}, fft_ref={r}, diff={d}"
                    );
                }

                // Explicitly exercise the portable scalar kernel too (so non-AVX2 code is tested on AVX2 CPUs).
                let bank = PolyphaseDecimBank::new(factor);
                let n_out = n.div_ceil(factor);
                let max_taps = bank.phases.iter().map(Vec::len).max().unwrap_or(0);
                let lane_len = n_out + max_taps + 8;
                let j_offset = bank.half / factor;
                let mut y_sc = vec![0.0_f32; n_out];
                let mut lane = vec![0.0_f32; lane_len];
                for (p, taps) in bank.phases.iter().enumerate() {
                    lane.fill(0.0_f32);
                    let max_src_j = if p < n { (n - 1 - p) / factor + 1 } else { 0 };
                    for j in 0..max_src_j {
                        lane[j_offset + j] = x[j * factor + p];
                    }
                    fir_phase_accum_scalar(&lane, taps, &mut y_sc);
                }
                for (i, (&g, &r)) in y_sc.iter().zip(y_ref.iter()).enumerate() {
                    let d = (g - r).abs();
                    assert!(
                        d < 5e-6,
                        "scalar factor={factor} n={n} i={i}: got={g}, ref={r}, diff={d}"
                    );
                }
            }
        }
    }

    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    #[test]
    fn fir_phase_accum_avx2_rejects_undersized_lane_in_release() {
        if !crate::fft::cpu_has_avx2_fma() {
            return;
        }
        let taps = [0.25_f32; 8];
        let short_lane = [0.0_f32; 16];
        let mut y = [0.0_f32; 32];
        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
            fir_phase_accum_avx2(&short_lane, &taps, &mut y);
        }));
        assert!(res.is_err(), "expected runtime panic on undersized lane buffer");
    }
}
