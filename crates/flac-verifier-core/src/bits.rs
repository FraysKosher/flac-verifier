// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 FLAC VERIFIER Contributors
//! Phase 1 forensic bit-integrity, clipping, dynamic range, AccurateRip, and
//! Vector 4 native 24/32-bit integer lattice accumulators.
//!
//! Direct port of `_motor_bits.py` and the non-spectral portions of
//! `motor_flac._BlockAnalysis`, operating directly on native signed `i32`
//! interleaved PCM slabs in a single streaming pass with bounded memory.

use md5::{Digest, Md5};

use crate::flac_io::hex_lower;
use crate::model::{
    AccurateRipReport, BitDepthReport, ClipReport, ClipStats, ForensicBitsReport, LsbStatus,
    Md5Report, Md5Status,
};

pub const FRAMES_BY_BLOCK: usize = 1 << 18; // 262,144 frames (~6 s at 44.1 kHz)
pub const MAX_SAMPLES_BITS: u64 = 1 << 20;  // 1,048,576 frames sampled for LSB test
pub const SHORT_CLIP_RUN_MAX: usize = 2;

pub const ACCURATERIP_SECTOR_FRAMES: u64 = 588;
pub const ACCURATERIP_FIRST_SKIP: u64 = 5 * ACCURATERIP_SECTOR_FRAMES - 1; // 2,939
pub const ACCURATERIP_LAST_SKIP: usize = (5 * ACCURATERIP_SECTOR_FRAMES) as usize; // 2,940

pub const SLICE_1_BASE: usize = 1_050_000;
pub const SLICE_2_BASE: usize = 2_100_000;
pub const SLICE_WIDTH: usize = 32_768;
const GRID_MAX: usize = 1 << 23; // 8,388,608

/// IEEE 754 round-half-to-even matching Python's built-in `round(val, ndigits)`.
#[inline]
pub fn round_half_even(val: f64, ndigits: u32) -> f64 {
    let factor = 10.0_f64.powi(ndigits as i32);
    let rounded = (val * factor).round_ties_even() / factor;
    if rounded == 0.0 {
        0.0
    } else {
        rounded
    }
}

/// One LSB amplitude floor for the declared bit depth.
#[inline]
pub fn silence_floor(bits_per_sample: u32) -> f64 {
    1.0 / ((1u64 << bits_per_sample.saturating_sub(1)) as f64)
}

#[inline]
pub fn pcm_byte_width(bits_per_sample: u32) -> Option<usize> {
    match bits_per_sample {
        8 => Some(1),
        16 => Some(2),
        24 => Some(3),
        32 => Some(4),
        _ => None,
    }
}

// ─── STREAMINFO MD5 ACCUMULATOR ──────────────────────────────────────────────

pub struct Md5Accumulator {
    bits: u32,
    width: Option<usize>,
    stored_bytes: [u8; 16],
    has_stored: bool,
    hasher: Option<Md5>,
}

impl Md5Accumulator {
    pub fn new(bits_per_sample: u32, stored_bytes: [u8; 16]) -> Self {
        let width = pcm_byte_width(bits_per_sample);
        let has_stored = stored_bytes.iter().any(|&b| b != 0);
        let hasher = if width.is_some() && has_stored {
            Some(Md5::new())
        } else {
            None
        };
        Self {
            bits: bits_per_sample,
            width,
            stored_bytes,
            has_stored,
            hasher,
        }
    }

    pub fn add_interleaved_i32(&mut self, samples: &[i32]) {
        let (Some(hasher), Some(width)) = (self.hasher.as_mut(), self.width) else {
            return;
        };
        // L1-cache-resident packing buffer (4,096 samples = 4..16 KiB) avoids
        // multi-MB heap scratch allocation and keeps MD5 input hot in L1 cache.
        const CHUNK_SAMPLES: usize = 4096;
        let mut buf = [0u8; CHUNK_SAMPLES * 4];
        match width {
            1 => {
                for chunk in samples.chunks(CHUNK_SAMPLES) {
                    for (dst, &s) in buf[..chunk.len()].iter_mut().zip(chunk.iter()) {
                        *dst = (s as i8) as u8;
                    }
                    hasher.update(&buf[..chunk.len()]);
                }
            }
            2 => {
                for chunk in samples.chunks(CHUNK_SAMPLES) {
                    let out = &mut buf[..chunk.len() * 2];
                    for (dst, &s) in out.as_chunks_mut::<2>().0.iter_mut().zip(chunk.iter()) {
                        let b = (s as i16).to_le_bytes();
                        dst[0] = b[0];
                        dst[1] = b[1];
                    }
                    hasher.update(out);
                }
            }
            3 => {
                for chunk in samples.chunks(CHUNK_SAMPLES) {
                    let out = &mut buf[..chunk.len() * 3];
                    for (dst, &s) in out.as_chunks_mut::<3>().0.iter_mut().zip(chunk.iter()) {
                        let b = s.to_le_bytes();
                        dst[0] = b[0];
                        dst[1] = b[1];
                        dst[2] = b[2];
                    }
                    hasher.update(out);
                }
            }
            4 => {
                for chunk in samples.chunks(CHUNK_SAMPLES) {
                    let out = &mut buf[..chunk.len() * 4];
                    for (dst, &s) in out.as_chunks_mut::<4>().0.iter_mut().zip(chunk.iter()) {
                        let b = s.to_le_bytes();
                        dst[0] = b[0];
                        dst[1] = b[1];
                        dst[2] = b[2];
                        dst[3] = b[3];
                    }
                    hasher.update(out);
                }
            }
            _ => unreachable!(),
        }
    }

    pub fn finalize(self) -> Md5Report {
        if !self.has_stored {
            return Md5Report {
                status: Md5Status::Absent,
                calculated: None,
                stored: None,
                detail: Some(
                    "STREAMINFO has no MD5 recorded (encoder built with --no-md5, or altered metadata)"
                        .to_string(),
                ),
            };
        }
        let stored_hex = hex_lower(&self.stored_bytes);
        let Some(hasher) = self.hasher else {
            return Md5Report {
                status: Md5Status::Unverifiable,
                calculated: None,
                stored: Some(stored_hex),
                detail: Some(format!("bit depth {} bits: not verifiable", self.bits)),
            };
        };
        let digest = hasher.finalize();
        let calc_hex = hex_lower(digest.as_slice());
        let matches = digest.as_slice() == self.stored_bytes.as_slice();
        Md5Report {
            status: if matches {
                Md5Status::Match
            } else {
                Md5Status::Mismatch
            },
            calculated: Some(calc_hex),
            stored: Some(stored_hex),
            detail: None,
        }
    }
}

// ─── ACCURATERIP v1/v2 ACCUMULATOR ───────────────────────────────────────────

pub struct AccurateRipAccumulator {
    applies: bool,
    frames: u64,
    v1: u32,
    v2: u32,
    v1_head: u32,
    v2_head: u32,
    tail: Vec<u32>,
    tail_pos: usize,
    tail_len: usize,
}

impl AccurateRipAccumulator {
    pub fn new(bits_per_sample: u32, sample_rate: u32, channels: u32) -> Self {
        let applies = bits_per_sample == 16 && sample_rate == 44100 && channels == 2;
        Self {
            applies,
            frames: 0,
            v1: 0,
            v2: 0,
            v1_head: 0,
            v2_head: 0,
            tail: if applies {
                vec![0u32; ACCURATERIP_LAST_SKIP]
            } else {
                Vec::new()
            },
            tail_pos: 0,
            tail_len: 0,
        }
    }

    pub fn add_interleaved_i32(&mut self, samples: &[i32]) {
        if !self.applies || samples.is_empty() {
            return;
        }
        debug_assert_eq!(samples.len() % 2, 0);
        let pairs = samples.as_chunks::<2>().0;
        let n_frames = pairs.len();
        let mut idx = self.frames + 1;
        let mut v1 = self.v1;
        let mut v2 = self.v2;

        let head_rem = ACCURATERIP_FIRST_SKIP.saturating_sub(self.frames) as usize;
        let head_n = head_rem.min(n_frames);
        if head_n > 0 {
            let mut v1_h = self.v1_head;
            let mut v2_h = self.v2_head;
            for pair in &pairs[..head_n] {
                let l = (pair[0] as i16) as u16;
                let r = (pair[1] as i16) as u16;
                let u: u32 = (l as u32) | ((r as u32) << 16);
                let prod = (u as u64).wrapping_mul(idx);
                let lo = prod as u32;
                let hi = (prod >> 32) as u32;
                v1 = v1.wrapping_add(lo);
                v2 = v2.wrapping_add(lo).wrapping_add(hi);
                v1_h = v1_h.wrapping_add(lo);
                v2_h = v2_h.wrapping_add(lo).wrapping_add(hi);
                idx += 1;
            }
            self.v1_head = v1_h;
            self.v2_head = v2_h;
        }

        for pair in &pairs[head_n..] {
            let l = (pair[0] as i16) as u16;
            let r = (pair[1] as i16) as u16;
            let u: u32 = (l as u32) | ((r as u32) << 16);
            let prod = (u as u64).wrapping_mul(idx);
            let lo = prod as u32;
            let hi = (prod >> 32) as u32;
            v1 = v1.wrapping_add(lo);
            v2 = v2.wrapping_add(lo).wrapping_add(hi);
            idx += 1;
        }

        self.v1 = v1;
        self.v2 = v2;
        self.frames += n_frames as u64;

        // Only the final `ACCURATERIP_LAST_SKIP` frames of this slab can survive in the tail ring.
        if n_frames >= ACCURATERIP_LAST_SKIP {
            let tail_src = &pairs[n_frames - ACCURATERIP_LAST_SKIP..];
            for (dst, pair) in self.tail.iter_mut().zip(tail_src.iter()) {
                let l = (pair[0] as i16) as u16;
                let r = (pair[1] as i16) as u16;
                *dst = (l as u32) | ((r as u32) << 16);
            }
            self.tail_pos = 0;
            self.tail_len = ACCURATERIP_LAST_SKIP;
        } else {
            for pair in pairs {
                let l = (pair[0] as i16) as u16;
                let r = (pair[1] as i16) as u16;
                self.tail[self.tail_pos] = (l as u32) | ((r as u32) << 16);
                self.tail_pos += 1;
                if self.tail_pos == ACCURATERIP_LAST_SKIP {
                    self.tail_pos = 0;
                }
                if self.tail_len < ACCURATERIP_LAST_SKIP {
                    self.tail_len += 1;
                }
            }
        }
    }

    pub fn finalize(&self) -> AccurateRipReport {
        if !self.applies {
            return AccurateRipReport {
                applies: false,
                sector_aligned: None,
                v1: None,
                v2: None,
                v1_first: None,
                v2_first: None,
                v1_last: None,
                v2_last: None,
            };
        }

        let v1 = self.v1;
        let v2 = self.v2;
        let v1_first = v1.wrapping_sub(self.v1_head);
        let v2_first = v2.wrapping_sub(self.v2_head);

        let mut t_lo: u32 = 0;
        let mut t_hi: u32 = 0;
        if self.tail_len > 0 {
            let start_pos = if self.tail_len == ACCURATERIP_LAST_SKIP {
                self.tail_pos
            } else {
                0
            };
            let base_idx = self.frames - (self.tail_len as u64) + 1;
            for offset in 0..self.tail_len {
                let pos = (start_pos + offset) % ACCURATERIP_LAST_SKIP;
                let u = self.tail[pos];
                let prod = (u as u64).wrapping_mul(base_idx + offset as u64);
                t_lo = t_lo.wrapping_add(prod as u32);
                t_hi = t_hi.wrapping_add((prod >> 32) as u32);
            }
        }
        let v1_last = v1.wrapping_sub(t_lo);
        let v2_last = v2.wrapping_sub(t_lo).wrapping_sub(t_hi);

        AccurateRipReport {
            applies: true,
            sector_aligned: Some(self.frames > 0 && self.frames.is_multiple_of(ACCURATERIP_SECTOR_FRAMES)),
            v1: Some(format!("{v1:08X}")),
            v2: Some(format!("{v2:08X}")),
            v1_first: Some(format!("{v1_first:08X}")),
            v2_first: Some(format!("{v2_first:08X}")),
            v1_last: Some(format!("{v1_last:08X}")),
            v2_last: Some(format!("{v2_last:08X}")),
        }
    }
}

// ─── CLIPPING STREAK ACCUMULATOR ─────────────────────────────────────────────

pub struct ClippingAccumulator {
    channels: usize,
    bits: u32,
    scale: f64,
    int_threshold: Option<i64>,
    open: Vec<usize>,
    stats: ClipStats,
}

impl ClippingAccumulator {
    pub fn new(channels: usize, bits_per_sample: u32) -> Self {
        let n_ch = channels.max(1);
        let scale = 1.0 / ((1u64 << bits_per_sample.saturating_sub(1)) as f64);
        let int_threshold = match bits_per_sample {
            16 => Some(32765),
            24 => Some(8_387_770),
            _ => None,
        };
        Self {
            channels: n_ch,
            bits: bits_per_sample,
            scale,
            int_threshold,
            open: vec![0; n_ch],
            stats: ClipStats::default(),
        }
    }

    #[inline]
    fn close_run(&mut self, len: usize) {
        if len == 0 {
            return;
        }
        self.stats.events += 1;
        self.stats.total_samples += len;
        if len <= SHORT_CLIP_RUN_MAX {
            self.stats.short_events += 1;
        } else {
            self.stats.clip_runs += 1;
        }
        if len > self.stats.max_streak {
            self.stats.max_streak = len;
        }
    }

    pub fn flush_zeros(&mut self) {
        for ch in 0..self.open.len() {
            let prev = self.open[ch];
            if prev > 0 {
                self.open[ch] = 0;
                self.close_run(prev);
            }
        }
    }

    #[inline]
    fn is_clipped(&self, sample: i32) -> bool {
        if let Some(thr) = self.int_threshold {
            (sample as i64).abs() >= thr
        } else {
            ((sample as f64) * self.scale).abs() >= 0.9999
        }
    }

    pub fn add_interleaved_i32(&mut self, samples: &[i32], block_max_abs: i64) {
        if samples.is_empty() {
            return;
        }
        // Fast path: skip per-sample scan when no sample in the block reaches the threshold.
        let sub_threshold = if let Some(thr) = self.int_threshold {
            block_max_abs < thr
        } else {
            (block_max_abs as f64) * self.scale < 0.9999
        };
        if sub_threshold {
            self.flush_zeros();
            return;
        }

        let n_ch = self.channels;
        for frame in samples.chunks_exact(n_ch) {
            for (ch, &s) in frame.iter().enumerate() {
                if self.is_clipped(s) {
                    self.open[ch] += 1;
                } else if self.open[ch] > 0 {
                    let prev = self.open[ch];
                    self.open[ch] = 0;
                    self.close_run(prev);
                }
            }
        }
    }

    pub fn finalize(&mut self) -> (ClipReport, ClipStats) {
        self.flush_zeros();
        let report = ClipReport {
            runs_clip: self.stats.clip_runs,
            has_clipping: self.stats.clip_runs > 0,
        };
        (report, self.stats)
    }

    pub fn bits(&self) -> u32 {
        self.bits
    }
}

/// Vector 6 clipping nature classification (`_classify_from_clip_stats`).
pub fn classify_from_clip_stats(
    stats: ClipStats,
    ceiling_hz: Option<f64>,
    frequency_cutoff: Option<f64>,
    nyquist: Option<f64>,
    edge_gradient_db_khz: Option<f64>,
    has_codec_signature: bool,
    smooth_acoustic: bool,
) -> serde_json::Map<String, serde_json::Value> {
    let mut out = serde_json::Map::new();
    if stats.events == 0 {
        out.insert("clipping_eventos".into(), serde_json::json!(0));
        out.insert("clipping_fraccion_cortos".into(), serde_json::json!(0.0));
        out.insert("clipping_longitud_media".into(), serde_json::json!(0.0));
        out.insert("clipping_racha_maxima".into(), serde_json::json!(0));
        out.insert("clipping_reconstruccion_lossy".into(), serde_json::json!(false));
        out.insert("clipping_mastering_limitador".into(), serde_json::json!(false));
        return out;
    }

    let fraction = (stats.short_events as f64) / (stats.events as f64);
    let mean = (stats.total_samples as f64) / (stats.events as f64);
    let cutoff_effective = frequency_cutoff.or(ceiling_hz);

    let gentle_fullband_crests = frequency_cutoff.is_none()
        && ceiling_hz.is_some()
        && nyquist.is_some_and(|n| n > 0.0)
        && ceiling_hz.unwrap() >= 0.88 * nyquist.unwrap()
        && edge_gradient_db_khz.is_some_and(|g| g < 25.0)
        && !has_codec_signature;

    let smooth_acoustic_guard = smooth_acoustic
        && frequency_cutoff.is_none()
        && ceiling_hz.is_some()
        && nyquist.is_some_and(|n| n > 0.0)
        && ceiling_hz.unwrap() >= 0.70 * nyquist.unwrap()
        && !has_codec_signature;

    let lossy = stats.events >= 10
        && stats.short_events >= 8
        && fraction > 0.75
        && cutoff_effective.is_some_and(|c| c < 20500.0)
        && !gentle_fullband_crests
        && !smooth_acoustic_guard;

    let master = mean >= 4.0
        && ceiling_hz.is_some()
        && nyquist.is_some_and(|n| n > 0.0)
        && ceiling_hz.unwrap() >= 0.97 * nyquist.unwrap();

    out.insert("clipping_eventos".into(), serde_json::json!(stats.events));
    out.insert(
        "clipping_fraccion_cortos".into(),
        serde_json::json!(round_half_even(fraction, 4)),
    );
    out.insert(
        "clipping_longitud_media".into(),
        serde_json::json!(round_half_even(mean, 2)),
    );
    out.insert("clipping_racha_maxima".into(), serde_json::json!(stats.max_streak));
    out.insert("clipping_reconstruccion_lossy".into(), serde_json::json!(lossy));
    out.insert("clipping_mastering_limitador".into(), serde_json::json!(master));
    out
}

// ─── DYNAMIC RANGE ACCUMULATOR ───────────────────────────────────────────────

pub struct DrAccumulator {
    dr_block: usize,
    channels: usize,
    scale: f64,
    current_sum_sq: f64,
    current_count: usize,
    block_sum_sqs: Vec<f64>,
    dr_peak: f64,
}

impl DrAccumulator {
    pub fn new(sample_rate: u32, channels: usize, bits_per_sample: u32) -> Self {
        let scale = 1.0 / ((1u64 << bits_per_sample.saturating_sub(1)) as f64);
        Self {
            dr_block: (sample_rate as usize) * 3,
            channels: channels.max(1),
            scale,
            current_sum_sq: 0.0,
            current_count: 0,
            block_sum_sqs: Vec::new(),
            dr_peak: 0.0,
        }
    }

    pub fn add_interleaved_i32(&mut self, samples: &[i32]) {
        if samples.is_empty() || self.dr_block == 0 {
            return;
        }
        let n_ch = self.channels;
        let dr_block = self.dr_block;

        match n_ch {
            2 => {
                // `half_scale` is an exact power of two (`2^-bits`), so factoring it out
                // per DR block preserves IEEE 754 mantissa bits identically while enabling
                // branchless inner-loop vectorization.
                let half_scale = 0.5 * self.scale;
                let half_scale_sq = half_scale * half_scale;
                let pairs = samples.as_chunks::<2>().0;
                let mut pos = 0usize;
                let mut max_abs_sum: i64 = 0;
                while pos < pairs.len() {
                    let take = (dr_block - self.current_count).min(pairs.len() - pos);
                    let mut sum_sq_raw = 0.0_f64;
                    for pair in &pairs[pos..pos + take] {
                        let s = (pair[0] as i64) + (pair[1] as i64);
                        let a = s.abs();
                        if a > max_abs_sum {
                            max_abs_sum = a;
                        }
                        let sf = s as f64;
                        sum_sq_raw += sf * sf;
                    }
                    self.current_sum_sq += sum_sq_raw * half_scale_sq;
                    self.current_count += take;
                    pos += take;
                    if self.current_count == dr_block {
                        self.block_sum_sqs.push(self.current_sum_sq);
                        self.current_sum_sq = 0.0;
                        self.current_count = 0;
                    }
                }
                let blk_peak = (max_abs_sum as f64) * half_scale;
                if blk_peak > self.dr_peak {
                    self.dr_peak = blk_peak;
                }
            }
            1 => {
                let scale = self.scale;
                let scale_sq = scale * scale;
                let mut pos = 0usize;
                let mut max_abs_s: u32 = 0;
                while pos < samples.len() {
                    let take = (dr_block - self.current_count).min(samples.len() - pos);
                    let mut sum_sq_raw = 0.0_f64;
                    for &s in &samples[pos..pos + take] {
                        let a = s.unsigned_abs();
                        if a > max_abs_s {
                            max_abs_s = a;
                        }
                        let sf = s as f64;
                        sum_sq_raw += sf * sf;
                    }
                    self.current_sum_sq += sum_sq_raw * scale_sq;
                    self.current_count += take;
                    pos += take;
                    if self.current_count == dr_block {
                        self.block_sum_sqs.push(self.current_sum_sq);
                        self.current_sum_sq = 0.0;
                        self.current_count = 0;
                    }
                }
                let blk_peak = (max_abs_s as f64) * scale;
                if blk_peak > self.dr_peak {
                    self.dr_peak = blk_peak;
                }
            }
            _ => {
                let inv_ch_scale = self.scale / (n_ch as f64);
                let mut pos = 0usize;
                let n_frames = samples.len() / n_ch;
                while pos < n_frames {
                    let take = (dr_block - self.current_count).min(n_frames - pos);
                    let slice = &samples[pos * n_ch..(pos + take) * n_ch];
                    let mut peak = self.dr_peak;
                    let mut sum_sq = self.current_sum_sq;
                    for frame in slice.chunks_exact(n_ch) {
                        let sum: i64 = frame.iter().map(|&v| v as i64).sum();
                        let m = (sum as f64) * inv_ch_scale;
                        let am = m.abs();
                        if am > peak {
                            peak = am;
                        }
                        sum_sq += m * m;
                    }
                    self.dr_peak = peak;
                    self.current_sum_sq = sum_sq;
                    self.current_count += take;
                    pos += take;
                    if self.current_count == dr_block {
                        self.block_sum_sqs.push(self.current_sum_sq);
                        self.current_sum_sq = 0.0;
                        self.current_count = 0;
                    }
                }
            }
        }
    }

    pub fn finalize(&self) -> Option<f64> {
        let n_blocks = self.block_sum_sqs.len();
        if n_blocks < 2 || self.dr_peak <= 0.0 || self.dr_block == 0 {
            return None;
        }
        let inv_block = 1.0 / (self.dr_block as f64);
        let mut valid: Vec<f64> = self
            .block_sum_sqs
            .iter()
            .map(|&s| (s * inv_block).sqrt())
            .filter(|&r| r > 1e-6)
            .collect();
        if valid.is_empty() {
            return None;
        }
        let k = (valid.len() / 5).max(1);
        valid.sort_by(|a, b| b.total_cmp(a));
        let rms_top = valid[..k].iter().sum::<f64>() / (k as f64);
        let dr = 20.0 * (self.dr_peak / (rms_top + 1e-30)).log10();
        Some(round_half_even(dr, 1))
    }
}

// ─── STREAMING BIT-DEPTH (LSB) ACCUMULATOR ───────────────────────────────────

pub struct StreamingBitDepthAccumulator {
    bits: u32,
    scale: f64,
    sampled_frames: u64,
    sampling_step: u64,
    n_active: u64,
    n_grid16: u64,
    counts_zeros: [u64; 32],
}

impl StreamingBitDepthAccumulator {
    pub fn new(bits_per_sample: u32, total_frames: u64) -> Self {
        let sampling_step = if total_frames > 0 && total_frames < (1u64 << 62) {
            let ratio = (total_frames as f64) / (MAX_SAMPLES_BITS as f64);
            (ratio.round_ties_even() as u64).max(1)
        } else {
            1
        };
        let scale = 1.0 / ((1u64 << bits_per_sample.saturating_sub(1)) as f64);
        Self {
            bits: bits_per_sample,
            scale,
            sampled_frames: 0,
            sampling_step,
            n_active: 0,
            n_grid16: 0,
            counts_zeros: [0u64; 32],
        }
    }

    pub fn add_block_i32(&mut self, samples: &[i32], n_frames: usize, offset: u64) {
        if self.bits <= 16 || self.sampled_frames >= MAX_SAMPLES_BITS {
            return;
        }
        if !(offset / (FRAMES_BY_BLOCK as u64)).is_multiple_of(self.sampling_step) {
            return;
        }
        self.sampled_frames += n_frames as u64;

        if self.bits == 24 {
            for &q in samples {
                if q.unsigned_abs() >= 8389 {
                    self.n_active += 1;
                    if (q.wrapping_add(12) & 0xFF) <= 24 {
                        self.n_grid16 += 1;
                    }
                    let tz = (q as u32).trailing_zeros() as usize;
                    self.counts_zeros[tz] += 1;
                }
            }
        } else {
            for &q in samples {
                let s = (q as f64) * self.scale;
                if s.abs() > 0.001 {
                    self.n_active += 1;
                    let upscaled = s * 32768.0;
                    if (upscaled - upscaled.round_ties_even()).abs() < (12.5 / 256.0) {
                        self.n_grid16 += 1;
                    }
                    if q != 0 {
                        let tz = (q as u32).trailing_zeros() as usize;
                        self.counts_zeros[tz] += 1;
                    }
                }
            }
        }
    }

    pub fn finalize(&self, forensic: Option<ForensicBitsReport>) -> BitDepthReport {
        if self.bits <= 16 {
            return BitDepthReport::not_applicable();
        }
        if self.n_active < 1000 {
            return BitDepthReport {
                applies: true,
                grid16_fraction_pct: None,
                effective_resolution_bits: None,
                lsbs: Some(LsbStatus::Indeterminate),
                conclusion: Some(
                    "indeterminate: too little signal to measure LSB utilization".to_string(),
                ),
                forensic_bits: forensic,
            };
        }

        let fraction = (self.n_grid16 as f64) / (self.n_active as f64);
        let total_tz: u64 = self.counts_zeros.iter().sum();
        let mut effective = if total_tz > 0 {
            let mut mode = 0usize;
            let mut best = self.counts_zeros[0];
            for (i, &c) in self.counts_zeros.iter().enumerate().skip(1) {
                if c > best {
                    best = c;
                    mode = i;
                }
            }
            self.bits.saturating_sub(mode as u32).max(1)
        } else {
            self.bits
        };

        let pct = format!("{:.1}%", fraction * 100.0);
        let (lsbs, conclusion) = if fraction > 0.97 {
            effective = effective.min(16);
            (
                LsbStatus::Empty,
                format!(
                    "16-bit content inside a {}-bit container: LSBs are empty \
                     ({} of samples on the 16-bit grid; effective resolution {} bits)",
                    self.bits, pct, effective
                ),
            )
        } else if fraction > 0.80 {
            (
                LsbStatus::Partial,
                format!(
                    "Bit-depth upscale with later processing: LSBs partially inactive \
                     ({} on the 16-bit grid; effective resolution ~{} bits)",
                    pct, effective
                ),
            )
        } else {
            (
                LsbStatus::Active,
                format!(
                    "Active LSBs (~{} of {} effective bits): rules out \
                     grid upscaling, though bit activity alone does not prove lossless origin",
                    effective, self.bits
                ),
            )
        };

        BitDepthReport {
            applies: true,
            grid16_fraction_pct: Some(round_half_even(fraction * 100.0, 1)),
            effective_resolution_bits: Some(effective),
            lsbs: Some(lsbs),
            conclusion: Some(conclusion),
            forensic_bits: forensic,
        }
    }
}

// ─── VECTOR 4: NATIVE 24/32-BIT LATTICE & DoP 1.0 ACCUMULATOR ────────────────

/// Compact bit-packed set (1 MB for all 8,388,609 24-bit absolute levels).
struct BitSet {
    words: Vec<u64>,
    len: usize,
}

impl BitSet {
    fn new(len: usize) -> Self {
        let n_words = len.div_ceil(64);
        Self {
            words: vec![0u64; n_words],
            len,
        }
    }

    #[inline]
    fn set(&mut self, idx: usize) {
        debug_assert!(idx < self.len);
        let word = &mut self.words[idx >> 6];
        let bit = 1u64 << (idx & 63);
        if (*word & bit) == 0 {
            *word |= bit;
        }
    }

    #[inline]
    fn clear(&mut self, idx: usize) {
        debug_assert!(idx < self.len);
        self.words[idx >> 6] &= !(1u64 << (idx & 63));
    }

    /// Calls `f(bit_index)` for every set bit in `[start, end)` in ascending order.
    fn for_each_set_in_range<F: FnMut(usize)>(&self, start: usize, end: usize, mut f: F) {
        let end = end.min(self.len);
        if start >= end {
            return;
        }
        let first_word = start >> 6;
        let last_word = (end - 1) >> 6;

        for (offset, &word) in self.words[first_word..=last_word].iter().enumerate() {
            let w_idx = first_word + offset;
            let mut w = word;
            if w_idx == first_word {
                let low_bit = start & 63;
                w &= !0u64 << low_bit;
            }
            if w_idx == last_word {
                let high_rem = end & 63;
                if high_rem != 0 {
                    w &= (1u64 << high_rem) - 1;
                }
            }
            let base = w_idx << 6;
            while w != 0 {
                let tz = w.trailing_zeros() as usize;
                f(base + tz);
                w &= w - 1;
            }
        }
    }
}

struct BitmapEval {
    evaluated: bool,
    is_comb: bool,
    p10: f64,
    entropy: Option<f64>,
    bins: usize,
    inner_ratio: f64,
}

pub struct ForensicBitsAccumulator {
    bits: u32,
    sr: u32,
    channels: usize,
    low_int: usize,
    high_int: usize,
    or_mask: u32,
    samples: u64,
    hi16_only: bool,
    bitmap_hi16: Option<BitSet>,
    bitmap_global: BitSet,
    samples_low: u64,
    samples_reb1: u64,
    samples_reb2: u64,
    samples_active: u64,
    dop_valid: u64,
    dop_pairs: u64,
    dop_last: Option<Vec<u8>>,
}

impl ForensicBitsAccumulator {
    pub fn new(bits_per_sample: u32, sample_rate: u32, channels: usize) -> Self {
        let grid_max_f = GRID_MAX as f64;
        let low_int = (grid_max_f * 10.0_f64.powf(-90.0 / 20.0)).round_ties_even() as usize;
        let high_int = (grid_max_f * 10.0_f64.powf(-48.0 / 20.0)).round_ties_even() as usize;
        let active = bits_per_sample == 24 || bits_per_sample == 32;
        Self {
            bits: bits_per_sample,
            sr: sample_rate,
            channels: channels.max(1),
            low_int,
            high_int,
            or_mask: 0,
            samples: 0,
            hi16_only: active,
            bitmap_hi16: if active {
                Some(BitSet::new((GRID_MAX >> 8) + 1))
            } else {
                None
            },
            bitmap_global: if active {
                BitSet::new(GRID_MAX + 1)
            } else {
                BitSet::new(0)
            },
            samples_low: 0,
            samples_reb1: 0,
            samples_reb2: 0,
            samples_active: 0,
            dop_valid: 0,
            dop_pairs: 0,
            dop_last: None,
        }
    }

    fn flush_hi16(&mut self) {
        if !self.hi16_only {
            return;
        }
        if let Some(hi16) = self.bitmap_hi16.take() {
            let global = &mut self.bitmap_global;
            hi16.for_each_set_in_range(1, (GRID_MAX >> 8) + 1, |idx| {
                global.set(idx << 8);
            });
        }
        if self.bitmap_global.len > 0 {
            self.bitmap_global.clear(0);
        }
        self.hi16_only = false;
    }

    fn follow_dop(&mut self, samples: &[i32]) {
        let n_ch = self.channels;
        if samples.len() < n_ch {
            return;
        }
        let mut prev = match self.dop_last.take() {
            Some(v) if v.len() == n_ch => Some(v),
            _ => None,
        };
        let mut cur = vec![0u8; n_ch];

        for frame in samples.chunks_exact(n_ch) {
            for (ch, &q) in frame.iter().enumerate() {
                cur[ch] = ((q >> 16) & 0xFF) as u8;
            }
            if let Some(ref p) = prev {
                for ch in 0..n_ch {
                    let a = p[ch];
                    let b = cur[ch];
                    let is_pair = (a == 0x05 && b == 0xFA)
                        || (a == 0xFA && b == 0x05)
                        || (a == 0x06 && b == 0xF9)
                        || (a == 0xF9 && b == 0x06);
                    self.dop_pairs += 1;
                    if is_pair {
                        self.dop_valid += 1;
                    }
                }
            }
            match prev {
                Some(ref mut p) => p.copy_from_slice(&cur),
                None => prev = Some(cur.clone()),
            }
        }
        self.dop_last = prev;
    }

    pub fn add_interleaved_i32(&mut self, samples: &[i32]) {
        if (self.bits != 24 && self.bits != 32) || samples.is_empty() {
            return;
        }
        self.samples += samples.len() as u64;
        let low_span = (self.high_int - self.low_int) as u32;
        let low_base = self.low_int as u32;

        if self.bits == 24 {
            const GRID_MAX_U32: u32 = GRID_MAX as u32;
            if self.hi16_only {
                let mut block_or: u32 = 0;
                for &q in samples {
                    block_or |= q.unsigned_abs();
                }
                self.or_mask |= block_or;
                if (block_or & 0xFF) == 0 {
                    let hi16 = self.bitmap_hi16.as_mut().unwrap();
                    let mut samples_low = self.samples_low;
                    let mut samples_reb1 = self.samples_reb1;
                    let mut samples_reb2 = self.samples_reb2;
                    let mut samples_active = self.samples_active;
                    for &q in samples {
                        let a = q.unsigned_abs().min(GRID_MAX_U32);
                        hi16.set((a >> 8) as usize);
                        if a.wrapping_sub(low_base) <= low_span {
                            samples_low += 1;
                        }
                        if samples_reb1 < 2048
                            && a.wrapping_sub(SLICE_1_BASE as u32) < SLICE_WIDTH as u32
                        {
                            samples_reb1 += 1;
                        }
                        if samples_reb2 < 2048
                            && a.wrapping_sub(SLICE_2_BASE as u32) < SLICE_WIDTH as u32
                        {
                            samples_reb2 += 1;
                        }
                        if samples_active < 2048 && a != 0 {
                            samples_active += 1;
                        }
                    }
                    self.samples_low = samples_low;
                    self.samples_reb1 = samples_reb1;
                    self.samples_reb2 = samples_reb2;
                    self.samples_active = samples_active;
                } else {
                    self.flush_hi16();
                    let mut samples_low = self.samples_low;
                    let mut samples_reb1 = self.samples_reb1;
                    let mut samples_reb2 = self.samples_reb2;
                    let mut samples_active = self.samples_active;
                    let bitmap = &mut self.bitmap_global;
                    for &q in samples {
                        let a = q.unsigned_abs().min(GRID_MAX_U32);
                        if a != 0 {
                            bitmap.set(a as usize);
                            if samples_active < 2048 {
                                samples_active += 1;
                            }
                        }
                        if a.wrapping_sub(low_base) <= low_span {
                            samples_low += 1;
                        }
                        if samples_reb1 < 2048
                            && a.wrapping_sub(SLICE_1_BASE as u32) < SLICE_WIDTH as u32
                        {
                            samples_reb1 += 1;
                        }
                        if samples_reb2 < 2048
                            && a.wrapping_sub(SLICE_2_BASE as u32) < SLICE_WIDTH as u32
                        {
                            samples_reb2 += 1;
                        }
                    }
                    self.samples_low = samples_low;
                    self.samples_reb1 = samples_reb1;
                    self.samples_reb2 = samples_reb2;
                    self.samples_active = samples_active;
                }
            } else if self.samples_active >= 2048
                && self.samples_reb1 >= 2048
                && self.samples_reb2 >= 2048
            {
                let mut block_or = self.or_mask;
                let mut samples_low = self.samples_low;
                let bitmap = &mut self.bitmap_global;
                for &q in samples {
                    let raw_a = q.unsigned_abs();
                    block_or |= raw_a;
                    let a = raw_a.min(GRID_MAX_U32);
                    if a != 0 {
                        bitmap.set(a as usize);
                    }
                    if a.wrapping_sub(low_base) <= low_span {
                        samples_low += 1;
                    }
                }
                self.or_mask = block_or;
                self.samples_low = samples_low;
            } else {
                let mut block_or = self.or_mask;
                let mut samples_low = self.samples_low;
                let mut samples_reb1 = self.samples_reb1;
                let mut samples_reb2 = self.samples_reb2;
                let mut samples_active = self.samples_active;
                let bitmap = &mut self.bitmap_global;
                for &q in samples {
                    let raw_a = q.unsigned_abs();
                    block_or |= raw_a;
                    let a = raw_a.min(GRID_MAX_U32);
                    if a != 0 {
                        bitmap.set(a as usize);
                        if samples_active < 2048 {
                            samples_active += 1;
                        }
                    }
                    if a.wrapping_sub(low_base) <= low_span {
                        samples_low += 1;
                    }
                    if samples_reb1 < 2048
                        && a.wrapping_sub(SLICE_1_BASE as u32) < SLICE_WIDTH as u32
                    {
                        samples_reb1 += 1;
                    }
                    if samples_reb2 < 2048
                        && a.wrapping_sub(SLICE_2_BASE as u32) < SLICE_WIDTH as u32
                    {
                        samples_reb2 += 1;
                    }
                }
                self.or_mask = block_or;
                self.samples_low = samples_low;
                self.samples_reb1 = samples_reb1;
                self.samples_reb2 = samples_reb2;
                self.samples_active = samples_active;
            }

            if self.sr >= 176_400 {
                self.follow_dop(samples);
            }
        } else {
            // 32-bit integer container
            const GRID_MAX_U32: u32 = GRID_MAX as u32;
            if self.hi16_only {
                let mut block_or_q: u32 = 0;
                let mut block_or_abs: u32 = 0;
                for &q in samples {
                    block_or_q |= q as u32;
                    let a = (q.unsigned_abs() >> 8).min(GRID_MAX_U32);
                    block_or_abs |= a;
                }
                self.or_mask |= block_or_q;
                if (block_or_abs & 0xFF) == 0 {
                    let hi16 = self.bitmap_hi16.as_mut().unwrap();
                    for &q in samples {
                        let a = (q.unsigned_abs() >> 8).min(GRID_MAX_U32);
                        hi16.set((a >> 8) as usize);
                        if a.wrapping_sub(low_base) <= low_span {
                            self.samples_low += 1;
                        }
                        if self.samples_reb1 < 2048
                            && a.wrapping_sub(SLICE_1_BASE as u32) < SLICE_WIDTH as u32
                        {
                            self.samples_reb1 += 1;
                        }
                        if self.samples_reb2 < 2048
                            && a.wrapping_sub(SLICE_2_BASE as u32) < SLICE_WIDTH as u32
                        {
                            self.samples_reb2 += 1;
                        }
                        if self.samples_active < 2048 && a != 0 {
                            self.samples_active += 1;
                        }
                    }
                } else {
                    self.flush_hi16();
                    let bitmap = &mut self.bitmap_global;
                    for &q in samples {
                        let a = (q.unsigned_abs() >> 8).min(GRID_MAX_U32);
                        if a != 0 {
                            bitmap.set(a as usize);
                            if self.samples_active < 2048 {
                                self.samples_active += 1;
                            }
                        }
                        if a.wrapping_sub(low_base) <= low_span {
                            self.samples_low += 1;
                        }
                        if self.samples_reb1 < 2048
                            && a.wrapping_sub(SLICE_1_BASE as u32) < SLICE_WIDTH as u32
                        {
                            self.samples_reb1 += 1;
                        }
                        if self.samples_reb2 < 2048
                            && a.wrapping_sub(SLICE_2_BASE as u32) < SLICE_WIDTH as u32
                        {
                            self.samples_reb2 += 1;
                        }
                    }
                }
            } else if self.samples_active >= 2048
                && self.samples_reb1 >= 2048
                && self.samples_reb2 >= 2048
            {
                let mut block_or_q = self.or_mask;
                let mut samples_low = self.samples_low;
                let bitmap = &mut self.bitmap_global;
                for &q in samples {
                    block_or_q |= q as u32;
                    let a = (q.unsigned_abs() >> 8).min(GRID_MAX_U32);
                    if a != 0 {
                        bitmap.set(a as usize);
                    }
                    if a.wrapping_sub(low_base) <= low_span {
                        samples_low += 1;
                    }
                }
                self.or_mask = block_or_q;
                self.samples_low = samples_low;
            } else {
                let mut block_or_q = self.or_mask;
                let mut samples_low = self.samples_low;
                let mut samples_reb1 = self.samples_reb1;
                let mut samples_reb2 = self.samples_reb2;
                let mut samples_active = self.samples_active;
                let bitmap = &mut self.bitmap_global;
                for &q in samples {
                    block_or_q |= q as u32;
                    let a = (q.unsigned_abs() >> 8).min(GRID_MAX_U32);
                    if a != 0 {
                        bitmap.set(a as usize);
                        if samples_active < 2048 {
                            samples_active += 1;
                        }
                    }
                    if a.wrapping_sub(low_base) <= low_span {
                        samples_low += 1;
                    }
                    if samples_reb1 < 2048
                        && a.wrapping_sub(SLICE_1_BASE as u32) < SLICE_WIDTH as u32
                    {
                        samples_reb1 += 1;
                    }
                    if samples_reb2 < 2048
                        && a.wrapping_sub(SLICE_2_BASE as u32) < SLICE_WIDTH as u32
                    {
                        samples_reb2 += 1;
                    }
                }
                self.or_mask = block_or_q;
                self.samples_low = samples_low;
                self.samples_reb1 = samples_reb1;
                self.samples_reb2 = samples_reb2;
                self.samples_active = samples_active;
            }
        }
    }

    fn evaluate_range(bitmap: &BitSet, start: usize, end: usize, n_samples: u64) -> BitmapEval {
        let mut n_unique: usize = 0;
        let mut hist_mod = [0u64; 256];
        let mut counts = [0u64; 1025];
        let mut n_local: u64 = 0;
        let mut prev_idx: Option<usize> = None;

        bitmap.for_each_set_in_range(start, end, |idx| {
            n_unique += 1;
            hist_mod[idx & 0xFF] += 1;
            if let Some(prev) = prev_idx {
                let diff = idx - prev;
                if diff < 1025 {
                    counts[diff] += 1;
                    n_local += 1;
                }
            }
            prev_idx = Some(idx);
        });

        if n_samples < 2048 || n_unique < 64 {
            return BitmapEval {
                evaluated: false,
                is_comb: false,
                p10: 1.0,
                entropy: None,
                bins: n_unique,
                inner_ratio: 1.0,
            };
        }

        let n_unique_f = n_unique as f64;
        let mut bins = 0usize;
        let mut entropy = 0.0_f64;
        for &c in &hist_mod {
            if c > 0 {
                bins += 1;
                let p = (c as f64) / n_unique_f;
                entropy -= p * p.log2();
            }
        }
        let inner_sum: u64 = hist_mod[16..240].iter().sum();
        let inner_ratio = (inner_sum as f64) / n_unique_f;

        if n_local < 32 {
            return BitmapEval {
                evaluated: false,
                is_comb: false,
                p10: 1.0,
                entropy: Some(entropy),
                bins,
                inner_ratio,
            };
        }

        let quantile_from_hist = |q: f64| -> f64 {
            let pos = ((n_local - 1) as f64) * q;
            let lo = pos.floor() as u64;
            let hi = pos.ceil() as u64;
            let mut cum = 0u64;
            let mut v_lo = 0usize;
            let mut v_hi = 0usize;
            let mut found_lo = false;
            for (d, &c) in counts.iter().enumerate() {
                cum += c;
                if !found_lo && cum > lo {
                    v_lo = d;
                    found_lo = true;
                }
                if cum > hi {
                    v_hi = d;
                    break;
                }
            }
            (v_lo as f64) + ((v_hi - v_lo) as f64) * (pos - (lo as f64))
        };

        let p10 = quantile_from_hist(0.10);
        let med = quantile_from_hist(0.50);

        let mut in_band: u64 = 0;
        for (d, &c) in counts.iter().enumerate() {
            if ((d as f64) - med).abs() <= 2.0 {
                in_band += c;
            }
        }
        let frac = (in_band as f64) / (n_local as f64);
        let is_comb = p10 > 16.0 && frac >= 0.70;

        BitmapEval {
            evaluated: true,
            is_comb,
            p10,
            entropy: Some(entropy),
            bins,
            inner_ratio,
        }
    }

    pub fn finalize(&mut self) -> ForensicBitsReport {
        if (self.bits != 24 && self.bits != 32) || self.samples == 0 {
            return ForensicBitsReport::not_applicable();
        }
        self.flush_hi16();

        let value_or = self.or_mask;
        let zeros = if value_or == 0 {
            self.bits
        } else {
            value_or.trailing_zeros()
        };
        let min_zeros_16 = 8u32.max(self.bits.saturating_sub(16));
        let padded = value_or != 0 && zeros >= min_zeros_16;

        let r_low = Self::evaluate_range(
            &self.bitmap_global,
            self.low_int,
            self.high_int + 1,
            self.samples_low,
        );

        let mut dithered_16_in_24 = false;
        let comb: bool;
        let entropy_rep: Option<f64>;
        let occupied_rep: usize;
        let inner_rep: f64;
        let step_grid: f64;

        if !padded {
            let r_reb1 = Self::evaluate_range(
                &self.bitmap_global,
                SLICE_1_BASE,
                SLICE_1_BASE + SLICE_WIDTH,
                self.samples_reb1,
            );
            let r_reb2 = Self::evaluate_range(
                &self.bitmap_global,
                SLICE_2_BASE,
                SLICE_2_BASE + SLICE_WIDTH,
                self.samples_reb2,
            );
            let r_glob = Self::evaluate_range(
                &self.bitmap_global,
                0,
                GRID_MAX + 1,
                self.samples_active,
            );
            let windows = [&r_low, &r_reb1, &r_reb2, &r_glob];
            comb = windows.iter().any(|r| r.is_comb);

            let rep = windows
                .iter()
                .copied()
                .find(|r| r.is_comb)
                .or_else(|| windows.iter().copied().find(|r| r.evaluated))
                .unwrap_or(&r_low);

            entropy_rep = rep.entropy;
            occupied_rep = rep.bins;
            inner_rep = if r_glob.evaluated {
                r_glob.inner_ratio
            } else {
                rep.inner_ratio
            };

            if comb {
                step_grid = rep.p10;
            } else {
                step_grid = if r_glob.evaluated { r_glob.p10 } else { rep.p10 };
                if r_glob.evaluated && r_glob.bins >= 2 && inner_rep < 0.05 {
                    dithered_16_in_24 = true;
                }
            }
        } else {
            comb = false;
            entropy_rep = r_low.entropy;
            occupied_rep = r_low.bins;
            inner_rep = 0.0;
            step_grid = 1.0;
        }

        let dop_ratio = if self.dop_pairs > 0 {
            (self.dop_valid as f64) / (self.dop_pairs as f64)
        } else {
            0.0
        };
        let is_stream_dop =
            self.bits == 24 && self.sr >= 176_400 && self.dop_pairs >= 100 && dop_ratio >= 0.90;

        ForensicBitsReport {
            applies: true,
            is_padded_16_in_24: Some(padded),
            trailing_zeros_lsb: Some(zeros),
            lsb8_entropy_bits: Some(entropy_rep.map(|e| round_half_even(e, 3))),
            lsb8_occupied_bins: Some(occupied_rep),
            lsb8_inner_occupancy: Some(round_half_even(inner_rep, 4)),
            is_16bit_dither_in_24: Some(dithered_16_in_24),
            low_passage_samples: Some(self.samples_low),
            median_lattice_step: Some(round_half_even(step_grid, 2)),
            is_24bit_scaled_comb: Some(comb),
            is_dop_stream: Some(is_stream_dop),
            dop_pairs_inspected: Some(self.dop_pairs),
            dop_ratio: Some(round_half_even(dop_ratio, 4)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_half_even_matches_python() {
        assert_eq!(round_half_even(2.5, 0), 2.0);
        assert_eq!(round_half_even(3.5, 0), 4.0);
        assert_eq!(round_half_even(12.345, 2), 12.34);
        assert_eq!(round_half_even(12.355, 2), 12.36);
        assert_eq!(round_half_even(-0.0, 2).to_bits(), 0.0_f64.to_bits());
    }

    #[test]
    fn clipping_runs_stay_independent_per_channel() {
        let mut acc = ClippingAccumulator::new(2, 16);
        // Alternating L/R full-scale peaks must count as 1-sample short events, not one run.
        let samples = [32767, 0, 0, 32767, 32767, 0, 0, 32767];
        acc.add_interleaved_i32(&samples, 32767);
        let (clip, stats) = acc.finalize();
        assert!(!clip.has_clipping);
        assert_eq!(clip.runs_clip, 0);
        assert_eq!(stats.events, 4);
        assert_eq!(stats.short_events, 4);
        assert_eq!(stats.max_streak, 1);
    }

    #[test]
    fn clipping_run_crosses_block_boundary() {
        let mut acc = ClippingAccumulator::new(1, 16);
        acc.add_interleaved_i32(&[0, 32767, 32767], 32767);
        acc.add_interleaved_i32(&[32767, 0], 32767);
        let (clip, stats) = acc.finalize();
        assert!(clip.has_clipping);
        assert_eq!(clip.runs_clip, 1);
        assert_eq!(stats.max_streak, 3);
    }

    #[test]
    fn dop_marker_detection_identifies_alternating_05_fa() {
        let mut acc = ForensicBitsAccumulator::new(24, 176_400, 2);
        let mut samples = Vec::with_capacity(400);
        for i in 0..200 {
            let marker: i32 = if i % 2 == 0 {
                0x05_1234
            } else {
                // Signed 24-bit 0xFA_5678 = -371080
                (0xFA_5678u32 as i32) - (1 << 24)
            };
            samples.push(marker);
            samples.push(marker);
        }
        acc.add_interleaved_i32(&samples);
        let report = acc.finalize();
        assert_eq!(report.is_dop_stream, Some(true));
        assert_eq!(report.dop_ratio, Some(1.0));
        assert_eq!(report.dop_pairs_inspected, Some(398));
    }

    #[test]
    fn forensic_bits_catches_16_in_24_zero_padding() {
        let mut acc = ForensicBitsAccumulator::new(24, 44_100, 1);
        let samples: Vec<i32> = (1..=4000).map(|i| (i * 7) << 8).collect();
        acc.add_interleaved_i32(&samples);
        let report = acc.finalize();
        assert_eq!(report.is_padded_16_in_24, Some(true));
        assert!(report.trailing_zeros_lsb.unwrap() >= 8);
    }

    #[test]
    fn accuraterip_crc_is_deterministic_on_cdda() {
        let mut acc = AccurateRipAccumulator::new(16, 44_100, 2);
        let samples = vec![1000i32, -1000i32, 2000i32, -2000i32];
        acc.add_interleaved_i32(&samples);
        let rep = acc.finalize();
        assert!(rep.applies);
        assert_eq!(rep.sector_aligned, Some(false));
        assert!(rep.v1.is_some());
        assert!(rep.v2.is_some());
    }

    #[test]
    fn forensic_bits_clamps_corrupt_out_of_range_24bit_and_32bit_samples() {
        // Corrupt 24-bit sample with low byte 0x00 and magnitude > GRID_MAX (0x0200_0000)
        // exercises the hi16_only fast path without panicking on bitmap_hi16 OOB.
        let mut acc24 = ForensicBitsAccumulator::new(24, 44_100, 1);
        acc24.add_interleaved_i32(&[0x0200_0000, -0x0200_0000, i32::MIN, 0x0100_0000]);
        let _ = acc24.finalize();

        // Also exercise flush_hi16 + full bitmap_global with out-of-range values
        let mut acc24_full = ForensicBitsAccumulator::new(24, 44_100, 1);
        acc24_full.add_interleaved_i32(&[0x0200_0000, 0x0200_0001, i32::MIN, i32::MAX]);
        let _ = acc24_full.finalize();

        // 32-bit path with extreme i32::MIN / i32::MAX
        let mut acc32 = ForensicBitsAccumulator::new(32, 48_000, 1);
        acc32.add_interleaved_i32(&[i32::MIN, i32::MAX, 0x0200_0000, 0]);
        let _ = acc32.finalize();
    }
}
