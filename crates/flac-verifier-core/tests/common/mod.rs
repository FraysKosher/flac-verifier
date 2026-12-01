// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 FLAC VERIFIER Contributors
//! Pure-Rust deterministic FLAC fixture synthesizer for offline regression tests.
//!
//! Generates RFC 9639-compliant 16-bit, 24-bit, and 32-bit integer FLAC streams
//! (mono, stereo, dual-mono, anti-phase, 5.1 surround, left-side/mid-side stereo,
//! `wasted_bits_per_sample > 0`, Vorbis comments, and embedded `METADATA_BLOCK_PICTURE`)
//! plus hostile/corrupt inputs with zero external tools (`ffmpeg` / Python not required).

#![allow(dead_code, clippy::needless_range_loop)]

use std::f64::consts::PI;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use flac_verifier_core::bits::Md5Accumulator;

/// Deterministic splitmix64 PRNG so every synthetic fixture is 100% reproducible.
#[derive(Debug, Clone)]
pub struct DeterministicRng {
    state: u64,
}

impl DeterministicRng {
    pub const fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    #[inline]
    pub fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Uniform float in `(-1.0, 1.0)`.
    #[inline]
    pub fn next_f64_signed(&mut self) -> f64 {
        let u = ((self.next_u64() >> 11) as f64) * (1.0 / ((1u64 << 53) as f64));
        2.0 * u - 1.0
    }

    /// Approximate standard normal via Box-Muller transform.
    #[inline]
    pub fn next_normal(&mut self) -> f64 {
        let u1 = (((self.next_u64() >> 11) as f64) * (1.0 / ((1u64 << 53) as f64))).max(1e-12);
        let u2 = ((self.next_u64() >> 11) as f64) * (1.0 / ((1u64 << 53) as f64));
        (-2.0 * u1.ln()).sqrt() * (2.0 * PI * u2).cos()
    }
}

/// Unique scratch directory under `CARGO_TARGET_TMPDIR` (or `std::env::temp_dir()`),
/// automatically cleaned up on `Drop`.
pub struct TempTestDir {
    path: PathBuf,
}

impl TempTestDir {
    pub fn new(prefix: &str) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let base = option_env!("CARGO_TARGET_TMPDIR")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        let path = base.join(format!(
            "fv_rs_{prefix}_{}_{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp test dir");
        Self { path }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn write_file(&self, rel: &str, bytes: &[u8]) -> PathBuf {
        let full = self.path.join(rel);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent).expect("create parent dirs");
        }
        fs::write(&full, bytes).expect("write fixture file");
        full
    }
}

impl Drop for TempTestDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

// ─── RFC 9639 Pure-Rust FLAC Stream Encoder (Verbatim + Constant) ────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StereoMode {
    Independent,
    LeftSide,
    MidSide,
}

#[derive(Debug, Clone)]
pub struct FlacEncodeOptions {
    pub sample_rate: u32,
    pub channels: u32,
    pub bits_per_sample: u32,
    pub block_size: usize,
    pub write_md5: bool,
    pub corrupt_md5: bool,
    pub stereo_mode: StereoMode,
    pub wasted_bits: u32,
    pub vendor: Option<String>,
    pub vorbis_comments: Vec<(String, String)>,
    pub pictures: Vec<(u32, String, Vec<u8>)>, // (picture_type, mime_type, bytes)
    pub id3v2_prefix: bool,
}

impl FlacEncodeOptions {
    pub fn new(sample_rate: u32, channels: u32, bits_per_sample: u32) -> Self {
        Self {
            sample_rate,
            channels,
            bits_per_sample,
            block_size: 4096,
            write_md5: true,
            corrupt_md5: false,
            stereo_mode: StereoMode::Independent,
            wasted_bits: 0,
            vendor: Some("FLAC VERIFIER Test Encoder 1.0".to_string()),
            vorbis_comments: Vec::new(),
            pictures: Vec::new(),
            id3v2_prefix: false,
        }
    }
}

fn crc8_flac(data: &[u8]) -> u8 {
    let mut crc = 0u8;
    for &b in data {
        crc ^= b;
        for _ in 0..8 {
            if (crc & 0x80) != 0 {
                crc = (crc << 1) ^ 0x07;
            } else {
                crc <<= 1;
            }
        }
    }
    crc
}

fn crc16_flac(data: &[u8]) -> u16 {
    let mut crc = 0u16;
    for &b in data {
        crc ^= (b as u16) << 8;
        for _ in 0..8 {
            if (crc & 0x8000) != 0 {
                crc = (crc << 1) ^ 0x8005;
            } else {
                crc <<= 1;
            }
        }
    }
    crc
}

struct BitWriter {
    out: Vec<u8>,
    bit_buf: u64,
    bits_in_buf: u32,
}

impl BitWriter {
    fn new(cap: usize) -> Self {
        Self {
            out: Vec::with_capacity(cap),
            bit_buf: 0,
            bits_in_buf: 0,
        }
    }

    fn write_bits(&mut self, val: u64, n: u32) {
        if n == 0 {
            return;
        }
        if n > 56 {
            let hi_n = n - 32;
            self.write_bits(val >> 32, hi_n);
            self.write_bits(val & 0xFFFF_FFFF, 32);
            return;
        }
        let mask = if n == 64 { !0u64 } else { (1u64 << n) - 1 };
        self.bit_buf = (self.bit_buf << n) | (val & mask);
        self.bits_in_buf += n;
        while self.bits_in_buf >= 8 {
            self.bits_in_buf -= 8;
            let b = ((self.bit_buf >> self.bits_in_buf) & 0xFF) as u8;
            self.out.push(b);
        }
    }

    fn write_signed_bits(&mut self, val: i64, n: u32) {
        self.write_bits(val as u64, n);
    }

    fn align_zero(&mut self) {
        let rem = self.bits_in_buf % 8;
        if rem != 0 {
            self.write_bits(0, 8 - rem);
        }
    }

    fn push_utf8_uint(&mut self, val: u64) {
        debug_assert_eq!(self.bits_in_buf, 0);
        if val < 0x80 {
            self.out.push(val as u8);
        } else if val < 0x800 {
            self.out.push((0xC0 | (val >> 6)) as u8);
            self.out.push((0x80 | (val & 0x3F)) as u8);
        } else if val < 0x10000 {
            self.out.push((0xE0 | (val >> 12)) as u8);
            self.out.push((0x80 | ((val >> 6) & 0x3F)) as u8);
            self.out.push((0x80 | (val & 0x3F)) as u8);
        } else if val < 0x20_0000 {
            self.out.push((0xF0 | (val >> 18)) as u8);
            self.out.push((0x80 | ((val >> 12) & 0x3F)) as u8);
            self.out.push((0x80 | ((val >> 6) & 0x3F)) as u8);
            self.out.push((0x80 | (val & 0x3F)) as u8);
        } else if val < 0x400_0000 {
            self.out.push((0xF8 | (val >> 24)) as u8);
            self.out.push((0x80 | ((val >> 18) & 0x3F)) as u8);
            self.out.push((0x80 | ((val >> 12) & 0x3F)) as u8);
            self.out.push((0x80 | ((val >> 6) & 0x3F)) as u8);
            self.out.push((0x80 | (val & 0x3F)) as u8);
        } else {
            self.out.push((0xFC | (val >> 30)) as u8);
            self.out.push((0x80 | ((val >> 24) & 0x3F)) as u8);
            self.out.push((0x80 | ((val >> 18) & 0x3F)) as u8);
            self.out.push((0x80 | ((val >> 12) & 0x3F)) as u8);
            self.out.push((0x80 | ((val >> 6) & 0x3F)) as u8);
            self.out.push((0x80 | (val & 0x3F)) as u8);
        }
    }
}

fn push_metadata_block(out: &mut Vec<u8>, btype: u8, is_last: bool, payload: &[u8]) {
    let header_byte = (btype & 0x7F) | if is_last { 0x80 } else { 0 };
    let len = payload.len();
    out.push(header_byte);
    out.push(((len >> 16) & 0xFF) as u8);
    out.push(((len >> 8) & 0xFF) as u8);
    out.push((len & 0xFF) as u8);
    out.extend_from_slice(payload);
}

fn build_vorbis_comment_payload(vendor: &str, comments: &[(String, String)]) -> Vec<u8> {
    let mut payload = Vec::new();
    let vb = vendor.as_bytes();
    payload.extend_from_slice(&(vb.len() as u32).to_le_bytes());
    payload.extend_from_slice(vb);
    payload.extend_from_slice(&(comments.len() as u32).to_le_bytes());
    for (k, v) in comments {
        let entry = format!("{k}={v}");
        let eb = entry.as_bytes();
        payload.extend_from_slice(&(eb.len() as u32).to_le_bytes());
        payload.extend_from_slice(eb);
    }
    payload
}

fn build_picture_payload(pic_type: u32, mime: &str, data: &[u8]) -> Vec<u8> {
    let mut payload = Vec::with_capacity(32 + mime.len() + data.len());
    payload.extend_from_slice(&pic_type.to_be_bytes());
    payload.extend_from_slice(&(mime.len() as u32).to_be_bytes());
    payload.extend_from_slice(mime.as_bytes());
    payload.extend_from_slice(&0u32.to_be_bytes()); // empty description
    payload.extend_from_slice(&0u32.to_be_bytes()); // width
    payload.extend_from_slice(&0u32.to_be_bytes()); // height
    payload.extend_from_slice(&0u32.to_be_bytes()); // depth
    payload.extend_from_slice(&0u32.to_be_bytes()); // indexed colors
    payload.extend_from_slice(&(data.len() as u32).to_be_bytes());
    payload.extend_from_slice(data);
    payload
}

/// Encodes interleaved signed `i32` PCM samples into a valid RFC 9639 FLAC byte stream.
pub fn encode_flac_i32(interleaved: &[i32], opts: &FlacEncodeOptions) -> Vec<u8> {
    let ch = opts.channels as usize;
    assert!((1..=8).contains(&ch));
    assert_eq!(interleaved.len() % ch, 0);
    let total_frames = (interleaved.len() / ch) as u64;
    let bps = opts.bits_per_sample;
    let block_size = opts.block_size.clamp(16, 65535);

    // Compute exact STREAMINFO MD5 via `Md5Accumulator` (100% consistent with engine).
    let mut md5_bytes = [0u8; 16];
    if opts.write_md5 {
        let mut md5 = Md5Accumulator::new(bps, [1u8; 16]);
        md5.add_interleaved_i32(interleaved);
        let rep = md5.finalize();
        if let Some(hex) = rep.calculated {
            for i in 0..16 {
                md5_bytes[i] = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).unwrap_or(0);
            }
        }
        if opts.corrupt_md5 {
            md5_bytes[0] ^= 0xFF;
        }
    }

    let mut out = Vec::with_capacity(interleaved.len() * (bps as usize).div_ceil(8) + 2048);

    if opts.id3v2_prefix {
        // Valid 10-byte ID3v2.3 header with 6 bytes of payload (synchsafe size = 6).
        out.extend_from_slice(b"ID3\x03\x00\x00\x00\x00\x00\x06DUMMY!");
    }

    out.extend_from_slice(b"fLaC");

    // Prepare extra metadata blocks so we know `is_last` for STREAMINFO.
    let mut extra_blocks: Vec<(u8, Vec<u8>)> = Vec::new();
    if opts.vendor.is_some() || !opts.vorbis_comments.is_empty() {
        let vendor = opts.vendor.as_deref().unwrap_or("");
        extra_blocks.push((
            4,
            build_vorbis_comment_payload(vendor, &opts.vorbis_comments),
        ));
    }
    for (ptype, mime, data) in &opts.pictures {
        extra_blocks.push((6, build_picture_payload(*ptype, mime, data)));
    }

    // Build 34-byte STREAMINFO payload.
    let mut si = [0u8; 34];
    let bs_u16 = (block_size.min(total_frames.max(16) as usize)) as u16;
    si[0..2].copy_from_slice(&bs_u16.to_be_bytes());
    si[2..4].copy_from_slice(&(block_size as u16).to_be_bytes());
    let packed: u64 = ((opts.sample_rate as u64 & 0xF_FFFF) << 44)
        | (((opts.channels as u64 - 1) & 0x7) << 41)
        | (((bps as u64 - 1) & 0x1F) << 36)
        | (total_frames & 0xF_FFFF_FFFF);
    si[10..18].copy_from_slice(&packed.to_be_bytes());
    si[18..34].copy_from_slice(&md5_bytes);

    push_metadata_block(&mut out, 0, extra_blocks.is_empty(), &si);
    for (idx, (btype, payload)) in extra_blocks.iter().enumerate() {
        push_metadata_block(&mut out, *btype, idx + 1 == extra_blocks.len(), payload);
    }

    // Encode audio frames using variable-blocksize strategy (sync 0xFFF9 + sample number).
    let mut frame_start = 0usize;
    let total_usize = total_frames as usize;
    while frame_start < total_usize {
        let cur_bs = (total_usize - frame_start).min(block_size);
        let mut bw = BitWriter::new(cur_bs * ch * 4 + 32);

        // Frame sync (14 bits: 0x3FFE) + reserved (0) + variable blocksize (1) => 0xFFF9.
        bw.write_bits(0xFFF9, 16);
        // bs_code = 7 (16-bit block_size - 1 follows).
        bw.write_bits(7, 4);
        let sr_code: u64 = match opts.sample_rate {
            88200 => 1,
            176400 => 2,
            192000 => 3,
            8000 => 4,
            16000 => 5,
            22050 => 6,
            24000 => 7,
            32000 => 8,
            44100 => 9,
            48000 => 10,
            96000 => 11,
            _ => 0,
        };
        bw.write_bits(sr_code, 4);
        let ch_code: u64 = if ch == 2 {
            match opts.stereo_mode {
                StereoMode::Independent => 1,
                StereoMode::LeftSide => 8,
                StereoMode::MidSide => 10,
            }
        } else {
            (ch - 1) as u64
        };
        bw.write_bits(ch_code, 4);
        // Explicit sample-size code per RFC 9639 Table 14 (required by claxon).
        let ss_code: u64 = match bps {
            8 => 1,
            12 => 2,
            16 => 4,
            20 => 5,
            24 => 6,
            32 => 7,
            _ => 0,
        };
        bw.write_bits(ss_code, 3);
        bw.write_bits(0, 1); // reserved bit

        bw.push_utf8_uint(frame_start as u64);
        bw.write_bits((cur_bs - 1) as u64, 16);

        let hdr_crc = crc8_flac(&bw.out);
        bw.out.push(hdr_crc);

        // Deinterleave and optionally apply stereo decorrelation.
        let mut ch_data: Vec<Vec<i64>> = (0..ch).map(|_| Vec::with_capacity(cur_bs)).collect();
        for f in frame_start..frame_start + cur_bs {
            let base = f * ch;
            for c in 0..ch {
                ch_data[c].push(interleaved[base + c] as i64);
            }
        }
        if ch == 2 {
            match opts.stereo_mode {
                StereoMode::Independent => {}
                StereoMode::LeftSide => {
                    for i in 0..cur_bs {
                        let l = ch_data[0][i];
                        let r = ch_data[1][i];
                        ch_data[1][i] = l - r;
                    }
                }
                StereoMode::MidSide => {
                    for i in 0..cur_bs {
                        let l = ch_data[0][i];
                        let r = ch_data[1][i];
                        ch_data[0][i] = (l + r) >> 1;
                        ch_data[1][i] = l - r;
                    }
                }
            }
        }

        // Write verbatim subframes (with optional `wasted_bits_per_sample`).
        for (c, samples) in ch_data.iter().enumerate() {
            let is_side = ch == 2
                && c == 1
                && matches!(opts.stereo_mode, StereoMode::LeftSide | StereoMode::MidSide);
            let sub_bps = bps + if is_side { 1 } else { 0 };

            // Determine actual wasted bits only if all samples in this subframe share trailing zeros.
            let mut wasted = opts.wasted_bits.min(sub_bps.saturating_sub(2));
            if wasted > 0 {
                let mask = (1i64 << wasted) - 1;
                if samples.iter().any(|&s| (s & mask) != 0) {
                    wasted = 0;
                }
            }
            let eff_bps = sub_bps - wasted;

            let all_same = samples.first().is_some_and(|&f0| samples.iter().all(|&x| x == f0));
            bw.write_bits(0, 1); // subframe pad bit
            if all_same {
                bw.write_bits(0, 6); // SUBFRAME_CONSTANT
            } else {
                bw.write_bits(1, 6); // SUBFRAME_VERBATIM
            }
            if wasted > 0 {
                bw.write_bits(1, 1);
                bw.write_bits(0, wasted - 1);
                bw.write_bits(1, 1);
            } else {
                bw.write_bits(0, 1);
            }

            if all_same {
                bw.write_signed_bits(samples[0] >> wasted, eff_bps);
            } else {
                for &s in samples {
                    bw.write_signed_bits(s >> wasted, eff_bps);
                }
            }
        }

        bw.align_zero();
        let frame_crc = crc16_flac(&bw.out);
        bw.out.push((frame_crc >> 8) as u8);
        bw.out.push((frame_crc & 0xFF) as u8);
        out.extend_from_slice(&bw.out);

        frame_start += cur_bs;
    }

    out
}

/// Converts normalized `[-1.0, 1.0]` f64 samples into signed integer PCM at `bits`.
pub fn quantize_f64_to_i32(samples: &[f64], bits: u32) -> Vec<i32> {
    let max_pos = ((1i64 << (bits - 1)) - 1) as f64;
    let min_neg = -(1i64 << (bits - 1)) as f64;
    let scale = (1u64 << (bits - 1)) as f64;
    samples
        .iter()
        .map(|&x| (x * scale).round_ties_even().clamp(min_neg, max_pos) as i32)
        .collect()
}

/// Encodes normalized `[-1.0, 1.0]` interleaved f64 samples directly into a FLAC stream.
pub fn encode_flac_f64(interleaved: &[f64], opts: &FlacEncodeOptions) -> Vec<u8> {
    let ints = quantize_f64_to_i32(interleaved, opts.bits_per_sample);
    encode_flac_i32(&ints, opts)
}

// ─── Signal Generators for Forensic Scenarios ────────────────────────────────

/// Rich wideband stereo program (clean CD/Hi-Res reference with stereo width & dynamics).
pub fn gen_clean_stereo_program(sr: u32, seconds: f64, seed: u64) -> Vec<f64> {
    let n = ((sr as f64) * seconds).round() as usize;
    let mut rng = DeterministicRng::new(seed);
    let mut out = Vec::with_capacity(n * 2);
    let sr_f = sr as f64;
    for i in 0..n {
        let t = (i as f64) / sr_f;
        // Dynamic envelope so DR is realistic (~10-12 dB)
        let env = 0.45 + 0.35 * (2.0 * PI * 0.7 * t).sin() + 0.15 * (2.0 * PI * 2.1 * t).cos();
        let base_l = 0.20 * (2.0 * PI * 220.0 * t).sin()
            + 0.12 * (2.0 * PI * 1320.0 * t).sin()
            + 0.06 * (2.0 * PI * 6400.0 * t).sin();
        let base_r = 0.20 * (2.0 * PI * 220.0 * t + 0.6).sin()
            + 0.12 * (2.0 * PI * 1760.0 * t).sin()
            + 0.06 * (2.0 * PI * 7800.0 * t).sin();
        let n_l = 0.045 * rng.next_normal();
        let n_r = 0.045 * rng.next_normal();
        let l = (env * (base_l + n_l)).clamp(-0.92, 0.92);
        let r = (env * (base_r + n_r)).clamp(-0.92, 0.92);
        out.push(l);
        out.push(r);
    }
    out
}

/// Applies a sharp windowed-sinc brickwall low-pass FIR to mono/stereo interleaved f64 audio.
pub fn lowpass_brickwall_interleaved(
    samples: &[f64],
    channels: usize,
    sr: u32,
    cutoff_hz: f64,
    half_taps: usize,
) -> Vec<f64> {
    let n_taps = 2 * half_taps + 1;
    let fc = cutoff_hz / (sr as f64);
    let mut h = vec![0.0_f64; n_taps];
    let mut sum = 0.0_f64;
    for i in 0..n_taps {
        let k = (i as f64) - (half_taps as f64);
        let sinc = if k == 0.0 {
            1.0
        } else {
            let x = 2.0 * PI * fc * k;
            x.sin() / x
        };
        // Blackman window for >74 dB stopband attenuation
        let w = 0.42
            - 0.50 * (2.0 * PI * (i as f64) / ((n_taps - 1) as f64)).cos()
            + 0.08 * (4.0 * PI * (i as f64) / ((n_taps - 1) as f64)).cos();
        let v = 2.0 * fc * sinc * w;
        h[i] = v;
        sum += v;
    }
    for v in &mut h {
        *v /= sum;
    }

    let n_frames = samples.len() / channels;
    let mut out = vec![0.0_f64; samples.len()];
    for c in 0..channels {
        for i in 0..n_frames {
            let mut acc = 0.0_f64;
            for t in 0..n_taps {
                let src = (i as isize) + (t as isize) - (half_taps as isize);
                if src >= 0 && (src as usize) < n_frames {
                    acc += samples[(src as usize) * channels + c] * h[t];
                }
            }
            out[i * channels + c] = acc;
        }
    }
    out
}

/// Generates a minimal valid 1-pixel PNG (for embedded FLAC `METADATA_BLOCK_PICTURE` tests).
pub fn minimal_valid_png_bytes() -> Vec<u8> {
    let rgb = [180u8, 80, 210];
    flac_verifier_core::report_png::encode_png_rgb(1, 1, &rgb).expect("encode 1x1 png")
}

/// Generates stereo pink noise via Paul Kellet's 7-stage filter (`1/f` PSD).
pub fn gen_pink_noise_stereo(sr: u32, seconds: f64, amplitude: f64, seed: u64) -> Vec<f64> {
    let n = ((sr as f64) * seconds).round() as usize;
    let mut rng = DeterministicRng::new(seed);
    let mut out = Vec::with_capacity(n * 2);
    let mut st = [[0.0_f64; 7]; 2];
    for _ in 0..n {
        for ch in 0..2 {
            let w = rng.next_normal();
            let b = &mut st[ch];
            b[0] = 0.99886 * b[0] + w * 0.0555179;
            b[1] = 0.99332 * b[1] + w * 0.0750759;
            b[2] = 0.96900 * b[2] + w * 0.1538520;
            b[3] = 0.86650 * b[3] + w * 0.3104856;
            b[4] = 0.55000 * b[4] + w * 0.5329522;
            b[5] = -0.7616 * b[5] - w * 0.0168980;
            let pink = b[0] + b[1] + b[2] + b[3] + b[4] + b[5] + b[6] + w * 0.5362;
            b[6] = w * 0.115926;
            out.push((pink * amplitude * 0.11).clamp(-0.95, 0.95));
        }
    }
    out
}

/// Generates a solo acoustic-like program with smooth natural HF decay (low centroid).
pub fn gen_acoustic_smooth_decay(sr: u32, seconds: f64, seed: u64) -> Vec<f64> {
    let n = ((sr as f64) * seconds).round() as usize;
    let mut rng = DeterministicRng::new(seed);
    let sr_f = sr as f64;
    let mut lp_l = 0.0_f64;
    let mut lp_r = 0.0_f64;
    // Gentle 1-pole rolloff around ~2.8 kHz
    let alpha = 1.0 - (-2.0 * PI * 2800.0 / sr_f).exp();
    let mut out = Vec::with_capacity(n * 2);
    for i in 0..n {
        let t = (i as f64) / sr_f;
        let note_env = (0.35 + 0.55 * (PI * (t * 0.5).fract()).sin()).powf(1.4);
        let tonal_l = 0.35 * (2.0 * PI * 261.63 * t).sin()
            + 0.18 * (2.0 * PI * 523.25 * t).sin()
            + 0.08 * (2.0 * PI * 784.88 * t).sin()
            + 0.03 * (2.0 * PI * 1318.5 * t).sin();
        let tonal_r = 0.34 * (2.0 * PI * 261.63 * t + 0.4).sin()
            + 0.17 * (2.0 * PI * 523.25 * t + 0.25).sin()
            + 0.08 * (2.0 * PI * 784.88 * t + 0.6).sin()
            + 0.03 * (2.0 * PI * 1318.5 * t + 0.1).sin();
        lp_l += alpha * (rng.next_normal() * 0.008 - lp_l);
        lp_r += alpha * (rng.next_normal() * 0.008 - lp_r);
        let floor_l = rng.next_normal() * 1.5e-5;
        let floor_r = rng.next_normal() * 1.5e-5;
        out.push((note_env * (tonal_l + lp_l) + floor_l).clamp(-0.92, 0.92));
        out.push((note_env * (tonal_r + lp_r) + floor_r).clamp(-0.92, 0.92));
    }
    out
}

/// Generates a synthetic 24-bit / 88.2 kHz or 96 kHz DSD/SACD transfer with rising
/// ultrasonic delta-sigma noise shaping above 24 kHz (6th-order modulator).
pub fn gen_dsd_noise_shaped_stereo(sr: u32, seconds: f64, seed: u64) -> Vec<f64> {
    let n = ((sr as f64) * seconds).round() as usize;
    let mut rng = DeterministicRng::new(seed);
    let base = gen_clean_stereo_program(sr, seconds, seed ^ 0x55AA);
    // Low-pass musical program at ~21 kHz, then add 6th-order high-pass delta-sigma noise
    // (`(1 - z^-1)^6`, matching real 5th-7th-order SACD modulators with >14 dB rise over 24-40 kHz).
    let music = lowpass_brickwall_interleaved(&base, 2, sr, 20500.0, 48);
    let mut out = Vec::with_capacity(n * 2);
    let mut h_l = [0.0_f64; 6];
    let mut h_r = [0.0_f64; 6];
    for i in 0..n {
        let mut nl = rng.next_normal();
        let mut nr = rng.next_normal();
        for k in 0..6 {
            let next_l = nl - h_l[k];
            h_l[k] = nl;
            nl = next_l;
            let next_r = nr - h_r[k];
            h_r[k] = nr;
            nr = next_r;
        }
        let shaped_l = nl * 0.00022;
        let shaped_r = nr * 0.00022;
        out.push((music[2 * i] + shaped_l).clamp(-0.95, 0.95));
        out.push((music[2 * i + 1] + shaped_r).clamp(-0.95, 0.95));
    }
    out
}

/// Generates a 24-bit stereo track containing a loud first block (`FRAMES_BY_BLOCK` = 262,144
/// frames) followed by a full quiet block (`RMS` in `[-92, -40] dBFS`) whose floor is either
/// high-pass noise-shaped 16-bit dither (`shaped = true`) or a flat 24-bit analog floor.
pub fn gen_quiet_24bit_floor_stereo(sr: u32, seconds: f64, shaped: bool, seed: u64) -> Vec<f64> {
    let n = ((sr as f64) * seconds).round() as usize;
    let mut rng = DeterministicRng::new(seed);
    let sr_f = sr as f64;
    let mut out = Vec::with_capacity(n * 2);
    let mut prev1_l = 0.0_f64;
    let mut prev1_r = 0.0_f64;
    let mut prev2_l = 0.0_f64;
    let mut prev2_r = 0.0_f64;
    // Block 0 (262,144 frames = ~5.94 s at 44.1 kHz) is loud; block 1 onward is quiet.
    let loud_end = 262_144usize.min(n / 2);
    for i in 0..n {
        let t = (i as f64) / sr_f;
        let (ml, mr) = if i < loud_end {
            let e = 0.55 * (2.0 * PI * 440.0 * t).sin() + 0.15 * rng.next_normal();
            let e2 = 0.55 * (2.0 * PI * 660.0 * t).sin() + 0.15 * rng.next_normal();
            (e, e2)
        } else {
            // Very quiet passage (~-78 dBFS musical residual so block RMS sits cleanly in [-92, -40] dBFS)
            let q = 0.00012 * (2.0 * PI * 330.0 * t).sin();
            (q, q * 0.9)
        };
        let (fl, fr) = if shaped {
            // 2nd-order high-pass noise-shaped 16-bit dither (flatness > 0.93, slope > 8 dB, HF floor ~-78 dBFS)
            let wl = rng.next_normal() * 1.4e-4;
            let wr = rng.next_normal() * 1.4e-4;
            let d1l = wl - prev1_l;
            prev1_l = wl;
            let d2l = d1l - prev2_l;
            prev2_l = d1l;

            let d1r = wr - prev1_r;
            prev1_r = wr;
            let d2r = d1r - prev2_r;
            prev2_r = d1r;
            (d2l, d2r)
        } else {
            // Flat genuine 24-bit analog floor (~-108 dBFS, zero HF rise)
            (rng.next_normal() * 4.0e-6, rng.next_normal() * 4.0e-6)
        };
        out.push((ml + fl).clamp(-0.95, 0.95));
        out.push((mr + fr).clamp(-0.95, 0.95));
    }
    out
}

/// Generates 16-bit audio with an exact gain factor applied inside a 24-bit container
/// (producing a 24-bit quantization comb with median lattice step > 100 integers).
pub fn gen_24bit_gain_comb_i32(sr: u32, seconds: f64, gain: f64, seed: u64) -> Vec<i32> {
    let base = gen_clean_stereo_program(sr, seconds, seed);
    let q16 = quantize_f64_to_i32(&base, 16);
    q16.into_iter()
        .map(|s| ((s as f64) * 256.0 * gain).round_ties_even().clamp(-8_388_608.0, 8_388_607.0) as i32)
        .collect()
}

/// Generates stereo 16-bit audio with either mastering limiter plateaus (runs >= 6 samples)
/// or isolated 1-sample Gibbs-style full-scale clips.
pub fn gen_clipping_stereo_i32(sr: u32, seconds: f64, mastering_plateaus: bool, seed: u64) -> Vec<i32> {
    let base = gen_clean_stereo_program(sr, seconds, seed);
    let mut ints = quantize_f64_to_i32(&base, 16);
    let n_frames = ints.len() / 2;
    if mastering_plateaus {
        // Inject 18 flat 8-sample full-scale plateaus across both channels
        for k in 0..18 {
            let start = (k + 1) * (n_frames / 20);
            for j in 0..8 {
                if start + j < n_frames {
                    ints[(start + j) * 2] = 32767;
                    ints[(start + j) * 2 + 1] = -32768;
                }
            }
        }
    } else {
        // Inject 24 isolated 1-sample full-scale overshoots separated by >= 500 samples
        for k in 0..24 {
            let pos = (k + 1) * (n_frames / 26);
            if pos < n_frames {
                ints[pos * 2] = if k % 2 == 0 { 32767 } else { -32768 };
            }
        }
    }
    ints
}

/// Generates a 48 kHz stereo signal embedding an EnCodec-like 1,200 Hz harmonic comb
/// (harmonics 9..=19, i.e., 10.8 kHz to 22.8 kHz in 1,200 Hz steps).
pub fn gen_encodec_48k_comb_1200_stereo(seconds: f64, seed: u64) -> Vec<f64> {
    let sr = 48000u32;
    let mut sig = gen_clean_stereo_program(sr, seconds, seed);
    let n_frames = sig.len() / 2;
    let sr_f = sr as f64;
    for i in 0..n_frames {
        let t = (i as f64) / sr_f;
        let mut comb = 0.0_f64;
        for h in 9..=19 {
            let freq = 1200.0 * (h as f64);
            comb += 0.025 * (2.0 * PI * freq * t + (h as f64) * 0.37).sin();
        }
        sig[2 * i] = (sig[2 * i] + comb).clamp(-0.95, 0.95);
        sig[2 * i + 1] = (sig[2 * i + 1] + comb).clamp(-0.95, 0.95);
    }
    sig
}

/// Generates a 5.1 (6-channel) stream where L/R are near-silent and Center (ch 2) holds
/// the full wideband stereo-equivalent program.
pub fn gen_multichannel_51_active_center(sr: u32, seconds: f64, seed: u64) -> Vec<f64> {
    let stereo = gen_clean_stereo_program(sr, seconds, seed);
    let n_frames = stereo.len() / 2;
    let mut out = vec![0.0_f64; n_frames * 6];
    for i in 0..n_frames {
        out[i * 6] = 1e-6; // L almost silent
        out[i * 6 + 1] = -1e-6; // R almost silent
        out[i * 6 + 2] = stereo[2 * i]; // Center active
        out[i * 6 + 3] = 0.05 * (2.0 * PI * 60.0 * (i as f64) / (sr as f64)).sin(); // LFE
        out[i * 6 + 4] = stereo[2 * i + 1] * 0.5; // Ls
        out[i * 6 + 5] = stereo[2 * i + 1] * 0.5; // Rs
    }
    out
}

/// Corrupts bytes deep inside the audio frames of an encoded FLAC stream (breaking CRC-16).
pub fn corrupt_flac_mid_frame(mut flac_bytes: Vec<u8>) -> Vec<u8> {
    if flac_bytes.len() > 256 {
        let mid = flac_bytes.len() / 2;
        for b in &mut flac_bytes[mid..mid + 32] {
            *b ^= 0xA5;
        }
    }
    flac_bytes
}
