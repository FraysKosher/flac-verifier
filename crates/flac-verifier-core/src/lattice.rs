// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 FLAC VERIFIER Contributors
//! Phase 3C-2 Pillar 1: orthogonal lapped transform & subband lattice inversion.
//!
//! Direct pure-Rust port of `_motor_espectral.py` (Engine 17.6):
//! - 6 standardized codec filterbank families:
//!   1. `MDCT-1024 (Vorbis/AAC)` (Vorbis, KBD alpha=4, Sine + 128-sample subgrids +
//!      mid-band 8.5-14.8 kHz & sub-splice 3.5-9.5 kHz probes + fractional TDAC)
//!   2. `PQMF-576 (MP3)` (32-band 512-tap Kaiser PQMF + 36x18 MDCT + fractional TDAC)
//!   3. `MDCT-512 (AC-3/E-AC-3)` (KBD alpha=5, 256-sample hop + fractional TDAC)
//!   4. `PQMF-32 (Musepack)` (32-band pure subband 36-sample frame periodicity with
//!      split-half complex DFT phase coherence)
//!   5. `CELT-960 (Opus)` (20 ms low-overlap MDCT with 1 - 0.85*z^-1 pre-emphasis +
//!      polyphase 160/147 44.1 -> 48 kHz resampler + HF multi-subwindow candidates)
//!   6. `MDCT-2048 (WMA)` (4096-sample Sine window, 128-sample subgrid + raw grid)
//! - Multi-channel / multi-block probe (`probe_lapped_codec_lattice`) and phase-aligned
//!   Hi-Res decimation bridge (`probe_hires_lapped_codec_lattice`, 88.2-192 kHz ->
//!   44.1/48 kHz via integer FIR + 147/320 & 160/147 polyphase resamplers).

#![allow(clippy::needless_range_loop)]

use std::collections::HashMap;
use std::f64::consts::PI;
use std::sync::{Arc, Mutex, OnceLock};

use serde_json::{json, Map, Value};

use crate::bits::round_half_even;
use crate::fft::{
    cached_dct4_plan, cached_rfft_plan, Complex32, Dct4Batch8Scratch, Dct4Plan, Dct4Scratch,
    RealFftPlan, RealFftScratch,
};
#[cfg(feature = "lab-telemetry")]
use crate::hires::opt_finite;
use crate::pillars::{
    canonical_channel_order, decimate_int_f32, diff_energy_f64, dot_f32, kaiser_window_f64,
    robust_z_peak, sinc_norm,
};
use crate::spectral::{median_f64, percentile_linear, SelectedBlock};

const FAM_MDCT_1024: &str = "MDCT-1024 (Vorbis/AAC)";
const FAM_MDCT_2048_WMA: &str = "MDCT-2048 (WMA)";
const FAM_PQMF_576: &str = "PQMF-576 (MP3)";
const FAM_MDCT_512_AC3: &str = "MDCT-512 (AC-3/E-AC-3)";
const FAM_PQMF_32: &str = "PQMF-32 (Musepack)";
const FAM_CELT_960: &str = "CELT-960 (Opus)";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mdct1024Win {
    Vorbis,
    Kbd,
    Sine,
}

impl Mdct1024Win {
    fn slice(self) -> &'static [f32] {
        match self {
            Mdct1024Win::Vorbis => vorbis_2048(),
            Mdct1024Win::Kbd => kbd_2048(),
            Mdct1024Win::Sine => sine_2048(),
        }
    }
}

// ─── CACHED WINDOWS, PLANS & FILTERBANKS ─────────────────────────────────────

fn dct4_plan_1024() -> &'static Arc<Dct4Plan> {
    static P: OnceLock<Arc<Dct4Plan>> = OnceLock::new();
    P.get_or_init(|| cached_dct4_plan(1024))
}

fn dct4_plan_2048() -> &'static Arc<Dct4Plan> {
    static P: OnceLock<Arc<Dct4Plan>> = OnceLock::new();
    P.get_or_init(|| cached_dct4_plan(2048))
}

fn dct4_plan_256() -> &'static Arc<Dct4Plan> {
    static P: OnceLock<Arc<Dct4Plan>> = OnceLock::new();
    P.get_or_init(|| cached_dct4_plan(256))
}

fn dct4_plan_960() -> &'static Arc<Dct4Plan> {
    static P: OnceLock<Arc<Dct4Plan>> = OnceLock::new();
    P.get_or_init(|| cached_dct4_plan(960))
}

fn rfft_plan_32768() -> &'static Arc<RealFftPlan> {
    static P: OnceLock<Arc<RealFftPlan>> = OnceLock::new();
    P.get_or_init(|| cached_rfft_plan(32_768))
}

fn vorbis_2048() -> &'static [f32] {
    static W: OnceLock<Vec<f32>> = OnceLock::new();
    W.get_or_init(|| {
        (0..2048)
            .map(|n| {
                let s = (PI / 2048.0 * ((n as f64) + 0.5)).sin();
                (0.5 * PI * s * s).sin() as f32
            })
            .collect()
    })
}

fn kbd_2048() -> &'static [f32] {
    static W: OnceLock<Vec<f32>> = OnceLock::new();
    W.get_or_init(|| {
        let kaiser = kaiser_window_f64(1025, 4.0 * PI);
        let mut cs = Vec::with_capacity(1025);
        let mut acc = 0.0_f64;
        for &v in &kaiser {
            acc += v;
            cs.push(acc);
        }
        let denom = cs[1024];
        let mut out = vec![0.0_f32; 2048];
        for i in 0..1024 {
            let v = (cs[i] / denom).sqrt() as f32;
            out[i] = v;
            out[2047 - i] = v;
        }
        out
    })
}

fn sine_2048() -> &'static [f32] {
    static W: OnceLock<Vec<f32>> = OnceLock::new();
    W.get_or_init(|| {
        (0..2048)
            .map(|n| (PI / 2048.0 * ((n as f64) + 0.5)).sin() as f32)
            .collect()
    })
}

fn sine_4096() -> &'static [f32] {
    static W: OnceLock<Vec<f32>> = OnceLock::new();
    W.get_or_init(|| {
        (0..4096)
            .map(|n| (PI / 4096.0 * ((n as f64) + 0.5)).sin() as f32)
            .collect()
    })
}

fn kbd_512_ac3() -> &'static [f32] {
    static W: OnceLock<Vec<f32>> = OnceLock::new();
    W.get_or_init(|| {
        let kaiser = kaiser_window_f64(257, 5.0 * PI);
        let mut cs = Vec::with_capacity(257);
        let mut acc = 0.0_f64;
        for &v in &kaiser {
            acc += v;
            cs.push(acc);
        }
        let denom = cs[256];
        let mut out = vec![0.0_f32; 512];
        for i in 0..256 {
            let v = (cs[i] / denom).sqrt() as f32;
            out[i] = v;
            out[511 - i] = v;
        }
        out
    })
}

fn celt_1920() -> &'static [f32] {
    static W: OnceLock<Vec<f32>> = OnceLock::new();
    W.get_or_init(|| {
        let n_mdct = 960usize;
        let span_ov = 120usize;
        let two_n = 1920usize;
        let pad = (n_mdct - span_ov) / 2;
        let mut w = vec![0.0_f32; two_n];
        let trans: Vec<f32> = (0..span_ov)
            .map(|n| {
                let s = (0.5 * PI * ((n as f64) + 0.5) / (span_ov as f64)).sin();
                (0.5 * PI * s * s).sin() as f32
            })
            .collect();
        for i in 0..span_ov {
            w[pad + i] = trans[i];
            w[two_n - pad - 1 - i] = trans[i];
        }
        for i in (pad + span_ov)..(two_n - pad - span_ov) {
            w[i] = 1.0_f32;
        }
        w
    })
}

/// Transposed `(18, 36)` MDCT-36 transform matrix so each of the 18 outputs is
/// a contiguous 36-element dot product matching `grouped @ _get_mdct36_basis()`.
fn mdct36_basis_t() -> &'static [[f32; 36]; 18] {
    static B: OnceLock<[[f32; 36]; 18]> = OnceLock::new();
    B.get_or_init(|| {
        let win36: Vec<f32> = (0..36)
            .map(|n| (PI / 36.0 * ((n as f64) + 0.5)).sin() as f32)
            .collect();
        let plan = cached_dct4_plan(18);
        let mut scratch = plan.make_scratch();
        let mut folded = [0.0_f32; 18];
        let mut out = [0.0_f32; 18];
        let mut basis_t = [[0.0_f32; 36]; 18];
        let mut eye_row = [0.0_f32; 36];
        for r in 0..36 {
            eye_row[r] = 1.0_f32;
            fast_mdct_frame(&eye_row, &win36, &plan, &mut folded, &mut out, &mut scratch);
            for k in 0..18 {
                basis_t[k][r] = out[k];
            }
            eye_row[r] = 0.0_f32;
        }
        basis_t
    })
}

fn pqmf_prototype_h() -> &'static [f32] {
    static H: OnceLock<Vec<f32>> = OnceLock::new();
    H.get_or_init(|| {
        let k511 = kaiser_window_f64(511, 9.0);
        let mut h_raw = vec![0.0_f64; 512];
        let mut sum = 0.0_f64;
        for i in 0..512 {
            let wk = if i == 0 { 0.0 } else { k511[i - 1] };
            let m_tap = (i as f64) - 256.0;
            let v = (1.0 / 64.0) * sinc_norm(m_tap / 64.0) * wk;
            h_raw[i] = v;
            sum += v;
        }
        h_raw.iter().map(|&v| (v / sum) as f32).collect()
    })
}

type PqmfBankCache = HashMap<(usize, Vec<usize>), Arc<Vec<Vec<Complex32>>>>;

fn pqmf_bank_fft(n_fft: usize, sb_indices: &[usize]) -> Arc<Vec<Vec<Complex32>>> {
    static CACHE: OnceLock<Mutex<PqmfBankCache>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let key = (n_fft, sb_indices.to_vec());
    if let Ok(guard) = cache.lock() {
        if let Some(hit) = guard.get(&key) {
            return Arc::clone(hit);
        }
    }

    let h = pqmf_prototype_h();
    let plan = cached_rfft_plan(n_fft);
    let mut scratch = plan.make_scratch();
    let n_bins = n_fft / 2 + 1;
    let mut pad = vec![0.0_f32; n_fft];
    let mut bank_fft = Vec::with_capacity(sb_indices.len());
    for &s in sb_indices {
        pad.fill(0.0_f32);
        let mult = PI / 64.0 * ((2 * s + 1) as f64);
        for n in 0..512 {
            let c = (mult * ((n as f64) - 16.0)).cos() as f32;
            pad[n] = h[n] * c;
        }
        let mut spec = vec![Complex32::default(); n_bins];
        plan.process(&pad, &mut spec, &mut scratch);
        bank_fft.push(spec);
    }

    let arc = Arc::new(bank_fft);
    if let Ok(mut guard) = cache.lock() {
        if guard.len() >= 16 {
            guard.clear();
        }
        guard.insert(key, Arc::clone(&arc));
    }
    arc
}

fn polyphase_160_147_f32() -> &'static [[f32; 21]; 160] {
    static BANK: OnceLock<[[f32; 21]; 160]> = OnceLock::new();
    BANK.get_or_init(|| {
        let up = 160usize;
        let half_len = 10 * up;
        let n_taps = 2 * half_len + 1;
        let win = kaiser_window_f64(n_taps, 8.6);
        let mut h64 = vec![0.0_f64; n_taps];
        let mut sum = 0.0_f64;
        for t in 0..n_taps {
            let idx = (t as f64) - (half_len as f64);
            let v = sinc_norm(idx / (up as f64)) * win[t];
            h64[t] = v;
            sum += v;
        }
        let scale = (up as f64) / sum;
        for v in &mut h64 {
            *v *= scale;
        }
        let mut bank = [[0.0_f32; 21]; 160];
        for p in 0..up {
            for (k, j) in (-10_isize..=10_isize).enumerate() {
                let t_idx = (half_len as isize) + (p as isize) - j * (up as isize);
                if t_idx >= 0 && (t_idx as usize) < n_taps {
                    bank[p][k] = h64[t_idx as usize] as f32;
                }
            }
        }
        bank
    })
}

fn polyphase_147_320_f32() -> &'static (Vec<Vec<f32>>, usize) {
    static BANK: OnceLock<(Vec<Vec<f32>>, usize)> = OnceLock::new();
    BANK.get_or_init(|| {
        let up = 147usize;
        let down = 320usize;
        let half_len = 10 * down;
        let n_taps = 2 * half_len + 1;
        let win = kaiser_window_f64(n_taps, 8.6);
        let mut h64 = vec![0.0_f64; n_taps];
        let mut sum = 0.0_f64;
        for t in 0..n_taps {
            let idx = (t as f64) - (half_len as f64);
            let v = (1.0 / (down as f64)) * sinc_norm(idx / (down as f64)) * win[t];
            h64[t] = v;
            sum += v;
        }
        let scale = (up as f64) / sum;
        for v in &mut h64 {
            *v *= scale;
        }
        let max_j = ((half_len as f64) / (up as f64)).ceil() as usize + 1;
        let width = 2 * max_j + 1;
        let mut bank = vec![vec![0.0_f32; width]; up];
        for p in 0..up {
            for (k, j) in (-(max_j as isize)..=(max_j as isize)).enumerate() {
                let t_idx = (half_len as isize) + (p as isize) - j * (up as isize);
                if t_idx >= 0 && (t_idx as usize) < n_taps {
                    bank[p][k] = h64[t_idx as usize] as f32;
                }
            }
        }
        (bank, max_j)
    })
}

// ─── FAST MDCT & RESAMPLING PRIMITIVES ───────────────────────────────────────

#[inline]
fn fast_mdct_frame(
    frame: &[f32],
    window: &[f32],
    plan: &Dct4Plan,
    folded: &mut [f32],
    out: &mut [f32],
    scratch: &mut Dct4Scratch,
) {
    let n = plan.len();
    let n2 = n / 2;
    debug_assert_eq!(frame.len(), 2 * n);
    debug_assert_eq!(window.len(), 2 * n);
    for i in 0..n2 {
        let c_rev = frame[n + n2 - 1 - i] * window[n + n2 - 1 - i];
        let d_val = frame[n + n2 + i] * window[n + n2 + i];
        folded[i] = -c_rev - d_val;
        let a_val = frame[i] * window[i];
        let b_rev = frame[n - 1 - i] * window[n - 1 - i];
        folded[n2 + i] = a_val - b_rev;
    }
    plan.process(folded, out, scratch);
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

fn resample_celt_44k_to_48k_slice(seg_src: &[f32], start_out: usize, length_out: usize) -> Vec<f32> {
    let n_in = seg_src.len();
    if n_in == 0 || length_out == 0 {
        return Vec::new();
    }
    let up = 160usize;
    let down = 147usize;
    let n_out = (n_in * up).div_ceil(down);
    let hi = n_out.min(start_out + length_out);
    if hi <= start_out {
        return Vec::new();
    }
    let bank = polyphase_160_147_f32();
    let last_base = ((hi - 1) * down) / up;
    let max_needed_in = n_in.min(last_base + 11);
    let mut x_pad = vec![0.0_f32; max_needed_in + 22];
    x_pad[10..10 + max_needed_in].copy_from_slice(&seg_src[..max_needed_in]);

    let mut out = Vec::with_capacity(hi - start_out);
    for m in start_out..hi {
        let prod = m * down;
        let base_i = prod / up;
        let phase = prod % up;
        out.push(dot_f32(&x_pad[base_i..base_i + 21], &bank[phase]));
    }
    out
}

fn resample_96k_to_44k1_f32(arr: &[f32]) -> Vec<f32> {
    let up = 147usize;
    let down = 320usize;
    let n_in = arr.len();
    let n_out = (n_in * up) / down;
    if n_in == 0 || n_out == 0 {
        return Vec::new();
    }
    let (bank, max_j) = polyphase_147_320_f32();
    let max_j = *max_j;
    let width = 2 * max_j + 1;
    let mut x_pad = vec![0.0_f32; n_in + 2 * max_j + 2];
    x_pad[max_j..max_j + n_in].copy_from_slice(arr);

    let mut out = Vec::with_capacity(n_out);
    for m in 0..n_out {
        let prod = m * down;
        let base_i = prod / up;
        let phase = prod % up;
        out.push(dot_f32(&x_pad[base_i..base_i + width], &bank[phase]));
    }
    let trim = if out.len() > 24576 {
        ((out.len() - 24576) / 2).min(16)
    } else {
        0
    };
    if trim > 0 {
        out[trim..out.len() - trim].to_vec()
    } else {
        out
    }
}

// ─── SUBWINDOW SELECTORS & HI-RES DECIMATION BRIDGE ──────────────────────────

fn select_continuous_subwindow(mono: &[f32], needed: usize) -> &[f32] {
    let total = mono.len();
    if total <= needed {
        return &mono[..total.min(needed)];
    }
    let slack = total - needed;
    let center = slack / 2;
    if slack < 2048 {
        return &mono[center..center + needed];
    }
    let mut candidates: Vec<usize> = (0..5)
        .map(|i| (((i as f64) * (slack as f64) / 4.0).round_ties_even()) as usize)
        .collect();
    if !candidates.contains(&center) {
        candidates[2] = center;
    }
    let mut best_s0 = center;
    let mut best_score = -1.0_f64;
    let chunk_len = (needed / 16).max(256);
    let n_chunks = (needed / chunk_len).max(1);
    let mut e_chunks = Vec::with_capacity(n_chunks);
    for s0 in candidates {
        e_chunks.clear();
        for c in 0..n_chunks {
            let sl = &mono[s0 + c * chunk_len..s0 + (c + 1) * chunk_len];
            let sum_sq: f32 = sl.iter().map(|&v| v * v).sum();
            e_chunks.push((sum_sq / (chunk_len as f32)) as f64);
        }
        let p20 = percentile_linear(&e_chunks, 20.0);
        let score = p20 * if s0 == center { 1.02 } else { 1.0 };
        if score > best_score {
            best_score = score;
            best_s0 = s0;
        }
    }
    &mono[best_s0..best_s0 + needed]
}

fn select_hf_subwindow_candidates(
    mono: &[f32],
    needed: usize,
    max_windows: usize,
) -> Vec<&[f32]> {
    let total = mono.len();
    if total <= needed {
        return vec![&mono[..total.min(needed)]];
    }
    let slack = total - needed;
    let center = slack / 2;
    if slack < 2048 {
        return vec![&mono[center..center + needed]];
    }
    let n_cand = 9usize;
    let mut candidates: Vec<usize> = Vec::with_capacity(n_cand + 1);
    for i in 0..n_cand {
        let s0 = (((i as f64) * (slack as f64) / ((n_cand - 1) as f64)).round_ties_even()) as usize;
        if !candidates.contains(&s0) {
            candidates.push(s0);
        }
    }
    if !candidates.contains(&center) {
        candidates.push(center);
    }

    let chunk_len = (needed / 16).max(256);
    let n_chunks = (needed / chunk_len).max(1);
    let sub_size = (n_chunks * chunk_len) as i64;
    let mut ranked: Vec<(i32, i32, i64, f64, usize)> = Vec::with_capacity(candidates.len());
    let mut bb_chunks = Vec::with_capacity(n_chunks);
    let mut hf_chunks = Vec::with_capacity(n_chunks);

    for s0 in candidates {
        bb_chunks.clear();
        hf_chunks.clear();
        let mut n_clip: i64 = 0;
        for c in 0..n_chunks {
            let sl = &mono[s0 + c * chunk_len..s0 + (c + 1) * chunk_len];
            let mut sum_bb = 0.0_f32;
            for &v in sl {
                sum_bb += v * v;
                if v.abs() >= 0.995_f32 {
                    n_clip += 1;
                }
            }
            bb_chunks.push((sum_bb / (chunk_len as f32)) as f64);

            let mut sum_d2 = 0.0_f32;
            let n_d2 = chunk_len - 2;
            for j in 0..n_d2 {
                let d2 = sl[j + 2] - 2.0_f32 * sl[j + 1] + sl[j];
                sum_d2 += d2 * d2;
            }
            hf_chunks.push((sum_d2 / (n_d2 as f32)) as f64);
        }
        let p10_bb = percentile_linear(&bb_chunks, 10.0);
        let p75_hf = percentile_linear(&hf_chunks, 75.0);
        let has_floor = if p10_bb > 1e-9 { 1 } else { 0 };
        let active_unclipped = if p10_bb > 1e-6 && n_clip == 0 { 1 } else { 0 };
        let neg_clip = if p10_bb > 1e-6 { -n_clip } else { -sub_size };
        ranked.push((has_floor, active_unclipped, neg_clip, p75_hf, s0));
    }

    // Stable sort descending matching Python `ranked.sort(..., reverse=True)`.
    ranked.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| b.1.cmp(&a.1))
            .then_with(|| b.2.cmp(&a.2))
            .then_with(|| b.3.total_cmp(&a.3))
    });

    let mut chosen: Vec<usize> = Vec::with_capacity(max_windows);
    let min_sep = (needed / 2).max(1024);
    for &(_, _, _, _, s0) in &ranked {
        if chosen.iter().all(|&prev| s0.abs_diff(prev) >= min_sep) {
            chosen.push(s0);
            if chosen.len() >= max_windows {
                break;
            }
        }
    }
    if chosen.is_empty() {
        chosen.push(ranked[0].4);
    }
    chosen
        .into_iter()
        .map(|s0| &mono[s0..s0 + needed])
        .collect()
}

fn select_aligned_subwindow(
    mono: &[f32],
    needed: usize,
    block_start: u64,
    align_mod: usize,
) -> &[f32] {
    let total = mono.len();
    let modu = align_mod.max(1);
    let rem = (block_start % (modu as u64)) as usize;
    let first_aligned = (modu - rem) % modu;
    if total <= first_aligned {
        return &mono[0..0];
    }
    if total - first_aligned <= needed {
        let end = (first_aligned + needed).min(total);
        return &mono[first_aligned..end];
    }
    let slack = total - first_aligned - needed;
    let mut best_s0 = first_aligned + ((slack / 2) / modu) * modu;
    if slack < modu.max(2048) {
        return &mono[best_s0..best_s0 + needed];
    }
    let mut candidates: Vec<usize> = Vec::with_capacity(6);
    for i in 0..5 {
        let raw_off = (((i as f64) * (slack as f64) / 4.0).round_ties_even()) as usize;
        let s0 = first_aligned + (raw_off / modu) * modu;
        if s0 + needed <= total && !candidates.contains(&s0) {
            candidates.push(s0);
        }
    }
    if best_s0 + needed <= total && !candidates.contains(&best_s0) {
        candidates.push(best_s0);
    }

    let mut best_score = -1.0_f64;
    let chunk_len = (needed / 16).max(256);
    let n_chunks = (needed / chunk_len).max(1);
    let center_s0 = best_s0;
    let mut e_chunks = Vec::with_capacity(n_chunks);
    for s0 in candidates {
        e_chunks.clear();
        for c in 0..n_chunks {
            let sl = &mono[s0 + c * chunk_len..s0 + (c + 1) * chunk_len];
            let sum_sq: f32 = sl.iter().map(|&v| v * v).sum();
            e_chunks.push((sum_sq / (chunk_len as f32)) as f64);
        }
        let p20 = percentile_linear(&e_chunks, 20.0);
        let score = p20 * if s0 == center_s0 { 1.02 } else { 1.0 };
        if score > best_score {
            best_score = score;
            best_s0 = s0;
        }
    }
    &mono[best_s0..best_s0 + needed]
}

fn exact_resampling_check(sr: u32, target_sr: u32, l_bank: usize, m_bank: usize) -> bool {
    if l_bank == 0 || m_bank == 0 {
        return false;
    }
    match (
        (sr as u64).checked_mul(l_bank as u64),
        (target_sr as u64).checked_mul(m_bank as u64),
    ) {
        (Some(lhs), Some(rhs)) => lhs == rhs,
        _ => false,
    }
}

fn decimate_hires_to_target(
    mono_blk: &[f32],
    sr: u32,
    target_sr: u32,
    block_start: u64,
) -> Vec<f32> {
    if mono_blk.len() < 32768 || sr < 88200 || !matches!(target_sr, 44100 | 48000) {
        return Vec::new();
    }
    if sr.is_multiple_of(target_sr) {
        let factor = (sr / target_sr) as usize;
        if matches!(factor, 2..=4) && exact_resampling_check(sr, target_sr, 1, factor) {
            let target_slice = mono_blk.len().min(49152 * factor);
            let seg = select_aligned_subwindow(mono_blk, target_slice, block_start, factor);
            return decimate_int_f32(seg, factor, true);
        }
        return Vec::new();
    }
    if target_sr == 44100 && sr.is_multiple_of(96000) {
        let ratio_96 = (sr / 96000) as usize;
        if ratio_96 >= 1
            && ratio_96.is_power_of_two()
            && exact_resampling_check(sr, target_sr, 147, 320 * ratio_96)
        {
            let target_slice = mono_blk.len().min(98304 * ratio_96);
            let align_m = 320 * ratio_96;
            let seg = select_aligned_subwindow(mono_blk, target_slice, block_start, align_m);
            let seg96_owned;
            let seg96: &[f32] = if ratio_96 > 1 {
                let mut d = decimate_int_f32(seg, ratio_96, false);
                if d.len() > 640 + 56000 {
                    d = d[320..d.len() - 320].to_vec();
                }
                seg96_owned = d;
                &seg96_owned
            } else {
                seg
            };
            return resample_96k_to_44k1_f32(seg96);
        }
        return Vec::new();
    }
    if target_sr == 48000 && sr.is_multiple_of(44100) {
        let factor = (sr / 44100) as usize;
        if matches!(factor, 2..=4)
            && exact_resampling_check(sr, target_sr, 160, 147 * factor)
        {
            let target_slice = mono_blk.len().min(49152 * factor);
            let align_m = 147 * factor;
            let seg = select_aligned_subwindow(mono_blk, target_slice, block_start, align_m);
            let mut seg44 = decimate_int_f32(seg, factor, false);
            if seg44.len() > 294 + 26000 {
                seg44 = seg44[147..seg44.len() - 147].to_vec();
            }
            let n_out = (seg44.len() * 160) / 147;
            if n_out <= 64 {
                return Vec::new();
            }
            return resample_celt_44k_to_48k_slice(&seg44, 16, n_out - 32);
        }
        return Vec::new();
    }
    Vec::new()
}

// ─── INTERNAL LATTICE RESULT & SCORING HELPERS ───────────────────────────────

#[cfg(feature = "lab-telemetry")]
pub(crate) const LAT_FAM_NAMES: [&str; 6] = [
    "MDCT-1024",
    "PQMF-576",
    "PQMF-32",
    "MDCT-512",
    "CELT-960",
    "MDCT-2048",
];

#[cfg(feature = "lab-telemetry")]
#[derive(Debug, Clone, Copy)]
pub(crate) struct LatticeLabTelemetry {
    pub state: &'static str,
    pub skip_reason: Option<&'static str>,
    pub probe_count: u64,
    pub effective_blocks: u64,
    pub candidate_evals: u64,
    pub families_attempted_mask: u8,
    pub unsupported_rate_count: u64,
    pub insufficient_len_count: u64,
    pub early_return: bool,
    pub early_return_family: Option<&'static str>,
    pub best_z_unclipped: Option<f64>,
    pub wma_ran: bool,
    pub wma_z: Option<f64>,
    pub wma_raw_z: Option<f64>,
    pub wma_eligible: bool,
    pub wma_guard_passed: Option<bool>,
    pub celt_raw_z: Option<f64>,
    pub celt_reported_z: Option<f64>,
    pub celt_coarse_gate_passed: Option<bool>,
    pub non_finite_count: u64,
}

#[cfg(feature = "lab-telemetry")]
impl Default for LatticeLabTelemetry {
    fn default() -> Self {
        Self {
            state: "not_run",
            skip_reason: None,
            probe_count: 0,
            effective_blocks: 0,
            candidate_evals: 0,
            families_attempted_mask: 0,
            unsupported_rate_count: 0,
            insufficient_len_count: 0,
            early_return: false,
            early_return_family: None,
            best_z_unclipped: None,
            wma_ran: false,
            wma_z: None,
            wma_raw_z: None,
            wma_eligible: false,
            wma_guard_passed: None,
            celt_raw_z: None,
            celt_reported_z: None,
            celt_coarse_gate_passed: None,
            non_finite_count: 0,
        }
    }
}

#[cfg(feature = "lab-telemetry")]
#[inline]
fn max_opt_f64(a: Option<f64>, b: Option<f64>) -> Option<f64> {
    match (a, b) {
        (Some(x), Some(y)) => Some(x.max(y)),
        (Some(x), None) => Some(x),
        (None, Some(y)) => Some(y),
        (None, None) => None,
    }
}

#[cfg(feature = "lab-telemetry")]
impl LatticeLabTelemetry {
    pub(crate) fn families_attempted(&self) -> Vec<&'static str> {
        let mut out = Vec::new();
        for (i, &name) in LAT_FAM_NAMES.iter().enumerate() {
            if (self.families_attempted_mask & (1u8 << i)) != 0 {
                out.push(name);
            }
        }
        out
    }

    fn record_best_z(&mut self, v: f64) {
        if let Some(fv) = opt_finite(v, &mut self.non_finite_count) {
            self.best_z_unclipped = max_opt_f64(self.best_z_unclipped, Some(fv));
        }
    }

    fn merge(&mut self, other: &Self) {
        self.probe_count += other.probe_count;
        self.effective_blocks += other.effective_blocks;
        self.candidate_evals += other.candidate_evals;
        self.families_attempted_mask |= other.families_attempted_mask;
        self.unsupported_rate_count += other.unsupported_rate_count;
        self.insufficient_len_count += other.insufficient_len_count;
        self.early_return |= other.early_return;
        if self.early_return_family.is_none() {
            self.early_return_family = other.early_return_family;
        }
        self.best_z_unclipped = max_opt_f64(self.best_z_unclipped, other.best_z_unclipped);
        self.wma_ran |= other.wma_ran;
        self.wma_z = max_opt_f64(self.wma_z, other.wma_z);
        self.wma_raw_z = max_opt_f64(self.wma_raw_z, other.wma_raw_z);
        self.wma_eligible |= other.wma_eligible;
        self.wma_guard_passed = match (self.wma_guard_passed, other.wma_guard_passed) {
            (Some(a), Some(b)) => Some(a || b),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        };
        self.celt_raw_z = max_opt_f64(self.celt_raw_z, other.celt_raw_z);
        self.celt_reported_z = max_opt_f64(self.celt_reported_z, other.celt_reported_z);
        self.celt_coarse_gate_passed =
            match (self.celt_coarse_gate_passed, other.celt_coarse_gate_passed) {
                (Some(a), Some(b)) => Some(a || b),
                (Some(a), None) => Some(a),
                (None, Some(b)) => Some(b),
                (None, None) => None,
            };
        self.non_finite_count += other.non_finite_count;
    }
}

#[cfg(not(feature = "lab-telemetry"))]
type LatticeLabOut = ();
#[cfg(feature = "lab-telemetry")]
type LatticeLabOut = LatticeLabTelemetry;

#[derive(Debug, Clone)]
struct LatticeResult {
    detected: bool,
    snr: f64,
    family: Option<&'static str>,
    celt_snr: f64,
}

impl LatticeResult {
    fn neutral() -> Self {
        Self {
            detected: false,
            snr: 0.0,
            family: None,
            celt_snr: 0.0,
        }
    }

    fn detected(snr: f64, family: &'static str, celt_snr: f64) -> Self {
        Self {
            detected: true,
            snr: round_half_even(snr, 2),
            family: Some(family),
            celt_snr: round_half_even(celt_snr, 2),
        }
    }

    fn to_map(&self, include_celt: bool) -> Map<String, Value> {
        let mut out = Map::new();
        out.insert("mdct_lattice_detected".into(), json!(self.detected));
        out.insert("mdct_lattice_snr".into(), json!(self.snr));
        match self.family {
            Some(f) => out.insert("mdct_lattice_family".into(), json!(f)),
            None => out.insert("mdct_lattice_family".into(), Value::Null),
        };
        if include_celt {
            out.insert("celt_lattice_snr".into(), json!(self.celt_snr));
        }
        out
    }
}

#[inline]
#[cfg(test)]
fn sparsity_of_slice(abs_coeffs: &[f32]) -> f32 {
    let n = abs_coeffs.len();
    if n == 0 {
        return 0.0;
    }
    let mut sum_sq = 0.0_f32;
    for &c in abs_coeffs {
        sum_sq += c * c;
    }
    let rms = (sum_sq / (n as f32)).sqrt() + 1e-12_f32;
    if rms <= 1e-6_f32 {
        return 0.0;
    }
    let thr = rms * 0.05_f32;
    let mut cnt = 0usize;
    for &c in abs_coeffs {
        if c < thr {
            cnt += 1;
        }
    }
    (cnt as f32) / (n as f32)
}

#[inline]
fn sparsity_batch8(out: &[[f32; 8]], k_lo: usize, k_hi: usize) -> [f32; 8] {
    let n = k_hi.saturating_sub(k_lo);
    if n == 0 {
        return [0.0; 8];
    }
    let mut sum_sq = [0.0_f32; 8];
    for row in &out[k_lo..k_hi] {
        for l in 0..8 {
            sum_sq[l] += row[l] * row[l];
        }
    }
    let inv_n = 1.0_f32 / (n as f32);
    let mut thr = [0.0_f32; 8];
    let mut active = [false; 8];
    for l in 0..8 {
        let rms = (sum_sq[l] * inv_n).sqrt() + 1e-12_f32;
        if rms > 1e-6_f32 {
            active[l] = true;
            thr[l] = rms * 0.05_f32;
        }
    }
    let mut cnt = [0u32; 8];
    for row in &out[k_lo..k_hi] {
        for l in 0..8 {
            if row[l].abs() < thr[l] {
                cnt[l] += 1;
            }
        }
    }
    let mut res = [0.0_f32; 8];
    for l in 0..8 {
        if active[l] {
            res[l] = (cnt[l] as f32) * inv_n;
        }
    }
    res
}

/// Computes `sp.reshape(n_blocks, n_groups, subgrid).mean(axis=0).max(axis=0)`.
fn fold_subgrid_scores(sp: &[f32], n_blocks: usize, n_groups: usize, subgrid: usize) -> Vec<f64> {
    let block_stride = n_groups * subgrid;
    let inv_b = 1.0_f32 / (n_blocks as f32);
    let mut out = vec![f64::NEG_INFINITY; subgrid];
    for g in 0..n_groups {
        let g_off = g * subgrid;
        for o in 0..subgrid {
            let mut sum = 0.0_f32;
            for b in 0..n_blocks {
                sum += sp[b * block_stride + g_off + o];
            }
            let avg = (sum * inv_b) as f64;
            if avg > out[o] {
                out[o] = avg;
            }
        }
    }
    out
}

fn pair_roll_neg1(scores: &[f64]) -> Vec<f64> {
    let n = scores.len();
    let mut pair = Vec::with_capacity(n);
    for i in 0..n {
        pair.push(0.5 * (scores[i] + scores[(i + 1) % n]));
    }
    pair
}

#[allow(clippy::too_many_arguments)]
fn shift_from_spec(
    spec: &[Complex32],
    n_fft: usize,
    need: usize,
    delta: f64,
    plan: &RealFftPlan,
    scratch: &mut RealFftScratch,
    shifted_spec: &mut [Complex32],
    ifft_out: &mut [f32],
) -> Vec<f32> {
    let step = -2.0 * PI * delta / (n_fft as f64);
    for k in 0..spec.len() {
        let ang = step * (k as f64);
        let ph = Complex32::new(ang.cos() as f32, ang.sin() as f32);
        shifted_spec[k] = spec[k].mul(ph);
    }
    plan.process_inverse(shifted_spec, ifft_out, scratch);
    ifft_out[..need].to_vec()
}

fn rfft_36_trig_table() -> &'static [[(f64, f64); 36]; 19] {
    static TRIG: OnceLock<[[(f64, f64); 36]; 19]> = OnceLock::new();
    TRIG.get_or_init(|| {
        let mut tbl = [[(0.0_f64, 0.0_f64); 36]; 19];
        for k in 0..19 {
            let step = -2.0 * PI * (k as f64) / 36.0;
            for t in 0..36 {
                let ang = step * (t as f64);
                tbl[k][t] = (ang.cos(), ang.sin());
            }
        }
        tbl
    })
}

/// Direct `f64` real-input DFT for tiny length `36` matching `np.fft.rfft(x - mean(x))`.
fn rfft_36_zero_mean_f64(c36: &[f64; 36]) -> [(f64, f64); 19] {
    let mean = c36.iter().sum::<f64>() / 36.0;
    let mut centered = [0.0_f64; 36];
    for t in 0..36 {
        centered[t] = c36[t] - mean;
    }
    let trig = rfft_36_trig_table();
    let mut out = [(0.0_f64, 0.0_f64); 19];
    out[0] = (centered.iter().sum::<f64>(), 0.0);
    for k in 1..19 {
        let mut re = 0.0_f64;
        let mut im = 0.0_f64;
        let row = &trig[k];
        for t in 0..36 {
            let v = centered[t];
            re += v * row[t].0;
            im += v * row[t].1;
        }
        out[k] = (re, im);
    }
    out
}

fn score_mdct1024_slice_ref(
    sig_sh: &[f32],
    win_w: &[f32],
    k_lo: usize,
    k_hi: usize,
    n_blk_ref: usize,
    ws: &mut LatticeWorkspace,
) -> (f64, f64) {
    let n_all_ref = n_blk_ref * 1024;
    let plan = dct4_plan_1024();
    ws.sp_ref.resize(n_all_ref, 0.0_f32);

    for i in (0..n_all_ref).step_by(8) {
        plan.mdct_sliding_batch8(sig_sh, i, win_w, &mut ws.b8_1024);
        let sp = sparsity_batch8(&ws.b8_1024.out, k_lo, k_hi);
        ws.sp_ref[i..i + 8].copy_from_slice(&sp);
    }

    let sc_sh = fold_subgrid_scores(&ws.sp_ref[..n_all_ref], n_blk_ref, 8, 128);
    let (z_sh, med_sh, mx_sh) = robust_z_peak(&sc_sh, 1e-3);
    let z_peak = if med_sh < 0.55 && (mx_sh - med_sh) >= 0.008 {
        z_sh
    } else {
        0.0
    };
    let pair_sh = pair_roll_neg1(&sc_sh);
    let (z_p, med_p, mx_p) = robust_z_peak(&pair_sh, 1e-3);
    let z_pair_trig = f64::max(
        if med_sh < 0.55 && (mx_sh - med_sh) >= 0.005 {
            z_sh
        } else {
            0.0
        },
        if med_p < 0.55 && (mx_p - med_p) >= 0.005 {
            z_p
        } else {
            0.0
        },
    );
    (z_peak, z_pair_trig)
}

#[inline]
fn count_lt_18(sl: &[f32; 18], thr: f32) -> usize {
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    if crate::fft::cpu_has_avx2_fma() {
        // SAFETY: `sl` has length 18 >= 16 and runtime `avx2` + `fma` verified.
        return unsafe { count_lt_18_avx2(sl, thr) };
    }
    #[cfg(target_arch = "aarch64")]
    if crate::fft::cpu_has_neon() {
        // SAFETY: `sl` has length 18 >= 16 and runtime `neon` verified.
        return unsafe { count_lt_18_neon(sl, thr) };
    }
    #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
    {
        // SAFETY: `sl` has length 18 >= 16 and `simd128` active.
        return unsafe { count_lt_18_wasm_simd128(sl, thr) };
    }
    #[allow(unreachable_code)]
    {
        let mut cnt = 0usize;
        for &c in sl {
            if c < thr {
                cnt += 1;
            }
        }
        cnt
    }
}

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
#[target_feature(enable = "avx2", enable = "fma")]
unsafe fn count_lt_18_avx2(sl: &[f32; 18], thr: f32) -> usize {
    #[cfg(target_arch = "x86")]
    use std::arch::x86::*;
    #[cfg(target_arch = "x86_64")]
    use std::arch::x86_64::*;

    let p = sl.as_ptr();
    let tv = _mm256_set1_ps(thr);
    let m0 = _mm256_movemask_ps(_mm256_cmp_ps(_mm256_loadu_ps(p), tv, _CMP_LT_OQ));
    let m1 = _mm256_movemask_ps(_mm256_cmp_ps(_mm256_loadu_ps(p.add(8)), tv, _CMP_LT_OQ));
    let mut cnt = (m0 as u32).count_ones() as usize + (m1 as u32).count_ones() as usize;
    if *p.add(16) < thr {
        cnt += 1;
    }
    if *p.add(17) < thr {
        cnt += 1;
    }
    cnt
}

#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "neon")]
unsafe fn count_lt_18_neon(sl: &[f32; 18], thr: f32) -> usize {
    use std::arch::aarch64::*;
    let p = sl.as_ptr();
    let tv = vdupq_n_f32(thr);
    let ones = vdupq_n_u32(1);
    let c0 = vandq_u32(vcltq_f32(vld1q_f32(p), tv), ones);
    let c1 = vandq_u32(vcltq_f32(vld1q_f32(p.add(4)), tv), ones);
    let c2 = vandq_u32(vcltq_f32(vld1q_f32(p.add(8)), tv), ones);
    let c3 = vandq_u32(vcltq_f32(vld1q_f32(p.add(12)), tv), ones);
    let sum = vaddq_u32(vaddq_u32(c0, c1), vaddq_u32(c2, c3));
    let mut cnt = vaddvq_u32(sum) as usize;
    if *p.add(16) < thr {
        cnt += 1;
    }
    if *p.add(17) < thr {
        cnt += 1;
    }
    cnt
}

#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
unsafe fn count_lt_18_wasm_simd128(sl: &[f32; 18], thr: f32) -> usize {
    use core::arch::wasm32::*;
    let p = sl.as_ptr();
    let tv = f32x4_splat(thr);
    let ones = u32x4_splat(1);
    let c0 = v128_and(f32x4_lt(v128_load(p as *const v128), tv), ones);
    let c1 = v128_and(f32x4_lt(v128_load(p.add(4) as *const v128), tv), ones);
    let c2 = v128_and(f32x4_lt(v128_load(p.add(8) as *const v128), tv), ones);
    let c3 = v128_and(f32x4_lt(v128_load(p.add(12) as *const v128), tv), ones);
    let sum = u32x4_add(u32x4_add(c0, c1), u32x4_add(c2, c3));
    let mut cnt = (u32x4_extract_lane::<0>(sum)
        + u32x4_extract_lane::<1>(sum)
        + u32x4_extract_lane::<2>(sum)
        + u32x4_extract_lane::<3>(sum)) as usize;
    if *p.add(16) < thr {
        cnt += 1;
    }
    if *p.add(17) < thr {
        cnt += 1;
    }
    cnt
}

/// Scores per-subband PQMF-576 coefficient slices where each `sb_coeffs[s]`
/// has flat layout `[phase][f][sub_off][k]` of length `32 * m_frames * 18 * 18`.
/// Iterates `f` outer -> `sub_off` inner so every subband slice advances
/// sequentially in L1/L2 cache with zero temporary buffer copies.
fn score_pqmf_576_subbands(
    sb_coeffs: &[&[f32]],
    active_sbs: &[usize],
    m_frames: usize,
) -> (f64, f64, f64, f64) {
    let n_sb_cur = active_sbs.len();
    let n_elems = n_sb_cur * 18;
    if n_elems == 0 || m_frames == 0 {
        return (0.0, 0.0, 0.0, 0.0);
    }
    let sb_stride = m_frames * 18 * 18;
    let inv_mf = 1.0_f32 / (m_frames as f32);
    let n_elems_f = n_elems as f32;

    let mut scores_cur = [0.0_f64; 576];

    for phase in 0..32 {
        let p_off = phase * sb_stride;
        let mut sum_sp = [0.0_f32; 18];
        for f in 0..m_frames {
            let f_off = p_off + f * (18 * 18);
            for sub_off in 0..18 {
                let frame_off = f_off + sub_off * 18;
                let mut sum_sq = 0.0_f32;
                for &s in active_sbs {
                    let sl: &[f32; 18] = sb_coeffs[s][frame_off..frame_off + 18]
                        .try_into()
                        .unwrap();
                    for &c in sl {
                        sum_sq += c * c;
                    }
                }
                let rms = (sum_sq / n_elems_f).sqrt() + 1e-12_f32;
                if rms > 1e-6_f32 {
                    let thr = rms * 0.05_f32;
                    let mut cnt = 0usize;
                    for &s in active_sbs {
                        let sl: &[f32; 18] = sb_coeffs[s][frame_off..frame_off + 18]
                            .try_into()
                            .unwrap();
                        cnt += count_lt_18(sl, thr);
                    }
                    sum_sp[sub_off] += (cnt as f32) / n_elems_f;
                }
            }
        }
        for sub_off in 0..18 {
            scores_cur[phase * 18 + sub_off] = (sum_sp[sub_off] * inv_mf) as f64;
        }
    }

    let (z_cur, med_cur, mx_cur) = robust_z_peak(&scores_cur, 1e-3);
    let z_int = if med_cur < 0.55 && (mx_cur - med_cur) >= 0.015 {
        z_cur
    } else {
        0.0
    };
    let pair_cur = pair_roll_neg1(&scores_cur);
    let (z_p, med_p, mx_p) = robust_z_peak(&pair_cur, 1e-3);
    let z_tr = f64::max(
        if med_cur < 0.55 && (mx_cur - med_cur) >= 0.010 {
            z_cur
        } else {
            0.0
        },
        if med_p < 0.55 && (mx_p - med_p) >= 0.010 {
            z_p
        } else {
            0.0
        },
    );
    (z_int, z_tr, med_cur, mx_cur)
}

/// Runtime-dispatched AVX2+FMA kernel for one `(phase, subband)` line of `|MDCT36(dec_line)|`.
/// Processes 8 consecutive sliding windows (`idx_m..idx_m+8`) in parallel across 9 output rows
/// per pass, reusing each `dec_line[idx_m + r .. idx_m + r + 8]` vector load 9 times.
#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
#[target_feature(enable = "avx2", enable = "fma")]
unsafe fn pqmf_mdct36_line_avx2(
    dec_line: &[f32],
    basis_t: &[[f32; 36]; 18],
    out_slice: &mut [f32],
    n_avail: usize,
) {
    #[cfg(target_arch = "x86")]
    use std::arch::x86::*;
    #[cfg(target_arch = "x86_64")]
    use std::arch::x86_64::*;

    if n_avail == 0 {
        return;
    }
    assert!(
        dec_line.len() >= n_avail + 35,
        "pqmf_mdct36_line_avx2 dec_line buffer too small"
    );
    assert!(
        out_slice.len() >= n_avail * 18,
        "pqmf_mdct36_line_avx2 output slice too small"
    );

    let dec_ptr = dec_line.as_ptr();
    let neg_zero = _mm256_set1_ps(-0.0_f32);
    let chunks8 = n_avail / 8;

    for c in 0..chunks8 {
        let idx_m = c * 8;
        let mut tmp = [[0.0_f32; 8]; 18];

        // Pass 1: output rows k = 0..9
        let mut a0 = _mm256_setzero_ps();
        let mut a1 = _mm256_setzero_ps();
        let mut a2 = _mm256_setzero_ps();
        let mut a3 = _mm256_setzero_ps();
        let mut a4 = _mm256_setzero_ps();
        let mut a5 = _mm256_setzero_ps();
        let mut a6 = _mm256_setzero_ps();
        let mut a7 = _mm256_setzero_ps();
        let mut a8 = _mm256_setzero_ps();
        for r in 0..36 {
            let x = _mm256_loadu_ps(dec_ptr.add(idx_m + r));
            a0 = _mm256_fmadd_ps(x, _mm256_set1_ps(basis_t[0][r]), a0);
            a1 = _mm256_fmadd_ps(x, _mm256_set1_ps(basis_t[1][r]), a1);
            a2 = _mm256_fmadd_ps(x, _mm256_set1_ps(basis_t[2][r]), a2);
            a3 = _mm256_fmadd_ps(x, _mm256_set1_ps(basis_t[3][r]), a3);
            a4 = _mm256_fmadd_ps(x, _mm256_set1_ps(basis_t[4][r]), a4);
            a5 = _mm256_fmadd_ps(x, _mm256_set1_ps(basis_t[5][r]), a5);
            a6 = _mm256_fmadd_ps(x, _mm256_set1_ps(basis_t[6][r]), a6);
            a7 = _mm256_fmadd_ps(x, _mm256_set1_ps(basis_t[7][r]), a7);
            a8 = _mm256_fmadd_ps(x, _mm256_set1_ps(basis_t[8][r]), a8);
        }
        _mm256_storeu_ps(tmp[0].as_mut_ptr(), _mm256_andnot_ps(neg_zero, a0));
        _mm256_storeu_ps(tmp[1].as_mut_ptr(), _mm256_andnot_ps(neg_zero, a1));
        _mm256_storeu_ps(tmp[2].as_mut_ptr(), _mm256_andnot_ps(neg_zero, a2));
        _mm256_storeu_ps(tmp[3].as_mut_ptr(), _mm256_andnot_ps(neg_zero, a3));
        _mm256_storeu_ps(tmp[4].as_mut_ptr(), _mm256_andnot_ps(neg_zero, a4));
        _mm256_storeu_ps(tmp[5].as_mut_ptr(), _mm256_andnot_ps(neg_zero, a5));
        _mm256_storeu_ps(tmp[6].as_mut_ptr(), _mm256_andnot_ps(neg_zero, a6));
        _mm256_storeu_ps(tmp[7].as_mut_ptr(), _mm256_andnot_ps(neg_zero, a7));
        _mm256_storeu_ps(tmp[8].as_mut_ptr(), _mm256_andnot_ps(neg_zero, a8));

        // Pass 2: output rows k = 9..18
        let mut b0 = _mm256_setzero_ps();
        let mut b1 = _mm256_setzero_ps();
        let mut b2 = _mm256_setzero_ps();
        let mut b3 = _mm256_setzero_ps();
        let mut b4 = _mm256_setzero_ps();
        let mut b5 = _mm256_setzero_ps();
        let mut b6 = _mm256_setzero_ps();
        let mut b7 = _mm256_setzero_ps();
        let mut b8 = _mm256_setzero_ps();
        for r in 0..36 {
            let x = _mm256_loadu_ps(dec_ptr.add(idx_m + r));
            b0 = _mm256_fmadd_ps(x, _mm256_set1_ps(basis_t[9][r]), b0);
            b1 = _mm256_fmadd_ps(x, _mm256_set1_ps(basis_t[10][r]), b1);
            b2 = _mm256_fmadd_ps(x, _mm256_set1_ps(basis_t[11][r]), b2);
            b3 = _mm256_fmadd_ps(x, _mm256_set1_ps(basis_t[12][r]), b3);
            b4 = _mm256_fmadd_ps(x, _mm256_set1_ps(basis_t[13][r]), b4);
            b5 = _mm256_fmadd_ps(x, _mm256_set1_ps(basis_t[14][r]), b5);
            b6 = _mm256_fmadd_ps(x, _mm256_set1_ps(basis_t[15][r]), b6);
            b7 = _mm256_fmadd_ps(x, _mm256_set1_ps(basis_t[16][r]), b7);
            b8 = _mm256_fmadd_ps(x, _mm256_set1_ps(basis_t[17][r]), b8);
        }
        _mm256_storeu_ps(tmp[9].as_mut_ptr(), _mm256_andnot_ps(neg_zero, b0));
        _mm256_storeu_ps(tmp[10].as_mut_ptr(), _mm256_andnot_ps(neg_zero, b1));
        _mm256_storeu_ps(tmp[11].as_mut_ptr(), _mm256_andnot_ps(neg_zero, b2));
        _mm256_storeu_ps(tmp[12].as_mut_ptr(), _mm256_andnot_ps(neg_zero, b3));
        _mm256_storeu_ps(tmp[13].as_mut_ptr(), _mm256_andnot_ps(neg_zero, b4));
        _mm256_storeu_ps(tmp[14].as_mut_ptr(), _mm256_andnot_ps(neg_zero, b5));
        _mm256_storeu_ps(tmp[15].as_mut_ptr(), _mm256_andnot_ps(neg_zero, b6));
        _mm256_storeu_ps(tmp[16].as_mut_ptr(), _mm256_andnot_ps(neg_zero, b7));
        _mm256_storeu_ps(tmp[17].as_mut_ptr(), _mm256_andnot_ps(neg_zero, b8));

        for lane in 0..8 {
            let dst = &mut out_slice[(idx_m + lane) * 18..(idx_m + lane + 1) * 18];
            for k in 0..18 {
                dst[k] = tmp[k][lane];
            }
        }
    }

    for idx_m in (chunks8 * 8)..n_avail {
        let w36 = &dec_line[idx_m..idx_m + 36];
        let dst = &mut out_slice[idx_m * 18..(idx_m + 1) * 18];
        for k in 0..18 {
            let b_row = &basis_t[k];
            let mut acc = 0.0_f32;
            for r in 0..36 {
                acc += w36[r] * b_row[r];
            }
            dst[k] = acc.abs();
        }
    }
}

/// Portable 4-wide tiled fallback for non-AVX2 x86, Apple Silicon (aarch64), and WASM SIMD128.
fn pqmf_mdct36_line_scalar(
    dec_line: &[f32],
    basis_t: &[[f32; 36]; 18],
    out_slice: &mut [f32],
    n_avail: usize,
) {
    let chunks4 = n_avail / 4;
    for c in 0..chunks4 {
        let idx_m = c * 4;
        let mut tmp = [[0.0_f32; 4]; 18];
        for k_base in (0..18).step_by(6) {
            let mut acc = [[0.0_f32; 4]; 6];
            for r in 0..36 {
                let x = &dec_line[idx_m + r..idx_m + r + 4];
                for j in 0..6 {
                    let b = basis_t[k_base + j][r];
                    acc[j][0] += x[0] * b;
                    acc[j][1] += x[1] * b;
                    acc[j][2] += x[2] * b;
                    acc[j][3] += x[3] * b;
                }
            }
            for j in 0..6 {
                for l in 0..4 {
                    tmp[k_base + j][l] = acc[j][l].abs();
                }
            }
        }
        for lane in 0..4 {
            let dst = &mut out_slice[(idx_m + lane) * 18..(idx_m + lane + 1) * 18];
            for k in 0..18 {
                dst[k] = tmp[k][lane];
            }
        }
    }
    for idx_m in (chunks4 * 4)..n_avail {
        let w36 = &dec_line[idx_m..idx_m + 36];
        let dst = &mut out_slice[idx_m * 18..(idx_m + 1) * 18];
        for k in 0..18 {
            let b_row = &basis_t[k];
            let mut acc = 0.0_f32;
            for r in 0..36 {
                acc += w36[r] * b_row[r];
            }
            dst[k] = acc.abs();
        }
    }
}

#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "neon")]
unsafe fn pqmf_mdct36_line_neon(
    dec_line: &[f32],
    basis_t: &[[f32; 36]; 18],
    out_slice: &mut [f32],
    n_avail: usize,
) {
    use std::arch::aarch64::*;

    if n_avail == 0 {
        return;
    }
    assert!(
        dec_line.len() >= n_avail + 35,
        "pqmf_mdct36_line_neon dec_line buffer too small"
    );
    assert!(
        out_slice.len() >= n_avail * 18,
        "pqmf_mdct36_line_neon output slice too small"
    );

    let dec_ptr = dec_line.as_ptr();
    let chunks4 = n_avail / 4;
    for c in 0..chunks4 {
        let idx_m = c * 4;
        let mut tmp = [[0.0_f32; 4]; 18];
        for k_base in (0..18).step_by(6) {
            let mut a0 = vdupq_n_f32(0.0);
            let mut a1 = vdupq_n_f32(0.0);
            let mut a2 = vdupq_n_f32(0.0);
            let mut a3 = vdupq_n_f32(0.0);
            let mut a4 = vdupq_n_f32(0.0);
            let mut a5 = vdupq_n_f32(0.0);
            for r in 0..36 {
                let x = vld1q_f32(dec_ptr.add(idx_m + r));
                a0 = vfmaq_f32(a0, x, vdupq_n_f32(basis_t[k_base][r]));
                a1 = vfmaq_f32(a1, x, vdupq_n_f32(basis_t[k_base + 1][r]));
                a2 = vfmaq_f32(a2, x, vdupq_n_f32(basis_t[k_base + 2][r]));
                a3 = vfmaq_f32(a3, x, vdupq_n_f32(basis_t[k_base + 3][r]));
                a4 = vfmaq_f32(a4, x, vdupq_n_f32(basis_t[k_base + 4][r]));
                a5 = vfmaq_f32(a5, x, vdupq_n_f32(basis_t[k_base + 5][r]));
            }
            vst1q_f32(tmp[k_base].as_mut_ptr(), vabsq_f32(a0));
            vst1q_f32(tmp[k_base + 1].as_mut_ptr(), vabsq_f32(a1));
            vst1q_f32(tmp[k_base + 2].as_mut_ptr(), vabsq_f32(a2));
            vst1q_f32(tmp[k_base + 3].as_mut_ptr(), vabsq_f32(a3));
            vst1q_f32(tmp[k_base + 4].as_mut_ptr(), vabsq_f32(a4));
            vst1q_f32(tmp[k_base + 5].as_mut_ptr(), vabsq_f32(a5));
        }
        for lane in 0..4 {
            let dst = &mut out_slice[(idx_m + lane) * 18..(idx_m + lane + 1) * 18];
            for k in 0..18 {
                dst[k] = tmp[k][lane];
            }
        }
    }
    for idx_m in (chunks4 * 4)..n_avail {
        let w36 = &dec_line[idx_m..idx_m + 36];
        let dst = &mut out_slice[idx_m * 18..(idx_m + 1) * 18];
        for k in 0..18 {
            let b_row = &basis_t[k];
            let mut acc = 0.0_f32;
            for r in 0..36 {
                acc += w36[r] * b_row[r];
            }
            dst[k] = acc.abs();
        }
    }
}

#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
unsafe fn pqmf_mdct36_line_wasm_simd128(
    dec_line: &[f32],
    basis_t: &[[f32; 36]; 18],
    out_slice: &mut [f32],
    n_avail: usize,
) {
    use core::arch::wasm32::*;

    if n_avail == 0 {
        return;
    }
    assert!(
        dec_line.len() >= n_avail + 35,
        "pqmf_mdct36_line_wasm_simd128 dec_line buffer too small"
    );
    assert!(
        out_slice.len() >= n_avail * 18,
        "pqmf_mdct36_line_wasm_simd128 output slice too small"
    );

    let dec_ptr = dec_line.as_ptr();
    let chunks4 = n_avail / 4;
    for c in 0..chunks4 {
        let idx_m = c * 4;
        let mut tmp = [[0.0_f32; 4]; 18];
        for k_base in (0..18).step_by(6) {
            let mut a0 = f32x4_splat(0.0);
            let mut a1 = f32x4_splat(0.0);
            let mut a2 = f32x4_splat(0.0);
            let mut a3 = f32x4_splat(0.0);
            let mut a4 = f32x4_splat(0.0);
            let mut a5 = f32x4_splat(0.0);
            for r in 0..36 {
                let x = v128_load(dec_ptr.add(idx_m + r) as *const v128);
                a0 = f32x4_add(a0, f32x4_mul(x, f32x4_splat(basis_t[k_base][r])));
                a1 = f32x4_add(a1, f32x4_mul(x, f32x4_splat(basis_t[k_base + 1][r])));
                a2 = f32x4_add(a2, f32x4_mul(x, f32x4_splat(basis_t[k_base + 2][r])));
                a3 = f32x4_add(a3, f32x4_mul(x, f32x4_splat(basis_t[k_base + 3][r])));
                a4 = f32x4_add(a4, f32x4_mul(x, f32x4_splat(basis_t[k_base + 4][r])));
                a5 = f32x4_add(a5, f32x4_mul(x, f32x4_splat(basis_t[k_base + 5][r])));
            }
            v128_store(tmp[k_base].as_mut_ptr() as *mut v128, f32x4_abs(a0));
            v128_store(tmp[k_base + 1].as_mut_ptr() as *mut v128, f32x4_abs(a1));
            v128_store(tmp[k_base + 2].as_mut_ptr() as *mut v128, f32x4_abs(a2));
            v128_store(tmp[k_base + 3].as_mut_ptr() as *mut v128, f32x4_abs(a3));
            v128_store(tmp[k_base + 4].as_mut_ptr() as *mut v128, f32x4_abs(a4));
            v128_store(tmp[k_base + 5].as_mut_ptr() as *mut v128, f32x4_abs(a5));
        }
        for lane in 0..4 {
            let dst = &mut out_slice[(idx_m + lane) * 18..(idx_m + lane + 1) * 18];
            for k in 0..18 {
                dst[k] = tmp[k][lane];
            }
        }
    }
    for idx_m in (chunks4 * 4)..n_avail {
        let w36 = &dec_line[idx_m..idx_m + 36];
        let dst = &mut out_slice[idx_m * 18..(idx_m + 1) * 18];
        for k in 0..18 {
            let b_row = &basis_t[k];
            let mut acc = 0.0_f32;
            for r in 0..36 {
                acc += w36[r] * b_row[r];
            }
            dst[k] = acc.abs();
        }
    }
}

#[inline]
fn complex_mul_slice(a: &[Complex32], b: &[Complex32], dst: &mut [Complex32]) {
    let n = a.len().min(b.len()).min(dst.len());
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    if n >= 4 && crate::fft::cpu_has_avx2_fma() {
        // SAFETY: `n <= min(a.len(), b.len(), dst.len())` and runtime `avx2` + `fma` verified.
        unsafe {
            complex_mul_slice_avx2(&a[..n], &b[..n], &mut dst[..n]);
        }
        return;
    }
    #[cfg(target_arch = "aarch64")]
    if n >= 2 && crate::fft::cpu_has_neon() {
        // SAFETY: `n <= min(a.len(), b.len(), dst.len())` and runtime `neon` verified.
        unsafe {
            complex_mul_slice_neon(&a[..n], &b[..n], &mut dst[..n]);
        }
        return;
    }
    #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
    if n >= 2 {
        // SAFETY: `n <= min(a.len(), b.len(), dst.len())` and `simd128` active.
        unsafe {
            complex_mul_slice_wasm_simd128(&a[..n], &b[..n], &mut dst[..n]);
        }
        return;
    }
    complex_mul_slice_scalar(&a[..n], &b[..n], &mut dst[..n]);
}

#[inline]
fn complex_mul_slice_scalar(a: &[Complex32], b: &[Complex32], dst: &mut [Complex32]) {
    for k in 0..dst.len() {
        dst[k] = a[k].mul(b[k]);
    }
}

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
#[target_feature(enable = "avx2", enable = "fma")]
unsafe fn complex_mul_slice_avx2(a: &[Complex32], b: &[Complex32], dst: &mut [Complex32]) {
    #[cfg(target_arch = "x86")]
    use std::arch::x86::*;
    #[cfg(target_arch = "x86_64")]
    use std::arch::x86_64::*;

    let n = dst.len();
    assert!(a.len() >= n && b.len() >= n);
    let ap = a.as_ptr() as *const f32;
    let bp = b.as_ptr() as *const f32;
    let dp = dst.as_mut_ptr() as *mut f32;
    let mut k = 0usize;
    while k + 4 <= n {
        let va = _mm256_loadu_ps(ap.add(k * 2));
        let vb = _mm256_loadu_ps(bp.add(k * 2));
        let br = _mm256_moveldup_ps(vb);
        let bi = _mm256_movehdup_ps(vb);
        let va_swap = _mm256_permute_ps(va, 0xB1);
        let prod = _mm256_fmaddsub_ps(va, br, _mm256_mul_ps(va_swap, bi));
        _mm256_storeu_ps(dp.add(k * 2), prod);
        k += 4;
    }
    while k < n {
        *dst.get_unchecked_mut(k) = a.get_unchecked(k).mul(*b.get_unchecked(k));
        k += 1;
    }
}

#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "neon")]
unsafe fn complex_mul_slice_neon(a: &[Complex32], b: &[Complex32], dst: &mut [Complex32]) {
    use std::arch::aarch64::*;
    let n = dst.len();
    assert!(a.len() >= n && b.len() >= n);
    let ap = a.as_ptr() as *const f32;
    let bp = b.as_ptr() as *const f32;
    let dp = dst.as_mut_ptr() as *mut f32;
    let neg_even_arr: [u32; 4] = [0x8000_0000, 0, 0x8000_0000, 0];
    let neg_even_mask = vld1q_u32(neg_even_arr.as_ptr());
    let mut k = 0usize;
    while k + 2 <= n {
        let va = vld1q_f32(ap.add(k * 2));
        let vb = vld1q_f32(bp.add(k * 2));
        let br = vtrn1q_f32(vb, vb);
        let bi = vtrn2q_f32(vb, vb);
        let va_swap = vrev64q_f32(va);
        let bi_signed =
            vreinterpretq_f32_u32(veorq_u32(vreinterpretq_u32_f32(bi), neg_even_mask));
        let prod = vfmaq_f32(vmulq_f32(va, br), va_swap, bi_signed);
        vst1q_f32(dp.add(k * 2), prod);
        k += 2;
    }
    while k < n {
        *dst.get_unchecked_mut(k) = a.get_unchecked(k).mul(*b.get_unchecked(k));
        k += 1;
    }
}

#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
unsafe fn complex_mul_slice_wasm_simd128(a: &[Complex32], b: &[Complex32], dst: &mut [Complex32]) {
    use core::arch::wasm32::*;
    let n = dst.len();
    assert!(a.len() >= n && b.len() >= n);
    let ap = a.as_ptr() as *const f32;
    let bp = b.as_ptr() as *const f32;
    let dp = dst.as_mut_ptr() as *mut f32;
    let neg_even = f32x4(-0.0, 0.0, -0.0, 0.0);
    let mut k = 0usize;
    while k + 2 <= n {
        let va = v128_load(ap.add(k * 2) as *const v128);
        let vb = v128_load(bp.add(k * 2) as *const v128);
        let br = i32x4_shuffle::<0, 0, 2, 2>(vb, vb);
        let bi = i32x4_shuffle::<1, 1, 3, 3>(vb, vb);
        let va_swap = i32x4_shuffle::<1, 0, 3, 2>(va, va);
        let prod = f32x4_add(
            f32x4_mul(va, br),
            v128_xor(f32x4_mul(va_swap, bi), neg_even),
        );
        v128_store(dp.add(k * 2) as *mut v128, prod);
        k += 2;
    }
    while k < n {
        *dst.get_unchecked_mut(k) = a.get_unchecked(k).mul(*b.get_unchecked(k));
        k += 1;
    }
}

/// Computes 32-phase sliding 6-tap RMS for one PQMF-32 subband in `[idx][phase]` layout.
fn pqmf32_rms32_subband(row: &[f32], n_fo: usize, dst_idx_phase: &mut [f32]) {
    assert!(row.len() >= (n_fo + 5) * 32);
    assert!(dst_idx_phase.len() >= n_fo * 32);
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    if crate::fft::cpu_has_avx2_fma() {
        // SAFETY: buffer lengths verified above and runtime `avx2` + `fma` verified.
        unsafe {
            pqmf32_rms32_subband_avx2(row, n_fo, dst_idx_phase);
        }
        return;
    }
    #[cfg(target_arch = "aarch64")]
    if crate::fft::cpu_has_neon() {
        // SAFETY: buffer lengths verified above and runtime `neon` verified.
        unsafe {
            pqmf32_rms32_subband_neon(row, n_fo, dst_idx_phase);
        }
        return;
    }
    #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
    {
        // SAFETY: buffer lengths verified above and `simd128` active.
        unsafe {
            pqmf32_rms32_subband_wasm_simd128(row, n_fo, dst_idx_phase);
        }
        return;
    }
    #[allow(unreachable_code)]
    pqmf32_rms32_subband_scalar(row, n_fo, dst_idx_phase);
}

fn pqmf32_rms32_subband_scalar(row: &[f32], n_fo: usize, dst_idx_phase: &mut [f32]) {
    let inv6 = 1.0_f32 / 6.0_f32;
    let eps = 1e-12_f32;
    for idx in 0..n_fo {
        let mut ss = [0.0_f32; 32];
        for j in 0..6 {
            let src = &row[(idx + j) * 32..(idx + j) * 32 + 32];
            for p in 0..32 {
                ss[p] += src[p] * src[p];
            }
        }
        let dst = &mut dst_idx_phase[idx * 32..idx * 32 + 32];
        for p in 0..32 {
            dst[p] = (ss[p] * inv6).sqrt() + eps;
        }
    }
}

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
#[target_feature(enable = "avx2", enable = "fma")]
unsafe fn pqmf32_rms32_subband_avx2(row: &[f32], n_fo: usize, dst_idx_phase: &mut [f32]) {
    #[cfg(target_arch = "x86")]
    use std::arch::x86::*;
    #[cfg(target_arch = "x86_64")]
    use std::arch::x86_64::*;

    let rp = row.as_ptr();
    let dp = dst_idx_phase.as_mut_ptr();
    let inv6 = _mm256_set1_ps(1.0_f32 / 6.0_f32);
    let eps = _mm256_set1_ps(1e-12_f32);
    for idx in 0..n_fo {
        let mut s0 = _mm256_setzero_ps();
        let mut s1 = _mm256_setzero_ps();
        let mut s2 = _mm256_setzero_ps();
        let mut s3 = _mm256_setzero_ps();
        for j in 0..6 {
            let base = (idx + j) * 32;
            let v0 = _mm256_loadu_ps(rp.add(base));
            let v1 = _mm256_loadu_ps(rp.add(base + 8));
            let v2 = _mm256_loadu_ps(rp.add(base + 16));
            let v3 = _mm256_loadu_ps(rp.add(base + 24));
            s0 = _mm256_fmadd_ps(v0, v0, s0);
            s1 = _mm256_fmadd_ps(v1, v1, s1);
            s2 = _mm256_fmadd_ps(v2, v2, s2);
            s3 = _mm256_fmadd_ps(v3, v3, s3);
        }
        let d_base = idx * 32;
        _mm256_storeu_ps(dp.add(d_base), _mm256_add_ps(_mm256_sqrt_ps(_mm256_mul_ps(s0, inv6)), eps));
        _mm256_storeu_ps(dp.add(d_base + 8), _mm256_add_ps(_mm256_sqrt_ps(_mm256_mul_ps(s1, inv6)), eps));
        _mm256_storeu_ps(dp.add(d_base + 16), _mm256_add_ps(_mm256_sqrt_ps(_mm256_mul_ps(s2, inv6)), eps));
        _mm256_storeu_ps(dp.add(d_base + 24), _mm256_add_ps(_mm256_sqrt_ps(_mm256_mul_ps(s3, inv6)), eps));
    }
}

#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "neon")]
unsafe fn pqmf32_rms32_subband_neon(row: &[f32], n_fo: usize, dst_idx_phase: &mut [f32]) {
    use std::arch::aarch64::*;
    let rp = row.as_ptr();
    let dp = dst_idx_phase.as_mut_ptr();
    let inv6 = vdupq_n_f32(1.0_f32 / 6.0_f32);
    let eps = vdupq_n_f32(1e-12_f32);
    for idx in 0..n_fo {
        let mut s = [vdupq_n_f32(0.0); 8];
        for j in 0..6 {
            let base = (idx + j) * 32;
            for q in 0..8 {
                let v = vld1q_f32(rp.add(base + q * 4));
                s[q] = vfmaq_f32(s[q], v, v);
            }
        }
        let d_base = idx * 32;
        for q in 0..8 {
            vst1q_f32(dp.add(d_base + q * 4), vaddq_f32(vsqrtq_f32(vmulq_f32(s[q], inv6)), eps));
        }
    }
}

#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
unsafe fn pqmf32_rms32_subband_wasm_simd128(row: &[f32], n_fo: usize, dst_idx_phase: &mut [f32]) {
    use core::arch::wasm32::*;
    let rp = row.as_ptr();
    let dp = dst_idx_phase.as_mut_ptr();
    let inv6 = f32x4_splat(1.0_f32 / 6.0_f32);
    let eps = f32x4_splat(1e-12_f32);
    for idx in 0..n_fo {
        let mut s = [f32x4_splat(0.0); 8];
        for j in 0..6 {
            let base = (idx + j) * 32;
            for q in 0..8 {
                let v = v128_load(rp.add(base + q * 4) as *const v128);
                s[q] = f32x4_add(s[q], f32x4_mul(v, v));
            }
        }
        let d_base = idx * 32;
        for q in 0..8 {
            v128_store(
                dp.add(d_base + q * 4) as *mut v128,
                f32x4_add(f32x4_sqrt(f32x4_mul(s[q], inv6)), eps),
            );
        }
    }
}

/// Returns `m_frames` for PQMF-576 MDCT-36 if `m_sub_total` is long enough.
fn pqmf_576_m_frames(m_sub_total: usize) -> Option<usize> {
    if m_sub_total < 36 {
        return None;
    }
    let w_len = m_sub_total - 35;
    let n_avail = (w_len / 18) * 18;
    if n_avail < 18 * 10 {
        return None;
    }
    Some(n_avail / 18)
}

/// Computes one subband's `|MDCT36(dec_all)|` stored as flat `[phase][f][sub_off][k]`
/// (`32 * m_frames * 18 * 18` floats) into a reusable output buffer `out`.
fn compute_pqmf_576_subband_into(
    sb_row: &[f32],
    sb_idx: usize,
    m_sub_total: usize,
    m_frames: usize,
    dec_line: &mut [f32],
    out: &mut Vec<f32>,
) {
    let n_avail = m_frames * 18;
    let sb_stride = n_avail * 18;
    let basis_t = mdct36_basis_t();
    let flip_odd = (sb_idx & 1) != 0;
    out.resize(32 * sb_stride, 0.0_f32);

    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    let use_avx2 = crate::fft::cpu_has_avx2_fma();
    #[cfg(target_arch = "aarch64")]
    let use_neon = crate::fft::cpu_has_neon();

    for phase in 0..32 {
        if flip_odd {
            for m in 0..m_sub_total {
                let v = sb_row[m * 32 + phase];
                dec_line[m] = if (m & 1) != 0 { -v } else { v };
            }
        } else {
            for m in 0..m_sub_total {
                dec_line[m] = sb_row[m * 32 + phase];
            }
        }
        let out_base = phase * sb_stride;
        let out_slice = &mut out[out_base..out_base + sb_stride];
        #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
        if use_avx2 {
            // SAFETY: guarded by runtime CPU feature detection (`avx2` + `fma`).
            unsafe {
                pqmf_mdct36_line_avx2(dec_line, basis_t, out_slice, n_avail);
            }
            continue;
        }
        #[cfg(target_arch = "aarch64")]
        if use_neon {
            // SAFETY: guarded by runtime CPU feature detection (`neon`).
            unsafe {
                pqmf_mdct36_line_neon(dec_line, basis_t, out_slice, n_avail);
            }
            continue;
        }
        #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
        {
            // SAFETY: compile-time `target_feature = "simd128"` active.
            unsafe {
                pqmf_mdct36_line_wasm_simd128(dec_line, basis_t, out_slice, n_avail);
            }
            continue;
        }
        #[allow(unreachable_code)]
        pqmf_mdct36_line_scalar(dec_line, basis_t, out_slice, n_avail);
    }
}

/// Computes per-subband `|MDCT36(dec_all)|` buffers for a non-cached subband slice.
fn compute_pqmf_576_coeffs_per_subband_into(
    sb_sh_flat: &[f32],
    sb_len: usize,
    mp3_sbs: &[usize],
    m_sub_total: usize,
    dec_line: &mut Vec<f32>,
    out_bufs: &mut [Vec<f32>],
) -> Option<usize> {
    let m_frames = pqmf_576_m_frames(m_sub_total)?;
    if dec_line.len() < m_sub_total {
        dec_line.resize(m_sub_total, 0.0_f32);
    }
    for (b, &sb_idx) in mp3_sbs.iter().enumerate() {
        let sb_row = &sb_sh_flat[b * sb_len..(b + 1) * sb_len];
        compute_pqmf_576_subband_into(
            sb_row,
            sb_idx,
            m_sub_total,
            m_frames,
            &mut dec_line[..m_sub_total],
            &mut out_bufs[b],
        );
    }
    Some(m_frames)
}

/// Reusable scratch arena shared across codec lattice probes within a track.
struct LatticeWorkspace {
    b8_1024: Dct4Batch8Scratch,
    b8_256: Dct4Batch8Scratch,
    b8_960: Dct4Batch8Scratch,
    b8_2048: Dct4Batch8Scratch,
    scratch_960: Dct4Scratch,
    sp_bufs: [Vec<f32>; 4],
    seg_pad: Vec<f32>,
    seg_fft: Vec<Complex32>,
    prod_buf: Vec<Complex32>,
    conv_buf: Vec<f32>,
    shifted_seg: Vec<Complex32>,
    dec_line_buf: Vec<f32>,
    sb_arr_bufs: [Vec<f32>; 32],
    sb_arr_valid: [bool; 32],
    sb_mdct_bufs: [Vec<f32>; 32],
    sb_mdct_valid: [bool; 32],
    sb_sh_flat: Vec<f32>,
    sb_sh_mdct: Vec<Vec<f32>>,
    rms_m: Vec<f32>,
    anchor_m: Vec<f32>,
    pre_celt: Vec<f32>,
    drops_all: Vec<f32>,
    pad_ref: Vec<f32>,
    spec_ref: Vec<Complex32>,
    shifted_spec: Vec<Complex32>,
    ifft_out: Vec<f32>,
    sp_ref: Vec<f32>,
    mono_blk: Vec<f32>,
    opp_blk: Vec<f32>,
    mid_blk: Vec<f32>,
    sec_mono: Vec<f32>,
}

impl LatticeWorkspace {
    fn new() -> Self {
        Self {
            b8_1024: dct4_plan_1024().make_batch8_scratch(),
            b8_256: dct4_plan_256().make_batch8_scratch(),
            b8_960: dct4_plan_960().make_batch8_scratch(),
            b8_2048: dct4_plan_2048().make_batch8_scratch(),
            scratch_960: dct4_plan_960().make_scratch(),
            sp_bufs: std::array::from_fn(|_| Vec::new()),
            seg_pad: Vec::new(),
            seg_fft: Vec::new(),
            prod_buf: Vec::new(),
            conv_buf: Vec::new(),
            shifted_seg: Vec::new(),
            dec_line_buf: Vec::new(),
            sb_arr_bufs: std::array::from_fn(|_| Vec::new()),
            sb_arr_valid: [false; 32],
            sb_mdct_bufs: std::array::from_fn(|_| Vec::new()),
            sb_mdct_valid: [false; 32],
            sb_sh_flat: Vec::new(),
            sb_sh_mdct: (0..32).map(|_| Vec::new()).collect(),
            rms_m: Vec::new(),
            anchor_m: Vec::new(),
            pre_celt: Vec::new(),
            drops_all: Vec::new(),
            pad_ref: Vec::new(),
            spec_ref: Vec::new(),
            shifted_spec: Vec::new(),
            ifft_out: Vec::new(),
            sp_ref: Vec::new(),
            mono_blk: Vec::new(),
            opp_blk: Vec::new(),
            mid_blk: Vec::new(),
            sec_mono: Vec::new(),
        }
    }
}

// ─── CORE SINGLE-MODE EVALUATOR ──────────────────────────────────────────────

fn eval_lapped_codec_grid(
    mono: &[f32],
    sr: u32,
    ceiling_hz: Option<f64>,
    skip_celt: bool,
    allow_half_probe: bool,
    allow_wma: bool,
    ws: &mut LatticeWorkspace,
) -> (LatticeResult, LatticeLabOut) {
    #[cfg(feature = "lab-telemetry")]
    let mut lab = LatticeLabTelemetry {
        probe_count: 1,
        ..Default::default()
    };

    if !(41000..=48000).contains(&sr) {
        #[cfg(feature = "lab-telemetry")]
        {
            lab.unsupported_rate_count = 1;
            return (LatticeResult::neutral(), lab);
        }
        #[cfg(not(feature = "lab-telemetry"))]
        return (LatticeResult::neutral(), ());
    }
    if mono.len() < 24576 || std_ddof0_f32(mono) < 1e-4 {
        #[cfg(feature = "lab-telemetry")]
        {
            lab.insufficient_len_count = 1;
            return (LatticeResult::neutral(), lab);
        }
        #[cfg(not(feature = "lab-telemetry"))]
        return (LatticeResult::neutral(), ());
    }

    let nyq = (sr as f64) * 0.5;
    let fullband_mode = ceiling_hz.is_none_or(|c| c >= 17500.0);
    let bands_1024: Vec<(f64, f64)> = if fullband_mode {
        vec![(12000.0, 20500.0_f64.min((sr as f64) * 0.46))]
    } else if let Some(ceil) = ceiling_hz {
        if ceil >= 9500.0 {
            vec![
                (4200.0_f64.max(ceil * 0.48), ceil * 0.90),
                (
                    7000.0_f64.max(ceil * 0.78),
                    20500.0_f64
                        .min((sr as f64) * 0.46)
                        .min(15500.0_f64.max(ceil * 1.25)),
                ),
            ]
        } else {
            #[cfg(feature = "lab-telemetry")]
            return (LatticeResult::neutral(), lab);
            #[cfg(not(feature = "lab-telemetry"))]
            return (LatticeResult::neutral(), ());
        }
    } else {
        #[cfg(feature = "lab-telemetry")]
        return (LatticeResult::neutral(), lab);
        #[cfg(not(feature = "lab-telemetry"))]
        return (LatticeResult::neutral(), ());
    };

    // 1. MDCT-1024 (Vorbis / AAC Sine & KBD alpha=4)
    let mut z1024 = 0.0_f64;
    let mut z1024_trig = 0.0_f64;
    let mut best_1024_cand: Option<(Mdct1024Win, (usize, usize))> = None;
    let mut z1024_mid = 0.0_f64;
    let mut z1024_mid_trig = 0.0_f64;
    let mut best_1024_mid_cand: Option<(Mdct1024Win, (usize, usize))> = None;
    let mut z1024_lo = 0.0_f64;
    let mut seg_1024: Option<&[f32]> = None;

    let n_blocks_1024 = 10usize;
    let needed_1024 = n_blocks_1024 * 1024 + 2048;
    if mono.len() >= needed_1024 {
        let seg = select_continuous_subwindow(mono, needed_1024);
        seg_1024 = Some(seg);
        let n_all_1024 = n_blocks_1024 * 1024;

        let mut valid_slices_1024: Vec<(usize, usize)> = Vec::new();
        for &(f_lo, f_hi) in &bands_1024 {
            let k_lo = ((f_lo / nyq) * 1024.0) as usize;
            let k_hi = ((f_hi / nyq) * 1024.0) as usize;
            if k_hi > k_lo + 8 {
                valid_slices_1024.push((k_lo, k_hi));
            }
        }
        let k_lo_mid = ((8500.0 / nyq) * 1024.0) as usize;
        let k_hi_mid = ((14800.0 / nyq) * 1024.0) as usize;
        let has_mid_slice = fullband_mode && k_hi_mid > k_lo_mid + 8;
        let k_lo_sub = ((3500.0 / nyq) * 1024.0) as usize;
        let k_hi_sub = ((9500.0 / nyq) * 1024.0) as usize;
        let has_sub_slice = fullband_mode && k_hi_sub > k_lo_sub + 8;

        if !valid_slices_1024.is_empty() {
            #[cfg(feature = "lab-telemetry")]
            {
                lab.families_attempted_mask |= 1 << 0;
            }
            let plan_1024 = dct4_plan_1024();
            let n_bands_1024 = valid_slices_1024.len();
            for b_idx in 0..n_bands_1024 {
                ws.sp_bufs[b_idx].resize(n_all_1024, 0.0_f32);
            }
            if has_mid_slice {
                ws.sp_bufs[2].resize(n_all_1024, 0.0_f32);
            }
            if has_sub_slice {
                ws.sp_bufs[3].resize(n_all_1024, 0.0_f32);
            }

            for win_kind in [Mdct1024Win::Vorbis, Mdct1024Win::Kbd, Mdct1024Win::Sine] {
                let w = win_kind.slice();
                for i in (0..n_all_1024).step_by(8) {
                    plan_1024.mdct_sliding_batch8(seg, i, w, &mut ws.b8_1024);
                    for (b_idx, &(k_lo, k_hi)) in valid_slices_1024.iter().enumerate() {
                        let sp = sparsity_batch8(&ws.b8_1024.out, k_lo, k_hi);
                        ws.sp_bufs[b_idx][i..i + 8].copy_from_slice(&sp);
                    }
                    if has_mid_slice {
                        let sp = sparsity_batch8(&ws.b8_1024.out, k_lo_mid, k_hi_mid);
                        ws.sp_bufs[2][i..i + 8].copy_from_slice(&sp);
                    }
                    if has_sub_slice {
                        let sp = sparsity_batch8(&ws.b8_1024.out, k_lo_sub, k_hi_sub);
                        ws.sp_bufs[3][i..i + 8].copy_from_slice(&sp);
                    }
                }

                for b_idx in 0..n_bands_1024 {
                    #[cfg(feature = "lab-telemetry")]
                    {
                        lab.candidate_evals += 1;
                    }
                    let scores_1024 =
                        fold_subgrid_scores(&ws.sp_bufs[b_idx][..n_all_1024], n_blocks_1024, 8, 128);
                    let (z_cand, med_c, mx_c) = robust_z_peak(&scores_1024, 1e-3);
                    if med_c < 0.55 && (mx_c - med_c) >= 0.008 {
                        z1024 = z1024.max(z_cand);
                    }
                    let pair_1024 = pair_roll_neg1(&scores_1024);
                    let (z_p, med_p, mx_p) = robust_z_peak(&pair_1024, 1e-3);
                    let cand_trig = f64::max(
                        if med_c < 0.55 && (mx_c - med_c) >= 0.005 {
                            z_cand
                        } else {
                            0.0
                        },
                        if med_p < 0.55 && (mx_p - med_p) >= 0.005 {
                            z_p
                        } else {
                            0.0
                        },
                    );
                    if cand_trig > z1024_trig {
                        z1024_trig = cand_trig;
                        best_1024_cand = Some((win_kind, valid_slices_1024[b_idx]));
                    }
                    if z1024 >= 10.0 {
                        break;
                    }
                }
                if z1024 >= 10.0 {
                    break;
                }
                if has_mid_slice {
                    #[cfg(feature = "lab-telemetry")]
                    {
                        lab.candidate_evals += 1;
                    }
                    let scores_mid =
                        fold_subgrid_scores(&ws.sp_bufs[2][..n_all_1024], n_blocks_1024, 8, 128);
                    let (z_m, med_m, mx_m) = robust_z_peak(&scores_mid, 1e-3);
                    if med_m < 0.55 && (mx_m - med_m) >= 0.008 {
                        z1024_mid = z1024_mid.max(z_m);
                    }
                    let pair_mid = pair_roll_neg1(&scores_mid);
                    let (z_mp, med_mp, mx_mp) = robust_z_peak(&pair_mid, 1e-3);
                    let cand_mid_trig = f64::max(
                        if med_m < 0.55 && (mx_m - med_m) >= 0.005 {
                            z_m
                        } else {
                            0.0
                        },
                        if med_mp < 0.55 && (mx_mp - med_mp) >= 0.005 {
                            z_mp
                        } else {
                            0.0
                        },
                    );
                    if cand_mid_trig > z1024_mid_trig {
                        z1024_mid_trig = cand_mid_trig;
                        best_1024_mid_cand = Some((win_kind, (k_lo_mid, k_hi_mid)));
                    }
                }
                if has_sub_slice {
                    #[cfg(feature = "lab-telemetry")]
                    {
                        lab.candidate_evals += 1;
                    }
                    let scores_sub =
                        fold_subgrid_scores(&ws.sp_bufs[3][..n_all_1024], n_blocks_1024, 8, 128);
                    let (z_s, med_s, mx_s) = robust_z_peak(&scores_sub, 1e-3);
                    if med_s < 0.55 && (mx_s - med_s) >= 0.012 {
                        z1024_lo = z1024_lo.max(z_s);
                    }
                }
            }
        }
    }

    #[cfg(feature = "lab-telemetry")]
    if (lab.families_attempted_mask & (1 << 0)) != 0 {
        lab.record_best_z(z1024);
        lab.record_best_z(z1024_mid);
        lab.record_best_z(z1024_lo);
    }
    if z1024 >= 10.0 {
        #[cfg(feature = "lab-telemetry")]
        {
            lab.early_return = true;
            lab.early_return_family = Some("MDCT-1024");
            return (LatticeResult::detected(z1024, FAM_MDCT_1024, 0.0), lab);
        }
        #[cfg(not(feature = "lab-telemetry"))]
        return (LatticeResult::detected(z1024, FAM_MDCT_1024, 0.0), ());
    }
    if z1024_mid >= 10.5 {
        #[cfg(feature = "lab-telemetry")]
        {
            lab.early_return = true;
            lab.early_return_family = Some("MDCT-1024");
            return (LatticeResult::detected(z1024_mid, FAM_MDCT_1024, 0.0), lab);
        }
        #[cfg(not(feature = "lab-telemetry"))]
        return (LatticeResult::detected(z1024_mid, FAM_MDCT_1024, 0.0), ());
    }
    if z1024_lo >= 11.5 {
        #[cfg(feature = "lab-telemetry")]
        {
            lab.early_return = true;
            lab.early_return_family = Some("MDCT-1024");
            return (LatticeResult::detected(z1024_lo, FAM_MDCT_1024, 0.0), lab);
        }
        #[cfg(not(feature = "lab-telemetry"))]
        return (LatticeResult::detected(z1024_lo, FAM_MDCT_1024, 0.0), ());
    }

    // 2. PQMF-576 (MP3 hybrid filterbank) & PQMF-32 (Musepack subband frames)
    let mut z576 = 0.0_f64;
    let mut z576_trig = 0.0_f64;
    type Pqmf576GridCand = (Arc<Vec<Vec<Complex32>>>, usize, Vec<usize>);
    let mut best_576_cand: Option<Pqmf576GridCand> = None;
    let mut has_576_fft = false;
    let mut n_fft_576 = 0usize;
    let mut z_mpc = 0.0_f64;

    let n_gran = 32usize;
    let needed_576 = (n_gran + 3) * 576 + 512;
    if mono.len() >= needed_576 {
        let seg = select_continuous_subwindow(mono, needed_576);
        let n_fft = (needed_576 + 512).next_power_of_two();
        let owned_plan_576;
        let plan_576: &RealFftPlan = if n_fft == 32_768 {
            rfft_plan_32768().as_ref()
        } else {
            owned_plan_576 = cached_rfft_plan(n_fft);
            owned_plan_576.as_ref()
        };
        let mut scratch_576 = plan_576.make_scratch();
        let n_bins_576 = n_fft / 2 + 1;
        ws.seg_pad.resize(n_fft, 0.0_f32);
        ws.seg_pad[..needed_576].copy_from_slice(seg);
        ws.seg_pad[needed_576..n_fft].fill(0.0_f32);
        ws.seg_fft.resize(n_bins_576, Complex32::default());
        plan_576.process(&ws.seg_pad[..n_fft], &mut ws.seg_fft[..n_bins_576], &mut scratch_576);

        let mut pqmf_sets: Vec<Vec<usize>> = Vec::new();
        if fullband_mode {
            pqmf_sets.push((19..=29).collect());
            if sr > 44100 || ceiling_hz.is_some_and(|c| c < 0.91 * nyq) {
                let f_mp3_top = 20250.0_f64.min(ceiling_hz.map_or(20250.0, |c| c * 0.96));
                let sb_top_48 = (((f_mp3_top / ((sr as f64) / 64.0)).round_ties_even() as isize) - 1)
                    .clamp(21, 27) as usize;
                let cand_48: Vec<usize> = (sb_top_48 - 7..=sb_top_48).collect();
                if !pqmf_sets.contains(&cand_48) {
                    pqmf_sets.push(cand_48);
                }
            }
        } else {
            for &(_, f_hi) in &bands_1024 {
                let sb_top = ((f_hi / ((sr as f64) / 64.0)) as isize).clamp(14, 29) as usize;
                let cand: Vec<usize> = (sb_top - 7..=sb_top).collect();
                if !pqmf_sets.contains(&cand) {
                    pqmf_sets.push(cand);
                }
            }
        }

        ws.prod_buf.resize(n_bins_576, Complex32::default());
        ws.conv_buf.resize(n_fft, 0.0_f32);
        let sb_len = needed_576 - 511;
        let m_sub_total = sb_len / 32;
        let m_frames_opt = pqmf_576_m_frames(m_sub_total);
        ws.dec_line_buf.resize(m_sub_total, 0.0_f32);
        ws.sb_arr_valid.fill(false);
        ws.sb_mdct_valid.fill(false);

        for sb_set in &pqmf_sets {
            let bank_fft = pqmf_bank_fft(n_fft, sb_set);
            for (b, &sb_id) in sb_set.iter().enumerate() {
                if !ws.sb_arr_valid[sb_id] {
                    complex_mul_slice(
                        &ws.seg_fft[..n_bins_576],
                        &bank_fft[b][..n_bins_576],
                        &mut ws.prod_buf[..n_bins_576],
                    );
                    plan_576.process_inverse(
                        &ws.prod_buf[..n_bins_576],
                        &mut ws.conv_buf[..n_fft],
                        &mut scratch_576,
                    );
                    ws.sb_arr_bufs[sb_id].resize(sb_len, 0.0_f32);
                    ws.sb_arr_bufs[sb_id].copy_from_slice(&ws.conv_buf[511..needed_576]);
                    ws.sb_arr_valid[sb_id] = true;
                }
            }

            let (mp3_sbs, bank_off): (&[usize], usize) = if sb_set.len() == 11 {
                (&sb_set[3..11], 3)
            } else {
                (&sb_set[..], 0)
            };

            if let Some(m_frames) = m_frames_opt {
                #[cfg(feature = "lab-telemetry")]
                {
                    lab.families_attempted_mask |= 1 << 1;
                    lab.candidate_evals += 1;
                }
                for &sb_id in mp3_sbs {
                    if !ws.sb_mdct_valid[sb_id] {
                        compute_pqmf_576_subband_into(
                            &ws.sb_arr_bufs[sb_id],
                            sb_id,
                            m_sub_total,
                            m_frames,
                            &mut ws.dec_line_buf[..m_sub_total],
                            &mut ws.sb_mdct_bufs[sb_id],
                        );
                        ws.sb_mdct_valid[sb_id] = true;
                    }
                }
                let n_sb = mp3_sbs.len();
                let sb_refs: Vec<&[f32]> = mp3_sbs
                    .iter()
                    .map(|&sb_id| ws.sb_mdct_bufs[sb_id].as_slice())
                    .collect();
                let all_sbs: Vec<usize> = (0..n_sb).collect();
                let (z_cur_full, z_tr_full, _, _) =
                    score_pqmf_576_subbands(&sb_refs, &all_sbs, m_frames);
                z576 = z576.max(z_cur_full);
                if z_tr_full > z576_trig {
                    z576_trig = z_tr_full;
                    best_576_cand = Some((Arc::clone(&bank_fft), bank_off, mp3_sbs.to_vec()));
                }

                // Active-subband stopband slicing when 4..7 subbands are active.
                let sb_stride = m_frames * 18 * 18;
                let denom_sb = (32 * sb_stride) as f32;
                let mut sub_rms = vec![0.0_f32; n_sb];
                let mut max_sub_rms = 0.0_f64;
                for s in 0..n_sb {
                    let ss = dot_f32(sb_refs[s], sb_refs[s]);
                    let r = (ss / denom_sb).sqrt();
                    sub_rms[s] = r;
                    if (r as f64) > max_sub_rms {
                        max_sub_rms = r as f64;
                    }
                }
                if max_sub_rms > 0.0 {
                    let thr = 0.05 * max_sub_rms;
                    let active_sbs: Vec<usize> = (0..n_sb)
                        .filter(|&s| (sub_rms[s] as f64) >= thr)
                        .collect();
                    if active_sbs.len() >= 4 && active_sbs.len() < 8 {
                        #[cfg(feature = "lab-telemetry")]
                        {
                            lab.candidate_evals += 1;
                        }
                        let (z_cur_act, z_tr_act, _, _) =
                            score_pqmf_576_subbands(&sb_refs, &active_sbs, m_frames);
                        z576 = z576.max(z_cur_act);
                        if z_tr_act > z576_trig {
                            z576_trig = z_tr_act;
                            best_576_cand = Some((Arc::clone(&bank_fft), bank_off, mp3_sbs.to_vec()));
                        }
                    }
                }
            }

            if z576 >= 12.0 {
                break;
            }

            // PQMF-32 (Musepack 36-sample pure subband frame periodicity, NO odd-sample sign flip).
            let allow_mpc = sb_set.len() == 11
                || (!fullband_mode
                    && sb_set.len() >= 8
                    && ceiling_hz.is_some_and(|c| c >= 13500.0));
            if allow_mpc && m_sub_total >= 36 * 10 {
                let n_sb_mpc = sb_set.len();
                let w_len = m_sub_total - 5;
                let nf_mpc = (w_len / 36) * 36;
                let n_frames_36 = nf_mpc / 36;
                let half_36 = n_frames_36 / 2;
                if n_frames_36 >= 8 && half_36 >= 4 {
                    #[cfg(feature = "lab-telemetry")]
                    {
                        lab.families_attempted_mask |= 1 << 2;
                        lab.candidate_evals += 1;
                    }
                    // `rms_m` laid out `[s][idx][phase]` so all 32 phases are unit-stride contiguous.
                    let n_fo = n_frames_36 * 36;
                    let sb_rms_stride = n_fo * 32;
                    ws.rms_m.resize(n_sb_mpc * sb_rms_stride, 0.0_f32);
                    for (s, &sb_id) in sb_set.iter().enumerate() {
                        let row = &ws.sb_arr_bufs[sb_id];
                        let dst = &mut ws.rms_m[s * sb_rms_stride..(s + 1) * sb_rms_stride];
                        pqmf32_rms32_subband(row, n_fo, dst);
                    }

                    let (anc_end, upp_start) = if n_sb_mpc == 11 { (3, 4) } else { (2, 2) };
                    let n_upp = n_sb_mpc - upp_start;
                    let inv_anc = 1.0_f32 / (anc_end as f32);

                    // `anchor_m` laid out `[idx][phase]` (contiguous across 32 phases).
                    ws.anchor_m.resize(sb_rms_stride, 0.0_f32);
                    for idx in 0..n_fo {
                        let a_off = idx * 32;
                        for p in 0..32 {
                            let mut sum = 0.0_f32;
                            for s in 0..anc_end {
                                sum += ws.rms_m[s * sb_rms_stride + a_off + p];
                            }
                            ws.anchor_m[a_off + p] = sum * inv_anc;
                        }
                    }

                    let anc0_f64: Vec<f64> = (0..n_fo)
                        .map(|idx| ws.anchor_m[idx * 32] as f64)
                        .collect();
                    let p80_anc = percentile_linear(&anc0_f64, 80.0) + 1e-12;

                    let mut valid_u: Vec<(usize, f32)> = Vec::new();
                    let mut u0_f64 = vec![0.0_f64; n_fo];
                    for u in 0..n_upp {
                        let s = upp_start + u;
                        let s_base = s * sb_rms_stride;
                        for idx in 0..n_fo {
                            u0_f64[idx] = ws.rms_m[s_base + idx * 32] as f64;
                        }
                        let p80_u = percentile_linear(&u0_f64, 80.0);
                        let ratio = p80_u / p80_anc;
                        if p80_u > 1e-5 && ratio > 0.015 {
                            valid_u.push((s, ratio as f32));
                        }
                    }
                    let n_valid = valid_u.len();
                    if n_valid >= 2 {
                        let act_thr = p80_anc * 0.15;
                        let mut act_cnt = [[0usize; 36]; 32];
                        let mut hole_cnt = [[0usize; 36]; 32];
                        for f in 0..n_frames_36 {
                            let f_off = f * 36;
                            for off in 0..36 {
                                let idx = f_off + off;
                                let a_row = &ws.anchor_m[idx * 32..idx * 32 + 32];
                                let mut any_act = false;
                                let mut active_mask = 0u32;
                                for phase in 0..32 {
                                    if (a_row[phase] as f64) > act_thr {
                                        act_cnt[phase][off] += 1;
                                        active_mask |= 1u32 << phase;
                                        any_act = true;
                                    }
                                }
                                if any_act {
                                    for &(s, sc) in &valid_u {
                                        let scale_thr = sc * 0.06_f32;
                                        let u_row = &ws.rms_m
                                            [s * sb_rms_stride + idx * 32..s * sb_rms_stride + idx * 32 + 32];
                                        let mut m = active_mask;
                                        while m != 0 {
                                            let phase = m.trailing_zeros() as usize;
                                            m &= m - 1;
                                            if u_row[phase] < a_row[phase] * scale_thr {
                                                hole_cnt[phase][off] += 1;
                                            }
                                        }
                                    }
                                }
                            }
                        }

                        let mut curves_36 = [[0.0_f64; 36]; 32];
                        let mut best_off = 0usize;
                        let mut best_span = -1.0_f64;
                        for phase in 0..32 {
                            let mut mx_c = f64::NEG_INFINITY;
                            let mut mn_c = f64::INFINITY;
                            for off in 0..36 {
                                let denom = (n_valid as f64) * (act_cnt[phase][off].max(1) as f64);
                                let v = (hole_cnt[phase][off] as f64) / denom;
                                curves_36[phase][off] = v;
                                if v > mx_c {
                                    mx_c = v;
                                }
                                if v < mn_c {
                                    mn_c = v;
                                }
                            }
                            let span = mx_c - mn_c;
                            if span > best_span {
                                best_span = span;
                                best_off = phase;
                            }
                        }

                        let c36 = &curves_36[best_off];
                        let mx_m = c36.iter().copied().fold(f64::NEG_INFINITY, f64::max);
                        let mn_m = c36.iter().copied().fold(f64::INFINITY, f64::min);
                        if mx_m >= 0.045 && (mx_m - mn_m) >= 0.035 {
                            let dft_c = rfft_36_zero_mean_f64(c36);
                            let dft_m: [f64; 19] =
                                std::array::from_fn(|k| dft_c[k].0.hypot(dft_c[k].1));
                            let bg_m: Vec<f64> = (0..19)
                                .filter(|k| !matches!(k, 0 | 1 | 2 | 3 | 6))
                                .map(|k| dft_m[k])
                                .collect();
                            let med_bg_raw = median_f64(&bg_m);
                            let med_bg = med_bg_raw + 1e-9;
                            let r1 = dft_m[1] / med_bg;
                            let r2 = dft_m[2] / med_bg;
                            let r3 = dft_m[3] / med_bg;

                            if z576 >= 9.0 && r2 >= 3.5 && dft_m[2] >= dft_m[3] {
                                z576 = z576.max(12.0).max(r1).max(r2);
                                break;
                            } else if r3 >= 5.5 || z576 < 8.5 {
                                let k_win = if dft_m[1] >= dft_m[3] { 1 } else { 3 };
                                let mut act_h1 = [0usize; 36];
                                let mut hole_h1 = [0usize; 36];
                                let mut act_h2 = [0usize; 36];
                                let mut hole_h2 = [0usize; 36];
                                for f in 0..(2 * half_36) {
                                    let f_off = f * 36;
                                    let in_h1 = f < half_36;
                                    for off in 0..36 {
                                        let idx = f_off + off;
                                        let a_val = ws.anchor_m[idx * 32 + best_off];
                                        if (a_val as f64) > act_thr {
                                            if in_h1 {
                                                act_h1[off] += 1;
                                            } else {
                                                act_h2[off] += 1;
                                            }
                                            for &(s, sc) in &valid_u {
                                                let u_val = ws.rms_m
                                                    [s * sb_rms_stride + idx * 32 + best_off];
                                                if u_val < a_val * sc * 0.06_f32 {
                                                    if in_h1 {
                                                        hole_h1[off] += 1;
                                                    } else {
                                                        hole_h2[off] += 1;
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                                let mut c_h1 = [0.0_f64; 36];
                                let mut c_h2 = [0.0_f64; 36];
                                for off in 0..36 {
                                    c_h1[off] = (hole_h1[off] as f64)
                                        / ((n_valid as f64) * (act_h1[off].max(1) as f64));
                                    c_h2[off] = (hole_h2[off] as f64)
                                        / ((n_valid as f64) * (act_h2[off].max(1) as f64));
                                }
                                let dft_h1 = rfft_36_zero_mean_f64(&c_h1);
                                let dft_h2 = rfft_36_zero_mean_f64(&c_h2);
                                let amp_h1: [f64; 19] =
                                    std::array::from_fn(|k| dft_h1[k].0.hypot(dft_h1[k].1));
                                let amp_h2: [f64; 19] =
                                    std::array::from_fn(|k| dft_h2[k].0.hypot(dft_h2[k].1));

                                if amp_h1[k_win] > 1e-6 && amp_h2[k_win] > 1e-6 {
                                    let ang1 = dft_h1[k_win].1.atan2(dft_h1[k_win].0);
                                    let ang2 = dft_h2[k_win].1.atan2(dft_h2[k_win].0);
                                    let phase_coh = (ang1 - ang2).cos();
                                    let bg_h1: Vec<f64> = (0..19)
                                        .filter(|k| !matches!(k, 0 | 1 | 2 | 3 | 6))
                                        .map(|k| amp_h1[k])
                                        .collect();
                                    let bg_h2: Vec<f64> = (0..19)
                                        .filter(|k| !matches!(k, 0 | 1 | 2 | 3 | 6))
                                        .map(|k| amp_h2[k])
                                        .collect();
                                    let r_h1 = amp_h1[k_win] / median_f64(&bg_h1).max(1e-3);
                                    let r_h2 = amp_h2[k_win] / median_f64(&bg_h2).max(1e-3);
                                    let abs_bg: Vec<f64> =
                                        bg_m.iter().map(|&v| (v - med_bg_raw).abs()).collect();
                                    let mad_bg = median_f64(&abs_bg);
                                    let iqr_bg = (percentile_linear(&bg_m, 75.0)
                                        - percentile_linear(&bg_m, 25.0))
                                        / 1.349;
                                    let scale_bg = (1.4826 * mad_bg)
                                        .max(0.5 * iqr_bg)
                                        .max(0.5 * med_bg_raw)
                                        .max(1e-3);
                                    let z_mpc_rob = (dft_m[k_win] - med_bg_raw) / scale_bg;
                                    let r_mpc_floored = dft_m[k_win] / med_bg_raw.max(1e-3);
                                    if phase_coh >= 0.70
                                        && r_h1.min(r_h2) >= 3.5
                                        && r_mpc_floored >= 7.5
                                        && z_mpc_rob >= 8.0
                                    {
                                        z_mpc = z_mpc.max(z_mpc_rob.min(r_mpc_floored));
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        has_576_fft = true;
        n_fft_576 = n_fft;
    }

    #[cfg(feature = "lab-telemetry")]
    {
        if (lab.families_attempted_mask & (1 << 1)) != 0 {
            lab.record_best_z(z576);
        }
        if (lab.families_attempted_mask & (1 << 2)) != 0 {
            lab.record_best_z(z_mpc);
        }
    }
    if z576 >= 12.0 {
        #[cfg(feature = "lab-telemetry")]
        {
            lab.early_return = true;
            lab.early_return_family = Some("PQMF-576");
            return (LatticeResult::detected(z576, FAM_PQMF_576, 0.0), lab);
        }
        #[cfg(not(feature = "lab-telemetry"))]
        return (LatticeResult::detected(z576, FAM_PQMF_576, 0.0), ());
    }

    // 2b. MDCT-512 (ATSC A/52 AC-3 / E-AC-3, KBD alpha=5, 256-sample hop).
    let mut z512 = 0.0_f64;
    let mut z512_trig = 0.0_f64;
    let mut best_512_cand: Option<(usize, usize)> = None;
    let mut seg_512_ref: Option<&[f32]> = None;

    let n_blocks_512 = 32usize;
    let needed_512 = n_blocks_512 * 256 + 512;
    if mono.len() >= needed_512 {
        let f_top_512 = 20200.0_f64.min(match ceiling_hz {
            Some(c) if c < 18000.0 => c * 0.94,
            _ => 20200.0,
        });
        let bands_512 = [
            (6000.0_f64.max(f_top_512 * 0.55), f_top_512),
            (9000.0_f64.max(f_top_512 * 0.72), f_top_512),
        ];
        let mut valid_slices_512: Vec<(usize, usize)> = Vec::new();
        for &(f_lo_5, f_hi_5) in &bands_512 {
            let k_lo_5 = ((f_lo_5 / nyq) * 256.0) as usize;
            let k_hi_5 = ((f_hi_5 / nyq) * 256.0) as usize;
            if k_hi_5 > k_lo_5 + 12 {
                valid_slices_512.push((k_lo_5, k_hi_5));
            }
        }
        if !valid_slices_512.is_empty() {
            #[cfg(feature = "lab-telemetry")]
            {
                lab.families_attempted_mask |= 1 << 3;
            }
            let seg = select_continuous_subwindow(mono, needed_512);
            seg_512_ref = Some(seg);
            let n_all_512 = n_blocks_512 * 256;
            let w_512 = kbd_512_ac3();
            let plan_256 = dct4_plan_256();
            let n_b5 = valid_slices_512.len();
            for b_idx in 0..n_b5 {
                ws.sp_bufs[b_idx].resize(n_all_512, 0.0_f32);
            }
            for i in (0..n_all_512).step_by(8) {
                plan_256.mdct_sliding_batch8(seg, i, w_512, &mut ws.b8_256);
                for (b_idx, &(k_lo_5, k_hi_5)) in valid_slices_512.iter().enumerate() {
                    let sp = sparsity_batch8(&ws.b8_256.out, k_lo_5, k_hi_5);
                    ws.sp_bufs[b_idx][i..i + 8].copy_from_slice(&sp);
                }
            }

            let inv_b = 1.0_f32 / (n_blocks_512 as f32);
            let mut scores_512 = [0.0_f64; 256];
            for b_idx in 0..n_b5 {
                #[cfg(feature = "lab-telemetry")]
                {
                    lab.candidate_evals += 1;
                }
                let sp_all_5 = &ws.sp_bufs[b_idx][..n_all_512];
                for o in 0..256 {
                    let mut sum = 0.0_f32;
                    for b in 0..n_blocks_512 {
                        sum += sp_all_5[b * 256 + o];
                    }
                    scores_512[o] = (sum * inv_b) as f64;
                }
                let (z_cand_5, med_5, mx_5) = robust_z_peak(&scores_512, 1e-3);
                if med_5 < 0.65 && (mx_5 - med_5) >= 0.008 {
                    z512 = z512.max(z_cand_5);
                }
                let pair_512 = pair_roll_neg1(&scores_512);
                let (z_p5, med_p5, mx_p5) = robust_z_peak(&pair_512, 1e-3);
                let cand_5_tr = f64::max(
                    if med_5 < 0.65 && (mx_5 - med_5) >= 0.006 {
                        z_cand_5
                    } else {
                        0.0
                    },
                    if med_p5 < 0.65 && (mx_p5 - med_p5) >= 0.006 {
                        z_p5
                    } else {
                        0.0
                    },
                );
                if cand_5_tr > z512_trig {
                    z512_trig = cand_5_tr;
                    best_512_cand = Some(valid_slices_512[b_idx]);
                }
                if z512 >= 10.0 {
                    break;
                }
            }
        }
    }

    #[cfg(feature = "lab-telemetry")]
    if (lab.families_attempted_mask & (1 << 3)) != 0 {
        lab.record_best_z(z512);
    }
    if z512 >= 10.0 {
        #[cfg(feature = "lab-telemetry")]
        {
            lab.early_return = true;
            lab.early_return_family = Some("MDCT-512");
            return (LatticeResult::detected(z512, FAM_MDCT_512_AC3, 0.0), lab);
        }
        #[cfg(not(feature = "lab-telemetry"))]
        return (LatticeResult::detected(z512, FAM_MDCT_512_AC3, 0.0), ());
    }

    if z_mpc >= 7.5 {
        #[cfg(feature = "lab-telemetry")]
        {
            lab.early_return = true;
            lab.early_return_family = Some("PQMF-32");
            return (LatticeResult::detected(z_mpc, FAM_PQMF_32, 0.0), lab);
        }
        #[cfg(not(feature = "lab-telemetry"))]
        return (LatticeResult::detected(z_mpc, FAM_PQMF_32, 0.0), ());
    }

    // 3. CELT-960 (Opus 20.00 kHz TDAC stopband boundary cancellation)
    let mut z_opus = 0.0_f64;
    let mut z_opus_sub = 0.0_f64;
    let n_blocks_opus = 14usize;
    let need_48 = 16000usize;
    let need_src = (need_48 * (sr as usize)) / 48000;
    if !skip_celt
        && (fullband_mode || ceiling_hz.is_some_and(|c| c >= 14500.0))
        && mono.len() >= need_src
        && (sr == 44100 || sr == 48000)
    {
        let w_celt = celt_1920();
        let plan_960 = dct4_plan_960();
        let mut folded = [0.0_f32; 960];
        let mut mdct_out = [0.0_f32; 960];
        let req_len = n_blocks_opus * 960 + 1920;

        for seg_src in select_hf_subwindow_candidates(mono, need_src, 3) {
            let mono_48_owned;
            let mono_48: &[f32] = if sr == 44100 {
                mono_48_owned = resample_celt_44k_to_48k_slice(seg_src, 320, req_len);
                &mono_48_owned
            } else {
                &seg_src[..seg_src.len().min(req_len)]
            };
            if mono_48.len() < req_len {
                continue;
            }
            #[cfg(feature = "lab-telemetry")]
            {
                lab.families_attempted_mask |= 1 << 4;
                lab.candidate_evals += 1;
                if lab.celt_coarse_gate_passed.is_none() {
                    lab.celt_coarse_gate_passed = Some(false);
                }
            }
            ws.pre_celt.resize(mono_48.len(), 0.0_f32);
            ws.pre_celt[0] = mono_48[0];
            for i in 1..mono_48.len() {
                ws.pre_celt[i] = mono_48[i] - 0.85_f32 * mono_48[i - 1];
            }

            // Fast coarse gate on 14 frames strided by 960.
            let mut ep0_sum = 0.0_f32;
            let mut es0_sum = 0.0_f32;
            let mut emid0_sum = 0.0_f32;
            for b in 0..n_blocks_opus {
                let off = b * 960;
                fast_mdct_frame(
                    &ws.pre_celt[off..off + 1920],
                    w_celt,
                    plan_960,
                    &mut folded,
                    &mut mdct_out,
                    &mut ws.scratch_960,
                );
                for k in 704..796 {
                    ep0_sum += mdct_out[k] * mdct_out[k];
                }
                for k in 802..870 {
                    es0_sum += mdct_out[k] * mdct_out[k];
                }
                for k in 160..440 {
                    emid0_sum += mdct_out[k] * mdct_out[k];
                }
            }
            let ep0 = (ep0_sum / ((n_blocks_opus * (796 - 704)) as f32)) as f64 + 1e-28;
            let es0 = (es0_sum / ((n_blocks_opus * (870 - 802)) as f32)) as f64 + 1e-28;
            let emid0 = (emid0_sum / ((n_blocks_opus * (440 - 160)) as f32)) as f64 + 1e-28;

            if 10.0 * (ep0 / es0).log10() >= 15.0 && ep0 > emid0 * 1e-4 && ep0 > 1e-9 {
                #[cfg(feature = "lab-telemetry")]
                {
                    lab.celt_coarse_gate_passed = Some(true);
                }
                let n_all = n_blocks_opus * 960;
                ws.drops_all.resize(n_all, 0.0_f32);
                let inv_pass = 1.0_f32 / ((796 - 704) as f32);
                let inv_stop = 1.0_f32 / ((870 - 802) as f32);
                for i in (0..n_all).step_by(8) {
                    plan_960.mdct_sliding_batch8(
                        &ws.pre_celt[..mono_48.len()],
                        i,
                        w_celt,
                        &mut ws.b8_960,
                    );
                    let mut p_s = [0.0_f32; 8];
                    for row in &ws.b8_960.out[704..796] {
                        for l in 0..8 {
                            p_s[l] += row[l] * row[l];
                        }
                    }
                    let mut s_s = [0.0_f32; 8];
                    for row in &ws.b8_960.out[802..870] {
                        for l in 0..8 {
                            s_s[l] += row[l] * row[l];
                        }
                    }
                    for l in 0..8 {
                        let e_pass = p_s[l] * inv_pass + 1e-28_f32;
                        let e_stop = s_s[l] * inv_stop + 1e-28_f32;
                        ws.drops_all[i + l] = 10.0_f32 * (e_pass / e_stop).log10();
                    }
                }
                let grid_d = fold_subgrid_scores(&ws.drops_all[..n_all], n_blocks_opus, 8, 120);
                let (z_cand_opus, med_d, mx_d) = robust_z_peak(&grid_d, 0.25);
                #[cfg(feature = "lab-telemetry")]
                {
                    if let Some(zc) = opt_finite(z_cand_opus, &mut lab.non_finite_count) {
                        lab.celt_raw_z = max_opt_f64(lab.celt_raw_z, Some(zc));
                        lab.best_z_unclipped = max_opt_f64(lab.best_z_unclipped, Some(zc));
                    }
                }
                if (mx_d >= 38.0 && (mx_d - med_d) >= 6.0)
                    || (mx_d >= 26.0 && (mx_d - med_d) >= 2.6 && z_cand_opus >= 6.2)
                {
                    z_opus = z_opus.max(z_cand_opus);
                    if z_opus >= 6.2 {
                        break;
                    }
                } else if mx_d >= 24.0 && (mx_d - med_d) >= 2.0 {
                    z_opus_sub = z_opus_sub.max(z_cand_opus.min(6.0));
                }
            }
        }
    }

    #[cfg(feature = "lab-telemetry")]
    if lab.celt_coarse_gate_passed.is_some() {
        let celt_z_cur = z_opus.max(z_opus_sub);
        if let Some(cz) = opt_finite(celt_z_cur, &mut lab.non_finite_count) {
            lab.celt_reported_z = max_opt_f64(lab.celt_reported_z, Some(round_half_even(cz, 2)));
        }
    }

    if z_opus >= 6.2 {
        #[cfg(feature = "lab-telemetry")]
        {
            lab.early_return = true;
            lab.early_return_family = Some("CELT-960");
            return (LatticeResult::detected(z_opus, FAM_CELT_960, z_opus), lab);
        }
        #[cfg(not(feature = "lab-telemetry"))]
        return (LatticeResult::detected(z_opus, FAM_CELT_960, z_opus), ());
    }

    let celt_now = z_opus.max(z_opus_sub);

    // 3b. MDCT-2048 (WMAv2 4096-sample Sine window, 2048-sample hop, 128-sample subgrid).
    if allow_wma {
        let n_blocks_2048 = 6usize;
        let needed_2048 = n_blocks_2048 * 2048 + 4096;
        if mono.len() >= needed_2048 {
            let bands_2048 = if fullband_mode {
                [
                    (6000.0, 14000.0),
                    (10000.0, 19800.0_f64.min((sr as f64) * 0.46)),
                ]
            } else {
                let ceil = ceiling_hz.unwrap_or(17500.0);
                [
                    (3200.0_f64.max(ceil * 0.38), ceil * 0.90),
                    (
                        6000.0_f64.max(ceil * 0.65),
                        19800.0_f64
                            .min((sr as f64) * 0.46)
                            .min(14500.0_f64.max(ceil * 1.15)),
                    ),
                ]
            };
            let mut valid_slices_2048: Vec<(usize, usize)> = Vec::new();
            for &(f_lo_w, f_hi_w) in &bands_2048 {
                let k_lo_w = ((f_lo_w / nyq) * 2048.0) as usize;
                let k_hi_w = ((f_hi_w / nyq) * 2048.0) as usize;
                if k_hi_w > k_lo_w + 16 {
                    valid_slices_2048.push((k_lo_w, k_hi_w));
                }
            }
            if !valid_slices_2048.is_empty() {
                #[cfg(feature = "lab-telemetry")]
                {
                    lab.families_attempted_mask |= 1 << 5;
                    lab.wma_eligible = true;
                    lab.wma_ran = true;
                }
                let seg_2048 = select_continuous_subwindow(mono, needed_2048);
                let n_all_2048 = n_blocks_2048 * 2048;
                let w_2048 = sine_4096();
                let plan_2048 = dct4_plan_2048();
                let n_bw = valid_slices_2048.len();
                for b_idx in 0..n_bw {
                    ws.sp_bufs[b_idx].resize(n_all_2048, 0.0_f32);
                }

                for i in (0..n_all_2048).step_by(8) {
                    plan_2048.mdct_sliding_batch8(seg_2048, i, w_2048, &mut ws.b8_2048);
                    for (b_idx, &(k_lo_w, k_hi_w)) in valid_slices_2048.iter().enumerate() {
                        let sp = sparsity_batch8(&ws.b8_2048.out, k_lo_w, k_hi_w);
                        ws.sp_bufs[b_idx][i..i + 8].copy_from_slice(&sp);
                    }
                }

                let mut z2048 = 0.0_f64;
                #[cfg(feature = "lab-telemetry")]
                let mut wma_guard_acc = false;
                let inv_b = 1.0_f32 / (n_blocks_2048 as f32);
                let mut sc_raw = vec![0.0_f64; 2048];
                for b_idx in 0..n_bw {
                    #[cfg(feature = "lab-telemetry")]
                    {
                        lab.candidate_evals += 1;
                    }
                    let sp_all_w = &ws.sp_bufs[b_idx][..n_all_2048];
                    let sc_128 = fold_subgrid_scores(sp_all_w, n_blocks_2048, 16, 128);
                    let (z_w128, med_w128, mx_w128) = robust_z_peak(&sc_128, 1e-3);
                    #[cfg(feature = "lab-telemetry")]
                    if let Some(zw) = opt_finite(z_w128, &mut lab.non_finite_count) {
                        lab.wma_raw_z = max_opt_f64(lab.wma_raw_z, Some(zw));
                    }
                    if med_w128 < 0.55 && (mx_w128 - med_w128) >= 0.018 {
                        z2048 = z2048.max(z_w128);
                        #[cfg(feature = "lab-telemetry")]
                        {
                            wma_guard_acc = true;
                        }
                    }
                    for o in 0..2048 {
                        let mut sum = 0.0_f32;
                        for b in 0..n_blocks_2048 {
                            sum += sp_all_w[b * 2048 + o];
                        }
                        sc_raw[o] = (sum * inv_b) as f64;
                    }
                    let (z_wraw, med_wraw, mx_wraw) = robust_z_peak(&sc_raw, 1e-3);
                    #[cfg(feature = "lab-telemetry")]
                    if let Some(zw) = opt_finite(z_wraw, &mut lab.non_finite_count) {
                        lab.wma_raw_z = max_opt_f64(lab.wma_raw_z, Some(zw));
                    }
                    if med_wraw < 0.55 && (mx_wraw - med_wraw) >= 0.025 {
                        z2048 = z2048.max(z_wraw);
                        #[cfg(feature = "lab-telemetry")]
                        {
                            wma_guard_acc = true;
                        }
                    }
                    #[cfg(feature = "lab-telemetry")]
                    {
                        lab.wma_guard_passed =
                            Some(lab.wma_guard_passed.unwrap_or(false) || wma_guard_acc);
                        if let Some(zw) = opt_finite(z2048, &mut lab.non_finite_count) {
                            lab.wma_z = max_opt_f64(lab.wma_z, Some(zw));
                            lab.best_z_unclipped = max_opt_f64(lab.best_z_unclipped, Some(zw));
                        }
                    }
                    if z2048 >= 12.0 {
                        #[cfg(feature = "lab-telemetry")]
                        {
                            lab.early_return = true;
                            lab.early_return_family = Some("MDCT-2048");
                            return (
                                LatticeResult::detected(z2048, FAM_MDCT_2048_WMA, celt_now),
                                lab,
                            );
                        }
                        #[cfg(not(feature = "lab-telemetry"))]
                        return (LatticeResult::detected(z2048, FAM_MDCT_2048_WMA, celt_now), ());
                    }
                }
            }
        }
    }

    // 4. Selective fractional-sample TDAC refinement (P1-1 v2).
    let frac_shifts = [-0.25_f64, 0.25_f64, 0.50_f64];

    if let (Some((w_best, (k_lo_b, k_hi_b))), Some(seg_1024_s)) = (best_1024_cand, seg_1024) {
        if allow_half_probe || (5.0..10.0).contains(&z1024) || z1024_trig >= 4.7 {
            let n_blk_ref = 10usize;
            let n_all_ref = n_blk_ref * 1024;
            let need_ref = n_all_ref + 2048;
            let s_ref_base = &seg_1024_s[..need_ref];
            let n_fft_r = (need_ref + 256).max(2).next_power_of_two();
            let plan_r = cached_rfft_plan(n_fft_r);
            let mut scratch_r = plan_r.make_scratch();
            let n_bins_r = n_fft_r / 2 + 1;
            ws.pad_ref.resize(n_fft_r, 0.0_f32);
            ws.pad_ref[..need_ref].copy_from_slice(s_ref_base);
            ws.pad_ref[need_ref..n_fft_r].fill(0.0_f32);
            ws.spec_ref.resize(n_bins_r, Complex32::default());
            plan_r.process(&ws.pad_ref[..n_fft_r], &mut ws.spec_ref[..n_bins_r], &mut scratch_r);
            ws.shifted_spec.resize(n_bins_r, Complex32::default());
            ws.ifft_out.resize(n_fft_r, 0.0_f32);

            let mut z1024_ref = 0.0_f64;
            if allow_half_probe {
                // Step A: single +0.50 sample KBD probe at full 10-block SNR.
                let s_half = shift_from_spec(
                    &ws.spec_ref[..n_bins_r],
                    n_fft_r,
                    need_ref,
                    0.50,
                    &plan_r,
                    &mut scratch_r,
                    &mut ws.shifted_spec[..n_bins_r],
                    &mut ws.ifft_out[..n_fft_r],
                );
                let (z_half, mut z_half_trig) = score_mdct1024_slice_ref(
                    &s_half,
                    Mdct1024Win::Kbd.slice(),
                    k_lo_b,
                    k_hi_b,
                    n_blk_ref,
                    ws,
                );
                #[cfg(feature = "lab-telemetry")]
                {
                    lab.candidate_evals += 1;
                    lab.record_best_z(z_half);
                }
                if z_half >= 10.5 {
                    #[cfg(feature = "lab-telemetry")]
                    {
                        lab.early_return = true;
                        lab.early_return_family = Some("MDCT-1024");
                        return (LatticeResult::detected(z_half, FAM_MDCT_1024, celt_now), lab);
                    }
                    #[cfg(not(feature = "lab-telemetry"))]
                    return (LatticeResult::detected(z_half, FAM_MDCT_1024, celt_now), ());
                }
                z1024_ref = z1024_ref.max(z_half);
                if (6.0..10.5).contains(&z_half) {
                    for w_alt in [Mdct1024Win::Vorbis, Mdct1024Win::Sine] {
                        let (z_alt, z_alt_trig) = score_mdct1024_slice_ref(
                            &s_half,
                            w_alt.slice(),
                            k_lo_b,
                            k_hi_b,
                            n_blk_ref,
                            ws,
                        );
                        z_half_trig = z_half_trig.max(z_alt_trig);
                        z1024_ref = z1024_ref.max(z_alt);
                        #[cfg(feature = "lab-telemetry")]
                        {
                            lab.candidate_evals += 1;
                            lab.record_best_z(z1024_ref);
                        }
                        if z1024_ref >= 10.5 {
                            #[cfg(feature = "lab-telemetry")]
                            {
                                lab.early_return = true;
                                lab.early_return_family = Some("MDCT-1024");
                                return (
                                    LatticeResult::detected(z1024_ref, FAM_MDCT_1024, celt_now),
                                    lab,
                                );
                            }
                            #[cfg(not(feature = "lab-telemetry"))]
                            return (LatticeResult::detected(z1024_ref, FAM_MDCT_1024, celt_now), ());
                        }
                    }
                }
                // Step B: selective +/-0.25 sample refinement.
                if z1024_trig.max(z_half_trig) >= 4.5 || (5.0..10.0).contains(&z1024) {
                    let mut q_wins = vec![Mdct1024Win::Kbd];
                    if w_best != Mdct1024Win::Kbd && z1024_trig >= 4.7 {
                        q_wins.push(w_best);
                    }
                    let mut z_q_best = 0.0_f64;
                    let mut best_sh_sig: Option<Vec<f32>> = None;
                    for &delta in &[-0.25_f64, 0.25_f64] {
                        let s_sh = shift_from_spec(
                            &ws.spec_ref[..n_bins_r],
                            n_fft_r,
                            need_ref,
                            delta,
                            &plan_r,
                            &mut scratch_r,
                            &mut ws.shifted_spec[..n_bins_r],
                            &mut ws.ifft_out[..n_fft_r],
                        );
                        for &w_try in &q_wins {
                            let (z_sh, _) = score_mdct1024_slice_ref(
                                &s_sh,
                                w_try.slice(),
                                k_lo_b,
                                k_hi_b,
                                n_blk_ref,
                                ws,
                            );
                            if z_sh > z_q_best {
                                z_q_best = z_sh;
                                best_sh_sig = Some(s_sh.clone());
                            }
                            z1024_ref = z1024_ref.max(z_sh);
                            #[cfg(feature = "lab-telemetry")]
                            {
                                lab.candidate_evals += 1;
                                lab.record_best_z(z1024_ref);
                            }
                            if z1024_ref >= 10.5 {
                                #[cfg(feature = "lab-telemetry")]
                                {
                                    lab.early_return = true;
                                    lab.early_return_family = Some("MDCT-1024");
                                    return (
                                        LatticeResult::detected(z1024_ref, FAM_MDCT_1024, celt_now),
                                        lab,
                                    );
                                }
                                #[cfg(not(feature = "lab-telemetry"))]
                                return (
                                    LatticeResult::detected(z1024_ref, FAM_MDCT_1024, celt_now),
                                    (),
                                );
                            }
                        }
                    }
                    if let Some(ref b_sig) = best_sh_sig {
                        if (6.0..10.5).contains(&z_q_best) {
                            for w_alt in
                                [Mdct1024Win::Vorbis, Mdct1024Win::Kbd, Mdct1024Win::Sine]
                            {
                                if q_wins.contains(&w_alt) {
                                    continue;
                                }
                                let (z_sh, _) = score_mdct1024_slice_ref(
                                    b_sig,
                                    w_alt.slice(),
                                    k_lo_b,
                                    k_hi_b,
                                    n_blk_ref,
                                    ws,
                                );
                                z1024_ref = z1024_ref.max(z_sh);
                                #[cfg(feature = "lab-telemetry")]
                                {
                                    lab.candidate_evals += 1;
                                    lab.record_best_z(z1024_ref);
                                }
                                if z1024_ref >= 10.5 {
                                    #[cfg(feature = "lab-telemetry")]
                                    {
                                        lab.early_return = true;
                                        lab.early_return_family = Some("MDCT-1024");
                                        return (
                                            LatticeResult::detected(
                                                z1024_ref,
                                                FAM_MDCT_1024,
                                                celt_now,
                                            ),
                                            lab,
                                        );
                                    }
                                    #[cfg(not(feature = "lab-telemetry"))]
                                    return (
                                        LatticeResult::detected(
                                            z1024_ref,
                                            FAM_MDCT_1024,
                                            celt_now,
                                        ),
                                        (),
                                    );
                                }
                            }
                        }
                    }
                }
            } else {
                let mut best_sh_sig: Option<Vec<f32>> = None;
                for &delta in &frac_shifts {
                    let s_sh = shift_from_spec(
                        &ws.spec_ref[..n_bins_r],
                        n_fft_r,
                        need_ref,
                        delta,
                        &plan_r,
                        &mut scratch_r,
                        &mut ws.shifted_spec[..n_bins_r],
                        &mut ws.ifft_out[..n_fft_r],
                    );
                    let (z_sh, _) = score_mdct1024_slice_ref(
                        &s_sh,
                        w_best.slice(),
                        k_lo_b,
                        k_hi_b,
                        n_blk_ref,
                        ws,
                    );
                    if z_sh > z1024_ref {
                        z1024_ref = z_sh;
                        best_sh_sig = Some(s_sh);
                    }
                    #[cfg(feature = "lab-telemetry")]
                    {
                        lab.candidate_evals += 1;
                        lab.record_best_z(z1024_ref);
                    }
                    if z1024_ref >= 10.5 {
                        #[cfg(feature = "lab-telemetry")]
                        {
                            lab.early_return = true;
                            lab.early_return_family = Some("MDCT-1024");
                            return (
                                LatticeResult::detected(z1024_ref, FAM_MDCT_1024, celt_now),
                                lab,
                            );
                        }
                        #[cfg(not(feature = "lab-telemetry"))]
                        return (LatticeResult::detected(z1024_ref, FAM_MDCT_1024, celt_now), ());
                    }
                }
                if let Some(ref b_sig) = best_sh_sig {
                    if z1024_ref >= 6.0 {
                        for w_alt in [Mdct1024Win::Vorbis, Mdct1024Win::Kbd, Mdct1024Win::Sine] {
                            if w_alt == w_best {
                                continue;
                            }
                            let (z_sh, _) = score_mdct1024_slice_ref(
                                b_sig,
                                w_alt.slice(),
                                k_lo_b,
                                k_hi_b,
                                n_blk_ref,
                                ws,
                            );
                            z1024_ref = z1024_ref.max(z_sh);
                            #[cfg(feature = "lab-telemetry")]
                            {
                                lab.candidate_evals += 1;
                                lab.record_best_z(z1024_ref);
                            }
                            if z1024_ref >= 10.5 {
                                #[cfg(feature = "lab-telemetry")]
                                {
                                    lab.early_return = true;
                                    lab.early_return_family = Some("MDCT-1024");
                                    return (
                                        LatticeResult::detected(
                                            z1024_ref,
                                            FAM_MDCT_1024,
                                            celt_now,
                                        ),
                                        lab,
                                    );
                                }
                                #[cfg(not(feature = "lab-telemetry"))]
                                return (
                                    LatticeResult::detected(
                                        z1024_ref,
                                        FAM_MDCT_1024,
                                        celt_now,
                                    ),
                                    (),
                                );
                            }
                        }
                    }
                }
            }

            if z1024_ref >= 5.0 || !allow_half_probe {
                z1024 = z1024.max(z1024_ref.min(9.9));
            }
        }
    }

    // Sub-splice mid-band MDCT-1024 (8.5-14.8 kHz) fractional TDAC refinement (isolated from best_z).
    if let (Some((w_mid_b, (k_lo_mb, k_hi_mb))), Some(seg_1024_s)) = (best_1024_mid_cand, seg_1024)
    {
        if (5.5..10.5).contains(&z1024_mid) || z1024_mid_trig >= 5.2 {
            let n_blk_mref = if seg_1024_s.len() >= 10 * 1024 + 2048 {
                10usize
            } else {
                6usize
            };
            let n_all_mref = n_blk_mref * 1024;
            let need_mref = n_all_mref + 2048;
            let s_mref_base = &seg_1024_s[..need_mref];
            let n_fft_mr = (need_mref + 256).max(2).next_power_of_two();
            let plan_mr = cached_rfft_plan(n_fft_mr);
            let mut scratch_mr = plan_mr.make_scratch();
            let n_bins_mr = n_fft_mr / 2 + 1;
            ws.pad_ref.resize(n_fft_mr, 0.0_f32);
            ws.pad_ref[..need_mref].copy_from_slice(s_mref_base);
            ws.pad_ref[need_mref..n_fft_mr].fill(0.0_f32);
            ws.spec_ref.resize(n_bins_mr, Complex32::default());
            plan_mr.process(&ws.pad_ref[..n_fft_mr], &mut ws.spec_ref[..n_bins_mr], &mut scratch_mr);
            ws.shifted_spec.resize(n_bins_mr, Complex32::default());
            ws.ifft_out.resize(n_fft_mr, 0.0_f32);

            for &delta in &frac_shifts {
                let s_msh = shift_from_spec(
                    &ws.spec_ref[..n_bins_mr],
                    n_fft_mr,
                    need_mref,
                    delta,
                    &plan_mr,
                    &mut scratch_mr,
                    &mut ws.shifted_spec[..n_bins_mr],
                    &mut ws.ifft_out[..n_fft_mr],
                );
                let (z_msh, _) = score_mdct1024_slice_ref(
                    &s_msh,
                    w_mid_b.slice(),
                    k_lo_mb,
                    k_hi_mb,
                    n_blk_mref,
                    ws,
                );
                #[cfg(feature = "lab-telemetry")]
                {
                    lab.candidate_evals += 1;
                    lab.record_best_z(z_msh);
                }
                if z_msh >= 11.0 {
                    #[cfg(feature = "lab-telemetry")]
                    {
                        lab.early_return = true;
                        lab.early_return_family = Some("MDCT-1024");
                        return (LatticeResult::detected(z_msh, FAM_MDCT_1024, celt_now), lab);
                    }
                    #[cfg(not(feature = "lab-telemetry"))]
                    return (LatticeResult::detected(z_msh, FAM_MDCT_1024, celt_now), ());
                }
            }
        }
    }

    // PQMF-576 fractional refinement.
    if let (Some((bank_fft_arc, bank_off, mp3_sbs)), true) = (best_576_cand, has_576_fft) {
        if n_fft_576 > 0 && ((6.0..12.0).contains(&z576) || z576_trig >= 5.5) {
            let owned_plan_576;
            let plan_576: &RealFftPlan = if n_fft_576 == 32_768 {
                rfft_plan_32768().as_ref()
            } else {
                owned_plan_576 = cached_rfft_plan(n_fft_576);
                owned_plan_576.as_ref()
            };
            let mut scratch_576 = plan_576.make_scratch();
            let n_bins_576 = n_fft_576 / 2 + 1;
            ws.shifted_seg.resize(n_bins_576, Complex32::default());
            ws.prod_buf.resize(n_bins_576, Complex32::default());
            ws.conv_buf.resize(n_fft_576, 0.0_f32);
            let sb_len_sh = needed_576 - 511;
            let n_mp3 = mp3_sbs.len();
            ws.sb_sh_flat.resize(n_mp3 * sb_len_sh, 0.0_f32);
            if ws.sb_sh_mdct.len() < n_mp3 {
                ws.sb_sh_mdct.resize_with(n_mp3, Vec::new);
            }
            let all_sbs: Vec<usize> = (0..n_mp3).collect();
            let mut z576_ref = 0.0_f64;
            let bank_fft_mp3_slice = &bank_fft_arc[bank_off..bank_off + n_mp3];

            for &delta in &frac_shifts {
                let step = -2.0 * PI * delta / (n_fft_576 as f64);
                for k in 0..n_bins_576 {
                    let ang = step * (k as f64);
                    let ph = Complex32::new(ang.cos() as f32, ang.sin() as f32);
                    ws.shifted_seg[k] = ws.seg_fft[k].mul(ph);
                }
                for b in 0..n_mp3 {
                    complex_mul_slice(
                        &ws.shifted_seg[..n_bins_576],
                        &bank_fft_mp3_slice[b][..n_bins_576],
                        &mut ws.prod_buf[..n_bins_576],
                    );
                    plan_576.process_inverse(
                        &ws.prod_buf[..n_bins_576],
                        &mut ws.conv_buf[..n_fft_576],
                        &mut scratch_576,
                    );
                    ws.sb_sh_flat[b * sb_len_sh..(b + 1) * sb_len_sh]
                        .copy_from_slice(&ws.conv_buf[511..needed_576]);
                }
                let m_sub_sh = sb_len_sh / 32;
                if let Some(mf_sh) = compute_pqmf_576_coeffs_per_subband_into(
                    &ws.sb_sh_flat,
                    sb_len_sh,
                    &mp3_sbs,
                    m_sub_sh,
                    &mut ws.dec_line_buf,
                    &mut ws.sb_sh_mdct[..n_mp3],
                ) {
                    let sb_refs: Vec<&[f32]> =
                        ws.sb_sh_mdct[..n_mp3].iter().map(Vec::as_slice).collect();
                    let (z_sh5, _, _, _) = score_pqmf_576_subbands(&sb_refs, &all_sbs, mf_sh);
                    #[cfg(feature = "lab-telemetry")]
                    {
                        lab.candidate_evals += 1;
                    }
                    if z_sh5 > 0.0 {
                        z576_ref = z576_ref.max(z_sh5);
                        #[cfg(feature = "lab-telemetry")]
                        {
                            lab.record_best_z(z576_ref);
                        }
                        if z576_ref >= 12.5 {
                            #[cfg(feature = "lab-telemetry")]
                            {
                                lab.early_return = true;
                                lab.early_return_family = Some("PQMF-576");
                                return (
                                    LatticeResult::detected(z576_ref, FAM_PQMF_576, celt_now),
                                    lab,
                                );
                            }
                            #[cfg(not(feature = "lab-telemetry"))]
                            return (LatticeResult::detected(z576_ref, FAM_PQMF_576, celt_now), ());
                        }
                    }
                }
            }
            z576 = z576.max(z576_ref.min(11.9));
        }
    }

    // MDCT-512 fractional refinement.
    if let (Some((k_lo_5b, k_hi_5b)), Some(seg_512_s)) = (best_512_cand, seg_512_ref) {
        if (5.5..10.5).contains(&z512) || z512_trig >= 5.5 {
            let n_blk_5r = 20usize;
            let n_all_5r = n_blk_5r * 256;
            let need_5r = n_all_5r + 512;
            let s5_base = &seg_512_s[..need_5r];
            let n_fft_5r = (need_5r + 256).max(2).next_power_of_two();
            let plan_5r = cached_rfft_plan(n_fft_5r);
            let mut scratch_5r = plan_5r.make_scratch();
            let n_bins_5r = n_fft_5r / 2 + 1;
            ws.pad_ref.resize(n_fft_5r, 0.0_f32);
            ws.pad_ref[..need_5r].copy_from_slice(s5_base);
            ws.pad_ref[need_5r..n_fft_5r].fill(0.0_f32);
            ws.spec_ref.resize(n_bins_5r, Complex32::default());
            plan_5r.process(&ws.pad_ref[..n_fft_5r], &mut ws.spec_ref[..n_bins_5r], &mut scratch_5r);
            ws.shifted_spec.resize(n_bins_5r, Complex32::default());
            ws.ifft_out.resize(n_fft_5r, 0.0_f32);

            let w_512 = kbd_512_ac3();
            let plan_256 = dct4_plan_256();
            let inv_b = 1.0_f32 / (n_blk_5r as f32);
            let mut z512_ref = 0.0_f64;
            ws.sp_ref.resize(n_all_5r, 0.0_f32);
            let mut sc5_sh = [0.0_f64; 256];

            for &delta in &frac_shifts {
                let s5_sh = shift_from_spec(
                    &ws.spec_ref[..n_bins_5r],
                    n_fft_5r,
                    need_5r,
                    delta,
                    &plan_5r,
                    &mut scratch_5r,
                    &mut ws.shifted_spec[..n_bins_5r],
                    &mut ws.ifft_out[..n_fft_5r],
                );
                for i in (0..n_all_5r).step_by(8) {
                    plan_256.mdct_sliding_batch8(&s5_sh, i, w_512, &mut ws.b8_256);
                    let sp = sparsity_batch8(&ws.b8_256.out, k_lo_5b, k_hi_5b);
                    ws.sp_ref[i..i + 8].copy_from_slice(&sp);
                }
                for o in 0..256 {
                    let mut sum = 0.0_f32;
                    for b in 0..n_blk_5r {
                        sum += ws.sp_ref[b * 256 + o];
                    }
                    sc5_sh[o] = (sum * inv_b) as f64;
                }
                let (z5_sh, med5_sh, mx5_sh) = robust_z_peak(&sc5_sh, 1e-3);
                #[cfg(feature = "lab-telemetry")]
                {
                    lab.candidate_evals += 1;
                }
                if med5_sh < 0.65 && (mx5_sh - med5_sh) >= 0.008 {
                    z512_ref = z512_ref.max(z5_sh);
                    #[cfg(feature = "lab-telemetry")]
                    {
                        lab.record_best_z(z512_ref);
                    }
                    if z512_ref >= 11.0 {
                        #[cfg(feature = "lab-telemetry")]
                        {
                            lab.early_return = true;
                            lab.early_return_family = Some("MDCT-512");
                            return (
                                LatticeResult::detected(z512_ref, FAM_MDCT_512_AC3, celt_now),
                                lab,
                            );
                        }
                        #[cfg(not(feature = "lab-telemetry"))]
                        return (
                            LatticeResult::detected(z512_ref, FAM_MDCT_512_AC3, celt_now),
                            (),
                        );
                    }
                }
            }
            z512 = z512.max(z512_ref.min(9.9));
        }
    }

    let best_z = z1024
        .max(z576)
        .max(z512)
        .max(z_mpc)
        .max(z_opus)
        .max(z_opus_sub);
    let celt_z = z_opus.max(z_opus_sub);
    #[cfg(feature = "lab-telemetry")]
    {
        if lab.candidate_evals > 0 {
            lab.record_best_z(best_z);
        }
    }
    #[cfg(not(feature = "lab-telemetry"))]
    let lab = ();
    (
        LatticeResult {
            detected: false,
            snr: if best_z.is_finite() {
                round_half_even(best_z, 2)
            } else {
                0.0
            },
            family: None,
            celt_snr: if celt_z.is_finite() {
                round_half_even(celt_z, 2)
            } else {
                0.0
            },
        },
        lab,
    )
}

fn detect_lapped_codec_grid(
    mono: &[f32],
    sr: u32,
    ceiling_hz: Option<f64>,
    skip_celt: bool,
    allow_half_probe: bool,
    allow_wma: bool,
    ws: &mut LatticeWorkspace,
) -> (LatticeResult, LatticeLabOut) {
    if !(41000..=48000).contains(&sr) {
        #[cfg(feature = "lab-telemetry")]
        return (
            LatticeResult::neutral(),
            LatticeLabTelemetry {
                state: "not_run",
                skip_reason: Some("unsupported_sample_rate"),
                unsupported_rate_count: 1,
                ..Default::default()
            },
        );
        #[cfg(not(feature = "lab-telemetry"))]
        return (LatticeResult::neutral(), ());
    }
    if ceiling_hz.is_some_and(|c| c < 4500.0) {
        #[cfg(feature = "lab-telemetry")]
        return (
            LatticeResult::neutral(),
            LatticeLabTelemetry {
                state: "not_run",
                skip_reason: Some("low_ceiling"),
                ..Default::default()
            },
        );
        #[cfg(not(feature = "lab-telemetry"))]
        return (LatticeResult::neutral(), ());
    }
    if ceiling_hz.is_none_or(|c| c >= 17500.0) {
        return eval_lapped_codec_grid(
            mono,
            sr,
            ceiling_hz,
            skip_celt,
            allow_half_probe,
            allow_wma,
            ws,
        );
    }
    let eff_ceil = 9500.0_f64.max(ceiling_hz.unwrap_or(9500.0));
    #[allow(unused_mut)]
    let (mut res_adapt, mut lab_adapt) = eval_lapped_codec_grid(
        mono,
        sr,
        Some(eff_ceil),
        skip_celt,
        allow_half_probe,
        allow_wma,
        ws,
    );
    if res_adapt.detected {
        return (res_adapt, lab_adapt);
    }
    let (res_fb, lab_fb) = eval_lapped_codec_grid(mono, sr, None, skip_celt, false, false, ws);
    #[cfg(feature = "lab-telemetry")]
    lab_adapt.merge(&lab_fb);
    #[cfg(not(feature = "lab-telemetry"))]
    let _ = &lab_fb;
    if res_fb.detected {
        return (res_fb, lab_adapt);
    }
    let celt_best = res_adapt.celt_snr.max(res_fb.celt_snr);
    if celt_best > res_adapt.celt_snr {
        res_adapt.celt_snr = round_half_even(celt_best, 2);
    }
    (res_adapt, lab_adapt)
}

// ─── CHANNEL EXTRACTION & POST-STFT PROBES ───────────────────────────────────

fn extract_channel_into(blk: &SelectedBlock, ch: usize, dst: &mut Vec<f32>) {
    dst.clear();
    dst.reserve(blk.n_frames());
    for f in blk.audio.chunks_exact(blk.channels) {
        dst.push(f[ch]);
    }
}

fn dot_f64(sig: &[f32]) -> f64 {
    let mut s = 0.0_f64;
    for &v in sig {
        let vf = v as f64;
        s += vf * vf;
    }
    s
}

/// Post-STFT stage 2: multi-channel / multi-block lapped codec lattice probe (41-48 kHz).
pub(crate) fn probe_lapped_codec_lattice(
    chosen: &[SelectedBlock],
    mc_pair: &[usize],
    sr: u32,
    ceiling_val: i64,
    unclipped_block: Option<(&[f32], usize)>,
) -> Map<String, Value> {
    probe_lapped_codec_lattice_impl(chosen, mc_pair, sr, ceiling_val, unclipped_block).0
}

#[cfg(feature = "lab-telemetry")]
pub(crate) fn probe_lapped_codec_lattice_with_lab(
    chosen: &[SelectedBlock],
    mc_pair: &[usize],
    sr: u32,
    ceiling_val: i64,
    unclipped_block: Option<(&[f32], usize)>,
) -> (Map<String, Value>, LatticeLabTelemetry) {
    probe_lapped_codec_lattice_impl(chosen, mc_pair, sr, ceiling_val, unclipped_block)
}

fn probe_lapped_codec_lattice_impl(
    chosen: &[SelectedBlock],
    mc_pair: &[usize],
    sr: u32,
    ceiling_val: i64,
    unclipped_block: Option<(&[f32], usize)>,
) -> (Map<String, Value>, LatticeLabOut) {
    if chosen.is_empty() {
        #[cfg(feature = "lab-telemetry")]
        return (
            LatticeResult::neutral().to_map(true),
            LatticeLabTelemetry {
                state: "insufficient_data",
                skip_reason: Some("no_chosen_blocks"),
                ..Default::default()
            },
        );
        #[cfg(not(feature = "lab-telemetry"))]
        return (LatticeResult::neutral().to_map(true), ());
    }
    let mut ranked: Vec<&SelectedBlock> = chosen.iter().collect();
    ranked.sort_by(|a, b| {
        let ka = a.n_frames() >= 24576;
        let kb = b.n_frames() >= 24576;
        kb.cmp(&ka).then_with(|| b.e_diff.total_cmp(&a.e_diff))
    });
    let best_blk = ranked[0];
    let ceil_opt = Some(ceiling_val as f64);

    let mut ws = LatticeWorkspace::new();
    let mut has_opp = false;
    let asym_ch;
    let mut el = 0.0_f64;
    let mut er = 0.0_f64;
    if best_blk.channels > 1 && mc_pair.len() >= 2 {
        let c0 = mc_pair[0];
        let c1 = mc_pair[1];
        extract_channel_into(best_blk, c0, &mut ws.mono_blk);
        extract_channel_into(best_blk, c1, &mut ws.opp_blk);
        el = diff_energy_f64(&ws.mono_blk);
        er = diff_energy_f64(&ws.opp_blk);
        asym_ch = (el - er).abs() > 0.25 * el.max(er).max(1e-12);
        if canonical_channel_order(&ws.mono_blk, &ws.opp_blk) == std::cmp::Ordering::Less {
            std::mem::swap(&mut ws.mono_blk, &mut ws.opp_blk);
        }
        has_opp = true;
    } else {
        let ch0 = if best_blk.channels > 1 && !mc_pair.is_empty() {
            mc_pair[0]
        } else {
            0
        };
        extract_channel_into(best_blk, ch0, &mut ws.mono_blk);
        asym_ch = false;
    }

    let mut best_celt_snr = 0.0_f64;
    let mut record = |res: &LatticeResult| {
        if res.celt_snr > best_celt_snr {
            best_celt_snr = res.celt_snr;
        }
    };

    let mono_slice = std::mem::take(&mut ws.mono_blk);
    let (mut lat, mut lab_agg) =
        detect_lapped_codec_grid(&mono_slice, sr, ceil_opt, false, true, true, &mut ws);
    #[cfg(feature = "lab-telemetry")]
    {
        lab_agg.effective_blocks += 1;
    }
    ws.mono_blk = mono_slice;
    record(&lat);

    let equal_energy = (el - er).abs() <= 1e-12 * el.max(er).max(1.0);
    if !lat.detected && has_opp && (asym_ch || lat.snr >= 3.2 || equal_energy) {
        let opp_slice = std::mem::take(&mut ws.opp_blk);
        let (lat_opp, lab_opp) =
            detect_lapped_codec_grid(&opp_slice, sr, ceil_opt, false, false, false, &mut ws);
        #[cfg(feature = "lab-telemetry")]
        {
            lab_agg.effective_blocks += 1;
            lab_agg.merge(&lab_opp);
        }
        #[cfg(not(feature = "lab-telemetry"))]
        let _ = &lab_opp;
        ws.opp_blk = opp_slice;
        record(&lat_opp);
        if lat_opp.detected || lat_opp.snr > lat.snr {
            lat = lat_opp;
        }
    }

    if !lat.detected && has_opp && (asym_ch || lat.snr >= 3.2) {
        let ch0_ref = &ws.mono_blk;
        let ch1_ref = &ws.opp_blk;
        ws.mid_blk.resize(ch0_ref.len(), 0.0_f32);
        for i in 0..ch0_ref.len() {
            ws.mid_blk[i] = 0.5_f32 * (ch0_ref[i] + ch1_ref[i]);
        }
        let max_ch_e = dot_f64(ch0_ref).max(dot_f64(ch1_ref)).max(0.0);
        if dot_f64(&ws.mid_blk) <= 1e-6 * max_ch_e {
            for i in 0..ch0_ref.len() {
                ws.mid_blk[i] = 0.5_f32 * (ch0_ref[i] - ch1_ref[i]);
            }
        }
        let mid_slice = std::mem::take(&mut ws.mid_blk);
        let (lat_mid, lab_mid) =
            detect_lapped_codec_grid(&mid_slice, sr, ceil_opt, false, false, false, &mut ws);
        #[cfg(feature = "lab-telemetry")]
        {
            lab_agg.effective_blocks += 1;
            lab_agg.merge(&lab_mid);
        }
        #[cfg(not(feature = "lab-telemetry"))]
        let _ = &lab_mid;
        ws.mid_blk = mid_slice;
        record(&lat_mid);
        if lat_mid.detected || lat_mid.snr > lat.snr {
            lat = lat_mid;
        }
    }

    for (sec_idx, &sec_blk) in ranked.iter().skip(1).take(2).enumerate() {
        if lat.detected {
            break;
        }
        if sec_blk.n_frames() < 24576 {
            #[cfg(feature = "lab-telemetry")]
            {
                lab_agg.insufficient_len_count += 1;
            }
            continue;
        }
        if sec_blk.channels > 1 && mc_pair.len() >= 2 {
            extract_channel_into(sec_blk, mc_pair[0], &mut ws.sec_mono);
            extract_channel_into(sec_blk, mc_pair[1], &mut ws.mid_blk);
            if canonical_channel_order(&ws.sec_mono, &ws.mid_blk) == std::cmp::Ordering::Less {
                std::mem::swap(&mut ws.sec_mono, &mut ws.mid_blk);
            }
        } else {
            let ch0 = if sec_blk.channels > 1 && !mc_pair.is_empty() {
                mc_pair[0]
            } else {
                0
            };
            extract_channel_into(sec_blk, ch0, &mut ws.sec_mono);
        }
        let sec_slice = std::mem::take(&mut ws.sec_mono);
        let (lat_sec, lab_sec) =
            detect_lapped_codec_grid(&sec_slice, sr, ceil_opt, false, false, sec_idx == 0, &mut ws);
        #[cfg(feature = "lab-telemetry")]
        {
            lab_agg.effective_blocks += 1;
            lab_agg.merge(&lab_sec);
        }
        #[cfg(not(feature = "lab-telemetry"))]
        let _ = &lab_sec;
        ws.sec_mono = sec_slice;
        record(&lat_sec);
        if lat_sec.detected && (sec_idx == 0 || lat_sec.family == Some(FAM_CELT_960)) {
            lat = lat_sec;
        }
    }

    if !lat.detected {
        if let Some((u_audio, u_channels)) = unclipped_block {
            let u_frames = u_audio.len() / u_channels.max(1);
            if u_frames >= 24576 {
                if u_channels > 1 && mc_pair.len() >= 2 {
                    let c0 = mc_pair[0];
                    let c1 = mc_pair[1];
                    ws.sec_mono.clear();
                    ws.sec_mono.reserve(u_frames);
                    ws.mid_blk.clear();
                    ws.mid_blk.reserve(u_frames);
                    for f in u_audio.chunks_exact(u_channels) {
                        ws.sec_mono.push(f[c0]);
                        ws.mid_blk.push(f[c1]);
                    }
                    if canonical_channel_order(&ws.sec_mono, &ws.mid_blk)
                        == std::cmp::Ordering::Less
                    {
                        std::mem::swap(&mut ws.sec_mono, &mut ws.mid_blk);
                    }
                    let u0_slice = std::mem::take(&mut ws.sec_mono);
                    let (lat_u0, lab_u0) = detect_lapped_codec_grid(
                        &u0_slice,
                        sr,
                        ceil_opt,
                        false,
                        false,
                        false,
                        &mut ws,
                    );
                    #[cfg(feature = "lab-telemetry")]
                    {
                        lab_agg.effective_blocks += 1;
                        lab_agg.merge(&lab_u0);
                    }
                    #[cfg(not(feature = "lab-telemetry"))]
                    let _ = &lab_u0;
                    ws.sec_mono = u0_slice;
                    record(&lat_u0);
                    if lat_u0.detected {
                        lat = lat_u0;
                    } else {
                        if lat_u0.snr > lat.snr {
                            lat = lat_u0;
                        }
                        let u1_slice = std::mem::take(&mut ws.mid_blk);
                        let (lat_u1, lab_u1) = detect_lapped_codec_grid(
                            &u1_slice,
                            sr,
                            ceil_opt,
                            false,
                            false,
                            false,
                            &mut ws,
                        );
                        #[cfg(feature = "lab-telemetry")]
                        {
                            lab_agg.effective_blocks += 1;
                            lab_agg.merge(&lab_u1);
                        }
                        #[cfg(not(feature = "lab-telemetry"))]
                        let _ = &lab_u1;
                        ws.mid_blk = u1_slice;
                        record(&lat_u1);
                        if lat_u1.detected || lat_u1.snr > lat.snr {
                            lat = lat_u1;
                        }
                    }
                } else {
                    let ch = if u_channels > 1 && !mc_pair.is_empty() {
                        mc_pair[0]
                    } else {
                        0
                    };
                    ws.sec_mono.clear();
                    ws.sec_mono.reserve(u_frames);
                    for f in u_audio.chunks_exact(u_channels) {
                        ws.sec_mono.push(f[ch]);
                    }
                    let u_slice = std::mem::take(&mut ws.sec_mono);
                    let (lat_u, lab_u) = detect_lapped_codec_grid(
                        &u_slice,
                        sr,
                        ceil_opt,
                        false,
                        false,
                        false,
                        &mut ws,
                    );
                    #[cfg(feature = "lab-telemetry")]
                    {
                        lab_agg.effective_blocks += 1;
                        lab_agg.merge(&lab_u);
                    }
                    #[cfg(not(feature = "lab-telemetry"))]
                    let _ = &lab_u;
                    ws.sec_mono = u_slice;
                    record(&lat_u);
                    if lat_u.detected || lat_u.snr > lat.snr {
                        lat = lat_u;
                    }
                }
            } else {
                #[cfg(feature = "lab-telemetry")]
                {
                    lab_agg.insufficient_len_count += 1;
                }
            }
        }
    }

    if best_celt_snr > lat.celt_snr {
        lat.celt_snr = round_half_even(best_celt_snr, 2);
    }
    #[cfg(feature = "lab-telemetry")]
    {
        if lab_agg.celt_reported_z.is_some() && lat.celt_snr.is_finite() {
            lab_agg.celt_reported_z = max_opt_f64(lab_agg.celt_reported_z, Some(lat.celt_snr));
        }
        let (st, sr_reason) = if lab_agg.non_finite_count > 0 && lab_agg.best_z_unclipped.is_none()
        {
            ("invalid", Some("non_finite"))
        } else if lat.detected {
            ("positive", None)
        } else if lab_agg.candidate_evals == 0 {
            if lab_agg.insufficient_len_count > 0 {
                ("insufficient_data", Some("insufficient_length_or_silent"))
            } else if lab_agg.unsupported_rate_count > 0 {
                ("not_run", Some("unsupported_sample_rate"))
            } else {
                ("insufficient_data", Some("insufficient_length_or_silent"))
            }
        } else {
            ("negative", None)
        };
        lab_agg.state = st;
        lab_agg.skip_reason = sr_reason;
    }
    #[cfg(not(feature = "lab-telemetry"))]
    let _ = &mut lab_agg;
    (lat.to_map(true), lab_agg)
}

fn is_high_selectivity_family(fam: Option<&str>) -> bool {
    matches!(
        fam,
        Some(FAM_MDCT_1024)
            | Some(FAM_MDCT_2048_WMA)
            | Some(FAM_PQMF_576)
            | Some(FAM_MDCT_512_AC3)
            | Some(FAM_CELT_960)
    )
}

fn rank_hires_lattice(res: &LatticeResult) -> (u8, f64) {
    let tier = if res.detected && is_high_selectivity_family(res.family) {
        2
    } else if res.detected {
        1
    } else {
        0
    };
    (tier, res.snr)
}

fn better_hires_lattice(a: &LatticeResult, b: &LatticeResult) -> bool {
    let (ta, sa) = rank_hires_lattice(a);
    let (tb, sb) = rank_hires_lattice(b);
    ta > tb || (ta == tb && sa > sb)
}

/// Post-STFT stage 2b: single-block Hi-Res (>= 88.2 kHz) phase-aligned decimation bridge.
pub(crate) fn probe_hires_lapped_codec_lattice(
    chosen: &[SelectedBlock],
    mc_pair: &[usize],
    sr: u32,
    ceiling_val: i64,
) -> Map<String, Value> {
    probe_hires_lapped_codec_lattice_impl(chosen, mc_pair, sr, ceiling_val).0
}

#[cfg(feature = "lab-telemetry")]
pub(crate) fn probe_hires_lapped_codec_lattice_with_lab(
    chosen: &[SelectedBlock],
    mc_pair: &[usize],
    sr: u32,
    ceiling_val: i64,
) -> (Map<String, Value>, LatticeLabTelemetry) {
    probe_hires_lapped_codec_lattice_impl(chosen, mc_pair, sr, ceiling_val)
}

fn probe_hires_lapped_codec_lattice_impl(
    chosen: &[SelectedBlock],
    mc_pair: &[usize],
    sr: u32,
    ceiling_val: i64,
) -> (Map<String, Value>, LatticeLabOut) {
    if chosen.is_empty() {
        #[cfg(feature = "lab-telemetry")]
        return (
            LatticeResult::neutral().to_map(false),
            LatticeLabTelemetry {
                state: "insufficient_data",
                skip_reason: Some("no_chosen_blocks"),
                ..Default::default()
            },
        );
        #[cfg(not(feature = "lab-telemetry"))]
        return (LatticeResult::neutral().to_map(false), ());
    }
    let target_rates: [u32; 2] = if sr.is_multiple_of(48000) {
        [48000, 44100]
    } else if sr.is_multiple_of(44100) {
        [44100, 48000]
    } else {
        #[cfg(feature = "lab-telemetry")]
        return (
            LatticeResult::neutral().to_map(false),
            LatticeLabTelemetry {
                state: "not_run",
                skip_reason: Some("rate_not_multiple_44100_48000"),
                unsupported_rate_count: 1,
                ..Default::default()
            },
        );
        #[cfg(not(feature = "lab-telemetry"))]
        return (LatticeResult::neutral().to_map(false), ());
    };

    let min_len = (65536u64 * (sr as u64)).div_ceil(48000) as usize;
    let mut ranked: Vec<&SelectedBlock> = chosen.iter().collect();
    ranked.sort_by(|a, b| {
        let ka = a.n_frames() >= min_len;
        let kb = b.n_frames() >= min_len;
        kb.cmp(&ka).then_with(|| b.e_diff.total_cmp(&a.e_diff))
    });
    let best_blk = ranked[0];
    let best_start = best_blk.start;

    let mut ws = LatticeWorkspace::new();
    let mut has_opp = false;
    let asym_ch;
    if best_blk.channels > 1 && mc_pair.len() >= 2 {
        let c0 = mc_pair[0];
        let c1 = mc_pair[1];
        extract_channel_into(best_blk, c0, &mut ws.mono_blk);
        extract_channel_into(best_blk, c1, &mut ws.opp_blk);
        let el = diff_energy_f64(&ws.mono_blk);
        let er = diff_energy_f64(&ws.opp_blk);
        asym_ch = el.min(er) < 0.25 * el.max(er).max(1e-12);
        if canonical_channel_order(&ws.mono_blk, &ws.opp_blk) == std::cmp::Ordering::Less {
            std::mem::swap(&mut ws.mono_blk, &mut ws.opp_blk);
        }
        has_opp = true;
    } else {
        let ch0 = if best_blk.channels > 1 && !mc_pair.is_empty() {
            mc_pair[0]
        } else {
            0
        };
        extract_channel_into(best_blk, ch0, &mut ws.mono_blk);
        asym_ch = false;
    }

    let eff_ceil = if ceiling_val >= 16500 {
        None
    } else {
        Some(ceiling_val as f64)
    };

    #[allow(unused_mut, clippy::let_unit_value)]
    let mut lab_agg: LatticeLabOut = Default::default();
    let probe_channel =
        |ch_blk: &[f32], ws: &mut LatticeWorkspace, lab_agg: &mut LatticeLabOut| -> LatticeResult {
            #[cfg(feature = "lab-telemetry")]
            {
                lab_agg.effective_blocks += 1;
            }
            let mut best_res = LatticeResult::neutral();
            for &tgt_sr in &target_rates {
                let sig_dec = decimate_hires_to_target(ch_blk, sr, tgt_sr, best_start);
                if sig_dec.len() < 24576 {
                    #[cfg(feature = "lab-telemetry")]
                    {
                        lab_agg.insufficient_len_count += 1;
                    }
                    continue;
                }
                let skip_celt = tgt_sr == 44100 && target_rates.contains(&48000);
                let (cand, lab_cand) =
                    detect_lapped_codec_grid(&sig_dec, tgt_sr, eff_ceil, skip_celt, false, true, ws);
                #[cfg(feature = "lab-telemetry")]
                lab_agg.merge(&lab_cand);
                #[cfg(not(feature = "lab-telemetry"))]
                let _ = (&lab_cand, &*lab_agg);
                if better_hires_lattice(&cand, &best_res) {
                    best_res = cand.clone();
                }
                if cand.detected && is_high_selectivity_family(cand.family) {
                    return cand;
                }
            }
            best_res
        };

    let mono_slice = std::mem::take(&mut ws.mono_blk);
    let mut lat = probe_channel(&mono_slice, &mut ws, &mut lab_agg);
    ws.mono_blk = mono_slice;
    if !(lat.detected && is_high_selectivity_family(lat.family))
        && (asym_ch || lat.snr >= 6.5)
        && has_opp
    {
        let opp_slice = std::mem::take(&mut ws.opp_blk);
        let lat_opp = probe_channel(&opp_slice, &mut ws, &mut lab_agg);
        ws.opp_blk = opp_slice;
        if better_hires_lattice(&lat_opp, &lat) {
            lat = lat_opp;
        }
    }

    // Match Python: Hi-Res returns celt_lattice_snr only when `detect_lapped_codec_grid` ran.
    let include_celt = lat.detected || lat.snr > 0.0 || lat.celt_snr > 0.0;
    #[cfg(feature = "lab-telemetry")]
    {
        if lab_agg.celt_reported_z.is_some() && lat.celt_snr.is_finite() {
            lab_agg.celt_reported_z = max_opt_f64(lab_agg.celt_reported_z, Some(lat.celt_snr));
        }
        let (st, sr_reason) = if lab_agg.non_finite_count > 0 && lab_agg.best_z_unclipped.is_none()
        {
            ("invalid", Some("non_finite"))
        } else if lat.detected {
            ("positive", None)
        } else if lab_agg.candidate_evals == 0 {
            ("insufficient_data", Some("decimation_insufficient_length"))
        } else {
            ("negative", None)
        };
        lab_agg.state = st;
        lab_agg.skip_reason = sr_reason;
    }
    (lat.to_map(include_celt), lab_agg)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_have_expected_lengths_and_symmetry() {
        let v = vorbis_2048();
        let k = kbd_2048();
        let s2 = sine_2048();
        let s4 = sine_4096();
        let ac3 = kbd_512_ac3();
        let celt = celt_1920();

        assert_eq!(v.len(), 2048);
        assert_eq!(k.len(), 2048);
        assert_eq!(s2.len(), 2048);
        assert_eq!(s4.len(), 4096);
        assert_eq!(ac3.len(), 512);
        assert_eq!(celt.len(), 1920);

        for i in 0..1024 {
            assert!((v[i] - v[2047 - i]).abs() < 1e-6);
            assert!((k[i] - k[2047 - i]).abs() < 1e-6);
            assert!((s2[i] - s2[2047 - i]).abs() < 1e-6);
        }
        // TDAC Princen-Bradley property: w[i]^2 + w[i + N]^2 == 1.
        for i in 0..1024 {
            assert!((v[i] * v[i] + v[i + 1024] * v[i + 1024] - 1.0).abs() < 1e-5);
            assert!((k[i] * k[i] + k[i + 1024] * k[i + 1024] - 1.0).abs() < 1e-5);
            assert!((s2[i] * s2[i] + s2[i + 1024] * s2[i + 1024] - 1.0).abs() < 1e-5);
        }
        for i in 0..256 {
            assert!((ac3[i] * ac3[i] + ac3[i + 256] * ac3[i + 256] - 1.0).abs() < 1e-5);
        }
    }

    #[test]
    fn polyphase_160_147_preserves_dc_and_low_sine() {
        let n = 4410;
        let x: Vec<f32> = (0..n)
            .map(|i| (2.0 * PI * 1000.0 * (i as f64) / 44100.0).sin() as f32)
            .collect();
        let y = resample_celt_44k_to_48k_slice(&x, 320, 1024);
        assert_eq!(y.len(), 1024);
        for (i, &v) in y.iter().enumerate() {
            let expected = (2.0 * PI * 1000.0 * ((320 + i) as f64) / 48000.0).sin() as f32;
            assert!((v - expected).abs() < 5e-3, "i={i}: got={v}, exp={expected}");
        }
    }

    #[test]
    fn pqmf_mdct36_kernels_match_reference_scalar() {
        let basis_t = mdct36_basis_t();
        // Covers exact mod-8/mod-4 multiples (72) and non-multiples (18, 37, 54, 90)
        // at exact minimum `dec_line.len() == n_avail + 35` to exercise chunks + tails.
        for &n_avail in &[18usize, 37, 54, 72, 90] {
            let dec_line: Vec<f32> = (0..n_avail + 35)
                .map(|i| ((i as f32) * 0.27).sin() - 0.35 * ((i as f32) * 0.91).cos())
                .collect();
            let mut ref_out = vec![0.0_f32; n_avail * 18];
            for idx_m in 0..n_avail {
                let w36 = &dec_line[idx_m..idx_m + 36];
                for k in 0..18 {
                    let mut acc = 0.0_f32;
                    for r in 0..36 {
                        acc += w36[r] * basis_t[k][r];
                    }
                    ref_out[idx_m * 18 + k] = acc.abs();
                }
            }
            let mut sc_out = vec![0.0_f32; n_avail * 18];
            pqmf_mdct36_line_scalar(&dec_line, basis_t, &mut sc_out, n_avail);
            for (i, (&g, &e)) in sc_out.iter().zip(ref_out.iter()).enumerate() {
                assert!(
                    (g - e).abs() < 1e-5,
                    "n_avail={n_avail} scalar mismatch at {i}: got={g}, exp={e}"
                );
            }
            #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
            if crate::fft::cpu_has_avx2_fma() {
                let mut avx_out = vec![0.0_f32; n_avail * 18];
                unsafe {
                    pqmf_mdct36_line_avx2(&dec_line, basis_t, &mut avx_out, n_avail);
                }
                for (i, (&g, &e)) in avx_out.iter().zip(ref_out.iter()).enumerate() {
                    assert!(
                        (g - e).abs() < 1e-5,
                        "n_avail={n_avail} avx2 mismatch at {i}: got={g}, exp={e}"
                    );
                }
            }
        }
    }

    #[test]
    fn score_pqmf_576_subbands_is_bit_exact_with_buf_copy_reference() {
        let m_frames = 10usize;
        let n_sb = 8usize;
        let sb_stride = m_frames * 18 * 18;
        let sb_vecs: Vec<Vec<f32>> = (0..n_sb)
            .map(|s| {
                (0..32 * sb_stride)
                    .map(|i| (((i * 31 + s * 17) % 1000) as f32 / 1000.0).powi(2))
                    .collect()
            })
            .collect();
        let sb_refs: Vec<&[f32]> = sb_vecs.iter().map(Vec::as_slice).collect();
        let active = [0usize, 2, 3, 5, 7];

        let got = score_pqmf_576_subbands(&sb_refs, &active, m_frames);

        // Reference via buf copy + sparsity_of_slice.
        let mut scores_ref = [0.0_f64; 576];
        let mut buf = vec![0.0_f32; active.len() * 18];
        let inv_mf = 1.0_f32 / (m_frames as f32);
        for phase in 0..32 {
            let p_off = phase * sb_stride;
            for sub_off in 0..18 {
                let mut sum_sp = 0.0_f32;
                for f in 0..m_frames {
                    let frame_off = p_off + (f * 18 + sub_off) * 18;
                    let mut pos = 0usize;
                    for &s in &active {
                        buf[pos..pos + 18].copy_from_slice(&sb_refs[s][frame_off..frame_off + 18]);
                        pos += 18;
                    }
                    sum_sp += sparsity_of_slice(&buf);
                }
                scores_ref[phase * 18 + sub_off] = (sum_sp * inv_mf) as f64;
            }
        }
        let (z_cur, med_cur, mx_cur) = robust_z_peak(&scores_ref, 1e-3);
        let z_int = if med_cur < 0.55 && (mx_cur - med_cur) >= 0.015 {
            z_cur
        } else {
            0.0
        };
        let pair_cur = pair_roll_neg1(&scores_ref);
        let (z_p, med_p, mx_p) = robust_z_peak(&pair_cur, 1e-3);
        let z_tr = f64::max(
            if med_cur < 0.55 && (mx_cur - med_cur) >= 0.010 {
                z_cur
            } else {
                0.0
            },
            if med_p < 0.55 && (mx_p - med_p) >= 0.010 {
                z_p
            } else {
                0.0
            },
        );
        assert_eq!(got, (z_int, z_tr, med_cur, mx_cur));
    }

    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    #[test]
    fn pqmf_mdct36_line_avx2_rejects_undersized_buffers_in_release() {
        if !crate::fft::cpu_has_avx2_fma() {
            return;
        }
        let basis_t = mdct36_basis_t();
        let short_dec = [0.0_f32; 40];
        let mut out = vec![0.0_f32; 16 * 18];
        let res_dec = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
            pqmf_mdct36_line_avx2(&short_dec, basis_t, &mut out, 16);
        }));
        assert!(res_dec.is_err(), "expected runtime panic on undersized dec_line");

        let ok_dec = [0.0_f32; 16 + 35];
        let mut short_out = vec![0.0_f32; 16 * 18 - 1];
        let res_out = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
            pqmf_mdct36_line_avx2(&ok_dec, basis_t, &mut short_out, 16);
        }));
        assert!(res_out.is_err(), "expected runtime panic on undersized out_slice");
    }

    #[test]
    fn rfft_36_zero_mean_matches_direct_trig_reference() {
        let mut c36 = [0.0_f64; 36];
        for (i, slot) in c36.iter_mut().enumerate() {
            *slot = ((i as f64) * 0.41).sin() + 0.25 * ((i as f64) * 1.13).cos() + 0.7;
        }
        let got = rfft_36_zero_mean_f64(&c36);
        let mean = c36.iter().sum::<f64>() / 36.0;
        for k in 0..19 {
            let mut re = 0.0_f64;
            let mut im = 0.0_f64;
            let step = -2.0 * PI * (k as f64) / 36.0;
            for t in 0..36 {
                let v = c36[t] - mean;
                let ang = step * (t as f64);
                re += v * ang.cos();
                im += v * ang.sin();
            }
            assert!((got[k].0 - re).abs() < 1e-12, "k={k} re mismatch");
            assert!((got[k].1 - im).abs() < 1e-12, "k={k} im mismatch");
        }
    }

    #[test]
    fn lattice_simd_helpers_match_scalar_on_boundary_and_unaligned_lengths() {
        let mut seed = 0xDEAD_BEEFu32;
        let mut rng_f32 = || -> f32 {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            ((seed >> 8) as f32) / 16777216.0 - 0.5
        };

        for &len in &[0usize, 1, 3, 7, 8, 15, 17, 65] {
            for &unalign in &[0usize, 1] {
                let a: Vec<Complex32> = (0..len + unalign)
                    .map(|_| Complex32::new(rng_f32(), rng_f32()))
                    .collect();
                let b: Vec<Complex32> = (0..len + unalign)
                    .map(|_| Complex32::new(rng_f32(), rng_f32()))
                    .collect();
                let mut d_simd = vec![Complex32::default(); len + unalign];
                let mut d_scal = vec![Complex32::default(); len + unalign];
                complex_mul_slice(&a[unalign..], &b[unalign..], &mut d_simd[unalign..]);
                complex_mul_slice_scalar(&a[unalign..], &b[unalign..], &mut d_scal[unalign..]);
                for i in 0..len {
                    let gs = d_simd[unalign + i];
                    let es = d_scal[unalign + i];
                    assert!((gs.re - es.re).abs() < 1e-6 && (gs.im - es.im).abs() < 1e-6);
                }
            }
        }

        // count_lt_18 exactness
        let mut arr = [0.0_f32; 18];
        for (i, slot) in arr.iter_mut().enumerate() {
            *slot = (i as f32) * 0.1;
        }
        for &thr in &[-0.1_f32, 0.0, 0.55, 1.65, 2.0] {
            let expected = arr.iter().filter(|&&v| v < thr).count();
            assert_eq!(count_lt_18(&arr, thr), expected, "thr={thr}");
        }

        // pqmf32_rms32_subband SIMD vs scalar on boundary n_fo & unaligned slice
        for &n_fo in &[1usize, 3, 7, 8, 15, 17] {
            for &unalign in &[0usize, 1] {
                let row: Vec<f32> = (0..(n_fo + 5) * 32 + unalign)
                    .map(|_| rng_f32())
                    .collect();
                let mut dst_simd = vec![0.0_f32; n_fo * 32 + unalign];
                let mut dst_scal = vec![0.0_f32; n_fo * 32 + unalign];
                pqmf32_rms32_subband(&row[unalign..], n_fo, &mut dst_simd[unalign..]);
                pqmf32_rms32_subband_scalar(&row[unalign..], n_fo, &mut dst_scal[unalign..]);
                for i in 0..n_fo * 32 {
                    assert!(
                        (dst_simd[unalign + i] - dst_scal[unalign + i]).abs() < 1e-6,
                        "n_fo={n_fo} unalign={unalign} i={i}"
                    );
                }
            }
        }
    }

    #[test]
    fn probe_lapped_codec_lattice_is_lr_swap_invariant() {
        let interleave = |a: &[f32], b: &[f32]| -> (Vec<f32>, Vec<f32>) {
            let mut lr = Vec::with_capacity(a.len() * 2);
            let mut rl = Vec::with_capacity(a.len() * 2);
            for (&va, &vb) in a.iter().zip(b.iter()) {
                lr.push(va);
                lr.push(vb);
                rl.push(vb);
                rl.push(va);
            }
            (lr, rl)
        };
        let mk_blk = |audio: Vec<f32>, index: usize| SelectedBlock {
            e_diff: 1.0,
            index,
            start: 0,
            channels: 2,
            audio,
        };

        let mut seed = 0xCAFE_BABE_1234_5678_u64;
        let mut next_f32 = || -> f32 {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            let u = ((seed >> 40) as f32) / ((1u32 << 24) as f32);
            (u * 2.0 - 1.0) * 0.25
        };

        // 1. 44.1 kHz asymmetric, equal-energy, and antiphase stereo blocks.
        let n44 = 32768usize;
        let sig_a: Vec<f32> = (0..n44).map(|_| next_f32()).collect();
        let sig_b: Vec<f32> = (0..n44).map(|_| next_f32() * 0.15).collect();
        let (asym_lr, asym_rl) = interleave(&sig_a, &sig_b);
        assert_eq!(
            probe_lapped_codec_lattice(
                &[mk_blk(asym_lr.clone(), 0), mk_blk(asym_lr.clone(), 1)],
                &[0, 1],
                44100,
                20000,
                Some((&asym_lr, 2)),
            ),
            probe_lapped_codec_lattice(
                &[mk_blk(asym_rl.clone(), 0), mk_blk(asym_rl.clone(), 1)],
                &[0, 1],
                44100,
                20000,
                Some((&asym_rl, 2)),
            ),
            "44.1 kHz asymmetric L/R swap mismatch"
        );

        // Equal diff_energy and dot_self_f64 on distinct halves.
        let half = n44 / 2;
        let mut eq_a = vec![0.0_f32; n44];
        let mut eq_b = vec![0.0_f32; n44];
        for i in 1..half - 1 {
            let v = next_f32();
            eq_a[i] = v;
            eq_b[half + i] = v;
        }
        let (eq_lr, eq_rl) = interleave(&eq_a, &eq_b);
        assert_eq!(
            probe_lapped_codec_lattice(
                &[mk_blk(eq_lr.clone(), 0)],
                &[0, 1],
                44100,
                20000,
                Some((&eq_lr, 2)),
            ),
            probe_lapped_codec_lattice(
                &[mk_blk(eq_rl.clone(), 0)],
                &[0, 1],
                44100,
                20000,
                Some((&eq_rl, 2)),
            ),
            "44.1 kHz equal-energy L/R swap mismatch"
        );

        let sig_neg: Vec<f32> = sig_a.iter().map(|&v| -v).collect();
        let (anti_lr, anti_rl) = interleave(&sig_a, &sig_neg);
        assert_eq!(
            probe_lapped_codec_lattice(
                &[mk_blk(anti_lr.clone(), 0)],
                &[0, 1],
                44100,
                20000,
                Some((&anti_lr, 2)),
            ),
            probe_lapped_codec_lattice(
                &[mk_blk(anti_rl.clone(), 0)],
                &[0, 1],
                44100,
                20000,
                Some((&anti_rl, 2)),
            ),
            "44.1 kHz antiphase L/R swap mismatch"
        );

        // 2. Hi-Res 96 kHz asymmetric, equal-energy, and antiphase stereo blocks.
        let n96 = 131072usize;
        let hr_a: Vec<f32> = (0..n96).map(|_| next_f32()).collect();
        let hr_b: Vec<f32> = (0..n96).map(|_| next_f32() * 0.2).collect();
        let (hr_asym_lr, hr_asym_rl) = interleave(&hr_a, &hr_b);
        assert_eq!(
            probe_hires_lapped_codec_lattice(&[mk_blk(hr_asym_lr, 0)], &[0, 1], 96000, 22000),
            probe_hires_lapped_codec_lattice(&[mk_blk(hr_asym_rl, 0)], &[0, 1], 96000, 22000),
            "96 kHz asymmetric L/R swap mismatch"
        );

        let hr_half = n96 / 2;
        let mut hr_eq_a = vec![0.0_f32; n96];
        let mut hr_eq_b = vec![0.0_f32; n96];
        for i in 1..hr_half - 1 {
            let v = next_f32();
            hr_eq_a[i] = v;
            hr_eq_b[hr_half + i] = v;
        }
        let (hr_eq_lr, hr_eq_rl) = interleave(&hr_eq_a, &hr_eq_b);
        assert_eq!(
            probe_hires_lapped_codec_lattice(&[mk_blk(hr_eq_lr, 0)], &[0, 1], 96000, 22000),
            probe_hires_lapped_codec_lattice(&[mk_blk(hr_eq_rl, 0)], &[0, 1], 96000, 22000),
            "96 kHz equal-energy L/R swap mismatch"
        );

        let hr_neg: Vec<f32> = hr_a.iter().map(|&v| -v).collect();
        let (hr_anti_lr, hr_anti_rl) = interleave(&hr_a, &hr_neg);
        assert_eq!(
            probe_hires_lapped_codec_lattice(&[mk_blk(hr_anti_lr, 0)], &[0, 1], 96000, 22000),
            probe_hires_lapped_codec_lattice(&[mk_blk(hr_anti_rl, 0)], &[0, 1], 96000, 22000),
            "96 kHz antiphase L/R swap mismatch"
        );
    }
}

#[cfg(test)]
mod audit_rates_176 {
    #[test]
    fn actual_decimation_ratio() {
        // Engine 17.7 exact resampling ratio verification:
        // All standard Hi-Res integer multiples (including 132.3 kHz -> 44.1 kHz
        // and 144 kHz -> 48 kHz with factor=3) must decimate to exact target rate.
        for sr in [88200u32, 96000, 132300, 144000, 176400, 192000] {
            let target = if sr.is_multiple_of(48000) {
                48000
            } else {
                44100
            };
            let n = 96000usize;
            let mut x = vec![0.0_f32; n];
            x[32000] = 1.0;
            x[56000] = 1.0;
            let y = super::decimate_hires_to_target(&x, sr, target, 0);
            let peaks: Vec<usize> = (1..y.len() - 1)
                .filter(|&i| y[i] > 0.15 && y[i] > y[i - 1] && y[i] > y[i + 1])
                .collect();
            assert_eq!(peaks.len(), 2, "sr={sr} target={target}");
            let actual = ((sr as u64) * ((peaks[1] - peaks[0]) as u64) / 24000) as usize;
            assert_eq!(actual, target as usize, "sr={sr} target={target}");
        }

        // Rational 132.3 kHz -> 48 kHz (factor=3 to 44.1 kHz, then 160/147 polyphase).
        let n132 = 132300usize;
        let mut x132 = vec![0.0_f32; n132];
        x132[30000] = 1.0;
        x132[74100] = 1.0;
        let y132_48 = super::decimate_hires_to_target(&x132, 132300, 48000, 0);
        let peaks_132: Vec<usize> = (1..y132_48.len() - 1)
            .filter(|&i| y132_48[i] > 0.15 && y132_48[i] > y132_48[i - 1] && y132_48[i] > y132_48[i + 1])
            .collect();
        assert_eq!(peaks_132.len(), 2);
        let actual_132_48 = ((132300u64 * ((peaks_132[1] - peaks_132[0]) as u64)) / 44100) as usize;
        assert_eq!(actual_132_48, 48000);

        // Unsupported cross-family and non-multiple rates must cleanly abstain.
        assert!(super::decimate_hires_to_target(&x132, 144000, 44100, 0).is_empty());
        assert!(super::decimate_hires_to_target(&x132, 100000, 48000, 0).is_empty());

        // Factor=3 FIR stopband attenuation and passband preservation check (144 kHz -> 48 kHz).
        let h3 = crate::pillars::decim_fir_f32(3);
        let half = 16 * 3;
        let resp_db = |f_hz: f64| -> f64 {
            let g: f64 = h3
                .iter()
                .enumerate()
                .map(|(i, &s)| {
                    (s as f64)
                        * (2.0 * std::f64::consts::PI * ((i as f64) - (half as f64)) * f_hz
                            / 144000.0)
                            .cos()
                })
                .sum();
            20.0 * g.abs().max(1e-12).log10()
        };
        assert!(resp_db(18000.0) > -0.5, "18 kHz passband droop: {}", resp_db(18000.0));
        assert!(resp_db(32000.0) < -70.0, "32 kHz stopband leak: {}", resp_db(32000.0));

        let sig_1k: Vec<f32> = (0..14400)
            .map(|i| (2.0 * std::f64::consts::PI * 1000.0 * (i as f64) / 144000.0).sin() as f32)
            .collect();
        let dec_1k = crate::pillars::decimate_int_f32(&sig_1k, 3, false);
        assert_eq!(dec_1k.len(), 4800);
        for (i, &v) in dec_1k.iter().enumerate().take(4000).skip(64) {
            let exp = (2.0 * std::f64::consts::PI * 1000.0 * (i as f64) / 48000.0).sin() as f32;
            assert!((v - exp).abs() < 5e-3, "i={i}: got={v} exp={exp}");
        }
        let sig_36k: Vec<f32> = (0..14400)
            .map(|i| (2.0 * std::f64::consts::PI * 36000.0 * (i as f64) / 144000.0).sin() as f32)
            .collect();
        let dec_36k = crate::pillars::decimate_int_f32(&sig_36k, 3, false);
        let max_alias = dec_36k[64..4000]
            .iter()
            .fold(0.0_f32, |acc, &v| acc.max(v.abs()));
        assert!(max_alias < 1e-3, "36 kHz alias leakage={max_alias}");
    }

    #[cfg(feature = "lab-telemetry")]
    #[test]
    fn lab_lattice_tracks_wma_celt_families_and_probe_counts() {
        use super::*;
        let sr = 44100u32;
        let n = 44100usize;
        let mut state = 0x9E37_79B9_7F4A_7C15_u64;
        let mut next_f32 = || -> f32 {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (((state >> 40) as f32) / ((1u32 << 24) as f32)) * 2.0 - 1.0
        };
        let mut stereo = Vec::with_capacity(n * 2);
        for i in 0..n {
            let t = (i as f64) / (sr as f64);
            let s = (0.3 * (2.0 * std::f64::consts::PI * 1000.0 * t).sin()) as f32
                + 0.1 * next_f32();
            stereo.push(s);
            stereo.push(s);
        }
        let blk = SelectedBlock {
            e_diff: 1.0,
            index: 0,
            start: 0,
            channels: 2,
            audio: stereo,
        };
        let (lat_map, lat_lab) =
            probe_lapped_codec_lattice_with_lab(&[blk], &[0, 1], sr, 20000, None);
        assert_eq!(lat_map["mdct_lattice_detected"], json!(false));
        assert_eq!(lat_lab.state, "negative");
        assert!(lat_lab.probe_count >= 1);
        assert!(lat_lab.effective_blocks >= 1);
        assert!(lat_lab.candidate_evals >= 1);
        let fams = lat_lab.families_attempted();
        assert!(fams.contains(&"MDCT-1024"));
        assert!(fams.contains(&"MDCT-2048"));
        assert!(lat_lab.wma_ran);
        assert!(lat_lab.wma_eligible);
        assert!(lat_lab.wma_raw_z.is_some());
        assert!(lat_lab.wma_z.is_some());
        assert!(lat_lab.wma_guard_passed.is_some());
        assert!(lat_lab.celt_coarse_gate_passed.is_some());
        assert!(lat_lab.celt_reported_z.is_some());
    }
}
