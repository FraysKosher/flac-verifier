// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 FLAC VERIFIER Contributors
//! FLAC container signature, metadata block parser, transient I/O retry helper,
//! and bounded-memory streaming decoder (<=24-bit via `claxon` + native pure-Rust
//! RFC 9639 32-bit integer FLAC frame decoder with `i64` LPC/FIXED accumulators).
//!
//! All core parsing and streaming routines operate over generic `Read` / `Read + Seek`
//! streams so both native filesystem analysis and `wasm32` in-memory `Cursor<&[u8]>`
//! share the exact same single-pass pipeline with zero duplicated code.

#![allow(clippy::needless_range_loop)]

use std::io::{ErrorKind, Read, Seek, SeekFrom};
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(not(target_arch = "wasm32"))]
use std::fs::File;
#[cfg(not(target_arch = "wasm32"))]
use std::io::BufReader;
#[cfg(not(target_arch = "wasm32"))]
use std::path::{Path, PathBuf};
#[cfg(not(target_arch = "wasm32"))]
use std::thread;
#[cfg(not(target_arch = "wasm32"))]
use std::time::Duration;

use thiserror::Error;

use crate::bits::{round_half_even, FRAMES_BY_BLOCK};
use crate::model::FlacMetadata;

/// Bounded retry backoff delays matching `_motor_bits.py::IO_RETRY_DELAYS`.
#[cfg(not(target_arch = "wasm32"))]
pub const IO_RETRY_DELAYS_MS: [u64; 2] = [250, 750];

#[derive(Debug, Error)]
pub enum FlacIoError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("FLAC decode error: {0}")]
    Decode(String),
    #[error("decoded {decoded} of the {declared} declared samples")]
    TruncatedStream { decoded: u64, declared: u64 },
    #[error("analysis cancelled")]
    Cancelled,
}

/// Returns `path` with the Windows extended-length prefix (`\\?\` / `\\?\UNC\`)
/// when running on Windows with a long (>240 char) absolute path.
#[cfg(not(target_arch = "wasm32"))]
pub fn normalize_path_fs(path: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        let s = path.to_string_lossy();
        if s.starts_with(r"\\?\") || s.len() <= 240 {
            return path.to_path_buf();
        }
        let is_unc = s.starts_with(r"\\") || s.starts_with("//");
        if path.is_absolute() || is_unc {
            let norm = s.replace('/', r"\");
            if let Some(rest) = norm.strip_prefix(r"\\") {
                return PathBuf::from(format!(r"\\?\UNC\{rest}"));
            }
            return PathBuf::from(format!(r"\\?\{norm}"));
        }
        path.to_path_buf()
    }
    #[cfg(not(windows))]
    {
        path.to_path_buf()
    }
}

/// Returns `true` when an `std::io::Error` is likely transient (NAS/SMB drop,
/// antivirus sharing lock, or interrupted syscall) and safe to retry.
#[cfg(not(target_arch = "wasm32"))]
pub fn is_transient_io_error(err: &std::io::Error) -> bool {
    let common = matches!(
        err.kind(),
        ErrorKind::Interrupted
            | ErrorKind::TimedOut
            | ErrorKind::WouldBlock
            | ErrorKind::ConnectionReset
            | ErrorKind::ConnectionAborted
            | ErrorKind::BrokenPipe
            | ErrorKind::PermissionDenied
    );
    #[cfg(windows)]
    {
        if common {
            return true;
        }
        if let Some(code) = err.raw_os_error() {
            return matches!(code, 32 | 33 | 53 | 54 | 55 | 59 | 64 | 121);
        }
        false
    }
    #[cfg(not(windows))]
    {
        common
    }
}

/// Executes an I/O closure with bounded exponential backoff on transient OS/NAS errors.
#[cfg(not(target_arch = "wasm32"))]
pub fn retry_io<T, F>(mut op: F) -> std::io::Result<T>
where
    F: FnMut() -> std::io::Result<T>,
{
    for attempt in 0..=IO_RETRY_DELAYS_MS.len() {
        match op() {
            Ok(v) => return Ok(v),
            Err(err) => {
                if attempt >= IO_RETRY_DELAYS_MS.len() || !is_transient_io_error(&err) {
                    return Err(err);
                }
                thread::sleep(Duration::from_millis(IO_RETRY_DELAYS_MS[attempt]));
            }
        }
    }
    unreachable!()
}

/// Checks whether a stream starts with the 4-byte `fLaC` magic header.
pub fn verify_signature_reader<R: Read>(reader: &mut R) -> bool {
    let mut magic = [0u8; 4];
    reader.read_exact(&mut magic).is_ok() && &magic == b"fLaC"
}

/// Checks whether the file starts with the 4-byte `fLaC` magic header.
#[cfg(not(target_arch = "wasm32"))]
pub fn verify_signature(path: &Path) -> bool {
    let norm = normalize_path_fs(path);
    retry_io(|| {
        let mut file = File::open(&norm)?;
        let mut magic = [0u8; 4];
        file.read_exact(&mut magic)?;
        Ok(&magic == b"fLaC")
    })
    .unwrap_or(false)
}

/// Parsed raw STREAMINFO and optional Vorbis vendor tag.
#[derive(Debug, Clone)]
pub struct ParsedFlacHeader {
    pub sample_rate: u32,
    pub channels: u32,
    pub bits_per_sample: u32,
    pub total_samples: u64,
    pub md5_bytes: [u8; 16],
    pub vendor: Option<String>,
    pub album_tag: Option<String>,
    /// Byte offset in the stream where the first audio frame begins.
    pub audio_data_offset: u64,
}

/// Normalizes a Vorbis `ALBUM` tag into a stable case-folded key for grouping.
/// Returns an empty string for blank or placeholder `"Unknown Album"` values.
pub fn normalize_album_tag(raw: &str) -> String {
    let collapsed = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    let lowered = collapsed.to_lowercase();
    if lowered.is_empty() || lowered == "unknown album" {
        String::new()
    } else {
        lowered
    }
}

impl ParsedFlacHeader {
    pub fn to_metadata(&self) -> FlacMetadata {
        let duration = if self.sample_rate > 0 {
            round_half_even(self.total_samples as f64 / self.sample_rate as f64, 2)
        } else {
            0.0
        };
        let has_md5 = self.md5_bytes.iter().any(|&b| b != 0);
        FlacMetadata {
            valid: true,
            sample_rate: Some(self.sample_rate),
            bits_per_sample: Some(self.bits_per_sample),
            channels: Some(self.channels),
            duration: Some(duration),
            total_samples: Some(self.total_samples),
            md5_hex: if has_md5 {
                Some(hex_lower(&self.md5_bytes))
            } else {
                None
            },
            vendor: self.vendor.clone(),
            album_tag: self.album_tag.clone(),
            error: None,
        }
    }
}

pub fn hex_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0F) as usize] as char);
    }
    out
}

/// Parses FLAC STREAMINFO and Vorbis vendor metadata from any `Read` stream.
pub fn parse_flac_header_reader<R: Read>(reader: &mut R) -> Result<ParsedFlacHeader, String> {
    let mut bytes_read: u64 = 0;

    let mut magic = [0u8; 4];
    reader
        .read_exact(&mut magic)
        .map_err(|e| format!("FLACNoHeaderError: {e}"))?;
    bytes_read += 4;
    if &magic != b"fLaC" {
        return Err("FLACNoHeaderError: missing fLaC signature".to_string());
    }

    let mut hdr = [0u8; 4];
    reader
        .read_exact(&mut hdr)
        .map_err(|e| format!("FLACHeaderError: {e}"))?;
    bytes_read += 4;
    let mut is_last = (hdr[0] & 0x80) != 0;
    let block_type = hdr[0] & 0x7F;
    let block_len = ((hdr[1] as usize) << 16) | ((hdr[2] as usize) << 8) | (hdr[3] as usize);

    if block_type != 0 || block_len != 34 {
        return Err(format!(
            "FLACHeaderError: expected STREAMINFO (type 0, len 34), got type {block_type} len {block_len}"
        ));
    }

    let mut si = [0u8; 34];
    reader
        .read_exact(&mut si)
        .map_err(|e| format!("FLACHeaderError: truncated STREAMINFO ({e})"))?;
    bytes_read += 34;

    let packed = u64::from_be_bytes([
        si[10], si[11], si[12], si[13], si[14], si[15], si[16], si[17],
    ]);
    let sample_rate = ((packed >> 44) & 0xF_FFFF) as u32;
    let channels = (((packed >> 41) & 0x7) as u32) + 1;
    let bits_per_sample = (((packed >> 36) & 0x1F) as u32) + 1;
    let total_samples = packed & 0xF_FFFF_FFFF;

    if sample_rate == 0 {
        return Err("FLACHeaderError: sample_rate is 0".to_string());
    }

    let mut md5_bytes = [0u8; 16];
    md5_bytes.copy_from_slice(&si[18..34]);

    let mut vendor: Option<String> = None;
    let mut album_tag: Option<String> = None;

    while !is_last {
        reader
            .read_exact(&mut hdr)
            .map_err(|e| format!("FLACHeaderError: truncated metadata header ({e})"))?;
        bytes_read += 4;
        is_last = (hdr[0] & 0x80) != 0;
        let btype = hdr[0] & 0x7F;
        let blen = ((hdr[1] as usize) << 16) | ((hdr[2] as usize) << 8) | (hdr[3] as usize);

        if btype == 127 {
            return Err("FLACHeaderError: invalid metadata block type 127".to_string());
        }

        if btype == 4 && blen >= 4 {
            // Avoid upfront multi-MB allocation on crafted/truncated headers.
            let mut payload = Vec::with_capacity(blen.min(65_536));
            reader
                .by_ref()
                .take(blen as u64)
                .read_to_end(&mut payload)
                .map_err(|e| format!("FLACHeaderError: truncated VORBIS_COMMENT ({e})"))?;
            if payload.len() != blen {
                return Err(
                    "FLACHeaderError: truncated VORBIS_COMMENT (failed to fill whole buffer)"
                        .to_string(),
                );
            }
            bytes_read += blen as u64;
            let vlen = u32::from_le_bytes([payload[0], payload[1], payload[2], payload[3]]) as usize;
            if let Some(end) = 4usize.checked_add(vlen).filter(|&e| e <= payload.len()) {
                let raw = String::from_utf8_lossy(&payload[4..end]);
                let trimmed = raw.trim();
                if !trimmed.is_empty() {
                    vendor = Some(trimmed.to_string());
                }
                if album_tag.is_none() && end + 4 <= payload.len() {
                    let count = u32::from_le_bytes([
                        payload[end],
                        payload[end + 1],
                        payload[end + 2],
                        payload[end + 3],
                    ]) as usize;
                    let mut pos = end + 4;
                    for _ in 0..count.min(4096) {
                        if pos + 4 > payload.len() {
                            break;
                        }
                        let clen = u32::from_le_bytes([
                            payload[pos],
                            payload[pos + 1],
                            payload[pos + 2],
                            payload[pos + 3],
                        ]) as usize;
                        pos += 4;
                        let Some(cend) = pos.checked_add(clen).filter(|&e| e <= payload.len()) else {
                            break;
                        };
                        let entry = String::from_utf8_lossy(&payload[pos..cend]);
                        pos = cend;
                        if let Some((k_raw, v_raw)) = entry.split_once('=') {
                            if k_raw.trim().eq_ignore_ascii_case("album") {
                                let val = v_raw.trim();
                                if !val.is_empty() {
                                    album_tag = Some(val.to_string());
                                    break;
                                }
                            }
                        }
                    }
                }
            }
        } else {
            let mut remaining = blen;
            let mut scratch = [0u8; 8192];
            while remaining > 0 {
                let take = remaining.min(scratch.len());
                reader
                    .read_exact(&mut scratch[..take])
                    .map_err(|e| format!("FLACHeaderError: truncated metadata block ({e})"))?;
                remaining -= take;
                bytes_read += take as u64;
            }
        }
    }

    Ok(ParsedFlacHeader {
        sample_rate,
        channels,
        bits_per_sample,
        total_samples,
        md5_bytes,
        vendor,
        album_tag,
        audio_data_offset: bytes_read,
    })
}

/// Parses FLAC STREAMINFO and Vorbis vendor metadata without decoding frames.
#[cfg(not(target_arch = "wasm32"))]
pub fn parse_flac_header(path: &Path) -> Result<ParsedFlacHeader, String> {
    let norm = normalize_path_fs(path);
    let file = retry_io(|| File::open(&norm)).map_err(|e| format!("OSError: {e}"))?;
    let mut reader = BufReader::new(file);
    parse_flac_header_reader(&mut reader)
}

/// Validates metadata and returns a protocol-compatible `FlacMetadata` struct.
#[cfg(not(target_arch = "wasm32"))]
pub fn verify_metadata(path: &Path) -> FlacMetadata {
    match parse_flac_header(path) {
        Ok(header) => header.to_metadata(),
        Err(msg) => FlacMetadata::invalid(Some(msg)),
    }
}

// ─── NATIVE RFC 9639 32-BIT FLAC STREAMING DECODER ───────────────────────────

const fn build_crc8_table() -> [u8; 256] {
    let mut table = [0u8; 256];
    let mut i = 0usize;
    while i < 256 {
        let mut crc = i as u8;
        let mut b = 0;
        while b < 8 {
            crc = if (crc & 0x80) != 0 {
                (crc << 1) ^ 0x07
            } else {
                crc << 1
            };
            b += 1;
        }
        table[i] = crc;
        i += 1;
    }
    table
}

const fn build_crc16_table() -> [u16; 256] {
    let mut table = [0u16; 256];
    let mut i = 0usize;
    while i < 256 {
        let mut crc = (i as u16) << 8;
        let mut b = 0;
        while b < 8 {
            crc = if (crc & 0x8000) != 0 {
                (crc << 1) ^ 0x8005
            } else {
                crc << 1
            };
            b += 1;
        }
        table[i] = crc;
        i += 1;
    }
    table
}

const CRC8_TABLE: [u8; 256] = build_crc8_table();
const CRC16_TABLE: [u16; 256] = build_crc16_table();

/// Table-driven FLAC CRC-8 (polynomial 0x07).
#[inline]
fn crc8_flac(data: &[u8]) -> u8 {
    let mut crc = 0u8;
    for &b in data {
        crc = CRC8_TABLE[(crc ^ b) as usize];
    }
    crc
}

/// Table-driven FLAC CRC-16 (polynomial 0x8005).
#[inline]
fn crc16_flac(data: &[u8]) -> u16 {
    let mut crc = 0u16;
    for &b in data {
        crc = (crc << 8) ^ CRC16_TABLE[((crc >> 8) as u8 ^ b) as usize];
    }
    crc
}

struct FlacBitReader<R: Read> {
    reader: R,
    buf: Vec<u8>,
    pos: usize,
    len: usize,
    crc_buf_start: usize,
    bit_buf: u64,
    bits_in_buf: u32,
    eof: bool,
    frame_bytes: Vec<u8>,
}

impl<R: Read> FlacBitReader<R> {
    fn new(reader: R) -> Self {
        Self {
            reader,
            buf: vec![0u8; 65536],
            pos: 0,
            len: 0,
            crc_buf_start: 0,
            bit_buf: 0,
            bits_in_buf: 0,
            eof: false,
            frame_bytes: Vec::with_capacity(65536),
        }
    }

    fn flush_crc_slice(&mut self) -> Result<(), FlacIoError> {
        let pending = self.pos - self.crc_buf_start;
        if pending > 0 {
            if self.frame_bytes.len().saturating_add(pending) > Self::MAX_FLAC_FRAME_BYTES {
                return Err(FlacIoError::Decode(
                    "FLAC frame exceeds maximum allowed byte size".into(),
                ));
            }
            self.frame_bytes
                .extend_from_slice(&self.buf[self.crc_buf_start..self.pos]);
            self.crc_buf_start = self.pos;
        }
        Ok(())
    }

    fn start_frame_crc(&mut self) {
        self.frame_bytes.clear();
        let rem_bytes = (self.bits_in_buf / 8) as usize;
        for i in (0..rem_bytes).rev() {
            let b = ((self.bit_buf >> (i * 8)) & 0xFF) as u8;
            self.frame_bytes.push(b);
        }
        self.crc_buf_start = self.pos;
    }

    fn consumed_frame_bytes(&mut self) -> Result<&[u8], FlacIoError> {
        self.flush_crc_slice()?;
        let unread_bytes = (self.bits_in_buf / 8) as usize;
        let end = self.frame_bytes.len().saturating_sub(unread_bytes);
        Ok(&self.frame_bytes[..end])
    }

    #[inline]
    fn fill_bytes(&mut self) -> Result<(), FlacIoError> {
        if self.pos < self.len {
            return Ok(());
        }
        self.flush_crc_slice()?;
        loop {
            match self.reader.read(&mut self.buf) {
                Ok(0) => {
                    self.eof = true;
                    self.pos = 0;
                    self.len = 0;
                    self.crc_buf_start = 0;
                    return Ok(());
                }
                Ok(n) => {
                    self.pos = 0;
                    self.len = n;
                    self.crc_buf_start = 0;
                    return Ok(());
                }
                Err(ref e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(e) => return Err(FlacIoError::Io(e)),
            }
        }
    }

    /// Maximum bytes buffered for a single RFC 9639 FLAC frame (16 MiB).
    /// Even a worst-case 65535-sample 8-channel 32-bit verbatim frame is ~2.1 MiB;
    /// capping prevents crafted zero-filled frames from exhausting RAM or 32-bit WASM memory.
    const MAX_FLAC_FRAME_BYTES: usize = 16 * 1024 * 1024;
    /// Defensive cap on Rice unary zero runs (prevents unbounded loops / u32 wraps on hostile inputs).
    const MAX_RICE_UNARY_ZEROS: u64 = 1 << 20;

    #[inline]
    fn next_byte(&mut self) -> Result<Option<u8>, FlacIoError> {
        if self.pos >= self.len {
            self.fill_bytes()?;
            if self.pos >= self.len {
                return Ok(None);
            }
        }
        if self.frame_bytes.len() + (self.pos - self.crc_buf_start) >= Self::MAX_FLAC_FRAME_BYTES {
            return Err(FlacIoError::Decode(
                "FLAC frame exceeds maximum allowed byte size".into(),
            ));
        }
        let b = self.buf[self.pos];
        self.pos += 1;
        Ok(Some(b))
    }

    /// Bulk-refills `bit_buf` to 57..=64 bits in one unaligned load when >= 8 bytes remain in `buf`.
    #[inline(always)]
    fn refill_fast(&mut self) {
        if self.bits_in_buf <= 56 && self.pos + 8 <= self.len {
            let take = ((64 - self.bits_in_buf) >> 3) as usize;
            let raw = u64::from_be_bytes([
                self.buf[self.pos],
                self.buf[self.pos + 1],
                self.buf[self.pos + 2],
                self.buf[self.pos + 3],
                self.buf[self.pos + 4],
                self.buf[self.pos + 5],
                self.buf[self.pos + 6],
                self.buf[self.pos + 7],
            ]);
            if take == 8 {
                self.bit_buf = raw;
                self.bits_in_buf = 64;
                self.pos += 8;
            } else {
                let shift = (take as u32) << 3;
                self.bit_buf = (self.bit_buf << shift) | (raw >> (64 - shift));
                self.bits_in_buf += shift;
                self.pos += take;
            }
        }
    }

    #[inline(always)]
    fn ensure_bits(&mut self, n: u32) -> Result<bool, FlacIoError> {
        if self.bits_in_buf >= n {
            return Ok(true);
        }
        if self.pos + 8 <= self.len
            && self.frame_bytes.len() + (self.pos - self.crc_buf_start) + 8
                <= Self::MAX_FLAC_FRAME_BYTES
        {
            self.refill_fast();
            if self.bits_in_buf >= n {
                return Ok(true);
            }
        }
        while self.bits_in_buf < n {
            let Some(b) = self.next_byte()? else {
                return Ok(false);
            };
            self.bit_buf = (self.bit_buf << 8) | (b as u64);
            self.bits_in_buf += 8;
        }
        Ok(true)
    }

    fn try_read_u16_at_frame_start(&mut self) -> Result<Option<u16>, FlacIoError> {
        debug_assert_eq!(self.bits_in_buf % 8, 0);
        self.start_frame_crc();
        if !self.ensure_bits(8)? {
            return Ok(None);
        }
        if !self.ensure_bits(16)? {
            return Err(FlacIoError::Decode("truncated frame sync header".into()));
        }
        self.bits_in_buf -= 16;
        let val = ((self.bit_buf >> self.bits_in_buf) & 0xFFFF) as u16;
        Ok(Some(val))
    }

    #[inline]
    fn read_bits(&mut self, n: u32) -> Result<u64, FlacIoError> {
        if n == 0 {
            return Ok(0);
        }
        if n <= 56 {
            if !self.ensure_bits(n)? {
                return Err(FlacIoError::Decode("unexpected EOF in FLAC bitstream".into()));
            }
            self.bits_in_buf -= n;
            let mask = (1u64 << n) - 1;
            Ok((self.bit_buf >> self.bits_in_buf) & mask)
        } else {
            let hi = self.read_bits(n - 32)?;
            let lo = self.read_bits(32)?;
            Ok((hi << 32) | lo)
        }
    }

    #[inline]
    fn read_signed_bits(&mut self, n: u32) -> Result<i64, FlacIoError> {
        debug_assert!((1..=64).contains(&n));
        let u = self.read_bits(n)?;
        if n == 64 {
            Ok(u as i64)
        } else {
            let shift = 64 - n;
            Ok(((u << shift) as i64) >> shift)
        }
    }

    #[inline]
    fn read_unary_zeros(&mut self) -> Result<u64, FlacIoError> {
        self.read_unary_zeros_bounded(Self::MAX_RICE_UNARY_ZEROS)
    }

    #[inline]
    fn read_unary_zeros_bounded(&mut self, max_zeros: u64) -> Result<u64, FlacIoError> {
        let mut count = 0u64;
        loop {
            if self.bits_in_buf == 0
                && !self.ensure_bits(8)?
            {
                return Err(FlacIoError::Decode("unexpected EOF in unary code".into()));
            }
            let avail = self.bits_in_buf;
            let mask = if avail == 64 { !0u64 } else { (1u64 << avail) - 1 };
            let window = (self.bit_buf & mask) << (64 - avail);
            let lz = window.leading_zeros();
            if lz < avail {
                count = count.saturating_add(lz as u64);
                if count > max_zeros {
                    return Err(FlacIoError::Decode(
                        "unary code exceeds maximum allowed length".into(),
                    ));
                }
                self.bits_in_buf -= lz + 1;
                return Ok(count);
            } else {
                count = count.saturating_add(avail as u64);
                if count > max_zeros {
                    return Err(FlacIoError::Decode(
                        "unary code exceeds maximum allowed length".into(),
                    ));
                }
                self.bits_in_buf = 0;
            }
        }
    }

    #[inline]
    fn align_to_byte(&mut self) {
        let rem = self.bits_in_buf % 8;
        self.bits_in_buf -= rem;
    }

    fn read_utf8_uint(&mut self) -> Result<u64, FlacIoError> {
        let first = self.read_bits(8)? as u8;
        if first & 0x80 == 0 {
            return Ok(first as u64);
        }
        let ones = first.leading_ones() as usize;
        if !(2..=7).contains(&ones) {
            return Err(FlacIoError::Decode(format!(
                "invalid UTF-8 coded frame number leading byte 0x{first:02x}"
            )));
        }
        let mask = if ones == 7 { 0u8 } else { (1u8 << (7 - ones)) - 1 };
        let mut val = (first & mask) as u64;
        for _ in 1..ones {
            let b = self.read_bits(8)? as u8;
            if (b & 0xC0) != 0x80 {
                return Err(FlacIoError::Decode("invalid UTF-8 continuation byte".into()));
            }
            val = (val << 6) | ((b & 0x3F) as u64);
        }
        Ok(val)
    }
}

fn decode_residual_i64<R: Read>(
    br: &mut FlacBitReader<R>,
    block_size: usize,
    predictor_order: usize,
    out: &mut [i64],
) -> Result<(), FlacIoError> {
    let method = br.read_bits(2)?;
    let (param_bits, escape_code) = match method {
        0 => (4u32, 15u64),
        1 => (5u32, 31u64),
        _ => {
            return Err(FlacIoError::Decode(format!(
                "unsupported residual coding method {method}"
            )))
        }
    };
    let partition_order = br.read_bits(4)? as usize;
    let n_parts = 1usize << partition_order;
    if !block_size.is_multiple_of(n_parts) {
        return Err(FlacIoError::Decode(
            "block size is not divisible by Rice partition count".into(),
        ));
    }
    let part_samples = block_size / n_parts;
    if part_samples < predictor_order {
        return Err(FlacIoError::Decode(
            "Rice partition smaller than predictor order".into(),
        ));
    }

    let mut idx = predictor_order;
    for p in 0..n_parts {
        let count = if p == 0 {
            part_samples - predictor_order
        } else {
            part_samples
        };
        let param = br.read_bits(param_bits)?;
        if param == escape_code {
            let raw_bits = br.read_bits(5)? as u32;
            if raw_bits == 0 {
                for slot in &mut out[idx..idx + count] {
                    *slot = 0;
                }
            } else {
                for slot in &mut out[idx..idx + count] {
                    *slot = br.read_signed_bits(raw_bits)?;
                }
            }
            idx += count;
        } else {
            let k = param as u32;
            if k == 0 {
                for slot in &mut out[idx..idx + count] {
                    let u = br.read_unary_zeros()?;
                    *slot = ((u >> 1) as i64) ^ -((u & 1) as i64);
                }
            } else {
                let r_mask = (1u64 << k) - 1;
                let need_fast = k + 1;
                for slot in &mut out[idx..idx + count] {
                    if br.bits_in_buf < 32
                        && br.pos + 8 <= br.len
                        && br.frame_bytes.len() + (br.pos - br.crc_buf_start) + 8
                            <= FlacBitReader::<R>::MAX_FLAC_FRAME_BYTES
                    {
                        br.refill_fast();
                    }
                    let avail = br.bits_in_buf;
                    let q = if avail > need_fast {
                        let mask = if avail == 64 { !0u64 } else { (1u64 << avail) - 1 };
                        let lz = ((br.bit_buf & mask) << (64 - avail)).leading_zeros();
                        if lz + need_fast <= avail {
                            br.bits_in_buf = avail - lz - 1;
                            lz as u64
                        } else {
                            br.read_unary_zeros()?
                        }
                    } else {
                        br.read_unary_zeros()?
                    };
                    let r = if br.bits_in_buf >= k {
                        br.bits_in_buf -= k;
                        (br.bit_buf >> br.bits_in_buf) & r_mask
                    } else {
                        br.read_bits(k)?
                    };
                    let u = (q << k) | r;
                    *slot = ((u >> 1) as i64) ^ -((u & 1) as i64);
                }
            }
            idx += count;
        }
    }
    Ok(())
}

fn decode_subframe_i64<R: Read>(
    br: &mut FlacBitReader<R>,
    block_size: usize,
    base_bps: u32,
    out: &mut [i64],
) -> Result<(), FlacIoError> {
    let pad = br.read_bits(1)?;
    if pad != 0 {
        return Err(FlacIoError::Decode("non-zero subframe padding bit".into()));
    }
    let stype = br.read_bits(6)? as u8;
    let wasted_flag = br.read_bits(1)?;
    let wasted = if wasted_flag != 0 {
        let zeros = br.read_unary_zeros_bounded(base_bps as u64)?;
        (zeros as u32) + 1
    } else {
        0u32
    };
    if wasted >= base_bps {
        return Err(FlacIoError::Decode("wasted bits exceed sample bit depth".into()));
    }
    let bps = base_bps - wasted;

    if stype == 0 {
        let val = br.read_signed_bits(bps)?;
        out[..block_size].fill(val);
    } else if stype == 1 {
        for slot in &mut out[..block_size] {
            *slot = br.read_signed_bits(bps)?;
        }
    } else if (8..=12).contains(&stype) {
        let order = (stype & 0x07) as usize;
        if order > block_size {
            return Err(FlacIoError::Decode("FIXED order exceeds block size".into()));
        }
        for slot in &mut out[..order] {
            *slot = br.read_signed_bits(bps)?;
        }
        decode_residual_i64(br, block_size, order, out)?;
        match order {
            0 => {}
            1 => {
                for i in 1..block_size {
                    out[i] = out[i].wrapping_add(out[i - 1]);
                }
            }
            2 => {
                for i in 2..block_size {
                    let pred = out[i - 1].wrapping_mul(2).wrapping_sub(out[i - 2]);
                    out[i] = out[i].wrapping_add(pred);
                }
            }
            3 => {
                for i in 3..block_size {
                    let pred = out[i - 1]
                        .wrapping_mul(3)
                        .wrapping_sub(out[i - 2].wrapping_mul(3))
                        .wrapping_add(out[i - 3]);
                    out[i] = out[i].wrapping_add(pred);
                }
            }
            4 => {
                for i in 4..block_size {
                    let pred = out[i - 1]
                        .wrapping_mul(4)
                        .wrapping_sub(out[i - 2].wrapping_mul(6))
                        .wrapping_add(out[i - 3].wrapping_mul(4))
                        .wrapping_sub(out[i - 4]);
                    out[i] = out[i].wrapping_add(pred);
                }
            }
            _ => unreachable!(),
        }
    } else if stype >= 32 {
        let order = ((stype & 0x1F) as usize) + 1;
        if order > block_size {
            return Err(FlacIoError::Decode("LPC order exceeds block size".into()));
        }
        for slot in &mut out[..order] {
            *slot = br.read_signed_bits(bps)?;
        }
        let prec_raw = br.read_bits(4)? as u32;
        if prec_raw == 15 {
            return Err(FlacIoError::Decode("invalid LPC coefficient precision 15".into()));
        }
        let qlp_prec = prec_raw + 1;
        let qlp_shift = br.read_signed_bits(5)?;
        if qlp_shift < 0 {
            return Err(FlacIoError::Decode(format!(
                "invalid negative LPC quantization shift {qlp_shift}"
            )));
        }
        let shift = qlp_shift as u32;
        let mut coeffs = [0i64; 32];
        for coeff in &mut coeffs[..order] {
            *coeff = br.read_signed_bits(qlp_prec)?;
        }
        decode_residual_i64(br, block_size, order, out)?;
        match order {
            8 => {
                let [c0, c1, c2, c3, c4, c5, c6, c7] = [
                    coeffs[0], coeffs[1], coeffs[2], coeffs[3],
                    coeffs[4], coeffs[5], coeffs[6], coeffs[7],
                ];
                let mut s7 = out[0];
                let mut s6 = out[1];
                let mut s5 = out[2];
                let mut s4 = out[3];
                let mut s3 = out[4];
                let mut s2 = out[5];
                let mut s1 = out[6];
                let mut s0 = out[7];
                for slot in &mut out[8..block_size] {
                    let sum = c0.wrapping_mul(s0)
                        .wrapping_add(c1.wrapping_mul(s1))
                        .wrapping_add(c2.wrapping_mul(s2))
                        .wrapping_add(c3.wrapping_mul(s3))
                        .wrapping_add(c4.wrapping_mul(s4))
                        .wrapping_add(c5.wrapping_mul(s5))
                        .wrapping_add(c6.wrapping_mul(s6))
                        .wrapping_add(c7.wrapping_mul(s7));
                    let v = slot.wrapping_add(sum >> shift);
                    *slot = v;
                    s7 = s6;
                    s6 = s5;
                    s5 = s4;
                    s4 = s3;
                    s3 = s2;
                    s2 = s1;
                    s1 = s0;
                    s0 = v;
                }
            }
            12 => {
                let [c0, c1, c2, c3, c4, c5, c6, c7, c8, c9, c10, c11] = [
                    coeffs[0], coeffs[1], coeffs[2], coeffs[3],
                    coeffs[4], coeffs[5], coeffs[6], coeffs[7],
                    coeffs[8], coeffs[9], coeffs[10], coeffs[11],
                ];
                for i in 12..block_size {
                    let w = &out[i - 12..i];
                    let sum = c0.wrapping_mul(w[11])
                        .wrapping_add(c1.wrapping_mul(w[10]))
                        .wrapping_add(c2.wrapping_mul(w[9]))
                        .wrapping_add(c3.wrapping_mul(w[8]))
                        .wrapping_add(c4.wrapping_mul(w[7]))
                        .wrapping_add(c5.wrapping_mul(w[6]))
                        .wrapping_add(c6.wrapping_mul(w[5]))
                        .wrapping_add(c7.wrapping_mul(w[4]))
                        .wrapping_add(c8.wrapping_mul(w[3]))
                        .wrapping_add(c9.wrapping_mul(w[2]))
                        .wrapping_add(c10.wrapping_mul(w[1]))
                        .wrapping_add(c11.wrapping_mul(w[0]));
                    out[i] = out[i].wrapping_add(sum >> shift);
                }
            }
            _ => {
                let mut c_rev = [0i64; 32];
                for j in 0..order {
                    c_rev[j] = coeffs[order - 1 - j];
                }
                let c_slice = &c_rev[..order];
                for i in order..block_size {
                    let w = &out[i - order..i];
                    let mut sum = 0i64;
                    for j in 0..order {
                        sum = sum.wrapping_add(c_slice[j].wrapping_mul(w[j]));
                    }
                    out[i] = out[i].wrapping_add(sum >> shift);
                }
            }
        }
    } else {
        return Err(FlacIoError::Decode(format!(
            "reserved subframe type {stype}"
        )));
    }

    if wasted > 0 {
        for slot in &mut out[..block_size] {
            *slot = slot.wrapping_shl(wasted);
        }
    }
    Ok(())
}

/// Pure-Rust RFC 9639 streaming decoder supporting 32-bit integer FLAC (`PCM_32`)
/// over any `Read + Seek` stream.
fn stream_flac_blocks_rfc9639_reader<R, F>(
    mut reader: R,
    header: &ParsedFlacHeader,
    cancel: Option<&AtomicBool>,
    mut on_block: F,
) -> Result<u64, FlacIoError>
where
    R: Read + Seek,
    F: FnMut(&[i32], usize, u64),
{
    reader.seek(SeekFrom::Start(header.audio_data_offset))?;
    let mut br = FlacBitReader::new(reader);

    let expected_channels = header.channels as usize;
    let mut ch_bufs: Vec<Vec<i64>> = (0..expected_channels).map(|_| Vec::new()).collect();
    let mut slab: Vec<i32> = Vec::with_capacity(FRAMES_BY_BLOCK * expected_channels);
    let mut slab_offset: u64 = 0;
    let mut total_decoded: u64 = 0;

    while let Some(sync_word) = {
        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            return Err(FlacIoError::Cancelled);
        }
        br.try_read_u16_at_frame_start()?
    } {
        if (sync_word & 0xFFFC) != 0xFFF8 || (sync_word & 0x0002) != 0 {
            return Err(FlacIoError::Decode(format!(
                "lost FLAC frame sync (got 0x{sync_word:04x})"
            )));
        }

        let bs_code = br.read_bits(4)? as u8;
        let sr_code = br.read_bits(4)? as u8;
        let ch_code = br.read_bits(4)? as u8;
        let ss_code = br.read_bits(3)? as u8;
        let res_bit = br.read_bits(1)?;
        if res_bit != 0 {
            return Err(FlacIoError::Decode("non-zero frame header reserved bit".into()));
        }

        let _frame_or_sample_no = br.read_utf8_uint()?;

        let block_size: usize = match bs_code {
            1 => 192,
            2..=5 => 576usize << (bs_code - 2),
            6 => (br.read_bits(8)? as usize) + 1,
            7 => (br.read_bits(16)? as usize) + 1,
            8..=15 => 256usize << (bs_code - 8),
            _ => return Err(FlacIoError::Decode("reserved block size code 0".into())),
        };

        match sr_code {
            12 => {
                let _ = br.read_bits(8)?;
            }
            13 | 14 => {
                let _ = br.read_bits(16)?;
            }
            15 => return Err(FlacIoError::Decode("invalid sample rate code 15".into())),
            _ => {}
        }

        let expected_crc8 = crc8_flac(br.consumed_frame_bytes()?);
        let crc8 = br.read_bits(8)? as u8;
        if crc8 != expected_crc8 {
            return Err(FlacIoError::Decode(format!(
                "FLAC frame header CRC-8 mismatch (expected 0x{expected_crc8:02x}, got 0x{crc8:02x})"
            )));
        }

        let frame_channels: usize = match ch_code {
            0..=7 => (ch_code as usize) + 1,
            8..=10 => 2,
            _ => return Err(FlacIoError::Decode(format!("reserved channel code {ch_code}"))),
        };
        if frame_channels != expected_channels {
            return Err(FlacIoError::Decode(format!(
                "channel count changed mid-stream: expected {expected_channels}, got {frame_channels}"
            )));
        }

        let frame_bps: u32 = match ss_code {
            0 => header.bits_per_sample,
            1 => 8,
            2 => 12,
            4 => 16,
            5 => 20,
            6 => 24,
            7 => 32,
            _ => return Err(FlacIoError::Decode(format!("reserved sample size code {ss_code}"))),
        };

        for ch_buf in &mut ch_bufs {
            if ch_buf.len() < block_size {
                ch_buf.resize(block_size, 0);
            }
        }

        for ch in 0..frame_channels {
            let is_side = (ch_code == 8 && ch == 1)
                || (ch_code == 9 && ch == 0)
                || (ch_code == 10 && ch == 1);
            let sub_bps = frame_bps + if is_side { 1 } else { 0 };
            decode_subframe_i64(&mut br, block_size, sub_bps, &mut ch_bufs[ch])?;
        }

        br.align_to_byte();
        let expected_crc16 = crc16_flac(br.consumed_frame_bytes()?);
        let crc16 = br.read_bits(16)? as u16;
        if crc16 != expected_crc16 {
            return Err(FlacIoError::Decode(format!(
                "FLAC frame CRC-16 mismatch (expected 0x{expected_crc16:04x}, got 0x{crc16:04x})"
            )));
        }

        match ch_code {
            8 => {
                let (left_slice, right_slice) = ch_bufs.split_at_mut(1);
                let l = &left_slice[0];
                let r = &mut right_slice[0];
                for i in 0..block_size {
                    r[i] = l[i].wrapping_sub(r[i]);
                }
            }
            9 => {
                let (left_slice, right_slice) = ch_bufs.split_at_mut(1);
                let l = &mut left_slice[0];
                let r = &right_slice[0];
                for i in 0..block_size {
                    l[i] = r[i].wrapping_add(l[i]);
                }
            }
            10 => {
                let (left_slice, right_slice) = ch_bufs.split_at_mut(1);
                let l = &mut left_slice[0];
                let r = &mut right_slice[0];
                for i in 0..block_size {
                    let side = r[i];
                    let mid = (l[i] << 1) | (side & 1);
                    l[i] = (mid + side) >> 1;
                    r[i] = (mid - side) >> 1;
                }
            }
            _ => {}
        }

        let mut frame_idx = 0usize;
        while frame_idx < block_size {
            let slab_frames = slab.len() / expected_channels;
            let room = FRAMES_BY_BLOCK - slab_frames;
            let take = (block_size - frame_idx).min(room);

            if expected_channels == 2 {
                let c0 = &ch_bufs[0][frame_idx..frame_idx + take];
                let c1 = &ch_bufs[1][frame_idx..frame_idx + take];
                let old_len = slab.len();
                slab.resize(old_len + take * 2, 0);
                let dst = &mut slab[old_len..];
                for ((&l, &r), out_pair) in c0.iter().zip(c1.iter()).zip(dst.as_chunks_mut::<2>().0.iter_mut()) {
                    out_pair[0] = l as i32;
                    out_pair[1] = r as i32;
                }
            } else if expected_channels == 1 {
                let c0 = &ch_bufs[0][frame_idx..frame_idx + take];
                let old_len = slab.len();
                slab.resize(old_len + take, 0);
                for (dst, &s) in slab[old_len..].iter_mut().zip(c0.iter()) {
                    *dst = s as i32;
                }
            } else {
                for i in frame_idx..frame_idx + take {
                    for c in &ch_bufs {
                        slab.push(c[i] as i32);
                    }
                }
            }

            frame_idx += take;
            if slab.len() / expected_channels == FRAMES_BY_BLOCK {
                on_block(&slab, FRAMES_BY_BLOCK, slab_offset);
                slab_offset += FRAMES_BY_BLOCK as u64;
                slab.clear();
            }
        }

        total_decoded += block_size as u64;
    }

    if !slab.is_empty() {
        let rem_frames = slab.len() / expected_channels;
        on_block(&slab, rem_frames, slab_offset);
    }

    if header.total_samples > 0 && total_decoded != header.total_samples {
        return Err(FlacIoError::TruncatedStream {
            decoded: total_decoded,
            declared: header.total_samples,
        });
    }

    Ok(total_decoded)
}

/// Streams a FLAC `Read + Seek` source (file or in-memory `Cursor<&[u8]>`) in
/// bounded `FRAMES_BY_BLOCK` interleaved `i32` chunks.
pub fn stream_flac_blocks_reader<R, F>(
    reader: R,
    header: &ParsedFlacHeader,
    on_block: F,
) -> Result<u64, FlacIoError>
where
    R: Read + Seek,
    F: FnMut(&[i32], usize, u64),
{
    stream_flac_blocks_reader_cancellable(reader, header, None, on_block)
}

/// Cancellable variant of `stream_flac_blocks_reader` that checks `cancel` on
/// every decoded FLAC frame so long tracks abort promptly without draining EOF.
pub fn stream_flac_blocks_reader_cancellable<R, F>(
    mut reader: R,
    header: &ParsedFlacHeader,
    cancel: Option<&AtomicBool>,
    mut on_block: F,
) -> Result<u64, FlacIoError>
where
    R: Read + Seek,
    F: FnMut(&[i32], usize, u64),
{
    if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
        return Err(FlacIoError::Cancelled);
    }
    if header.bits_per_sample > 24 {
        return stream_flac_blocks_rfc9639_reader(reader, header, cancel, on_block);
    }

    reader.seek(SeekFrom::Start(0))?;
    let mut flac_reader =
        claxon::FlacReader::new(reader).map_err(|e| FlacIoError::Decode(e.to_string()))?;

    let channels = header.channels as usize;
    let mut blocks = flac_reader.blocks();
    let mut decode_buf: Vec<i32> = Vec::new();
    let mut slab: Vec<i32> = Vec::with_capacity(FRAMES_BY_BLOCK * channels);
    let mut slab_offset: u64 = 0;
    let mut total_decoded: u64 = 0;

    loop {
        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            return Err(FlacIoError::Cancelled);
        }
        match blocks.read_next_or_eof(decode_buf) {
            Ok(Some(block)) => {
                let n_frames = block.duration() as usize;
                let block_ch = block.channels() as usize;
                if block_ch != channels {
                    return Err(FlacIoError::Decode(format!(
                        "channel count changed mid-stream: expected {channels}, got {block_ch}"
                    )));
                }

                let mut frame_idx = 0usize;
                while frame_idx < n_frames {
                    let slab_frames = slab.len() / channels;
                    let room = FRAMES_BY_BLOCK - slab_frames;
                    let take = (n_frames - frame_idx).min(room);

                    if channels == 2 {
                        let ch0 = &block.channel(0)[frame_idx..frame_idx + take];
                        let ch1 = &block.channel(1)[frame_idx..frame_idx + take];
                        let old_len = slab.len();
                        slab.resize(old_len + take * 2, 0);
                        let dst = &mut slab[old_len..];
                        for ((&l, &r), out_pair) in
                            ch0.iter().zip(ch1.iter()).zip(dst.as_chunks_mut::<2>().0.iter_mut())
                        {
                            out_pair[0] = l;
                            out_pair[1] = r;
                        }
                    } else if channels == 1 {
                        let ch0 = block.channel(0);
                        slab.extend_from_slice(&ch0[frame_idx..frame_idx + take]);
                    } else {
                        for i in frame_idx..frame_idx + take {
                            for ch in 0..channels {
                                slab.push(block.channel(ch as u32)[i]);
                            }
                        }
                    }

                    frame_idx += take;
                    if slab.len() / channels == FRAMES_BY_BLOCK {
                        on_block(&slab, FRAMES_BY_BLOCK, slab_offset);
                        slab_offset += FRAMES_BY_BLOCK as u64;
                        slab.clear();
                    }
                }

                total_decoded += n_frames as u64;
                decode_buf = block.into_buffer();
            }
            Ok(None) => break,
            Err(err) => return Err(FlacIoError::Decode(err.to_string())),
        }
    }

    if !slab.is_empty() {
        let rem_frames = slab.len() / channels;
        on_block(&slab, rem_frames, slab_offset);
    }

    if header.total_samples > 0 && total_decoded != header.total_samples {
        return Err(FlacIoError::TruncatedStream {
            decoded: total_decoded,
            declared: header.total_samples,
        });
    }

    Ok(total_decoded)
}

/// Streams a FLAC file on disk in bounded `FRAMES_BY_BLOCK` interleaved `i32` chunks.
#[cfg(not(target_arch = "wasm32"))]
pub fn stream_flac_blocks<F>(
    path: &Path,
    header: &ParsedFlacHeader,
    on_block: F,
) -> Result<u64, FlacIoError>
where
    F: FnMut(&[i32], usize, u64),
{
    let norm = normalize_path_fs(path);
    let file = retry_io(|| File::open(&norm))?;
    let reader = BufReader::with_capacity(64 * 1024, file);
    stream_flac_blocks_reader(reader, header, on_block)
}

/// Vorbis comment tags extracted from FLAC `METADATA_BLOCK_VORBIS_COMMENT`.
#[derive(Debug, Clone, Default)]
pub struct FlacVorbisTags {
    pub title: String,
    pub artist: String,
    pub album_artist: String,
    pub album: String,
    pub date: String,
    pub track_number: String,
    pub disc_number: String,
}

/// Embedded picture extracted from FLAC `METADATA_BLOCK_PICTURE`.
#[derive(Debug, Clone)]
pub struct FlacPicture {
    pub picture_type: u32,
    pub mime_type: String,
    pub data: Vec<u8>,
}

/// Advances past an optional leading ID3v2 header if present, then confirms `fLaC`.
#[cfg(not(target_arch = "wasm32"))]
fn skip_optional_id3_and_check_flac<R: Read + Seek>(reader: &mut R) -> Result<(), String> {
    let mut magic = [0u8; 4];
    reader.read_exact(&mut magic).map_err(|e| e.to_string())?;
    if &magic == b"fLaC" {
        return Ok(());
    }
    if &magic[0..3] == b"ID3" {
        let mut rest = [0u8; 6];
        reader.read_exact(&mut rest).map_err(|e| e.to_string())?;
        let flags = rest[1];
        let size = (((rest[2] as u64) & 0x7F) << 21)
            | (((rest[3] as u64) & 0x7F) << 14)
            | (((rest[4] as u64) & 0x7F) << 7)
            | ((rest[5] as u64) & 0x7F);
        let footer = if (flags & 0x10) != 0 { 10u64 } else { 0u64 };
        reader
            .seek(SeekFrom::Start(10 + size + footer))
            .map_err(|e| e.to_string())?;
        reader.read_exact(&mut magic).map_err(|e| e.to_string())?;
        if &magic == b"fLaC" {
            return Ok(());
        }
    }
    Err("missing fLaC signature".to_string())
}

/// Reads display Vorbis comments from a FLAC file without decoding audio frames.
#[cfg(not(target_arch = "wasm32"))]
pub fn read_flac_vorbis_tags(path: &Path) -> Option<FlacVorbisTags> {
    let norm = normalize_path_fs(path);
    let file = retry_io(|| File::open(&norm)).ok()?;
    let mut reader = BufReader::new(file);
    skip_optional_id3_and_check_flac(&mut reader).ok()?;

    let mut hdr = [0u8; 4];
    loop {
        if reader.read_exact(&mut hdr).is_err() {
            return None;
        }
        let is_last = (hdr[0] & 0x80) != 0;
        let btype = hdr[0] & 0x7F;
        let blen = ((hdr[1] as usize) << 16) | ((hdr[2] as usize) << 8) | (hdr[3] as usize);
        if btype == 127 {
            return None;
        }
        if btype == 4 && (8..=16 * 1024 * 1024).contains(&blen) {
            let mut payload = Vec::with_capacity(blen.min(65_536));
            if reader.by_ref().take(blen as u64).read_to_end(&mut payload).is_err()
                || payload.len() != blen
            {
                return None;
            }
            let vlen = u32::from_le_bytes([payload[0], payload[1], payload[2], payload[3]]) as usize;
            let mut pos = 4usize.checked_add(vlen)?;
            if pos + 4 > payload.len() {
                return None;
            }
            let count = u32::from_le_bytes([
                payload[pos],
                payload[pos + 1],
                payload[pos + 2],
                payload[pos + 3],
            ]) as usize;
            pos += 4;
            let mut tags = FlacVorbisTags::default();
            let mut date_fallback = String::new();
            let mut orig_date = String::new();
            let mut album_artist_space = String::new();
            let mut track_fallback = String::new();
            let mut disc_fallback = String::new();
            for _ in 0..count.min(4096) {
                if pos + 4 > payload.len() {
                    break;
                }
                let clen = u32::from_le_bytes([
                    payload[pos],
                    payload[pos + 1],
                    payload[pos + 2],
                    payload[pos + 3],
                ]) as usize;
                pos += 4;
                if pos.checked_add(clen).is_none_or(|end| end > payload.len()) {
                    break;
                }
                let entry = String::from_utf8_lossy(&payload[pos..pos + clen]);
                pos += clen;
                if let Some((k_raw, v_raw)) = entry.split_once('=') {
                    let val = v_raw.trim();
                    if val.is_empty() {
                        continue;
                    }
                    let key = k_raw.trim().to_ascii_lowercase();
                    match key.as_str() {
                        "title" if tags.title.is_empty() => tags.title = val.to_string(),
                        "artist" if tags.artist.is_empty() => tags.artist = val.to_string(),
                        "albumartist" if tags.album_artist.is_empty() => {
                            tags.album_artist = val.to_string()
                        }
                        "album artist" if album_artist_space.is_empty() => {
                            album_artist_space = val.to_string()
                        }
                        "album" if tags.album.is_empty() => tags.album = val.to_string(),
                        "date" if tags.date.is_empty() => tags.date = val.to_string(),
                        "year" if date_fallback.is_empty() => date_fallback = val.to_string(),
                        "originaldate" if orig_date.is_empty() => orig_date = val.to_string(),
                        "tracknumber" if tags.track_number.is_empty() => {
                            tags.track_number = val.to_string()
                        }
                        "track" if track_fallback.is_empty() => track_fallback = val.to_string(),
                        "discnumber" if tags.disc_number.is_empty() => {
                            tags.disc_number = val.to_string()
                        }
                        "disc" if disc_fallback.is_empty() => disc_fallback = val.to_string(),
                        _ => {}
                    }
                }
            }
            if tags.album_artist.is_empty() {
                tags.album_artist = album_artist_space;
            }
            if tags.date.is_empty() {
                tags.date = if !date_fallback.is_empty() {
                    date_fallback
                } else {
                    orig_date
                };
            }
            if tags.track_number.is_empty() {
                tags.track_number = track_fallback;
            }
            if tags.disc_number.is_empty() {
                tags.disc_number = disc_fallback;
            }
            return Some(tags);
        } else if reader.seek(SeekFrom::Current(blen as i64)).is_err() {
            return None;
        }
        if is_last {
            break;
        }
    }
    None
}

/// Reads embedded `METADATA_BLOCK_PICTURE` blocks from a FLAC file, Front Cover (`type == 3`) first.
#[cfg(not(target_arch = "wasm32"))]
pub fn read_flac_pictures(path: &Path, max_bytes: usize) -> Vec<FlacPicture> {
    let norm = normalize_path_fs(path);
    let Ok(file) = retry_io(|| File::open(&norm)) else {
        return Vec::new();
    };
    let mut reader = BufReader::new(file);
    if skip_optional_id3_and_check_flac(&mut reader).is_err() {
        return Vec::new();
    }

    let mut pics: Vec<FlacPicture> = Vec::new();
    let mut hdr = [0u8; 4];
    loop {
        if reader.read_exact(&mut hdr).is_err() {
            break;
        }
        let is_last = (hdr[0] & 0x80) != 0;
        let btype = hdr[0] & 0x7F;
        let blen = ((hdr[1] as usize) << 16) | ((hdr[2] as usize) << 8) | (hdr[3] as usize);
        if btype == 127 {
            break;
        }
        if btype == 6 && blen >= 32 && blen <= max_bytes.saturating_add(4096) {
            let mut payload = Vec::with_capacity(blen.min(65_536));
            if reader.by_ref().take(blen as u64).read_to_end(&mut payload).is_err()
                || payload.len() != blen
            {
                break;
            }
            if let Some(pic) = parse_picture_block(&payload, max_bytes) {
                pics.push(pic);
            }
        } else if reader.seek(SeekFrom::Current(blen as i64)).is_err() {
            break;
        }
        if is_last {
            break;
        }
    }

    // Prioritize Front Cover (type == 3) first while preserving file order otherwise.
    pics.sort_by_key(|p| if p.picture_type == 3 { 0u8 } else { 1u8 });
    pics
}

#[cfg(not(target_arch = "wasm32"))]
fn parse_picture_block(payload: &[u8], max_bytes: usize) -> Option<FlacPicture> {
    let mut pos = 0usize;
    let read_u32 = |buf: &[u8], p: &mut usize| -> Option<u32> {
        let end = p.checked_add(4)?;
        if end > buf.len() {
            return None;
        }
        let v = u32::from_be_bytes([buf[*p], buf[*p + 1], buf[*p + 2], buf[*p + 3]]);
        *p = end;
        Some(v)
    };
    let picture_type = read_u32(payload, &mut pos)?;
    let mime_len = read_u32(payload, &mut pos)? as usize;
    if pos.checked_add(mime_len)? > payload.len() {
        return None;
    }
    let mime_type = String::from_utf8_lossy(&payload[pos..pos + mime_len]).into_owned();
    pos += mime_len;
    let desc_len = read_u32(payload, &mut pos)? as usize;
    pos = pos.checked_add(desc_len)?;
    // Skip width, height, color depth, indexed colors (4 x u32 = 16 bytes)
    pos = pos.checked_add(16)?;
    let data_len = read_u32(payload, &mut pos)? as usize;
    if data_len == 0 || data_len > max_bytes || pos.checked_add(data_len)? > payload.len() {
        return None;
    }
    Some(FlacPicture {
        picture_type,
        mime_type,
        data: payload[pos..pos + data_len].to_vec(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bit_reader_reads_signed_33_bit_values_and_unary() {
        let bytes: [u8; 9] = [
            0b1000_0000,
            0b0000_0000,
            0b0000_0000,
            0b0000_0000,
            0b0111_1111,
            0b1111_1111,
            0b1111_1111,
            0b1111_1111,
            0b1100_0001,
        ];
        let mut br = FlacBitReader::new(&bytes[..]);
        let v1 = br.read_signed_bits(33).unwrap();
        let v2 = br.read_signed_bits(33).unwrap();
        let u = br.read_unary_zeros().unwrap();
        assert_eq!(v1, -(1i64 << 32));
        assert_eq!(v2, -1);
        assert_eq!(u, 5);
    }

    #[test]
    fn crafted_huge_vorbis_comment_rejects_cleanly_without_oom() {
        // 4-byte fLaC + 38-byte STREAMINFO (44.1 kHz, 2ch, 16-bit) + VORBIS_COMMENT claiming 16 MB
        let mut raw = Vec::new();
        raw.extend_from_slice(b"fLaC");
        raw.extend_from_slice(&[0x00, 0x00, 0x00, 34]);
        raw.extend_from_slice(&[0u8; 10]);
        raw.extend_from_slice(&[0x0a, 0xc4, 0x42, 0xf0, 0x00, 0x00, 0x00, 0x00]);
        raw.extend_from_slice(&[0u8; 16]);
        raw.extend_from_slice(&[0x84, 0xff, 0xff, 0xff]);
        raw.extend_from_slice(b"TINY");
        let mut cursor = std::io::Cursor::new(&raw);
        let err = parse_flac_header_reader(&mut cursor).unwrap_err();
        assert!(err.contains("truncated VORBIS_COMMENT"), "got: {err}");
    }

    #[test]
    fn stream_cancellable_aborts_immediately_when_flag_set() {
        let header = ParsedFlacHeader {
            sample_rate: 44100,
            channels: 2,
            bits_per_sample: 16,
            total_samples: 88200,
            md5_bytes: [0u8; 16],
            vendor: None,
            album_tag: None,
            audio_data_offset: 42,
        };
        let cancel = AtomicBool::new(true);
        let err = stream_flac_blocks_reader_cancellable(
            std::io::Cursor::new(b"fLaC"),
            &header,
            Some(&cancel),
            |_, _, _| {},
        )
        .unwrap_err();
        assert!(matches!(err, FlacIoError::Cancelled));
    }

    #[test]
    fn crafted_32bit_zero_flood_and_excessive_unary_reject_cleanly_without_oom() {
        // 1. Direct bounded unary guard stops before consuming excessive zero runs.
        let zeros = [0u8; 64];
        let mut br = FlacBitReader::new(&zeros[..]);
        let err = br.read_unary_zeros_bounded(32).unwrap_err();
        assert!(
            matches!(err, FlacIoError::Decode(ref msg) if msg.contains("maximum allowed length")),
            "expected bounded unary rejection, got: {err:?}"
        );

        // 2. Frame byte cap rejects oversized crafted frame before unbounded allocation.
        struct ZeroReader(usize);
        impl Read for ZeroReader {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                if self.0 == 0 {
                    return Ok(0);
                }
                let n = buf.len().min(self.0);
                buf[..n].fill(0);
                self.0 -= n;
                Ok(n)
            }
        }
        let mut big_br = FlacBitReader::new(ZeroReader(FlacBitReader::<ZeroReader>::MAX_FLAC_FRAME_BYTES + 1024));
        big_br.start_frame_crc();
        let mut cap_err = None;
        for _ in 0..(FlacBitReader::<ZeroReader>::MAX_FLAC_FRAME_BYTES + 16) {
            if let Err(e) = big_br.next_byte() {
                cap_err = Some(e);
                break;
            }
        }
        assert!(
            matches!(cap_err, Some(FlacIoError::Decode(ref msg)) if msg.contains("maximum allowed byte size")),
            "expected frame byte cap error, got: {cap_err:?}"
        );

        // 3. Full 32-bit STREAMINFO + zero-filled frame payload fails cleanly via analyze_flac_bytes (WASM path).
        let mut crafted = Vec::new();
        crafted.extend_from_slice(b"fLaC");
        crafted.extend_from_slice(&[0x80, 0x00, 0x00, 34]); // last metadata block, STREAMINFO len=34
        crafted.extend_from_slice(&[0x10, 0x00, 0x10, 0x00]); // min/max blocksize = 4096
        crafted.extend_from_slice(&[0u8; 6]); // min/max framesize = 0
        // 20-bit sr=44100 (0x0AC44), 3-bit ch-1=1 (2ch), 5-bit bps-1=31 (32-bit), 36-bit total_samples=4096
        let packed: u64 = (44100u64 << 44) | (1u64 << 41) | (31u64 << 36) | 4096u64;
        crafted.extend_from_slice(&packed.to_be_bytes());
        crafted.extend_from_slice(&[0u8; 16]); // MD5
        // Frame sync + zero flood payload
        crafted.extend_from_slice(&[0xFF, 0xF8, 0xC9, 0x1E, 0x00]);
        crafted.resize(crafted.len() + 2048, 0u8);

        let val = crate::analyze_flac_bytes(&crafted, "hostile_32bit.flac", crate::spectral::SpectralMode::Full, None);
        assert!(
            val.get("error").and_then(|v| v.as_str()).is_some(),
            "crafted 32-bit zero-flood FLAC must return a clean error: {val}"
        );
    }

    #[test]
    fn crc_tables_and_rfc9639_lpc_and_rice_fast_paths_roundtrip_and_reject_corrupt_crc() {
        // 1. Verify table-driven CRC-8 and CRC-16 against bit-by-bit reference.
        fn crc8_ref(data: &[u8]) -> u8 {
            let mut crc = 0u8;
            for &b in data {
                crc ^= b;
                for _ in 0..8 {
                    crc = if (crc & 0x80) != 0 { (crc << 1) ^ 0x07 } else { crc << 1 };
                }
            }
            crc
        }
        fn crc16_ref(data: &[u8]) -> u16 {
            let mut crc = 0u16;
            for &b in data {
                crc ^= (b as u16) << 8;
                for _ in 0..8 {
                    crc = if (crc & 0x8000) != 0 { (crc << 1) ^ 0x8005 } else { crc << 1 };
                }
            }
            crc
        }
        let mut payload = Vec::with_capacity(4099);
        let mut x = 0x9E37_79B9_7F4A_7C15u64;
        for _ in 0..4099 {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            payload.push((x & 0xFF) as u8);
        }
        for &len in &[0usize, 1, 2, 7, 8, 9, 63, 257, 4099] {
            assert_eq!(crc8_flac(&payload[..len]), crc8_ref(&payload[..len]));
            assert_eq!(crc16_flac(&payload[..len]), crc16_ref(&payload[..len]));
        }

        // Minimal MSB-first bit writer for building valid RFC 9639 32-bit LPC+Rice frames.
        struct TestBitWriter {
            out: Vec<u8>,
            acc: u64,
            bits: u32,
        }
        impl TestBitWriter {
            fn new() -> Self {
                Self { out: Vec::new(), acc: 0, bits: 0 }
            }
            fn write_bits(&mut self, val: u64, n: u32) {
                if n == 0 {
                    return;
                }
                if n > 32 {
                    self.write_bits(val >> 32, n - 32);
                    self.write_bits(val & 0xFFFF_FFFF, 32);
                    return;
                }
                let mask = if n == 32 { 0xFFFF_FFFF } else { (1u64 << n) - 1 };
                self.acc = (self.acc << n) | (val & mask);
                self.bits += n;
                while self.bits >= 8 {
                    self.bits -= 8;
                    self.out.push(((self.acc >> self.bits) & 0xFF) as u8);
                }
            }
            fn write_signed(&mut self, val: i64, n: u32) {
                let mask = if n == 64 { !0u64 } else { (1u64 << n) - 1 };
                self.write_bits((val as u64) & mask, n);
            }
            fn write_unary_zeros(&mut self, mut zeros: u64) {
                while zeros >= 32 {
                    self.write_bits(0, 32);
                    zeros -= 32;
                }
                if zeros > 0 {
                    self.write_bits(0, zeros as u32);
                }
                self.write_bits(1, 1);
            }
            fn write_rice(&mut self, signed: i64, k: u32) {
                let u: u64 = if signed >= 0 {
                    (signed as u64) << 1
                } else {
                    (((-signed - 1) as u64) << 1) | 1
                };
                self.write_unary_zeros(u >> k);
                if k > 0 {
                    self.write_bits(u & ((1u64 << k) - 1), k);
                }
            }
            fn align_zero(&mut self) {
                if self.bits > 0 {
                    let pad = 8 - self.bits;
                    self.write_bits(0, pad);
                }
            }
        }

        #[derive(Clone, Copy)]
        enum RiceSpec {
            Rice0(u32),       // method 0, param k (0..14)
            Rice1(u32),       // method 1, param k (0..30)
            EscapeZero,       // escape raw_bits = 0
            EscapeRaw(u32),   // escape raw_bits = b
        }

        #[allow(clippy::too_many_arguments)]
        fn encode_lpc_frame(
            frame_num: u64,
            order: usize,
            coeffs: &[i64],
            shift: u32,
            rice: RiceSpec,
            samples: &[i32],
        ) -> Vec<u8> {
            let bs = samples.len();
            let mut bw = TestBitWriter::new();
            bw.write_bits(0x3FFE, 14); // sync
            bw.write_bits(0, 1);       // reserved
            bw.write_bits(0, 1);       // fixed blocksize strategy
            bw.write_bits(7, 4);       // 16-bit explicit blocksize - 1
            bw.write_bits(10, 4);      // 48 kHz
            bw.write_bits(0, 4);       // mono (1 ch)
            bw.write_bits(0, 3);       // sample size from STREAMINFO (32-bit)
            bw.write_bits(0, 1);       // reserved
            // UTF-8 coded frame number (< 128)
            bw.write_bits(frame_num, 8);
            bw.write_bits((bs - 1) as u64, 16);
            let hdr_crc = crc8_flac(&bw.out);
            bw.write_bits(hdr_crc as u64, 8);

            // Subframe header: 0 pad, stype = 32 + (order - 1), 0 wasted
            bw.write_bits(0, 1);
            bw.write_bits((32 + order - 1) as u64, 6);
            bw.write_bits(0, 1);

            // Warmup samples (32-bit signed)
            for &s in &samples[..order] {
                bw.write_signed(s as i64, 32);
            }
            // LPC precision = 12 bits (encoded as 11), 5-bit shift, coefficients
            bw.write_bits(11, 4);
            bw.write_signed(shift as i64, 5);
            for &c in &coeffs[..order] {
                bw.write_signed(c, 12);
            }

            // Compute exact residuals matching `out[i] = residual + (sum >> shift)`
            let mut residuals = Vec::with_capacity(bs - order);
            for i in order..bs {
                let mut sum = 0i64;
                for j in 0..order {
                    sum = sum.wrapping_add(coeffs[j].wrapping_mul(samples[i - 1 - j] as i64));
                }
                residuals.push((samples[i] as i64).wrapping_sub(sum >> shift));
            }

            // Write single-partition residual (partition_order = 0)
            match rice {
                RiceSpec::Rice0(k) => {
                    bw.write_bits(0, 2); // method 0
                    bw.write_bits(0, 4); // partition order 0
                    bw.write_bits(k as u64, 4);
                    for &r in &residuals {
                        bw.write_rice(r, k);
                    }
                }
                RiceSpec::Rice1(k) => {
                    bw.write_bits(1, 2); // method 1
                    bw.write_bits(0, 4);
                    bw.write_bits(k as u64, 5);
                    for &r in &residuals {
                        bw.write_rice(r, k);
                    }
                }
                RiceSpec::EscapeZero => {
                    bw.write_bits(0, 2);
                    bw.write_bits(0, 4);
                    bw.write_bits(15, 4); // escape
                    bw.write_bits(0, 5);  // raw_bits = 0
                }
                RiceSpec::EscapeRaw(raw_bits) => {
                    bw.write_bits(0, 2);
                    bw.write_bits(0, 4);
                    bw.write_bits(15, 4);
                    bw.write_bits(raw_bits as u64, 5);
                    for &r in &residuals {
                        bw.write_signed(r, raw_bits);
                    }
                }
            }

            bw.align_zero();
            let crc16 = crc16_flac(&bw.out);
            bw.out.push((crc16 >> 8) as u8);
            bw.out.push((crc16 & 0xFF) as u8);
            bw.out
        }

        // Build 7 frames covering LPC-8, LPC-12, LPC-4, LPC-16, block_size==order, Rice k=0/3/14/18,
        // long unary > 64 zeros crossing refill_fast, and escape codes (raw_bits=0 & raw_bits=16).
        let gen_samples = |n: usize, seed: i64| -> Vec<i32> {
            (0..n)
                .map(|i| {
                    let t = (i as i64 + seed).wrapping_mul(17);
                    ((t % 1200) - 600) as i32
                })
                .collect()
        };
        let mut f0_samples = gen_samples(96, 1);
        // Force a large residual on f0 to trigger a >64 unary zero run in Rice k=0.
        f0_samples[20] += 40;
        let f1_samples = gen_samples(128, 13);
        let f2_samples = gen_samples(64, 29);
        let f3_samples = gen_samples(80, 47);
        let f4_samples = gen_samples(8, 71);   // block_size == order (8)
        let f5_samples = gen_samples(12, 83);  // block_size == order (12)
        // Frame 6: exact predicted sequence so all residuals == 0 (EscapeZero).
        let mut f6_samples = vec![100i32, 120, 140, 160, 180, 200, 220, 240];
        let c8 = [64i64, -32, 16, -8, 4, -2, 1, 0];
        for i in 8..40 {
            let mut sum = 0i64;
            for j in 0..8 {
                sum = sum.wrapping_add(c8[j].wrapping_mul(f6_samples[i - 1 - j] as i64));
            }
            f6_samples.push((sum >> 6) as i32);
        }

        let c12 = [32i64, -16, 12, -8, 6, -4, 3, -2, 2, -1, 1, -1];
        let c4 = [48i64, -24, 12, -6];
        let c16 = [24i64, -12, 8, -6, 5, -4, 3, -2, 2, -2, 1, -1, 1, -1, 1, 0];

        struct LpcFrameSpec<'a> {
            order: usize,
            coeffs: &'a [i64],
            shift: u32,
            rice: RiceSpec,
            samples: &'a [i32],
        }
        let mut expected_all = Vec::new();
        let mut frames_bytes = Vec::new();
        let specs = [
            LpcFrameSpec { order: 8, coeffs: &c8, shift: 6, rice: RiceSpec::Rice0(0), samples: &f0_samples },
            LpcFrameSpec { order: 12, coeffs: &c12, shift: 5, rice: RiceSpec::Rice0(3), samples: &f1_samples },
            LpcFrameSpec { order: 4, coeffs: &c4, shift: 6, rice: RiceSpec::Rice0(14), samples: &f2_samples },
            LpcFrameSpec { order: 16, coeffs: &c16, shift: 5, rice: RiceSpec::Rice1(18), samples: &f3_samples },
            LpcFrameSpec { order: 8, coeffs: &c8, shift: 6, rice: RiceSpec::EscapeRaw(16), samples: &f4_samples },
            LpcFrameSpec { order: 12, coeffs: &c12, shift: 5, rice: RiceSpec::Rice0(5), samples: &f5_samples },
            LpcFrameSpec { order: 8, coeffs: &c8, shift: 6, rice: RiceSpec::EscapeZero, samples: &f6_samples },
        ];
        for (idx, sp) in specs.iter().enumerate() {
            frames_bytes.extend_from_slice(&encode_lpc_frame(
                idx as u64, sp.order, sp.coeffs, sp.shift, sp.rice, sp.samples,
            ));
            expected_all.extend_from_slice(sp.samples);
        }

        let total_samples = expected_all.len() as u64;
        let mut flac = Vec::new();
        flac.extend_from_slice(b"fLaC");
        flac.extend_from_slice(&[0x80, 0x00, 0x00, 34]); // last metadata block, STREAMINFO
        flac.extend_from_slice(&[0x00, 0x08, 0x00, 0x80]); // min=8, max=128
        flac.extend_from_slice(&[0u8; 6]);
        let packed: u64 = (48000u64 << 44) | (31u64 << 36) | total_samples; // 1ch, 32-bit
        flac.extend_from_slice(&packed.to_be_bytes());
        flac.extend_from_slice(&[0u8; 16]);
        let frame_start_offset = flac.len();
        flac.extend_from_slice(&frames_bytes);

        let mut cursor = std::io::Cursor::new(&flac);
        let header = parse_flac_header_reader(&mut cursor).expect("parse header");
        let mut decoded = Vec::new();
        let n_dec = stream_flac_blocks_reader(std::io::Cursor::new(&flac), &header, |slab, _, _| {
            decoded.extend_from_slice(slab);
        })
        .expect("decode multi-frame 32-bit LPC+Rice FLAC");
        assert_eq!(n_dec, total_samples);
        assert_eq!(decoded, expected_all);

        // 2. Corrupt frame-0 header CRC-8 -> must fail with CRC-8 mismatch.
        let mut bad_crc8 = flac.clone();
        bad_crc8[frame_start_offset + 7] ^= 0xFF;
        let err8 = stream_flac_blocks_reader(std::io::Cursor::new(&bad_crc8), &header, |_, _, _| {})
            .unwrap_err();
        assert!(
            matches!(err8, FlacIoError::Decode(ref m) if m.contains("CRC-8")),
            "expected CRC-8 mismatch, got: {err8:?}"
        );

        // 3. Corrupt final frame CRC-16 -> must fail with CRC-16 mismatch.
        let mut bad_crc16 = flac.clone();
        let last = bad_crc16.len() - 1;
        bad_crc16[last] ^= 0x01;
        let err16 = stream_flac_blocks_reader(std::io::Cursor::new(&bad_crc16), &header, |_, _, _| {})
            .unwrap_err();
        assert!(
            matches!(err16, FlacIoError::Decode(ref m) if m.contains("CRC-16")),
            "expected CRC-16 mismatch, got: {err16:?}"
        );
    }
}
