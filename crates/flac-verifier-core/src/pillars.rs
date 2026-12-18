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
use crate::fft::{cached_rfft_plan, Complex32};
#[cfg(feature = "lab-telemetry")]
use crate::hires::opt_finite;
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

/// Indexed dual-heap O(N log k) sliding median with `mode="edge"` padding,
/// bit-exact with `win.select_nth_unstable_by(k_med / 2, f64::total_cmp)` including
/// ties, even/odd `k_med`, `-0.0`/`+0.0`, and `NaN`s.
fn sliding_median_edge(data: &[f64], k_med: usize) -> Vec<f64> {
    let n = data.len();
    if n == 0 || k_med == 0 {
        return Vec::new();
    }
    if k_med == 1 {
        return data.to_vec();
    }
    let half = k_med / 2;
    let lo_cap = half + 1;
    let hi_cap = k_med - lo_cap;

    let mut vals = vec![0.0_f64; k_med];
    for j in 0..k_med {
        let src = (j as isize) - (half as isize);
        let clamped = src.clamp(0, (n - 1) as isize) as usize;
        vals[j] = data[clamped];
    }

    let mut order: Vec<usize> = (0..k_med).collect();
    order.sort_by(|&a, &b| vals[a].total_cmp(&vals[b]));

    let mut lo = vec![0usize; lo_cap];
    let mut hi = vec![0usize; hi_cap];
    let mut in_lo = vec![false; k_med];
    let mut heap_pos = vec![0usize; k_med];

    for k in 0..lo_cap {
        let slot = order[lo_cap - 1 - k];
        lo[k] = slot;
        in_lo[slot] = true;
        heap_pos[slot] = k;
    }
    for k in 0..hi_cap {
        let slot = order[lo_cap + k];
        hi[k] = slot;
        in_lo[slot] = false;
        heap_pos[slot] = k;
    }

    #[inline(always)]
    fn sift_up_lo(vals: &[f64], lo: &mut [usize], heap_pos: &mut [usize], mut p: usize) -> bool {
        let slot = lo[p];
        let v = vals[slot];
        let mut moved = false;
        while p > 0 {
            let parent = (p - 1) >> 1;
            let p_slot = lo[parent];
            if v.total_cmp(&vals[p_slot]).is_gt() {
                lo[p] = p_slot;
                heap_pos[p_slot] = p;
                p = parent;
                moved = true;
            } else {
                break;
            }
        }
        if moved {
            lo[p] = slot;
            heap_pos[slot] = p;
        }
        moved
    }

    #[inline(always)]
    fn sift_down_lo(vals: &[f64], lo: &mut [usize], heap_pos: &mut [usize], mut p: usize) {
        let len = lo.len();
        let slot = lo[p];
        let v = vals[slot];
        loop {
            let left = p * 2 + 1;
            if left >= len {
                break;
            }
            let right = left + 1;
            let mut best = left;
            if right < len && vals[lo[right]].total_cmp(&vals[lo[left]]).is_gt() {
                best = right;
            }
            let b_slot = lo[best];
            if vals[b_slot].total_cmp(&v).is_gt() {
                lo[p] = b_slot;
                heap_pos[b_slot] = p;
                p = best;
            } else {
                break;
            }
        }
        lo[p] = slot;
        heap_pos[slot] = p;
    }

    #[inline(always)]
    fn sift_up_hi(vals: &[f64], hi: &mut [usize], heap_pos: &mut [usize], mut p: usize) -> bool {
        let slot = hi[p];
        let v = vals[slot];
        let mut moved = false;
        while p > 0 {
            let parent = (p - 1) >> 1;
            let p_slot = hi[parent];
            if v.total_cmp(&vals[p_slot]).is_lt() {
                hi[p] = p_slot;
                heap_pos[p_slot] = p;
                p = parent;
                moved = true;
            } else {
                break;
            }
        }
        if moved {
            hi[p] = slot;
            heap_pos[slot] = p;
        }
        moved
    }

    #[inline(always)]
    fn sift_down_hi(vals: &[f64], hi: &mut [usize], heap_pos: &mut [usize], mut p: usize) {
        let len = hi.len();
        let slot = hi[p];
        let v = vals[slot];
        loop {
            let left = p * 2 + 1;
            if left >= len {
                break;
            }
            let right = left + 1;
            let mut best = left;
            if right < len && vals[hi[right]].total_cmp(&vals[hi[left]]).is_lt() {
                best = right;
            }
            let b_slot = hi[best];
            if vals[b_slot].total_cmp(&v).is_lt() {
                hi[p] = b_slot;
                heap_pos[b_slot] = p;
                p = best;
            } else {
                break;
            }
        }
        hi[p] = slot;
        heap_pos[slot] = p;
    }

    let mut out = Vec::with_capacity(n);
    out.push(vals[lo[0]]);

    let tail_off = k_med - 1 - half;
    for i in 1..n {
        let slot = (i - 1) % k_med;
        let in_idx = (i + tail_off).min(n - 1);
        vals[slot] = data[in_idx];

        let p = heap_pos[slot];
        if in_lo[slot] {
            if !sift_up_lo(&vals, &mut lo, &mut heap_pos, p) {
                sift_down_lo(&vals, &mut lo, &mut heap_pos, p);
            }
        } else if !sift_up_hi(&vals, &mut hi, &mut heap_pos, p) {
            sift_down_hi(&vals, &mut hi, &mut heap_pos, p);
        }

        if !hi.is_empty() && vals[lo[0]].total_cmp(&vals[hi[0]]).is_gt() {
            let a = lo[0];
            let b = hi[0];
            lo[0] = b;
            hi[0] = a;
            in_lo[b] = true;
            heap_pos[b] = 0;
            in_lo[a] = false;
            heap_pos[a] = 0;
            sift_down_lo(&vals, &mut lo, &mut heap_pos, 0);
            sift_down_hi(&vals, &mut hi, &mut heap_pos, 0);
        }

        out.push(vals[lo[0]]);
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
    static BANK_3: OnceLock<PolyphaseDecimBank> = OnceLock::new();
    static BANK_4: OnceLock<PolyphaseDecimBank> = OnceLock::new();
    match factor {
        2 => Some(BANK_2.get_or_init(|| PolyphaseDecimBank::new(2))),
        3 => Some(BANK_3.get_or_init(|| PolyphaseDecimBank::new(3))),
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

/// Accumulates `y[m] += sum_q taps[q] * lane[m + q]` using runtime aarch64 NEON (16 outputs per block).
#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "neon")]
unsafe fn fir_phase_accum_neon(lane: &[f32], taps: &[f32], y: &mut [f32]) {
    use std::arch::aarch64::*;

    let n_out = y.len();
    if n_out == 0 || taps.is_empty() {
        return;
    }
    assert!(
        lane.len() >= n_out + taps.len() - 1,
        "fir_phase_accum_neon lane buffer too small"
    );
    let l_ptr = lane.as_ptr();
    let y_ptr = y.as_mut_ptr();

    let mut m = 0usize;
    while m + 16 <= n_out {
        let mut a0 = vld1q_f32(y_ptr.add(m));
        let mut a1 = vld1q_f32(y_ptr.add(m + 4));
        let mut a2 = vld1q_f32(y_ptr.add(m + 8));
        let mut a3 = vld1q_f32(y_ptr.add(m + 12));
        for (q, &tap) in taps.iter().enumerate() {
            let tv = vdupq_n_f32(tap);
            let base = m + q;
            a0 = vfmaq_f32(a0, vld1q_f32(l_ptr.add(base)), tv);
            a1 = vfmaq_f32(a1, vld1q_f32(l_ptr.add(base + 4)), tv);
            a2 = vfmaq_f32(a2, vld1q_f32(l_ptr.add(base + 8)), tv);
            a3 = vfmaq_f32(a3, vld1q_f32(l_ptr.add(base + 12)), tv);
        }
        vst1q_f32(y_ptr.add(m), a0);
        vst1q_f32(y_ptr.add(m + 4), a1);
        vst1q_f32(y_ptr.add(m + 8), a2);
        vst1q_f32(y_ptr.add(m + 12), a3);
        m += 16;
    }
    while m + 4 <= n_out {
        let mut a0 = vld1q_f32(y_ptr.add(m));
        for (q, &tap) in taps.iter().enumerate() {
            let tv = vdupq_n_f32(tap);
            a0 = vfmaq_f32(a0, vld1q_f32(l_ptr.add(m + q)), tv);
        }
        vst1q_f32(y_ptr.add(m), a0);
        m += 4;
    }
    for i in m..n_out {
        let mut acc = y[i];
        for (q, &tap) in taps.iter().enumerate() {
            acc += lane[i + q] * tap;
        }
        y[i] = acc;
    }
}

/// Accumulates `y[m] += sum_q taps[q] * lane[m + q]` using compile-time wasm32 SIMD128 (16 outputs per block).
#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
unsafe fn fir_phase_accum_wasm_simd128(lane: &[f32], taps: &[f32], y: &mut [f32]) {
    use core::arch::wasm32::*;

    let n_out = y.len();
    if n_out == 0 || taps.is_empty() {
        return;
    }
    assert!(
        lane.len() >= n_out + taps.len() - 1,
        "fir_phase_accum_wasm_simd128 lane buffer too small"
    );
    let l_ptr = lane.as_ptr();
    let y_ptr = y.as_mut_ptr();

    let mut m = 0usize;
    while m + 16 <= n_out {
        let mut a0 = v128_load(y_ptr.add(m) as *const v128);
        let mut a1 = v128_load(y_ptr.add(m + 4) as *const v128);
        let mut a2 = v128_load(y_ptr.add(m + 8) as *const v128);
        let mut a3 = v128_load(y_ptr.add(m + 12) as *const v128);
        for (q, &tap) in taps.iter().enumerate() {
            let tv = f32x4_splat(tap);
            let base = m + q;
            a0 = f32x4_add(a0, f32x4_mul(v128_load(l_ptr.add(base) as *const v128), tv));
            a1 = f32x4_add(a1, f32x4_mul(v128_load(l_ptr.add(base + 4) as *const v128), tv));
            a2 = f32x4_add(a2, f32x4_mul(v128_load(l_ptr.add(base + 8) as *const v128), tv));
            a3 = f32x4_add(a3, f32x4_mul(v128_load(l_ptr.add(base + 12) as *const v128), tv));
        }
        v128_store(y_ptr.add(m) as *mut v128, a0);
        v128_store(y_ptr.add(m + 4) as *mut v128, a1);
        v128_store(y_ptr.add(m + 8) as *mut v128, a2);
        v128_store(y_ptr.add(m + 12) as *mut v128, a3);
        m += 16;
    }
    while m + 4 <= n_out {
        let mut a0 = v128_load(y_ptr.add(m) as *const v128);
        for (q, &tap) in taps.iter().enumerate() {
            let tv = f32x4_splat(tap);
            a0 = f32x4_add(a0, f32x4_mul(v128_load(l_ptr.add(m + q) as *const v128), tv));
        }
        v128_store(y_ptr.add(m) as *mut v128, a0);
        m += 4;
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
    #[cfg(target_arch = "aarch64")]
    let use_neon = crate::fft::cpu_has_neon();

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
        #[cfg(target_arch = "aarch64")]
        if use_neon {
            // SAFETY: guarded by runtime CPU feature detection (`neon`).
            unsafe {
                fir_phase_accum_neon(&lane, taps, &mut y_dec);
            }
            continue;
        }
        #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
        {
            // SAFETY: compile-time `target_feature = "simd128"` active.
            unsafe {
                fir_phase_accum_wasm_simd128(&lane, taps, &mut y_dec);
            }
            continue;
        }
        #[allow(unreachable_code)]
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

#[inline]
pub(crate) fn diff_energy_f64(sig: &[f32]) -> f64 {
    if sig.len() < 2 {
        return 0.0;
    }
    let mut e = 0.0_f64;
    for i in 0..sig.len() - 1 {
        let d = (sig[i + 1] - sig[i]) as f64;
        e += d * d;
    }
    e
}

#[inline]
pub(crate) fn dot_self_f64(sig: &[f32]) -> f64 {
    let mut s = 0.0_f64;
    for &v in sig {
        let vf = v as f64;
        s += vf * vf;
    }
    s
}

/// Symmetric deterministic total ordering across two equal-role channels.
/// Higher `(diff_energy, dot_self)` orders `Greater`; exact ties (including
/// antiphase `b == -a`) break on the first differing sample bit pattern.
pub(crate) fn canonical_channel_order(a: &[f32], b: &[f32]) -> std::cmp::Ordering {
    diff_energy_f64(a)
        .total_cmp(&diff_energy_f64(b))
        .then_with(|| dot_self_f64(a).total_cmp(&dot_self_f64(b)))
        .then_with(|| {
            for (va, vb) in a.iter().zip(b.iter()) {
                let ba = va.to_bits();
                let bb = vb.to_bits();
                if ba != bb {
                    return ba.cmp(&bb);
                }
            }
            a.len().cmp(&b.len())
        })
}

/// Extracts Mid mono (with canonical anti-phase Side fallback) from one interleaved `SelectedBlock`.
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
            let mut ch_a = Vec::with_capacity(nf);
            let mut ch_b = Vec::with_capacity(nf);
            for f in blk.audio.chunks_exact(n_ch) {
                ch_a.push(f[c0]);
                ch_b.push(f[c1]);
            }
            let (primary, secondary) =
                if canonical_channel_order(&ch_a, &ch_b) == std::cmp::Ordering::Less {
                    (&ch_b, &ch_a)
                } else {
                    (&ch_a, &ch_b)
                };
            for i in 0..nf {
                mid[i] = 0.5_f32 * (primary[i] - secondary[i]);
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
        for &target in &[48000u32, 44100u32] {
            if sr.is_multiple_of(target) {
                let factor = (sr / target) as usize;
                if matches!(factor, 2..=4)
                    && (sr as u64) == (target as u64).saturating_mul(factor as u64)
                {
                    return Some((decimate_int_f32(&sig, factor, true), target));
                }
            }
        }
        return None;
    }
    Some((sig, sr))
}

#[inline]
pub(crate) fn dot_f32(a: &[f32], b: &[f32]) -> f32 {
    let n = a.len().min(b.len());
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    if n >= 8 && crate::fft::cpu_has_avx2_fma() {
        // SAFETY: `n <= min(a.len(), b.len())` and runtime `avx2` + `fma` verified.
        return unsafe { dot_f32_avx2(&a[..n], &b[..n]) };
    }
    #[cfg(target_arch = "aarch64")]
    if n >= 4 && crate::fft::cpu_has_neon() {
        // SAFETY: `n <= min(a.len(), b.len())` and runtime `neon` verified.
        return unsafe { dot_f32_neon(&a[..n], &b[..n]) };
    }
    #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
    if n >= 4 {
        // SAFETY: `n <= min(a.len(), b.len())` and `simd128` active.
        return unsafe { dot_f32_wasm_simd128(&a[..n], &b[..n]) };
    }
    dot_f32_scalar(&a[..n], &b[..n])
}

#[inline]
fn dot_f32_scalar(a: &[f32], b: &[f32]) -> f32 {
    let mut s = 0.0_f32;
    for i in 0..a.len().min(b.len()) {
        s += a[i] * b[i];
    }
    s
}

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
#[target_feature(enable = "avx2", enable = "fma")]
unsafe fn dot_f32_avx2(a: &[f32], b: &[f32]) -> f32 {
    #[cfg(target_arch = "x86")]
    use std::arch::x86::*;
    #[cfg(target_arch = "x86_64")]
    use std::arch::x86_64::*;

    let n = a.len().min(b.len());
    let ap = a.as_ptr();
    let bp = b.as_ptr();
    let mut acc0 = _mm256_setzero_ps();
    let mut acc1 = _mm256_setzero_ps();
    let mut i = 0usize;
    while i + 16 <= n {
        acc0 = _mm256_fmadd_ps(_mm256_loadu_ps(ap.add(i)), _mm256_loadu_ps(bp.add(i)), acc0);
        acc1 = _mm256_fmadd_ps(
            _mm256_loadu_ps(ap.add(i + 8)),
            _mm256_loadu_ps(bp.add(i + 8)),
            acc1,
        );
        i += 16;
    }
    acc0 = _mm256_add_ps(acc0, acc1);
    while i + 8 <= n {
        acc0 = _mm256_fmadd_ps(_mm256_loadu_ps(ap.add(i)), _mm256_loadu_ps(bp.add(i)), acc0);
        i += 8;
    }
    let mut tmp = [0.0_f32; 8];
    _mm256_storeu_ps(tmp.as_mut_ptr(), acc0);
    let mut sum = tmp[0] + tmp[1] + tmp[2] + tmp[3] + tmp[4] + tmp[5] + tmp[6] + tmp[7];
    while i < n {
        sum += *ap.add(i) * *bp.add(i);
        i += 1;
    }
    sum
}

#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "neon")]
unsafe fn dot_f32_neon(a: &[f32], b: &[f32]) -> f32 {
    use std::arch::aarch64::*;
    let n = a.len().min(b.len());
    let ap = a.as_ptr();
    let bp = b.as_ptr();
    let mut acc0 = vdupq_n_f32(0.0_f32);
    let mut acc1 = vdupq_n_f32(0.0_f32);
    let mut i = 0usize;
    while i + 8 <= n {
        acc0 = vfmaq_f32(acc0, vld1q_f32(ap.add(i)), vld1q_f32(bp.add(i)));
        acc1 = vfmaq_f32(acc1, vld1q_f32(ap.add(i + 4)), vld1q_f32(bp.add(i + 4)));
        i += 8;
    }
    acc0 = vaddq_f32(acc0, acc1);
    while i + 4 <= n {
        acc0 = vfmaq_f32(acc0, vld1q_f32(ap.add(i)), vld1q_f32(bp.add(i)));
        i += 4;
    }
    let mut sum = vaddvq_f32(acc0);
    while i < n {
        sum += *ap.add(i) * *bp.add(i);
        i += 1;
    }
    sum
}

#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
unsafe fn dot_f32_wasm_simd128(a: &[f32], b: &[f32]) -> f32 {
    use core::arch::wasm32::*;
    let n = a.len().min(b.len());
    let ap = a.as_ptr();
    let bp = b.as_ptr();
    let mut acc0 = f32x4_splat(0.0_f32);
    let mut acc1 = f32x4_splat(0.0_f32);
    let mut i = 0usize;
    while i + 8 <= n {
        acc0 = f32x4_add(
            acc0,
            f32x4_mul(
                v128_load(ap.add(i) as *const v128),
                v128_load(bp.add(i) as *const v128),
            ),
        );
        acc1 = f32x4_add(
            acc1,
            f32x4_mul(
                v128_load(ap.add(i + 4) as *const v128),
                v128_load(bp.add(i + 4) as *const v128),
            ),
        );
        i += 8;
    }
    acc0 = f32x4_add(acc0, acc1);
    while i + 4 <= n {
        acc0 = f32x4_add(
            acc0,
            f32x4_mul(
                v128_load(ap.add(i) as *const v128),
                v128_load(bp.add(i) as *const v128),
            ),
        );
        i += 4;
    }
    let mut sum = f32x4_extract_lane::<0>(acc0)
        + f32x4_extract_lane::<1>(acc0)
        + f32x4_extract_lane::<2>(acc0)
        + f32x4_extract_lane::<3>(acc0);
    while i < n {
        sum += *ap.add(i) * *bp.add(i);
        i += 1;
    }
    sum
}

/// Asymmetric edge-padded moving average (`pad=(w/2, w/2+1)`, `cs[w:] - cs[:-w]`)
/// returning a flat column-major `[bin * n_frames + frame]` buffer.
fn subtract_asym_moving_avg_and_normalize_flat(
    p_db_flat: &[f32],
    n_frames: usize,
    k_max: usize,
    w_bins: usize,
) -> Vec<f32> {
    let pad_lo = w_bins / 2;
    let inv_w = 1.0_f32 / (w_bins as f32);

    let mut resid = vec![0.0_f32; n_frames * k_max];
    let mut padded = vec![0.0_f32; k_max + w_bins];
    let mut cs = vec![0.0_f32; k_max + w_bins];

    for f in 0..n_frames {
        let row = &p_db_flat[f * k_max..(f + 1) * k_max];
        let r_dst = &mut resid[f * k_max..(f + 1) * k_max];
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
        let mut row_mean = 0.0_f32;
        for k in 0..k_max {
            let smooth = (cs[k + w_bins] - cs[k]) * inv_w;
            let r = row[k] - smooth;
            r_dst[k] = r;
            row_mean += r;
        }
        row_mean /= k_max as f32;
        for k in 0..k_max {
            r_dst[k] -= row_mean;
        }
    }

    // Subtract per-bin mean across frames and divide by L2 norm + 1e-9; return flat column-major [bin][frame].
    let mut cols = vec![0.0_f32; k_max * n_frames];
    let inv_nf = 1.0_f32 / (n_frames as f32);
    for k in 0..k_max {
        let mut col_mean = 0.0_f32;
        for f in 0..n_frames {
            col_mean += resid[f * k_max + k];
        }
        col_mean *= inv_nf;
        let mut norm_sq = 0.0_f32;
        let col_dst = &mut cols[k * n_frames..(k + 1) * n_frames];
        for f in 0..n_frames {
            let v = resid[f * k_max + k] - col_mean;
            col_dst[f] = v;
            norm_sq += v * v;
        }
        let inv_norm = 1.0_f32 / (norm_sq.sqrt() + 1e-9_f32);
        for f in 0..n_frames {
            col_dst[f] *= inv_norm;
        }
    }
    cols
}

#[cfg(feature = "lab-telemetry")]
#[derive(Debug, Clone, Copy)]
pub(crate) struct SbrLabTelemetry {
    pub skipped: bool,
    pub state: &'static str,
    pub skip_reason: Option<&'static str>,
    pub raw_corr: Option<f64>,
    pub raw_z: Option<f64>,
    pub suppressed_by_ceiling: bool,
    pub non_finite_count: u64,
}

#[cfg(feature = "lab-telemetry")]
impl Default for SbrLabTelemetry {
    fn default() -> Self {
        Self {
            skipped: true,
            state: "not_run",
            skip_reason: None,
            raw_corr: None,
            raw_z: None,
            suppressed_by_ceiling: false,
            non_finite_count: 0,
        }
    }
}

#[cfg(feature = "lab-telemetry")]
#[derive(Debug, Clone, Copy)]
pub(crate) struct VocoderLabTelemetry {
    pub skipped: bool,
    pub state: &'static str,
    pub skip_reason: Option<&'static str>,
    pub raw_ph_diff: Option<f64>,
    pub masked_ph_diff: Option<f64>,
    pub hf_active_ratio: Option<f64>,
    pub hf_active_mask_triggered: bool,
    pub raw_hf_comb_z: Option<f64>,
    pub raw_hf_comb_spacing_hz: Option<f64>,
    pub raw_comb_diff: Option<f64>,
    pub raw_cb_diff: Option<f64>,
    pub encodec_1200_evaluated: bool,
    pub encodec_1200_raw_z: Option<f64>,
    pub encodec_1200_detected_raw: bool,
    pub encodec_1200_promoted: bool,
    pub encodec_1200_peak_db: Option<f64>,
    pub encodec_1200_prominence_db: Option<f64>,
    pub encodec_1200_upper_prominence_db: Option<f64>,
    pub encodec_1200_dom_ok: Option<bool>,
    pub encodec_1200_dom_ratio: Option<f64>,
    pub encodec_1200_h3: Option<u64>,
    pub encodec_1200_hu: Option<u64>,
    pub second_block_attempted: bool,
    pub second_block_outcome: &'static str,
    pub second_block_raw_ph_diff: Option<f64>,
    pub second_block_raw_hf_comb_z: Option<f64>,
    pub second_block_encodec_z: Option<f64>,
    pub non_finite_count: u64,
}

#[cfg(feature = "lab-telemetry")]
impl Default for VocoderLabTelemetry {
    fn default() -> Self {
        Self {
            skipped: true,
            state: "not_run",
            skip_reason: None,
            raw_ph_diff: None,
            masked_ph_diff: None,
            hf_active_ratio: None,
            hf_active_mask_triggered: false,
            raw_hf_comb_z: None,
            raw_hf_comb_spacing_hz: None,
            raw_comb_diff: None,
            raw_cb_diff: None,
            encodec_1200_evaluated: false,
            encodec_1200_raw_z: None,
            encodec_1200_detected_raw: false,
            encodec_1200_promoted: false,
            encodec_1200_peak_db: None,
            encodec_1200_prominence_db: None,
            encodec_1200_upper_prominence_db: None,
            encodec_1200_dom_ok: None,
            encodec_1200_dom_ratio: None,
            encodec_1200_h3: None,
            encodec_1200_hu: None,
            second_block_attempted: false,
            second_block_outcome: "not_attempted",
            second_block_raw_ph_diff: None,
            second_block_raw_hf_comb_z: None,
            second_block_encodec_z: None,
            non_finite_count: 0,
        }
    }
}

#[cfg(feature = "lab-telemetry")]
#[derive(Debug, Clone, Copy)]
pub(crate) struct FoldingLabTelemetry {
    pub skipped: bool,
    pub state: &'static str,
    pub skip_reason: Option<&'static str>,
    pub raw_corr: Option<f64>,
    pub raw_z: Option<f64>,
    pub raw_pivot_hz: Option<f64>,
    pub eligible_blocks: Option<u64>,
    pub extra_blocks_attempted: Option<u64>,
    pub positive_blocks: Option<u64>,
    pub consistent_hits: Option<u64>,
    pub persistence_passed: Option<bool>,
    pub non_finite_count: u64,
}

#[cfg(feature = "lab-telemetry")]
impl Default for FoldingLabTelemetry {
    fn default() -> Self {
        Self {
            skipped: true,
            state: "not_run",
            skip_reason: None,
            raw_corr: None,
            raw_z: None,
            raw_pivot_hz: None,
            eligible_blocks: None,
            extra_blocks_attempted: None,
            positive_blocks: None,
            consistent_hits: None,
            persistence_passed: None,
            non_finite_count: 0,
        }
    }
}

#[cfg(feature = "lab-telemetry")]
#[inline]
fn sbr_skip(state: &'static str, reason: &'static str) -> SbrLabTelemetry {
    SbrLabTelemetry {
        skipped: true,
        state,
        skip_reason: Some(reason),
        ..Default::default()
    }
}

#[cfg(feature = "lab-telemetry")]
#[inline]
fn voc_skip(state: &'static str, reason: &'static str) -> VocoderLabTelemetry {
    VocoderLabTelemetry {
        skipped: true,
        state,
        skip_reason: Some(reason),
        ..Default::default()
    }
}

#[cfg(feature = "lab-telemetry")]
#[inline]
fn fold_skip(state: &'static str, reason: &'static str) -> FoldingLabTelemetry {
    FoldingLabTelemetry {
        skipped: true,
        state,
        skip_reason: Some(reason),
        ..Default::default()
    }
}

#[cfg(not(feature = "lab-telemetry"))]
type SbrLabOut = ();
#[cfg(feature = "lab-telemetry")]
type SbrLabOut = SbrLabTelemetry;

#[cfg(not(feature = "lab-telemetry"))]
type VocoderLabOut = ();
#[cfg(feature = "lab-telemetry")]
type VocoderLabOut = VocoderLabTelemetry;

#[cfg(not(feature = "lab-telemetry"))]
type FoldingLabOut = ();
#[cfg(feature = "lab-telemetry")]
type FoldingLabOut = FoldingLabTelemetry;

// ─── PILLAR 2: SEAMLESS HE-AAC SBR QMF REPLICATION ──────────────────────────

pub fn detect_sbr_qmf_replication(blocks: &[Vec<f32>], sr: u32) -> Map<String, Value> {
    detect_sbr_qmf_replication_impl(blocks, sr).0
}

fn detect_sbr_qmf_replication_impl(blocks: &[Vec<f32>], sr: u32) -> (Map<String, Value>, SbrLabOut) {
    let mut neutral = Map::new();
    neutral.insert("sbr_qmf_detectado".into(), json!(false));
    neutral.insert("sbr_qmf_correlacion".into(), json!(0.0));
    neutral.insert("sbr_qmf_z".into(), json!(0.0));

    if sr < 32000 {
        #[cfg(feature = "lab-telemetry")]
        return (neutral, sbr_skip("not_run", "low_sample_rate"));
        #[cfg(not(feature = "lab-telemetry"))]
        return (neutral, ());
    }
    let total_samples: usize = blocks.iter().map(|b| b.len()).sum();
    if total_samples < (sr as usize) {
        #[cfg(feature = "lab-telemetry")]
        return (neutral, sbr_skip("insufficient_data", "short_signal"));
        #[cfg(not(feature = "lab-telemetry"))]
        return (neutral, ());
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
        #[cfg(feature = "lab-telemetry")]
        return (neutral, sbr_skip("insufficient_data", "insufficient_frames"));
        #[cfg(not(feature = "lab-telemetry"))]
        return (neutral, ());
    }
    if frame_refs.len() > 160 {
        let stride = (frame_refs.len() / 160).max(1);
        frame_refs = frame_refs.into_iter().step_by(stride).take(160).collect();
    }

    let df = (sr as f64) / (n_fft as f64);
    let n_bins = n_fft / 2 + 1;
    let k_max = n_bins.min((20200.0 / df) as usize);

    let plan = cached_rfft_plan(n_fft);
    let mut fft_in = vec![0.0_f32; n_fft];
    let mut fft_out = vec![Complex32::default(); n_bins];
    let mut scratch = plan.make_scratch();

    let n_raw = frame_refs.len();
    let mut all_p_db = vec![0.0_f32; n_raw * k_max];
    let mut frame_e = Vec::with_capacity(n_raw);
    let k_fe_lo = (1000.0 / df) as usize;
    let k_fe_hi = (9000.0 / df) as usize;

    for (f_idx, &(b_idx, start)) in frame_refs.iter().enumerate() {
        let seg = &blocks[b_idx][start..start + n_fft];
        for k in 0..n_fft {
            fft_in[k] = seg[k] * win[k];
        }
        plan.process(&fft_in, &mut fft_out, &mut scratch);
        let row = &mut all_p_db[f_idx * k_max..(f_idx + 1) * k_max];
        for k in 0..k_max {
            let c = fft_out[k];
            let p = c.re * c.re + c.im * c.im + 1e-24_f32;
            row[k] = 10.0_f32 * p.log10();
        }
        let fe: f32 = row[k_fe_lo..k_fe_hi].iter().copied().sum::<f32>()
            / ((k_fe_hi - k_fe_lo).max(1) as f32);
        frame_e.push(fe);
    }

    let max_fe = frame_e.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    let mut n_active = 0usize;
    for (f_idx, &fe) in frame_e.iter().enumerate() {
        if fe > (max_fe - 35.0_f32) {
            if n_active != f_idx {
                all_p_db.copy_within(f_idx * k_max..(f_idx + 1) * k_max, n_active * k_max);
            }
            n_active += 1;
        }
    }
    if n_active < 20 {
        #[cfg(feature = "lab-telemetry")]
        return (neutral, sbr_skip("insufficient_data", "insufficient_active_frames"));
        #[cfg(not(feature = "lab-telemetry"))]
        return (neutral, ());
    }
    let active_flat = &all_p_db[..n_active * k_max];

    let k_115 = (11500.0 / df) as usize;
    let k_185 = k_max.min((18500.0 / df) as usize);
    let k_40 = (4000.0 / df) as usize;
    let k_100 = (10000.0 / df) as usize;
    if k_185 <= k_115 + 32 {
        #[cfg(feature = "lab-telemetry")]
        return (neutral, sbr_skip("insufficient_data", "insufficient_shift_range"));
        #[cfg(not(feature = "lab-telemetry"))]
        return (neutral, ());
    }

    let mean_band = |k0: usize, k1: usize| -> f64 {
        let mut s = 0.0_f64;
        for f in 0..n_active {
            let row = &active_flat[f * k_max..(f + 1) * k_max];
            for k in k0..k1 {
                s += row[k] as f64;
            }
        }
        s / ((n_active * (k1 - k0)) as f64)
    };
    if mean_band(k_115, k_185) < mean_band(k_40, k_100) - 45.0 {
        #[cfg(feature = "lab-telemetry")]
        return (neutral, sbr_skip("insufficient_data", "low_hf_energy"));
        #[cfg(not(feature = "lab-telemetry"))]
        return (neutral, ());
    }

    let w_bins = (((1100.0 / df).round_ties_even() as usize) | 1).max(9);
    let cols = subtract_asym_moving_avg_and_normalize_flat(active_flat, n_active, k_max, w_bins);

    let dk_min = (3500.0 / df) as usize;
    let dk_max = (k_115.saturating_sub(4)).min((9500.0 / df) as usize);
    if dk_max <= dk_min + 8 {
        #[cfg(feature = "lab-telemetry")]
        return (neutral, sbr_skip("insufficient_data", "insufficient_shift_range"));
        #[cfg(not(feature = "lab-telemetry"))]
        return (neutral, ());
    }
    let b_len = k_185 - k_115;
    let patch_bins = b_len.min(((2200.0 / df).round_ties_even() as usize).max(32));
    let inv_patch = 1.0_f32 / (patch_bins as f32);

    let n_shifts = dk_max - dk_min + 1;
    let mut shift_scores = Vec::with_capacity(n_shifts);
    let mut corr_buf = vec![0.0_f32; b_len];

    for dk in dk_min..=dk_max {
        for b in 0..b_len {
            let t_off = (k_115 + b) * n_active;
            let s_off = (k_115 + b - dk) * n_active;
            corr_buf[b] = dot_f32(
                &cols[t_off..t_off + n_active],
                &cols[s_off..s_off + n_active],
            );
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
    #[cfg(feature = "lab-telemetry")]
    let lab = {
        let mut nfc = 0u64;
        let raw_corr = opt_finite(mx, &mut nfc);
        let raw_z = opt_finite(z_sbr, &mut nfc);
        let (state, skip_reason) = if raw_corr.is_none() || raw_z.is_none() {
            ("invalid", Some("non_finite"))
        } else if detected {
            ("positive", None)
        } else {
            ("negative", None)
        };
        SbrLabTelemetry {
            skipped: false,
            state,
            skip_reason,
            raw_corr,
            raw_z,
            suppressed_by_ceiling: false,
            non_finite_count: nfc,
        }
    };
    #[cfg(not(feature = "lab-telemetry"))]
    let lab = ();
    (out, lab)
}

pub(crate) fn probe_sbr_qmf_from_chosen(
    chosen: &[SelectedBlock],
    mc_pair: &[usize],
    sr: u32,
    ceiling_val: i64,
) -> Map<String, Value> {
    probe_sbr_qmf_from_chosen_impl(chosen, mc_pair, sr, ceiling_val).0
}

#[cfg(feature = "lab-telemetry")]
pub(crate) fn probe_sbr_qmf_from_chosen_with_lab(
    chosen: &[SelectedBlock],
    mc_pair: &[usize],
    sr: u32,
    ceiling_val: i64,
) -> (Map<String, Value>, SbrLabTelemetry) {
    probe_sbr_qmf_from_chosen_impl(chosen, mc_pair, sr, ceiling_val)
}

fn probe_sbr_qmf_from_chosen_impl(
    chosen: &[SelectedBlock],
    mc_pair: &[usize],
    sr: u32,
    ceiling_val: i64,
) -> (Map<String, Value>, SbrLabOut) {
    if sr < 32000 {
        #[cfg(feature = "lab-telemetry")]
        return (Map::new(), sbr_skip("not_run", "low_sample_rate"));
        #[cfg(not(feature = "lab-telemetry"))]
        return (Map::new(), ());
    }
    if ceiling_val < 5500 {
        #[cfg(feature = "lab-telemetry")]
        return (Map::new(), sbr_skip("not_run", "low_ceiling"));
        #[cfg(not(feature = "lab-telemetry"))]
        return (Map::new(), ());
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
        #[cfg(feature = "lab-telemetry")]
        return (Map::new(), sbr_skip("insufficient_data", "no_chosen_blocks"));
        #[cfg(not(feature = "lab-telemetry"))]
        return (Map::new(), ());
    }
    #[allow(unused_mut)]
    let (mut res, mut lab) = detect_sbr_qmf_replication_impl(&mid_parts, sr);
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
            #[cfg(feature = "lab-telemetry")]
            {
                lab.suppressed_by_ceiling = true;
                if lab.state != "invalid" {
                    lab.state = "negative";
                    lab.skip_reason = Some("ceiling_14500_guard");
                }
            }
        }
    }
    (res, lab)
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

    let plan = cached_rfft_plan(n_q);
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

#[cfg(feature = "lab-telemetry")]
#[derive(Debug, Clone, Copy)]
struct Encodec1200Details {
    z_val: f64,
    pk_db: f64,
    sh_db: f64,
    sh_u: f64,
    dom_ok: bool,
    dom_ratio: f64,
    h3: usize,
    hu: usize,
}

#[cfg(feature = "lab-telemetry")]
type EncodecDetailsOut = Option<Encodec1200Details>;
#[cfg(not(feature = "lab-telemetry"))]
type EncodecDetailsOut = ();

fn detect_encodec_48k_comb_1200(arr: &[f32], sr: u32) -> (bool, f64) {
    let (det, z, _) = detect_encodec_48k_comb_1200_impl(arr, sr);
    (det, z)
}

fn detect_encodec_48k_comb_1200_impl(arr: &[f32], sr: u32) -> (bool, f64, EncodecDetailsOut) {
    if sr != 48000 || arr.len() < 30720 {
        return (false, 0.0, Default::default());
    }
    let n_w = 15360usize;
    let hop = n_w / 2;
    let n_frames = (arr.len() - n_w) / hop + 1;
    if n_frames < 2 {
        return (false, 0.0, Default::default());
    }
    let win = periodic_hann_f32(n_w);
    let n_bins = n_w / 2 + 1;
    let plan = cached_rfft_plan(n_w);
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
        return (false, 0.0, Default::default());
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
    let dom_denom = max_other.max(0.5);
    let dom_ok = pk_db >= 1.35 * dom_denom;

    let detected = dom_ok
        && ((z_val >= 6.2 && pk_db >= 3.2 && sh_db >= 3.0 && h3 >= 6)
            || (z_val >= 5.8 && sh_u >= 3.4 && hu >= 5 && pk_db >= 2.6));
    #[cfg(feature = "lab-telemetry")]
    let details = Some(Encodec1200Details {
        z_val,
        pk_db,
        sh_db,
        sh_u,
        dom_ok,
        dom_ratio: pk_db / dom_denom,
        h3,
        hu,
    });
    #[cfg(not(feature = "lab-telemetry"))]
    let details = ();
    (detected, z_val, details)
}

pub fn detect_neural_vocoder_artifacts(
    mono: &[f32],
    sr: u32,
    is_stationary: bool,
) -> Map<String, Value> {
    detect_neural_vocoder_artifacts_impl(mono, sr, is_stationary, false).0
}

fn detect_neural_vocoder_artifacts_impl(
    mono: &[f32],
    sr: u32,
    is_stationary: bool,
    collect_lab: bool,
) -> (Map<String, Value>, VocoderLabOut) {
    let mut neutral = Map::new();
    neutral.insert("neural_vocoder_detected".into(), json!(false));
    neutral.insert("vocoder_phase_coh_diff".into(), json!(0.0));
    neutral.insert("vocoder_hf_comb_z".into(), json!(0.0));
    neutral.insert("vocoder_comb_spacing_hz".into(), json!(0.0));

    if !(41000..=48000).contains(&sr) {
        #[cfg(feature = "lab-telemetry")]
        return (neutral, voc_skip("not_run", "low_sample_rate"));
        #[cfg(not(feature = "lab-telemetry"))]
        return (neutral, ());
    }
    if mono.len() < 32768 || std_ddof0_f32(mono) < 1e-4 {
        #[cfg(feature = "lab-telemetry")]
        return (neutral, voc_skip("insufficient_data", "short_or_silent"));
        #[cfg(not(feature = "lab-telemetry"))]
        return (neutral, ());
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
        #[cfg(feature = "lab-telemetry")]
        return (neutral, voc_skip("insufficient_data", "insufficient_frames"));
        #[cfg(not(feature = "lab-telemetry"))]
        return (neutral, ());
    }
    let win_m = periodic_hann_f32(n_m);
    let n_bins_m = n_m / 2 + 1;
    let plan_m = cached_rfft_plan(n_m);
    let mut scratch_m = plan_m.make_scratch();
    let mut in_m = vec![0.0_f32; n_m];
    let mut out_m = vec![Complex32::default(); n_bins_m];

    // Bin-major flat contiguous buffers `[b * n_frames_m + f]` so band coherence
    // scans across `f = 0..n_tri` run unit-stride in L1 cache with 2 total allocations.
    let mut mag_m = vec![0.0_f32; n_bins_m * n_frames_m];
    let mut unit_m = vec![Complex32::default(); n_bins_m * n_frames_m];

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
            let idx = b * n_frames_m + f;
            mag_m[idx] = mag;
            unit_m[idx] = Complex32::new(c.re / denom, c.im / denom);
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
        for b in b0..b1 {
            let m_row = &mag_m[b * n_frames_m..(b + 1) * n_frames_m];
            for f in 0..n_tri {
                let w = m_row[f].min(m_row[f + 1]).min(m_row[f + 2]);
                if w > max_wb {
                    max_wb = w;
                }
            }
        }
        let fl = ((max_wb as f64) * 1e-3).max(1e-7) as f32;
        let mut active_bins = 0usize;
        let mut cb_sum = 0.0_f64;
        for b in b0..b1 {
            let m_row = &mag_m[b * n_frames_m..(b + 1) * n_frames_m];
            let u_row = &unit_m[b * n_frames_m..(b + 1) * n_frames_m];
            let mut ws = 0.0_f64;
            let mut sum_re = 0.0_f64;
            let mut sum_im = 0.0_f64;
            for f in 0..n_tri {
                let w = m_row[f].min(m_row[f + 1]).min(m_row[f + 2]);
                if w > fl {
                    let u0 = u_row[f];
                    let u1c = u_row[f + 1].conj();
                    let u2 = u_row[f + 2];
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
    let plan_w = cached_rfft_plan(n_psd);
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
    #[cfg(feature = "lab-telemetry")]
    let raw_hf_cz_pre_encodec = hf_cz;
    #[cfg(feature = "lab-telemetry")]
    let raw_hf_hz_pre_encodec = hf_hz;

    let mut detected = (ph_diff >= 0.12 && hf_cz >= 11.5 && comb_diff >= 4.5)
        || (ph_diff >= 0.20 && hf_cz >= 8.5 && cb_diff >= 9.5);

    #[cfg(feature = "lab-telemetry")]
    let mut encodec_details: Option<Encodec1200Details> = None;
    #[cfg(feature = "lab-telemetry")]
    let mut encodec_detected_raw = false;
    #[cfg(feature = "lab-telemetry")]
    let mut encodec_promoted = false;
    if collect_lab {
        #[cfg(feature = "lab-telemetry")]
        if sr == 48000 {
            let (enc_det, enc_z, det_info) = detect_encodec_48k_comb_1200_impl(arr, sr);
            encodec_details = det_info;
            encodec_detected_raw = enc_det;
            if !detected && !is_stationary && enc_det {
                detected = true;
                encodec_promoted = true;
                hf_cz = hf_cz.max(enc_z);
                hf_hz = 1200.0;
            }
        }
    } else if !detected && sr == 48000 && !is_stationary {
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
    #[cfg(feature = "lab-telemetry")]
    let lab = {
        let mut nfc = 0u64;
        let raw_ph_diff = opt_finite(ph_hf - ph_mid, &mut nfc);
        let masked_ph_diff = opt_finite(ph_diff, &mut nfc);
        let hf_active_ratio = opt_finite(hf_act_r, &mut nfc);
        let raw_hf_comb_z = opt_finite(raw_hf_cz_pre_encodec, &mut nfc);
        let raw_hf_comb_spacing_hz = opt_finite(raw_hf_hz_pre_encodec, &mut nfc);
        let raw_comb_diff = opt_finite(comb_diff, &mut nfc);
        let raw_cb_diff = opt_finite(cb_diff, &mut nfc);

        let (
            encodec_1200_evaluated,
            encodec_1200_raw_z,
            encodec_1200_peak_db,
            encodec_1200_prominence_db,
            encodec_1200_upper_prominence_db,
            encodec_1200_dom_ok,
            encodec_1200_dom_ratio,
            encodec_1200_h3,
            encodec_1200_hu,
        ) = if let Some(ed) = encodec_details {
            (
                true,
                opt_finite(ed.z_val, &mut nfc),
                opt_finite(ed.pk_db, &mut nfc),
                opt_finite(ed.sh_db, &mut nfc),
                opt_finite(ed.sh_u, &mut nfc),
                Some(ed.dom_ok),
                opt_finite(ed.dom_ratio, &mut nfc),
                Some(ed.h3 as u64),
                Some(ed.hu as u64),
            )
        } else {
            (false, None, None, None, None, None, None, None, None)
        };

        let any_invalid = raw_ph_diff.is_none()
            || masked_ph_diff.is_none()
            || hf_active_ratio.is_none()
            || raw_hf_comb_z.is_none()
            || raw_hf_comb_spacing_hz.is_none()
            || raw_comb_diff.is_none()
            || raw_cb_diff.is_none()
            || (encodec_1200_evaluated
                && (encodec_1200_raw_z.is_none()
                    || encodec_1200_peak_db.is_none()
                    || encodec_1200_prominence_db.is_none()
                    || encodec_1200_upper_prominence_db.is_none()
                    || encodec_1200_dom_ratio.is_none()));
        let (state, skip_reason) = if any_invalid {
            ("invalid", Some("non_finite"))
        } else if detected {
            ("positive", None)
        } else {
            ("negative", None)
        };
        VocoderLabTelemetry {
            skipped: false,
            state,
            skip_reason,
            raw_ph_diff,
            masked_ph_diff,
            hf_active_ratio,
            hf_active_mask_triggered: hf_act_r < 0.35,
            raw_hf_comb_z,
            raw_hf_comb_spacing_hz,
            raw_comb_diff,
            raw_cb_diff,
            encodec_1200_evaluated,
            encodec_1200_raw_z,
            encodec_1200_detected_raw: encodec_detected_raw,
            encodec_1200_promoted: encodec_promoted,
            encodec_1200_peak_db,
            encodec_1200_prominence_db,
            encodec_1200_upper_prominence_db,
            encodec_1200_dom_ok,
            encodec_1200_dom_ratio,
            encodec_1200_h3,
            encodec_1200_hu,
            second_block_attempted: false,
            second_block_outcome: "not_attempted",
            second_block_raw_ph_diff: None,
            second_block_raw_hf_comb_z: None,
            second_block_encodec_z: None,
            non_finite_count: nfc,
        }
    };
    #[cfg(not(feature = "lab-telemetry"))]
    let lab = ();
    (out, lab)
}

pub(crate) fn probe_neural_vocoder_from_chosen(
    chosen: &[SelectedBlock],
    mc_pair: &[usize],
    sr: u32,
    is_dsd: bool,
    is_stationary: bool,
) -> Map<String, Value> {
    probe_neural_vocoder_from_chosen_impl(chosen, mc_pair, sr, is_dsd, is_stationary, false).0
}

#[cfg(feature = "lab-telemetry")]
pub(crate) fn probe_neural_vocoder_from_chosen_with_lab(
    chosen: &[SelectedBlock],
    mc_pair: &[usize],
    sr: u32,
    is_dsd: bool,
    is_stationary: bool,
) -> (Map<String, Value>, VocoderLabTelemetry) {
    probe_neural_vocoder_from_chosen_impl(chosen, mc_pair, sr, is_dsd, is_stationary, true)
}

fn probe_neural_vocoder_from_chosen_impl(
    chosen: &[SelectedBlock],
    mc_pair: &[usize],
    sr: u32,
    is_dsd: bool,
    is_stationary: bool,
    collect_lab: bool,
) -> (Map<String, Value>, VocoderLabOut) {
    let mut neutral = Map::new();
    neutral.insert("neural_vocoder_detected".into(), json!(false));
    neutral.insert("vocoder_phase_coh_diff".into(), json!(0.0));
    neutral.insert("vocoder_hf_comb_z".into(), json!(0.0));
    neutral.insert("vocoder_comb_spacing_hz".into(), json!(0.0));

    if is_dsd {
        #[cfg(feature = "lab-telemetry")]
        return (neutral, voc_skip("not_run", "dsd_transfer"));
        #[cfg(not(feature = "lab-telemetry"))]
        return (neutral, ());
    }
    if sr < 41000 {
        #[cfg(feature = "lab-telemetry")]
        return (neutral, voc_skip("not_run", "low_sample_rate"));
        #[cfg(not(feature = "lab-telemetry"))]
        return (neutral, ());
    }
    if chosen.is_empty() {
        #[cfg(feature = "lab-telemetry")]
        return (neutral, voc_skip("insufficient_data", "no_chosen_blocks"));
        #[cfg(not(feature = "lab-telemetry"))]
        return (neutral, ());
    }
    let mut ranked: Vec<&SelectedBlock> = chosen.iter().collect();
    ranked.sort_by(|a, b| {
        let ka = a.n_frames() >= 32768;
        let kb = b.n_frames() >= 32768;
        kb.cmp(&ka).then_with(|| b.e_diff.total_cmp(&a.e_diff))
    });

    let Some((sig0, eff_sr0)) = extract_mid_and_decimate_for_probe(ranked[0], mc_pair, sr) else {
        #[cfg(feature = "lab-telemetry")]
        return (neutral, voc_skip("insufficient_data", "decimate_failed"));
        #[cfg(not(feature = "lab-telemetry"))]
        return (neutral, ());
    };
    #[allow(unused_mut)]
    let (res0, mut lab0) =
        detect_neural_vocoder_artifacts_impl(&sig0, eff_sr0, is_stationary, collect_lab);
    if res0
        .get("neural_vocoder_detected")
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
    {
        return (res0, lab0);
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
            #[allow(unused_mut)]
            let (res1, mut lab1) =
                detect_neural_vocoder_artifacts_impl(&sig1, eff_sr1, is_stationary, collect_lab);
            if res1
                .get("neural_vocoder_detected")
                .and_then(|v| v.as_bool())
                .unwrap_or(false)
            {
                #[cfg(feature = "lab-telemetry")]
                {
                    lab1.second_block_attempted = true;
                    lab1.second_block_outcome = "positive";
                    lab1.second_block_raw_ph_diff = lab1.raw_ph_diff;
                    lab1.second_block_raw_hf_comb_z = lab1.raw_hf_comb_z;
                    lab1.second_block_encodec_z = lab1.encodec_1200_raw_z;
                    lab1.non_finite_count += lab0.non_finite_count;
                }
                return (res1, lab1);
            }
            #[cfg(feature = "lab-telemetry")]
            {
                lab0.second_block_attempted = true;
                lab0.second_block_outcome = "negative";
                lab0.second_block_raw_ph_diff = lab1.raw_ph_diff;
                lab0.second_block_raw_hf_comb_z = lab1.raw_hf_comb_z;
                lab0.second_block_encodec_z = lab1.encodec_1200_raw_z;
                lab0.non_finite_count += lab1.non_finite_count;
            }
        } else {
            #[cfg(feature = "lab-telemetry")]
            {
                lab0.second_block_attempted = true;
                lab0.second_block_outcome = "decimate_failed";
            }
        }
    }
    (res0, lab0)
}

// ─── PILLAR 4: 2D SPECTRAL FOLDING / TIME-DOMAIN AI BWE ──────────────────────

pub fn detect_spectral_folding_2d(mono: &[f32], sr: u32) -> Map<String, Value> {
    detect_spectral_folding_2d_impl(mono, sr).0
}

fn detect_spectral_folding_2d_impl(mono: &[f32], sr: u32) -> (Map<String, Value>, FoldingLabOut) {
    let mut neutral = Map::new();
    neutral.insert("spectral_folding_detected".into(), json!(false));
    neutral.insert("spectral_folding_corr".into(), json!(0.0));
    neutral.insert("spectral_folding_z".into(), json!(0.0));
    neutral.insert("spectral_folding_pivot_hz".into(), json!(0.0));

    if !(41000..=48000).contains(&sr) {
        #[cfg(feature = "lab-telemetry")]
        return (neutral, fold_skip("not_run", "low_sample_rate"));
        #[cfg(not(feature = "lab-telemetry"))]
        return (neutral, ());
    }
    let n_fft = 2048usize;
    let hop = 1024usize;
    if mono.len() < n_fft * 14 || std_ddof0_f32(mono) < 1e-4 {
        #[cfg(feature = "lab-telemetry")]
        return (neutral, fold_skip("insufficient_data", "short_or_silent"));
        #[cfg(not(feature = "lab-telemetry"))]
        return (neutral, ());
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

    let plan = cached_rfft_plan(n_fft);
    let mut scratch = plan.make_scratch();
    let mut fft_in = vec![0.0_f32; n_fft];
    let mut fft_out = vec![Complex32::default(); n_bins];

    let k_fe_lo = (1000.0 / df) as usize;
    let k_fe_hi = (7500.0 / df) as usize;
    let n_raw = frame_starts.len();
    let mut all_p_db = vec![0.0_f32; n_raw * k_max];
    let mut frame_e = Vec::with_capacity(n_raw);

    for (f_idx, &s0) in frame_starts.iter().enumerate() {
        for k in 0..n_fft {
            fft_in[k] = mono[s0 + k] * win[k];
        }
        plan.process(&fft_in, &mut fft_out, &mut scratch);
        let row = &mut all_p_db[f_idx * k_max..(f_idx + 1) * k_max];
        for k in 0..k_max {
            let c = fft_out[k];
            let p = c.re * c.re + c.im * c.im + 1e-24_f32;
            row[k] = 10.0_f32 * p.log10();
        }
        let fe: f32 = row[k_fe_lo..k_fe_hi].iter().copied().sum::<f32>()
            / ((k_fe_hi - k_fe_lo).max(1) as f32);
        frame_e.push(fe);
    }

    let max_fe = frame_e.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    let mut n_active = 0usize;
    for (f_idx, &fe) in frame_e.iter().enumerate() {
        if fe > (max_fe - 35.0_f32) {
            if n_active != f_idx {
                all_p_db.copy_within(f_idx * k_max..(f_idx + 1) * k_max, n_active * k_max);
            }
            n_active += 1;
        }
    }
    if n_active < 20 {
        #[cfg(feature = "lab-telemetry")]
        return (neutral, fold_skip("insufficient_data", "insufficient_active_frames"));
        #[cfg(not(feature = "lab-telemetry"))]
        return (neutral, ());
    }
    let active_flat = &all_p_db[..n_active * k_max];

    let k_lo_a = (2500.0 / df) as usize;
    let k_hi_a = (7500.0 / df) as usize;
    let k_lo_u = (8500.0 / df) as usize;
    let k_hi_u = k_max.min((15500.0 / df) as usize);
    if k_hi_u <= k_lo_u + 8 {
        #[cfg(feature = "lab-telemetry")]
        return (neutral, fold_skip("insufficient_data", "insufficient_pivot_range"));
        #[cfg(not(feature = "lab-telemetry"))]
        return (neutral, ());
    }
    let mean_band = |k0: usize, k1: usize| -> f64 {
        let mut s = 0.0_f64;
        for f in 0..n_active {
            let row = &active_flat[f * k_max..(f + 1) * k_max];
            for k in k0..k1 {
                s += row[k] as f64;
            }
        }
        s / ((n_active * (k1 - k0)) as f64)
    };
    if mean_band(k_lo_u, k_hi_u) < mean_band(k_lo_a, k_hi_a) - 62.0 {
        #[cfg(feature = "lab-telemetry")]
        return (neutral, fold_skip("insufficient_data", "low_hf_energy"));
        #[cfg(not(feature = "lab-telemetry"))]
        return (neutral, ());
    }

    let w_bins = (((900.0 / df).round_ties_even() as usize) | 1).max(9);
    let cols = subtract_asym_moving_avg_and_normalize_flat(active_flat, n_active, k_max, w_bins);

    let gap_b = ((250.0 / df).round_ties_even() as usize).max(3);
    let span_b = ((3800.0 / df).round_ties_even() as usize).max(48);
    let k_lo_piv = (gap_b + span_b).max((6500.0 / df).round_ties_even() as usize);
    let k_hi_piv = k_max
        .saturating_sub(gap_b + span_b + 1)
        .min((13000.0 / df).round_ties_even() as usize);
    if k_hi_piv < k_lo_piv + 8 {
        #[cfg(feature = "lab-telemetry")]
        return (neutral, fold_skip("insufficient_data", "insufficient_pivot_range"));
        #[cfg(not(feature = "lab-telemetry"))]
        return (neutral, ());
    }

    let p_w = span_b.min(((1600.0 / df).round_ties_even() as usize).max(24));
    let inv_pw = 1.0_f32 / (p_w as f32);
    let n_pivs = k_hi_piv - k_lo_piv + 1;
    let mut piv_scores = Vec::with_capacity(n_pivs);
    let mut c_row = vec![0.0_f32; span_b];

    for piv in k_lo_piv..=k_hi_piv {
        for d in 0..span_b {
            let a_off = (piv - gap_b - 1 - d) * n_active;
            let b_off = (piv + gap_b + d) * n_active;
            c_row[d] = dot_f32(
                &cols[a_off..a_off + n_active],
                &cols[b_off..b_off + n_active],
            );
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
    #[cfg(feature = "lab-telemetry")]
    let lab = {
        let mut nfc = 0u64;
        let raw_corr = opt_finite(mx_fold, &mut nfc);
        let raw_z = opt_finite(z_fold, &mut nfc);
        let raw_pivot_hz = opt_finite(f0_hz, &mut nfc);
        let (state, skip_reason) = if raw_corr.is_none() || raw_z.is_none() || raw_pivot_hz.is_none()
        {
            ("invalid", Some("non_finite"))
        } else if detected {
            ("positive", None)
        } else {
            ("negative", None)
        };
        FoldingLabTelemetry {
            skipped: false,
            state,
            skip_reason,
            raw_corr,
            raw_z,
            raw_pivot_hz,
            eligible_blocks: None,
            extra_blocks_attempted: None,
            positive_blocks: None,
            consistent_hits: None,
            persistence_passed: None,
            non_finite_count: nfc,
        }
    };
    #[cfg(not(feature = "lab-telemetry"))]
    let lab = ();
    (out, lab)
}

pub(crate) fn probe_spectral_folding_from_chosen(
    chosen: &[SelectedBlock],
    mc_pair: &[usize],
    sr: u32,
    is_dsd: bool,
    is_stationary: bool,
) -> Map<String, Value> {
    probe_spectral_folding_from_chosen_impl(chosen, mc_pair, sr, is_dsd, is_stationary).0
}

#[cfg(feature = "lab-telemetry")]
pub(crate) fn probe_spectral_folding_from_chosen_with_lab(
    chosen: &[SelectedBlock],
    mc_pair: &[usize],
    sr: u32,
    is_dsd: bool,
    is_stationary: bool,
) -> (Map<String, Value>, FoldingLabTelemetry) {
    probe_spectral_folding_from_chosen_impl(chosen, mc_pair, sr, is_dsd, is_stationary)
}

fn probe_spectral_folding_from_chosen_impl(
    chosen: &[SelectedBlock],
    mc_pair: &[usize],
    sr: u32,
    is_dsd: bool,
    is_stationary: bool,
) -> (Map<String, Value>, FoldingLabOut) {
    let mut neutral = Map::new();
    neutral.insert("spectral_folding_detected".into(), json!(false));
    neutral.insert("spectral_folding_corr".into(), json!(0.0));
    neutral.insert("spectral_folding_z".into(), json!(0.0));
    neutral.insert("spectral_folding_pivot_hz".into(), json!(0.0));

    if is_dsd {
        #[cfg(feature = "lab-telemetry")]
        return (neutral, fold_skip("not_run", "dsd_transfer"));
        #[cfg(not(feature = "lab-telemetry"))]
        return (neutral, ());
    }
    if is_stationary {
        #[cfg(feature = "lab-telemetry")]
        return (neutral, fold_skip("not_run", "stationary"));
        #[cfg(not(feature = "lab-telemetry"))]
        return (neutral, ());
    }
    if sr < 41000 {
        #[cfg(feature = "lab-telemetry")]
        return (neutral, fold_skip("not_run", "low_sample_rate"));
        #[cfg(not(feature = "lab-telemetry"))]
        return (neutral, ());
    }
    if chosen.is_empty() {
        #[cfg(feature = "lab-telemetry")]
        return (neutral, fold_skip("insufficient_data", "no_chosen_blocks"));
        #[cfg(not(feature = "lab-telemetry"))]
        return (neutral, ());
    }
    let mut ranked: Vec<&SelectedBlock> = chosen.iter().collect();
    ranked.sort_by(|a, b| {
        let ka = a.n_frames() >= 32768;
        let kb = b.n_frames() >= 32768;
        kb.cmp(&ka).then_with(|| b.e_diff.total_cmp(&a.e_diff))
    });
    let Some((sig0, eff_sr0)) = extract_mid_and_decimate_for_probe(ranked[0], mc_pair, sr) else {
        #[cfg(feature = "lab-telemetry")]
        return (neutral, fold_skip("insufficient_data", "decimate_failed"));
        #[cfg(not(feature = "lab-telemetry"))]
        return (neutral, ());
    };
    #[allow(unused_mut)]
    let (mut res0, mut lab0) = detect_spectral_folding_2d_impl(&sig0, eff_sr0);
    #[cfg(feature = "lab-telemetry")]
    let eligible_count = ranked.iter().filter(|b| b.n_frames() >= 32768).count() as u64;
    let det0 = res0
        .get("spectral_folding_detected")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    if !det0 {
        #[cfg(feature = "lab-telemetry")]
        if !lab0.skipped {
            lab0.eligible_blocks = Some(eligible_count);
            lab0.extra_blocks_attempted = Some(0);
            lab0.positive_blocks = Some(0);
            lab0.consistent_hits = Some(0);
            lab0.persistence_passed = None;
        }
        return (res0, lab0);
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
        #[cfg(feature = "lab-telemetry")]
        {
            lab0.eligible_blocks = Some(eligible.len() as u64);
            lab0.extra_blocks_attempted = Some(0);
            lab0.positive_blocks = Some(1);
            lab0.consistent_hits = Some(1);
            lab0.persistence_passed = None;
        }
        return (res0, lab0);
    }

    let pivot0 = res0
        .get("spectral_folding_pivot_hz")
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0);
    let mut consistent_hits = 1usize;
    let mut probed_extra = 0usize;
    #[cfg(feature = "lab-telemetry")]
    let mut positive_blocks = 1usize;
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
        #[cfg(feature = "lab-telemetry")]
        if det_i {
            positive_blocks += 1;
        }
        let piv_i = res_i
            .get("spectral_folding_pivot_hz")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0);
        if det_i && (piv_i - pivot0).abs() <= 350.0 {
            consistent_hits += 1;
            break;
        }
    }
    let rejected = probed_extra > 0 && consistent_hits < 2;
    if rejected {
        res0.insert("spectral_folding_detected".into(), json!(false));
    }
    #[cfg(feature = "lab-telemetry")]
    {
        lab0.eligible_blocks = Some(eligible.len() as u64);
        lab0.extra_blocks_attempted = Some(probed_extra as u64);
        lab0.positive_blocks = Some(positive_blocks as u64);
        lab0.consistent_hits = Some(consistent_hits as u64);
        if rejected {
            lab0.persistence_passed = Some(false);
            if lab0.state != "invalid" {
                lab0.state = "negative";
                lab0.skip_reason = Some("persistence_rejected");
            }
        } else {
            lab0.persistence_passed = Some(true);
        }
    }
    (res0, lab0)
}

// ─── DIAGNOSTIC PRE-ECHO & MODIFIED GROUP DELAY DISPERSION ───────────────────

fn compute_preecho_and_mgd_channel(sig: &[f32], sr: u32) -> (f64, f64) {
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
            let plan = cached_rfft_plan(n_fft);
            let mut scratch = plan.make_scratch();
            let mut fft_in = vec![0.0_f32; n_fft];
            let mut fft_out = vec![Complex32::default(); n_bins];
            let slice_len = h1 - h0;
            let mut z_frames = vec![Complex32::default(); starts.len() * slice_len];
            let mut p_hf = Vec::with_capacity(starts.len());

            for (f_idx, &s0) in starts.iter().enumerate() {
                for k in 0..n_fft {
                    fft_in[k] = sig[s0 + k] * win[k];
                }
                plan.process(&fft_in, &mut fft_out, &mut scratch);
                let src = &fft_out[h0..h1];
                let dst = &mut z_frames[f_idx * slice_len..(f_idx + 1) * slice_len];
                dst.copy_from_slice(src);
                let mut sum_p = 0.0_f32;
                for c in src {
                    sum_p += c.re * c.re + c.im * c.im;
                }
                p_hf.push((sum_p / (slice_len as f32)) as f64);
            }
            let max_p = p_hf.iter().copied().fold(0.0_f64, f64::max);
            if max_p > 1e-12 {
                let thr = (max_p * 1e-4).max(1e-12);
                let n_d = slice_len - 1;
                let mut dphi = vec![0.0_f64; n_d];
                let mut frame_stds = Vec::with_capacity(starts.len());
                for (f_idx, &pf) in p_hf.iter().enumerate() {
                    if pf < thr {
                        continue;
                    }
                    let zf = &z_frames[f_idx * slice_len..(f_idx + 1) * slice_len];
                    for i in 0..n_d {
                        let cross = zf[i + 1].mul(zf[i].conj());
                        dphi[i] = (cross.im as f64).atan2(cross.re as f64);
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

    (pre_echo_db, mgd_disp)
}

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

    let mut active_chs = Vec::with_capacity(2);
    if best_blk.channels > 1 && !mc_pair.is_empty() {
        for &ch in mc_pair {
            if ch < best_blk.channels && !active_chs.contains(&ch) {
                active_chs.push(ch);
            }
        }
    }
    if active_chs.is_empty() {
        active_chs.push(0);
    }

    let mut sig = Vec::with_capacity(nf);
    let mut pre_echo_db = f64::NEG_INFINITY;
    let mut mgd_pos = Vec::with_capacity(active_chs.len());
    for &ch in &active_chs {
        sig.clear();
        for f in best_blk.audio.chunks_exact(best_blk.channels) {
            sig.push(f[ch]);
        }
        let max_len = sig.len().min((sr as usize) * 6);
        let sig_slice = if sig.len() > max_len {
            let s0 = (sig.len() - max_len) / 2;
            &sig[s0..s0 + max_len]
        } else {
            sig.as_slice()
        };
        let (pe_ch, mgd_ch) = compute_preecho_and_mgd_channel(sig_slice, sr);
        if pe_ch > pre_echo_db {
            pre_echo_db = pe_ch;
        }
        if mgd_ch > 0.0 {
            mgd_pos.push(mgd_ch);
        }
    }
    if !pre_echo_db.is_finite() {
        pre_echo_db = 0.0;
    }
    let mgd_disp = if mgd_pos.is_empty() {
        0.0
    } else if mgd_pos.len() == 1 {
        mgd_pos[0]
    } else {
        mgd_pos.sort_by(f64::total_cmp);
        let mean = mgd_pos.iter().sum::<f64>() / (mgd_pos.len() as f64);
        round_half_even(mean, 4)
    };

    let mut out = Map::new();
    out.insert("pre_echo_ratio_db".into(), json!(pre_echo_db));
    out.insert("mgd_hf_dispersion".into(), json!(mgd_disp));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fft::RealFftPlan;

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

    fn sliding_median_edge_reference(data: &[f64], k_med: usize) -> Vec<f64> {
        let n = data.len();
        if n == 0 || k_med == 0 {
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

    #[test]
    fn sliding_median_edge_is_bit_exact_with_ties_even_k_nan_and_signed_zero() {
        let mut seed = 0x51A0_1234u32;
        let mut rng = || -> f64 {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            ((seed % 19) as f64) - 9.0
        };

        for &n in &[0usize, 1, 3, 7, 8, 15, 17, 64, 150] {
            let mut data: Vec<f64> = (0..n).map(|_| rng()).collect();
            if n >= 8 {
                data[1] = -0.0;
                data[2] = 0.0;
                data[3] = f64::NAN;
                data[4] = f64::NEG_INFINITY;
                data[5] = f64::INFINITY;
                data[6] = -f64::NAN;
                data[7] = 0.0;
            }
            for &k in &[1usize, 2, 3, 4, 7, 8, 15, 33, 34] {
                let got = sliding_median_edge(&data, k);
                let exp = sliding_median_edge_reference(&data, k);
                assert_eq!(got.len(), exp.len(), "n={n} k={k}");
                for (i, (a, b)) in got.iter().zip(exp.iter()).enumerate() {
                    assert_eq!(
                        a.to_bits(),
                        b.to_bits(),
                        "bit mismatch at i={i} n={n} k={k}: got={a:?} exp={b:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn dot_f32_and_decimate_int_boundary_lengths_and_unaligned() {
        let mut seed = 0x9988_7766u32;
        let mut next = || -> f32 {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            ((seed >> 8) as f32) / 16777216.0 - 0.5
        };
        for &len in &[0usize, 1, 3, 7, 8, 15, 17, 160] {
            for &unalign in &[0usize, 1] {
                let a: Vec<f32> = (0..len + unalign).map(|_| next()).collect();
                let b: Vec<f32> = (0..len + unalign).map(|_| next()).collect();
                let d_simd = dot_f32(&a[unalign..], &b[unalign..]);
                let d_scal = dot_f32_scalar(&a[unalign..], &b[unalign..]);
                assert!(
                    (d_simd - d_scal).abs() < 1e-5,
                    "dot_f32 mismatch len={len} unalign={unalign}: simd={d_simd} scal={d_scal}"
                );
            }
            let x: Vec<f32> = (0..len).map(|_| next()).collect();
            let y2 = decimate_int_f32(&x, 2, false);
            assert_eq!(y2.len(), len.div_ceil(2));
            let y4 = decimate_int_f32(&x, 4, false);
            assert_eq!(y4.len(), len.div_ceil(4));
        }
    }

    #[test]
    fn preecho_mgd_and_extract_mid_are_lr_swap_invariant() {
        let sr = 44100u32;
        let n_frames = (sr as usize) * 4;
        let sr_f = sr as f64;
        let mut seed = 0x1234_5678_9ABC_DEF0_u64;
        let mut next_norm = || -> f64 {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            ((seed >> 40) as f64 / ((1u32 << 24) as f64)) * 2.0 - 1.0
        };

        // 1. extract_mid_f32 on normal and exact antiphase stereo blocks.
        let mut norm_lr = Vec::with_capacity(n_frames * 2);
        let mut norm_rl = Vec::with_capacity(n_frames * 2);
        let mut anti_lr = Vec::with_capacity(n_frames * 2);
        let mut anti_rl = Vec::with_capacity(n_frames * 2);
        for i in 0..n_frames {
            let t = (i as f64) / sr_f;
            let a = (0.3 * (2.0 * PI * 440.0 * t).sin() + 0.05 * next_norm()) as f32;
            let b = (0.2 * (2.0 * PI * 660.0 * t).cos() + 0.05 * next_norm()) as f32;
            norm_lr.push(a);
            norm_lr.push(b);
            norm_rl.push(b);
            norm_rl.push(a);

            anti_lr.push(a);
            anti_lr.push(-a);
            anti_rl.push(-a);
            anti_rl.push(a);
        }
        let mk_blk = |audio: Vec<f32>| SelectedBlock {
            e_diff: 1.0,
            index: 0,
            start: 0,
            channels: 2,
            audio,
        };
        let mid_norm_lr = extract_mid_f32(&mk_blk(norm_lr), &[0, 1]);
        let mid_norm_rl = extract_mid_f32(&mk_blk(norm_rl), &[0, 1]);
        assert_eq!(
            mid_norm_lr.iter().map(|v| v.to_bits()).collect::<Vec<_>>(),
            mid_norm_rl.iter().map(|v| v.to_bits()).collect::<Vec<_>>()
        );
        let mid_anti_lr = extract_mid_f32(&mk_blk(anti_lr), &[0, 1]);
        let mid_anti_rl = extract_mid_f32(&mk_blk(anti_rl), &[0, 1]);
        assert_eq!(
            mid_anti_lr.iter().map(|v| v.to_bits()).collect::<Vec<_>>(),
            mid_anti_rl.iter().map(|v| v.to_bits()).collect::<Vec<_>>()
        );

        // 2. compute_preecho_and_mgd on asymmetric transient+chirp vs smooth sine.
        let mut transient_ch = vec![0.0_f64; n_frames];
        let mut flat_ch = vec![0.0_f64; n_frames];
        for i in 0..n_frames {
            let t = (i as f64) / sr_f;
            flat_ch[i] = 0.25 * (2.0 * PI * 330.0 * t).sin();
            transient_ch[i] = 0.25 * (2.0 * PI * 330.0 * t).sin() + 1.5e-4 * next_norm();
        }
        for burst_idx in 0..5usize {
            let center_ms = 500 + burst_idx * 600;
            let center = (center_ms * (sr as usize)) / 1000;
            let pre_start = center.saturating_sub((12 * (sr as usize)) / 1000);
            let pre_end = center.saturating_sub((2 * (sr as usize)) / 1000);
            for slot in &mut transient_ch[pre_start..pre_end] {
                *slot += 0.004 * next_norm();
            }
            let atk_end = (center + (3 * (sr as usize)) / 1000).min(n_frames);
            for (offset, slot) in transient_ch[center..atk_end].iter_mut().enumerate() {
                let phase = offset as f64;
                let chirp =
                    (2.0 * PI * (11000.0 + 1800.0 * phase / 132.0) * (phase / sr_f)).sin();
                *slot += 0.45 * chirp + 0.15 * next_norm();
            }
        }
        for (i, slot) in transient_ch.iter_mut().enumerate() {
            let t = (i as f64) / sr_f;
            let sweep = 0.0003
                * (2.0 * PI * (12000.0 * t + 1800.0 * (2.0 * PI * 3.0 * t).sin())).sin();
            *slot = (*slot + sweep).clamp(-0.95, 0.95);
        }

        let mut pe_lr = Vec::with_capacity(n_frames * 2);
        let mut pe_rl = Vec::with_capacity(n_frames * 2);
        for i in 0..n_frames {
            pe_lr.push(transient_ch[i] as f32);
            pe_lr.push(flat_ch[i] as f32);
            pe_rl.push(flat_ch[i] as f32);
            pe_rl.push(transient_ch[i] as f32);
        }
        let res_pe_lr = compute_preecho_and_mgd(&[mk_blk(pe_lr)], &[0, 1], sr);
        let res_pe_rl = compute_preecho_and_mgd(&[mk_blk(pe_rl)], &[0, 1], sr);
        assert_eq!(res_pe_lr, res_pe_rl, "compute_preecho_and_mgd L/R mismatch");
        assert!(res_pe_lr["pre_echo_ratio_db"].as_f64().unwrap() > 5.0);
        assert!(res_pe_lr["mgd_hf_dispersion"].as_f64().unwrap() > 0.2);

        // 3. Both channels active with distinct HF dispersion.
        let mut pe2_lr = Vec::with_capacity(n_frames * 2);
        let mut pe2_rl = Vec::with_capacity(n_frames * 2);
        for i in 0..n_frames {
            let t = (i as f64) / sr_f;
            let alt = (0.002 * (2.0 * PI * (13500.0 * t + 900.0 * (2.0 * PI * 5.0 * t).sin())).sin()
                + 0.2 * (2.0 * PI * 440.0 * t).sin()) as f32;
            let tr = transient_ch[i] as f32;
            pe2_lr.push(tr);
            pe2_lr.push(alt);
            pe2_rl.push(alt);
            pe2_rl.push(tr);
        }
        let res_pe2_lr = compute_preecho_and_mgd(&[mk_blk(pe2_lr)], &[0, 1], sr);
        let res_pe2_rl = compute_preecho_and_mgd(&[mk_blk(pe2_rl)], &[0, 1], sr);
        assert_eq!(res_pe2_lr, res_pe2_rl, "dual-active preecho/mgd L/R mismatch");
    }

    #[cfg(feature = "lab-telemetry")]
    #[test]
    fn lab_vocoder_encodec_and_folding_telemetry_states() {
        let sr = 48000u32;
        let n = 48000usize;
        let mut sig = Vec::with_capacity(n * 2);
        for i in 0..n {
            let t = (i as f64) / (sr as f64);
            // Non-1200-Hz narrow 18.137 kHz spike yields < 0.35 HF active-bin ratio -> triggers mask.
            let s = (0.3 * (2.0 * PI * 1000.0 * t).sin() + 0.05 * (2.0 * PI * 18137.0 * t).sin())
                as f32;
            sig.push(s);
            sig.push(s);
        }
        let blk = SelectedBlock {
            e_diff: 1.0,
            index: 0,
            start: 0,
            channels: 2,
            audio: sig,
        };
        let (voc_map, voc_lab) = probe_neural_vocoder_from_chosen_with_lab(
            std::slice::from_ref(&blk),
            &[0, 1],
            sr,
            false,
            false,
        );
        assert_eq!(voc_map["neural_vocoder_detected"], json!(false));
        assert!(!voc_lab.skipped);
        assert_eq!(voc_lab.state, "negative");
        assert!(voc_lab.encodec_1200_evaluated);
        assert!(voc_lab.encodec_1200_raw_z.is_some());
        assert!(voc_lab.encodec_1200_peak_db.is_some());
        assert!(voc_lab.encodec_1200_dom_ok.is_some());
        assert!(voc_lab.encodec_1200_h3.is_some());
        assert_eq!(voc_lab.second_block_outcome, "not_attempted");
        assert!(voc_lab.hf_active_mask_triggered);

        let (fold_map, fold_lab) =
            probe_spectral_folding_from_chosen_with_lab(&[blk], &[0, 1], sr, false, false);
        assert_eq!(fold_map["spectral_folding_detected"], json!(false));
        assert!(!fold_lab.skipped);
        assert_eq!(fold_lab.state, "negative");

        // Broadband 3-7 kHz signal with zero 8.5-15.5 kHz energy -> skipped with `low_hf_energy`.
        let mut low_hf_sig = vec![0.0_f32; n * 2];
        for h in 0..40usize {
            let fh = 3000.0 + (h as f64) * 100.0;
            for i in 0..n {
                let t = (i as f64) / (sr as f64);
                let v = (0.02 * (2.0 * PI * fh * t).sin()) as f32;
                low_hf_sig[i * 2] += v;
                low_hf_sig[i * 2 + 1] += v;
            }
        }
        let low_blk = SelectedBlock {
            e_diff: 1.0,
            index: 0,
            start: 0,
            channels: 2,
            audio: low_hf_sig,
        };
        let (_, fold_low_lab) =
            probe_spectral_folding_from_chosen_with_lab(&[low_blk], &[0, 1], sr, false, false);
        assert!(fold_low_lab.skipped);
        assert_eq!(fold_low_lab.state, "insufficient_data");
        assert_eq!(fold_low_lab.skip_reason, Some("low_hf_energy"));
    }
}
