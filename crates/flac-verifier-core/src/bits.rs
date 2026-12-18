// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 FLAC VERIFIER Contributors
//! Phase 1 forensic bit-integrity, clipping, dynamic range, AccurateRip, and
//! Vector 4 native 24/32-bit integer lattice accumulators.
//!
//! Direct port of `_motor_bits.py` and the non-spectral portions of
//! `motor_flac._BlockAnalysis`, operating directly on native signed `i32`
//! interleaved PCM slabs or planar per-channel slices in a single streaming pass.

#![allow(clippy::needless_range_loop)]

#[cfg(any(target_arch = "x86", target_arch = "x86_64", target_arch = "aarch64"))]
use std::sync::OnceLock;

use md5::{Digest, Md5};

use crate::flac_io::hex_lower;
use crate::model::{
    AccurateRipReport, BitDepthReport, ClipReport, ClipStats, ForensicBitsReport, LsbStatus,
    Md5Report, Md5Status,
};

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
#[inline]
pub(crate) fn cpu_has_avx2() -> bool {
    static FLAG: OnceLock<bool> = OnceLock::new();
    *FLAG.get_or_init(|| std::arch::is_x86_feature_detected!("avx2"))
}

#[cfg(target_arch = "aarch64")]
#[inline]
pub(crate) fn cpu_has_neon() -> bool {
    static FLAG: OnceLock<bool> = OnceLock::new();
    *FLAG.get_or_init(|| std::arch::is_aarch64_feature_detected!("neon"))
}

/// Computes `max(|s| as u32)` over a single `i32` slice via runtime SIMD + scalar fallback.
pub fn peak_abs_i32(samples: &[i32]) -> u32 {
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    {
        if cpu_has_avx2() && samples.len() >= 16 {
            // SAFETY: runtime-checked `avx2`; reads strictly within `samples`.
            return unsafe { peak_abs_i32_avx2(samples) };
        }
    }
    #[cfg(target_arch = "aarch64")]
    {
        if cpu_has_neon() && samples.len() >= 16 {
            // SAFETY: runtime-checked `neon`; reads strictly within `samples`.
            return unsafe { peak_abs_i32_neon(samples) };
        }
    }
    #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
    {
        if samples.len() >= 16 {
            return peak_abs_i32_wasm128(samples);
        }
    }
    peak_abs_i32_scalar(samples)
}

/// Computes `max(|s| as u32)` across planar channel slices `[..n_frames]`.
pub fn peak_abs_planar(channels: &[&[i32]], n_frames: usize) -> u32 {
    let mut mx: u32 = 0;
    for &ch in channels {
        let len = n_frames.min(ch.len());
        let p = peak_abs_i32(&ch[..len]);
        if p > mx {
            mx = p;
        }
    }
    mx
}

#[inline]
fn peak_abs_i32_scalar(samples: &[i32]) -> u32 {
    let mut mx0 = 0u32;
    let mut mx1 = 0u32;
    let mut mx2 = 0u32;
    let mut mx3 = 0u32;
    let (chunks, remainder) = samples.as_chunks::<4>();
    for c in chunks {
        mx0 = mx0.max(c[0].unsigned_abs());
        mx1 = mx1.max(c[1].unsigned_abs());
        mx2 = mx2.max(c[2].unsigned_abs());
        mx3 = mx3.max(c[3].unsigned_abs());
    }
    let mut mx = mx0.max(mx1).max(mx2.max(mx3));
    for &s in remainder {
        mx = mx.max(s.unsigned_abs());
    }
    mx
}

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
#[target_feature(enable = "avx2")]
unsafe fn peak_abs_i32_avx2(samples: &[i32]) -> u32 {
    #[cfg(target_arch = "x86")]
    use std::arch::x86::*;
    #[cfg(target_arch = "x86_64")]
    use std::arch::x86_64::*;

    let n = samples.len();
    let ptr = samples.as_ptr();
    let mut acc0 = _mm256_setzero_si256();
    let mut acc1 = _mm256_setzero_si256();
    let mut i = 0usize;
    while i + 16 <= n {
        let a0 = _mm256_abs_epi32(_mm256_loadu_si256(ptr.add(i) as *const __m256i));
        let a1 = _mm256_abs_epi32(_mm256_loadu_si256(ptr.add(i + 8) as *const __m256i));
        acc0 = _mm256_max_epu32(acc0, a0);
        acc1 = _mm256_max_epu32(acc1, a1);
        i += 16;
    }
    while i + 8 <= n {
        let a0 = _mm256_abs_epi32(_mm256_loadu_si256(ptr.add(i) as *const __m256i));
        acc0 = _mm256_max_epu32(acc0, a0);
        i += 8;
    }
    acc0 = _mm256_max_epu32(acc0, acc1);
    let hi128 = _mm256_extracti128_si256::<1>(acc0);
    let lo128 = _mm256_castsi256_si128(acc0);
    let mut m128 = _mm_max_epu32(lo128, hi128);
    let shuf1 = _mm_shuffle_epi32::<0x4E>(m128);
    m128 = _mm_max_epu32(m128, shuf1);
    let shuf2 = _mm_shuffle_epi32::<0xB1>(m128);
    m128 = _mm_max_epu32(m128, shuf2);
    let mut mx = _mm_cvtsi128_si32(m128) as u32;
    for &s in &samples[i..] {
        mx = mx.max(s.unsigned_abs());
    }
    mx
}

#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "neon")]
unsafe fn peak_abs_i32_neon(samples: &[i32]) -> u32 {
    use std::arch::aarch64::*;
    let n = samples.len();
    let ptr = samples.as_ptr();
    let mut acc = vdupq_n_u32(0);
    let mut i = 0usize;
    while i + 8 <= n {
        let a0 = vreinterpretq_u32_s32(vabsq_s32(vld1q_s32(ptr.add(i))));
        let a1 = vreinterpretq_u32_s32(vabsq_s32(vld1q_s32(ptr.add(i + 4))));
        acc = vmaxq_u32(acc, vmaxq_u32(a0, a1));
        i += 8;
    }
    while i + 4 <= n {
        let a0 = vreinterpretq_u32_s32(vabsq_s32(vld1q_s32(ptr.add(i))));
        acc = vmaxq_u32(acc, a0);
        i += 4;
    }
    let mut mx = vmaxvq_u32(acc);
    for &s in &samples[i..] {
        mx = mx.max(s.unsigned_abs());
    }
    mx
}

#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
fn peak_abs_i32_wasm128(samples: &[i32]) -> u32 {
    use core::arch::wasm32::*;
    let n = samples.len();
    let ptr = samples.as_ptr();
    let mut acc = u32x4_splat(0);
    let mut i = 0usize;
    while i + 4 <= n {
        // SAFETY: `i + 4 <= n`.
        let v = unsafe { v128_load(ptr.add(i) as *const v128) };
        let a = i32x4_abs(v);
        acc = u32x4_max(acc, a);
        i += 4;
    }
    let mut mx = u32x4_extract_lane::<0>(acc)
        .max(u32x4_extract_lane::<1>(acc))
        .max(u32x4_extract_lane::<2>(acc).max(u32x4_extract_lane::<3>(acc)));
    for &s in &samples[i..] {
        mx = mx.max(s.unsigned_abs());
    }
    mx
}

#[inline]
fn block_or_abs_i32(samples: &[i32]) -> u32 {
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    {
        if cpu_has_avx2() && samples.len() >= 16 {
            // SAFETY: runtime-checked `avx2`; reads strictly within `samples`.
            return unsafe { block_or_abs_i32_avx2(samples) };
        }
    }
    #[cfg(target_arch = "aarch64")]
    {
        if cpu_has_neon() && samples.len() >= 8 {
            // SAFETY: runtime-checked `neon`; reads strictly within `samples`.
            return unsafe { block_or_abs_i32_neon(samples) };
        }
    }
    #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
    {
        if samples.len() >= 8 {
            return block_or_abs_i32_wasm128(samples);
        }
    }
    block_or_abs_i32_scalar(samples)
}

#[inline]
fn block_or_abs_i32_scalar(samples: &[i32]) -> u32 {
    let mut acc = 0u32;
    for &s in samples {
        acc |= s.unsigned_abs();
    }
    acc
}

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
#[target_feature(enable = "avx2")]
unsafe fn block_or_abs_i32_avx2(samples: &[i32]) -> u32 {
    #[cfg(target_arch = "x86")]
    use std::arch::x86::*;
    #[cfg(target_arch = "x86_64")]
    use std::arch::x86_64::*;

    let n = samples.len();
    let ptr = samples.as_ptr();
    let mut acc0 = _mm256_setzero_si256();
    let mut acc1 = _mm256_setzero_si256();
    let mut i = 0usize;
    while i + 16 <= n {
        let a0 = _mm256_abs_epi32(_mm256_loadu_si256(ptr.add(i) as *const __m256i));
        let a1 = _mm256_abs_epi32(_mm256_loadu_si256(ptr.add(i + 8) as *const __m256i));
        acc0 = _mm256_or_si256(acc0, a0);
        acc1 = _mm256_or_si256(acc1, a1);
        i += 16;
    }
    acc0 = _mm256_or_si256(acc0, acc1);
    let hi128 = _mm256_extracti128_si256::<1>(acc0);
    let lo128 = _mm256_castsi256_si128(acc0);
    let mut m128 = _mm_or_si128(lo128, hi128);
    m128 = _mm_or_si128(m128, _mm_shuffle_epi32::<0x4E>(m128));
    m128 = _mm_or_si128(m128, _mm_shuffle_epi32::<0xB1>(m128));
    let mut acc = _mm_cvtsi128_si32(m128) as u32;
    acc |= block_or_abs_i32_scalar(&samples[i..]);
    acc
}

#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "neon")]
unsafe fn block_or_abs_i32_neon(samples: &[i32]) -> u32 {
    use std::arch::aarch64::*;
    let n = samples.len();
    let ptr = samples.as_ptr();
    let mut acc = vdupq_n_u32(0);
    let mut i = 0usize;
    while i + 4 <= n {
        let a = vreinterpretq_u32_s32(vabsq_s32(vld1q_s32(ptr.add(i))));
        acc = vorrq_u32(acc, a);
        i += 4;
    }
    let mut arr = [0u32; 4];
    vst1q_u32(arr.as_mut_ptr(), acc);
    let mut res = arr[0] | arr[1] | arr[2] | arr[3];
    res |= block_or_abs_i32_scalar(&samples[i..]);
    res
}

#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
fn block_or_abs_i32_wasm128(samples: &[i32]) -> u32 {
    use core::arch::wasm32::*;
    let n = samples.len();
    let ptr = samples.as_ptr();
    let mut acc = u32x4_splat(0);
    let mut i = 0usize;
    while i + 4 <= n {
        // SAFETY: `i + 4 <= n`.
        let a = i32x4_abs(unsafe { v128_load(ptr.add(i) as *const v128) });
        acc = v128_or(acc, a);
        i += 4;
    }
    let mut res = u32x4_extract_lane::<0>(acc)
        | u32x4_extract_lane::<1>(acc)
        | u32x4_extract_lane::<2>(acc)
        | u32x4_extract_lane::<3>(acc);
    res |= block_or_abs_i32_scalar(&samples[i..]);
    res
}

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
    if !val.is_finite() {
        return val;
    }
    if ndigits > 308 {
        return if val == 0.0 { 0.0 } else { val };
    }
    let factor = 10.0_f64.powi(ndigits as i32);
    let scaled = val * factor;
    if !scaled.is_finite() {
        return val;
    }
    let rounded = scaled.round_ties_even() / factor;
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
        if samples.is_empty() {
            return;
        }
        if width == 4 && cfg!(target_endian = "little") {
            // SAFETY: `i32` has no padding bytes and on little-endian targets its
            // in-memory representation is identical to 4-byte LE PCM.
            let bytes = unsafe {
                std::slice::from_raw_parts(samples.as_ptr() as *const u8, samples.len() * 4)
            };
            hasher.update(bytes);
            return;
        }
        // L1-cache-resident packing buffer (4,096 samples = 4..16 KiB) avoids
        // multi-MB heap scratch allocation and keeps MD5 input hot in L1 cache.
        const CHUNK_SAMPLES: usize = 4096;
        let mut buf = [0u8; CHUNK_SAMPLES * 4 + 16];
        match width {
            1 => {
                for chunk in samples.chunks(CHUNK_SAMPLES) {
                    pack_i32_to_le8(chunk, &mut buf[..chunk.len()]);
                    hasher.update(&buf[..chunk.len()]);
                }
            }
            2 => {
                for chunk in samples.chunks(CHUNK_SAMPLES) {
                    let out_len = chunk.len() * 2;
                    pack_i32_to_le16(chunk, &mut buf[..out_len + 16]);
                    hasher.update(&buf[..out_len]);
                }
            }
            3 => {
                for chunk in samples.chunks(CHUNK_SAMPLES) {
                    let out_len = chunk.len() * 3;
                    pack_i32_to_le24(chunk, &mut buf[..out_len + 16]);
                    hasher.update(&buf[..out_len]);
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

    /// Packs planar per-channel `i32` slices in exact interleaved `[ch0[i], ch1[i], ...]`
    /// little-endian PCM byte order into the MD5 hasher without intermediate slab copies.
    pub fn update_planar(&mut self, channels: &[&[i32]], n_frames: usize) {
        let (Some(hasher), Some(width)) = (self.hasher.as_mut(), self.width) else {
            return;
        };
        let n_ch = channels.len();
        if n_frames == 0 || n_ch == 0 {
            return;
        }
        for &ch in channels {
            assert!(ch.len() >= n_frames, "Md5Accumulator::update_planar channel shorter than n_frames");
        }

        if n_ch == 1 {
            self.add_interleaved_i32(&channels[0][..n_frames]);
            return;
        }

        const CHUNK_FRAMES: usize = 4096;
        if n_ch == 2 {
            let l_all = &channels[0][..n_frames];
            let r_all = &channels[1][..n_frames];
            let mut buf = [0u8; CHUNK_FRAMES * 8 + 32];
            match width {
                1 => {
                    let mut off = 0usize;
                    while off < n_frames {
                        let take = (n_frames - off).min(CHUNK_FRAMES);
                        let out_len = take * 2;
                        pack_stereo_i32_to_le8(
                            &l_all[off..off + take],
                            &r_all[off..off + take],
                            &mut buf[..out_len + 16],
                        );
                        hasher.update(&buf[..out_len]);
                        off += take;
                    }
                }
                2 => {
                    let mut off = 0usize;
                    while off < n_frames {
                        let take = (n_frames - off).min(CHUNK_FRAMES);
                        let out_len = take * 4;
                        pack_stereo_i32_to_le16(
                            &l_all[off..off + take],
                            &r_all[off..off + take],
                            &mut buf[..out_len + 16],
                        );
                        hasher.update(&buf[..out_len]);
                        off += take;
                    }
                }
                3 => {
                    let mut off = 0usize;
                    while off < n_frames {
                        let take = (n_frames - off).min(CHUNK_FRAMES);
                        let out_len = take * 6;
                        pack_stereo_i32_to_le24(
                            &l_all[off..off + take],
                            &r_all[off..off + take],
                            &mut buf[..out_len + 16],
                        );
                        hasher.update(&buf[..out_len]);
                        off += take;
                    }
                }
                4 => {
                    let mut off = 0usize;
                    while off < n_frames {
                        let take = (n_frames - off).min(CHUNK_FRAMES);
                        let out_len = take * 8;
                        pack_stereo_i32_to_le32(
                            &l_all[off..off + take],
                            &r_all[off..off + take],
                            &mut buf[..out_len + 32],
                        );
                        hasher.update(&buf[..out_len]);
                        off += take;
                    }
                }
                _ => unreachable!(),
            }
            return;
        }

        // General multi-channel (>2 channels): pack in L1-resident frame chunks.
        let chunk_frames = (16384 / (n_ch * width)).max(1);
        let mut buf = vec![0u8; chunk_frames * n_ch * width];
        let mut off = 0usize;
        while off < n_frames {
            let take = (n_frames - off).min(chunk_frames);
            let mut pos = 0usize;
            match width {
                1 => {
                    for i in off..off + take {
                        for ch in channels {
                            buf[pos] = (ch[i] as i8) as u8;
                            pos += 1;
                        }
                    }
                }
                2 => {
                    for i in off..off + take {
                        for ch in channels {
                            let b = (ch[i] as i16).to_le_bytes();
                            buf[pos] = b[0];
                            buf[pos + 1] = b[1];
                            pos += 2;
                        }
                    }
                }
                3 => {
                    for i in off..off + take {
                        for ch in channels {
                            let b = ch[i].to_le_bytes();
                            buf[pos] = b[0];
                            buf[pos + 1] = b[1];
                            buf[pos + 2] = b[2];
                            pos += 3;
                        }
                    }
                }
                4 => {
                    for i in off..off + take {
                        for ch in channels {
                            let b = ch[i].to_le_bytes();
                            buf[pos..pos + 4].copy_from_slice(&b);
                            pos += 4;
                        }
                    }
                }
                _ => unreachable!(),
            }
            hasher.update(&buf[..pos]);
            off += take;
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

// ─── SIMD LITTLE-ENDIAN PCM PACKING HELPERS ──────────────────────────────────

#[inline]
fn pack_i32_to_le8(src: &[i32], dst: &mut [u8]) {
    for (d, &s) in dst[..src.len()].iter_mut().zip(src.iter()) {
        *d = (s as i8) as u8;
    }
}

#[inline]
fn pack_stereo_i32_to_le8(l: &[i32], r: &[i32], dst: &mut [u8]) {
    let n = l.len();
    for i in 0..n {
        dst[i * 2] = (l[i] as i8) as u8;
        dst[i * 2 + 1] = (r[i] as i8) as u8;
    }
}

#[inline]
fn pack_i32_to_le16(src: &[i32], dst: &mut [u8]) {
    assert!(dst.len() >= src.len() * 2 + 16);
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    {
        if cpu_has_avx2() && src.len() >= 16 {
            // SAFETY: runtime-checked `avx2`, `dst` slack verified above.
            unsafe {
                pack_i32_to_le16_avx2(src, dst);
            }
            return;
        }
    }
    #[cfg(target_arch = "aarch64")]
    {
        if cpu_has_neon() && src.len() >= 16 {
            // SAFETY: runtime-checked `neon`, `dst` slack verified above.
            unsafe {
                pack_i32_to_le16_neon(src, dst);
            }
            return;
        }
    }
    #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
    {
        if src.len() >= 16 {
            pack_i32_to_le16_wasm128(src, dst);
            return;
        }
    }
    pack_i32_to_le16_scalar(src, dst);
}

#[inline]
fn pack_i32_to_le16_scalar(src: &[i32], dst: &mut [u8]) {
    for (i, &s) in src.iter().enumerate() {
        let b = (s as i16).to_le_bytes();
        dst[i * 2] = b[0];
        dst[i * 2 + 1] = b[1];
    }
}

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
#[target_feature(enable = "avx2")]
unsafe fn pack_i32_to_le16_avx2(src: &[i32], dst: &mut [u8]) {
    #[cfg(target_arch = "x86")]
    use std::arch::x86::*;
    #[cfg(target_arch = "x86_64")]
    use std::arch::x86_64::*;

    let n = src.len();
    let sp = src.as_ptr();
    let dp = dst.as_mut_ptr();
    let shuf = _mm256_setr_epi8(
        0, 1, 4, 5, 8, 9, 12, 13, -1, -1, -1, -1, -1, -1, -1, -1,
        0, 1, 4, 5, 8, 9, 12, 13, -1, -1, -1, -1, -1, -1, -1, -1,
    );
    let mut i = 0usize;
    while i + 8 <= n {
        let v = _mm256_loadu_si256(sp.add(i) as *const __m256i);
        let p = _mm256_shuffle_epi8(v, shuf);
        let c = _mm256_permute4x64_epi64::<0x08>(p);
        _mm_storeu_si128(dp.add(i * 2) as *mut __m128i, _mm256_castsi256_si128(c));
        i += 8;
    }
    pack_i32_to_le16_scalar(&src[i..], &mut dst[i * 2..]);
}

#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "neon")]
unsafe fn pack_i32_to_le16_neon(src: &[i32], dst: &mut [u8]) {
    use std::arch::aarch64::*;
    let n = src.len();
    let sp = src.as_ptr();
    let dp = dst.as_mut_ptr();
    let mut i = 0usize;
    while i + 8 <= n {
        let a = vmovn_s32(vld1q_s32(sp.add(i)));
        let b = vmovn_s32(vld1q_s32(sp.add(i + 4)));
        vst1q_s16(dp.add(i * 2) as *mut i16, vcombine_s16(a, b));
        i += 8;
    }
    pack_i32_to_le16_scalar(&src[i..], &mut dst[i * 2..]);
}

#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
fn pack_i32_to_le16_wasm128(src: &[i32], dst: &mut [u8]) {
    use core::arch::wasm32::*;
    let n = src.len();
    let sp = src.as_ptr();
    let dp = dst.as_mut_ptr();
    let mut i = 0usize;
    while i + 8 <= n {
        // SAFETY: `i + 8 <= n`, `dst` has `n * 2 + 16` capacity.
        unsafe {
            let a = v128_load(sp.add(i) as *const v128);
            let b = v128_load(sp.add(i + 4) as *const v128);
            let packed = i16x8_shuffle::<0, 2, 4, 6, 8, 10, 12, 14>(a, b);
            v128_store(dp.add(i * 2) as *mut v128, packed);
        }
        i += 8;
    }
    pack_i32_to_le16_scalar(&src[i..], &mut dst[i * 2..]);
}

#[inline]
fn pack_i32_to_le24(src: &[i32], dst: &mut [u8]) {
    assert!(dst.len() >= src.len() * 3 + 16);
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    {
        if cpu_has_avx2() && src.len() >= 16 {
            // SAFETY: runtime-checked `avx2`, `dst` slack verified above.
            unsafe {
                pack_i32_to_le24_avx2(src, dst);
            }
            return;
        }
    }
    #[cfg(target_arch = "aarch64")]
    {
        if cpu_has_neon() && src.len() >= 16 {
            // SAFETY: runtime-checked `neon`, `dst` slack verified above.
            unsafe {
                pack_i32_to_le24_neon(src, dst);
            }
            return;
        }
    }
    #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
    {
        if src.len() >= 16 {
            pack_i32_to_le24_wasm128(src, dst);
            return;
        }
    }
    pack_i32_to_le24_scalar(src, dst);
}

#[inline]
fn pack_i32_to_le24_scalar(src: &[i32], dst: &mut [u8]) {
    for (i, &s) in src.iter().enumerate() {
        let b = s.to_le_bytes();
        dst[i * 3] = b[0];
        dst[i * 3 + 1] = b[1];
        dst[i * 3 + 2] = b[2];
    }
}

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
#[target_feature(enable = "avx2")]
unsafe fn pack_i32_to_le24_avx2(src: &[i32], dst: &mut [u8]) {
    #[cfg(target_arch = "x86")]
    use std::arch::x86::*;
    #[cfg(target_arch = "x86_64")]
    use std::arch::x86_64::*;

    let n = src.len();
    let sp = src.as_ptr();
    let dp = dst.as_mut_ptr();
    let mask = _mm256_setr_epi8(
        0, 1, 2, 4, 5, 6, 8, 9, 10, 12, 13, 14, -1, -1, -1, -1,
        0, 1, 2, 4, 5, 6, 8, 9, 10, 12, 13, 14, -1, -1, -1, -1,
    );
    let mut i = 0usize;
    while i + 8 <= n {
        let v = _mm256_loadu_si256(sp.add(i) as *const __m256i);
        let p = _mm256_shuffle_epi8(v, mask);
        let off = i * 3;
        _mm_storeu_si128(dp.add(off) as *mut __m128i, _mm256_castsi256_si128(p));
        _mm_storeu_si128(dp.add(off + 12) as *mut __m128i, _mm256_extracti128_si256::<1>(p));
        i += 8;
    }
    pack_i32_to_le24_scalar(&src[i..], &mut dst[i * 3..]);
}

#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "neon")]
unsafe fn pack_i32_to_le24_neon(src: &[i32], dst: &mut [u8]) {
    use std::arch::aarch64::*;
    let n = src.len();
    let sp = src.as_ptr();
    let dp = dst.as_mut_ptr();
    let mask_arr: [u8; 16] = [0, 1, 2, 4, 5, 6, 8, 9, 10, 12, 13, 14, 255, 255, 255, 255];
    let mask = vld1q_u8(mask_arr.as_ptr());
    let mut i = 0usize;
    while i + 4 <= n {
        let v = vreinterpretq_u8_s32(vld1q_s32(sp.add(i)));
        let p = vqtbl1q_u8(v, mask);
        vst1q_u8(dp.add(i * 3), p);
        i += 4;
    }
    pack_i32_to_le24_scalar(&src[i..], &mut dst[i * 3..]);
}

#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
fn pack_i32_to_le24_wasm128(src: &[i32], dst: &mut [u8]) {
    use core::arch::wasm32::*;
    let n = src.len();
    let sp = src.as_ptr();
    let dp = dst.as_mut_ptr();
    let mask = u8x16(0, 1, 2, 4, 5, 6, 8, 9, 10, 12, 13, 14, 255, 255, 255, 255);
    let mut i = 0usize;
    while i + 4 <= n {
        // SAFETY: `i + 4 <= n`, `dst` has `n * 3 + 16` capacity.
        unsafe {
            let v = v128_load(sp.add(i) as *const v128);
            let p = i8x16_swizzle(v, mask);
            v128_store(dp.add(i * 3) as *mut v128, p);
        }
        i += 4;
    }
    pack_i32_to_le24_scalar(&src[i..], &mut dst[i * 3..]);
}

#[inline]
fn pack_stereo_i32_to_le16(l: &[i32], r: &[i32], dst: &mut [u8]) {
    let n = l.len();
    assert!(r.len() >= n && dst.len() >= n * 4 + 16);
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    {
        if cpu_has_avx2() && n >= 16 {
            // SAFETY: runtime-checked `avx2`, slice lengths verified above.
            unsafe {
                pack_stereo_i32_to_le16_avx2(l, r, dst);
            }
            return;
        }
    }
    #[cfg(target_arch = "aarch64")]
    {
        if cpu_has_neon() && n >= 8 {
            // SAFETY: runtime-checked `neon`, slice lengths verified above.
            unsafe {
                pack_stereo_i32_to_le16_neon(l, r, dst);
            }
            return;
        }
    }
    #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
    {
        if n >= 8 {
            pack_stereo_i32_to_le16_wasm128(l, r, dst);
            return;
        }
    }
    pack_stereo_i32_to_le16_scalar(l, r, dst);
}

#[inline]
fn pack_stereo_i32_to_le16_scalar(l: &[i32], r: &[i32], dst: &mut [u8]) {
    for i in 0..l.len() {
        let lb = (l[i] as i16).to_le_bytes();
        let rb = (r[i] as i16).to_le_bytes();
        let off = i * 4;
        dst[off] = lb[0];
        dst[off + 1] = lb[1];
        dst[off + 2] = rb[0];
        dst[off + 3] = rb[1];
    }
}

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
#[target_feature(enable = "avx2")]
unsafe fn pack_stereo_i32_to_le16_avx2(l: &[i32], r: &[i32], dst: &mut [u8]) {
    #[cfg(target_arch = "x86")]
    use std::arch::x86::*;
    #[cfg(target_arch = "x86_64")]
    use std::arch::x86_64::*;

    let n = l.len();
    let lp = l.as_ptr();
    let rp = r.as_ptr();
    let dp = dst.as_mut_ptr();
    let mut i = 0usize;
    while i + 8 <= n {
        let lv = _mm256_loadu_si256(lp.add(i) as *const __m256i);
        let rv = _mm256_slli_epi32::<16>(_mm256_loadu_si256(rp.add(i) as *const __m256i));
        let packed = _mm256_blend_epi16::<0xAA>(lv, rv);
        _mm256_storeu_si256(dp.add(i * 4) as *mut __m256i, packed);
        i += 8;
    }
    pack_stereo_i32_to_le16_scalar(&l[i..], &r[i..], &mut dst[i * 4..]);
}

#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "neon")]
unsafe fn pack_stereo_i32_to_le16_neon(l: &[i32], r: &[i32], dst: &mut [u8]) {
    use std::arch::aarch64::*;
    let n = l.len();
    let lp = l.as_ptr();
    let rp = r.as_ptr();
    let dp = dst.as_mut_ptr();
    let mask = vdupq_n_u32(0xFFFF);
    let mut i = 0usize;
    while i + 4 <= n {
        let lv = vandq_u32(vreinterpretq_u32_s32(vld1q_s32(lp.add(i))), mask);
        let rv = vshlq_n_u32::<16>(vreinterpretq_u32_s32(vld1q_s32(rp.add(i))));
        vst1q_u32(dp.add(i * 4) as *mut u32, vorrq_u32(lv, rv));
        i += 4;
    }
    pack_stereo_i32_to_le16_scalar(&l[i..], &r[i..], &mut dst[i * 4..]);
}

#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
fn pack_stereo_i32_to_le16_wasm128(l: &[i32], r: &[i32], dst: &mut [u8]) {
    use core::arch::wasm32::*;
    let n = l.len();
    let lp = l.as_ptr();
    let rp = r.as_ptr();
    let dp = dst.as_mut_ptr();
    let mask = u32x4_splat(0xFFFF);
    let mut i = 0usize;
    while i + 4 <= n {
        // SAFETY: `i + 4 <= n`, `dst` has `n * 4 + 16` capacity.
        unsafe {
            let lv = v128_and(v128_load(lp.add(i) as *const v128), mask);
            let rv = i32x4_shl(v128_load(rp.add(i) as *const v128), 16);
            v128_store(dp.add(i * 4) as *mut v128, v128_or(lv, rv));
        }
        i += 4;
    }
    pack_stereo_i32_to_le16_scalar(&l[i..], &r[i..], &mut dst[i * 4..]);
}

#[inline]
fn pack_stereo_i32_to_le24(l: &[i32], r: &[i32], dst: &mut [u8]) {
    let n = l.len();
    assert!(r.len() >= n && dst.len() >= n * 6 + 16);
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    {
        if cpu_has_avx2() && n >= 16 {
            // SAFETY: runtime-checked `avx2`, slice lengths verified above.
            unsafe {
                pack_stereo_i32_to_le24_avx2(l, r, dst);
            }
            return;
        }
    }
    #[cfg(target_arch = "aarch64")]
    {
        if cpu_has_neon() && n >= 8 {
            // SAFETY: runtime-checked `neon`, slice lengths verified above.
            unsafe {
                pack_stereo_i32_to_le24_neon(l, r, dst);
            }
            return;
        }
    }
    #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
    {
        if n >= 8 {
            pack_stereo_i32_to_le24_wasm128(l, r, dst);
            return;
        }
    }
    pack_stereo_i32_to_le24_scalar(l, r, dst);
}

#[inline]
fn pack_stereo_i32_to_le24_scalar(l: &[i32], r: &[i32], dst: &mut [u8]) {
    for i in 0..l.len() {
        let lb = l[i].to_le_bytes();
        let rb = r[i].to_le_bytes();
        let off = i * 6;
        dst[off] = lb[0];
        dst[off + 1] = lb[1];
        dst[off + 2] = lb[2];
        dst[off + 3] = rb[0];
        dst[off + 4] = rb[1];
        dst[off + 5] = rb[2];
    }
}

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
#[target_feature(enable = "avx2")]
unsafe fn pack_stereo_i32_to_le24_avx2(l: &[i32], r: &[i32], dst: &mut [u8]) {
    #[cfg(target_arch = "x86")]
    use std::arch::x86::*;
    #[cfg(target_arch = "x86_64")]
    use std::arch::x86_64::*;

    let n = l.len();
    let lp = l.as_ptr();
    let rp = r.as_ptr();
    let dp = dst.as_mut_ptr();
    let mask = _mm256_setr_epi8(
        0, 1, 2, 4, 5, 6, 8, 9, 10, 12, 13, 14, -1, -1, -1, -1,
        0, 1, 2, 4, 5, 6, 8, 9, 10, 12, 13, 14, -1, -1, -1, -1,
    );
    let mut i = 0usize;
    while i + 8 <= n {
        let lv = _mm256_loadu_si256(lp.add(i) as *const __m256i);
        let rv = _mm256_loadu_si256(rp.add(i) as *const __m256i);
        let lo = _mm256_shuffle_epi8(_mm256_unpacklo_epi32(lv, rv), mask);
        let hi = _mm256_shuffle_epi8(_mm256_unpackhi_epi32(lv, rv), mask);
        let off = i * 6;
        _mm_storeu_si128(dp.add(off) as *mut __m128i, _mm256_castsi256_si128(lo));
        _mm_storeu_si128(dp.add(off + 12) as *mut __m128i, _mm256_castsi256_si128(hi));
        _mm_storeu_si128(dp.add(off + 24) as *mut __m128i, _mm256_extracti128_si256::<1>(lo));
        _mm_storeu_si128(dp.add(off + 36) as *mut __m128i, _mm256_extracti128_si256::<1>(hi));
        i += 8;
    }
    pack_stereo_i32_to_le24_scalar(&l[i..], &r[i..], &mut dst[i * 6..]);
}

#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "neon")]
unsafe fn pack_stereo_i32_to_le24_neon(l: &[i32], r: &[i32], dst: &mut [u8]) {
    use std::arch::aarch64::*;
    let n = l.len();
    let lp = l.as_ptr();
    let rp = r.as_ptr();
    let dp = dst.as_mut_ptr();
    let mask_arr: [u8; 16] = [0, 1, 2, 4, 5, 6, 8, 9, 10, 12, 13, 14, 255, 255, 255, 255];
    let mask = vld1q_u8(mask_arr.as_ptr());
    let mut i = 0usize;
    while i + 4 <= n {
        let lv = vld1q_s32(lp.add(i));
        let rv = vld1q_s32(rp.add(i));
        let lo = vreinterpretq_u8_s32(vzip1q_s32(lv, rv));
        let hi = vreinterpretq_u8_s32(vzip2q_s32(lv, rv));
        let off = i * 6;
        vst1q_u8(dp.add(off), vqtbl1q_u8(lo, mask));
        vst1q_u8(dp.add(off + 12), vqtbl1q_u8(hi, mask));
        i += 4;
    }
    pack_stereo_i32_to_le24_scalar(&l[i..], &r[i..], &mut dst[i * 6..]);
}

#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
fn pack_stereo_i32_to_le24_wasm128(l: &[i32], r: &[i32], dst: &mut [u8]) {
    use core::arch::wasm32::*;
    let n = l.len();
    let lp = l.as_ptr();
    let rp = r.as_ptr();
    let dp = dst.as_mut_ptr();
    let mask = u8x16(0, 1, 2, 4, 5, 6, 8, 9, 10, 12, 13, 14, 255, 255, 255, 255);
    let mut i = 0usize;
    while i + 4 <= n {
        // SAFETY: `i + 4 <= n`, `dst` has `n * 6 + 16` capacity.
        unsafe {
            let lv = v128_load(lp.add(i) as *const v128);
            let rv = v128_load(rp.add(i) as *const v128);
            let lo = i32x4_shuffle::<0, 4, 1, 5>(lv, rv);
            let hi = i32x4_shuffle::<2, 6, 3, 7>(lv, rv);
            let off = i * 6;
            v128_store(dp.add(off) as *mut v128, i8x16_swizzle(lo, mask));
            v128_store(dp.add(off + 12) as *mut v128, i8x16_swizzle(hi, mask));
        }
        i += 4;
    }
    pack_stereo_i32_to_le24_scalar(&l[i..], &r[i..], &mut dst[i * 6..]);
}

#[inline]
fn pack_stereo_i32_to_le32(l: &[i32], r: &[i32], dst: &mut [u8]) {
    let n = l.len();
    assert!(r.len() >= n && dst.len() >= n * 8 + 32);
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    {
        if cpu_has_avx2() && n >= 16 {
            // SAFETY: runtime-checked `avx2`, slice lengths verified above.
            unsafe {
                pack_stereo_i32_to_le32_avx2(l, r, dst);
            }
            return;
        }
    }
    #[cfg(target_arch = "aarch64")]
    {
        if cpu_has_neon() && n >= 8 {
            // SAFETY: runtime-checked `neon`, slice lengths verified above.
            unsafe {
                pack_stereo_i32_to_le32_neon(l, r, dst);
            }
            return;
        }
    }
    #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
    {
        if n >= 8 {
            pack_stereo_i32_to_le32_wasm128(l, r, dst);
            return;
        }
    }
    pack_stereo_i32_to_le32_scalar(l, r, dst);
}

#[inline]
fn pack_stereo_i32_to_le32_scalar(l: &[i32], r: &[i32], dst: &mut [u8]) {
    for i in 0..l.len() {
        let lb = l[i].to_le_bytes();
        let rb = r[i].to_le_bytes();
        let off = i * 8;
        dst[off..off + 4].copy_from_slice(&lb);
        dst[off + 4..off + 8].copy_from_slice(&rb);
    }
}

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
#[target_feature(enable = "avx2")]
unsafe fn pack_stereo_i32_to_le32_avx2(l: &[i32], r: &[i32], dst: &mut [u8]) {
    #[cfg(target_arch = "x86")]
    use std::arch::x86::*;
    #[cfg(target_arch = "x86_64")]
    use std::arch::x86_64::*;

    let n = l.len();
    let lp = l.as_ptr();
    let rp = r.as_ptr();
    let dp = dst.as_mut_ptr();
    let mut i = 0usize;
    while i + 8 <= n {
        let lv = _mm256_loadu_si256(lp.add(i) as *const __m256i);
        let rv = _mm256_loadu_si256(rp.add(i) as *const __m256i);
        let lo = _mm256_unpacklo_epi32(lv, rv);
        let hi = _mm256_unpackhi_epi32(lv, rv);
        let o0 = _mm256_permute2x128_si256::<0x20>(lo, hi);
        let o1 = _mm256_permute2x128_si256::<0x31>(lo, hi);
        let off = i * 8;
        _mm256_storeu_si256(dp.add(off) as *mut __m256i, o0);
        _mm256_storeu_si256(dp.add(off + 32) as *mut __m256i, o1);
        i += 8;
    }
    pack_stereo_i32_to_le32_scalar(&l[i..], &r[i..], &mut dst[i * 8..]);
}

#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "neon")]
unsafe fn pack_stereo_i32_to_le32_neon(l: &[i32], r: &[i32], dst: &mut [u8]) {
    use std::arch::aarch64::*;
    let n = l.len();
    let lp = l.as_ptr();
    let rp = r.as_ptr();
    let dp = dst.as_mut_ptr();
    let mut i = 0usize;
    while i + 4 <= n {
        let lv = vld1q_s32(lp.add(i));
        let rv = vld1q_s32(rp.add(i));
        let o0 = vzip1q_s32(lv, rv);
        let o1 = vzip2q_s32(lv, rv);
        let off = i * 8;
        vst1q_s32(dp.add(off) as *mut i32, o0);
        vst1q_s32(dp.add(off + 16) as *mut i32, o1);
        i += 4;
    }
    pack_stereo_i32_to_le32_scalar(&l[i..], &r[i..], &mut dst[i * 8..]);
}

#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
fn pack_stereo_i32_to_le32_wasm128(l: &[i32], r: &[i32], dst: &mut [u8]) {
    use core::arch::wasm32::*;
    let n = l.len();
    let lp = l.as_ptr();
    let rp = r.as_ptr();
    let dp = dst.as_mut_ptr();
    let mut i = 0usize;
    while i + 4 <= n {
        // SAFETY: `i + 4 <= n`, `dst` has `n * 8 + 32` capacity.
        unsafe {
            let lv = v128_load(lp.add(i) as *const v128);
            let rv = v128_load(rp.add(i) as *const v128);
            let o0 = i32x4_shuffle::<0, 4, 1, 5>(lv, rv);
            let o1 = i32x4_shuffle::<2, 6, 3, 7>(lv, rv);
            let off = i * 8;
            v128_store(dp.add(off) as *mut v128, o0);
            v128_store(dp.add(off + 16) as *mut v128, o1);
        }
        i += 4;
    }
    pack_stereo_i32_to_le32_scalar(&l[i..], &r[i..], &mut dst[i * 8..]);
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

    /// Accumulates AccurateRip v1/v2 checksums directly from planar stereo slices
    /// with bit-exact parity to `add_interleaved_i32`.
    pub fn update_planar(&mut self, channels: &[&[i32]], n_frames: usize) {
        if !self.applies || n_frames == 0 || channels.len() < 2 {
            return;
        }
        let left = &channels[0][..n_frames];
        let right = &channels[1][..n_frames];
        let mut idx = self.frames + 1;
        let mut v1 = self.v1;
        let mut v2 = self.v2;

        let head_rem = ACCURATERIP_FIRST_SKIP.saturating_sub(self.frames) as usize;
        let head_n = head_rem.min(n_frames);
        if head_n > 0 {
            let mut v1_h = self.v1_head;
            let mut v2_h = self.v2_head;
            for i in 0..head_n {
                let l = (left[i] as i16) as u16;
                let r = (right[i] as i16) as u16;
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

        if head_n < n_frames {
            let (d_v1, d_v2) = ar_accum_planar_body(&left[head_n..], &right[head_n..], idx);
            v1 = v1.wrapping_add(d_v1);
            v2 = v2.wrapping_add(d_v2);
        }

        self.v1 = v1;
        self.v2 = v2;
        self.frames += n_frames as u64;

        if n_frames >= ACCURATERIP_LAST_SKIP {
            let start = n_frames - ACCURATERIP_LAST_SKIP;
            for (dst, (&lv, &rv)) in self
                .tail
                .iter_mut()
                .zip(left[start..].iter().zip(right[start..].iter()))
            {
                let l = (lv as i16) as u16;
                let r = (rv as i16) as u16;
                *dst = (l as u32) | ((r as u32) << 16);
            }
            self.tail_pos = 0;
            self.tail_len = ACCURATERIP_LAST_SKIP;
        } else {
            for (&lv, &rv) in left.iter().zip(right.iter()) {
                let l = (lv as i16) as u16;
                let r = (rv as i16) as u16;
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

#[inline]
fn ar_accum_planar_body(left: &[i32], right: &[i32], start_idx: u64) -> (u32, u32) {
    let n = left.len().min(right.len());
    if start_idx.saturating_add(n as u64) <= (u32::MAX as u64) {
        #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
        {
            if cpu_has_avx2() && n >= 16 {
                // SAFETY: runtime-checked `avx2`, `n <= left.len().min(right.len())`,
                // and `start_idx + n <= u32::MAX`.
                return unsafe { ar_accum_planar_avx2(left, right, start_idx) };
            }
        }
        #[cfg(target_arch = "aarch64")]
        {
            if cpu_has_neon() && n >= 8 {
                // SAFETY: runtime-checked `neon`, `n <= left.len().min(right.len())`,
                // and `start_idx + n <= u32::MAX`.
                return unsafe { ar_accum_planar_neon(left, right, start_idx) };
            }
        }
        #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
        {
            if n >= 8 {
                return ar_accum_planar_wasm128(left, right, start_idx);
            }
        }
    }
    ar_accum_planar_scalar(left, right, start_idx)
}

#[inline]
fn ar_accum_planar_scalar(left: &[i32], right: &[i32], start_idx: u64) -> (u32, u32) {
    let n = left.len().min(right.len());
    let mut v1: u32 = 0;
    let mut v2: u32 = 0;
    for (i, (&lv, &rv)) in left[..n].iter().zip(right[..n].iter()).enumerate() {
        let idx = start_idx + (i as u64);
        let l = (lv as i16) as u16;
        let r = (rv as i16) as u16;
        let u: u32 = (l as u32) | ((r as u32) << 16);
        let prod = (u as u64).wrapping_mul(idx);
        let lo = prod as u32;
        let hi = (prod >> 32) as u32;
        v1 = v1.wrapping_add(lo);
        v2 = v2.wrapping_add(lo).wrapping_add(hi);
    }
    (v1, v2)
}

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
#[target_feature(enable = "avx2")]
unsafe fn ar_accum_planar_avx2(left: &[i32], right: &[i32], start_idx: u64) -> (u32, u32) {
    #[cfg(target_arch = "x86")]
    use std::arch::x86::*;
    #[cfg(target_arch = "x86_64")]
    use std::arch::x86_64::*;

    let n = left.len().min(right.len());
    let lp = left.as_ptr();
    let rp = right.as_ptr();

    let mut idx_even = _mm256_setr_epi64x(
        start_idx as i64,
        (start_idx + 2) as i64,
        (start_idx + 4) as i64,
        (start_idx + 6) as i64,
    );
    let mut idx_odd = _mm256_add_epi64(idx_even, _mm256_set1_epi64x(1));
    let step8 = _mm256_set1_epi64x(8);

    let mut lo_sum = _mm256_setzero_si256();
    let mut hi_sum = _mm256_setzero_si256();
    let mut i = 0usize;
    while i + 8 <= n {
        let lv = _mm256_loadu_si256(lp.add(i) as *const __m256i);
        let rv = _mm256_slli_epi32::<16>(_mm256_loadu_si256(rp.add(i) as *const __m256i));
        let u = _mm256_blend_epi16::<0xAA>(lv, rv);
        let u_odd = _mm256_srli_epi64::<32>(u);

        let pe = _mm256_mul_epu32(u, idx_even);
        let po = _mm256_mul_epu32(u_odd, idx_odd);

        lo_sum = _mm256_add_epi32(lo_sum, pe);
        lo_sum = _mm256_add_epi32(lo_sum, po);
        hi_sum = _mm256_add_epi32(hi_sum, _mm256_srli_epi64::<32>(pe));
        hi_sum = _mm256_add_epi32(hi_sum, _mm256_srli_epi64::<32>(po));

        idx_even = _mm256_add_epi64(idx_even, step8);
        idx_odd = _mm256_add_epi64(idx_odd, step8);
        i += 8;
    }

    let mut lo_arr = [0u32; 8];
    let mut hi_arr = [0u32; 8];
    _mm256_storeu_si256(lo_arr.as_mut_ptr() as *mut __m256i, lo_sum);
    _mm256_storeu_si256(hi_arr.as_mut_ptr() as *mut __m256i, hi_sum);
    let d_lo = lo_arr[0]
        .wrapping_add(lo_arr[2])
        .wrapping_add(lo_arr[4])
        .wrapping_add(lo_arr[6]);
    let d_hi = hi_arr[0]
        .wrapping_add(hi_arr[2])
        .wrapping_add(hi_arr[4])
        .wrapping_add(hi_arr[6]);
    let (t_v1, t_v2) = ar_accum_planar_scalar(&left[i..n], &right[i..n], start_idx + i as u64);
    (
        d_lo.wrapping_add(t_v1),
        d_lo.wrapping_add(d_hi).wrapping_add(t_v2),
    )
}

#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "neon")]
unsafe fn ar_accum_planar_neon(left: &[i32], right: &[i32], start_idx: u64) -> (u32, u32) {
    use std::arch::aarch64::*;

    let n = left.len().min(right.len());
    let lp = left.as_ptr();
    let rp = right.as_ptr();
    let mask = vdupq_n_u32(0xFFFF);

    let idx_init: [u32; 4] = [
        start_idx as u32,
        (start_idx + 1) as u32,
        (start_idx + 2) as u32,
        (start_idx + 3) as u32,
    ];
    let mut idx_v = vld1q_u32(idx_init.as_ptr());
    let step4 = vdupq_n_u32(4);

    let mut lo_sum = vdupq_n_u32(0);
    let mut hi_sum = vdupq_n_u32(0);
    let mut i = 0usize;
    while i + 4 <= n {
        let lv = vandq_u32(vreinterpretq_u32_s32(vld1q_s32(lp.add(i))), mask);
        let rv = vshlq_n_u32::<16>(vreinterpretq_u32_s32(vld1q_s32(rp.add(i))));
        let u = vorrq_u32(lv, rv);

        let p_lo = vmull_u32(vget_low_u32(u), vget_low_u32(idx_v));
        let p_hi = vmull_u32(vget_high_u32(u), vget_high_u32(idx_v));

        let prod_lo = vuzp1q_u32(vreinterpretq_u32_u64(p_lo), vreinterpretq_u32_u64(p_hi));
        let prod_hi = vuzp2q_u32(vreinterpretq_u32_u64(p_lo), vreinterpretq_u32_u64(p_hi));
        lo_sum = vaddq_u32(lo_sum, prod_lo);
        hi_sum = vaddq_u32(hi_sum, prod_hi);

        idx_v = vaddq_u32(idx_v, step4);
        i += 4;
    }

    let mut lo_arr = [0u32; 4];
    let mut hi_arr = [0u32; 4];
    vst1q_u32(lo_arr.as_mut_ptr(), lo_sum);
    vst1q_u32(hi_arr.as_mut_ptr(), hi_sum);
    let d_lo = lo_arr[0]
        .wrapping_add(lo_arr[1])
        .wrapping_add(lo_arr[2])
        .wrapping_add(lo_arr[3]);
    let d_hi = hi_arr[0]
        .wrapping_add(hi_arr[1])
        .wrapping_add(hi_arr[2])
        .wrapping_add(hi_arr[3]);
    let (t_v1, t_v2) = ar_accum_planar_scalar(&left[i..n], &right[i..n], start_idx + i as u64);
    (
        d_lo.wrapping_add(t_v1),
        d_lo.wrapping_add(d_hi).wrapping_add(t_v2),
    )
}

#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
fn ar_accum_planar_wasm128(left: &[i32], right: &[i32], start_idx: u64) -> (u32, u32) {
    use core::arch::wasm32::*;

    let n = left.len().min(right.len());
    let lp = left.as_ptr();
    let rp = right.as_ptr();
    let mask = u32x4_splat(0xFFFF);

    let mut idx_even = u64x2(start_idx, start_idx + 2);
    let mut idx_odd = u64x2(start_idx + 1, start_idx + 3);
    let step4 = u64x2_splat(4);

    let mut lo_sum = u32x4_splat(0);
    let mut hi_sum = u32x4_splat(0);
    let mut i = 0usize;
    while i + 4 <= n {
        // SAFETY: `i + 4 <= n`.
        unsafe {
            let lv = v128_and(v128_load(lp.add(i) as *const v128), mask);
            let rv = i32x4_shl(v128_load(rp.add(i) as *const v128), 16);
            let u = v128_or(lv, rv);
            let u_even = u32x4_shuffle::<0, 0, 2, 2>(u, u);
            let u_odd = u32x4_shuffle::<1, 1, 3, 3>(u, u);
            // `u64x2_extmul_low_u32x4` takes lanes 0,1 of u32x4; shuffle puts 0,2 in lanes 0,1:
            let ue = u32x4_shuffle::<0, 2, 0, 2>(u_even, u_even);
            let uo = u32x4_shuffle::<0, 2, 0, 2>(u_odd, u_odd);
            let ie = u32x4_shuffle::<0, 2, 0, 2>(idx_even, idx_even);
            let io = u32x4_shuffle::<0, 2, 0, 2>(idx_odd, idx_odd);
            let pe = u64x2_extmul_low_u32x4(ue, ie);
            let po = u64x2_extmul_low_u32x4(uo, io);

            lo_sum = i32x4_add(lo_sum, pe);
            lo_sum = i32x4_add(lo_sum, po);
            hi_sum = i32x4_add(hi_sum, u64x2_shr(pe, 32));
            hi_sum = i32x4_add(hi_sum, u64x2_shr(po, 32));
        }
        idx_even = u64x2_add(idx_even, step4);
        idx_odd = u64x2_add(idx_odd, step4);
        i += 4;
    }

    let d_lo = u32x4_extract_lane::<0>(lo_sum).wrapping_add(u32x4_extract_lane::<2>(lo_sum));
    let d_hi = u32x4_extract_lane::<0>(hi_sum).wrapping_add(u32x4_extract_lane::<2>(hi_sum));
    let (t_v1, t_v2) = ar_accum_planar_scalar(&left[i..n], &right[i..n], start_idx + i as u64);
    (
        d_lo.wrapping_add(t_v1),
        d_lo.wrapping_add(d_hi).wrapping_add(t_v2),
    )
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

    /// Accumulates clipping streaks directly from planar channel slices.
    pub fn update_planar(&mut self, channels: &[&[i32]], n_frames: usize, block_max_abs: i64) {
        if n_frames == 0 || channels.is_empty() {
            return;
        }
        let sub_threshold = if let Some(thr) = self.int_threshold {
            block_max_abs < thr
        } else {
            (block_max_abs as f64) * self.scale < 0.9999
        };
        if sub_threshold {
            self.flush_zeros();
            return;
        }

        let n_ch = self.channels.min(channels.len());
        for ch in 0..n_ch {
            let slice = &channels[ch][..n_frames];
            if n_ch > 1 {
                let ch_max = peak_abs_i32(slice) as i64;
                let ch_sub = if let Some(thr) = self.int_threshold {
                    ch_max < thr
                } else {
                    (ch_max as f64) * self.scale < 0.9999
                };
                if ch_sub {
                    let prev = self.open[ch];
                    if prev > 0 {
                        self.open[ch] = 0;
                        self.close_run(prev);
                    }
                    continue;
                }
            }
            let mut open = self.open[ch];
            if let Some(thr) = self.int_threshold {
                for &s in slice {
                    if (s as i64).abs() >= thr {
                        open += 1;
                    } else if open > 0 {
                        self.close_run(open);
                        open = 0;
                    }
                }
            } else {
                let scale = self.scale;
                for &s in slice {
                    if ((s as f64) * scale).abs() >= 0.9999 {
                        open += 1;
                    } else if open > 0 {
                        self.close_run(open);
                        open = 0;
                    }
                }
            }
            self.open[ch] = open;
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

const DR_EXACT_BLOCK_CAP: usize = 4096;
const DR_HIST_BINS: usize = 12_001;
const DR_HIST_MIN_DB: f64 = -120.0;

#[derive(Clone, Copy, Default)]
struct DrHistBin {
    count: u32,
    sum_rms: f64,
}

pub struct DrAccumulator {
    dr_block: usize,
    channels: usize,
    scale: f64,
    current_sum_sq: f64,
    current_count: usize,
    total_blocks: u64,
    valid_blocks: u64,
    block_sum_sqs: Vec<f64>,
    hist: Option<Vec<DrHistBin>>,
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
            total_blocks: 0,
            valid_blocks: 0,
            block_sum_sqs: Vec::new(),
            hist: None,
            dr_peak: 0.0,
        }
    }

    #[inline]
    fn hist_bin_index(rms: f64) -> usize {
        let db = 20.0 * rms.log10();
        let scaled = ((db - DR_HIST_MIN_DB) * 100.0).floor();
        if scaled <= 0.0 {
            0
        } else if scaled >= (DR_HIST_BINS - 1) as f64 {
            DR_HIST_BINS - 1
        } else {
            scaled as usize
        }
    }

    #[inline]
    fn insert_hist_rms(hist: &mut [DrHistBin], valid_blocks: &mut u64, rms: f64) {
        if rms > 1e-6 {
            let idx = Self::hist_bin_index(rms);
            let bin = &mut hist[idx];
            if bin.count < u32::MAX {
                bin.count += 1;
                bin.sum_rms += rms;
                *valid_blocks += 1;
            }
        }
    }

    fn push_completed_dr_block(&mut self) {
        let sum_sq = self.current_sum_sq;
        self.current_sum_sq = 0.0;
        self.current_count = 0;
        self.total_blocks += 1;

        let inv_block = 1.0 / (self.dr_block as f64);
        if let Some(ref mut hist) = self.hist {
            let rms = (sum_sq * inv_block).sqrt();
            Self::insert_hist_rms(hist, &mut self.valid_blocks, rms);
            return;
        }

        if self.block_sum_sqs.len() < DR_EXACT_BLOCK_CAP {
            self.block_sum_sqs.push(sum_sq);
            return;
        }

        // Spill the exact block buffer into a fixed 0.01 dB histogram over [-120.0, 0.0] dBFS
        // so memory stays strictly O(1) beyond DR_EXACT_BLOCK_CAP (~3.41 hours).
        let mut hist = vec![DrHistBin::default(); DR_HIST_BINS];
        let mut valid_blocks = 0u64;
        for &s in &self.block_sum_sqs {
            let rms = (s * inv_block).sqrt();
            Self::insert_hist_rms(&mut hist, &mut valid_blocks, rms);
        }
        self.block_sum_sqs = Vec::new();
        let rms = (sum_sq * inv_block).sqrt();
        Self::insert_hist_rms(&mut hist, &mut valid_blocks, rms);
        self.valid_blocks = valid_blocks;
        self.hist = Some(hist);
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
                        self.push_completed_dr_block();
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
                        self.push_completed_dr_block();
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
                        self.push_completed_dr_block();
                    }
                }
            }
        }
    }

    /// Accumulates 3-second DR RMS blocks directly from planar channel slices.
    pub fn update_planar(&mut self, channels: &[&[i32]], n_frames: usize) {
        if n_frames == 0 || channels.is_empty() || self.dr_block == 0 {
            return;
        }
        let n_ch = self.channels.min(channels.len());
        let dr_block = self.dr_block;

        match n_ch {
            2 => {
                let left = &channels[0][..n_frames];
                let right = &channels[1][..n_frames];
                let half_scale = 0.5 * self.scale;
                let half_scale_sq = half_scale * half_scale;
                let mut pos = 0usize;
                let mut max_abs_sum = 0.0_f64;
                while pos < n_frames {
                    let take = (dr_block - self.current_count).min(n_frames - pos);
                    let (sum_sq_raw, blk_max) =
                        dr_stereo_sum_sq_max(&left[pos..pos + take], &right[pos..pos + take]);
                    if blk_max > max_abs_sum {
                        max_abs_sum = blk_max;
                    }
                    self.current_sum_sq += sum_sq_raw * half_scale_sq;
                    self.current_count += take;
                    pos += take;
                    if self.current_count == dr_block {
                        self.push_completed_dr_block();
                    }
                }
                let blk_peak = max_abs_sum * half_scale;
                if blk_peak > self.dr_peak {
                    self.dr_peak = blk_peak;
                }
            }
            1 => {
                let mono = &channels[0][..n_frames];
                let scale = self.scale;
                let scale_sq = scale * scale;
                let mut pos = 0usize;
                let mut max_abs_s = 0.0_f64;
                while pos < n_frames {
                    let take = (dr_block - self.current_count).min(n_frames - pos);
                    let (sum_sq_raw, blk_max) = dr_mono_sum_sq_max(&mono[pos..pos + take]);
                    if blk_max > max_abs_s {
                        max_abs_s = blk_max;
                    }
                    self.current_sum_sq += sum_sq_raw * scale_sq;
                    self.current_count += take;
                    pos += take;
                    if self.current_count == dr_block {
                        self.push_completed_dr_block();
                    }
                }
                let blk_peak = max_abs_s * scale;
                if blk_peak > self.dr_peak {
                    self.dr_peak = blk_peak;
                }
            }
            _ => {
                let inv_ch_scale = self.scale / (n_ch as f64);
                let mut pos = 0usize;
                let mut sum_buf = [0i64; 64];
                while pos < n_frames {
                    let take = (dr_block - self.current_count).min(n_frames - pos);
                    let mut peak = self.dr_peak;
                    let mut sum_sq = self.current_sum_sq;
                    let mut sub = 0usize;
                    while sub < take {
                        let chunk = (take - sub).min(64);
                        let base = pos + sub;
                        for j in 0..chunk {
                            sum_buf[j] = channels[0][base + j] as i64;
                        }
                        for ch in 1..n_ch {
                            let c_slice = &channels[ch][base..base + chunk];
                            for j in 0..chunk {
                                sum_buf[j] += c_slice[j] as i64;
                            }
                        }
                        for j in 0..chunk {
                            let m = (sum_buf[j] as f64) * inv_ch_scale;
                            let am = m.abs();
                            if am > peak {
                                peak = am;
                            }
                            sum_sq += m * m;
                        }
                        sub += chunk;
                    }
                    self.dr_peak = peak;
                    self.current_sum_sq = sum_sq;
                    self.current_count += take;
                    pos += take;
                    if self.current_count == dr_block {
                        self.push_completed_dr_block();
                    }
                }
            }
        }
    }

    fn finalize_unrounded(&self) -> Option<f64> {
        if self.total_blocks < 2 || self.dr_peak <= 0.0 || self.dr_block == 0 {
            return None;
        }
        if let Some(ref hist) = self.hist {
            if self.valid_blocks == 0 {
                return None;
            }
            let k = (self.valid_blocks / 5).max(1);
            let mut taken = 0u64;
            let mut sum_top_rms = 0.0_f64;
            for bin in hist.iter().rev() {
                if bin.count == 0 {
                    continue;
                }
                let cnt = bin.count as u64;
                let take = (k - taken).min(cnt);
                if take == cnt {
                    sum_top_rms += bin.sum_rms;
                } else {
                    sum_top_rms += (take as f64) * (bin.sum_rms / (cnt as f64));
                }
                taken += take;
                if taken == k {
                    break;
                }
            }
            if taken == 0 {
                return None;
            }
            let rms_top = sum_top_rms / (taken as f64);
            return Some(20.0 * (self.dr_peak / (rms_top + 1e-30)).log10());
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
        Some(20.0 * (self.dr_peak / (rms_top + 1e-30)).log10())
    }

    pub fn finalize(&self) -> Option<f64> {
        self.finalize_unrounded().map(|dr| round_half_even(dr, 1))
    }
}

#[inline]
fn dr_stereo_sum_sq_max(left: &[i32], right: &[i32]) -> (f64, f64) {
    let n = left.len().min(right.len());
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    {
        if cpu_has_avx2() && n >= 16 {
            // SAFETY: runtime-checked `avx2`, `n <= left.len().min(right.len())`.
            return unsafe { dr_stereo_sum_sq_max_avx2(&left[..n], &right[..n]) };
        }
    }
    #[cfg(target_arch = "aarch64")]
    {
        if cpu_has_neon() && n >= 8 {
            // SAFETY: runtime-checked `neon`, `n <= left.len().min(right.len())`.
            return unsafe { dr_stereo_sum_sq_max_neon(&left[..n], &right[..n]) };
        }
    }
    #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
    {
        if n >= 8 {
            return dr_stereo_sum_sq_max_wasm128(&left[..n], &right[..n]);
        }
    }
    dr_stereo_sum_sq_max_scalar(&left[..n], &right[..n])
}

#[inline]
fn dr_stereo_sum_sq_max_scalar(left: &[i32], right: &[i32]) -> (f64, f64) {
    let mut sum_sq = 0.0_f64;
    let mut max_abs: i64 = 0;
    for (&l, &r) in left.iter().zip(right.iter()) {
        let s = (l as i64) + (r as i64);
        let a = s.abs();
        if a > max_abs {
            max_abs = a;
        }
        let sf = s as f64;
        sum_sq += sf * sf;
    }
    (sum_sq, max_abs as f64)
}

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
#[target_feature(enable = "avx2")]
unsafe fn dr_stereo_sum_sq_max_avx2(left: &[i32], right: &[i32]) -> (f64, f64) {
    #[cfg(target_arch = "x86")]
    use std::arch::x86::*;
    #[cfg(target_arch = "x86_64")]
    use std::arch::x86_64::*;

    let n = left.len().min(right.len());
    let lp = left.as_ptr();
    let rp = right.as_ptr();
    let abs_mask = _mm256_castsi256_pd(_mm256_set1_epi64x(0x7FFF_FFFF_FFFF_FFFF));
    let mut sum0 = _mm256_setzero_pd();
    let mut sum1 = _mm256_setzero_pd();
    let mut max_v = _mm256_setzero_pd();
    let mut i = 0usize;
    while i + 8 <= n {
        let lv0 = _mm_loadu_si128(lp.add(i) as *const __m128i);
        let rv0 = _mm_loadu_si128(rp.add(i) as *const __m128i);
        let lv1 = _mm_loadu_si128(lp.add(i + 4) as *const __m128i);
        let rv1 = _mm_loadu_si128(rp.add(i + 4) as *const __m128i);

        let s0 = _mm256_add_pd(_mm256_cvtepi32_pd(lv0), _mm256_cvtepi32_pd(rv0));
        let s1 = _mm256_add_pd(_mm256_cvtepi32_pd(lv1), _mm256_cvtepi32_pd(rv1));

        let a0 = _mm256_and_pd(s0, abs_mask);
        let a1 = _mm256_and_pd(s1, abs_mask);
        max_v = _mm256_max_pd(max_v, _mm256_max_pd(a0, a1));

        sum0 = _mm256_add_pd(sum0, _mm256_mul_pd(s0, s0));
        sum1 = _mm256_add_pd(sum1, _mm256_mul_pd(s1, s1));
        i += 8;
    }
    while i + 4 <= n {
        let lv0 = _mm_loadu_si128(lp.add(i) as *const __m128i);
        let rv0 = _mm_loadu_si128(rp.add(i) as *const __m128i);
        let s0 = _mm256_add_pd(_mm256_cvtepi32_pd(lv0), _mm256_cvtepi32_pd(rv0));
        max_v = _mm256_max_pd(max_v, _mm256_and_pd(s0, abs_mask));
        sum0 = _mm256_add_pd(sum0, _mm256_mul_pd(s0, s0));
        i += 4;
    }
    let mut sum_arr = [0.0_f64; 4];
    let mut max_arr = [0.0_f64; 4];
    _mm256_storeu_pd(sum_arr.as_mut_ptr(), _mm256_add_pd(sum0, sum1));
    _mm256_storeu_pd(max_arr.as_mut_ptr(), max_v);
    let mut sum_sq = (sum_arr[0] + sum_arr[1]) + (sum_arr[2] + sum_arr[3]);
    let mut mx = max_arr[0].max(max_arr[1]).max(max_arr[2].max(max_arr[3]));
    let (ts, tm) = dr_stereo_sum_sq_max_scalar(&left[i..n], &right[i..n]);
    sum_sq += ts;
    if tm > mx {
        mx = tm;
    }
    (sum_sq, mx)
}

#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "neon")]
unsafe fn dr_stereo_sum_sq_max_neon(left: &[i32], right: &[i32]) -> (f64, f64) {
    use std::arch::aarch64::*;
    let n = left.len().min(right.len());
    let lp = left.as_ptr();
    let rp = right.as_ptr();
    let mut sum0 = vdupq_n_f64(0.0);
    let mut sum1 = vdupq_n_f64(0.0);
    let mut max_v = vdupq_n_f64(0.0);
    let mut i = 0usize;
    while i + 4 <= n {
        let l4 = vld1q_s32(lp.add(i));
        let r4 = vld1q_s32(rp.add(i));
        let sl = vaddl_s32(vget_low_s32(l4), vget_low_s32(r4));
        let sh = vaddl_high_s32(l4, r4);
        let fl = vcvtq_f64_s64(sl);
        let fh = vcvtq_f64_s64(sh);
        max_v = vmaxq_f64(max_v, vmaxq_f64(vabsq_f64(fl), vabsq_f64(fh)));
        sum0 = vaddq_f64(sum0, vmulq_f64(fl, fl));
        sum1 = vaddq_f64(sum1, vmulq_f64(fh, fh));
        i += 4;
    }
    let sum_pair = vaddq_f64(sum0, sum1);
    let mut sum_sq = vgetq_lane_f64::<0>(sum_pair) + vgetq_lane_f64::<1>(sum_pair);
    let mut mx = vmaxvq_f64(max_v);
    let (ts, tm) = dr_stereo_sum_sq_max_scalar(&left[i..n], &right[i..n]);
    sum_sq += ts;
    if tm > mx {
        mx = tm;
    }
    (sum_sq, mx)
}

#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
fn dr_stereo_sum_sq_max_wasm128(left: &[i32], right: &[i32]) -> (f64, f64) {
    use core::arch::wasm32::*;
    let n = left.len().min(right.len());
    let lp = left.as_ptr();
    let rp = right.as_ptr();
    let mut sum0 = f64x2_splat(0.0);
    let mut sum1 = f64x2_splat(0.0);
    let mut max_v = f64x2_splat(0.0);
    let mut i = 0usize;
    while i + 4 <= n {
        // SAFETY: `i + 4 <= n`.
        unsafe {
            let l4 = v128_load(lp.add(i) as *const v128);
            let r4 = v128_load(rp.add(i) as *const v128);
            let l4_hi = i32x4_shuffle::<2, 3, 2, 3>(l4, l4);
            let r4_hi = i32x4_shuffle::<2, 3, 2, 3>(r4, r4);
            let sl = f64x2_add(f64x2_convert_low_i32x4(l4), f64x2_convert_low_i32x4(r4));
            let sh = f64x2_add(f64x2_convert_low_i32x4(l4_hi), f64x2_convert_low_i32x4(r4_hi));
            max_v = f64x2_max(max_v, f64x2_max(f64x2_abs(sl), f64x2_abs(sh)));
            sum0 = f64x2_add(sum0, f64x2_mul(sl, sl));
            sum1 = f64x2_add(sum1, f64x2_mul(sh, sh));
        }
        i += 4;
    }
    let sum_pair = f64x2_add(sum0, sum1);
    let mut sum_sq = f64x2_extract_lane::<0>(sum_pair) + f64x2_extract_lane::<1>(sum_pair);
    let mut mx = f64x2_extract_lane::<0>(max_v).max(f64x2_extract_lane::<1>(max_v));
    let (ts, tm) = dr_stereo_sum_sq_max_scalar(&left[i..n], &right[i..n]);
    sum_sq += ts;
    if tm > mx {
        mx = tm;
    }
    (sum_sq, mx)
}

#[inline]
fn dr_mono_sum_sq_max(mono: &[i32]) -> (f64, f64) {
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    {
        if cpu_has_avx2() && mono.len() >= 16 {
            // SAFETY: runtime-checked `avx2`, reads strictly within `mono`.
            return unsafe { dr_mono_sum_sq_max_avx2(mono) };
        }
    }
    #[cfg(target_arch = "aarch64")]
    {
        if cpu_has_neon() && mono.len() >= 8 {
            // SAFETY: runtime-checked `neon`, reads strictly within `mono`.
            return unsafe { dr_mono_sum_sq_max_neon(mono) };
        }
    }
    #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
    {
        if mono.len() >= 8 {
            return dr_mono_sum_sq_max_wasm128(mono);
        }
    }
    dr_mono_sum_sq_max_scalar(mono)
}

#[inline]
fn dr_mono_sum_sq_max_scalar(mono: &[i32]) -> (f64, f64) {
    let mut sum_sq = 0.0_f64;
    let mut max_abs: u32 = 0;
    for &s in mono {
        let a = s.unsigned_abs();
        if a > max_abs {
            max_abs = a;
        }
        let sf = s as f64;
        sum_sq += sf * sf;
    }
    (sum_sq, max_abs as f64)
}

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
#[target_feature(enable = "avx2")]
unsafe fn dr_mono_sum_sq_max_avx2(mono: &[i32]) -> (f64, f64) {
    #[cfg(target_arch = "x86")]
    use std::arch::x86::*;
    #[cfg(target_arch = "x86_64")]
    use std::arch::x86_64::*;

    let n = mono.len();
    let ptr = mono.as_ptr();
    let abs_mask = _mm256_castsi256_pd(_mm256_set1_epi64x(0x7FFF_FFFF_FFFF_FFFF));
    let mut sum0 = _mm256_setzero_pd();
    let mut sum1 = _mm256_setzero_pd();
    let mut max_v = _mm256_setzero_pd();
    let mut i = 0usize;
    while i + 8 <= n {
        let v0 = _mm256_cvtepi32_pd(_mm_loadu_si128(ptr.add(i) as *const __m128i));
        let v1 = _mm256_cvtepi32_pd(_mm_loadu_si128(ptr.add(i + 4) as *const __m128i));
        max_v = _mm256_max_pd(
            max_v,
            _mm256_max_pd(_mm256_and_pd(v0, abs_mask), _mm256_and_pd(v1, abs_mask)),
        );
        sum0 = _mm256_add_pd(sum0, _mm256_mul_pd(v0, v0));
        sum1 = _mm256_add_pd(sum1, _mm256_mul_pd(v1, v1));
        i += 8;
    }
    let mut sum_arr = [0.0_f64; 4];
    let mut max_arr = [0.0_f64; 4];
    _mm256_storeu_pd(sum_arr.as_mut_ptr(), _mm256_add_pd(sum0, sum1));
    _mm256_storeu_pd(max_arr.as_mut_ptr(), max_v);
    let mut sum_sq = (sum_arr[0] + sum_arr[1]) + (sum_arr[2] + sum_arr[3]);
    let mut mx = max_arr[0].max(max_arr[1]).max(max_arr[2].max(max_arr[3]));
    let (ts, tm) = dr_mono_sum_sq_max_scalar(&mono[i..]);
    sum_sq += ts;
    if tm > mx {
        mx = tm;
    }
    (sum_sq, mx)
}

#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "neon")]
unsafe fn dr_mono_sum_sq_max_neon(mono: &[i32]) -> (f64, f64) {
    use std::arch::aarch64::*;
    let n = mono.len();
    let ptr = mono.as_ptr();
    let mut sum0 = vdupq_n_f64(0.0);
    let mut sum1 = vdupq_n_f64(0.0);
    let mut max_v = vdupq_n_f64(0.0);
    let mut i = 0usize;
    while i + 4 <= n {
        let v4 = vld1q_s32(ptr.add(i));
        let fl = vcvtq_f64_s64(vmovl_s32(vget_low_s32(v4)));
        let fh = vcvtq_f64_s64(vmovl_high_s32(v4));
        max_v = vmaxq_f64(max_v, vmaxq_f64(vabsq_f64(fl), vabsq_f64(fh)));
        sum0 = vaddq_f64(sum0, vmulq_f64(fl, fl));
        sum1 = vaddq_f64(sum1, vmulq_f64(fh, fh));
        i += 4;
    }
    let sum_pair = vaddq_f64(sum0, sum1);
    let mut sum_sq = vgetq_lane_f64::<0>(sum_pair) + vgetq_lane_f64::<1>(sum_pair);
    let mut mx = vmaxvq_f64(max_v);
    let (ts, tm) = dr_mono_sum_sq_max_scalar(&mono[i..]);
    sum_sq += ts;
    if tm > mx {
        mx = tm;
    }
    (sum_sq, mx)
}

#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
fn dr_mono_sum_sq_max_wasm128(mono: &[i32]) -> (f64, f64) {
    use core::arch::wasm32::*;
    let n = mono.len();
    let ptr = mono.as_ptr();
    let mut sum0 = f64x2_splat(0.0);
    let mut sum1 = f64x2_splat(0.0);
    let mut max_v = f64x2_splat(0.0);
    let mut i = 0usize;
    while i + 4 <= n {
        // SAFETY: `i + 4 <= n`.
        unsafe {
            let v4 = v128_load(ptr.add(i) as *const v128);
            let v4_hi = i32x4_shuffle::<2, 3, 2, 3>(v4, v4);
            let fl = f64x2_convert_low_i32x4(v4);
            let fh = f64x2_convert_low_i32x4(v4_hi);
            max_v = f64x2_max(max_v, f64x2_max(f64x2_abs(fl), f64x2_abs(fh)));
            sum0 = f64x2_add(sum0, f64x2_mul(fl, fl));
            sum1 = f64x2_add(sum1, f64x2_mul(fh, fh));
        }
        i += 4;
    }
    let sum_pair = f64x2_add(sum0, sum1);
    let mut sum_sq = f64x2_extract_lane::<0>(sum_pair) + f64x2_extract_lane::<1>(sum_pair);
    let mut mx = f64x2_extract_lane::<0>(max_v).max(f64x2_extract_lane::<1>(max_v));
    let (ts, tm) = dr_mono_sum_sq_max_scalar(&mono[i..]);
    sum_sq += ts;
    if tm > mx {
        mx = tm;
    }
    (sum_sq, mx)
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

    /// Accumulates 24/32-bit LSB utilization directly from planar channel slices.
    pub fn update_planar(&mut self, channels: &[&[i32]], n_frames: usize, offset: u64) {
        if self.bits <= 16 || self.sampled_frames >= MAX_SAMPLES_BITS || n_frames == 0 || channels.is_empty() {
            return;
        }
        if !(offset / (FRAMES_BY_BLOCK as u64)).is_multiple_of(self.sampling_step) {
            return;
        }
        self.sampled_frames += n_frames as u64;

        if self.bits == 24 {
            for &ch in channels {
                bdi_24bit_slice(
                    &ch[..n_frames],
                    &mut self.n_active,
                    &mut self.n_grid16,
                    &mut self.counts_zeros,
                );
            }
        } else {
            let scale = self.scale;
            for &ch in channels {
                for &q in &ch[..n_frames] {
                    let s = (q as f64) * scale;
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

#[inline]
fn bdi_24bit_slice(
    samples: &[i32],
    n_active: &mut u64,
    n_grid16: &mut u64,
    counts_zeros: &mut [u64; 32],
) {
    bdi_24bit_slice_scalar(samples, n_active, n_grid16, counts_zeros);
}

#[inline]
fn bdi_24bit_slice_scalar(
    samples: &[i32],
    n_active: &mut u64,
    n_grid16: &mut u64,
    counts_zeros: &mut [u64; 32],
) {
    let mut act = *n_active;
    let mut grd = *n_grid16;
    for &q in samples {
        if q.unsigned_abs() >= 8389 {
            act += 1;
            if (q.wrapping_add(12) & 0xFF) <= 24 {
                grd += 1;
            }
            let tz = (q as u32).trailing_zeros() as usize;
            counts_zeros[tz] += 1;
        }
    }
    *n_active = act;
    *n_grid16 = grd;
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

    fn follow_dop_planar(&mut self, channels: &[&[i32]], n_frames: usize) {
        let n_ch = self.channels.min(channels.len());
        if n_frames == 0 || n_ch == 0 {
            return;
        }
        let mut prev = match self.dop_last.take() {
            Some(v) if v.len() == n_ch => v,
            _ => Vec::new(),
        };
        let has_prev = !prev.is_empty();
        if !has_prev {
            prev.resize(n_ch, 0);
        }
        let start_idx = if has_prev { 0 } else { 1 };
        let mut valid_add = 0u64;
        for ch in 0..n_ch {
            let slice = &channels[ch][..n_frames];
            let mut a = if has_prev {
                prev[ch]
            } else {
                ((slice[0] >> 16) & 0xFF) as u8
            };
            for &q in &slice[start_idx..] {
                let b = ((q >> 16) & 0xFF) as u8;
                if (a == 0x05 && b == 0xFA)
                    || (a == 0xFA && b == 0x05)
                    || (a == 0x06 && b == 0xF9)
                    || (a == 0xF9 && b == 0x06)
                {
                    valid_add += 1;
                }
                a = b;
            }
            prev[ch] = a;
        }
        self.dop_pairs += ((n_frames - start_idx) * n_ch) as u64;
        self.dop_valid += valid_add;
        self.dop_last = Some(prev);
    }

    /// Accumulates Vector 4 24/32-bit lattice occupancy and DoP 1.0 markers
    /// directly from planar channel slices with exact parity to `add_interleaved_i32`.
    pub fn update_planar(&mut self, channels: &[&[i32]], n_frames: usize) {
        if (self.bits != 24 && self.bits != 32) || n_frames == 0 || channels.is_empty() {
            return;
        }
        let n_ch = self.channels.min(channels.len());
        self.samples += (n_frames * n_ch) as u64;
        let low_span = (self.high_int - self.low_int) as u32;
        let low_base = self.low_int as u32;
        const GRID_MAX_U32: u32 = GRID_MAX as u32;

        if self.bits == 24 {
            if self.hi16_only {
                let mut block_or: u32 = 0;
                for &ch in &channels[..n_ch] {
                    block_or |= block_or_abs_i32(&ch[..n_frames]);
                }
                self.or_mask |= block_or;
                if (block_or & 0xFF) == 0 {
                    let hi16 = self.bitmap_hi16.as_mut().unwrap();
                    let mut samples_low = self.samples_low;
                    let mut samples_reb1 = self.samples_reb1;
                    let mut samples_reb2 = self.samples_reb2;
                    let mut samples_active = self.samples_active;
                    for &ch in &channels[..n_ch] {
                        for &q in &ch[..n_frames] {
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
                    for &ch in &channels[..n_ch] {
                        for &q in &ch[..n_frames] {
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
                for &ch in &channels[..n_ch] {
                    for &q in &ch[..n_frames] {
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
                for &ch in &channels[..n_ch] {
                    for &q in &ch[..n_frames] {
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
                }
                self.or_mask = block_or;
                self.samples_low = samples_low;
                self.samples_reb1 = samples_reb1;
                self.samples_reb2 = samples_reb2;
                self.samples_active = samples_active;
            }

            if self.sr >= 176_400 {
                self.follow_dop_planar(&channels[..n_ch], n_frames);
            }
        } else {
            if self.hi16_only {
                let mut block_or_q: u32 = 0;
                let mut block_or_abs: u32 = 0;
                for &ch in &channels[..n_ch] {
                    for &q in &ch[..n_frames] {
                        block_or_q |= q as u32;
                        let a = (q.unsigned_abs() >> 8).min(GRID_MAX_U32);
                        block_or_abs |= a;
                    }
                }
                self.or_mask |= block_or_q;
                if (block_or_abs & 0xFF) == 0 {
                    let hi16 = self.bitmap_hi16.as_mut().unwrap();
                    for &ch in &channels[..n_ch] {
                        for &q in &ch[..n_frames] {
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
                    }
                } else {
                    self.flush_hi16();
                    let bitmap = &mut self.bitmap_global;
                    for &ch in &channels[..n_ch] {
                        for &q in &ch[..n_frames] {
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
                }
            } else if self.samples_active >= 2048
                && self.samples_reb1 >= 2048
                && self.samples_reb2 >= 2048
            {
                let mut block_or_q = self.or_mask;
                let mut samples_low = self.samples_low;
                let bitmap = &mut self.bitmap_global;
                for &ch in &channels[..n_ch] {
                    for &q in &ch[..n_frames] {
                        block_or_q |= q as u32;
                        let a = (q.unsigned_abs() >> 8).min(GRID_MAX_U32);
                        if a != 0 {
                            bitmap.set(a as usize);
                        }
                        if a.wrapping_sub(low_base) <= low_span {
                            samples_low += 1;
                        }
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
                for &ch in &channels[..n_ch] {
                    for &q in &ch[..n_frames] {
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
            let raw_comb = windows.iter().any(|r| r.is_comb);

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

            // Native 17-19 bit integer grids (24-bit shifts of 7, 6, 5; or 32-bit shifts of 15, 14, 13)
            // exhibit an exact power-of-2 lattice spacing (128, 64, 32) with populated inner LSB8 bins.
            // Exempt only these exact power-of-2 grids from scaled-comb classification.
            let eff_tz = if self.bits == 32 {
                zeros.saturating_sub(8)
            } else {
                zeros
            };
            let is_native_bit_grid = value_or != 0 && (5..=7).contains(&eff_tz) && {
                let exact_step = (1u64 << eff_tz) as f64;
                (rep.p10 - exact_step).abs() <= 1.0 && rep.inner_ratio >= 0.05
            };
            comb = raw_comb && !is_native_bit_grid;

            if comb || is_native_bit_grid {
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

    fn gen_i32_pattern(len: usize, seed: u64) -> Vec<i32> {
        let mut x = seed ^ 0x9E37_79B9_7F4A_7C15;
        let mut out = Vec::with_capacity(len);
        for i in 0..len {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            let v = match i % 11 {
                0 => 0,
                1 => i32::MIN,
                2 => i32::MAX,
                3 => -1,
                _ => x as i32,
            };
            out.push(v);
        }
        out
    }

    #[test]
    fn simd_peak_and_or_abs_match_scalar_across_boundary_lengths_and_unaligned() {
        let raw = gen_i32_pattern(300, 1);
        for &len in &[0usize, 1, 3, 7, 8, 15, 17, 31, 63, 257] {
            for &offset in &[0usize, 1, 2, 3, 5] {
                let s = &raw[offset..offset + len];
                assert_eq!(
                    peak_abs_i32(s),
                    peak_abs_i32_scalar(s),
                    "peak_abs mismatch len={len} offset={offset}"
                );
                assert_eq!(
                    block_or_abs_i32(s),
                    block_or_abs_i32_scalar(s),
                    "block_or_abs mismatch len={len} offset={offset}"
                );
            }
        }
    }

    #[test]
    fn simd_md5_packers_and_planar_match_interleaved_bit_for_bit() {
        let stored = [0x11u8; 16];
        for &bits in &[8u32, 16, 24, 32] {
            for &n_ch in &[1usize, 2, 6, 8] {
                for &n_frames in &[0usize, 1, 3, 7, 8, 15, 17, 65, 513] {
                    // Add 3 leading slack elements so we test unaligned sub-slices cleanly.
                    let ch_vecs: Vec<Vec<i32>> = (0..n_ch)
                        .map(|c| gen_i32_pattern(n_frames + 3, 100 + c as u64 + bits as u64))
                        .collect();
                    let ch_slices: Vec<&[i32]> = ch_vecs
                        .iter()
                        .map(|v| &v[1..1 + n_frames])
                        .collect();

                    let mut interleaved = Vec::with_capacity(n_frames * n_ch);
                    for i in 0..n_frames {
                        for c in 0..n_ch {
                            interleaved.push(ch_slices[c][i]);
                        }
                    }

                    let mut acc_int = Md5Accumulator::new(bits, stored);
                    acc_int.add_interleaved_i32(&interleaved);

                    let mut acc_pln = Md5Accumulator::new(bits, stored);
                    acc_pln.update_planar(&ch_slices, n_frames);

                    // Also test split boundary chunks (1, 3, 7, 8, 15, 17...).
                    let mut acc_chunked = Md5Accumulator::new(bits, stored);
                    let mut pos = 0usize;
                    let splits = [1usize, 3, 7, 8, 15, 17, 64];
                    let mut si = 0usize;
                    while pos < n_frames {
                        let take = splits[si % splits.len()].min(n_frames - pos);
                        let sub: Vec<&[i32]> = ch_slices.iter().map(|s| &s[pos..pos + take]).collect();
                        acc_chunked.update_planar(&sub, take);
                        pos += take;
                        si += 1;
                    }

                    let r_int = acc_int.finalize();
                    let r_pln = acc_pln.finalize();
                    let r_chk = acc_chunked.finalize();
                    assert_eq!(
                        r_pln.calculated, r_int.calculated,
                        "MD5 planar mismatch bits={bits} ch={n_ch} n={n_frames}"
                    );
                    assert_eq!(
                        r_chk.calculated, r_int.calculated,
                        "MD5 chunked planar mismatch bits={bits} ch={n_ch} n={n_frames}"
                    );
                }
            }
        }
    }

    #[test]
    fn accuraterip_planar_matches_interleaved_and_scalar_across_boundaries() {
        for &n_frames in &[0usize, 1, 3, 7, 8, 15, 17, 2939, 2940, 2941, 6123] {
            let l_buf = gen_i32_pattern(n_frames + 5, 42);
            let r_buf = gen_i32_pattern(n_frames + 5, 99);
            let l = &l_buf[3..3 + n_frames];
            let r = &r_buf[1..1 + n_frames];

            // Direct kernel scalar vs SIMD parity across start_idx values
            for &start_idx in &[1u64, 2940, 100_000] {
                assert_eq!(
                    ar_accum_planar_body(l, r, start_idx),
                    ar_accum_planar_scalar(l, r, start_idx),
                    "ar_accum_planar_body mismatch n={n_frames} start_idx={start_idx}"
                );
            }

            let mut interleaved = Vec::with_capacity(n_frames * 2);
            for i in 0..n_frames {
                interleaved.push(l[i]);
                interleaved.push(r[i]);
            }

            let mut acc_int = AccurateRipAccumulator::new(16, 44_100, 2);
            acc_int.add_interleaved_i32(&interleaved);

            let mut acc_pln = AccurateRipAccumulator::new(16, 44_100, 2);
            let mut pos = 0usize;
            let splits = [0usize, 1, 3, 7, 8, 15, 17, 588, 1500];
            let mut si = 0usize;
            while pos < n_frames {
                let take = splits[si % splits.len()].min(n_frames - pos);
                acc_pln.update_planar(&[&l[pos..pos + take], &r[pos..pos + take]], take);
                pos += take;
                si += 1;
            }

            let r_int = acc_int.finalize();
            let r_pln = acc_pln.finalize();
            assert_eq!(r_pln.v1, r_int.v1, "v1 mismatch n={n_frames}");
            assert_eq!(r_pln.v2, r_int.v2, "v2 mismatch n={n_frames}");
            assert_eq!(r_pln.v1_first, r_int.v1_first, "v1_first mismatch n={n_frames}");
            assert_eq!(r_pln.v2_first, r_int.v2_first, "v2_first mismatch n={n_frames}");
            assert_eq!(r_pln.v1_last, r_int.v1_last, "v1_last mismatch n={n_frames}");
            assert_eq!(r_pln.v2_last, r_int.v2_last, "v2_last mismatch n={n_frames}");
            assert_eq!(r_pln.sector_aligned, r_int.sector_aligned);
        }
    }

    #[test]
    fn clipping_planar_matches_interleaved_for_1_2_6_8_channels_and_bit_depths() {
        for &bits in &[8u32, 16, 24, 32] {
            let peak_val: i32 = match bits {
                8 => 127,
                16 => 32767,
                24 => 8_388_607,
                _ => i32::MAX,
            };
            for &n_ch in &[1usize, 2, 6, 8] {
                let n_frames = 120;
                let mut ch_vecs = vec![vec![0i32; n_frames]; n_ch];
                for i in 0..n_frames {
                    // Alternating streaks across channels and chunk boundaries
                    if (10..=14).contains(&i) || i == 30 || (50..=52).contains(&i) {
                        ch_vecs[0][i] = peak_val;
                    }
                    if n_ch > 1 && (20..=23).contains(&i) {
                        ch_vecs[n_ch - 1][i] = -peak_val;
                    }
                }
                let mut acc_int = ClippingAccumulator::new(n_ch, bits);
                let mut acc_pln = ClippingAccumulator::new(n_ch, bits);

                let splits = [0usize, 1, 3, 7, 8, 15, 17, 12, 25, 32];
                let mut pos = 0usize;
                let mut si = 0usize;
                while pos < n_frames {
                    let take = splits[si % splits.len()].min(n_frames - pos);
                    let sub_slices: Vec<&[i32]> =
                        ch_vecs.iter().map(|v| &v[pos..pos + take]).collect();
                    let mut inter = Vec::with_capacity(take * n_ch);
                    for i in 0..take {
                        for c in 0..n_ch {
                            inter.push(sub_slices[c][i]);
                        }
                    }
                    let bm = peak_abs_planar(&sub_slices, take) as i64;
                    acc_int.add_interleaved_i32(&inter, bm);
                    acc_pln.update_planar(&sub_slices, take, bm);
                    pos += take;
                    si += 1;
                }

                let (rep_i, st_i) = acc_int.finalize();
                let (rep_p, st_p) = acc_pln.finalize();
                assert_eq!(rep_p.runs_clip, rep_i.runs_clip, "bits={bits} ch={n_ch}");
                assert_eq!(rep_p.has_clipping, rep_i.has_clipping);
                assert_eq!(st_p.events, st_i.events);
                assert_eq!(st_p.short_events, st_i.short_events);
                assert_eq!(st_p.clip_runs, st_i.clip_runs);
                assert_eq!(st_p.max_streak, st_i.max_streak);
                assert_eq!(st_p.total_samples, st_i.total_samples);
            }
        }
    }

    #[test]
    fn dr_planar_matches_interleaved_and_scalar_for_1_2_6_8_channels_and_bit_depths() {
        // Direct SIMD vs scalar kernel parity on unaligned boundary lengths
        let l_raw = gen_i32_pattern(300, 777);
        let r_raw = gen_i32_pattern(300, 888);
        for &len in &[0usize, 1, 3, 7, 8, 15, 17, 63, 257] {
            let l = &l_raw[1..1 + len];
            let r = &r_raw[2..2 + len];
            let (s_simd, m_simd) = dr_stereo_sum_sq_max(l, r);
            let (s_scal, m_scal) = dr_stereo_sum_sq_max_scalar(l, r);
            assert_eq!(m_simd, m_scal, "stereo max_abs mismatch len={len}");
            let rel = if s_scal > 0.0 {
                (s_simd - s_scal).abs() / s_scal
            } else {
                (s_simd - s_scal).abs()
            };
            assert!(rel < 1e-13, "stereo sum_sq rel={rel} len={len}");

            let (ms_simd, mm_simd) = dr_mono_sum_sq_max(l);
            let (ms_scal, mm_scal) = dr_mono_sum_sq_max_scalar(l);
            assert_eq!(mm_simd, mm_scal, "mono max_abs mismatch len={len}");
            let m_rel = if ms_scal > 0.0 {
                (ms_simd - ms_scal).abs() / ms_scal
            } else {
                (ms_simd - ms_scal).abs()
            };
            assert!(m_rel < 1e-13, "mono sum_sq rel={m_rel} len={len}");
        }

        // End-to-end DrAccumulator parity across 1/2/6/8 channels & 8/16/24/32-bit
        for &bits in &[8u32, 16, 24, 32] {
            let mask: i32 = match bits {
                8 => 0x7F,
                16 => 0x7FFF,
                24 => 0x7F_FFFF,
                _ => i32::MAX,
            };
            for &n_ch in &[1usize, 2, 6, 8] {
                let n_frames = 350;
                let ch_vecs: Vec<Vec<i32>> = (0..n_ch)
                    .map(|c| {
                        (0..n_frames)
                            .map(|i| {
                                let t = ((i as i64 * 131 + c as i64 * 37) % 1000) - 500;
                                ((t * (mask as i64)) / 600) as i32
                            })
                            .collect()
                    })
                    .collect();

                let mut acc_int = DrAccumulator::new(40, n_ch, bits); // 120 frames/block -> ~3 blocks
                let mut acc_pln = DrAccumulator::new(40, n_ch, bits);

                let splits = [1usize, 3, 7, 8, 15, 17, 100, 199];
                let mut pos = 0usize;
                let mut si = 0usize;
                while pos < n_frames {
                    let take = splits[si % splits.len()].min(n_frames - pos);
                    let sub_slices: Vec<&[i32]> =
                        ch_vecs.iter().map(|v| &v[pos..pos + take]).collect();
                    let mut inter = Vec::with_capacity(take * n_ch);
                    for i in 0..take {
                        for c in 0..n_ch {
                            inter.push(sub_slices[c][i]);
                        }
                    }
                    acc_int.add_interleaved_i32(&inter);
                    acc_pln.update_planar(&sub_slices, take);
                    pos += take;
                    si += 1;
                }
                assert_eq!(acc_pln.finalize(), acc_int.finalize(), "DR mismatch bits={bits} ch={n_ch}");
            }
        }
    }

    #[test]
    fn bdi_and_forensic_bits_planar_match_interleaved_bit_for_bit() {
        // 1. Direct bdi_24bit_slice scalar vs SIMD on unaligned boundary lengths
        let raw = gen_i32_pattern(300, 2424);
        for &len in &[0usize, 1, 3, 7, 8, 15, 17, 63, 257] {
            let s = &raw[2..2 + len];
            let (mut a1, mut g1, mut z1) = (0u64, 0u64, [0u64; 32]);
            let (mut a2, mut g2, mut z2) = (0u64, 0u64, [0u64; 32]);
            bdi_24bit_slice(s, &mut a1, &mut g1, &mut z1);
            bdi_24bit_slice_scalar(s, &mut a2, &mut g2, &mut z2);
            assert_eq!((a1, g1, z1), (a2, g2, z2), "bdi_24bit_slice mismatch len={len}");
        }

        // 2. Full StreamingBitDepthAccumulator + ForensicBitsAccumulator planar vs interleaved
        for &bits in &[24u32, 32] {
            for &n_ch in &[1usize, 2, 6, 8] {
                let n_frames = 2500;
                let ch_vecs: Vec<Vec<i32>> = (0..n_ch)
                    .map(|c| {
                        (0..n_frames)
                            .map(|i| {
                                let base = ((i as i32).wrapping_mul(97 + c as i32) & 0x3F_FFFF) - 0x20_0000;
                                if bits == 32 { base << 8 } else { base }
                            })
                            .collect()
                    })
                    .collect();

                let mut bdi_int = StreamingBitDepthAccumulator::new(bits, n_frames as u64);
                let mut bdi_pln = StreamingBitDepthAccumulator::new(bits, n_frames as u64);
                let mut fb_int = ForensicBitsAccumulator::new(bits, 176_400, n_ch);
                let mut fb_pln = ForensicBitsAccumulator::new(bits, 176_400, n_ch);

                let splits = [1usize, 3, 7, 8, 15, 17, 500, 1949];
                let mut pos = 0usize;
                let mut si = 0usize;
                while pos < n_frames {
                    let take = splits[si % splits.len()].min(n_frames - pos);
                    let sub_slices: Vec<&[i32]> =
                        ch_vecs.iter().map(|v| &v[pos..pos + take]).collect();
                    let mut inter = Vec::with_capacity(take * n_ch);
                    for i in 0..take {
                        for c in 0..n_ch {
                            inter.push(sub_slices[c][i]);
                        }
                    }
                    bdi_int.add_block_i32(&inter, take, 0);
                    bdi_pln.update_planar(&sub_slices, take, 0);
                    fb_int.add_interleaved_i32(&inter);
                    fb_pln.update_planar(&sub_slices, take);
                    pos += take;
                    si += 1;
                }

                let f_int = fb_int.finalize();
                let f_pln = fb_pln.finalize();
                assert_eq!(f_pln.is_padded_16_in_24, f_int.is_padded_16_in_24);
                assert_eq!(f_pln.trailing_zeros_lsb, f_int.trailing_zeros_lsb);
                assert_eq!(f_pln.lsb8_entropy_bits, f_int.lsb8_entropy_bits);
                assert_eq!(f_pln.lsb8_occupied_bins, f_int.lsb8_occupied_bins);
                assert_eq!(f_pln.lsb8_inner_occupancy, f_int.lsb8_inner_occupancy);
                assert_eq!(f_pln.low_passage_samples, f_int.low_passage_samples);
                assert_eq!(f_pln.median_lattice_step, f_int.median_lattice_step);
                assert_eq!(f_pln.is_24bit_scaled_comb, f_int.is_24bit_scaled_comb);
                assert_eq!(f_pln.is_dop_stream, f_int.is_dop_stream);
                assert_eq!(f_pln.dop_pairs_inspected, f_int.dop_pairs_inspected);
                assert_eq!(f_pln.dop_ratio, f_int.dop_ratio);

                let r_int = bdi_int.finalize(Some(f_int));
                let r_pln = bdi_pln.finalize(Some(f_pln));
                assert_eq!(r_pln.grid16_fraction_pct, r_int.grid16_fraction_pct);
                assert_eq!(r_pln.effective_resolution_bits, r_int.effective_resolution_bits);
                assert_eq!(r_pln.lsbs, r_int.lsbs);
            }
        }
    }

    #[test]
    fn forensic_bits_distinguishes_native_17_to_19_bit_grids_from_fractional_gain_combs() {
        // 1. Native integer bit grids 16..=20 in 24-bit container:
        //    - b = 16: zero-padded 16-in-24 (padded = true, comb = false)
        //    - b = 17..=19: exact 2^(24-b) integer grids (eff_tz in 5..=7, comb = false, dither = false)
        //    - b = 20: 2^4 = 16 grid (comb = false)
        for b in 16..=20u32 {
            let mut acc = ForensicBitsAccumulator::new(24, 48_000, 1);
            let samples: Vec<i32> = (1..=8192).map(|v| v << (24 - b)).collect();
            acc.add_interleaved_i32(&samples);
            let r = acc.finalize();
            assert_eq!(r.is_padded_16_in_24, Some(b == 16), "b={b}: {r:?}");
            assert_eq!(r.is_24bit_scaled_comb, Some(false), "b={b}: {r:?}");
            assert_eq!(r.is_16bit_dither_in_24, Some(false), "b={b}: {r:?}");
            assert_eq!(r.trailing_zeros_lsb, Some(24 - b), "b={b}: {r:?}");
            if (17..=19).contains(&b) {
                let expected_step = (1u64 << (24 - b)) as f64;
                assert_eq!(r.median_lattice_step, Some(expected_step), "b={b}: {r:?}");
            }
        }

        // 2. Native 17..=19-bit grids shifted into 32-bit container (q = k * 2^(32-b))
        for b in 17..=19u32 {
            let mut acc = ForensicBitsAccumulator::new(32, 48_000, 1);
            let samples: Vec<i32> = (1..=8192).map(|v| v << (32 - b)).collect();
            acc.add_interleaved_i32(&samples);
            let r = acc.finalize();
            assert_eq!(r.is_padded_16_in_24, Some(false), "32-bit b={b}: {r:?}");
            assert_eq!(r.is_24bit_scaled_comb, Some(false), "32-bit b={b}: {r:?}");
            assert_eq!(r.is_16bit_dither_in_24, Some(false), "32-bit b={b}: {r:?}");
            assert_eq!(r.trailing_zeros_lsb, Some(32 - b), "32-bit b={b}: {r:?}");
        }

        // Deterministic 16-bit stereo source (2 s at 48 kHz) for gain-comb and micro-dither checks
        let n_frames = 48_000 * 2;
        let mut q16 = Vec::with_capacity(n_frames * 2);
        let mut state = 0x1234_5678_9ABC_DEF0u64;
        for i in 0..n_frames {
            let t = (i as f64) / 48_000.0;
            let env = 0.05 + 0.85 * (0.5 - 0.5 * (2.0 * std::f64::consts::PI * 0.4 * t).cos());
            for ch in 0..2 {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                let noise = ((state as i32) as f64) / 2_147_483_648.0;
                let freq = if ch == 0 { 440.0 } else { 660.0 };
                let s = (env * (0.65 * (2.0 * std::f64::consts::PI * freq * t).sin() + 0.25 * noise))
                    .clamp(-0.98, 0.98);
                q16.push((s * 32767.0).round() as i32);
            }
        }

        // 3. Fractional gain combs (-0.5 dB and 0.73) on 16-bit audio in 24-bit container
        let gain_minus_0_5_db = 10.0_f64.powf(-0.5 / 20.0);
        for (label, gain) in [("-0.5 dB", gain_minus_0_5_db), ("0.73", 0.73_f64)] {
            let scaled_24: Vec<i32> = q16
                .iter()
                .map(|&s| {
                    (((s as f64) * 256.0 * gain).round() as i32).clamp(-8_388_608, 8_388_607)
                })
                .collect();
            let mut acc = ForensicBitsAccumulator::new(24, 48_000, 2);
            acc.add_interleaved_i32(&scaled_24);
            let r = acc.finalize();
            assert_eq!(r.is_padded_16_in_24, Some(false), "gain {label}: {r:?}");
            assert_eq!(r.is_24bit_scaled_comb, Some(true), "gain {label}: {r:?}");
            assert_eq!(r.trailing_zeros_lsb, Some(0), "gain {label}: {r:?}");
        }

        // 4. 16-bit + +/-1 LSB boundary micro-dither in 24-bit container
        let mut dith_rng = 0xDEAD_BEEF_CAFE_BABEu64;
        let dithered_24: Vec<i32> = q16
            .iter()
            .map(|&s| {
                dith_rng ^= dith_rng << 13;
                dith_rng ^= dith_rng >> 7;
                dith_rng ^= dith_rng << 17;
                let jitter = (dith_rng % 3) as i32 - 1;
                (s << 8).saturating_add(jitter).clamp(-8_388_608, 8_388_607)
            })
            .collect();
        let mut acc_dith = ForensicBitsAccumulator::new(24, 48_000, 2);
        acc_dith.add_interleaved_i32(&dithered_24);
        let r_dith = acc_dith.finalize();
        assert_eq!(r_dith.is_padded_16_in_24, Some(false), "{r_dith:?}");
        assert_eq!(r_dith.is_16bit_dither_in_24, Some(true), "{r_dith:?}");
        assert_eq!(r_dith.is_24bit_scaled_comb, Some(false), "{r_dith:?}");
        assert_eq!(r_dith.trailing_zeros_lsb, Some(0), "{r_dith:?}");
    }

    fn exact_reference_dr_unrounded(
        sample_rate: u32,
        channels: usize,
        bits: u32,
        interleaved: &[i32],
    ) -> Option<f64> {
        let dr_block = (sample_rate as usize) * 3;
        if dr_block == 0 || channels == 0 {
            return None;
        }
        let scale = 1.0 / ((1u64 << bits.saturating_sub(1)) as f64);
        let inv_ch = scale / (channels as f64);
        let n_frames = interleaved.len() / channels;
        let mut block_sum_sqs = Vec::new();
        let mut cur_sum = 0.0_f64;
        let mut cur_cnt = 0usize;
        let mut peak = 0.0_f64;
        for f in 0..n_frames {
            let sum: i64 = interleaved[f * channels..(f + 1) * channels]
                .iter()
                .map(|&v| v as i64)
                .sum();
            let m = (sum as f64) * inv_ch;
            peak = peak.max(m.abs());
            cur_sum += m * m;
            cur_cnt += 1;
            if cur_cnt == dr_block {
                block_sum_sqs.push(cur_sum);
                cur_sum = 0.0;
                cur_cnt = 0;
            }
        }
        if block_sum_sqs.len() < 2 || peak <= 0.0 {
            return None;
        }
        let inv_block = 1.0 / (dr_block as f64);
        let mut valid: Vec<f64> = block_sum_sqs
            .into_iter()
            .map(|s| (s * inv_block).sqrt())
            .filter(|&r| r > 1e-6)
            .collect();
        if valid.is_empty() {
            return None;
        }
        let k = (valid.len() / 5).max(1);
        valid.sort_by(|a, b| b.total_cmp(a));
        let rms_top = valid[..k].iter().sum::<f64>() / (k as f64);
        Some(20.0 * (peak / (rms_top + 1e-30)).log10())
    }

    #[test]
    fn dr_exact_mode_matches_reference_bit_for_bit_and_handles_edge_cases() {
        // 1. Single block (< 2 blocks) -> None
        let mut acc_one = DrAccumulator::new(10, 2, 16);
        acc_one.add_interleaved_i32(&vec![10_000i32; 30 * 2]);
        assert_eq!(acc_one.finalize(), None);

        // 2. Antiphase stereo (L == -R) cancels mono sum -> None
        let mut acc_anti = DrAccumulator::new(10, 2, 16);
        let mut anti = Vec::with_capacity(60 * 2);
        for i in 0..60 {
            let v = if i % 2 == 0 { 8000 } else { -8000 };
            anti.push(v);
            anti.push(-v);
        }
        acc_anti.add_interleaved_i32(&anti);
        assert_eq!(acc_anti.finalize(), None);

        // 3. Blocks with rms <= 1e-6 are skipped while active blocks still score identically
        let mut pcm_skip = Vec::with_capacity(120 * 2);
        for blk in 0..4usize {
            let amp = match blk {
                0 | 1 => 0, // rms = 0 <= 1e-6
                2 => 12_000,
                _ => 3_000,
            };
            for i in 0..30 {
                let s = if i % 2 == 0 { amp } else { -amp };
                pcm_skip.push(s);
                pcm_skip.push(s);
            }
        }
        let mut acc_skip = DrAccumulator::new(10, 2, 16);
        acc_skip.add_interleaved_i32(&pcm_skip);
        let expected_skip = exact_reference_dr_unrounded(10, 2, 16, &pcm_skip)
            .map(|d| round_half_even(d, 1));
        assert_eq!(acc_skip.finalize(), expected_skip);
        assert!(acc_skip.finalize().is_some());

        // 4. Exact DR_EXACT_BLOCK_CAP (4096) blocks stays in exact mode with bit-for-bit parity
        let dr_block = 30usize; // sample_rate = 10 -> 30 frames/block
        let n_blocks = DR_EXACT_BLOCK_CAP;
        let mut pcm_cap = Vec::with_capacity(n_blocks * dr_block * 2);
        let mut left = Vec::with_capacity(n_blocks * dr_block);
        let mut right = Vec::with_capacity(n_blocks * dr_block);
        for blk in 0..n_blocks {
            let amp = (500 + ((blk * 97) % 25_000)) as i32;
            for i in 0..dr_block {
                let l = if i % 2 == 0 { amp } else { -amp };
                let r = if i % 2 == 0 { amp - 50 } else { -(amp - 50) };
                pcm_cap.push(l);
                pcm_cap.push(r);
                left.push(l);
                right.push(r);
            }
        }
        let mut acc_int = DrAccumulator::new(10, 2, 16);
        acc_int.add_interleaved_i32(&pcm_cap);
        let mut acc_pln = DrAccumulator::new(10, 2, 16);
        acc_pln.update_planar(&[&left, &right], n_blocks * dr_block);

        assert!(acc_int.hist.is_none(), "must remain in exact mode at 4096 blocks");
        assert_eq!(acc_int.block_sum_sqs.len(), DR_EXACT_BLOCK_CAP);
        assert_eq!(acc_int.total_blocks, DR_EXACT_BLOCK_CAP as u64);

        let ref_unrounded = exact_reference_dr_unrounded(10, 2, 16, &pcm_cap).unwrap();
        let ref_rounded = round_half_even(ref_unrounded, 1);
        assert_eq!(acc_int.finalize().unwrap().to_bits(), ref_rounded.to_bits());
        assert_eq!(acc_pln.finalize().unwrap().to_bits(), ref_rounded.to_bits());
    }

    #[test]
    fn dr_bounded_memory_histogram_spill_preserves_accuracy_and_o1_bounds() {
        let dr_block = 30usize; // sample_rate = 10 -> 30 frames/block
        let n_blocks = 5000usize; // > DR_EXACT_BLOCK_CAP (4096)
        let mut pcm = Vec::with_capacity(n_blocks * dr_block * 2);
        let mut left = Vec::with_capacity(n_blocks * dr_block);
        let mut right = Vec::with_capacity(n_blocks * dr_block);

        for blk in 0..n_blocks {
            // Include quiet below-floor blocks (amp = 0) and wide dynamic range levels
            let amp = if blk % 25 == 0 {
                0
            } else {
                let phase = ((blk * 73) % 1000) as f64 / 1000.0;
                (80.0 + 28_000.0 * phase * phase).round() as i32
            };
            for i in 0..dr_block {
                let l = if i % 2 == 0 { amp } else { -amp };
                let r = if i % 2 == 0 { (amp * 3) / 4 } else { -(amp * 3) / 4 };
                pcm.push(l);
                pcm.push(r);
                left.push(l);
                right.push(r);
            }
        }

        let mut acc_int = DrAccumulator::new(10, 2, 16);
        acc_int.add_interleaved_i32(&pcm);
        let mut acc_pln = DrAccumulator::new(10, 2, 16);
        acc_pln.update_planar(&[&left, &right], n_blocks * dr_block);

        // Verify strict O(1) memory bounds after spill
        assert_eq!(acc_int.total_blocks, n_blocks as u64);
        assert!(acc_int.block_sum_sqs.is_empty());
        assert_eq!(acc_int.block_sum_sqs.capacity(), 0);
        assert_eq!(acc_int.hist.as_ref().map(Vec::len), Some(DR_HIST_BINS));
        assert_eq!(acc_pln.block_sum_sqs.capacity(), 0);
        assert_eq!(acc_pln.hist.as_ref().map(Vec::len), Some(DR_HIST_BINS));

        // Interleaved and planar must agree identically in histogram mode
        assert_eq!(acc_int.finalize(), acc_pln.finalize());

        // Histogram DR must match the exact Vec<f64> reference within <= 0.02 dB
        let exact_raw = exact_reference_dr_unrounded(10, 2, 16, &pcm).unwrap();
        let hist_raw = acc_int.finalize_unrounded().unwrap();
        let diff = (hist_raw - exact_raw).abs();
        assert!(
            diff <= 0.02,
            "histogram DR drifted from exact reference: hist={hist_raw}, exact={exact_raw}, diff={diff}"
        );

        // All-below-floor stream > 4096 blocks must also stay bounded and return None
        let mut acc_sil = DrAccumulator::new(10, 2, 16);
        acc_sil.add_interleaved_i32(&vec![0i32; 4500 * dr_block * 2]);
        assert_eq!(acc_sil.block_sum_sqs.capacity(), 0);
        assert_eq!(acc_sil.hist.as_ref().map(Vec::len), Some(DR_HIST_BINS));
        assert_eq!(acc_sil.valid_blocks, 0);
        assert_eq!(acc_sil.finalize(), None);
    }
}
