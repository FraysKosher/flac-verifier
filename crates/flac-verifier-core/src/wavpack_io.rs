// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 FLAC VERIFIER Contributors
//! Pure-Rust WavPack (.wv / .wvc) v4/v5 container parser, APEv2/ID3v1 metadata
//! and cover-art reader, and bounded-memory lossless streaming decoder.
//!
//! Supports:
//! - Standard lossless compression modes (`fast`, `normal`, `high`, `very high`)
//! - Mono, stereo, joint-stereo (`JOINT_STEREO`), false stereo (`FALSE_STEREO`),
//!   and multichannel (`INITIAL_BLOCK`..`FINAL_BLOCK`, `ID_CHANNEL_INFO`)
//! - 8/16/24/32-bit integer PCM (`INT32_DATA` + `ID_INT32_INFO` + `ID_WVX_BITSTREAM` + `SHIFT_MASK`)
//! - 32-bit IEEE 754 float PCM (`FLOAT_DATA` + `ID_FLOAT_INFO` + `ID_WVX_BITSTREAM`)
//! - Hybrid `.wv + .wvc` lossless paired decoding (`ID_WVC_BITSTREAM`)
//! - Pre-stream `ID_MD5_CHECKSUM` (`0x26`) discovery (block 0 and bounded 2 MiB tail scan)
//! - Single-pass inline MD5 verification for 8-bit unsigned and 32-bit float PCM
//! - APEv2 tags and embedded `Cover Art` + trailing 128-byte ID3v1 fallback.

#![allow(clippy::needless_range_loop)]

use std::io::{ErrorKind, Read, Seek, SeekFrom};
#[cfg(not(target_arch = "wasm32"))]
use std::fs::File;
#[cfg(not(target_arch = "wasm32"))]
use std::io::BufReader;
#[cfg(not(target_arch = "wasm32"))]
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use md5::{Digest, Md5};

use crate::audio_io::{decode_latin1_trimmed, f32_pcm_to_i32, read_up_to, AudioFormat, PcmStreamLayout};
#[cfg(not(target_arch = "wasm32"))]
use crate::flac_io::{normalize_path_fs, retry_io};
use crate::flac_io::{
    hex_lower, FlacHeaderMetadataBundle, FlacIoError, FlacPicture, FlacVorbisTags,
    ParsedFlacHeader, MAX_FLAC_IMAGE_BYTES,
};
use crate::model::{Md5Report, Md5Status};

pub const ERR_WAVPACK_HYBRID_NO_WVC: &str =
    "WavPack hybrid lossy stream (missing .wvc correction file)";

const WV_MAGIC: &[u8; 4] = b"wvpk";
const WV_HEADER_BYTES: usize = 32;
const WV_VERSION_MIN: u16 = 0x0402;
const WV_VERSION_MAX: u16 = 0x0410;

pub const MAX_WAVPACK_BLOCK_BYTES: usize = 16 * 1024 * 1024;
const MAX_BLOCK_SAMPLES: u32 = 1 << 20;
const MAX_CHANNELS: usize = 32;
const MAX_GROUP_SAMPLES_TOTAL: usize = 32 * 262_144;
const MAX_SAMPLE_RATE: u32 = 1_536_000;
const MAX_DECORR_TERMS: usize = 16;
const MAX_TAIL_MD5_SCAN_BYTES: u64 = 2 * 1024 * 1024;
const MAX_APEV2_BYTES: u64 = 32 * 1024 * 1024;
const MAX_APEV2_ITEMS: usize = 4096;

// WavPack block flags
const FLAG_BYTES_STORED: u32 = 0x0000_0003;
const FLAG_MONO: u32 = 0x0000_0004;
const FLAG_HYBRID: u32 = 0x0000_0008;
const FLAG_JOINT_STEREO: u32 = 0x0000_0010;
#[allow(dead_code)]
const FLAG_CROSS_DECORR: u32 = 0x0000_0020;
#[allow(dead_code)]
const FLAG_HYBRID_SHAPE: u32 = 0x0000_0040;
const FLAG_FLOAT_DATA: u32 = 0x0000_0080;
const FLAG_INT32_DATA: u32 = 0x0000_0100;
const FLAG_HYBRID_BITRATE: u32 = 0x0000_0200;
const FLAG_HYBRID_BALANCE: u32 = 0x0000_0400;
const FLAG_INITIAL_BLOCK: u32 = 0x0000_0800;
const FLAG_FINAL_BLOCK: u32 = 0x0000_1000;
const SHIFT_LSB: u32 = 13;
const SHIFT_MASK: u32 = 0x1F << SHIFT_LSB;
const SRATE_LSB: u32 = 23;
const SRATE_MASK: u32 = 0x0F << SRATE_LSB;
const FLAG_FALSE_STEREO: u32 = 0x4000_0000;
const FLAG_DSD: u32 = 0x8000_0000;
const FLAG_MONO_DATA: u32 = FLAG_MONO | FLAG_FALSE_STEREO;

// Sub-block IDs (lower 6 bits)
const ID_ODD_SIZE: u8 = 0x40;
const ID_LARGE: u8 = 0x80;
const ID_DECORR_TERMS: u8 = 0x02;
const ID_DECORR_WEIGHTS: u8 = 0x03;
const ID_DECORR_SAMPLES: u8 = 0x04;
const ID_ENTROPY_VARS: u8 = 0x05;
const ID_HYBRID_PROFILE: u8 = 0x06;
const ID_FLOAT_INFO: u8 = 0x08;
const ID_INT32_INFO: u8 = 0x09;
const ID_WV_BITSTREAM: u8 = 0x0A;
const ID_WVC_BITSTREAM: u8 = 0x0B;
const ID_WVX_BITSTREAM: u8 = 0x0C;
const ID_CHANNEL_INFO: u8 = 0x0D;
const ID_MD5_CHECKSUM: u8 = 0x26;
const ID_SAMPLE_RATE: u8 = 0x27;

// Float flags
const FLOAT_SHIFT_ONES: u8 = 0x01;
const FLOAT_SHIFT_SAME: u8 = 0x02;
const FLOAT_SHIFT_SENT: u8 = 0x04;
const FLOAT_ZEROS_SENT: u8 = 0x08;
const FLOAT_NEG_ZEROS: u8 = 0x10;
const FLOAT_EXCEPTIONS: u8 = 0x20;

const WAVPACK_SAMPLE_RATES: [u32; 15] = [
    6000, 8000, 9600, 11025, 12000, 16000, 22050, 24000, 32000, 44100, 48000, 64000, 88200, 96000,
    192000,
];

const EXP2_TABLE: [u8; 256] = [
    0x00, 0x01, 0x01, 0x02, 0x03, 0x03, 0x04, 0x05, 0x06, 0x06, 0x07, 0x08, 0x08, 0x09, 0x0a, 0x0b,
    0x0b, 0x0c, 0x0d, 0x0e, 0x0e, 0x0f, 0x10, 0x10, 0x11, 0x12, 0x13, 0x13, 0x14, 0x15, 0x16, 0x16,
    0x17, 0x18, 0x19, 0x19, 0x1a, 0x1b, 0x1c, 0x1d, 0x1d, 0x1e, 0x1f, 0x20, 0x20, 0x21, 0x22, 0x23,
    0x24, 0x24, 0x25, 0x26, 0x27, 0x28, 0x28, 0x29, 0x2a, 0x2b, 0x2c, 0x2c, 0x2d, 0x2e, 0x2f, 0x30,
    0x30, 0x31, 0x32, 0x33, 0x34, 0x35, 0x35, 0x36, 0x37, 0x38, 0x39, 0x3a, 0x3a, 0x3b, 0x3c, 0x3d,
    0x3e, 0x3f, 0x40, 0x41, 0x41, 0x42, 0x43, 0x44, 0x45, 0x46, 0x47, 0x48, 0x48, 0x49, 0x4a, 0x4b,
    0x4c, 0x4d, 0x4e, 0x4f, 0x50, 0x51, 0x51, 0x52, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58, 0x59, 0x5a,
    0x5b, 0x5c, 0x5d, 0x5e, 0x5e, 0x5f, 0x60, 0x61, 0x62, 0x63, 0x64, 0x65, 0x66, 0x67, 0x68, 0x69,
    0x6a, 0x6b, 0x6c, 0x6d, 0x6e, 0x6f, 0x70, 0x71, 0x72, 0x73, 0x74, 0x75, 0x76, 0x77, 0x78, 0x79,
    0x7a, 0x7b, 0x7c, 0x7d, 0x7e, 0x7f, 0x80, 0x81, 0x82, 0x83, 0x84, 0x85, 0x87, 0x88, 0x89, 0x8a,
    0x8b, 0x8c, 0x8d, 0x8e, 0x8f, 0x90, 0x91, 0x92, 0x93, 0x95, 0x96, 0x97, 0x98, 0x99, 0x9a, 0x9b,
    0x9c, 0x9d, 0x9f, 0xa0, 0xa1, 0xa2, 0xa3, 0xa4, 0xa5, 0xa6, 0xa8, 0xa9, 0xaa, 0xab, 0xac, 0xad,
    0xaf, 0xb0, 0xb1, 0xb2, 0xb3, 0xb4, 0xb6, 0xb7, 0xb8, 0xb9, 0xba, 0xbc, 0xbd, 0xbe, 0xbf, 0xc0,
    0xc2, 0xc3, 0xc4, 0xc5, 0xc6, 0xc8, 0xc9, 0xca, 0xcb, 0xcd, 0xce, 0xcf, 0xd0, 0xd2, 0xd3, 0xd4,
    0xd6, 0xd7, 0xd8, 0xd9, 0xdb, 0xdc, 0xdd, 0xde, 0xe0, 0xe1, 0xe2, 0xe4, 0xe5, 0xe6, 0xe8, 0xe9,
    0xea, 0xec, 0xed, 0xee, 0xf0, 0xf1, 0xf2, 0xf4, 0xf5, 0xf6, 0xf8, 0xf9, 0xfa, 0xfc, 0xfd, 0xff,
];

const LOG2_TABLE: [u8; 256] = [
    0x00, 0x01, 0x03, 0x04, 0x06, 0x07, 0x09, 0x0a, 0x0b, 0x0d, 0x0e, 0x10, 0x11, 0x12, 0x14, 0x15,
    0x16, 0x18, 0x19, 0x1a, 0x1c, 0x1d, 0x1e, 0x20, 0x21, 0x22, 0x24, 0x25, 0x26, 0x28, 0x29, 0x2a,
    0x2c, 0x2d, 0x2e, 0x2f, 0x31, 0x32, 0x33, 0x34, 0x36, 0x37, 0x38, 0x39, 0x3b, 0x3c, 0x3d, 0x3e,
    0x3f, 0x41, 0x42, 0x43, 0x44, 0x45, 0x47, 0x48, 0x49, 0x4a, 0x4b, 0x4d, 0x4e, 0x4f, 0x50, 0x51,
    0x52, 0x54, 0x55, 0x56, 0x57, 0x58, 0x59, 0x5a, 0x5c, 0x5d, 0x5e, 0x5f, 0x60, 0x61, 0x62, 0x63,
    0x64, 0x66, 0x67, 0x68, 0x69, 0x6a, 0x6b, 0x6c, 0x6d, 0x6e, 0x6f, 0x70, 0x71, 0x72, 0x74, 0x75,
    0x76, 0x77, 0x78, 0x79, 0x7a, 0x7b, 0x7c, 0x7d, 0x7e, 0x7f, 0x80, 0x81, 0x82, 0x83, 0x84, 0x85,
    0x86, 0x87, 0x88, 0x89, 0x8a, 0x8b, 0x8c, 0x8d, 0x8e, 0x8f, 0x90, 0x91, 0x92, 0x93, 0x94, 0x95,
    0x96, 0x97, 0x98, 0x99, 0x9a, 0x9b, 0x9c, 0x9d, 0x9e, 0x9f, 0xa0, 0xa1, 0xa2, 0xa3, 0xa4, 0xa5,
    0xa6, 0xa7, 0xa8, 0xa9, 0xa9, 0xaa, 0xab, 0xac, 0xad, 0xae, 0xaf, 0xb0, 0xb1, 0xb2, 0xb3, 0xb4,
    0xb5, 0xb6, 0xb7, 0xb8, 0xb9, 0xb9, 0xba, 0xbb, 0xbc, 0xbd, 0xbe, 0xbf, 0xc0, 0xc1, 0xc2, 0xc3,
    0xc4, 0xc5, 0xc5, 0xc6, 0xc7, 0xc8, 0xc9, 0xca, 0xcb, 0xcc, 0xcd, 0xce, 0xcf, 0xcf, 0xd0, 0xd1,
    0xd2, 0xd3, 0xd4, 0xd5, 0xd6, 0xd7, 0xd7, 0xd8, 0xd9, 0xda, 0xdb, 0xdc, 0xdd, 0xde, 0xde, 0xdf,
    0xe0, 0xe1, 0xe2, 0xe3, 0xe4, 0xe5, 0xe5, 0xe6, 0xe7, 0xe8, 0xe9, 0xea, 0xeb, 0xeb, 0xec, 0xed,
    0xee, 0xef, 0xf0, 0xf1, 0xf1, 0xf2, 0xf3, 0xf4, 0xf5, 0xf6, 0xf6, 0xf7, 0xf8, 0xf9, 0xfa, 0xfb,
    0xfb, 0xfc, 0xfd, 0xfe, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
];

const NBITS_TABLE: [u8; 256] = [
    0, 1, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 4, 4, 4, 4, 5, 5, 5, 5, 5, 5, 5, 5, 5, 5, 5, 5, 5, 5, 5, 5,
    6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6,
    7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7,
    7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7,
    8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8,
    8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8,
    8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8,
    8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8,
];

#[inline]
fn wp_exp2s(log: i32) -> i32 {
    if log < 0 {
        if log == i32::MIN {
            return 0;
        }
        return wp_exp2s(-log).wrapping_neg();
    }
    let value = (EXP2_TABLE[(log & 0xFF) as usize] as u32) | 0x100;
    let shift = log >> 8;
    if shift <= 9 {
        (value >> (9 - shift)) as i32
    } else {
        (value.wrapping_shl((shift - 9) as u32)) as i32
    }
}

#[inline]
fn wp_log2(avalue: u32) -> i32 {
    let v = avalue.wrapping_add(avalue >> 9);
    if v < (1 << 8) {
        let dbits = NBITS_TABLE[v as usize] as i32;
        (dbits << 8) + (LOG2_TABLE[((v << (9 - dbits)) & 0xFF) as usize] as i32)
    } else if v < (1 << 16) {
        let dbits = (NBITS_TABLE[(v >> 8) as usize] as i32) + 8;
        (dbits << 8) + (LOG2_TABLE[((v >> (dbits - 9)) & 0xFF) as usize] as i32)
    } else if v < (1 << 24) {
        let dbits = (NBITS_TABLE[(v >> 16) as usize] as i32) + 16;
        (dbits << 8) + (LOG2_TABLE[((v >> (dbits - 9)) & 0xFF) as usize] as i32)
    } else {
        let dbits = (NBITS_TABLE[(v >> 24) as usize] as i32) + 24;
        (dbits << 8) + (LOG2_TABLE[((v >> (dbits - 9)) & 0xFF) as usize] as i32)
    }
}

/// Resolves a sibling `.wvc` / `.WVC` correction file for a WavPack `.wv` path.
#[cfg(not(target_arch = "wasm32"))]
pub fn find_wavpack_correction_path(wv_path: &Path) -> Option<PathBuf> {
    let ext = wv_path.extension().and_then(|e| e.to_str());
    let candidates: [&str; 2] = match ext {
        Some("WV") => ["WVC", "wvc"],
        _ => ["wvc", "WVC"],
    };
    for cand_ext in candidates {
        let cand = wv_path.with_extension(cand_ext);
        if normalize_path_fs(&cand).is_file() {
            return Some(cand);
        }
    }
    None
}

// ─── 32-BYTE WAVPACK BLOCK HEADER ───────────────────────────────────────────

#[derive(Debug, Clone, Copy)]
struct WavpackBlockHeader {
    ck_size: u32,
    total_samples: Option<u64>,
    block_index: u64,
    block_samples: u32,
    flags: u32,
    crc: u32,
}

impl WavpackBlockHeader {
    fn parse(raw: &[u8; WV_HEADER_BYTES]) -> Result<Self, String> {
        if &raw[0..4] != WV_MAGIC {
            return Err("WavPackHeaderError: missing wvpk signature".to_string());
        }
        let ck_size = u32::from_le_bytes([raw[4], raw[5], raw[6], raw[7]]);
        if ck_size < 24 || (ck_size as usize).saturating_add(8) > MAX_WAVPACK_BLOCK_BYTES {
            return Err(format!(
                "WavPackHeaderError: invalid block ck_size {ck_size}"
            ));
        }
        let version = u16::from_le_bytes([raw[8], raw[9]]);
        if !(WV_VERSION_MIN..=WV_VERSION_MAX).contains(&version) {
            return Err(format!(
                "WavPackHeaderError: unsupported WavPack version 0x{version:04X}"
            ));
        }
        let block_index_u8 = raw[10] as u64;
        let total_samples_u8 = raw[11] as u64;
        let total_samples_lo = u32::from_le_bytes([raw[12], raw[13], raw[14], raw[15]]);
        let block_index_lo = u32::from_le_bytes([raw[16], raw[17], raw[18], raw[19]]) as u64;
        let block_samples = u32::from_le_bytes([raw[20], raw[21], raw[22], raw[23]]);
        let flags = u32::from_le_bytes([raw[24], raw[25], raw[26], raw[27]]);
        let crc = u32::from_le_bytes([raw[28], raw[29], raw[30], raw[31]]);

        if (flags & FLAG_DSD) != 0 {
            return Err("WavPack DSD streams are not supported (PCM only)".to_string());
        }
        if block_samples > MAX_BLOCK_SAMPLES {
            return Err(format!(
                "WavPackHeaderError: block_samples {block_samples} exceeds maximum {MAX_BLOCK_SAMPLES}"
            ));
        }

        let total_samples = if total_samples_lo == u32::MAX
            && (total_samples_u8 == 0xFF || version < 0x0410)
        {
            None
        } else {
            Some((total_samples_u8 << 32) | (total_samples_lo as u64))
        };
        let block_index = (block_index_u8 << 32) | block_index_lo;

        Ok(Self {
            ck_size,
            total_samples,
            block_index,
            block_samples,
            flags,
            crc,
        })
    }

    #[inline]
    fn payload_bytes(&self) -> usize {
        (self.ck_size as usize) - 24
    }

    #[inline]
    fn bytes_per_sample(&self) -> u32 {
        (self.flags & FLAG_BYTES_STORED) + 1
    }

    #[inline]
    fn is_mono_data(&self) -> bool {
        (self.flags & FLAG_MONO_DATA) != 0
    }

    #[inline]
    fn block_channels(&self) -> u32 {
        if (self.flags & FLAG_MONO) != 0 {
            1
        } else {
            2
        }
    }
}

// ─── SUB-BLOCK ITERATION ────────────────────────────────────────────────────

struct SubBlock<'a> {
    func_id: u8,
    data: &'a [u8],
}

fn parse_sub_blocks<'a>(payload: &'a [u8]) -> Result<Vec<SubBlock<'a>>, String> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    while pos < payload.len() {
        if pos + 2 > payload.len() {
            return Err("WavPackDecodeError: truncated sub-block header".to_string());
        }
        let id = payload[pos];
        let func_id = id & 0x3F;
        let odd_size = (id & ID_ODD_SIZE) != 0;
        let large = (id & ID_LARGE) != 0;
        let word_count = if large {
            if pos + 4 > payload.len() {
                return Err("WavPackDecodeError: truncated large sub-block header".to_string());
            }
            let wc = (payload[pos + 1] as usize)
                | ((payload[pos + 2] as usize) << 8)
                | ((payload[pos + 3] as usize) << 16);
            pos += 4;
            wc
        } else {
            let wc = payload[pos + 1] as usize;
            pos += 2;
            wc
        };
        let raw_bytes = word_count
            .checked_mul(2)
            .ok_or_else(|| "WavPackDecodeError: sub-block length overflow".to_string())?;
        if pos.checked_add(raw_bytes).is_none_or(|e| e > payload.len()) {
            return Err("WavPackDecodeError: sub-block extends past block boundary".to_string());
        }
        if odd_size && raw_bytes == 0 {
            return Err("WavPackDecodeError: odd-size flag set on zero-byte sub-block".to_string());
        }
        let data_bytes = if odd_size { raw_bytes - 1 } else { raw_bytes };
        out.push(SubBlock {
            func_id,
            data: &payload[pos..pos + data_bytes],
        });
        pos += raw_bytes;
    }
    Ok(out)
}

fn parse_channel_info_sub(data: &[u8]) -> Option<u32> {
    if data.is_empty() {
        return None;
    }
    let ch = if data.len() >= 6 {
        (data[0] as u32) | (((data[5] as u32) & 0x0F) << 8)
    } else {
        data[0] as u32
    };
    if ch == 0 || ch > MAX_CHANNELS as u32 {
        None
    } else {
        Some(ch)
    }
}

fn parse_sample_rate_sub(data: &[u8]) -> Option<u32> {
    if data.len() == 3 {
        let sr = (data[0] as u32) | ((data[1] as u32) << 8) | ((data[2] as u32) << 16);
        (sr > 0).then_some(sr)
    } else if data.len() >= 4 {
        let sr = u32::from_le_bytes([data[0], data[1], data[2], data[3]]);
        (sr > 0).then_some(sr)
    } else {
        None
    }
}

// ─── APEv2 & ID3v1 METADATA + COVER ARTWORK ─────────────────────────────────

struct ApeFooterInfo {
    audio_end: u64,
    items_start: u64,
    items_end: u64,
    item_count: usize,
}

fn locate_apev2_and_id3v1<R: Read + Seek>(
    reader: &mut R,
    file_len: u64,
) -> std::io::Result<(u64, Option<ApeFooterInfo>, Option<FlacVorbisTags>)> {
    let mut id3v1_tags: Option<FlacVorbisTags> = None;
    let mut tag_tail_end = file_len;
    if file_len >= 128 {
        reader.seek(SeekFrom::Start(file_len - 128))?;
        let mut buf128 = [0u8; 128];
        if read_up_to(reader, &mut buf128)? == 128 && &buf128[0..3] == b"TAG" {
            tag_tail_end = file_len - 128;
            let track_number = if buf128[125] == 0 && buf128[126] != 0 {
                buf128[126].to_string()
            } else {
                String::new()
            };
            id3v1_tags = Some(FlacVorbisTags {
                title: decode_latin1_trimmed(&buf128[3..33]),
                artist: decode_latin1_trimmed(&buf128[33..63]),
                album: decode_latin1_trimmed(&buf128[63..93]),
                date: decode_latin1_trimmed(&buf128[93..97]),
                track_number,
                ..Default::default()
            });
        }
    }

    if tag_tail_end < 32 {
        return Ok((tag_tail_end, None, id3v1_tags));
    }

    let footer_pos = tag_tail_end - 32;
    reader.seek(SeekFrom::Start(footer_pos))?;
    let mut footer = [0u8; 32];
    if read_up_to(reader, &mut footer)? != 32 || &footer[0..8] != b"APETAGEX" {
        return Ok((tag_tail_end, None, id3v1_tags));
    }

    let version = u32::from_le_bytes([footer[8], footer[9], footer[10], footer[11]]);
    let tag_size = u32::from_le_bytes([footer[12], footer[13], footer[14], footer[15]]) as u64;
    let item_count = u32::from_le_bytes([footer[16], footer[17], footer[18], footer[19]]) as usize;
    let flags = u32::from_le_bytes([footer[20], footer[21], footer[22], footer[23]]);

    if !(version == 1000 || version == 2000)
        || !(32..=MAX_APEV2_BYTES).contains(&tag_size)
        || tag_size > tag_tail_end
        || item_count > MAX_APEV2_ITEMS
    {
        return Ok((tag_tail_end, None, id3v1_tags));
    }

    let items_start = tag_tail_end - tag_size;
    let mut audio_end = items_start;
    if (flags & 0x8000_0000) != 0 && items_start >= 32 {
        reader.seek(SeekFrom::Start(items_start - 32))?;
        let mut hdr_magic = [0u8; 8];
        if read_up_to(reader, &mut hdr_magic)? == 8 && &hdr_magic == b"APETAGEX" {
            audio_end = items_start - 32;
        }
    }

    Ok((
        audio_end,
        Some(ApeFooterInfo {
            audio_end,
            items_start,
            items_end: footer_pos,
            item_count,
        }),
        id3v1_tags,
    ))
}

fn sniff_image_mime(filename_hint: &str, data: &[u8]) -> String {
    if data.len() >= 3 && data[0..3] == [0xFF, 0xD8, 0xFF] {
        return "image/jpeg".to_string();
    }
    if data.len() >= 8 && data[0..8] == [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A] {
        return "image/png".to_string();
    }
    if data.len() >= 12 && &data[0..4] == b"RIFF" && &data[8..12] == b"WEBP" {
        return "image/webp".to_string();
    }
    if data.len() >= 6 && (&data[0..6] == b"GIF87a" || &data[0..6] == b"GIF89a") {
        return "image/gif".to_string();
    }
    let low = filename_hint.to_ascii_lowercase();
    if low.ends_with(".jpg") || low.ends_with(".jpeg") {
        "image/jpeg".to_string()
    } else if low.ends_with(".png") {
        "image/png".to_string()
    } else if low.ends_with(".webp") {
        "image/webp".to_string()
    } else if low.ends_with(".gif") {
        "image/gif".to_string()
    } else {
        "application/octet-stream".to_string()
    }
}

fn decode_ape_text_value(raw: &[u8]) -> String {
    // APEv2 UTF-8 items may use NUL separators for multi-value fields.
    let s = String::from_utf8_lossy(raw);
    let mut parts = Vec::new();
    for part in s.split('\0') {
        let trimmed = part.trim();
        if !trimmed.is_empty() {
            parts.push(trimmed);
        }
    }
    parts.join("; ")
}

fn parse_apev2_tags_and_pictures<R: Read + Seek>(
    reader: &mut R,
    file_len: u64,
    include_pictures: bool,
    max_image_bytes: usize,
) -> (u64, FlacVorbisTags, Vec<FlacPicture>) {
    let Ok((audio_end, ape_opt, id3v1_opt)) = locate_apev2_and_id3v1(reader, file_len) else {
        return (file_len, FlacVorbisTags::default(), Vec::new());
    };

    let mut tags = FlacVorbisTags::default();
    let mut pictures = Vec::new();
    let pic_cap = max_image_bytes.min(MAX_FLAC_IMAGE_BYTES);

    if let Some(ape) = ape_opt {
        let items_len = ape.items_end.saturating_sub(ape.items_start);
        if items_len > 0 && items_len <= MAX_APEV2_BYTES {
            let mut pos = ape.items_start;
            let mut date_year_fallback = String::new();
            let mut track_fallback = String::new();
            let mut disc_fallback = String::new();

            for _ in 0..ape.item_count {
                if pos + 8 > ape.items_end {
                    break;
                }
                if reader.seek(SeekFrom::Start(pos)).is_err() {
                    break;
                }
                let mut item_hdr = [0u8; 8];
                if read_up_to(reader, &mut item_hdr).unwrap_or(0) != 8 {
                    break;
                }
                pos += 8;
                let val_size =
                    u32::from_le_bytes([item_hdr[0], item_hdr[1], item_hdr[2], item_hdr[3]])
                        as u64;
                let item_flags =
                    u32::from_le_bytes([item_hdr[4], item_hdr[5], item_hdr[6], item_hdr[7]]);

                // Read NUL-terminated item key (bounded at 256 bytes).
                let mut key_buf = [0u8; 256];
                let max_key_read = (ape.items_end - pos).min(key_buf.len() as u64) as usize;
                let got_key = read_up_to(reader, &mut key_buf[..max_key_read]).unwrap_or(0);
                let Some(nul_pos) = key_buf[..got_key].iter().position(|&b| b == 0) else {
                    break;
                };
                let key = String::from_utf8_lossy(&key_buf[..nul_pos]).to_ascii_lowercase();
                pos += (nul_pos + 1) as u64;

                if pos.checked_add(val_size).is_none_or(|e| e > ape.items_end) {
                    break;
                }

                let item_type = (item_flags >> 1) & 3;
                if item_type == 0 && val_size > 0 && val_size <= 64 * 1024 {
                    if reader.seek(SeekFrom::Start(pos)).is_err() {
                        break;
                    }
                    let mut val = vec![0u8; val_size as usize];
                    if read_up_to(reader, &mut val).unwrap_or(0) != val.len() {
                        break;
                    }
                    let text = decode_ape_text_value(&val);
                    if !text.is_empty() {
                        match key.as_str() {
                            "title" if tags.title.is_empty() => tags.title = text,
                            "artist" if tags.artist.is_empty() => tags.artist = text,
                            "album artist" | "albumartist" if tags.album_artist.is_empty() => {
                                tags.album_artist = text
                            }
                            "album" if tags.album.is_empty() => tags.album = text,
                            "date" if tags.date.is_empty() => tags.date = text,
                            "year" if date_year_fallback.is_empty() => {
                                date_year_fallback = text
                            }
                            "track" if tags.track_number.is_empty() => tags.track_number = text,
                            "tracknumber" if track_fallback.is_empty() => track_fallback = text,
                            "disc" if tags.disc_number.is_empty() => tags.disc_number = text,
                            "part" | "discnumber" if disc_fallback.is_empty() => {
                                disc_fallback = text
                            }
                            _ => {}
                        }
                    }
                } else if item_type == 1 && include_pictures {
                    let pic_type = match key.as_str() {
                        "cover art (front)" => Some(3u32),
                        "cover art (other)" | "cover art" => Some(0u32),
                        _ => None,
                    };
                    if let Some(picture_type) = pic_type {
                        if val_size > 1 && val_size <= (pic_cap as u64).saturating_add(512) {
                            if reader.seek(SeekFrom::Start(pos)).is_err() {
                                break;
                            }
                            let mut val = vec![0u8; val_size as usize];
                            if read_up_to(reader, &mut val).unwrap_or(0) != val.len() {
                                break;
                            }
                            if let Some(sep) = val.iter().position(|&b| b == 0) {
                                let hint = String::from_utf8_lossy(&val[..sep]);
                                let img = &val[sep + 1..];
                                if !img.is_empty() && img.len() <= pic_cap {
                                    let mime_type = sniff_image_mime(&hint, img);
                                    pictures.push(FlacPicture {
                                        picture_type,
                                        mime_type,
                                        data: img.to_vec(),
                                    });
                                }
                            }
                        }
                    }
                }
                pos += val_size;
            }

            if tags.date.is_empty() {
                tags.date = date_year_fallback;
            }
            if tags.track_number.is_empty() {
                tags.track_number = track_fallback;
            }
            if tags.disc_number.is_empty() {
                tags.disc_number = disc_fallback;
            }
        }
        let _ = ape.audio_end;
    }

    if let Some(id3) = id3v1_opt {
        if tags.title.is_empty() {
            tags.title = id3.title;
        }
        if tags.artist.is_empty() {
            tags.artist = id3.artist;
        }
        if tags.album.is_empty() {
            tags.album = id3.album;
        }
        if tags.date.is_empty() {
            tags.date = id3.date;
        }
        if tags.track_number.is_empty() {
            tags.track_number = id3.track_number;
        }
    }

    pictures.sort_by_key(|p| if p.picture_type == 3 { 0u8 } else { 1u8 });
    (audio_end, tags, pictures)
}

// ─── PRE-STREAM MD5 DISCOVERY (BLOCK 0 + BOUNDED 2 MiB TAIL SCAN) ──────────

fn find_md5_in_tail_window<R: Read + Seek>(
    reader: &mut R,
    block0_end: u64,
    audio_end: u64,
) -> Option<[u8; 16]> {
    if audio_end <= block0_end {
        return None;
    }
    let scan_start = audio_end
        .saturating_sub(MAX_TAIL_MD5_SCAN_BYTES)
        .max(block0_end);
    let scan_len = (audio_end - scan_start) as usize;
    if scan_len < WV_HEADER_BYTES {
        return None;
    }
    reader.seek(SeekFrom::Start(scan_start)).ok()?;
    let mut buf = vec![0u8; scan_len];
    if read_up_to(reader, &mut buf).ok()? != scan_len {
        return None;
    }

    // First pass: find a valid wvpk block chain ending exactly at `audio_end` (`buf.len()`).
    // Track visited offsets to guarantee O(N) scanning even against adversarial buffers
    // containing tens of thousands of crafted `wvpk` headers.
    let mut visited = vec![false; buf.len()];
    let mut pos = 0usize;
    while pos + WV_HEADER_BYTES <= buf.len() {
        if !visited[pos] && &buf[pos..pos + 4] == WV_MAGIC {
            let raw: [u8; WV_HEADER_BYTES] = buf[pos..pos + WV_HEADER_BYTES].try_into().ok()?;
            if let Ok(hdr) = WavpackBlockHeader::parse(&raw) {
                let blk_len = 8 + (hdr.ck_size as usize);
                if pos.checked_add(blk_len).is_some_and(|e| e <= buf.len()) {
                    // Check if walking forward from `pos` reaches `buf.len()` cleanly.
                    let mut cur = pos;
                    let mut md5_found: Option<[u8; 16]> = None;
                    let mut valid_chain = true;
                    while cur < buf.len() {
                        if visited[cur] {
                            valid_chain = false;
                            break;
                        }
                        if cur + WV_HEADER_BYTES > buf.len() || &buf[cur..cur + 4] != WV_MAGIC {
                            valid_chain = false;
                            break;
                        }
                        let ch_raw: [u8; WV_HEADER_BYTES] =
                            buf[cur..cur + WV_HEADER_BYTES].try_into().ok()?;
                        let Ok(ch_hdr) = WavpackBlockHeader::parse(&ch_raw) else {
                            valid_chain = false;
                            break;
                        };
                        let ch_len = 8 + (ch_hdr.ck_size as usize);
                        if cur.checked_add(ch_len).is_none_or(|e| e > buf.len()) {
                            valid_chain = false;
                            break;
                        }
                        visited[cur] = true;
                        if md5_found.is_none() {
                            if let Ok(subs) =
                                parse_sub_blocks(&buf[cur + WV_HEADER_BYTES..cur + ch_len])
                            {
                                for sub in subs {
                                    if sub.func_id == ID_MD5_CHECKSUM && sub.data.len() == 16 {
                                        let mut m = [0u8; 16];
                                        m.copy_from_slice(sub.data);
                                        md5_found = Some(m);
                                        break;
                                    }
                                }
                            }
                        }
                        cur += ch_len;
                    }
                    if valid_chain && cur == buf.len() {
                        if md5_found.is_some() {
                            return md5_found;
                        }
                        // Valid chain found without MD5; covers all blocks down to EOF.
                        return None;
                    }
                }
            }
        }
        pos += 1;
    }

    // Fallback: if trailing non-wvpk bytes sit at `audio_end`, inspect any valid
    // wvpk block in the tail window whose sub-blocks cleanly parse and contain `0x26`.
    let fallback_budget = buf.len().saturating_mul(2);
    let mut fallback_scanned = 0usize;
    for p in 0..=buf.len().saturating_sub(WV_HEADER_BYTES) {
        if &buf[p..p + 4] != WV_MAGIC {
            continue;
        }
        let Ok(raw) = <[u8; WV_HEADER_BYTES]>::try_from(&buf[p..p + WV_HEADER_BYTES]) else {
            continue;
        };
        let Ok(hdr) = WavpackBlockHeader::parse(&raw) else {
            continue;
        };
        let blk_len = 8 + (hdr.ck_size as usize);
        if p.checked_add(blk_len).is_none_or(|e| e > buf.len()) {
            continue;
        }
        fallback_scanned = fallback_scanned.saturating_add(blk_len);
        if fallback_scanned > fallback_budget {
            break;
        }
        if let Ok(subs) = parse_sub_blocks(&buf[p + WV_HEADER_BYTES..p + blk_len]) {
            for sub in subs {
                if sub.func_id == ID_MD5_CHECKSUM && sub.data.len() == 16 {
                    let mut m = [0u8; 16];
                    m.copy_from_slice(sub.data);
                    return Some(m);
                }
            }
        }
    }
    None
}

// ─── HEADER & METADATA PARSERS ──────────────────────────────────────────────

fn parse_wavpack_header_bundle_inner<R: Read + Seek>(
    reader: &mut R,
    include_picture: bool,
    parse_tags: bool,
) -> Result<FlacHeaderMetadataBundle, String> {
    let file_len = reader
        .seek(SeekFrom::End(0))
        .map_err(|e| format!("WavPackHeaderError: {e}"))?;
    reader
        .seek(SeekFrom::Start(0))
        .map_err(|e| format!("WavPackHeaderError: {e}"))?;

    let mut raw_hdr = [0u8; WV_HEADER_BYTES];
    if read_up_to(reader, &mut raw_hdr).map_err(|e| format!("WavPackHeaderError: {e}"))?
        != WV_HEADER_BYTES
    {
        return Err("WavPackHeaderError: truncated wvpk header".to_string());
    }

    let hdr0 = WavpackBlockHeader::parse(&raw_hdr)?;
    let payload_len = hdr0.payload_bytes();
    let block0_end = (WV_HEADER_BYTES as u64) + (payload_len as u64);
    if block0_end > file_len {
        return Err("WavPackHeaderError: block 0 extends past end of file".to_string());
    }

    let mut payload = vec![0u8; payload_len];
    if read_up_to(reader, &mut payload).map_err(|e| format!("WavPackHeaderError: {e}"))?
        != payload_len
    {
        return Err("WavPackHeaderError: truncated block 0 payload".to_string());
    }
    let subs = parse_sub_blocks(&payload)?;

    let mut channels = hdr0.block_channels();
    let mut custom_sr: Option<u32> = None;
    let mut md5_bytes = [0u8; 16];
    let mut has_md5 = false;

    for sub in &subs {
        match sub.func_id {
            ID_CHANNEL_INFO => {
                if let Some(ch) = parse_channel_info_sub(sub.data) {
                    channels = ch;
                }
            }
            ID_SAMPLE_RATE => {
                custom_sr = parse_sample_rate_sub(sub.data);
            }
            ID_MD5_CHECKSUM if sub.data.len() == 16 => {
                md5_bytes.copy_from_slice(sub.data);
                has_md5 = true;
            }
            _ => {}
        }
    }

    let sr_idx = ((hdr0.flags & SRATE_MASK) >> SRATE_LSB) as usize;
    let sample_rate = if sr_idx < WAVPACK_SAMPLE_RATES.len() {
        WAVPACK_SAMPLE_RATES[sr_idx]
    } else {
        custom_sr.ok_or_else(|| {
            "WavPackHeaderError: missing ID_SAMPLE_RATE sub-block for custom rate".to_string()
        })?
    };
    if sample_rate == 0 || sample_rate > MAX_SAMPLE_RATE {
        return Err(format!(
            "WavPackHeaderError: unsupported sample rate {sample_rate} Hz"
        ));
    }

    let bps = hdr0.bytes_per_sample() * 8;
    let is_float_pcm = (hdr0.flags & FLAG_FLOAT_DATA) != 0;
    if is_float_pcm && bps != 32 {
        return Err(format!(
            "WavPackHeaderError: unsupported float bit depth {bps}"
        ));
    }

    let (audio_end, tags, pictures) = if parse_tags || include_picture {
        parse_apev2_tags_and_pictures(reader, file_len, include_picture, MAX_FLAC_IMAGE_BYTES)
    } else {
        let ae = locate_apev2_and_id3v1(reader, file_len)
            .map(|(ae, _, _)| ae)
            .unwrap_or(file_len);
        (ae, FlacVorbisTags::default(), Vec::new())
    };

    if !has_md5 {
        if let Some(tail_md5) = find_md5_in_tail_window(reader, block0_end, audio_end) {
            md5_bytes = tail_md5;
        }
    }

    let album_tag = (!tags.album.is_empty()).then(|| tags.album.clone());
    let header = ParsedFlacHeader {
        sample_rate,
        channels,
        bits_per_sample: bps,
        total_samples: hdr0.total_samples.unwrap_or(0),
        md5_bytes,
        vendor: None,
        album_tag,
        audio_data_offset: 0,
        format: AudioFormat::WavPack,
        is_float_pcm,
        md5_supported: true,
        audio_data_bytes: audio_end,
        pcm_layout: PcmStreamLayout::WavPack,
        wavpack_hybrid: (hdr0.flags & FLAG_HYBRID) != 0,
        wvc_path: None,
    };

    let _ = reader.seek(SeekFrom::Start(0));

    Ok(FlacHeaderMetadataBundle {
        header,
        tags,
        first_picture: pictures.into_iter().next(),
    })
}

pub fn parse_wavpack_header_reader<R: Read + Seek>(
    reader: &mut R,
) -> Result<ParsedFlacHeader, String> {
    parse_wavpack_header_bundle_inner(reader, false, true).map(|b| b.header)
}

pub fn parse_wavpack_header_bundle_reader<R: Read + Seek>(
    reader: &mut R,
    include_picture: bool,
) -> Result<FlacHeaderMetadataBundle, String> {
    parse_wavpack_header_bundle_inner(reader, include_picture, true)
}

pub fn read_wavpack_tags_reader<R: Read + Seek>(reader: &mut R) -> Option<FlacVorbisTags> {
    let file_len = reader.seek(SeekFrom::End(0)).ok()?;
    let (_, tags, _) = parse_apev2_tags_and_pictures(reader, file_len, false, 0);
    let _ = reader.seek(SeekFrom::Start(0));
    let any = !tags.title.is_empty()
        || !tags.artist.is_empty()
        || !tags.album_artist.is_empty()
        || !tags.album.is_empty()
        || !tags.date.is_empty()
        || !tags.track_number.is_empty()
        || !tags.disc_number.is_empty();
    any.then_some(tags)
}

pub fn read_wavpack_pictures_reader<R: Read + Seek>(
    reader: &mut R,
    max_bytes: usize,
) -> Vec<FlacPicture> {
    let Ok(file_len) = reader.seek(SeekFrom::End(0)) else {
        return Vec::new();
    };
    let (_, _, pics) = parse_apev2_tags_and_pictures(reader, file_len, true, max_bytes);
    let _ = reader.seek(SeekFrom::Start(0));
    pics
}

// ─── LSB-FIRST WAVPACK BITSTREAM READER ─────────────────────────────────────

struct WvBitReader<'a> {
    data: &'a [u8],
    pos: usize,
    sr: u32,
    bc: u32,
}

impl<'a> WvBitReader<'a> {
    #[inline]
    fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            pos: 0,
            sr: 0,
            bc: 0,
        }
    }

    #[inline]
    fn refill(&mut self) {
        while self.bc <= 24 && self.pos < self.data.len() {
            self.sr |= (self.data[self.pos] as u32) << self.bc;
            self.bc += 8;
            self.pos += 1;
        }
    }

    #[inline]
    fn get_bit(&mut self) -> u32 {
        if self.bc == 0 {
            if self.pos < self.data.len() {
                self.sr = self.data[self.pos] as u32;
                self.bc = 8;
                self.pos += 1;
            } else {
                return 0;
            }
        }
        let bit = self.sr & 1;
        self.sr >>= 1;
        self.bc -= 1;
        bit
    }

    #[inline]
    fn get_bits(&mut self, n: u32) -> u32 {
        if n == 0 {
            return 0;
        }
        if n >= 32 {
            let lo = self.get_bits(16);
            let hi = self.get_bits(16);
            return lo | (hi << 16);
        }
        if n > 24 {
            let lo = self.get_bits(16);
            let hi = self.get_bits(n - 16);
            return lo | (hi << 16);
        }
        self.refill();
        if self.bc < n {
            // Pad remaining bits with 0 on stream end.
            let mask = (1u32 << n) - 1;
            let val = self.sr & mask;
            self.sr = 0;
            self.bc = 0;
            return val;
        }
        let mask = (1u32 << n) - 1;
        let val = self.sr & mask;
        self.sr >>= n;
        self.bc -= n;
        val
    }
}

// ─── ENTROPY & DECORRELATION DECODER ────────────────────────────────────────

#[derive(Clone, Copy, Default)]
struct EntropyChan {
    median: [u32; 3],
    slow_level: i32,
    error_limit: u32,
}

#[derive(Clone, Copy, Default)]
struct DecorrPass {
    term: i8,
    delta: i32,
    weight_a: i32,
    weight_b: i32,
    samples_a: [i32; 8],
    samples_b: [i32; 8],
}

#[derive(Clone, Copy, Default)]
struct Int32Info {
    sent_bits: u8,
    zeros: u8,
    ones: u8,
    dups: u8,
}

#[derive(Clone, Copy, Default)]
struct FloatInfo {
    flags: u8,
    shift: u8,
    max_exp: u8,
    _norm_exp: u8,
}

#[inline]
fn get_med(c: &EntropyChan, idx: usize) -> u32 {
    (c.median[idx] >> 4) + 1
}

#[inline]
fn inc_med0(c: &mut EntropyChan) {
    let delta = ((u64::from(c.median[0]) + 128) >> 7) * 5;
    c.median[0] = u64::from(c.median[0])
        .saturating_add(delta)
        .min(u64::from(u32::MAX)) as u32;
}

#[inline]
fn dec_med0(c: &mut EntropyChan) {
    let delta = (((u64::from(c.median[0]) + 126) >> 7) * 2).min(u64::from(u32::MAX)) as u32;
    c.median[0] = c.median[0].saturating_sub(delta);
}

#[inline]
fn inc_med1(c: &mut EntropyChan) {
    let delta = ((u64::from(c.median[1]) + 64) >> 6) * 5;
    c.median[1] = u64::from(c.median[1])
        .saturating_add(delta)
        .min(u64::from(u32::MAX)) as u32;
}

#[inline]
fn dec_med1(c: &mut EntropyChan) {
    let delta = (((u64::from(c.median[1]) + 62) >> 6) * 2).min(u64::from(u32::MAX)) as u32;
    c.median[1] = c.median[1].saturating_sub(delta);
}

#[inline]
fn inc_med2(c: &mut EntropyChan) {
    let delta = ((u64::from(c.median[2]) + 32) >> 5) * 5;
    c.median[2] = u64::from(c.median[2])
        .saturating_add(delta)
        .min(u64::from(u32::MAX)) as u32;
}

#[inline]
fn dec_med2(c: &mut EntropyChan) {
    let delta = (((u64::from(c.median[2]) + 30) >> 5) * 2).min(u64::from(u32::MAX)) as u32;
    c.median[2] = c.median[2].saturating_sub(delta);
}

#[inline]
fn read_code(bs: &mut WvBitReader<'_>, maxcode: u32) -> u32 {
    if maxcode == 0 {
        return 0;
    }
    let bitcount = 32 - maxcode.leading_zeros();
    let extras = (1u64 << bitcount) - (maxcode as u64) - 1;
    let mut code = bs.get_bits(bitcount - 1);
    if (code as u64) >= extras {
        code = ((code << 1) | bs.get_bit()).wrapping_sub(extras as u32);
    }
    code
}

#[inline]
fn read_ones_count(bs: &mut WvBitReader<'_>) -> Result<u32, FlacIoError> {
    let mut ones = 0u32;
    while ones < 16 && bs.get_bit() != 0 {
        ones += 1;
    }
    if ones == 16 {
        if bs.get_bit() != 0 {
            return Err(FlacIoError::Decode(
                "WavPack bitstream error: missing unary escape separator".to_string(),
            ));
        }
        let mut cbits = 0u32;
        while cbits < 33 && bs.get_bit() != 0 {
            cbits += 1;
        }
        if cbits == 33 {
            return Err(FlacIoError::Decode(
                "WavPack bitstream error: invalid unary escape".to_string(),
            ));
        }
        if cbits < 2 {
            ones += cbits;
        } else {
            let extra = (1u32 << (cbits - 1)) | bs.get_bits(cbits - 1);
            ones = ones.saturating_add(extra);
        }
    }
    Ok(ones)
}

#[inline]
fn read_zero_run(bs: &mut WvBitReader<'_>) -> Result<u32, FlacIoError> {
    let mut cbits = 0u32;
    while cbits < 33 && bs.get_bit() != 0 {
        cbits += 1;
    }
    if cbits == 33 {
        return Err(FlacIoError::Decode(
            "WavPack bitstream error: invalid zero-run escape".to_string(),
        ));
    }
    if cbits < 2 {
        Ok(cbits)
    } else {
        Ok((1u32 << (cbits - 1)) | bs.get_bits(cbits - 1))
    }
}

#[inline]
fn restore_weight(w: i8) -> i32 {
    let mut res = (w as i32) << 3;
    if res > 0 {
        res += (res + 64) >> 7;
    }
    res
}

#[inline]
fn apply_weight(weight: i32, sample: i64) -> i64 {
    ((weight as i64).wrapping_mul(sample).wrapping_add(512)) >> 10
}

#[inline]
fn update_weight(weight: &mut i32, delta: i32, source: i64, result: i64) {
    if source != 0 && result != 0 {
        if (source ^ result) < 0 {
            *weight -= delta;
        } else {
            *weight += delta;
        }
    }
}

#[inline]
fn update_weight_clip(weight: &mut i32, delta: i32, source: i64, result: i64) {
    if source != 0 && result != 0 {
        if (source ^ result) < 0 {
            *weight = (*weight - delta).max(-1024);
        } else {
            *weight = (*weight + delta).min(1024);
        }
    }
}

const SLS: i32 = 6;
const SLO: i32 = 1 << (SLS - 1);

#[inline]
fn update_error_limit(
    flags: u32,
    mono: bool,
    c: &mut [EntropyChan; 2],
    bitrate_acc: &mut [i32; 2],
    bitrate_delta: &[i32; 2],
) {
    bitrate_acc[0] = bitrate_acc[0].wrapping_add(bitrate_delta[0]);
    let mut bitrate_0 = bitrate_acc[0] >> 16;

    if mono {
        if (flags & FLAG_HYBRID_BITRATE) != 0 {
            let slow_log_0 = (c[0].slow_level + SLO) >> SLS;
            c[0].error_limit = if slow_log_0 - bitrate_0 > -0x100 {
                wp_exp2s(slow_log_0 - bitrate_0 + 0x100).max(0) as u32
            } else {
                0
            };
        } else {
            c[0].error_limit = if bitrate_0 > 0 {
                wp_exp2s(bitrate_0).max(0) as u32
            } else {
                0
            };
        }
    } else {
        bitrate_acc[1] = bitrate_acc[1].wrapping_add(bitrate_delta[1]);
        let mut bitrate_1 = bitrate_acc[1] >> 16;

        if (flags & FLAG_HYBRID_BITRATE) != 0 {
            let slow_log_0 = (c[0].slow_level + SLO) >> SLS;
            let slow_log_1 = (c[1].slow_level + SLO) >> SLS;

            if (flags & FLAG_HYBRID_BALANCE) != 0 {
                let balance = (slow_log_1 - slow_log_0 + bitrate_1 + 1) >> 1;
                if balance > bitrate_0 {
                    bitrate_1 = bitrate_0 * 2;
                    bitrate_0 = 0;
                } else if -balance > bitrate_0 {
                    bitrate_0 *= 2;
                    bitrate_1 = 0;
                } else {
                    bitrate_0 += balance;
                    bitrate_1 -= balance;
                }
            }

            c[0].error_limit = if slow_log_0 - bitrate_0 > -0x100 {
                wp_exp2s(slow_log_0 - bitrate_0 + 0x100).max(0) as u32
            } else {
                0
            };
            c[1].error_limit = if slow_log_1 - bitrate_1 > -0x100 {
                wp_exp2s(slow_log_1 - bitrate_1 + 0x100).max(0) as u32
            } else {
                0
            };
        } else {
            c[0].error_limit = if bitrate_0 > 0 {
                wp_exp2s(bitrate_0).max(0) as u32
            } else {
                0
            };
            c[1].error_limit = if bitrate_1 > 0 {
                wp_exp2s(bitrate_1).max(0) as u32
            } else {
                0
            };
        }
    }
}

#[inline]
fn decode_lossless_word(
    bs: &mut WvBitReader<'_>,
    c: &mut EntropyChan,
    holding_zero: &mut bool,
    holding_one: &mut bool,
) -> Result<i32, FlacIoError> {
    let mut ones_count = if *holding_zero {
        *holding_zero = false;
        0
    } else {
        let raw = read_ones_count(bs)?;
        let count = if *holding_one {
            *holding_one = (raw & 1) != 0;
            (raw >> 1) + 1
        } else {
            *holding_one = (raw & 1) != 0;
            raw >> 1
        };
        *holding_zero = !*holding_one;
        count
    };

    let (low, high) = match ones_count {
        0 => {
            let h = get_med(c, 0) - 1;
            dec_med0(c);
            (0, h)
        }
        1 => {
            let l = get_med(c, 0);
            let h = l.saturating_add(get_med(c, 1) - 1);
            inc_med0(c);
            dec_med1(c);
            (l, h)
        }
        2 => {
            let l = get_med(c, 0).saturating_add(get_med(c, 1));
            let h = l.saturating_add(get_med(c, 2) - 1);
            inc_med0(c);
            inc_med1(c);
            dec_med2(c);
            (l, h)
        }
        _ => {
            let l = get_med(c, 0)
                .saturating_add(get_med(c, 1))
                .saturating_add((ones_count - 2).saturating_mul(get_med(c, 2)));
            let h = l.saturating_add(get_med(c, 2) - 1);
            inc_med0(c);
            inc_med1(c);
            inc_med2(c);
            (l, h)
        }
    };

    ones_count = low.wrapping_add(read_code(bs, high.saturating_sub(low)));
    if bs.get_bit() != 0 {
        Ok((!ones_count) as i32)
    } else {
        Ok(ones_count as i32)
    }
}

#[inline]
fn decode_hybrid_word(
    wv_bs: &mut WvBitReader<'_>,
    mut wvc_bs: Option<&mut WvBitReader<'_>>,
    c: &mut EntropyChan,
    holding_zero: &mut bool,
    holding_one: &mut bool,
) -> Result<i32, FlacIoError> {
    let ones_count = if *holding_zero {
        *holding_zero = false;
        0
    } else {
        let raw = read_ones_count(wv_bs)?;
        let count = if *holding_one {
            *holding_one = (raw & 1) != 0;
            (raw >> 1) + 1
        } else {
            *holding_one = (raw & 1) != 0;
            raw >> 1
        };
        *holding_zero = !*holding_one;
        count
    };

    let (mut low, mut high) = match ones_count {
        0 => {
            let h = get_med(c, 0) - 1;
            dec_med0(c);
            (0, h)
        }
        1 => {
            let l = get_med(c, 0);
            let h = l.saturating_add(get_med(c, 1) - 1);
            inc_med0(c);
            dec_med1(c);
            (l, h)
        }
        2 => {
            let l = get_med(c, 0).saturating_add(get_med(c, 1));
            let h = l.saturating_add(get_med(c, 2) - 1);
            inc_med0(c);
            inc_med1(c);
            dec_med2(c);
            (l, h)
        }
        _ => {
            let l = get_med(c, 0)
                .saturating_add(get_med(c, 1))
                .saturating_add((ones_count - 2).saturating_mul(get_med(c, 2)));
            let h = l.saturating_add(get_med(c, 2) - 1);
            inc_med0(c);
            inc_med1(c);
            inc_med2(c);
            (l, h)
        }
    };

    let mid = if c.error_limit == 0 {
        low.wrapping_add(read_code(wv_bs, high.saturating_sub(low)))
    } else {
        let mut m = ((u64::from(low) + u64::from(high) + 1) >> 1) as u32;
        while high.saturating_sub(low) > c.error_limit {
            if wv_bs.get_bit() != 0 {
                low = m;
            } else {
                high = m - 1;
            }
            m = ((u64::from(low) + u64::from(high) + 1) >> 1) as u32;
        }
        c.slow_level -= (c.slow_level + SLO) >> SLS;
        c.slow_level += wp_log2(m);
        m
    };

    let code = if c.error_limit != 0 {
        if let Some(ref mut wvc) = wvc_bs {
            low.wrapping_add(read_code(wvc, high.saturating_sub(low)))
        } else {
            mid
        }
    } else {
        mid
    };

    if mid != 0 && wv_bs.get_bit() != 0 {
        Ok(code.wrapping_neg() as i32)
    } else {
        Ok(code as i32)
    }
}

struct ParsedSubBlocks<'a> {
    terms: [DecorrPass; MAX_DECORR_TERMS],
    num_terms: usize,
    entropy: [EntropyChan; 2],
    bitrate_acc: [i32; 2],
    bitrate_delta: [i32; 2],
    int32_info: Int32Info,
    float_info: FloatInfo,
    wv_bitstream: &'a [u8],
    wvx_bitstream: &'a [u8],
}

fn parse_audio_block_subs<'a>(
    hdr: &WavpackBlockHeader,
    subs: &[SubBlock<'a>],
) -> Result<ParsedSubBlocks<'a>, FlacIoError> {
    let mono_data = hdr.is_mono_data();
    let nch = if mono_data { 1 } else { 2 };

    let mut terms_raw: Option<&[u8]> = None;
    let mut weights_raw: Option<&[u8]> = None;
    let mut samples_raw: Option<&[u8]> = None;
    let mut entropy_raw: Option<&[u8]> = None;
    let mut hybrid_raw: Option<&[u8]> = None;
    let mut float_raw: Option<&[u8]> = None;
    let mut int32_raw: Option<&[u8]> = None;
    let mut wv_bitstream: &'a [u8] = &[];
    let mut wvx_bitstream: &'a [u8] = &[];

    for sub in subs {
        match sub.func_id {
            ID_DECORR_TERMS => terms_raw = Some(sub.data),
            ID_DECORR_WEIGHTS => weights_raw = Some(sub.data),
            ID_DECORR_SAMPLES => samples_raw = Some(sub.data),
            ID_ENTROPY_VARS => entropy_raw = Some(sub.data),
            ID_HYBRID_PROFILE => hybrid_raw = Some(sub.data),
            ID_FLOAT_INFO => float_raw = Some(sub.data),
            ID_INT32_INFO => int32_raw = Some(sub.data),
            ID_WV_BITSTREAM => wv_bitstream = sub.data,
            ID_WVX_BITSTREAM => wvx_bitstream = sub.data,
            _ => {}
        }
    }

    let mut terms = [DecorrPass::default(); MAX_DECORR_TERMS];
    let num_terms = terms_raw.map_or(0, |d| d.len());
    if num_terms > MAX_DECORR_TERMS {
        return Err(FlacIoError::Decode(format!(
            "WavPackDecodeError: decorrelation pass count {num_terms} exceeds {MAX_DECORR_TERMS}"
        )));
    }

    if let Some(tr) = terms_raw {
        for idx in 0..num_terms {
            let b = tr[idx];
            let term = ((b & 0x1F) as i8) - 5;
            let delta = (b >> 5) as i32;
            let valid_term = matches!(term, 1..=8 | 17 | 18) || (!mono_data && matches!(term, -3..=-1));
            if !valid_term {
                return Err(FlacIoError::Decode(format!(
                    "WavPackDecodeError: invalid decorrelation term {term}"
                )));
            }
            // Passes are stored in reverse decode order in sub-blocks.
            let dst = num_terms - 1 - idx;
            terms[dst].term = term;
            terms[dst].delta = delta;
        }
    }

    if let Some(wr) = weights_raw {
        let mut p = 0usize;
        for idx in 0..num_terms {
            let dst = num_terms - 1 - idx;
            if p < wr.len() {
                terms[dst].weight_a = restore_weight(wr[p] as i8);
                p += 1;
            }
            if !mono_data && p < wr.len() {
                terms[dst].weight_b = restore_weight(wr[p] as i8);
                p += 1;
            }
        }
    }

    if let Some(sr) = samples_raw {
        let mut p = 0usize;
        for idx in 0..num_terms {
            let dst = num_terms - 1 - idx;
            let term = terms[dst].term;
            if term > 8 {
                if p + 2 <= sr.len() {
                    let v = i16::from_le_bytes([sr[p], sr[p + 1]]) as i32;
                    terms[dst].samples_a[0] = wp_exp2s(v);
                    p += 2;
                }
                if p + 2 <= sr.len() {
                    let v = i16::from_le_bytes([sr[p], sr[p + 1]]) as i32;
                    terms[dst].samples_a[1] = wp_exp2s(v);
                    p += 2;
                }
                if !mono_data {
                    if p + 2 <= sr.len() {
                        let v = i16::from_le_bytes([sr[p], sr[p + 1]]) as i32;
                        terms[dst].samples_b[0] = wp_exp2s(v);
                        p += 2;
                    }
                    if p + 2 <= sr.len() {
                        let v = i16::from_le_bytes([sr[p], sr[p + 1]]) as i32;
                        terms[dst].samples_b[1] = wp_exp2s(v);
                        p += 2;
                    }
                }
            } else if term < 0 {
                if p + 2 <= sr.len() {
                    let v = i16::from_le_bytes([sr[p], sr[p + 1]]) as i32;
                    terms[dst].samples_a[0] = wp_exp2s(v);
                    p += 2;
                }
                if p + 2 <= sr.len() {
                    let v = i16::from_le_bytes([sr[p], sr[p + 1]]) as i32;
                    terms[dst].samples_b[0] = wp_exp2s(v);
                    p += 2;
                }
            } else {
                for m in 0..(term as usize) {
                    if p + 2 <= sr.len() {
                        let v = i16::from_le_bytes([sr[p], sr[p + 1]]) as i32;
                        terms[dst].samples_a[m] = wp_exp2s(v);
                        p += 2;
                    }
                    if !mono_data && p + 2 <= sr.len() {
                        let v = i16::from_le_bytes([sr[p], sr[p + 1]]) as i32;
                        terms[dst].samples_b[m] = wp_exp2s(v);
                        p += 2;
                    }
                }
            }
        }
    }

    let mut entropy = [EntropyChan::default(); 2];
    if let Some(er) = entropy_raw {
        let mut p = 0usize;
        for ch in 0..nch {
            for m in 0..3 {
                if p + 2 <= er.len() {
                    let v = u16::from_le_bytes([er[p], er[p + 1]]) as i32;
                    entropy[ch].median[m] = wp_exp2s(v).max(0) as u32;
                    p += 2;
                }
            }
        }
    }

    let mut bitrate_acc = [0i32; 2];
    let mut bitrate_delta = [0i32; 2];
    if let Some(hr) = hybrid_raw {
        let mut p = 0usize;
        if (hdr.flags & FLAG_HYBRID_BITRATE) != 0 {
            for ch in 0..nch {
                if p + 2 <= hr.len() {
                    let v = u16::from_le_bytes([hr[p], hr[p + 1]]) as i32;
                    entropy[ch].slow_level = wp_exp2s(v);
                    p += 2;
                }
            }
        }
        for ch in 0..nch {
            if p + 2 <= hr.len() {
                let v = u16::from_le_bytes([hr[p], hr[p + 1]]) as i32;
                bitrate_acc[ch] = v << 16;
                p += 2;
            }
        }
        for ch in 0..nch {
            if p + 2 <= hr.len() {
                let v = i16::from_le_bytes([hr[p], hr[p + 1]]) as i32;
                bitrate_delta[ch] = wp_exp2s(v);
                p += 2;
            }
        }
    }

    let mut int32_info = Int32Info::default();
    if let Some(ir) = int32_raw {
        if ir.len() >= 4 {
            int32_info = Int32Info {
                sent_bits: ir[0],
                zeros: ir[1],
                ones: ir[2],
                dups: ir[3],
            };
        }
    }

    let mut float_info = FloatInfo::default();
    if let Some(fr) = float_raw {
        if fr.len() >= 4 {
            float_info = FloatInfo {
                flags: fr[0],
                shift: fr[1],
                max_exp: fr[2],
                _norm_exp: fr[3],
            };
        }
    }

    Ok(ParsedSubBlocks {
        terms,
        num_terms,
        entropy,
        bitrate_acc,
        bitrate_delta,
        int32_info,
        float_info,
        wv_bitstream,
        wvx_bitstream,
    })
}

fn decorrelate_mono(terms: &mut [DecorrPass], ch0: &mut [i32], n_frames: usize) {
    for dpp in terms.iter_mut() {
        let term = dpp.term;
        let delta = dpp.delta;
        let mut weight = dpp.weight_a;
        match term {
            18 => {
                let mut s0 = dpp.samples_a[0] as i64;
                let mut s1 = dpp.samples_a[1] as i64;
                for i in 0..n_frames {
                    let sam = (3 * s0 - s1) >> 1;
                    let res = ch0[i] as i64;
                    let out = res + apply_weight(weight, sam);
                    ch0[i] = out as i32;
                    s1 = s0;
                    s0 = out;
                    update_weight(&mut weight, delta, sam, res);
                }
                dpp.samples_a[0] = s0 as i32;
                dpp.samples_a[1] = s1 as i32;
            }
            17 => {
                let mut s0 = dpp.samples_a[0] as i64;
                let mut s1 = dpp.samples_a[1] as i64;
                for i in 0..n_frames {
                    let sam = 2 * s0 - s1;
                    let res = ch0[i] as i64;
                    let out = res + apply_weight(weight, sam);
                    ch0[i] = out as i32;
                    s1 = s0;
                    s0 = out;
                    update_weight(&mut weight, delta, sam, res);
                }
                dpp.samples_a[0] = s0 as i32;
                dpp.samples_a[1] = s1 as i32;
            }
            1..=8 => {
                let mut m = 0usize;
                let mut k = (term as usize) & 7;
                for i in 0..n_frames {
                    let sam = dpp.samples_a[m] as i64;
                    let res = ch0[i] as i64;
                    let out = res + apply_weight(weight, sam);
                    ch0[i] = out as i32;
                    dpp.samples_a[k] = out as i32;
                    update_weight(&mut weight, delta, sam, res);
                    m = (m + 1) & 7;
                    k = (k + 1) & 7;
                }
            }
            _ => {}
        }
        dpp.weight_a = weight;
    }
}

fn decorrelate_stereo(
    terms: &mut [DecorrPass],
    ch0: &mut [i32],
    ch1: &mut [i32],
    n_frames: usize,
) {
    for dpp in terms.iter_mut() {
        let term = dpp.term;
        let delta = dpp.delta;
        let mut wa = dpp.weight_a;
        let mut wb = dpp.weight_b;
        match term {
            18 => {
                let mut a0 = dpp.samples_a[0] as i64;
                let mut a1 = dpp.samples_a[1] as i64;
                let mut b0 = dpp.samples_b[0] as i64;
                let mut b1 = dpp.samples_b[1] as i64;
                for i in 0..n_frames {
                    let sam_a = (3 * a0 - a1) >> 1;
                    let sam_b = (3 * b0 - b1) >> 1;
                    let res_a = ch0[i] as i64;
                    let res_b = ch1[i] as i64;
                    let out_a = res_a + apply_weight(wa, sam_a);
                    let out_b = res_b + apply_weight(wb, sam_b);
                    ch0[i] = out_a as i32;
                    ch1[i] = out_b as i32;
                    a1 = a0;
                    a0 = out_a;
                    b1 = b0;
                    b0 = out_b;
                    update_weight(&mut wa, delta, sam_a, res_a);
                    update_weight(&mut wb, delta, sam_b, res_b);
                }
            }
            17 => {
                let mut a0 = dpp.samples_a[0] as i64;
                let mut a1 = dpp.samples_a[1] as i64;
                let mut b0 = dpp.samples_b[0] as i64;
                let mut b1 = dpp.samples_b[1] as i64;
                for i in 0..n_frames {
                    let sam_a = 2 * a0 - a1;
                    let sam_b = 2 * b0 - b1;
                    let res_a = ch0[i] as i64;
                    let res_b = ch1[i] as i64;
                    let out_a = res_a + apply_weight(wa, sam_a);
                    let out_b = res_b + apply_weight(wb, sam_b);
                    ch0[i] = out_a as i32;
                    ch1[i] = out_b as i32;
                    a1 = a0;
                    a0 = out_a;
                    b1 = b0;
                    b0 = out_b;
                    update_weight(&mut wa, delta, sam_a, res_a);
                    update_weight(&mut wb, delta, sam_b, res_b);
                }
            }
            1..=8 => {
                let mut m = 0usize;
                let mut k = (term as usize) & 7;
                for i in 0..n_frames {
                    let sam_a = dpp.samples_a[m] as i64;
                    let sam_b = dpp.samples_b[m] as i64;
                    let res_a = ch0[i] as i64;
                    let res_b = ch1[i] as i64;
                    let out_a = res_a + apply_weight(wa, sam_a);
                    let out_b = res_b + apply_weight(wb, sam_b);
                    ch0[i] = out_a as i32;
                    ch1[i] = out_b as i32;
                    dpp.samples_a[k] = out_a as i32;
                    dpp.samples_b[k] = out_b as i32;
                    update_weight(&mut wa, delta, sam_a, res_a);
                    update_weight(&mut wb, delta, sam_b, res_b);
                    m = (m + 1) & 7;
                    k = (k + 1) & 7;
                }
            }
            -1 => {
                let mut prev_r = dpp.samples_a[0] as i64;
                for i in 0..n_frames {
                    let res_a = ch0[i] as i64;
                    let res_b = ch1[i] as i64;
                    let out_a = res_a + apply_weight(wa, prev_r);
                    let out_b = res_b + apply_weight(wb, out_a);
                    ch0[i] = out_a as i32;
                    ch1[i] = out_b as i32;
                    update_weight_clip(&mut wa, delta, prev_r, res_a);
                    update_weight_clip(&mut wb, delta, out_a, res_b);
                    prev_r = out_b;
                }
            }
            -2 => {
                let mut prev_l = dpp.samples_b[0] as i64;
                for i in 0..n_frames {
                    let res_a = ch0[i] as i64;
                    let res_b = ch1[i] as i64;
                    let out_b = res_b + apply_weight(wb, prev_l);
                    let out_a = res_a + apply_weight(wa, out_b);
                    ch0[i] = out_a as i32;
                    ch1[i] = out_b as i32;
                    update_weight_clip(&mut wb, delta, prev_l, res_b);
                    update_weight_clip(&mut wa, delta, out_b, res_a);
                    prev_l = out_a;
                }
            }
            -3 => {
                let mut prev_r = dpp.samples_a[0] as i64;
                let mut prev_l = dpp.samples_b[0] as i64;
                for i in 0..n_frames {
                    let res_a = ch0[i] as i64;
                    let res_b = ch1[i] as i64;
                    let out_a = res_a + apply_weight(wa, prev_r);
                    let out_b = res_b + apply_weight(wb, prev_l);
                    ch0[i] = out_a as i32;
                    ch1[i] = out_b as i32;
                    update_weight_clip(&mut wa, delta, prev_r, res_a);
                    update_weight_clip(&mut wb, delta, prev_l, res_b);
                    prev_r = out_b;
                    prev_l = out_a;
                }
            }
            _ => {}
        }
        dpp.weight_a = wa;
        dpp.weight_b = wb;
    }
}

#[inline]
fn fixup_int32_sample(mut s: i32, info: &Int32Info, wvx: &mut WvBitReader<'_>) -> i32 {
    if info.sent_bits > 0 {
        let sb = info.sent_bits as u32;
        let extra = wvx.get_bits(sb);
        s = ((s as u32).wrapping_shl(sb) | extra) as i32;
    }
    if info.zeros > 0 {
        s = ((s as u32).wrapping_shl(info.zeros as u32)) as i32;
    } else if info.ones > 0 {
        let sh = info.ones as u32;
        let mask = if sh >= 32 { u32::MAX } else { (1u32 << sh) - 1 };
        s = ((s as u32).wrapping_shl(sh) | mask) as i32;
    } else if info.dups > 0 {
        let sh = info.dups as u32;
        let mask = if (s & 1) != 0 {
            if sh >= 32 {
                u32::MAX
            } else {
                (1u32 << sh) - 1
            }
        } else {
            0
        };
        s = ((s as u32).wrapping_shl(sh) | mask) as i32;
    }
    s
}

#[inline]
fn reconstruct_float_sample(value: i32, info: &FloatInfo, wvx: &mut WvBitReader<'_>) -> f32 {
    if value == 0 {
        let mut sign = 0u32;
        let mut exp = 0u32;
        let mut mant = 0u32;
        if (info.flags & FLOAT_ZEROS_SENT) != 0 && wvx.get_bit() != 0 {
            mant = wvx.get_bits(23);
            if info.max_exp >= 25 {
                exp = wvx.get_bits(8);
            }
            sign = wvx.get_bit();
        } else if (info.flags & FLOAT_NEG_ZEROS) != 0 {
            sign = wvx.get_bit();
        }
        return f32::from_bits((sign << 31) | (exp << 23) | mant);
    }

    let sign = if value < 0 { 1u32 } else { 0u32 };
    let mut mag = value.unsigned_abs();
    let mut exp = info.max_exp as i32;

    if mag >= 0x100_0000 {
        if (info.flags & FLOAT_EXCEPTIONS) != 0 && wvx.get_bit() != 0 {
            exp = 255;
        } else if exp < 254 {
            exp += 1;
            mag >>= 1;
        }
        return f32::from_bits((sign << 31) | ((exp as u32) << 23) | (mag & 0x7F_FFFF));
    }

    if info.shift > 0 {
        let sh = info.shift as u32;
        mag = mag.wrapping_shl(sh);
        let mask = if sh >= 32 { u32::MAX } else { (1u32 << sh) - 1 };
        if (info.flags & FLOAT_SHIFT_ONES) != 0 {
            mag |= mask;
        } else if (info.flags & FLOAT_SHIFT_SAME) != 0 {
            if 1u32.checked_shl(sh).is_some_and(|b| (mag & b) != 0) {
                mag |= mask;
            }
        } else if (info.flags & FLOAT_SHIFT_SENT) != 0 {
            mag |= wvx.get_bits(sh);
        }
    }

    let mut shift_count = 0u32;
    while (mag & 0x80_0000) == 0 && exp > 0 {
        exp -= 1;
        if exp > 0 {
            mag <<= 1;
        }
        shift_count += 1;
    }

    if shift_count > 0 {
        let mask = if shift_count >= 32 {
            u32::MAX
        } else {
            (1u32 << shift_count) - 1
        };
        if (info.flags & FLOAT_SHIFT_ONES) != 0 {
            mag |= mask;
        } else if (info.flags & FLOAT_SHIFT_SAME) != 0 {
            if 1u32.checked_shl(shift_count).is_some_and(|b| (mag & b) != 0) {
                mag |= mask;
            }
        } else if (info.flags & FLOAT_SHIFT_SENT) != 0 {
            mag |= wvx.get_bits(shift_count);
        }
    }

    let bits = (sign << 31) | (((exp.clamp(0, 255)) as u32) << 23) | (mag & 0x7F_FFFF);
    f32::from_bits(bits)
}

struct BlockDecodeOut<'a> {
    ch0: &'a mut Vec<i32>,
    ch1: &'a mut Vec<i32>,
    f0: Option<&'a mut Vec<f32>>,
    f1: Option<&'a mut Vec<f32>>,
}

fn decode_wavpack_block_channels(
    hdr: &WavpackBlockHeader,
    payload: &[u8],
    wvc_payload: Option<&[u8]>,
    expected_crc: u32,
    out: BlockDecodeOut<'_>,
) -> Result<(), FlacIoError> {
    let out_ch0 = out.ch0;
    let out_ch1 = out.ch1;
    let out_f0 = out.f0;
    let out_f1 = out.f1;
    let n_frames = hdr.block_samples as usize;
    let subs = parse_sub_blocks(payload).map_err(FlacIoError::Decode)?;
    let mut parsed = parse_audio_block_subs(hdr, &subs)?;

    let mut wvc_bitstream: &[u8] = &[];
    if let Some(wvc_p) = wvc_payload {
        let wvc_subs = parse_sub_blocks(wvc_p).map_err(FlacIoError::Decode)?;
        for s in wvc_subs {
            if s.func_id == ID_WVC_BITSTREAM {
                wvc_bitstream = s.data;
                break;
            }
        }
    }

    let mono_data = hdr.is_mono_data();
    let is_hybrid = (hdr.flags & FLAG_HYBRID) != 0;

    out_ch0.resize(n_frames, 0);
    if !mono_data {
        out_ch1.resize(n_frames, 0);
    }

    let mut wv_bs = WvBitReader::new(parsed.wv_bitstream);
    let mut wvc_bs = (!wvc_bitstream.is_empty()).then(|| WvBitReader::new(wvc_bitstream));
    let mut holding_zero = false;
    let mut holding_one = false;
    let mut zeros_acc = 0u32;

    if mono_data {
        for i in 0..n_frames {
            if (parsed.entropy[0].median[0] & !1) == 0 && !holding_zero && !holding_one {
                if zeros_acc > 0 {
                    zeros_acc -= 1;
                    if zeros_acc > 0 {
                        if is_hybrid {
                            parsed.entropy[0].slow_level -=
                                (parsed.entropy[0].slow_level + SLO) >> SLS;
                        }
                        out_ch0[i] = 0;
                        continue;
                    }
                } else {
                    zeros_acc = read_zero_run(&mut wv_bs)?;
                    if zeros_acc > 0 {
                        if is_hybrid {
                            parsed.entropy[0].slow_level -=
                                (parsed.entropy[0].slow_level + SLO) >> SLS;
                        }
                        parsed.entropy[0].median = [0; 3];
                        out_ch0[i] = 0;
                        continue;
                    }
                }
            }

            if is_hybrid {
                update_error_limit(
                    hdr.flags,
                    true,
                    &mut parsed.entropy,
                    &mut parsed.bitrate_acc,
                    &parsed.bitrate_delta,
                );
                out_ch0[i] = decode_hybrid_word(
                    &mut wv_bs,
                    wvc_bs.as_mut(),
                    &mut parsed.entropy[0],
                    &mut holding_zero,
                    &mut holding_one,
                )?;
            } else {
                out_ch0[i] = decode_lossless_word(
                    &mut wv_bs,
                    &mut parsed.entropy[0],
                    &mut holding_zero,
                    &mut holding_one,
                )?;
            }
        }
        decorrelate_mono(&mut parsed.terms[..parsed.num_terms], out_ch0, n_frames);
    } else {
        for idx in 0..(n_frames * 2) {
            let i = idx >> 1;
            let ch = idx & 1;

            if (parsed.entropy[0].median[0] & !1) == 0
                && !holding_zero
                && !holding_one
                && (parsed.entropy[1].median[0] & !1) == 0
            {
                if zeros_acc > 0 {
                    zeros_acc -= 1;
                    if zeros_acc > 0 {
                        if is_hybrid {
                            parsed.entropy[ch].slow_level -=
                                (parsed.entropy[ch].slow_level + SLO) >> SLS;
                        }
                        if ch == 0 {
                            out_ch0[i] = 0;
                        } else {
                            out_ch1[i] = 0;
                        }
                        continue;
                    }
                } else {
                    zeros_acc = read_zero_run(&mut wv_bs)?;
                    if zeros_acc > 0 {
                        if is_hybrid {
                            parsed.entropy[ch].slow_level -=
                                (parsed.entropy[ch].slow_level + SLO) >> SLS;
                        }
                        parsed.entropy[0].median = [0; 3];
                        parsed.entropy[1].median = [0; 3];
                        if ch == 0 {
                            out_ch0[i] = 0;
                        } else {
                            out_ch1[i] = 0;
                        }
                        continue;
                    }
                }
            }

            if is_hybrid && ch == 0 {
                update_error_limit(
                    hdr.flags,
                    false,
                    &mut parsed.entropy,
                    &mut parsed.bitrate_acc,
                    &parsed.bitrate_delta,
                );
            }

            let word = if is_hybrid {
                decode_hybrid_word(
                    &mut wv_bs,
                    wvc_bs.as_mut(),
                    &mut parsed.entropy[ch],
                    &mut holding_zero,
                    &mut holding_one,
                )?
            } else {
                decode_lossless_word(
                    &mut wv_bs,
                    &mut parsed.entropy[ch],
                    &mut holding_zero,
                    &mut holding_one,
                )?
            };
            if ch == 0 {
                out_ch0[i] = word;
            } else {
                out_ch1[i] = word;
            }
        }
        decorrelate_stereo(
            &mut parsed.terms[..parsed.num_terms],
            out_ch0,
            out_ch1,
            n_frames,
        );

        if (hdr.flags & FLAG_JOINT_STEREO) != 0 {
            for i in 0..n_frames {
                let a = out_ch0[i];
                let b = out_ch1[i];
                let r = b.wrapping_sub(a >> 1);
                let l = a.wrapping_add(r);
                out_ch0[i] = l;
                out_ch1[i] = r;
            }
        }
    }

    // Verify block CRC on decorrelated (and joint-stereo unmixed) samples before
    // WVX/shift/float/false-stereo post-processing.
    let mut crc: u32 = 0xFFFF_FFFF;
    if mono_data {
        for i in 0..n_frames {
            crc = crc.wrapping_mul(3).wrapping_add(out_ch0[i] as u32);
        }
    } else {
        for i in 0..n_frames {
            crc = crc.wrapping_mul(3).wrapping_add(out_ch0[i] as u32);
            crc = crc.wrapping_mul(3).wrapping_add(out_ch1[i] as u32);
        }
    }
    if crc != expected_crc {
        return Err(FlacIoError::Decode(
            "WavPack block CRC mismatch".to_string(),
        ));
    }

    // Post-process INT32_DATA, FLOAT_DATA, or SHIFT_MASK, plus FALSE_STEREO duplication.
    // ID_WVX_BITSTREAM (`0x0C`) starts with a 4-byte extra-bits CRC prefix followed by the bitstream.
    let wvx_data = if parsed.wvx_bitstream.len() >= 4 {
        &parsed.wvx_bitstream[4..]
    } else {
        &[]
    };
    if (hdr.flags & FLAG_FLOAT_DATA) != 0 {
        let mut wvx = WvBitReader::new(wvx_data);
        let mut f0_buf = out_f0;
        let mut f1_buf = out_f1;
        if let Some(ref mut f0) = f0_buf {
            f0.resize(n_frames, 0.0);
        }
        if !mono_data {
            if let Some(ref mut f1) = f1_buf {
                f1.resize(n_frames, 0.0);
            }
        }
        if mono_data {
            for i in 0..n_frames {
                let val = reconstruct_float_sample(out_ch0[i], &parsed.float_info, &mut wvx);
                if let Some(ref mut f0) = f0_buf {
                    f0[i] = val;
                }
                out_ch0[i] = f32_pcm_to_i32(val);
            }
            if (hdr.flags & FLAG_FALSE_STEREO) != 0 {
                out_ch1.resize(n_frames, 0);
                out_ch1[..n_frames].copy_from_slice(&out_ch0[..n_frames]);
                if let (Some(f0), Some(f1)) = (f0_buf, f1_buf) {
                    f1.resize(n_frames, 0.0);
                    f1[..n_frames].copy_from_slice(&f0[..n_frames]);
                }
            }
        } else {
            for i in 0..n_frames {
                let v0 = reconstruct_float_sample(out_ch0[i], &parsed.float_info, &mut wvx);
                let v1 = reconstruct_float_sample(out_ch1[i], &parsed.float_info, &mut wvx);
                if let Some(ref mut f0) = f0_buf {
                    f0[i] = v0;
                }
                if let Some(ref mut f1) = f1_buf {
                    f1[i] = v1;
                }
                out_ch0[i] = f32_pcm_to_i32(v0);
                out_ch1[i] = f32_pcm_to_i32(v1);
            }
        }
    } else if (hdr.flags & FLAG_INT32_DATA) != 0 {
        let mut wvx = WvBitReader::new(wvx_data);
        if mono_data {
            for i in 0..n_frames {
                out_ch0[i] = fixup_int32_sample(out_ch0[i], &parsed.int32_info, &mut wvx);
            }
            if (hdr.flags & FLAG_FALSE_STEREO) != 0 {
                out_ch1.resize(n_frames, 0);
                out_ch1[..n_frames].copy_from_slice(&out_ch0[..n_frames]);
            }
        } else {
            for i in 0..n_frames {
                out_ch0[i] = fixup_int32_sample(out_ch0[i], &parsed.int32_info, &mut wvx);
                out_ch1[i] = fixup_int32_sample(out_ch1[i], &parsed.int32_info, &mut wvx);
            }
        }
    } else {
        let shift = (hdr.flags & SHIFT_MASK) >> SHIFT_LSB;
        if shift > 0 {
            for i in 0..n_frames {
                out_ch0[i] = ((out_ch0[i] as u32).wrapping_shl(shift)) as i32;
            }
            if !mono_data {
                for i in 0..n_frames {
                    out_ch1[i] = ((out_ch1[i] as u32).wrapping_shl(shift)) as i32;
                }
            }
        }
        if (hdr.flags & FLAG_FALSE_STEREO) != 0 {
            out_ch1.resize(n_frames, 0);
            out_ch1[..n_frames].copy_from_slice(&out_ch0[..n_frames]);
        }
    }

    Ok(())
}

// ─── STREAMING PLANAR DECODER + INLINE MD5 ──────────────────────────────────

enum NextBlockResult {
    Block(WavpackBlockHeader),
    Eof,
    Truncated,
}

fn read_next_wvpk_block<R: Read>(
    reader: &mut R,
    payload_buf: &mut Vec<u8>,
    max_bytes: Option<u64>,
) -> Result<NextBlockResult, FlacIoError> {
    if max_bytes == Some(0) {
        return Ok(NextBlockResult::Eof);
    }
    let mut raw_hdr = [0u8; WV_HEADER_BYTES];
    let got_hdr = match max_bytes {
        Some(rem) => read_up_to(&mut reader.take(rem), &mut raw_hdr)?,
        None => read_up_to(reader, &mut raw_hdr)?,
    };
    if got_hdr == 0 {
        return Ok(NextBlockResult::Eof);
    }
    if got_hdr < WV_HEADER_BYTES {
        return Ok(NextBlockResult::Truncated);
    }
    if &raw_hdr[0..4] != WV_MAGIC {
        // Trailing APEv2 (`APETAGEX`) or ID3v1 (`TAG`) marks normal end of blocks.
        if &raw_hdr[0..8] == b"APETAGEX" || &raw_hdr[0..3] == b"TAG" {
            return Ok(NextBlockResult::Eof);
        }
        return Err(FlacIoError::Decode(
            "WavPackDecodeError: invalid block signature".to_string(),
        ));
    }

    let hdr = WavpackBlockHeader::parse(&raw_hdr).map_err(FlacIoError::Decode)?;
    let plen = hdr.payload_bytes();
    if let Some(rem) = max_bytes {
        if (WV_HEADER_BYTES as u64).saturating_add(plen as u64) > rem {
            let readable = rem.saturating_sub(WV_HEADER_BYTES as u64) as usize;
            payload_buf.resize(readable, 0);
            let _ = read_up_to(&mut reader.take(rem - WV_HEADER_BYTES as u64), payload_buf)?;
            return Ok(NextBlockResult::Truncated);
        }
    }
    payload_buf.resize(plen, 0);
    let got_payload = read_up_to(reader, payload_buf)?;
    if got_payload < plen {
        return Ok(NextBlockResult::Truncated);
    }
    Ok(NextBlockResult::Block(hdr))
}

fn read_matching_wvc_block<C: Read>(
    wvc_reader: &mut C,
    wv_hdr: &WavpackBlockHeader,
    wvc_payload_buf: &mut Vec<u8>,
) -> Result<WavpackBlockHeader, FlacIoError> {
    loop {
        match read_next_wvpk_block(wvc_reader, wvc_payload_buf, None)? {
            NextBlockResult::Block(c_hdr) => {
                if c_hdr.block_samples == 0 {
                    continue;
                }
                if c_hdr.block_index != wv_hdr.block_index
                    || c_hdr.block_samples != wv_hdr.block_samples
                {
                    return Err(FlacIoError::Decode(
                        "WavPack .wvc correction block out of sync with .wv stream".to_string(),
                    ));
                }
                return Ok(c_hdr);
            }
            NextBlockResult::Eof | NextBlockResult::Truncated => {
                return Err(FlacIoError::Decode(ERR_WAVPACK_HYBRID_NO_WVC.to_string()));
            }
        }
    }
}

pub fn stream_wavpack_planar_cancellable<R, F>(
    reader: R,
    header: &ParsedFlacHeader,
    cancel: Option<&AtomicBool>,
    on_block: F,
) -> Result<u64, FlacIoError>
where
    R: Read + Seek,
    F: FnMut(&[&[i32]], usize, u64),
{
    stream_wavpack_planar_with_md5(reader, header, cancel, None, on_block)
}

pub fn stream_wavpack_planar_with_md5<R, F>(
    reader: R,
    header: &ParsedFlacHeader,
    cancel: Option<&AtomicBool>,
    raw_md5_out: Option<&mut Option<Md5Report>>,
    on_block: F,
) -> Result<u64, FlacIoError>
where
    R: Read + Seek,
    F: FnMut(&[&[i32]], usize, u64),
{
    if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
        return Err(FlacIoError::Cancelled);
    }
    if header.wavpack_hybrid {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(ref wvc_path) = header.wvc_path {
            let norm = normalize_path_fs(wvc_path);
            let wvc_file = retry_io(|| File::open(&norm))?;
            let wvc_reader = BufReader::with_capacity(64 * 1024, wvc_file);
            return stream_wavpack_pair_cancellable(
                reader,
                Some(wvc_reader),
                header,
                cancel,
                raw_md5_out,
                on_block,
            );
        }
        return Err(FlacIoError::Decode(ERR_WAVPACK_HYBRID_NO_WVC.to_string()));
    }

    stream_wavpack_pair_cancellable(
        reader,
        None::<std::io::Cursor<&[u8]>>,
        header,
        cancel,
        raw_md5_out,
        on_block,
    )
}

pub fn stream_wavpack_pair_cancellable<R, C, F>(
    mut reader: R,
    mut wvc_reader: Option<C>,
    header: &ParsedFlacHeader,
    cancel: Option<&AtomicBool>,
    raw_md5_out: Option<&mut Option<Md5Report>>,
    mut on_block: F,
) -> Result<u64, FlacIoError>
where
    R: Read + Seek,
    C: Read + Seek,
    F: FnMut(&[&[i32]], usize, u64),
{
    if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
        return Err(FlacIoError::Cancelled);
    }
    if header.wavpack_hybrid && wvc_reader.is_none() {
        return Err(FlacIoError::Decode(ERR_WAVPACK_HYBRID_NO_WVC.to_string()));
    }
    let total_ch = header.channels as usize;
    if total_ch == 0 || total_ch > MAX_CHANNELS {
        return Err(FlacIoError::Decode(format!(
            "WavPackDecodeError: invalid channel count {total_ch}"
        )));
    }

    reader.seek(SeekFrom::Start(header.audio_data_offset))?;
    if let Some(ref mut wvc) = wvc_reader {
        wvc.seek(SeekFrom::Start(0))?;
    }

    let has_stored_md5 = header.md5_bytes.iter().any(|&b| b != 0);
    let use_inline_md5 =
        raw_md5_out.is_some() && (header.is_float_pcm || header.bits_per_sample == 8);
    let mut inline_hasher = if use_inline_md5 && has_stored_md5 {
        Some(Md5::new())
    } else {
        None
    };

    let mut wv_payload = Vec::new();
    let mut wvc_payload = Vec::new();
    let mut planar: Vec<Vec<i32>> = (0..total_ch).map(|_| Vec::new()).collect();
    let mut float_planar: Vec<Vec<f32>> = if inline_hasher.is_some() && header.is_float_pcm {
        (0..total_ch).map(|_| Vec::new()).collect()
    } else {
        Vec::new()
    };
    let mut tmp_ch0 = Vec::new();
    let mut tmp_ch1 = Vec::new();
    let mut tmp_f0 = Vec::new();
    let mut tmp_f1 = Vec::new();
    let mut md5_pack_buf = [0u8; 4096];

    let mut decoded_samples = 0u64;
    let mut ch_cursor = 0usize;
    let mut group_frames = 0usize;
    let mut group_index = 0u64;
    let mut stream_pos = header.audio_data_offset;
    let audio_end = (header.audio_data_bytes > header.audio_data_offset)
        .then_some(header.audio_data_bytes);

    loop {
        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            return Err(FlacIoError::Cancelled);
        }

        let max_rem = audio_end.map(|end| end.saturating_sub(stream_pos));
        let hdr = match read_next_wvpk_block(&mut reader, &mut wv_payload, max_rem) {
            Ok(NextBlockResult::Block(h)) => {
                stream_pos = stream_pos
                    .saturating_add(WV_HEADER_BYTES as u64)
                    .saturating_add(h.payload_bytes() as u64);
                h
            }
            Ok(NextBlockResult::Eof) => break,
            Ok(NextBlockResult::Truncated) => {
                if header.total_samples > 0 {
                    return Err(FlacIoError::TruncatedStream {
                        decoded: decoded_samples,
                        declared: header.total_samples,
                    });
                }
                return Err(FlacIoError::Io(std::io::Error::new(
                    ErrorKind::UnexpectedEof,
                    "truncated WavPack block",
                )));
            }
            Err(e) => return Err(e),
        };

        if hdr.block_samples == 0 {
            continue;
        }

        if hdr.wavpack_hybrid_mismatch(header.wavpack_hybrid) {
            return Err(FlacIoError::Decode(
                "WavPackDecodeError: inconsistent hybrid flag across stream".to_string(),
            ));
        }

        let (expected_crc, wvc_slice) = if let Some(ref mut wvc) = wvc_reader {
            if (hdr.flags & FLAG_HYBRID) != 0 {
                let c_hdr = read_matching_wvc_block(wvc, &hdr, &mut wvc_payload)?;
                (c_hdr.crc, Some(wvc_payload.as_slice()))
            } else {
                (hdr.crc, None)
            }
        } else {
            if (hdr.flags & FLAG_HYBRID) != 0 {
                return Err(FlacIoError::Decode(ERR_WAVPACK_HYBRID_NO_WVC.to_string()));
            }
            (hdr.crc, None)
        };

        if (hdr.flags & FLAG_INITIAL_BLOCK) != 0 {
            ch_cursor = 0;
            group_frames = hdr.block_samples as usize;
            group_index = hdr.block_index;
            if total_ch.saturating_mul(group_frames) > MAX_GROUP_SAMPLES_TOTAL {
                return Err(FlacIoError::Decode(format!(
                    "WavPackDecodeError: multichannel block allocation exceeds limit ({total_ch} channels x {group_frames} frames)"
                )));
            }
        } else if hdr.block_samples as usize != group_frames || hdr.block_index != group_index {
            return Err(FlacIoError::Decode(
                "WavPackDecodeError: multichannel block sequence mismatch".to_string(),
            ));
        }

        let blk_ch = hdr.block_channels() as usize;
        if ch_cursor + blk_ch > total_ch {
            return Err(FlacIoError::Decode(
                "WavPackDecodeError: block channel count exceeds stream channels".to_string(),
            ));
        }

        let need_float = inline_hasher.is_some() && header.is_float_pcm;
        decode_wavpack_block_channels(
            &hdr,
            &wv_payload,
            wvc_slice,
            expected_crc,
            BlockDecodeOut {
                ch0: &mut tmp_ch0,
                ch1: &mut tmp_ch1,
                f0: need_float.then_some(&mut tmp_f0),
                f1: (need_float && blk_ch == 2).then_some(&mut tmp_f1),
            },
        )?;

        std::mem::swap(&mut planar[ch_cursor], &mut tmp_ch0);
        if blk_ch == 2 {
            std::mem::swap(&mut planar[ch_cursor + 1], &mut tmp_ch1);
        }
        if need_float {
            std::mem::swap(&mut float_planar[ch_cursor], &mut tmp_f0);
            if blk_ch == 2 {
                std::mem::swap(&mut float_planar[ch_cursor + 1], &mut tmp_f1);
            }
        }
        ch_cursor += blk_ch;

        if (hdr.flags & FLAG_FINAL_BLOCK) != 0 {
            if ch_cursor != total_ch {
                return Err(FlacIoError::Decode(format!(
                    "WavPackDecodeError: incomplete multichannel block group ({ch_cursor}/{total_ch} channels)"
                )));
            }

            if let Some(ref mut hasher) = inline_hasher {
                if header.is_float_pcm {
                    let mut filled = 0usize;
                    for i in 0..group_frames {
                        for ch in 0..total_ch {
                            let bytes = float_planar[ch][i].to_le_bytes();
                            md5_pack_buf[filled..filled + 4].copy_from_slice(&bytes);
                            filled += 4;
                            if filled + 4 > md5_pack_buf.len() {
                                hasher.update(&md5_pack_buf[..filled]);
                                filled = 0;
                            }
                        }
                    }
                    if filled > 0 {
                        hasher.update(&md5_pack_buf[..filled]);
                    }
                } else if header.bits_per_sample == 8 {
                    let mut filled = 0usize;
                    for i in 0..group_frames {
                        for ch in 0..total_ch {
                            md5_pack_buf[filled] = (planar[ch][i].wrapping_add(128)) as u8;
                            filled += 1;
                            if filled == md5_pack_buf.len() {
                                hasher.update(&md5_pack_buf[..filled]);
                                filled = 0;
                            }
                        }
                    }
                    if filled > 0 {
                        hasher.update(&md5_pack_buf[..filled]);
                    }
                }
            }

            if total_ch <= 8 {
                let mut refs: [&[i32]; 8] = [&[]; 8];
                for ch in 0..total_ch {
                    refs[ch] = &planar[ch][..group_frames];
                }
                on_block(&refs[..total_ch], group_frames, decoded_samples);
            } else {
                let refs: Vec<&[i32]> = planar.iter().map(|v| &v[..group_frames]).collect();
                on_block(&refs, group_frames, decoded_samples);
            }

            decoded_samples += group_frames as u64;
            ch_cursor = 0;
        }
    }

    if ch_cursor != 0 {
        if header.total_samples > 0 {
            return Err(FlacIoError::TruncatedStream {
                decoded: decoded_samples,
                declared: header.total_samples,
            });
        }
        return Err(FlacIoError::Decode(
            "WavPackDecodeError: incomplete multichannel group at EOF".to_string(),
        ));
    }

    if header.total_samples > 0 && decoded_samples < header.total_samples {
        return Err(FlacIoError::TruncatedStream {
            decoded: decoded_samples,
            declared: header.total_samples,
        });
    }

    if let Some(slot) = raw_md5_out {
        if header.is_float_pcm || header.bits_per_sample == 8 {
            if !has_stored_md5 {
                *slot = Some(Md5Report {
                    status: Md5Status::Absent,
                    calculated: None,
                    stored: None,
                    detail: Some("WavPack stream has no MD5 checksum sub-block recorded".to_string()),
                });
            } else if let Some(hasher) = inline_hasher {
                let calc: [u8; 16] = hasher.finalize().into();
                let calc_hex = hex_lower(&calc);
                let stored_hex = hex_lower(&header.md5_bytes);
                let matched = calc == header.md5_bytes;
                *slot = Some(Md5Report {
                    status: if matched {
                        Md5Status::Match
                    } else {
                        Md5Status::Mismatch
                    },
                    calculated: Some(calc_hex),
                    stored: Some(stored_hex),
                    detail: None,
                });
            }
        }
    }

    Ok(decoded_samples)
}

impl WavpackBlockHeader {
    #[inline]
    fn wavpack_hybrid_mismatch(&self, expected_hybrid: bool) -> bool {
        ((self.flags & FLAG_HYBRID) != 0) != expected_hybrid
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wp_exp2s_handles_negative_and_i32_min_without_overflow_panic() {
        assert_eq!(wp_exp2s(i32::MIN), 0);
        for &log in &[-8192, -16384, -24576, -32768, -1, 0, 256, 8192] {
            let _ = wp_exp2s(log);
        }
        assert_eq!(wp_exp2s(-256), wp_exp2s(256).wrapping_neg());
    }

    #[test]
    fn entropy_median_inc_dec_saturate_without_u32_overflow_panic() {
        for &init in &[0x7FC0_0000u32, 0xFFFF_FF80u32, u32::MAX] {
            let mut ch = EntropyChan {
                median: [init, init, init],
                slow_level: 0,
                error_limit: 0,
            };
            for _ in 0..64 {
                inc_med0(&mut ch);
                inc_med1(&mut ch);
                inc_med2(&mut ch);
            }
            for _ in 0..64 {
                dec_med0(&mut ch);
                dec_med1(&mut ch);
                dec_med2(&mut ch);
            }
        }
    }
}
