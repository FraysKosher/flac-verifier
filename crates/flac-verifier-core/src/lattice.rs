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
use crate::fft::{Complex32, Dct4Plan, Dct4Scratch, RealFftPlan, RealFftScratch};
use crate::pillars::{decimate_int_f32, kaiser_window_f64, robust_z_peak, sinc_norm};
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

fn dct4_plan_1024() -> &'static Dct4Plan {
    static P: OnceLock<Dct4Plan> = OnceLock::new();
    P.get_or_init(|| Dct4Plan::new(1024))
}

fn dct4_plan_2048() -> &'static Dct4Plan {
    static P: OnceLock<Dct4Plan> = OnceLock::new();
    P.get_or_init(|| Dct4Plan::new(2048))
}

fn dct4_plan_256() -> &'static Dct4Plan {
    static P: OnceLock<Dct4Plan> = OnceLock::new();
    P.get_or_init(|| Dct4Plan::new(256))
}

fn dct4_plan_960() -> &'static Dct4Plan {
    static P: OnceLock<Dct4Plan> = OnceLock::new();
    P.get_or_init(|| Dct4Plan::new(960))
}

fn rfft_plan_32768() -> &'static RealFftPlan {
    static P: OnceLock<RealFftPlan> = OnceLock::new();
    P.get_or_init(|| RealFftPlan::new(32_768))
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
        let plan = Dct4Plan::new(18);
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
    let plan = RealFftPlan::new(n_fft);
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
        let taps = &bank[phase];
        let win = &x_pad[base_i..base_i + 21];
        let mut acc = 0.0_f32;
        for k in 0..21 {
            acc += win[k] * taps[k];
        }
        out.push(acc);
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
        let taps = &bank[phase];
        let win = &x_pad[base_i..base_i + width];
        let mut acc = 0.0_f32;
        for k in 0..width {
            acc += win[k] * taps[k];
        }
        out.push(acc);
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

fn decimate_hires_to_target(
    mono_blk: &[f32],
    sr: u32,
    target_sr: u32,
    block_start: u64,
) -> Vec<f32> {
    if mono_blk.len() < 32768 || sr < 88200 {
        return Vec::new();
    }
    if sr.is_multiple_of(48000) {
        let ratio_96 = (sr / 96000) as usize;
        if ratio_96 < 1 || !ratio_96.is_power_of_two() {
            return Vec::new();
        }
        let target_slice = mono_blk.len().min(98304 * ratio_96);
        if target_sr == 48000 {
            let factor = 2 * ratio_96;
            let seg = select_aligned_subwindow(mono_blk, target_slice, block_start, factor);
            return decimate_int_f32(seg, factor, true);
        }
        if target_sr == 44100 {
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
    if sr.is_multiple_of(44100) {
        let ratio_88 = (sr / 88200) as usize;
        if ratio_88 < 1 || !ratio_88.is_power_of_two() {
            return Vec::new();
        }
        let target_slice = mono_blk.len().min(98304 * ratio_88);
        let factor = 2 * ratio_88;
        if target_sr == 44100 {
            let seg = select_aligned_subwindow(mono_blk, target_slice, block_start, factor);
            return decimate_int_f32(seg, factor, true);
        }
        if target_sr == 48000 {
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
    }
    Vec::new()
}

// ─── INTERNAL LATTICE RESULT & SCORING HELPERS ───────────────────────────────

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

/// Direct `f64` real-input DFT for tiny length `36` matching `np.fft.rfft(x - mean(x))`.
fn rfft_36_zero_mean_f64(c36: &[f64; 36]) -> [(f64, f64); 19] {
    let mean = c36.iter().sum::<f64>() / 36.0;
    let mut out = [(0.0_f64, 0.0_f64); 19];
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
) -> (f64, f64) {
    let n_all_ref = n_blk_ref * 1024;
    let plan = dct4_plan_1024();
    let mut b8 = plan.make_batch8_scratch();
    let mut sp_sh = vec![0.0_f32; n_all_ref];

    for i in (0..n_all_ref).step_by(8) {
        plan.mdct_sliding_batch8(sig_sh, i, win_w, &mut b8);
        let sp = sparsity_batch8(&b8.out, k_lo, k_hi);
        sp_sh[i..i + 8].copy_from_slice(&sp);
    }

    let sc_sh = fold_subgrid_scores(&sp_sh, n_blk_ref, 8, 128);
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

/// Scores per-subband PQMF-576 coefficient slices where each `sb_coeffs[s]`
/// has flat layout `[phase][f][sub_off][k]` of length `32 * m_frames * 18 * 18`.
/// Computes the exact same sparsity directly over the 18-float subband slices
/// with zero temporary buffer copies.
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
        for sub_off in 0..18 {
            let mut sum_sp = 0.0_f32;
            for f in 0..m_frames {
                let frame_off = p_off + (f * 18 + sub_off) * 18;
                let mut sum_sq = 0.0_f32;
                for &s in active_sbs {
                    for &c in &sb_coeffs[s][frame_off..frame_off + 18] {
                        sum_sq += c * c;
                    }
                }
                let rms = (sum_sq / n_elems_f).sqrt() + 1e-12_f32;
                if rms > 1e-6_f32 {
                    let thr = rms * 0.05_f32;
                    let mut cnt = 0usize;
                    for &s in active_sbs {
                        for &c in &sb_coeffs[s][frame_off..frame_off + 18] {
                            if c < thr {
                                cnt += 1;
                            }
                        }
                    }
                    sum_sp += (cnt as f32) / n_elems_f;
                }
            }
            scores_cur[phase * 18 + sub_off] = (sum_sp * inv_mf) as f64;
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
/// (`32 * m_frames * 18 * 18` floats).
fn compute_pqmf_576_subband(
    sb_row: &[f32],
    sb_idx: usize,
    m_sub_total: usize,
    m_frames: usize,
    dec_line: &mut [f32],
) -> Vec<f32> {
    let n_avail = m_frames * 18;
    let sb_stride = n_avail * 18;
    let basis_t = mdct36_basis_t();
    let flip_odd = (sb_idx & 1) != 0;
    let mut out = vec![0.0_f32; 32 * sb_stride];

    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    let use_avx2 = crate::fft::cpu_has_avx2_fma();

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
        pqmf_mdct36_line_scalar(dec_line, basis_t, out_slice, n_avail);
    }

    out
}

/// Computes per-subband `|MDCT36(dec_all)|` buffers for a non-cached subband slice.
fn compute_pqmf_576_coeffs_per_subband(
    sb_mp3: &[Vec<f32>],
    mp3_sbs: &[usize],
    m_sub_total: usize,
) -> Option<(Vec<Vec<f32>>, usize)> {
    let m_frames = pqmf_576_m_frames(m_sub_total)?;
    let mut dec_line = vec![0.0_f32; m_sub_total];
    let mut out = Vec::with_capacity(sb_mp3.len());
    for (sb_row, &sb_idx) in sb_mp3.iter().zip(mp3_sbs.iter()) {
        out.push(compute_pqmf_576_subband(
            sb_row,
            sb_idx,
            m_sub_total,
            m_frames,
            &mut dec_line,
        ));
    }
    Some((out, m_frames))
}

// ─── CORE SINGLE-MODE EVALUATOR ──────────────────────────────────────────────

fn eval_lapped_codec_grid(
    mono: &[f32],
    sr: u32,
    ceiling_hz: Option<f64>,
    skip_celt: bool,
    allow_half_probe: bool,
    allow_wma: bool,
) -> LatticeResult {
    if !(41000..=48000).contains(&sr) {
        return LatticeResult::neutral();
    }
    if mono.len() < 24576 || std_ddof0_f32(mono) < 1e-4 {
        return LatticeResult::neutral();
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
            return LatticeResult::neutral();
        }
    } else {
        return LatticeResult::neutral();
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
            let plan_1024 = dct4_plan_1024();
            let mut b8 = plan_1024.make_batch8_scratch();

            for win_kind in [Mdct1024Win::Vorbis, Mdct1024Win::Kbd, Mdct1024Win::Sine] {
                let w = win_kind.slice();
                let mut sp_by_band: Vec<Vec<f32>> = (0..valid_slices_1024.len())
                    .map(|_| vec![0.0_f32; n_all_1024])
                    .collect();
                let mut sp_mid = if has_mid_slice {
                    Some(vec![0.0_f32; n_all_1024])
                } else {
                    None
                };
                let mut sp_sub = if has_sub_slice {
                    Some(vec![0.0_f32; n_all_1024])
                } else {
                    None
                };

                for i in (0..n_all_1024).step_by(8) {
                    plan_1024.mdct_sliding_batch8(seg, i, w, &mut b8);
                    for (b_idx, &(k_lo, k_hi)) in valid_slices_1024.iter().enumerate() {
                        let sp = sparsity_batch8(&b8.out, k_lo, k_hi);
                        sp_by_band[b_idx][i..i + 8].copy_from_slice(&sp);
                    }
                    if let Some(ref mut sm) = sp_mid {
                        let sp = sparsity_batch8(&b8.out, k_lo_mid, k_hi_mid);
                        sm[i..i + 8].copy_from_slice(&sp);
                    }
                    if let Some(ref mut ss) = sp_sub {
                        let sp = sparsity_batch8(&b8.out, k_lo_sub, k_hi_sub);
                        ss[i..i + 8].copy_from_slice(&sp);
                    }
                }

                for (b_idx, sp_all) in sp_by_band.iter().enumerate() {
                    let scores_1024 = fold_subgrid_scores(sp_all, n_blocks_1024, 8, 128);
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
                if let Some(ref sm) = sp_mid {
                    let scores_mid = fold_subgrid_scores(sm, n_blocks_1024, 8, 128);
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
                if let Some(ref ss) = sp_sub {
                    let scores_sub = fold_subgrid_scores(ss, n_blocks_1024, 8, 128);
                    let (z_s, med_s, mx_s) = robust_z_peak(&scores_sub, 1e-3);
                    if med_s < 0.55 && (mx_s - med_s) >= 0.012 {
                        z1024_lo = z1024_lo.max(z_s);
                    }
                }
            }
        }
    }

    if z1024 >= 10.0 {
        return LatticeResult::detected(z1024, FAM_MDCT_1024, 0.0);
    }
    if z1024_mid >= 10.5 {
        return LatticeResult::detected(z1024_mid, FAM_MDCT_1024, 0.0);
    }
    if z1024_lo >= 11.5 {
        return LatticeResult::detected(z1024_lo, FAM_MDCT_1024, 0.0);
    }

    // 2. PQMF-576 (MP3 hybrid filterbank) & PQMF-32 (Musepack subband frames)
    let mut z576 = 0.0_f64;
    let mut z576_trig = 0.0_f64;
    let mut best_576_cand: Option<(Vec<Vec<Complex32>>, Vec<usize>)> = None;
    let mut seg_576_fft: Option<Vec<Complex32>> = None;
    let mut n_fft_576 = 0usize;
    let mut z_mpc = 0.0_f64;

    let n_gran = 32usize;
    let needed_576 = (n_gran + 3) * 576 + 512;
    if mono.len() >= needed_576 {
        let seg = select_continuous_subwindow(mono, needed_576);
        let n_fft = (needed_576 + 512).next_power_of_two();
        let owned_plan_576;
        let plan_576: &RealFftPlan = if n_fft == 32_768 {
            rfft_plan_32768()
        } else {
            owned_plan_576 = RealFftPlan::new(n_fft);
            &owned_plan_576
        };
        let mut scratch_576 = plan_576.make_scratch();
        let n_bins_576 = n_fft / 2 + 1;
        let mut seg_pad = vec![0.0_f32; n_fft];
        seg_pad[..needed_576].copy_from_slice(seg);
        let mut seg_fft = vec![Complex32::default(); n_bins_576];
        plan_576.process(&seg_pad, &mut seg_fft, &mut scratch_576);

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

        let mut prod_buf = vec![Complex32::default(); n_bins_576];
        let mut conv_buf = vec![0.0_f32; n_fft];
        let sb_len = needed_576 - 511;
        let m_sub_total = sb_len / 32;
        let m_frames_opt = pqmf_576_m_frames(m_sub_total);
        let mut dec_line_buf = vec![0.0_f32; m_sub_total];
        // Per-subband caches avoid repeating identical 32K IFFTs (8/8 at 48 kHz)
        // and MDCT-36 passes (5/8 at 48 kHz) across overlapping `pqmf_sets`.
        let mut sb_arr_cache: [Option<Vec<f32>>; 32] = std::array::from_fn(|_| None);
        let mut sb_mdct_cache: [Option<Vec<f32>>; 32] = std::array::from_fn(|_| None);

        for sb_set in &pqmf_sets {
            let bank_fft = pqmf_bank_fft(n_fft, sb_set);
            for (b, &sb_id) in sb_set.iter().enumerate() {
                if sb_arr_cache[sb_id].is_none() {
                    for k in 0..n_bins_576 {
                        prod_buf[k] = seg_fft[k].mul(bank_fft[b][k]);
                    }
                    plan_576.process_inverse(&prod_buf, &mut conv_buf, &mut scratch_576);
                    sb_arr_cache[sb_id] = Some(conv_buf[511..needed_576].to_vec());
                }
            }

            let (mp3_sbs, bank_fft_mp3_slice): (&[usize], &[Vec<Complex32>]) =
                if sb_set.len() == 11 {
                    (&sb_set[3..11], &bank_fft[3..11])
                } else {
                    (&sb_set[..], &bank_fft[..])
                };

            if let Some(m_frames) = m_frames_opt {
                for &sb_id in mp3_sbs {
                    if sb_mdct_cache[sb_id].is_none() {
                        let sb_row = sb_arr_cache[sb_id].as_deref().unwrap();
                        sb_mdct_cache[sb_id] = Some(compute_pqmf_576_subband(
                            sb_row,
                            sb_id,
                            m_sub_total,
                            m_frames,
                            &mut dec_line_buf,
                        ));
                    }
                }
                let n_sb = mp3_sbs.len();
                let sb_refs: Vec<&[f32]> = mp3_sbs
                    .iter()
                    .map(|&sb_id| sb_mdct_cache[sb_id].as_deref().unwrap())
                    .collect();
                let all_sbs: Vec<usize> = (0..n_sb).collect();
                let (z_cur_full, z_tr_full, _, _) =
                    score_pqmf_576_subbands(&sb_refs, &all_sbs, m_frames);
                z576 = z576.max(z_cur_full);
                if z_tr_full > z576_trig {
                    z576_trig = z_tr_full;
                    best_576_cand = Some((bank_fft_mp3_slice.to_vec(), mp3_sbs.to_vec()));
                }

                // Active-subband stopband slicing when 4..7 subbands are active.
                let sb_stride = m_frames * 18 * 18;
                let denom_sb = (32 * sb_stride) as f32;
                let mut sub_rms = vec![0.0_f32; n_sb];
                let mut max_sub_rms = 0.0_f64;
                for s in 0..n_sb {
                    let mut ss = 0.0_f32;
                    for &v in sb_refs[s] {
                        ss += v * v;
                    }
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
                        let (z_cur_act, z_tr_act, _, _) =
                            score_pqmf_576_subbands(&sb_refs, &active_sbs, m_frames);
                        z576 = z576.max(z_cur_act);
                        if z_tr_act > z576_trig {
                            z576_trig = z_tr_act;
                            best_576_cand = Some((bank_fft_mp3_slice.to_vec(), mp3_sbs.to_vec()));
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
                    // Compute rms_m[phase][s][f * 36 + off]
                    let n_fo = n_frames_36 * 36;
                    let mut rms_m = vec![0.0_f32; 32 * n_sb_mpc * n_fo];
                    for (s, &sb_id) in sb_set.iter().enumerate() {
                        let row = sb_arr_cache[sb_id].as_deref().unwrap();
                        for phase in 0..32 {
                            let base = (phase * n_sb_mpc + s) * n_fo;
                            for idx in 0..n_fo {
                                let mut ss = 0.0_f32;
                                for j in 0..6 {
                                    let v = row[(idx + j) * 32 + phase];
                                    ss += v * v;
                                }
                                rms_m[base + idx] = (ss / 6.0_f32).sqrt() + 1e-12_f32;
                            }
                        }
                    }

                    let (anc_end, upp_start) = if n_sb_mpc == 11 { (3, 4) } else { (2, 2) };
                    let n_upp = n_sb_mpc - upp_start;
                    let inv_anc = 1.0_f32 / (anc_end as f32);

                    // anchor_m[phase][idx]
                    let mut anchor_m = vec![0.0_f32; 32 * n_fo];
                    for phase in 0..32 {
                        let a_base = phase * n_fo;
                        for idx in 0..n_fo {
                            let mut sum = 0.0_f32;
                            for s in 0..anc_end {
                                sum += rms_m[(phase * n_sb_mpc + s) * n_fo + idx];
                            }
                            anchor_m[a_base + idx] = sum * inv_anc;
                        }
                    }

                    let anc0_f64: Vec<f64> = anchor_m[0..n_fo].iter().map(|&v| v as f64).collect();
                    let p80_anc = percentile_linear(&anc0_f64, 80.0) + 1e-12;

                    let mut valid_u: Vec<(usize, f32)> = Vec::new();
                    for u in 0..n_upp {
                        let s = upp_start + u;
                        let u0_f64: Vec<f64> = rms_m[s * n_fo..(s + 1) * n_fo]
                            .iter()
                            .map(|&v| v as f64)
                            .collect();
                        let p80_u = percentile_linear(&u0_f64, 80.0);
                        let ratio = p80_u / p80_anc;
                        if p80_u > 1e-5 && ratio > 0.015 {
                            valid_u.push((s, ratio as f32));
                        }
                    }
                    let n_valid = valid_u.len();
                    if n_valid >= 2 {
                        let act_thr = p80_anc * 0.15;
                        let mut curves_36 = [[0.0_f64; 36]; 32];
                        let mut best_off = 0usize;
                        let mut best_span = -1.0_f64;

                        for phase in 0..32 {
                            let a_base = phase * n_fo;
                            let mut act_cnt = [0usize; 36];
                            let mut hole_cnt = [0usize; 36];
                            for f in 0..n_frames_36 {
                                let f_off = f * 36;
                                for off in 0..36 {
                                    let idx = f_off + off;
                                    let a_val = anchor_m[a_base + idx];
                                    if (a_val as f64) > act_thr {
                                        act_cnt[off] += 1;
                                        for &(s, sc) in &valid_u {
                                            let u_val = rms_m[(phase * n_sb_mpc + s) * n_fo + idx];
                                            if u_val < a_val * sc * 0.06_f32 {
                                                hole_cnt[off] += 1;
                                            }
                                        }
                                    }
                                }
                            }
                            let mut mx_c = f64::NEG_INFINITY;
                            let mut mn_c = f64::INFINITY;
                            for off in 0..36 {
                                let denom = (n_valid as f64) * (act_cnt[off].max(1) as f64);
                                let v = (hole_cnt[off] as f64) / denom;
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
                                let a_base = best_off * n_fo;
                                let mut act_h1 = [0usize; 36];
                                let mut hole_h1 = [0usize; 36];
                                let mut act_h2 = [0usize; 36];
                                let mut hole_h2 = [0usize; 36];
                                for f in 0..(2 * half_36) {
                                    let f_off = f * 36;
                                    let in_h1 = f < half_36;
                                    for off in 0..36 {
                                        let idx = f_off + off;
                                        let a_val = anchor_m[a_base + idx];
                                        if (a_val as f64) > act_thr {
                                            if in_h1 {
                                                act_h1[off] += 1;
                                            } else {
                                                act_h2[off] += 1;
                                            }
                                            for &(s, sc) in &valid_u {
                                                let u_val = rms_m
                                                    [(best_off * n_sb_mpc + s) * n_fo + idx];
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

        seg_576_fft = Some(seg_fft);
        n_fft_576 = n_fft;
    }

    if z576 >= 12.0 {
        return LatticeResult::detected(z576, FAM_PQMF_576, 0.0);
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
            let seg = select_continuous_subwindow(mono, needed_512);
            seg_512_ref = Some(seg);
            let n_all_512 = n_blocks_512 * 256;
            let w_512 = kbd_512_ac3();
            let plan_256 = dct4_plan_256();
            let mut b8 = plan_256.make_batch8_scratch();

            let mut sp_512_by_band: Vec<Vec<f32>> = (0..valid_slices_512.len())
                .map(|_| vec![0.0_f32; n_all_512])
                .collect();
            for i in (0..n_all_512).step_by(8) {
                plan_256.mdct_sliding_batch8(seg, i, w_512, &mut b8);
                for (b_idx, &(k_lo_5, k_hi_5)) in valid_slices_512.iter().enumerate() {
                    let sp = sparsity_batch8(&b8.out, k_lo_5, k_hi_5);
                    sp_512_by_band[b_idx][i..i + 8].copy_from_slice(&sp);
                }
            }

            let inv_b = 1.0_f32 / (n_blocks_512 as f32);
            for (b_idx, sp_all_5) in sp_512_by_band.iter().enumerate() {
                let mut scores_512 = vec![0.0_f64; 256];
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

    if z512 >= 10.0 {
        return LatticeResult::detected(z512, FAM_MDCT_512_AC3, 0.0);
    }

    if z_mpc >= 7.5 {
        return LatticeResult::detected(z_mpc, FAM_PQMF_32, 0.0);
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
        let mut scratch = plan_960.make_scratch();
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
            let mut pre = vec![0.0_f32; mono_48.len()];
            pre[0] = mono_48[0];
            for i in 1..mono_48.len() {
                pre[i] = mono_48[i] - 0.85_f32 * mono_48[i - 1];
            }

            // Fast coarse gate on 14 frames strided by 960.
            let mut ep0_sum = 0.0_f32;
            let mut es0_sum = 0.0_f32;
            let mut emid0_sum = 0.0_f32;
            for b in 0..n_blocks_opus {
                let off = b * 960;
                fast_mdct_frame(
                    &pre[off..off + 1920],
                    w_celt,
                    plan_960,
                    &mut folded,
                    &mut mdct_out,
                    &mut scratch,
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
                let n_all = n_blocks_opus * 960;
                let mut drops_all = vec![0.0_f32; n_all];
                let inv_pass = 1.0_f32 / ((796 - 704) as f32);
                let inv_stop = 1.0_f32 / ((870 - 802) as f32);
                let mut b8_960 = plan_960.make_batch8_scratch();
                for i in (0..n_all).step_by(8) {
                    plan_960.mdct_sliding_batch8(&pre, i, w_celt, &mut b8_960);
                    let mut p_s = [0.0_f32; 8];
                    for row in &b8_960.out[704..796] {
                        for l in 0..8 {
                            p_s[l] += row[l] * row[l];
                        }
                    }
                    let mut s_s = [0.0_f32; 8];
                    for row in &b8_960.out[802..870] {
                        for l in 0..8 {
                            s_s[l] += row[l] * row[l];
                        }
                    }
                    for l in 0..8 {
                        let e_pass = p_s[l] * inv_pass + 1e-28_f32;
                        let e_stop = s_s[l] * inv_stop + 1e-28_f32;
                        drops_all[i + l] = 10.0_f32 * (e_pass / e_stop).log10();
                    }
                }
                let grid_d = fold_subgrid_scores(&drops_all, n_blocks_opus, 8, 120);
                let (z_cand_opus, med_d, mx_d) = robust_z_peak(&grid_d, 0.25);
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

    if z_opus >= 6.2 {
        return LatticeResult::detected(z_opus, FAM_CELT_960, z_opus);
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
                let seg_2048 = select_continuous_subwindow(mono, needed_2048);
                let n_all_2048 = n_blocks_2048 * 2048;
                let w_2048 = sine_4096();
                let plan_2048 = dct4_plan_2048();
                let mut b8 = plan_2048.make_batch8_scratch();
                let mut sp_2048_by_band: Vec<Vec<f32>> = (0..valid_slices_2048.len())
                    .map(|_| vec![0.0_f32; n_all_2048])
                    .collect();

                for i in (0..n_all_2048).step_by(8) {
                    plan_2048.mdct_sliding_batch8(seg_2048, i, w_2048, &mut b8);
                    for (b_idx, &(k_lo_w, k_hi_w)) in valid_slices_2048.iter().enumerate() {
                        let sp = sparsity_batch8(&b8.out, k_lo_w, k_hi_w);
                        sp_2048_by_band[b_idx][i..i + 8].copy_from_slice(&sp);
                    }
                }

                let mut z2048 = 0.0_f64;
                let inv_b = 1.0_f32 / (n_blocks_2048 as f32);
                for sp_all_w in &sp_2048_by_band {
                    let sc_128 = fold_subgrid_scores(sp_all_w, n_blocks_2048, 16, 128);
                    let (z_w128, med_w128, mx_w128) = robust_z_peak(&sc_128, 1e-3);
                    if med_w128 < 0.55 && (mx_w128 - med_w128) >= 0.018 {
                        z2048 = z2048.max(z_w128);
                    }
                    let mut sc_raw = vec![0.0_f64; 2048];
                    for o in 0..2048 {
                        let mut sum = 0.0_f32;
                        for b in 0..n_blocks_2048 {
                            sum += sp_all_w[b * 2048 + o];
                        }
                        sc_raw[o] = (sum * inv_b) as f64;
                    }
                    let (z_wraw, med_wraw, mx_wraw) = robust_z_peak(&sc_raw, 1e-3);
                    if med_wraw < 0.55 && (mx_wraw - med_wraw) >= 0.025 {
                        z2048 = z2048.max(z_wraw);
                    }
                    if z2048 >= 12.0 {
                        return LatticeResult::detected(z2048, FAM_MDCT_2048_WMA, celt_now);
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
            let plan_r = RealFftPlan::new(n_fft_r);
            let mut scratch_r = plan_r.make_scratch();
            let n_bins_r = n_fft_r / 2 + 1;
            let mut pad_r = vec![0.0_f32; n_fft_r];
            pad_r[..need_ref].copy_from_slice(s_ref_base);
            let mut spec_r = vec![Complex32::default(); n_bins_r];
            plan_r.process(&pad_r, &mut spec_r, &mut scratch_r);
            let mut shifted_spec = vec![Complex32::default(); n_bins_r];
            let mut ifft_out = vec![0.0_f32; n_fft_r];

            let mut z1024_ref = 0.0_f64;
            if allow_half_probe {
                // Step A: single +0.50 sample KBD probe at full 10-block SNR.
                let s_half = shift_from_spec(
                    &spec_r,
                    n_fft_r,
                    need_ref,
                    0.50,
                    &plan_r,
                    &mut scratch_r,
                    &mut shifted_spec,
                    &mut ifft_out,
                );
                let (z_half, mut z_half_trig) = score_mdct1024_slice_ref(
                    &s_half,
                    Mdct1024Win::Kbd.slice(),
                    k_lo_b,
                    k_hi_b,
                    n_blk_ref,
                );
                if z_half >= 10.5 {
                    return LatticeResult::detected(z_half, FAM_MDCT_1024, celt_now);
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
                        );
                        z_half_trig = z_half_trig.max(z_alt_trig);
                        z1024_ref = z1024_ref.max(z_alt);
                        if z1024_ref >= 10.5 {
                            return LatticeResult::detected(z1024_ref, FAM_MDCT_1024, celt_now);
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
                            &spec_r,
                            n_fft_r,
                            need_ref,
                            delta,
                            &plan_r,
                            &mut scratch_r,
                            &mut shifted_spec,
                            &mut ifft_out,
                        );
                        for &w_try in &q_wins {
                            let (z_sh, _) = score_mdct1024_slice_ref(
                                &s_sh,
                                w_try.slice(),
                                k_lo_b,
                                k_hi_b,
                                n_blk_ref,
                            );
                            if z_sh > z_q_best {
                                z_q_best = z_sh;
                                best_sh_sig = Some(s_sh.clone());
                            }
                            z1024_ref = z1024_ref.max(z_sh);
                            if z1024_ref >= 10.5 {
                                return LatticeResult::detected(
                                    z1024_ref,
                                    FAM_MDCT_1024,
                                    celt_now,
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
                                );
                                z1024_ref = z1024_ref.max(z_sh);
                                if z1024_ref >= 10.5 {
                                    return LatticeResult::detected(
                                        z1024_ref,
                                        FAM_MDCT_1024,
                                        celt_now,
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
                        &spec_r,
                        n_fft_r,
                        need_ref,
                        delta,
                        &plan_r,
                        &mut scratch_r,
                        &mut shifted_spec,
                        &mut ifft_out,
                    );
                    let (z_sh, _) = score_mdct1024_slice_ref(
                        &s_sh,
                        w_best.slice(),
                        k_lo_b,
                        k_hi_b,
                        n_blk_ref,
                    );
                    if z_sh > z1024_ref {
                        z1024_ref = z_sh;
                        best_sh_sig = Some(s_sh);
                    }
                    if z1024_ref >= 10.5 {
                        return LatticeResult::detected(z1024_ref, FAM_MDCT_1024, celt_now);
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
                            );
                            z1024_ref = z1024_ref.max(z_sh);
                            if z1024_ref >= 10.5 {
                                return LatticeResult::detected(z1024_ref, FAM_MDCT_1024, celt_now);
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
            let plan_mr = RealFftPlan::new(n_fft_mr);
            let mut scratch_mr = plan_mr.make_scratch();
            let n_bins_mr = n_fft_mr / 2 + 1;
            let mut pad_mr = vec![0.0_f32; n_fft_mr];
            pad_mr[..need_mref].copy_from_slice(s_mref_base);
            let mut spec_mr = vec![Complex32::default(); n_bins_mr];
            plan_mr.process(&pad_mr, &mut spec_mr, &mut scratch_mr);
            let mut shifted_spec = vec![Complex32::default(); n_bins_mr];
            let mut ifft_out = vec![0.0_f32; n_fft_mr];

            for &delta in &frac_shifts {
                let s_msh = shift_from_spec(
                    &spec_mr,
                    n_fft_mr,
                    need_mref,
                    delta,
                    &plan_mr,
                    &mut scratch_mr,
                    &mut shifted_spec,
                    &mut ifft_out,
                );
                let (z_msh, _) = score_mdct1024_slice_ref(
                    &s_msh,
                    w_mid_b.slice(),
                    k_lo_mb,
                    k_hi_mb,
                    n_blk_mref,
                );
                if z_msh >= 11.0 {
                    return LatticeResult::detected(z_msh, FAM_MDCT_1024, celt_now);
                }
            }
        }
    }

    // PQMF-576 fractional refinement.
    if let (Some((bank_fft_mp3, mp3_sbs)), Some(ref seg_fft_576)) = (best_576_cand, seg_576_fft) {
        if n_fft_576 > 0 && ((6.0..12.0).contains(&z576) || z576_trig >= 5.5) {
            let plan_576 = RealFftPlan::new(n_fft_576);
            let mut scratch_576 = plan_576.make_scratch();
            let n_bins_576 = seg_fft_576.len();
            let mut shifted_seg = vec![Complex32::default(); n_bins_576];
            let mut prod_buf = vec![Complex32::default(); n_bins_576];
            let mut conv_buf = vec![0.0_f32; n_fft_576];
            let all_sbs: Vec<usize> = (0..mp3_sbs.len()).collect();
            let mut z576_ref = 0.0_f64;

            for &delta in &frac_shifts {
                let step = -2.0 * PI * delta / (n_fft_576 as f64);
                for k in 0..n_bins_576 {
                    let ang = step * (k as f64);
                    let ph = Complex32::new(ang.cos() as f32, ang.sin() as f32);
                    shifted_seg[k] = seg_fft_576[k].mul(ph);
                }
                let mut sb_sh: Vec<Vec<f32>> = Vec::with_capacity(bank_fft_mp3.len());
                for b in 0..bank_fft_mp3.len() {
                    for k in 0..n_bins_576 {
                        prod_buf[k] = shifted_seg[k].mul(bank_fft_mp3[b][k]);
                    }
                    plan_576.process_inverse(&prod_buf, &mut conv_buf, &mut scratch_576);
                    sb_sh.push(conv_buf[511..needed_576].to_vec());
                }
                let m_sub_sh = (needed_576 - 511) / 32;
                if let Some((c_sh5, mf_sh)) =
                    compute_pqmf_576_coeffs_per_subband(&sb_sh, &mp3_sbs, m_sub_sh)
                {
                    let sb_refs: Vec<&[f32]> = c_sh5.iter().map(Vec::as_slice).collect();
                    let (z_sh5, _, _, _) = score_pqmf_576_subbands(&sb_refs, &all_sbs, mf_sh);
                    if z_sh5 > 0.0 {
                        z576_ref = z576_ref.max(z_sh5);
                        if z576_ref >= 12.5 {
                            return LatticeResult::detected(z576_ref, FAM_PQMF_576, celt_now);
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
            let plan_5r = RealFftPlan::new(n_fft_5r);
            let mut scratch_5r = plan_5r.make_scratch();
            let n_bins_5r = n_fft_5r / 2 + 1;
            let mut pad_5r = vec![0.0_f32; n_fft_5r];
            pad_5r[..need_5r].copy_from_slice(s5_base);
            let mut spec_5r = vec![Complex32::default(); n_bins_5r];
            plan_5r.process(&pad_5r, &mut spec_5r, &mut scratch_5r);
            let mut shifted_spec = vec![Complex32::default(); n_bins_5r];
            let mut ifft_out = vec![0.0_f32; n_fft_5r];

            let w_512 = kbd_512_ac3();
            let plan_256 = dct4_plan_256();
            let mut b8_256 = plan_256.make_batch8_scratch();
            let inv_b = 1.0_f32 / (n_blk_5r as f32);
            let mut z512_ref = 0.0_f64;

            for &delta in &frac_shifts {
                let s5_sh = shift_from_spec(
                    &spec_5r,
                    n_fft_5r,
                    need_5r,
                    delta,
                    &plan_5r,
                    &mut scratch_5r,
                    &mut shifted_spec,
                    &mut ifft_out,
                );
                let mut sp5_sh = vec![0.0_f32; n_all_5r];
                for i in (0..n_all_5r).step_by(8) {
                    plan_256.mdct_sliding_batch8(&s5_sh, i, w_512, &mut b8_256);
                    let sp = sparsity_batch8(&b8_256.out, k_lo_5b, k_hi_5b);
                    sp5_sh[i..i + 8].copy_from_slice(&sp);
                }
                let mut sc5_sh = vec![0.0_f64; 256];
                for o in 0..256 {
                    let mut sum = 0.0_f32;
                    for b in 0..n_blk_5r {
                        sum += sp5_sh[b * 256 + o];
                    }
                    sc5_sh[o] = (sum * inv_b) as f64;
                }
                let (z5_sh, med5_sh, mx5_sh) = robust_z_peak(&sc5_sh, 1e-3);
                if med5_sh < 0.65 && (mx5_sh - med5_sh) >= 0.008 {
                    z512_ref = z512_ref.max(z5_sh);
                    if z512_ref >= 11.0 {
                        return LatticeResult::detected(z512_ref, FAM_MDCT_512_AC3, celt_now);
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
    }
}

fn detect_lapped_codec_grid(
    mono: &[f32],
    sr: u32,
    ceiling_hz: Option<f64>,
    skip_celt: bool,
    allow_half_probe: bool,
    allow_wma: bool,
) -> LatticeResult {
    if !(41000..=48000).contains(&sr) {
        return LatticeResult::neutral();
    }
    if ceiling_hz.is_some_and(|c| c < 4500.0) {
        return LatticeResult::neutral();
    }
    if ceiling_hz.is_none_or(|c| c >= 17500.0) {
        return eval_lapped_codec_grid(mono, sr, ceiling_hz, skip_celt, allow_half_probe, allow_wma);
    }
    let eff_ceil = 9500.0_f64.max(ceiling_hz.unwrap_or(9500.0));
    let mut res_adapt = eval_lapped_codec_grid(
        mono,
        sr,
        Some(eff_ceil),
        skip_celt,
        allow_half_probe,
        allow_wma,
    );
    if res_adapt.detected {
        return res_adapt;
    }
    let res_fb = eval_lapped_codec_grid(mono, sr, None, skip_celt, false, false);
    if res_fb.detected {
        return res_fb;
    }
    let celt_best = res_adapt.celt_snr.max(res_fb.celt_snr);
    if celt_best > res_adapt.celt_snr {
        res_adapt.celt_snr = round_half_even(celt_best, 2);
    }
    res_adapt
}

// ─── CHANNEL EXTRACTION & POST-STFT PROBES ───────────────────────────────────

fn extract_channel(blk: &SelectedBlock, ch: usize) -> Vec<f32> {
    blk.audio
        .chunks_exact(blk.channels)
        .map(|f| f[ch])
        .collect()
}

fn diff_energy(sig: &[f32]) -> f64 {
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

fn dot_f64(sig: &[f32]) -> f64 {
    let mut s = 0.0_f64;
    for &v in sig {
        let vf = v as f64;
        s += vf * vf;
    }
    s
}

/// Post-STFT stage 2: multi-channel / multi-block lapped codec lattice probe (41–48 kHz).
pub(crate) fn probe_lapped_codec_lattice(
    chosen: &[SelectedBlock],
    mc_pair: &[usize],
    sr: u32,
    ceiling_val: i64,
    unclipped_block: Option<(&[f32], usize)>,
) -> Map<String, Value> {
    if chosen.is_empty() {
        return LatticeResult::neutral().to_map(true);
    }
    let mut ranked: Vec<&SelectedBlock> = chosen.iter().collect();
    ranked.sort_by(|a, b| {
        let ka = a.n_frames() >= 24576;
        let kb = b.n_frames() >= 24576;
        kb.cmp(&ka).then_with(|| b.e_diff.total_cmp(&a.e_diff))
    });
    let best_blk = ranked[0];
    let ceil_opt = Some(ceiling_val as f64);

    let (mono_blk, opp_blk, asym_ch) = if best_blk.channels > 1 && mc_pair.len() >= 2 {
        let c0 = mc_pair[0];
        let c1 = mc_pair[1];
        let ch0_vec = extract_channel(best_blk, c0);
        let ch1_vec = extract_channel(best_blk, c1);
        let el = diff_energy(&ch0_vec);
        let er = diff_energy(&ch1_vec);
        let asym = (el - er).abs() > 0.25 * el.max(er).max(1e-12);
        if el >= er {
            (ch0_vec, Some(ch1_vec), asym)
        } else {
            (ch1_vec, Some(ch0_vec), asym)
        }
    } else {
        let ch0 = if best_blk.channels > 1 && !mc_pair.is_empty() {
            mc_pair[0]
        } else {
            0
        };
        (extract_channel(best_blk, ch0), None, false)
    };

    let mut best_celt_snr = 0.0_f64;
    let mut record = |res: &LatticeResult| {
        if res.celt_snr > best_celt_snr {
            best_celt_snr = res.celt_snr;
        }
    };

    let mut lat = detect_lapped_codec_grid(&mono_blk, sr, ceil_opt, false, true, true);
    record(&lat);

    if !lat.detected && (asym_ch || lat.snr >= 3.2) {
        if let Some(ref opp) = opp_blk {
            let lat_opp = detect_lapped_codec_grid(opp, sr, ceil_opt, false, false, false);
            record(&lat_opp);
            if lat_opp.detected || lat_opp.snr > lat.snr {
                lat = lat_opp;
            }
        }
    }

    if !lat.detected && best_blk.channels > 1 && mc_pair.len() >= 2 && (asym_ch || lat.snr >= 3.2) {
        let c0 = mc_pair[0];
        let c1 = mc_pair[1];
        let ch0_vec = extract_channel(best_blk, c0);
        let ch1_vec = extract_channel(best_blk, c1);
        let mut mid_blk: Vec<f32> = ch0_vec
            .iter()
            .zip(ch1_vec.iter())
            .map(|(&l, &r)| 0.5_f32 * (l + r))
            .collect();
        let max_ch_e = dot_f64(&ch0_vec).max(dot_f64(&ch1_vec)).max(0.0);
        if dot_f64(&mid_blk) <= 1e-6 * max_ch_e {
            mid_blk = ch0_vec
                .iter()
                .zip(ch1_vec.iter())
                .map(|(&l, &r)| 0.5_f32 * (l - r))
                .collect();
        }
        let lat_mid = detect_lapped_codec_grid(&mid_blk, sr, ceil_opt, false, false, false);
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
            continue;
        }
        let sec_mono = if sec_blk.channels > 1 && mc_pair.len() >= 2 {
            let ch0_vec = extract_channel(sec_blk, mc_pair[0]);
            let ch1_vec = extract_channel(sec_blk, mc_pair[1]);
            if diff_energy(&ch0_vec) >= diff_energy(&ch1_vec) {
                ch0_vec
            } else {
                ch1_vec
            }
        } else {
            let ch0 = if sec_blk.channels > 1 && !mc_pair.is_empty() {
                mc_pair[0]
            } else {
                0
            };
            extract_channel(sec_blk, ch0)
        };
        let lat_sec =
            detect_lapped_codec_grid(&sec_mono, sr, ceil_opt, false, false, sec_idx == 0);
        record(&lat_sec);
        if lat_sec.detected && (sec_idx == 0 || lat_sec.family == Some(FAM_CELT_960)) {
            lat = lat_sec;
        }
    }

    if !lat.detected {
        if let Some((u_audio, u_channels)) = unclipped_block {
            let u_frames = u_audio.len() / u_channels.max(1);
            if u_frames >= 24576 {
                let u_chans: Vec<Vec<f32>> = if u_channels > 1 && mc_pair.len() >= 2 {
                    vec![
                        u_audio
                            .chunks_exact(u_channels)
                            .map(|f| f[mc_pair[0]])
                            .collect(),
                        u_audio
                            .chunks_exact(u_channels)
                            .map(|f| f[mc_pair[1]])
                            .collect(),
                    ]
                } else {
                    let ch0 = if u_channels > 1 && !mc_pair.is_empty() {
                        mc_pair[0]
                    } else {
                        0
                    };
                    vec![u_audio.chunks_exact(u_channels).map(|f| f[ch0]).collect()]
                };
                for u_mono in &u_chans {
                    let lat_u = detect_lapped_codec_grid(u_mono, sr, ceil_opt, false, false, false);
                    record(&lat_u);
                    if lat_u.detected {
                        lat = lat_u;
                        break;
                    }
                    if lat_u.snr > lat.snr {
                        lat = lat_u;
                    }
                }
            }
        }
    }

    if best_celt_snr > lat.celt_snr {
        lat.celt_snr = round_half_even(best_celt_snr, 2);
    }
    lat.to_map(true)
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
    if chosen.is_empty() {
        return LatticeResult::neutral().to_map(false);
    }
    let target_rates: [u32; 2] = if sr.is_multiple_of(48000) {
        [48000, 44100]
    } else if sr.is_multiple_of(44100) {
        [44100, 48000]
    } else {
        return LatticeResult::neutral().to_map(false);
    };

    let min_len = 65536 * ((sr / 88200).max(1) as usize);
    let mut ranked: Vec<&SelectedBlock> = chosen.iter().collect();
    ranked.sort_by(|a, b| {
        let ka = a.n_frames() >= min_len;
        let kb = b.n_frames() >= min_len;
        kb.cmp(&ka).then_with(|| b.e_diff.total_cmp(&a.e_diff))
    });
    let best_blk = ranked[0];
    let best_start = best_blk.start;

    let (mono_blk, opp_blk, asym_ch) = if best_blk.channels > 1 && mc_pair.len() >= 2 {
        let c0 = mc_pair[0];
        let c1 = mc_pair[1];
        let ch0_vec = extract_channel(best_blk, c0);
        let ch1_vec = extract_channel(best_blk, c1);
        let el = diff_energy(&ch0_vec);
        let er = diff_energy(&ch1_vec);
        let asym = el.min(er) < 0.25 * el.max(er).max(1e-12);
        if el >= er {
            (ch0_vec, Some(ch1_vec), asym)
        } else {
            (ch1_vec, Some(ch0_vec), asym)
        }
    } else {
        let ch0 = if best_blk.channels > 1 && !mc_pair.is_empty() {
            mc_pair[0]
        } else {
            0
        };
        (extract_channel(best_blk, ch0), None, false)
    };

    let eff_ceil = if ceiling_val >= 16500 {
        None
    } else {
        Some(ceiling_val as f64)
    };

    let probe_channel = |ch_blk: &[f32]| -> LatticeResult {
        let mut best_res = LatticeResult::neutral();
        for &tgt_sr in &target_rates {
            let sig_dec = decimate_hires_to_target(ch_blk, sr, tgt_sr, best_start);
            if sig_dec.len() < 24576 {
                continue;
            }
            let skip_celt = tgt_sr == 44100 && target_rates.contains(&48000);
            let cand = detect_lapped_codec_grid(&sig_dec, tgt_sr, eff_ceil, skip_celt, false, true);
            if better_hires_lattice(&cand, &best_res) {
                best_res = cand.clone();
            }
            if cand.detected && is_high_selectivity_family(cand.family) {
                return cand;
            }
        }
        best_res
    };

    let mut lat = probe_channel(&mono_blk);
    if !(lat.detected && is_high_selectivity_family(lat.family))
        && (asym_ch || lat.snr >= 6.5)
    {
        if let Some(ref opp) = opp_blk {
            let lat_opp = probe_channel(opp);
            if better_hires_lattice(&lat_opp, &lat) {
                lat = lat_opp;
            }
        }
    }

    // Match Python: Hi-Res returns celt_lattice_snr only when `detect_lapped_codec_grid` ran.
    let include_celt = lat.detected || lat.snr > 0.0 || lat.celt_snr > 0.0;
    lat.to_map(include_celt)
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
}
