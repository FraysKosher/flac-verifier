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

use crate::bits::round_half_even;
use crate::fft::{Complex32, RealFftPlan, RealFftScratch};
use crate::flac_io::{parse_flac_header_reader, stream_flac_blocks_reader, verify_signature_reader};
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
    plan: RealFftPlan,
    scratch: RealFftScratch,
    fft_in: Vec<f32>,
    fft_out: Vec<Complex32>,
    offset: usize,
    remainder: Vec<f32>,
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

        let plan = RealFftPlan::new(n_fft);
        let scratch = plan.make_scratch();
        let fft_in = vec![0.0_f32; n_fft];
        let fft_out = vec![Complex32::default(); n_bins];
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
            offset: 0,
            remainder: Vec::new(),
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

    fn bin_power_to_rows(&self, power: &[f32]) -> Vec<f32> {
        let mut rows = vec![0.0_f32; self.height];
        if self.use_reduceat {
            for r in 0..self.height {
                let a = self.bin_edges[r];
                let b = self.bin_edges[r + 1].max(a + 1).min(power.len());
                let mut mx = 0.0_f32;
                for &v in &power[a..b] {
                    if v > mx {
                        mx = v;
                    }
                }
                rows[r] = mx;
            }
        } else {
            let n_bins = power.len();
            if n_bins == 0 {
                return rows;
            }
            for r in 0..self.height {
                let pos = (r as f64) * ((n_bins - 1) as f64) / ((self.height - 1).max(1) as f64);
                let lo = (pos.floor() as usize).min(n_bins - 1);
                let hi = (lo + 1).min(n_bins - 1);
                let frac = (pos - (lo as f64)) as f32;
                rows[r] = power[lo] * (1.0 - frac) + power[hi] * frac;
            }
        }
        rows
    }

    fn column_power(&mut self, slice: &[f32]) -> Vec<f32> {
        let n_fft = self.n_fft;
        let n_bins = n_fft / 2 + 1;
        let mut power = vec![0.0_f32; n_bins];

        if slice.len() >= n_fft {
            for k in 0..n_fft {
                self.fft_in[k] = slice[k] * self.scaled_win[k];
            }
            self.plan
                .process(&self.fft_in, &mut self.fft_out, &mut self.scratch);
            for b in 0..n_bins {
                let c = self.fft_out[b];
                power[b] = c.re * c.re + c.im * c.im;
            }
            if slice.len() >= n_fft + self.hop {
                let off = self.hop;
                for k in 0..n_fft {
                    self.fft_in[k] = slice[off + k] * self.scaled_win[k];
                }
                self.plan
                    .process(&self.fft_in, &mut self.fft_out, &mut self.scratch);
                for b in 0..n_bins {
                    let c = self.fft_out[b];
                    let p = c.re * c.re + c.im * c.im;
                    if p > power[b] {
                        power[b] = p;
                    }
                }
            }
        } else if !slice.is_empty() {
            self.fft_in.fill(0.0_f32);
            for (k, &v) in slice.iter().enumerate() {
                self.fft_in[k] = v * self.scaled_win[k];
            }
            self.plan
                .process(&self.fft_in, &mut self.fft_out, &mut self.scratch);
            for b in 0..n_bins {
                let c = self.fft_out[b];
                power[b] = c.re * c.re + c.im * c.im;
            }
        }

        self.bin_power_to_rows(&power)
    }

    pub fn add_interleaved_i32(&mut self, samples: &[i32], n_frames: usize) {
        if n_frames == 0 {
            return;
        }
        let n_ch = self.channels;
        let sf = self.scale_f32;
        let mut mono_block = Vec::with_capacity(n_frames);
        match n_ch {
            2 => {
                let half_sf = 0.5_f32 * sf;
                for frame in samples.as_chunks::<2>().0 {
                    mono_block.push(((frame[0] as f32) + (frame[1] as f32)) * half_sf);
                }
            }
            1 => {
                for &s in samples {
                    mono_block.push((s as f32) * sf);
                }
            }
            _ => {
                let inv = sf / (n_ch as f32);
                for frame in samples.chunks_exact(n_ch) {
                    let mut sum = 0.0_f32;
                    for &s in frame {
                        sum += s as f32;
                    }
                    mono_block.push(sum * inv);
                }
            }
        }

        let rem_len = self.remainder.len();
        let base_offset = self.offset.saturating_sub(rem_len);
        let work = if rem_len > 0 {
            let mut w = Vec::with_capacity(rem_len + n_frames);
            w.extend_from_slice(&self.remainder);
            w.extend_from_slice(&mono_block);
            w
        } else {
            mono_block
        };
        self.offset += n_frames;
        let n_avail = work.len();

        if self.fixed_mode {
            if n_avail >= self.n_fft && self.next_col < self.width {
                let max_target = base_offset + n_avail - self.n_fft;
                while self.next_col < self.width && self.targets[self.next_col] <= max_target {
                    let col = self.next_col;
                    let tgt = self.targets[col];
                    self.next_col += 1;
                    let rel = tgt.saturating_sub(base_offset);
                    let end = (rel + self.read_len).min(n_avail);
                    let rows = self.column_power(&work[rel..end]);
                    for r in 0..self.height {
                        self.grid[r * self.width + col] = rows[r];
                    }
                    self.filled[col] = true;
                }
            }
        } else if n_avail >= self.n_fft {
            let max_target = base_offset + n_avail - self.n_fft;
            while self.dyn_next_target <= max_target {
                let tgt = self.dyn_next_target;
                self.dyn_next_target += self.dyn_step;
                let rel = tgt.saturating_sub(base_offset);
                let end = (rel + self.read_len).min(n_avail);
                let rows = self.column_power(&work[rel..end]);
                self.dyn_cols.push(rows);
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
        self.remainder.clear();
        if keep > 0 {
            self.remainder.extend_from_slice(&work[n_avail - keep..]);
        }
    }

    pub fn finalize(mut self) -> SpectrogramGrid {
        let duration_s = (self.total_frames.max(self.offset) as f64) / (self.sr as f64);
        let grid_lin: Vec<f32> = if self.fixed_mode {
            let any_filled = self.filled.iter().any(|&f| f);
            let all_filled = self.filled.iter().all(|&f| f);
            if !any_filled && !self.remainder.is_empty() {
                let rem = self.remainder.clone();
                let col_vals = self.column_power(&rem);
                for r in 0..self.height {
                    for c in 0..self.width {
                        self.grid[r * self.width + c] = col_vals[r];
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
                if !self.remainder.is_empty() {
                    let rem = self.remainder.clone();
                    let col_vals = self.column_power(&rem);
                    for r in 0..self.height {
                        for c in 0..self.width {
                            out[r * self.width + c] = col_vals[r];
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
        let mut grid_bytes = Vec::with_capacity(grid_lin.len());
        for &p in &grid_lin {
            let db = 10.0_f32 * p.max(1e-16_f32).log10();
            let norm = ((db - SPECTRO_DB_MIN) * inv_span).clamp(0.0_f32, 1.0_f32);
            grid_bytes.push((norm * 255.0_f32).round_ties_even() as u8);
        }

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

/// Computes a `[height, width]` uint8 dBFS spectrogram grid directly from FLAC bytes.
pub fn compute_spectrogram_grid_bytes(
    bytes: &[u8],
    width: usize,
    height: usize,
) -> Result<SpectrogramGrid, String> {
    let mut cursor = Cursor::new(bytes);
    if !verify_signature_reader(&mut cursor) {
        return Err("Not a valid FLAC signature".to_string());
    }
    cursor.set_position(0);
    let header = parse_flac_header_reader(&mut cursor)?;
    let mut acc = FullTrackSpectrogramAccumulator::new(
        header.sample_rate,
        header.channels as usize,
        header.bits_per_sample,
        if width == 0 { DEFAULT_GRID_WIDTH } else { width },
        if height == 0 { DEFAULT_GRID_HEIGHT } else { height },
        header.total_samples,
    );
    stream_flac_blocks_reader(Cursor::new(bytes), &header, |slab, n_frames, _offset| {
        acc.add_interleaved_i32(slab, n_frames);
    })
    .map_err(|e| format!("Could not decode the audio ({e})"))?;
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

/// Computes a `[height, width]` uint8 dBFS spectrogram grid from a FLAC file on disk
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

    use crate::flac_io::{normalize_path_fs, parse_flac_header, retry_io, verify_signature};

    if let Some(flag) = cancel {
        if flag.load(Ordering::Relaxed) {
            return Ok(None);
        }
    }
    if !verify_signature(path) {
        return Err("Not a valid FLAC signature".to_string());
    }
    let header = parse_flac_header(path)?;
    let mut acc = FullTrackSpectrogramAccumulator::new(
        header.sample_rate,
        header.channels as usize,
        header.bits_per_sample,
        if width == 0 { DEFAULT_GRID_WIDTH } else { width },
        if height == 0 { DEFAULT_GRID_HEIGHT } else { height },
        header.total_samples,
    );
    let norm = normalize_path_fs(path);
    let file = retry_io(|| File::open(&norm)).map_err(|e| format!("OSError: {e}"))?;
    let reader = CancelReader {
        inner: BufReader::new(file),
        cancel,
    };
    match stream_flac_blocks_reader(reader, &header, |slab, n_frames, _offset| {
        if cancel.is_some_and(|f| f.load(Ordering::Relaxed)) {
            return;
        }
        acc.add_interleaved_i32(slab, n_frames);
    }) {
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
            Err(format!("Could not decode the audio ({err})"))
        }
    }
}
