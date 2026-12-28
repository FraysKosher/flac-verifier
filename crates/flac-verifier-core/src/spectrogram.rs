// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 FLAC VERIFIER Contributors
//! Bounded-memory full-track dBFS spectrogram grid builder (presentation-only).
//!
//! Direct port of `_motor_espectral._FullTrackSpectrogramAccumulator` and
//! `spectrogram_bridge._quantize_db_to_u8` producing a `720 x 320` uint8 dBFS
//! grid (`[-130.0, 0.0]` dBFS) in one streaming pass. Shared across `wasm32`,
//! the Tauri v2 interactive Canvas spectrogram bridge, and PNG rendering.

#![allow(clippy::needless_range_loop)]

use std::io::Cursor;
use std::sync::Arc;

use crate::audio_io::{
    classify_audio_io_error, detect_format_reader, parse_audio_header_reader,
    stream_audio_planar_cancellable,
};
use crate::bits::{round_half_even, FRAMES_BY_BLOCK};
use crate::fft::{cached_rfft_plan, Complex32, RealFftPlan, RealFftScratch};
use crate::spectral::periodic_hann_f32;

pub const DEFAULT_GRID_WIDTH: usize = 720;
pub const DEFAULT_GRID_HEIGHT: usize = 320;
pub const SPECTRO_DB_MIN: f32 = -130.0;
pub const SPECTRO_DB_MAX: f32 = 0.0;

#[derive(Debug, Clone)]
pub struct SpectrogramGrid {
    pub width: usize,
    pub height: usize,
    pub sample_rate: u32,
    pub nyquist_hz: f64,
    pub duration_s: f64,
    pub min_db: f32,
    pub max_db: f32,
    /// Row-major `[height][width]` quantized uint8 pixels (`row 0 = 0 Hz`, `row height-1 = Nyquist`).
    pub grid_bytes: Vec<u8>,
}

/// Single-pass streaming full-track spectrogram accumulator matching
/// `_motor_espectral._FullTrackSpectrogramAccumulator`.
pub struct FullTrackSpectrogramAccumulator {
    sr: u32,
    channels: usize,
    scale_f32: f32,
    width: usize,
    height: usize,
    total_frames: usize,
    n_fft: usize,
    hop: usize,
    read_len: usize,
    scaled_win: Vec<f32>,
    bin_edges: Vec<usize>,
    use_reduceat: bool,
    plan: Arc<RealFftPlan>,
    scratch: RealFftScratch,
    fft_in: Vec<f32>,
    fft_out: Vec<Complex32>,
    power_buf: Vec<f32>,
    rows_buf: Vec<f32>,
    offset: usize,
    buf_start: usize,
    work_buf: Vec<f32>,
    fixed_mode: bool,
    grid: Vec<f32>, // [height * width], row-major
    filled: Vec<bool>,
    next_col: usize,
    targets: Vec<usize>,
    dyn_cols: Vec<Vec<f32>>,
    dyn_step: usize,
    dyn_next_target: usize,
}

impl FullTrackSpectrogramAccumulator {
    pub fn new(
        sr: u32,
        channels: usize,
        bits_per_sample: u32,
        width: usize,
        height: usize,
        total_frames: u64,
    ) -> Self {
        let width = width.clamp(16, 4096);
        let height = height.clamp(16, 4096);
        let total = total_frames.min(usize::MAX as u64) as usize;

        let mut n_fft: usize = if sr >= 88200 { 4096 } else { 2048 };
        if total > 0 && total < n_fft {
            let floor_pow2 = total.max(256).next_power_of_two();
            n_fft = if floor_pow2 > total.max(256) {
                (floor_pow2 >> 1).max(256)
            } else {
                floor_pow2.max(256)
            };
        }
        let hop = (n_fft / 2).max(1);
        let read_len = n_fft + hop;

        let win = periodic_hann_f32(n_fft);
        let sum_w: f64 = win.iter().map(|&w| w as f64).sum();
        let scale = (2.0 / sum_w.max(1e-12)) as f32;
        let scaled_win: Vec<f32> = win.iter().map(|&w| w * scale).collect();

        let n_bins = n_fft / 2 + 1;
        let bin_edges: Vec<usize> = (0..=height)
            .map(|i| (i * n_bins) / height)
            .collect();
        let use_reduceat = n_bins >= height;

        let plan = cached_rfft_plan(n_fft);
        let scratch = plan.make_scratch();
        let fft_in = vec![0.0_f32; n_fft];
        let fft_out = vec![Complex32::default(); n_bins];
        let power_buf = vec![0.0_f32; n_bins];
        let rows_buf = vec![0.0_f32; height];
        let scale_f32 = (1.0 / ((1u64 << bits_per_sample.saturating_sub(1)) as f64)) as f32;

        let fixed_mode = total > 0;
        let (grid, filled, targets, dyn_step) = if fixed_mode {
            let max_start = total.saturating_sub(n_fft);
            let targets = if width > 1 && max_start > 0 {
                (0..width)
                    .map(|i| (((i as f64) * (max_start as f64)) / ((width - 1) as f64)) as usize)
                    .collect()
            } else {
                vec![0usize; width]
            };
            (vec![0.0_f32; height * width], vec![false; width], targets, 0)
        } else {
            (
                Vec::new(),
                Vec::new(),
                Vec::new(),
                n_fft.max((sr as usize) / 10),
            )
        };

        Self {
            sr,
            channels: channels.max(1),
            scale_f32,
            width,
            height,
            total_frames: total,
            n_fft,
            hop,
            read_len,
            scaled_win,
            bin_edges,
            use_reduceat,
            plan,
            scratch,
            fft_in,
            fft_out,
            power_buf,
            rows_buf,
            offset: 0,
            buf_start: 0,
            work_buf: Vec::new(),
            fixed_mode,
            grid,
            filled,
            next_col: 0,
            targets,
            dyn_cols: Vec::new(),
            dyn_step,
            dyn_next_target: 0,
        }
    }

    fn fill_rows_from_power(&mut self) {
        let power = &self.power_buf;
        if self.use_reduceat {
            for r in 0..self.height {
                let a = self.bin_edges[r];
                let b = self.bin_edges[r + 1].max(a + 1).min(power.len());
                self.rows_buf[r] = slice_max_f32(&power[a..b]);
            }
        } else {
            let n_bins = power.len();
            if n_bins == 0 {
                self.rows_buf.fill(0.0_f32);
                return;
            }
            for r in 0..self.height {
                let pos = (r as f64) * ((n_bins - 1) as f64) / ((self.height - 1).max(1) as f64);
                let lo = (pos.floor() as usize).min(n_bins - 1);
                let hi = (lo + 1).min(n_bins - 1);
                let frac = (pos - (lo as f64)) as f32;
                self.rows_buf[r] = power[lo] * (1.0 - frac) + power[hi] * frac;
            }
        }
    }

    fn compute_column_rows_into_buf(&mut self, rel: usize, end: usize) {
        let n_fft = self.n_fft;
        let n_bins = n_fft / 2 + 1;
        let slice_len = end - rel;
        self.power_buf.fill(0.0_f32);

        if slice_len >= n_fft {
            mul_slice_into(&self.work_buf[rel..rel + n_fft], &self.scaled_win, &mut self.fft_in);
            self.plan
                .process(&self.fft_in, &mut self.fft_out, &mut self.scratch);
            complex_power_set(&self.fft_out[..n_bins], &mut self.power_buf[..n_bins]);
            if slice_len >= n_fft + self.hop {
                let off = rel + self.hop;
                mul_slice_into(&self.work_buf[off..off + n_fft], &self.scaled_win, &mut self.fft_in);
                self.plan
                    .process(&self.fft_in, &mut self.fft_out, &mut self.scratch);
                complex_power_max(&self.fft_out[..n_bins], &mut self.power_buf[..n_bins]);
            }
        } else if slice_len > 0 {
            self.fft_in.fill(0.0_f32);
            mul_slice_into(
                &self.work_buf[rel..rel + slice_len],
                &self.scaled_win[..slice_len],
                &mut self.fft_in[..slice_len],
            );
            self.plan
                .process(&self.fft_in, &mut self.fft_out, &mut self.scratch);
            complex_power_set(&self.fft_out[..n_bins], &mut self.power_buf[..n_bins]);
        }

        self.fill_rows_from_power();
    }

    fn push_mono_samples(&mut self, samples: &[i32], n_frames: usize) {
        if n_frames == 0 || samples.is_empty() {
            return;
        }
        let n_ch = self.channels;
        let sf = self.scale_f32;
        let used = (n_frames * n_ch).min(samples.len());
        let slice = &samples[..used];
        let out_frames = used / n_ch;
        let old_len = self.work_buf.len();
        self.work_buf.resize(old_len + out_frames, 0.0_f32);
        let dst = &mut self.work_buf[old_len..];
        match n_ch {
            2 => {
                let half_sf = 0.5_f32 * sf;
                push_mono_interleaved_stereo(slice, half_sf, dst);
            }
            1 => {
                push_mono_i32_scaled(&slice[..out_frames], sf, dst);
            }
            _ => {
                let inv = sf / (n_ch as f32);
                for (i, frame) in slice.chunks_exact(n_ch).enumerate() {
                    let mut sum = 0.0_f32;
                    for &s in frame {
                        sum += s as f32;
                    }
                    dst[i] = sum * inv;
                }
            }
        }
    }

    fn push_mono_planar(&mut self, channels: &[&[i32]], skip: usize, n_frames: usize) {
        if n_frames == 0 || channels.is_empty() {
            return;
        }
        let avail = channels
            .iter()
            .map(|c| c.len().saturating_sub(skip))
            .min()
            .unwrap_or(0);
        let used = n_frames.min(avail);
        if used == 0 {
            return;
        }
        let n_ch = self.channels;
        let sf = self.scale_f32;
        let old_len = self.work_buf.len();
        self.work_buf.resize(old_len + used, 0.0_f32);
        let dst = &mut self.work_buf[old_len..];
        if n_ch == 2 && channels.len() >= 2 {
            let half_sf = 0.5_f32 * sf;
            push_mono_planar_stereo(
                &channels[0][skip..skip + used],
                &channels[1][skip..skip + used],
                half_sf,
                dst,
            );
        } else if n_ch == 1 {
            push_mono_i32_scaled(&channels[0][skip..skip + used], sf, dst);
        } else {
            let inv = sf / (n_ch as f32);
            let ch_cnt = channels.len().min(n_ch);
            for i in 0..used {
                let mut sum = 0.0_f32;
                for ch in &channels[..ch_cnt] {
                    sum += ch[skip + i] as f32;
                }
                dst[i] = sum * inv;
            }
        }
    }

    pub fn add_interleaved_i32(&mut self, samples: &[i32], n_frames: usize) {
        if n_frames == 0 {
            return;
        }

        if self.fixed_mode {
            let Some((skip, blk_end)) = self.prepare_fixed_block(n_frames) else {
                return;
            };
            let start_sample = skip.saturating_mul(self.channels);
            if start_sample < samples.len() {
                self.push_mono_samples(&samples[start_sample..], n_frames - skip);
            }
            self.finish_fixed_block(blk_end);
            return;
        }

        let rem_len = self.work_buf.len();
        let base_offset = self.offset.saturating_sub(rem_len);
        self.push_mono_samples(samples, n_frames);
        self.finish_dynamic_block(base_offset, n_frames);
    }

    /// Planar streaming entry point matching `stream_flac_planar_cancellable`.
    pub fn add_planar_i32(&mut self, channels: &[&[i32]], n_frames: usize, offset: u64) {
        let _ = offset;
        if n_frames == 0 || channels.is_empty() {
            return;
        }

        if self.fixed_mode {
            let Some((skip, blk_end)) = self.prepare_fixed_block(n_frames) else {
                return;
            };
            self.push_mono_planar(channels, skip, n_frames - skip);
            self.finish_fixed_block(blk_end);
            return;
        }

        let rem_len = self.work_buf.len();
        let base_offset = self.offset.saturating_sub(rem_len);
        self.push_mono_planar(channels, 0, n_frames);
        self.finish_dynamic_block(base_offset, n_frames);
    }

    fn prepare_fixed_block(&mut self, n_frames: usize) -> Option<(usize, usize)> {
        let blk_start = self.offset;
        let blk_end = blk_start + n_frames;
        self.offset = blk_end;

        if self.next_col >= self.width {
            self.work_buf.clear();
            return None;
        }
        let next_tgt = self.targets[self.next_col];
        if blk_end <= next_tgt {
            self.work_buf.clear();
            return None;
        }
        if !self.work_buf.is_empty() && self.buf_start < next_tgt {
            let drop_n = (next_tgt - self.buf_start).min(self.work_buf.len());
            if drop_n >= self.work_buf.len() {
                self.work_buf.clear();
            } else {
                let rem = self.work_buf.len() - drop_n;
                self.work_buf.copy_within(drop_n.., 0);
                self.work_buf.truncate(rem);
                self.buf_start += drop_n;
            }
        }
        let skip = if self.work_buf.is_empty() {
            let s = next_tgt.saturating_sub(blk_start);
            self.buf_start = blk_start + s;
            s
        } else {
            0
        };
        Some((skip, blk_end))
    }

    fn finish_fixed_block(&mut self, blk_end: usize) {
        let base_offset = self.buf_start;
        let n_avail = self.work_buf.len();
        if n_avail >= self.n_fft {
            let max_target = base_offset + n_avail - self.n_fft;
            while self.next_col < self.width && self.targets[self.next_col] <= max_target {
                let col = self.next_col;
                let tgt = self.targets[col];
                self.next_col += 1;
                let rel = tgt.saturating_sub(base_offset);
                let end = (rel + self.read_len).min(n_avail);
                self.compute_column_rows_into_buf(rel, end);
                for r in 0..self.height {
                    self.grid[r * self.width + col] = self.rows_buf[r];
                }
                self.filled[col] = true;
            }
        }

        if self.next_col >= self.width {
            self.work_buf.clear();
        } else {
            let keep_from = self.targets[self.next_col];
            if keep_from >= blk_end {
                self.work_buf.clear();
            } else if keep_from > self.buf_start {
                let drop_n = (keep_from - self.buf_start).min(self.work_buf.len());
                let rem = self.work_buf.len() - drop_n;
                if rem == 0 {
                    self.work_buf.clear();
                } else {
                    self.work_buf.copy_within(drop_n.., 0);
                    self.work_buf.truncate(rem);
                    self.buf_start += drop_n;
                }
            }
        }
    }

    fn finish_dynamic_block(&mut self, base_offset: usize, n_frames: usize) {
        self.offset += n_frames;
        let n_avail = self.work_buf.len();

        if n_avail >= self.n_fft {
            let max_target = base_offset + n_avail - self.n_fft;
            while self.dyn_next_target <= max_target {
                let tgt = self.dyn_next_target;
                self.dyn_next_target += self.dyn_step;
                let rel = tgt.saturating_sub(base_offset);
                let end = (rel + self.read_len).min(n_avail);
                self.compute_column_rows_into_buf(rel, end);
                self.dyn_cols.push(self.rows_buf.clone());
                while self.dyn_cols.len() >= 2 * self.width {
                    let n_pairs = self.dyn_cols.len() / 2;
                    let mut folded = Vec::with_capacity(n_pairs);
                    for j in 0..n_pairs {
                        let a = &self.dyn_cols[2 * j];
                        let b = &self.dyn_cols[2 * j + 1];
                        let merged: Vec<f32> =
                            a.iter().zip(b.iter()).map(|(&x, &y)| x.max(y)).collect();
                        folded.push(merged);
                    }
                    self.dyn_cols = folded;
                    self.dyn_step *= 2;
                }
            }
        }

        let keep = self.read_len.min(n_avail);
        if keep > 0 && keep < n_avail {
            self.work_buf.copy_within(n_avail - keep..n_avail, 0);
            self.work_buf.truncate(keep);
        } else if keep == 0 {
            self.work_buf.clear();
        }
    }

    pub fn finalize(mut self) -> SpectrogramGrid {
        let duration_s = (self.total_frames.max(self.offset) as f64) / (self.sr as f64);
        let grid_lin: Vec<f32> = if self.fixed_mode {
            let any_filled = self.filled.iter().any(|&f| f);
            let all_filled = self.filled.iter().all(|&f| f);
            if !any_filled && !self.work_buf.is_empty() {
                let wlen = self.work_buf.len();
                self.compute_column_rows_into_buf(0, wlen);
                for r in 0..self.height {
                    let val = self.rows_buf[r];
                    for c in 0..self.width {
                        self.grid[r * self.width + c] = val;
                    }
                }
            } else if any_filled && !all_filled {
                let mut last_col = vec![0.0_f32; self.height];
                for c in 0..self.width {
                    if self.filled[c] {
                        for r in 0..self.height {
                            last_col[r] = self.grid[r * self.width + c];
                        }
                    } else {
                        for r in 0..self.height {
                            self.grid[r * self.width + c] = last_col[r];
                        }
                    }
                }
            }
            self.grid
        } else {
            let mut out = vec![0.0_f32; self.height * self.width];
            if self.dyn_cols.is_empty() {
                if !self.work_buf.is_empty() {
                    let wlen = self.work_buf.len();
                    self.compute_column_rows_into_buf(0, wlen);
                    for r in 0..self.height {
                        let val = self.rows_buf[r];
                        for c in 0..self.width {
                            out[r * self.width + c] = val;
                        }
                    }
                }
            } else {
                let n_cols = self.dyn_cols.len();
                if n_cols == self.width {
                    for c in 0..self.width {
                        for r in 0..self.height {
                            out[r * self.width + c] = self.dyn_cols[c][r];
                        }
                    }
                } else if n_cols > self.width {
                    for c in 0..self.width {
                        let a = (c * n_cols) / self.width;
                        let b = (((c + 1) * n_cols) / self.width).max(a + 1).min(n_cols);
                        for r in 0..self.height {
                            let mut mx = 0.0_f32;
                            for col in &self.dyn_cols[a..b] {
                                if col[r] > mx {
                                    mx = col[r];
                                }
                            }
                            out[r * self.width + c] = mx;
                        }
                    }
                } else {
                    for c in 0..self.width {
                        let src = (((c as f64) * ((n_cols - 1) as f64))
                            / ((self.width - 1).max(1) as f64))
                            .round_ties_even() as usize;
                        let src = src.min(n_cols - 1);
                        for r in 0..self.height {
                            out[r * self.width + c] = self.dyn_cols[src][r];
                        }
                    }
                }
            }
            out
        };

        let span = SPECTRO_DB_MAX - SPECTRO_DB_MIN;
        let inv_span = 1.0_f32 / span;
        let mut grid_bytes = vec![0u8; grid_lin.len()];
        quantize_power_to_u8(&grid_lin, inv_span, &mut grid_bytes);

        SpectrogramGrid {
            width: self.width,
            height: self.height,
            sample_rate: self.sr,
            nyquist_hz: (self.sr as f64) * 0.5,
            duration_s: round_half_even(duration_s, 3),
            min_db: SPECTRO_DB_MIN,
            max_db: SPECTRO_DB_MAX,
            grid_bytes,
        }
    }
}

#[inline]
fn quantize_power_to_u8(grid_lin: &[f32], inv_span: f32, out: &mut [u8]) {
    debug_assert_eq!(grid_lin.len(), out.len());
    for (&p, dst) in grid_lin.iter().zip(out.iter_mut()) {
        *dst = if p <= 1e-14_f32 {
            0
        } else if p >= 1.0_f32 {
            255
        } else {
            let db = 10.0_f32 * p.max(1e-16_f32).log10();
            let norm = ((db - SPECTRO_DB_MIN) * inv_span).clamp(0.0_f32, 1.0_f32);
            (norm * 255.0_f32).round_ties_even() as u8
        };
    }
}

#[inline]
fn slice_max_f32(vals: &[f32]) -> f32 {
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    if vals.len() >= 16 && crate::fft::cpu_has_avx2_fma() {
        // SAFETY: `vals.len() >= 16` and runtime `avx2` + `fma` verified.
        return unsafe { slice_max_f32_avx2(vals) };
    }
    #[cfg(target_arch = "aarch64")]
    if vals.len() >= 8 && crate::fft::cpu_has_neon() {
        // SAFETY: `vals.len() >= 8` and runtime `neon` verified.
        return unsafe { slice_max_f32_neon(vals) };
    }
    #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
    if vals.len() >= 8 {
        // SAFETY: `vals.len() >= 8` and `simd128` active.
        return unsafe { slice_max_f32_wasm_simd128(vals) };
    }
    slice_max_f32_scalar(vals)
}

#[inline]
fn slice_max_f32_scalar(vals: &[f32]) -> f32 {
    let mut mx = 0.0_f32;
    for &v in vals {
        if v > mx {
            mx = v;
        }
    }
    mx
}

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
#[target_feature(enable = "avx2", enable = "fma")]
unsafe fn slice_max_f32_avx2(vals: &[f32]) -> f32 {
    #[cfg(target_arch = "x86")]
    use std::arch::x86::*;
    #[cfg(target_arch = "x86_64")]
    use std::arch::x86_64::*;

    let n = vals.len();
    let ptr = vals.as_ptr();
    let mut acc = _mm256_setzero_ps();
    let mut i = 0usize;
    while i + 8 <= n {
        acc = _mm256_max_ps(acc, _mm256_loadu_ps(ptr.add(i)));
        i += 8;
    }
    let mut tmp = [0.0_f32; 8];
    _mm256_storeu_ps(tmp.as_mut_ptr(), acc);
    let mut mx = 0.0_f32;
    for v in tmp {
        if v > mx {
            mx = v;
        }
    }
    while i < n {
        let v = *ptr.add(i);
        if v > mx {
            mx = v;
        }
        i += 1;
    }
    mx
}

#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "neon")]
unsafe fn slice_max_f32_neon(vals: &[f32]) -> f32 {
    use std::arch::aarch64::*;
    let n = vals.len();
    let ptr = vals.as_ptr();
    let mut acc = vdupq_n_f32(0.0_f32);
    let mut i = 0usize;
    while i + 4 <= n {
        acc = vmaxq_f32(acc, vld1q_f32(ptr.add(i)));
        i += 4;
    }
    let mut mx = vmaxvq_f32(acc).max(0.0_f32);
    while i < n {
        let v = *ptr.add(i);
        if v > mx {
            mx = v;
        }
        i += 1;
    }
    mx
}

#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
unsafe fn slice_max_f32_wasm_simd128(vals: &[f32]) -> f32 {
    use core::arch::wasm32::*;
    let n = vals.len();
    let ptr = vals.as_ptr();
    let mut acc = f32x4_splat(0.0_f32);
    let mut i = 0usize;
    while i + 4 <= n {
        acc = f32x4_max(acc, v128_load(ptr.add(i) as *const v128));
        i += 4;
    }
    let mut mx = f32x4_extract_lane::<0>(acc)
        .max(f32x4_extract_lane::<1>(acc))
        .max(f32x4_extract_lane::<2>(acc))
        .max(f32x4_extract_lane::<3>(acc))
        .max(0.0_f32);
    while i < n {
        let v = *ptr.add(i);
        if v > mx {
            mx = v;
        }
        i += 1;
    }
    mx
}

#[inline]
fn mul_slice_into(a: &[f32], b: &[f32], dst: &mut [f32]) {
    let n = a.len().min(b.len()).min(dst.len());
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    if n >= 8 && crate::fft::cpu_has_avx2_fma() {
        // SAFETY: `n <= min(a.len(), b.len(), dst.len())` and runtime `avx2` + `fma` verified.
        unsafe {
            mul_slice_into_avx2(&a[..n], &b[..n], &mut dst[..n]);
        }
        return;
    }
    #[cfg(target_arch = "aarch64")]
    if n >= 4 && crate::fft::cpu_has_neon() {
        // SAFETY: `n <= min(a.len(), b.len(), dst.len())` and runtime `neon` verified.
        unsafe {
            mul_slice_into_neon(&a[..n], &b[..n], &mut dst[..n]);
        }
        return;
    }
    #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
    if n >= 4 {
        // SAFETY: `n <= min(a.len(), b.len(), dst.len())` and `simd128` active.
        unsafe {
            mul_slice_into_wasm_simd128(&a[..n], &b[..n], &mut dst[..n]);
        }
        return;
    }
    mul_slice_into_scalar(&a[..n], &b[..n], &mut dst[..n]);
}

#[inline]
fn mul_slice_into_scalar(a: &[f32], b: &[f32], dst: &mut [f32]) {
    for i in 0..dst.len() {
        dst[i] = a[i] * b[i];
    }
}

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
#[target_feature(enable = "avx2", enable = "fma")]
unsafe fn mul_slice_into_avx2(a: &[f32], b: &[f32], dst: &mut [f32]) {
    #[cfg(target_arch = "x86")]
    use std::arch::x86::*;
    #[cfg(target_arch = "x86_64")]
    use std::arch::x86_64::*;

    let n = dst.len();
    assert!(a.len() >= n && b.len() >= n);
    let ap = a.as_ptr();
    let bp = b.as_ptr();
    let dp = dst.as_mut_ptr();
    let mut i = 0usize;
    while i + 16 <= n {
        let v0 = _mm256_mul_ps(_mm256_loadu_ps(ap.add(i)), _mm256_loadu_ps(bp.add(i)));
        let v1 = _mm256_mul_ps(
            _mm256_loadu_ps(ap.add(i + 8)),
            _mm256_loadu_ps(bp.add(i + 8)),
        );
        _mm256_storeu_ps(dp.add(i), v0);
        _mm256_storeu_ps(dp.add(i + 8), v1);
        i += 16;
    }
    while i + 8 <= n {
        let v0 = _mm256_mul_ps(_mm256_loadu_ps(ap.add(i)), _mm256_loadu_ps(bp.add(i)));
        _mm256_storeu_ps(dp.add(i), v0);
        i += 8;
    }
    while i < n {
        *dp.add(i) = *ap.add(i) * *bp.add(i);
        i += 1;
    }
}

#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "neon")]
unsafe fn mul_slice_into_neon(a: &[f32], b: &[f32], dst: &mut [f32]) {
    use std::arch::aarch64::*;
    let n = dst.len();
    assert!(a.len() >= n && b.len() >= n);
    let ap = a.as_ptr();
    let bp = b.as_ptr();
    let dp = dst.as_mut_ptr();
    let mut i = 0usize;
    while i + 4 <= n {
        vst1q_f32(dp.add(i), vmulq_f32(vld1q_f32(ap.add(i)), vld1q_f32(bp.add(i))));
        i += 4;
    }
    while i < n {
        *dp.add(i) = *ap.add(i) * *bp.add(i);
        i += 1;
    }
}

#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
unsafe fn mul_slice_into_wasm_simd128(a: &[f32], b: &[f32], dst: &mut [f32]) {
    use core::arch::wasm32::*;
    let n = dst.len();
    assert!(a.len() >= n && b.len() >= n);
    let ap = a.as_ptr();
    let bp = b.as_ptr();
    let dp = dst.as_mut_ptr();
    let mut i = 0usize;
    while i + 4 <= n {
        let va = v128_load(ap.add(i) as *const v128);
        let vb = v128_load(bp.add(i) as *const v128);
        v128_store(dp.add(i) as *mut v128, f32x4_mul(va, vb));
        i += 4;
    }
    while i < n {
        *dp.add(i) = *ap.add(i) * *bp.add(i);
        i += 1;
    }
}

#[inline]
fn complex_power_set(src: &[Complex32], dst: &mut [f32]) {
    let n = src.len().min(dst.len());
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    if n >= 8 && crate::fft::cpu_has_avx2_fma() {
        // SAFETY: `n <= min(src.len(), dst.len())` and runtime `avx2` + `fma` verified.
        unsafe {
            complex_power_set_avx2(&src[..n], &mut dst[..n]);
        }
        return;
    }
    #[cfg(target_arch = "aarch64")]
    if n >= 4 && crate::fft::cpu_has_neon() {
        // SAFETY: `n <= min(src.len(), dst.len())` and runtime `neon` verified.
        unsafe {
            complex_power_set_neon(&src[..n], &mut dst[..n]);
        }
        return;
    }
    #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
    if n >= 4 {
        // SAFETY: `n <= min(src.len(), dst.len())` and `simd128` active.
        unsafe {
            complex_power_set_wasm_simd128(&src[..n], &mut dst[..n]);
        }
        return;
    }
    complex_power_set_scalar(&src[..n], &mut dst[..n]);
}

#[inline]
fn complex_power_set_scalar(src: &[Complex32], dst: &mut [f32]) {
    for i in 0..dst.len() {
        let c = src[i];
        dst[i] = c.re * c.re + c.im * c.im;
    }
}

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
#[target_feature(enable = "avx2", enable = "fma")]
unsafe fn complex_power_set_avx2(src: &[Complex32], dst: &mut [f32]) {
    #[cfg(target_arch = "x86")]
    use std::arch::x86::*;
    #[cfg(target_arch = "x86_64")]
    use std::arch::x86_64::*;

    let n = dst.len();
    assert!(src.len() >= n);
    let sp = src.as_ptr() as *const f32;
    let dp = dst.as_mut_ptr();
    let mut i = 0usize;
    while i + 8 <= n {
        let v0 = _mm256_loadu_ps(sp.add(i * 2));
        let v1 = _mm256_loadu_ps(sp.add(i * 2 + 8));
        let sq0 = _mm256_mul_ps(v0, v0);
        let sq1 = _mm256_mul_ps(v1, v1);
        let h = _mm256_hadd_ps(sq0, sq1);
        let p = _mm256_castpd_ps(_mm256_permute4x64_pd(_mm256_castps_pd(h), 0xD8));
        _mm256_storeu_ps(dp.add(i), p);
        i += 8;
    }
    while i < n {
        let c = *src.get_unchecked(i);
        *dp.add(i) = c.re * c.re + c.im * c.im;
        i += 1;
    }
}

#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "neon")]
unsafe fn complex_power_set_neon(src: &[Complex32], dst: &mut [f32]) {
    use std::arch::aarch64::*;
    let n = dst.len();
    assert!(src.len() >= n);
    let sp = src.as_ptr() as *const f32;
    let dp = dst.as_mut_ptr();
    let mut i = 0usize;
    while i + 4 <= n {
        let pair = vld2q_f32(sp.add(i * 2));
        let p = vaddq_f32(vmulq_f32(pair.0, pair.0), vmulq_f32(pair.1, pair.1));
        vst1q_f32(dp.add(i), p);
        i += 4;
    }
    while i < n {
        let c = *src.get_unchecked(i);
        *dp.add(i) = c.re * c.re + c.im * c.im;
        i += 1;
    }
}

#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
unsafe fn complex_power_set_wasm_simd128(src: &[Complex32], dst: &mut [f32]) {
    use core::arch::wasm32::*;
    let n = dst.len();
    assert!(src.len() >= n);
    let sp = src.as_ptr() as *const f32;
    let dp = dst.as_mut_ptr();
    let mut i = 0usize;
    while i + 4 <= n {
        let v0 = v128_load(sp.add(i * 2) as *const v128);
        let v1 = v128_load(sp.add(i * 2 + 4) as *const v128);
        let sq0 = f32x4_mul(v0, v0);
        let sq1 = f32x4_mul(v1, v1);
        let re_sq = i32x4_shuffle::<0, 2, 4, 6>(sq0, sq1);
        let im_sq = i32x4_shuffle::<1, 3, 5, 7>(sq0, sq1);
        v128_store(dp.add(i) as *mut v128, f32x4_add(re_sq, im_sq));
        i += 4;
    }
    while i < n {
        let c = *src.get_unchecked(i);
        *dp.add(i) = c.re * c.re + c.im * c.im;
        i += 1;
    }
}

#[inline]
fn complex_power_max(src: &[Complex32], dst: &mut [f32]) {
    let n = src.len().min(dst.len());
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    if n >= 8 && crate::fft::cpu_has_avx2_fma() {
        // SAFETY: `n <= min(src.len(), dst.len())` and runtime `avx2` + `fma` verified.
        unsafe {
            complex_power_max_avx2(&src[..n], &mut dst[..n]);
        }
        return;
    }
    #[cfg(target_arch = "aarch64")]
    if n >= 4 && crate::fft::cpu_has_neon() {
        // SAFETY: `n <= min(src.len(), dst.len())` and runtime `neon` verified.
        unsafe {
            complex_power_max_neon(&src[..n], &mut dst[..n]);
        }
        return;
    }
    #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
    if n >= 4 {
        // SAFETY: `n <= min(src.len(), dst.len())` and `simd128` active.
        unsafe {
            complex_power_max_wasm_simd128(&src[..n], &mut dst[..n]);
        }
        return;
    }
    complex_power_max_scalar(&src[..n], &mut dst[..n]);
}

#[inline]
fn complex_power_max_scalar(src: &[Complex32], dst: &mut [f32]) {
    for i in 0..dst.len() {
        let c = src[i];
        let p = c.re * c.re + c.im * c.im;
        if p > dst[i] {
            dst[i] = p;
        }
    }
}

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
#[target_feature(enable = "avx2", enable = "fma")]
unsafe fn complex_power_max_avx2(src: &[Complex32], dst: &mut [f32]) {
    #[cfg(target_arch = "x86")]
    use std::arch::x86::*;
    #[cfg(target_arch = "x86_64")]
    use std::arch::x86_64::*;

    let n = dst.len();
    assert!(src.len() >= n);
    let sp = src.as_ptr() as *const f32;
    let dp = dst.as_mut_ptr();
    let mut i = 0usize;
    while i + 8 <= n {
        let v0 = _mm256_loadu_ps(sp.add(i * 2));
        let v1 = _mm256_loadu_ps(sp.add(i * 2 + 8));
        let sq0 = _mm256_mul_ps(v0, v0);
        let sq1 = _mm256_mul_ps(v1, v1);
        let h = _mm256_hadd_ps(sq0, sq1);
        let p = _mm256_castpd_ps(_mm256_permute4x64_pd(_mm256_castps_pd(h), 0xD8));
        let cur = _mm256_loadu_ps(dp.add(i));
        _mm256_storeu_ps(dp.add(i), _mm256_max_ps(cur, p));
        i += 8;
    }
    while i < n {
        let c = *src.get_unchecked(i);
        let p = c.re * c.re + c.im * c.im;
        if p > *dp.add(i) {
            *dp.add(i) = p;
        }
        i += 1;
    }
}

#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "neon")]
unsafe fn complex_power_max_neon(src: &[Complex32], dst: &mut [f32]) {
    use std::arch::aarch64::*;
    let n = dst.len();
    assert!(src.len() >= n);
    let sp = src.as_ptr() as *const f32;
    let dp = dst.as_mut_ptr();
    let mut i = 0usize;
    while i + 4 <= n {
        let pair = vld2q_f32(sp.add(i * 2));
        let p = vaddq_f32(vmulq_f32(pair.0, pair.0), vmulq_f32(pair.1, pair.1));
        let cur = vld1q_f32(dp.add(i));
        vst1q_f32(dp.add(i), vmaxq_f32(cur, p));
        i += 4;
    }
    while i < n {
        let c = *src.get_unchecked(i);
        let p = c.re * c.re + c.im * c.im;
        if p > *dp.add(i) {
            *dp.add(i) = p;
        }
        i += 1;
    }
}

#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
unsafe fn complex_power_max_wasm_simd128(src: &[Complex32], dst: &mut [f32]) {
    use core::arch::wasm32::*;
    let n = dst.len();
    assert!(src.len() >= n);
    let sp = src.as_ptr() as *const f32;
    let dp = dst.as_mut_ptr();
    let mut i = 0usize;
    while i + 4 <= n {
        let v0 = v128_load(sp.add(i * 2) as *const v128);
        let v1 = v128_load(sp.add(i * 2 + 4) as *const v128);
        let sq0 = f32x4_mul(v0, v0);
        let sq1 = f32x4_mul(v1, v1);
        let re_sq = i32x4_shuffle::<0, 2, 4, 6>(sq0, sq1);
        let im_sq = i32x4_shuffle::<1, 3, 5, 7>(sq0, sq1);
        let p = f32x4_add(re_sq, im_sq);
        let cur = v128_load(dp.add(i) as *const v128);
        v128_store(dp.add(i) as *mut v128, f32x4_max(cur, p));
        i += 4;
    }
    while i < n {
        let c = *src.get_unchecked(i);
        let p = c.re * c.re + c.im * c.im;
        if p > *dp.add(i) {
            *dp.add(i) = p;
        }
        i += 1;
    }
}

#[inline]
fn push_mono_interleaved_stereo(interleaved: &[i32], half_sf: f32, dst: &mut [f32]) {
    let n = dst.len();
    assert!(interleaved.len() >= n * 2);
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    if n >= 8 && crate::fft::cpu_has_avx2_fma() {
        // SAFETY: `interleaved.len() >= n * 2` and runtime `avx2` + `fma` verified.
        unsafe {
            push_mono_interleaved_stereo_avx2(interleaved, half_sf, dst);
        }
        return;
    }
    #[cfg(target_arch = "aarch64")]
    if n >= 4 && crate::fft::cpu_has_neon() {
        // SAFETY: `interleaved.len() >= n * 2` and runtime `neon` verified.
        unsafe {
            push_mono_interleaved_stereo_neon(interleaved, half_sf, dst);
        }
        return;
    }
    #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
    if n >= 4 {
        // SAFETY: `interleaved.len() >= n * 2` and `simd128` active.
        unsafe {
            push_mono_interleaved_stereo_wasm_simd128(interleaved, half_sf, dst);
        }
        return;
    }
    push_mono_interleaved_stereo_scalar(interleaved, half_sf, dst);
}

#[inline]
fn push_mono_interleaved_stereo_scalar(interleaved: &[i32], half_sf: f32, dst: &mut [f32]) {
    for (i, frame) in interleaved.as_chunks::<2>().0.iter().take(dst.len()).enumerate() {
        dst[i] = ((frame[0] as f32) + (frame[1] as f32)) * half_sf;
    }
}

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
#[target_feature(enable = "avx2", enable = "fma")]
unsafe fn push_mono_interleaved_stereo_avx2(interleaved: &[i32], half_sf: f32, dst: &mut [f32]) {
    #[cfg(target_arch = "x86")]
    use std::arch::x86::*;
    #[cfg(target_arch = "x86_64")]
    use std::arch::x86_64::*;

    let n = dst.len();
    assert!(interleaved.len() >= n * 2);
    let sp = interleaved.as_ptr() as *const __m256i;
    let dp = dst.as_mut_ptr();
    let half_v = _mm256_set1_ps(half_sf);
    let mut i = 0usize;
    while i + 8 <= n {
        let v0 = _mm256_cvtepi32_ps(_mm256_loadu_si256(sp.add(i / 4)));
        let v1 = _mm256_cvtepi32_ps(_mm256_loadu_si256(sp.add(i / 4 + 1)));
        let h = _mm256_hadd_ps(v0, v1);
        let sum = _mm256_castpd_ps(_mm256_permute4x64_pd(_mm256_castps_pd(h), 0xD8));
        _mm256_storeu_ps(dp.add(i), _mm256_mul_ps(sum, half_v));
        i += 8;
    }
    while i < n {
        let l = *interleaved.get_unchecked(i * 2) as f32;
        let r = *interleaved.get_unchecked(i * 2 + 1) as f32;
        *dp.add(i) = (l + r) * half_sf;
        i += 1;
    }
}

#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "neon")]
unsafe fn push_mono_interleaved_stereo_neon(interleaved: &[i32], half_sf: f32, dst: &mut [f32]) {
    use std::arch::aarch64::*;
    let n = dst.len();
    assert!(interleaved.len() >= n * 2);
    let sp = interleaved.as_ptr();
    let dp = dst.as_mut_ptr();
    let half_v = vdupq_n_f32(half_sf);
    let mut i = 0usize;
    while i + 4 <= n {
        let pair = vld2q_s32(sp.add(i * 2));
        let fl = vcvtq_f32_s32(pair.0);
        let fr = vcvtq_f32_s32(pair.1);
        vst1q_f32(dp.add(i), vmulq_f32(vaddq_f32(fl, fr), half_v));
        i += 4;
    }
    while i < n {
        let l = *sp.add(i * 2) as f32;
        let r = *sp.add(i * 2 + 1) as f32;
        *dp.add(i) = (l + r) * half_sf;
        i += 1;
    }
}

#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
unsafe fn push_mono_interleaved_stereo_wasm_simd128(
    interleaved: &[i32],
    half_sf: f32,
    dst: &mut [f32],
) {
    use core::arch::wasm32::*;
    let n = dst.len();
    assert!(interleaved.len() >= n * 2);
    let sp = interleaved.as_ptr();
    let dp = dst.as_mut_ptr();
    let half_v = f32x4_splat(half_sf);
    let mut i = 0usize;
    while i + 4 <= n {
        let v0 = f32x4_convert_i32x4(v128_load(sp.add(i * 2) as *const v128));
        let v1 = f32x4_convert_i32x4(v128_load(sp.add(i * 2 + 4) as *const v128));
        let l = i32x4_shuffle::<0, 2, 4, 6>(v0, v1);
        let r = i32x4_shuffle::<1, 3, 5, 7>(v0, v1);
        v128_store(dp.add(i) as *mut v128, f32x4_mul(f32x4_add(l, r), half_v));
        i += 4;
    }
    while i < n {
        let l = *sp.add(i * 2) as f32;
        let r = *sp.add(i * 2 + 1) as f32;
        *dp.add(i) = (l + r) * half_sf;
        i += 1;
    }
}

#[inline]
fn push_mono_planar_stereo(ch0: &[i32], ch1: &[i32], half_sf: f32, dst: &mut [f32]) {
    let n = dst.len();
    assert!(ch0.len() >= n && ch1.len() >= n);
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    if n >= 8 && crate::fft::cpu_has_avx2_fma() {
        // SAFETY: `ch0.len() >= n && ch1.len() >= n` and runtime `avx2` + `fma` verified.
        unsafe {
            push_mono_planar_stereo_avx2(ch0, ch1, half_sf, dst);
        }
        return;
    }
    #[cfg(target_arch = "aarch64")]
    if n >= 4 && crate::fft::cpu_has_neon() {
        // SAFETY: `ch0.len() >= n && ch1.len() >= n` and runtime `neon` verified.
        unsafe {
            push_mono_planar_stereo_neon(ch0, ch1, half_sf, dst);
        }
        return;
    }
    #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
    if n >= 4 {
        // SAFETY: `ch0.len() >= n && ch1.len() >= n` and `simd128` active.
        unsafe {
            push_mono_planar_stereo_wasm_simd128(ch0, ch1, half_sf, dst);
        }
        return;
    }
    push_mono_planar_stereo_scalar(ch0, ch1, half_sf, dst);
}

#[inline]
fn push_mono_planar_stereo_scalar(ch0: &[i32], ch1: &[i32], half_sf: f32, dst: &mut [f32]) {
    for i in 0..dst.len() {
        dst[i] = ((ch0[i] as f32) + (ch1[i] as f32)) * half_sf;
    }
}

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
#[target_feature(enable = "avx2", enable = "fma")]
unsafe fn push_mono_planar_stereo_avx2(ch0: &[i32], ch1: &[i32], half_sf: f32, dst: &mut [f32]) {
    #[cfg(target_arch = "x86")]
    use std::arch::x86::*;
    #[cfg(target_arch = "x86_64")]
    use std::arch::x86_64::*;

    let n = dst.len();
    assert!(ch0.len() >= n && ch1.len() >= n);
    let p0 = ch0.as_ptr();
    let p1 = ch1.as_ptr();
    let dp = dst.as_mut_ptr();
    let half_v = _mm256_set1_ps(half_sf);
    let mut i = 0usize;
    while i + 8 <= n {
        let fl = _mm256_cvtepi32_ps(_mm256_loadu_si256(p0.add(i) as *const __m256i));
        let fr = _mm256_cvtepi32_ps(_mm256_loadu_si256(p1.add(i) as *const __m256i));
        _mm256_storeu_ps(dp.add(i), _mm256_mul_ps(_mm256_add_ps(fl, fr), half_v));
        i += 8;
    }
    while i < n {
        *dp.add(i) = ((*p0.add(i) as f32) + (*p1.add(i) as f32)) * half_sf;
        i += 1;
    }
}

#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "neon")]
unsafe fn push_mono_planar_stereo_neon(ch0: &[i32], ch1: &[i32], half_sf: f32, dst: &mut [f32]) {
    use std::arch::aarch64::*;
    let n = dst.len();
    assert!(ch0.len() >= n && ch1.len() >= n);
    let p0 = ch0.as_ptr();
    let p1 = ch1.as_ptr();
    let dp = dst.as_mut_ptr();
    let half_v = vdupq_n_f32(half_sf);
    let mut i = 0usize;
    while i + 4 <= n {
        let fl = vcvtq_f32_s32(vld1q_s32(p0.add(i)));
        let fr = vcvtq_f32_s32(vld1q_s32(p1.add(i)));
        vst1q_f32(dp.add(i), vmulq_f32(vaddq_f32(fl, fr), half_v));
        i += 4;
    }
    while i < n {
        *dp.add(i) = ((*p0.add(i) as f32) + (*p1.add(i) as f32)) * half_sf;
        i += 1;
    }
}

#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
unsafe fn push_mono_planar_stereo_wasm_simd128(
    ch0: &[i32],
    ch1: &[i32],
    half_sf: f32,
    dst: &mut [f32],
) {
    use core::arch::wasm32::*;
    let n = dst.len();
    assert!(ch0.len() >= n && ch1.len() >= n);
    let p0 = ch0.as_ptr();
    let p1 = ch1.as_ptr();
    let dp = dst.as_mut_ptr();
    let half_v = f32x4_splat(half_sf);
    let mut i = 0usize;
    while i + 4 <= n {
        let fl = f32x4_convert_i32x4(v128_load(p0.add(i) as *const v128));
        let fr = f32x4_convert_i32x4(v128_load(p1.add(i) as *const v128));
        v128_store(dp.add(i) as *mut v128, f32x4_mul(f32x4_add(fl, fr), half_v));
        i += 4;
    }
    while i < n {
        *dp.add(i) = ((*p0.add(i) as f32) + (*p1.add(i) as f32)) * half_sf;
        i += 1;
    }
}

#[inline]
fn push_mono_i32_scaled(src: &[i32], sf: f32, dst: &mut [f32]) {
    let n = dst.len().min(src.len());
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    if n >= 8 && crate::fft::cpu_has_avx2_fma() {
        // SAFETY: `n <= min(src.len(), dst.len())` and runtime `avx2` + `fma` verified.
        unsafe {
            push_mono_i32_scaled_avx2(&src[..n], sf, &mut dst[..n]);
        }
        return;
    }
    #[cfg(target_arch = "aarch64")]
    if n >= 4 && crate::fft::cpu_has_neon() {
        // SAFETY: `n <= min(src.len(), dst.len())` and runtime `neon` verified.
        unsafe {
            push_mono_i32_scaled_neon(&src[..n], sf, &mut dst[..n]);
        }
        return;
    }
    #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
    if n >= 4 {
        // SAFETY: `n <= min(src.len(), dst.len())` and `simd128` active.
        unsafe {
            push_mono_i32_scaled_wasm_simd128(&src[..n], sf, &mut dst[..n]);
        }
        return;
    }
    push_mono_i32_scaled_scalar(&src[..n], sf, &mut dst[..n]);
}

#[inline]
fn push_mono_i32_scaled_scalar(src: &[i32], sf: f32, dst: &mut [f32]) {
    for i in 0..dst.len() {
        dst[i] = (src[i] as f32) * sf;
    }
}

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
#[target_feature(enable = "avx2", enable = "fma")]
unsafe fn push_mono_i32_scaled_avx2(src: &[i32], sf: f32, dst: &mut [f32]) {
    #[cfg(target_arch = "x86")]
    use std::arch::x86::*;
    #[cfg(target_arch = "x86_64")]
    use std::arch::x86_64::*;

    let n = dst.len();
    assert!(src.len() >= n);
    let sp = src.as_ptr();
    let dp = dst.as_mut_ptr();
    let sf_v = _mm256_set1_ps(sf);
    let mut i = 0usize;
    while i + 8 <= n {
        let f = _mm256_cvtepi32_ps(_mm256_loadu_si256(sp.add(i) as *const __m256i));
        _mm256_storeu_ps(dp.add(i), _mm256_mul_ps(f, sf_v));
        i += 8;
    }
    while i < n {
        *dp.add(i) = (*sp.add(i) as f32) * sf;
        i += 1;
    }
}

#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "neon")]
unsafe fn push_mono_i32_scaled_neon(src: &[i32], sf: f32, dst: &mut [f32]) {
    use std::arch::aarch64::*;
    let n = dst.len();
    assert!(src.len() >= n);
    let sp = src.as_ptr();
    let dp = dst.as_mut_ptr();
    let sf_v = vdupq_n_f32(sf);
    let mut i = 0usize;
    while i + 4 <= n {
        let f = vcvtq_f32_s32(vld1q_s32(sp.add(i)));
        vst1q_f32(dp.add(i), vmulq_f32(f, sf_v));
        i += 4;
    }
    while i < n {
        *dp.add(i) = (*sp.add(i) as f32) * sf;
        i += 1;
    }
}

#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
unsafe fn push_mono_i32_scaled_wasm_simd128(src: &[i32], sf: f32, dst: &mut [f32]) {
    use core::arch::wasm32::*;
    let n = dst.len();
    assert!(src.len() >= n);
    let sp = src.as_ptr();
    let dp = dst.as_mut_ptr();
    let sf_v = f32x4_splat(sf);
    let mut i = 0usize;
    while i + 4 <= n {
        let f = f32x4_convert_i32x4(v128_load(sp.add(i) as *const v128));
        v128_store(dp.add(i) as *mut v128, f32x4_mul(f, sf_v));
        i += 4;
    }
    while i < n {
        *dp.add(i) = (*sp.add(i) as f32) * sf;
        i += 1;
    }
}

fn stream_planar_into_spectrogram_acc<R: std::io::Read + std::io::Seek>(
    reader: R,
    header: &crate::flac_io::ParsedFlacHeader,
    cancel: Option<&std::sync::atomic::AtomicBool>,
    acc: &mut FullTrackSpectrogramAccumulator,
) -> Result<(), crate::flac_io::FlacIoError> {
    let channels = header.channels as usize;
    let init_cap = if header.total_samples > 0 {
        (header.total_samples as usize).min(FRAMES_BY_BLOCK)
    } else {
        FRAMES_BY_BLOCK
    };
    let mut planar_blk: Vec<Vec<i32>> = (0..channels)
        .map(|_| Vec::with_capacity(init_cap))
        .collect();
    let mut planar_offset: u64 = 0;

    let flush = |acc: &mut FullTrackSpectrogramAccumulator,
                 bufs: &mut [Vec<i32>],
                 n_frames: usize,
                 offset: u64| {
        if n_frames == 0 {
            return;
        }
        if bufs.len() <= 8 {
            let mut refs: [&[i32]; 8] = [&[]; 8];
            for ch in 0..bufs.len() {
                refs[ch] = &bufs[ch][..n_frames];
            }
            acc.add_planar_i32(&refs[..bufs.len()], n_frames, offset);
        } else {
            let refs: Vec<&[i32]> = bufs.iter().map(|v| &v[..n_frames]).collect();
            acc.add_planar_i32(&refs, n_frames, offset);
        }
        for ch_buf in bufs.iter_mut() {
            ch_buf.clear();
        }
    };

    stream_audio_planar_cancellable(reader, header, cancel, |ch_slices, n_frames, _offset| {
        if cancel.is_some_and(|f| f.load(std::sync::atomic::Ordering::Relaxed)) {
            return;
        }
        if n_frames == 0 {
            return;
        }
        let mut src_pos = 0usize;
        while src_pos < n_frames {
            let cur_len = planar_blk[0].len();
            let room = FRAMES_BY_BLOCK - cur_len;
            let take = (n_frames - src_pos).min(room);
            for ch in 0..channels {
                planar_blk[ch].extend_from_slice(&ch_slices[ch][src_pos..src_pos + take]);
            }
            src_pos += take;
            if planar_blk[0].len() == FRAMES_BY_BLOCK {
                flush(acc, &mut planar_blk, FRAMES_BY_BLOCK, planar_offset);
                planar_offset += FRAMES_BY_BLOCK as u64;
            }
        }
    })?;

    if !cancel.is_some_and(|f| f.load(std::sync::atomic::Ordering::Relaxed)) {
        let rem = planar_blk.first().map_or(0, Vec::len);
        if rem > 0 {
            flush(acc, &mut planar_blk, rem, planar_offset);
        }
    }
    Ok(())
}

/// Computes a `[height, width]` uint8 dBFS spectrogram grid directly from FLAC, WAV, AIFF, ALAC, or WavPack bytes.
pub fn compute_spectrogram_grid_bytes(
    bytes: &[u8],
    width: usize,
    height: usize,
) -> Result<SpectrogramGrid, String> {
    let mut cursor = Cursor::new(bytes);
    if !matches!(detect_format_reader(&mut cursor), Ok(Some(_))) {
        return Err("Not a valid FLAC, WAV, AIFF, ALAC, or WavPack signature".to_string());
    }
    let header = parse_audio_header_reader(&mut cursor)?;
    let mut acc = FullTrackSpectrogramAccumulator::new(
        header.sample_rate,
        header.channels as usize,
        header.bits_per_sample,
        if width == 0 { DEFAULT_GRID_WIDTH } else { width },
        if height == 0 { DEFAULT_GRID_HEIGHT } else { height },
        header.total_samples,
    );
    stream_planar_into_spectrogram_acc(Cursor::new(bytes), &header, None, &mut acc)
        .map_err(|e| format!("Could not decode the audio: {}", classify_audio_io_error(&e, header.format)))?;
    Ok(acc.finalize())
}

#[cfg(not(target_arch = "wasm32"))]
struct CancelReader<'a, R> {
    inner: R,
    cancel: Option<&'a std::sync::atomic::AtomicBool>,
}

#[cfg(not(target_arch = "wasm32"))]
impl<R: std::io::Read> std::io::Read for CancelReader<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if let Some(flag) = self.cancel {
            if flag.load(std::sync::atomic::Ordering::Relaxed) {
                return Err(std::io::Error::other(
                    "spectrogram_cancelled",
                ));
            }
        }
        self.inner.read(buf)
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl<R: std::io::Seek> std::io::Seek for CancelReader<'_, R> {
    fn seek(&mut self, pos: std::io::SeekFrom) -> std::io::Result<u64> {
        self.inner.seek(pos)
    }
}

/// Computes a `[height, width]` uint8 dBFS spectrogram grid from a FLAC, WAV, AIFF, ALAC, or WavPack file on disk
/// in one bounded-memory streaming pass, supporting immediate cancellation.
#[cfg(not(target_arch = "wasm32"))]
pub fn compute_spectrogram_grid_file(
    path: &std::path::Path,
    width: usize,
    height: usize,
    cancel: Option<&std::sync::atomic::AtomicBool>,
) -> Result<Option<SpectrogramGrid>, String> {
    use std::fs::File;
    use std::io::BufReader;
    use std::sync::atomic::Ordering;

    use crate::audio_io::parse_audio_header_from_open_file;
    use crate::flac_io::{normalize_path_fs, retry_io};

    if let Some(flag) = cancel {
        if flag.load(Ordering::Relaxed) {
            return Ok(None);
        }
    }
    let norm = normalize_path_fs(path);
    let file = retry_io(|| File::open(&norm))
        .map_err(|_| "Not a valid FLAC, WAV, AIFF, ALAC, or WavPack signature".to_string())?;
    let mut buffered = BufReader::with_capacity(256 * 1024, file);
    if !matches!(detect_format_reader(&mut buffered), Ok(Some(_))) {
        return Err("Not a valid FLAC, WAV, AIFF, ALAC, or WavPack signature".to_string());
    }
    let header = parse_audio_header_from_open_file(path, &mut buffered)?;
    let mut acc = FullTrackSpectrogramAccumulator::new(
        header.sample_rate,
        header.channels as usize,
        header.bits_per_sample,
        if width == 0 { DEFAULT_GRID_WIDTH } else { width },
        if height == 0 { DEFAULT_GRID_HEIGHT } else { height },
        header.total_samples,
    );
    let reader = CancelReader {
        inner: buffered,
        cancel,
    };
    match stream_planar_into_spectrogram_acc(reader, &header, cancel, &mut acc) {
        Ok(_) => {
            if cancel.is_some_and(|f| f.load(Ordering::Relaxed)) {
                return Ok(None);
            }
            Ok(Some(acc.finalize()))
        }
        Err(err) => {
            if cancel.is_some_and(|f| f.load(Ordering::Relaxed)) {
                return Ok(None);
            }
            Err(format!(
                "Could not decode the audio: {}",
                classify_audio_io_error(&err, header.format)
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dense_reference_grid(
        sr: u32,
        channels: usize,
        bits: u32,
        width: usize,
        height: usize,
        total_frames: u64,
        chunks: &[(&[i32], usize)],
    ) -> SpectrogramGrid {
        // Dense baseline using the exact original per-block logic without sparse skipping.
        let mut acc = FullTrackSpectrogramAccumulator::new(
            sr,
            channels,
            bits,
            width,
            height,
            total_frames,
        );
        for &(samples, n_frames) in chunks {
            if n_frames == 0 {
                continue;
            }
            let rem_len = acc.work_buf.len();
            let base_offset = acc.offset.saturating_sub(rem_len);
            acc.push_mono_samples(samples, n_frames);
            acc.offset += n_frames;
            let n_avail = acc.work_buf.len();
            if n_avail >= acc.n_fft && acc.next_col < acc.width {
                let max_target = base_offset + n_avail - acc.n_fft;
                while acc.next_col < acc.width && acc.targets[acc.next_col] <= max_target {
                    let col = acc.next_col;
                    let tgt = acc.targets[col];
                    acc.next_col += 1;
                    let rel = tgt.saturating_sub(base_offset);
                    let end = (rel + acc.read_len).min(n_avail);
                    acc.compute_column_rows_into_buf(rel, end);
                    for r in 0..acc.height {
                        acc.grid[r * acc.width + col] = acc.rows_buf[r];
                    }
                    acc.filled[col] = true;
                }
            }
            let keep = acc.read_len.min(n_avail);
            if keep > 0 && keep < n_avail {
                acc.work_buf.copy_within(n_avail - keep..n_avail, 0);
                acc.work_buf.truncate(keep);
            } else if keep == 0 {
                acc.work_buf.clear();
            }
        }
        acc.finalize()
    }

    #[test]
    fn sparse_fixed_mode_matches_dense_streaming_bit_for_bit() {
        let mut seed = 0x9E37_79B9u32;
        let mut make_samples = |frames: usize, ch: usize| -> Vec<i32> {
            (0..frames * ch)
                .map(|_| {
                    seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                    ((seed >> 16) as i32) - 32768
                })
                .collect()
        };

        // 1. Long sparse stereo track (targets skip multiple blocks)
        let n_long = 220_500usize;
        let pcm_long = make_samples(n_long, 2);
        for blk in [4096usize, 1024, 777] {
            let mut chunks = Vec::new();
            let mut off = 0usize;
            while off < n_long {
                let nf = blk.min(n_long - off);
                chunks.push((&pcm_long[off * 2..(off + nf) * 2], nf));
                off += nf;
            }
            let expected = dense_reference_grid(44100, 2, 16, 32, 32, n_long as u64, &chunks);
            let mut sparse = FullTrackSpectrogramAccumulator::new(44100, 2, 16, 32, 32, n_long as u64);
            for &(s, nf) in &chunks {
                sparse.add_interleaved_i32(s, nf);
            }
            let got = sparse.finalize();
            assert_eq!(got.grid_bytes, expected.grid_bytes, "mismatch for blk={blk}");
        }

        // 2. Short track (< n_fft) where `!any_filled` fallback fires
        let pcm_short = make_samples(1200, 1);
        let short_chunks = vec![(&pcm_short[..500], 500usize), (&pcm_short[500..], 700usize)];
        let expected_short = dense_reference_grid(44100, 1, 16, 32, 32, 1200, &short_chunks);
        let mut sparse_short = FullTrackSpectrogramAccumulator::new(44100, 1, 16, 32, 32, 1200);
        for &(s, nf) in &short_chunks {
            sparse_short.add_interleaved_i32(s, nf);
        }
        assert_eq!(sparse_short.finalize().grid_bytes, expected_short.grid_bytes);

        // 3. Truncated stream (header claims 100k frames, only 20k decoded)
        let pcm_trunc = make_samples(20_000, 2);
        let mut trunc_chunks = Vec::new();
        for off in (0..20_000).step_by(4096) {
            let nf = 4096.min(20_000 - off);
            trunc_chunks.push((&pcm_trunc[off * 2..(off + nf) * 2], nf));
        }
        let expected_trunc = dense_reference_grid(44100, 2, 16, 64, 32, 100_000, &trunc_chunks);
        let mut sparse_trunc = FullTrackSpectrogramAccumulator::new(44100, 2, 16, 64, 32, 100_000);
        for &(s, nf) in &trunc_chunks {
            sparse_trunc.add_interleaved_i32(s, nf);
        }
        assert_eq!(sparse_trunc.finalize().grid_bytes, expected_trunc.grid_bytes);
    }

    #[test]
    fn planar_matches_interleaved_bit_exact_across_channels_bits_and_modes() {
        let mut seed = 0x1234_5678u32;
        let mut next_sample = |bits: u32| -> i32 {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            let shift = 32 - bits;
            (seed as i32) >> shift
        };

        for &(ch, bits, total_hint) in &[
            (1usize, 8u32, 32_768u64),
            (2, 16, 40_000),
            (2, 24, 0),
            (6, 24, 24_000),
            (8, 32, 20_000),
        ] {
            let n_frames = 20_000usize;
            let mut planar_all: Vec<Vec<i32>> = vec![vec![0; n_frames]; ch];
            let mut interleaved = vec![0i32; n_frames * ch];
            for f in 0..n_frames {
                for c in 0..ch {
                    let v = next_sample(bits);
                    planar_all[c][f] = v;
                    interleaved[f * ch + c] = v;
                }
            }

            let mut acc_i = FullTrackSpectrogramAccumulator::new(44100, ch, bits, 48, 32, total_hint);
            let mut acc_p = FullTrackSpectrogramAccumulator::new(44100, ch, bits, 48, 32, total_hint);

            let chunk_sizes = [0usize, 1, 3, 7, 8, 15, 17, 513, 4096];
            let mut pos = 0usize;
            let mut ci = 0usize;
            while pos < n_frames {
                let nf = chunk_sizes[ci % chunk_sizes.len()].min(n_frames - pos);
                ci += 1;
                acc_i.add_interleaved_i32(&interleaved[pos * ch..(pos + nf) * ch], nf);
                let ch_slices: Vec<&[i32]> =
                    planar_all.iter().map(|v| &v[pos..pos + nf]).collect();
                acc_p.add_planar_i32(&ch_slices, nf, pos as u64);
                pos += nf;
            }

            let gi = acc_i.finalize();
            let gp = acc_p.finalize();
            assert_eq!(
                gi.grid_bytes, gp.grid_bytes,
                "planar vs interleaved pixel mismatch ch={ch} bits={bits} total_hint={total_hint}"
            );
            assert_eq!(gi.duration_s, gp.duration_s);
        }
    }

    #[test]
    fn spectrogram_simd_helpers_match_scalar_on_boundary_and_unaligned_lengths() {
        let mut seed = 0xCAFE_BABEu32;
        let next_u32 = |s: &mut u32| -> u32 {
            *s = s.wrapping_mul(1664525).wrapping_add(1013904223);
            *s
        };
        let mut rng_f32 = || -> f32 {
            ((next_u32(&mut seed) >> 8) as f32) / 16777216.0 - 0.5
        };

        for &len in &[0usize, 1, 3, 7, 8, 15, 17, 65] {
            for &unalign in &[0usize, 1] {
                let a: Vec<f32> = (0..len + unalign).map(|_| rng_f32()).collect();
                let b: Vec<f32> = (0..len + unalign).map(|_| rng_f32()).collect();
                let a_sl = &a[unalign..unalign + len];
                let b_sl = &b[unalign..unalign + len];

                let mut dst_simd = vec![0.0_f32; len + unalign];
                let mut dst_scal = vec![0.0_f32; len + unalign];
                mul_slice_into(a_sl, b_sl, &mut dst_simd[unalign..]);
                mul_slice_into_scalar(a_sl, b_sl, &mut dst_scal[unalign..]);
                assert_eq!(&dst_simd[unalign..], &dst_scal[unalign..]);

                assert_eq!(slice_max_f32(a_sl), slice_max_f32_scalar(a_sl));

                let c_buf: Vec<Complex32> = (0..len + unalign)
                    .map(|_| Complex32::new(rng_f32(), rng_f32()))
                    .collect();
                let c_sl = &c_buf[unalign..unalign + len];
                let mut p_simd = vec![0.0_f32; len + unalign];
                let mut p_scal = vec![0.0_f32; len + unalign];
                complex_power_set(c_sl, &mut p_simd[unalign..]);
                complex_power_set_scalar(c_sl, &mut p_scal[unalign..]);
                assert_eq!(&p_simd[unalign..], &p_scal[unalign..]);

                complex_power_max(c_sl, &mut p_simd[unalign..]);
                complex_power_max_scalar(c_sl, &mut p_scal[unalign..]);
                assert_eq!(&p_simd[unalign..], &p_scal[unalign..]);

                let mut i_seed = 0x1234_5678u32;
                let mut rng_i32 = || -> i32 { (next_u32(&mut i_seed) as i32) >> 8 };
                let i_stereo: Vec<i32> = (0..(len + unalign) * 2).map(|_| rng_i32()).collect();
                let mut m_simd = vec![0.0_f32; len];
                let mut m_scal = vec![0.0_f32; len];
                push_mono_interleaved_stereo(&i_stereo[unalign * 2..], 0.125, &mut m_simd);
                push_mono_interleaved_stereo_scalar(&i_stereo[unalign * 2..], 0.125, &mut m_scal);
                assert_eq!(m_simd, m_scal);

                let c0: Vec<i32> = (0..len + unalign).map(|_| rng_i32()).collect();
                let c1: Vec<i32> = (0..len + unalign).map(|_| rng_i32()).collect();
                push_mono_planar_stereo(&c0[unalign..], &c1[unalign..], 0.125, &mut m_simd);
                push_mono_planar_stereo_scalar(&c0[unalign..], &c1[unalign..], 0.125, &mut m_scal);
                assert_eq!(m_simd, m_scal);

                push_mono_i32_scaled(&c0[unalign..], 0.25, &mut m_simd);
                push_mono_i32_scaled_scalar(&c0[unalign..], 0.25, &mut m_scal);
                assert_eq!(m_simd, m_scal);
            }
        }
    }
}
