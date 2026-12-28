// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 FLAC VERIFIER Contributors
//! Multi-format lossless audio container abstraction (`AudioFormat`), magic-byte
//! detection, shared pure-Rust ID3v2 tag/artwork parser, and unified single-pass
//! streaming dispatch across FLAC, WAV/RF64, AIFF/AIFC, ALAC (`.m4a`), and WavPack (`.wv`).

#![allow(clippy::needless_range_loop)]

#[cfg(not(target_arch = "wasm32"))]
use std::fs::File;
#[cfg(not(target_arch = "wasm32"))]
use std::io::BufReader;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::aiff_io::{
    parse_aiff_header_bundle_reader, parse_aiff_header_reader, stream_aiff_planar_cancellable,
};
#[cfg(not(target_arch = "wasm32"))]
use crate::aiff_io::read_aiff_pictures_reader;
use crate::alac_io;
use crate::flac_io::{
    classify_flac_io_error, parse_flac_header_reader, parse_id3v2_total_bytes,
    read_flac_header_bundle_reader, stream_flac_planar_cancellable, verify_signature_reader,
    FlacHeaderMetadataBundle, FlacIoError, FlacPicture, FlacVorbisTags, ParsedFlacHeader,
    MAX_FLAC_IMAGE_BYTES,
};
#[cfg(not(target_arch = "wasm32"))]
use crate::flac_io::{normalize_path_fs, read_flac_pictures, read_flac_vorbis_tags, retry_io};
use crate::model::Md5Report;
use crate::wav_io::{
    parse_wav_header_bundle_reader, parse_wav_header_reader, stream_wav_planar_cancellable,
};
#[cfg(not(target_arch = "wasm32"))]
use crate::wav_io::read_wav_pictures_reader;
use crate::wavpack_io;

/// Informative note attached to 32-bit IEEE float PCM containers when the
/// integer LSB bit-depth padding audit is intentionally skipped.
pub const FLOAT_PCM_BDI_SKIPPED_NOTE: &str =
    "32-bit float PCM container: integer bit-depth padding check skipped";

/// Supported lossless audio container formats.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum AudioFormat {
    #[default]
    Flac,
    Wav,
    Aiff,
    Alac,
    WavPack,
}

/// Low-level PCM stream layout carried by `ParsedFlacHeader` for single-pass
/// bounded-memory streaming without re-parsing container headers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PcmStreamLayout {
    #[default]
    Flac,
    WavUnsigned8,
    WavSignedLe16,
    WavSignedLe24,
    WavSignedLe32,
    WavFloatLe32,
    AiffSignedBe8,
    AiffSignedBe16,
    AiffSignedBe24,
    AiffSignedBe32,
    AiffSignedLe16,
    AiffSignedLe24,
    AiffSignedLe32,
    AiffFloatBe32,
    Alac,
    WavPack,
}

impl AudioFormat {
    /// Detects container format strictly from leading magic bytes, never trusting
    /// filename extensions alone.
    ///
    /// Recognized signatures:
    /// - FLAC: `fLaC`, or valid `ID3` (ID3v2) header followed by `fLaC` within `prefix`
    /// - WAV: `RIFF....WAVE` or `RF64....WAVE`
    /// - AIFF: `FORM....AIFF` or `FORM....AIFC`
    /// - ALAC / ISO-BMFF: `<size >= 12>ftyp`
    /// - WavPack: `wvpk`
    pub fn from_magic(prefix: &[u8]) -> Option<AudioFormat> {
        if prefix.len() >= 4 {
            if &prefix[0..4] == b"fLaC" {
                return Some(AudioFormat::Flac);
            }
            if &prefix[0..4] == b"wvpk" {
                return Some(AudioFormat::WavPack);
            }
        }
        if prefix.len() >= 12 {
            if (&prefix[0..4] == b"RIFF" || &prefix[0..4] == b"RF64") && &prefix[8..12] == b"WAVE" {
                return Some(AudioFormat::Wav);
            }
            if &prefix[0..4] == b"FORM" && (&prefix[8..12] == b"AIFF" || &prefix[8..12] == b"AIFC")
            {
                return Some(AudioFormat::Aiff);
            }
            if u32::from_be_bytes([prefix[0], prefix[1], prefix[2], prefix[3]]) >= 12
                && &prefix[4..8] == b"ftyp"
            {
                return Some(AudioFormat::Alac);
            }
        }
        if prefix.len() >= 10 && &prefix[0..3] == b"ID3" {
            let hdr10: [u8; 10] = prefix[0..10].try_into().ok()?;
            if let Some(total) = parse_id3v2_total_bytes(&hdr10) {
                if let Ok(off) = usize::try_from(total) {
                    if off.checked_add(4).is_some_and(|end| end <= prefix.len())
                        && &prefix[off..off + 4] == b"fLaC"
                    {
                        return Some(AudioFormat::Flac);
                    }
                }
            }
        }
        None
    }

    /// Lowercase filename extensions supported by the engine (without leading dot).
    pub const fn supported_extensions() -> &'static [&'static str] {
        &["flac", "wav", "aif", "aiff", "m4a", "wv"]
    }

    /// Returns `true` when `ext` (with or without leading `.`) matches a supported extension.
    pub fn is_supported_extension(ext: &str) -> bool {
        let clean = ext.strip_prefix('.').unwrap_or(ext);
        Self::supported_extensions()
            .iter()
            .any(|candidate| clean.eq_ignore_ascii_case(candidate))
    }

    /// Short uppercase container label used in metadata, PDF reports, and UI badges.
    pub const fn as_str(&self) -> &'static str {
        match self {
            AudioFormat::Flac => "FLAC",
            AudioFormat::Wav => "WAV",
            AudioFormat::Aiff => "AIFF",
            AudioFormat::Alac => "ALAC",
            AudioFormat::WavPack => "WavPack",
        }
    }

    /// Returns `true` when the container specification defines an embedded PCM MD5 checksum.
    pub const fn supports_md5(&self) -> bool {
        matches!(self, AudioFormat::Flac | AudioFormat::WavPack)
    }
}

/// Returns `true` when `path` carries a supported lossless audio extension
/// (`.flac`, `.wav`, `.aif`, `.aiff`, `.m4a`, `.wv`, ASCII case-insensitive).
pub fn is_supported_audio_path(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(AudioFormat::is_supported_extension)
}

/// Returns `true` when a raw filename string ends with a supported audio extension.
pub fn is_supported_audio_filename(name: &str) -> bool {
    let Some((_, ext)) = name.rsplit_once('.') else {
        return false;
    };
    AudioFormat::is_supported_extension(ext)
}

/// Strips a trailing supported audio extension (`.flac`, `.wav`, `.aif`, `.aiff`,
/// `.m4a`, `.wv`, case-insensitive) from `filename`, returning the original string
/// if none matches.
pub fn strip_supported_audio_extension(filename: &str) -> &str {
    if let Some((stem, ext)) = filename.rsplit_once('.') {
        if AudioFormat::is_supported_extension(ext) && !stem.is_empty() {
            return stem;
        }
    }
    filename
}

/// Detects the container format from a seekable stream by inspecting magic bytes,
/// including arbitrarily sized leading ID3v2 wrappers around FLAC streams.
/// Always rewinds the stream back to offset `0` before returning.
pub fn detect_format_reader<R: Read + Seek>(reader: &mut R) -> std::io::Result<Option<AudioFormat>> {
    reader.seek(SeekFrom::Start(0))?;
    let mut head = [0u8; 12];
    let mut read_total = 0usize;
    while read_total < head.len() {
        match reader.read(&mut head[read_total..]) {
            Ok(0) => break,
            Ok(n) => read_total += n,
            Err(ref e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    if let Some(fmt) = AudioFormat::from_magic(&head[..read_total]) {
        reader.seek(SeekFrom::Start(0))?;
        return Ok(Some(fmt));
    }
    if read_total >= 3 && &head[0..3] == b"ID3" {
        reader.seek(SeekFrom::Start(0))?;
        let is_flac = verify_signature_reader(reader);
        reader.seek(SeekFrom::Start(0))?;
        if is_flac {
            return Ok(Some(AudioFormat::Flac));
        }
        return Ok(None);
    }
    reader.seek(SeekFrom::Start(0))?;
    Ok(None)
}

/// Parses a FLAC, WAV/RF64, AIFF/AIFC, ALAC, or WavPack header from any seekable
/// reader by magic bytes.
///
/// Hybrid WavPack streams require a companion `.wvc` file on disk and are
/// rejected immediately on bare `Read + Seek` streams.
pub fn parse_audio_header_reader<R: Read + Seek>(
    reader: &mut R,
) -> Result<ParsedFlacHeader, String> {
    let fmt = detect_format_reader(reader)
        .map_err(|e| format!("I/O error: {e}"))?
        .ok_or_else(|| {
            "Unsupported or invalid audio signature (expected FLAC, WAV, AIFF, ALAC, or WavPack)"
                .to_string()
        })?;
    match fmt {
        AudioFormat::Flac => parse_flac_header_reader(reader),
        AudioFormat::Wav => parse_wav_header_reader(reader),
        AudioFormat::Aiff => parse_aiff_header_reader(reader),
        AudioFormat::Alac => alac_io::parse_alac_header_reader(reader),
        AudioFormat::WavPack => {
            let hdr = wavpack_io::parse_wavpack_header_reader(reader)?;
            if hdr.wavpack_hybrid {
                return Err(wavpack_io::ERR_WAVPACK_HYBRID_NO_WVC.to_string());
            }
            Ok(hdr)
        }
    }
}

/// Parses container header, display tags, and optional front-cover artwork in one open.
///
/// Hybrid WavPack streams require a companion `.wvc` file on disk and are
/// rejected immediately on bare `Read + Seek` streams.
pub fn read_audio_header_bundle_reader<R: Read + Seek>(
    reader: &mut R,
    include_picture: bool,
) -> Result<FlacHeaderMetadataBundle, String> {
    let fmt = detect_format_reader(reader)
        .map_err(|e| format!("I/O error: {e}"))?
        .ok_or_else(|| {
            "Unsupported or invalid audio signature (expected FLAC, WAV, AIFF, ALAC, or WavPack)"
                .to_string()
        })?;
    match fmt {
        AudioFormat::Flac => read_flac_header_bundle_reader(reader, include_picture),
        AudioFormat::Wav => parse_wav_header_bundle_reader(reader, include_picture),
        AudioFormat::Aiff => parse_aiff_header_bundle_reader(reader, include_picture),
        AudioFormat::Alac => alac_io::parse_alac_header_bundle_reader(reader, include_picture),
        AudioFormat::WavPack => {
            let bundle = wavpack_io::parse_wavpack_header_bundle_reader(reader, include_picture)?;
            if bundle.header.wavpack_hybrid {
                return Err(wavpack_io::ERR_WAVPACK_HYBRID_NO_WVC.to_string());
            }
            Ok(bundle)
        }
    }
}

/// Streams planar signed `i32` sample blocks from FLAC, WAV/RF64, AIFF/AIFC, ALAC,
/// or WavPack in bounded memory with cooperative cancellation.
pub fn stream_audio_planar_cancellable<R, F>(
    reader: R,
    header: &ParsedFlacHeader,
    cancel: Option<&AtomicBool>,
    on_block: F,
) -> Result<u64, FlacIoError>
where
    R: Read + Seek,
    F: FnMut(&[&[i32]], usize, u64),
{
    stream_audio_planar_with_md5_cancellable(reader, header, cancel, None, on_block)
}

/// Streams planar signed `i32` sample blocks across all supported lossless formats,
/// optionally computing inline WavPack MD5 (for 32-bit float and 8-bit unsigned
/// streams) in the exact same single streaming pass.
pub fn stream_audio_planar_with_md5_cancellable<R, F>(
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
    match header.format {
        AudioFormat::Flac => stream_flac_planar_cancellable(reader, header, cancel, on_block),
        AudioFormat::Wav => stream_wav_planar_cancellable(reader, header, cancel, on_block),
        AudioFormat::Aiff => stream_aiff_planar_cancellable(reader, header, cancel, on_block),
        AudioFormat::Alac => alac_io::stream_alac_planar_cancellable(reader, header, cancel, on_block),
        AudioFormat::WavPack => {
            wavpack_io::stream_wavpack_planar_with_md5(reader, header, cancel, raw_md5_out, on_block)
        }
    }
}

/// Formats a `FlacIoError` with container-accurate wording while keeping FLAC
/// diagnostics byte-for-byte identical to `classify_flac_io_error`.
pub fn classify_audio_io_error(err: &FlacIoError, format: AudioFormat) -> String {
    if format == AudioFormat::Flac {
        return classify_flac_io_error(err);
    }
    let label = format.as_str();
    match err {
        FlacIoError::Cancelled => "Analysis cancelled".to_string(),
        FlacIoError::TruncatedStream { .. } => {
            format!(
                "truncated {label} stream: {err}; file ended before completing declared audio frames"
            )
        }
        FlacIoError::Io(e) => {
            let msg = e.to_string();
            if e.kind() == std::io::ErrorKind::UnexpectedEof {
                format!(
                    "truncated {label} stream: {msg}; file ended before completing declared audio frames"
                )
            } else {
                format!("I/O error: {msg}")
            }
        }
        FlacIoError::Decode(msg) => format!("{label} decode error: {msg}"),
    }
}

/// Parses an already-open seekable file header while resolving companion `.wvc`
/// correction files for hybrid WavPack streams on disk.
#[cfg(not(target_arch = "wasm32"))]
pub fn parse_audio_header_from_open_file<R: Read + Seek>(
    path: &Path,
    reader: &mut R,
) -> Result<ParsedFlacHeader, String> {
    let fmt = detect_format_reader(reader)
        .map_err(|e| format!("I/O error: {e}"))?
        .ok_or_else(|| {
            "Unsupported or invalid audio signature (expected FLAC, WAV, AIFF, ALAC, or WavPack)"
                .to_string()
        })?;
    match fmt {
        AudioFormat::Flac => parse_flac_header_reader(reader),
        AudioFormat::Wav => parse_wav_header_reader(reader),
        AudioFormat::Aiff => parse_aiff_header_reader(reader),
        AudioFormat::Alac => alac_io::parse_alac_header_reader(reader),
        AudioFormat::WavPack => {
            let mut hdr = wavpack_io::parse_wavpack_header_reader(reader)?;
            if hdr.wavpack_hybrid {
                let wvc = wavpack_io::find_wavpack_correction_path(path)
                    .ok_or_else(|| wavpack_io::ERR_WAVPACK_HYBRID_NO_WVC.to_string())?;
                hdr.wvc_path = Some(wvc);
            }
            Ok(hdr)
        }
    }
}

/// Parses an already-open seekable file header bundle while resolving companion
/// `.wvc` correction files for hybrid WavPack streams on disk.
#[cfg(not(target_arch = "wasm32"))]
pub fn read_audio_header_bundle_from_open_file<R: Read + Seek>(
    path: &Path,
    reader: &mut R,
    include_picture: bool,
) -> Result<FlacHeaderMetadataBundle, String> {
    let fmt = detect_format_reader(reader)
        .map_err(|e| format!("I/O error: {e}"))?
        .ok_or_else(|| {
            "Unsupported or invalid audio signature (expected FLAC, WAV, AIFF, ALAC, or WavPack)"
                .to_string()
        })?;
    match fmt {
        AudioFormat::Flac => read_flac_header_bundle_reader(reader, include_picture),
        AudioFormat::Wav => parse_wav_header_bundle_reader(reader, include_picture),
        AudioFormat::Aiff => parse_aiff_header_bundle_reader(reader, include_picture),
        AudioFormat::Alac => alac_io::parse_alac_header_bundle_reader(reader, include_picture),
        AudioFormat::WavPack => {
            let mut bundle =
                wavpack_io::parse_wavpack_header_bundle_reader(reader, include_picture)?;
            if bundle.header.wavpack_hybrid {
                let wvc = wavpack_io::find_wavpack_correction_path(path)
                    .ok_or_else(|| wavpack_io::ERR_WAVPACK_HYBRID_NO_WVC.to_string())?;
                bundle.header.wvc_path = Some(wvc);
            }
            Ok(bundle)
        }
    }
}

/// Convenience file-path wrapper around `parse_audio_header_from_open_file`.
#[cfg(not(target_arch = "wasm32"))]
pub fn parse_audio_header(path: &Path) -> Result<ParsedFlacHeader, String> {
    let norm = normalize_path_fs(path);
    let file = retry_io(|| File::open(&norm)).map_err(|e| format!("OSError: {e}"))?;
    let mut reader = BufReader::with_capacity(64 * 1024, file);
    parse_audio_header_from_open_file(path, &mut reader)
}

/// Convenience file-path wrapper around `read_audio_header_bundle_from_open_file`.
#[cfg(not(target_arch = "wasm32"))]
pub fn read_audio_header_bundle(
    path: &Path,
    include_picture: bool,
) -> Result<FlacHeaderMetadataBundle, String> {
    let norm = normalize_path_fs(path);
    let file = retry_io(|| File::open(&norm)).map_err(|e| format!("OSError: {e}"))?;
    let mut reader = BufReader::with_capacity(64 * 1024, file);
    read_audio_header_bundle_from_open_file(path, &mut reader, include_picture)
}

/// Reads display tags from any supported audio file (FLAC Vorbis comments, WAV
/// `LIST/INFO` + `id3 `, AIFF `NAME`/`AUTH`/`ID3 `, ALAC `ilst`, or WavPack APEv2/ID3v1).
#[cfg(not(target_arch = "wasm32"))]
pub fn read_audio_tags(path: &Path) -> Option<FlacVorbisTags> {
    let norm = normalize_path_fs(path);
    let file = retry_io(|| File::open(&norm)).ok()?;
    let mut reader = BufReader::with_capacity(64 * 1024, file);
    let fmt = detect_format_reader(&mut reader).ok()??;
    match fmt {
        AudioFormat::Flac => read_flac_vorbis_tags(path),
        AudioFormat::Wav => parse_wav_header_bundle_reader(&mut reader, false)
            .ok()
            .map(|b| b.tags),
        AudioFormat::Aiff => parse_aiff_header_bundle_reader(&mut reader, false)
            .ok()
            .map(|b| b.tags),
        AudioFormat::Alac => alac_io::parse_alac_header_bundle_reader(&mut reader, false)
            .ok()
            .map(|b| b.tags),
        AudioFormat::WavPack => wavpack_io::read_wavpack_tags_reader(&mut reader),
    }
}

/// Reads embedded artwork from any supported audio file (FLAC `PICTURE` blocks,
/// WAV/AIFF embedded ID3v2 `APIC`/`PIC`, ALAC `covr`, or WavPack APEv2 `Cover Art`),
/// Front Cover (`type == 3`) first.
#[cfg(not(target_arch = "wasm32"))]
pub fn read_audio_pictures(path: &Path, max_bytes: usize) -> Vec<FlacPicture> {
    let norm = normalize_path_fs(path);
    let Ok(file) = retry_io(|| File::open(&norm)) else {
        return Vec::new();
    };
    let mut reader = BufReader::with_capacity(64 * 1024, file);
    let Ok(Some(fmt)) = detect_format_reader(&mut reader) else {
        return Vec::new();
    };
    match fmt {
        AudioFormat::Flac => read_flac_pictures(path, max_bytes),
        AudioFormat::Wav => read_wav_pictures_reader(&mut reader, max_bytes),
        AudioFormat::Aiff => read_aiff_pictures_reader(&mut reader, max_bytes),
        AudioFormat::Alac => alac_io::read_alac_pictures_reader(&mut reader, max_bytes),
        AudioFormat::WavPack => wavpack_io::read_wavpack_pictures_reader(&mut reader, max_bytes),
    }
}

/// Converts a normalized 32-bit IEEE float PCM sample (`[-1.0, 1.0]`) to a signed
/// 32-bit integer sample for the unified planar DSP pipeline.
///
/// Non-finite inputs (`NaN`, `+/-Inf`) are sanitized to `0` per NH1.1 hardening.
/// Because `i32` provides 31 bits of magnitude precision vs 24 bits in `f32`,
/// scaling by `2^31` preserves full 24-bit mantissa accuracy with zero added
/// quantization noise when converted back via `1 / 2^31`.
#[inline]
pub(crate) fn f32_pcm_to_i32(sample: f32) -> i32 {
    if !sample.is_finite() {
        return 0;
    }
    let clamped = sample.clamp(-1.0_f32, 1.0_f32) as f64;
    let scaled = (clamped * 2_147_483_648.0_f64).round_ties_even();
    if scaled >= (i32::MAX as f64) {
        i32::MAX
    } else if scaled <= (i32::MIN as f64) {
        i32::MIN
    } else {
        scaled as i32
    }
}

/// Reads exactly `buf.len()` bytes unless EOF is reached early, returning the
/// actual number of bytes read (`< buf.len()` strictly indicates EOF).
pub(crate) fn read_up_to<R: Read>(reader: &mut R, buf: &mut [u8]) -> std::io::Result<usize> {
    let mut filled = 0usize;
    while filled < buf.len() {
        match reader.read(&mut buf[filled..]) {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(ref e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(filled)
}

// ─── SHARED PURE-RUST ID3v2 TAG & APIC ARTWORK PARSER ────────────────────────

/// Decodes a Latin-1 (ISO-8859-1) byte slice into UTF-8.
pub(crate) fn decode_latin1_trimmed(bytes: &[u8]) -> String {
    let trimmed = bytes
        .iter()
        .copied()
        .take_while(|&b| b != 0)
        .map(char::from)
        .collect::<String>();
    trimmed.trim().to_string()
}

fn decode_utf16_bytes(bytes: &[u8], big_endian: bool) -> String {
    let mut units = Vec::with_capacity(bytes.len() / 2);
    let mut i = 0usize;
    while i + 1 < bytes.len() {
        let u = if big_endian {
            u16::from_be_bytes([bytes[i], bytes[i + 1]])
        } else {
            u16::from_le_bytes([bytes[i], bytes[i + 1]])
        };
        if u == 0 {
            break;
        }
        units.push(u);
        i += 2;
    }
    String::from_utf16_lossy(&units).trim().to_string()
}

fn decode_id3_text(encoding: u8, data: &[u8]) -> String {
    match encoding {
        0 => decode_latin1_trimmed(data),
        1 => {
            if data.len() >= 2 && data[0] == 0xFE && data[1] == 0xFF {
                decode_utf16_bytes(&data[2..], true)
            } else if data.len() >= 2 && data[0] == 0xFF && data[1] == 0xFE {
                decode_utf16_bytes(&data[2..], false)
            } else {
                decode_utf16_bytes(data, false)
            }
        }
        2 => decode_utf16_bytes(data, true),
        3 => {
            let end = data.iter().position(|&b| b == 0).unwrap_or(data.len());
            String::from_utf8_lossy(&data[..end]).trim().to_string()
        }
        _ => String::new(),
    }
}

fn skip_id3_terminated_string(data: &[u8], encoding: u8) -> Option<usize> {
    match encoding {
        0 | 3 => data.iter().position(|&b| b == 0).map(|p| p + 1),
        1 | 2 => {
            let mut i = 0usize;
            while i + 1 < data.len() {
                if data[i] == 0 && data[i + 1] == 0 {
                    return Some(i + 2);
                }
                i += 2;
            }
            None
        }
        _ => None,
    }
}

fn remove_unsync(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        out.push(bytes[i]);
        if bytes[i] == 0xFF && i + 1 < bytes.len() && bytes[i + 1] == 0x00 {
            i += 2;
        } else {
            i += 1;
        }
    }
    out
}

fn decode_syncsafe_u32(b: [u8; 4]) -> Option<u32> {
    if b.iter().any(|&x| (x & 0x80) != 0) {
        return None;
    }
    Some(
        ((b[0] as u32) << 21)
            | ((b[1] as u32) << 14)
            | ((b[2] as u32) << 7)
            | (b[3] as u32),
    )
}

fn parse_apic_v23_v24(data: &[u8], max_bytes: usize) -> Option<FlacPicture> {
    if data.len() < 4 {
        return None;
    }
    let encoding = data[0];
    let rest = &data[1..];
    let mime_nul = rest.iter().position(|&b| b == 0)?;
    let mime_type = String::from_utf8_lossy(&rest[..mime_nul]).trim().to_string();
    let after_mime = rest.get(mime_nul + 1..)?;
    if after_mime.is_empty() {
        return None;
    }
    let picture_type = after_mime[0] as u32;
    let desc_and_img = &after_mime[1..];
    let desc_skip = skip_id3_terminated_string(desc_and_img, encoding)?;
    let img = desc_and_img.get(desc_skip..)?;
    if img.is_empty() || img.len() > max_bytes {
        return None;
    }
    Some(FlacPicture {
        picture_type,
        mime_type,
        data: img.to_vec(),
    })
}

fn parse_pic_v22(data: &[u8], max_bytes: usize) -> Option<FlacPicture> {
    if data.len() < 6 {
        return None;
    }
    let encoding = data[0];
    let fmt3 = String::from_utf8_lossy(&data[1..4]).to_ascii_lowercase();
    let mime_type = match fmt3.as_str() {
        "jpg" => "image/jpeg".to_string(),
        "png" => "image/png".to_string(),
        other => format!("image/{other}"),
    };
    let picture_type = data[4] as u32;
    let desc_and_img = &data[5..];
    let desc_skip = skip_id3_terminated_string(desc_and_img, encoding)?;
    let img = desc_and_img.get(desc_skip..)?;
    if img.is_empty() || img.len() > max_bytes {
        return None;
    }
    Some(FlacPicture {
        picture_type,
        mime_type,
        data: img.to_vec(),
    })
}

/// Extracted display metadata and artwork from an embedded ID3v2 tag chunk.
#[derive(Debug, Default)]
pub(crate) struct ParsedId3v2Metadata {
    pub tags: FlacVorbisTags,
    pub vendor: Option<String>,
    pub pictures: Vec<FlacPicture>,
}

/// Pure-Rust ID3v2 (v2.2 / v2.3 / v2.4) tag and APIC/PIC artwork parser shared
/// by WAV (`id3 `/`ID3 `) and AIFF (`ID3 `) containers.
pub(crate) fn parse_id3v2_metadata(
    payload: &[u8],
    include_pictures: bool,
    max_image_bytes: usize,
) -> Option<ParsedId3v2Metadata> {
    if payload.len() < 10 || &payload[0..3] != b"ID3" {
        return None;
    }
    let major = payload[3];
    if !matches!(major, 2..=4) || payload[4] == 0xFF {
        return None;
    }
    let flags = payload[5];
    let tag_size = decode_syncsafe_u32([payload[6], payload[7], payload[8], payload[9]])? as usize;
    let body_end = 10usize.saturating_add(tag_size).min(payload.len());
    let raw_body = &payload[10..body_end];

    let global_unsync = (flags & 0x80) != 0;
    let owned_body: Vec<u8>;
    let body: &[u8] = if global_unsync && major < 4 {
        owned_body = remove_unsync(raw_body);
        &owned_body
    } else {
        raw_body
    };

    let mut pos = 0usize;
    // Skip optional extended header in v2.3 / v2.4
    if (flags & 0x40) != 0 && major >= 3 && body.len() >= 4 {
        let ext_len = if major == 4 {
            decode_syncsafe_u32([body[0], body[1], body[2], body[3]]).unwrap_or(0) as usize
        } else {
            let raw_ext = u32::from_be_bytes([body[0], body[1], body[2], body[3]]) as usize;
            let ext_len = raw_ext.checked_add(4)?;
            if ext_len > body.len() {
                return None;
            }
            ext_len
        };
        if ext_len <= body.len() {
            pos = ext_len;
        }
    }

    let mut out = ParsedId3v2Metadata::default();
    let max_pic = max_image_bytes.min(MAX_FLAC_IMAGE_BYTES);
    let mut frames_seen = 0usize;

    if major == 2 {
        while pos + 6 <= body.len() && frames_seen < 512 {
            let id = &body[pos..pos + 3];
            if id == [0, 0, 0] || !id.iter().all(|b| b.is_ascii_alphanumeric()) {
                break;
            }
            let flen = ((body[pos + 3] as usize) << 16)
                | ((body[pos + 4] as usize) << 8)
                | (body[pos + 5] as usize);
            pos += 6;
            if flen == 0 || pos.checked_add(flen).is_none_or(|e| e > body.len()) {
                break;
            }
            let fdata = &body[pos..pos + flen];
            pos += flen;
            frames_seen += 1;

            match id {
                b"TT2" if out.tags.title.is_empty() && fdata.len() >= 2 => {
                    out.tags.title = decode_id3_text(fdata[0], &fdata[1..]);
                }
                b"TP1" if out.tags.artist.is_empty() && fdata.len() >= 2 => {
                    out.tags.artist = decode_id3_text(fdata[0], &fdata[1..]);
                }
                b"TP2" if out.tags.album_artist.is_empty() && fdata.len() >= 2 => {
                    out.tags.album_artist = decode_id3_text(fdata[0], &fdata[1..]);
                }
                b"TAL" if out.tags.album.is_empty() && fdata.len() >= 2 => {
                    out.tags.album = decode_id3_text(fdata[0], &fdata[1..]);
                }
                b"TYE" if out.tags.date.is_empty() && fdata.len() >= 2 => {
                    out.tags.date = decode_id3_text(fdata[0], &fdata[1..]);
                }
                b"TRK" if out.tags.track_number.is_empty() && fdata.len() >= 2 => {
                    out.tags.track_number = decode_id3_text(fdata[0], &fdata[1..]);
                }
                b"TPA" if out.tags.disc_number.is_empty() && fdata.len() >= 2 => {
                    out.tags.disc_number = decode_id3_text(fdata[0], &fdata[1..]);
                }
                b"TSS" if out.vendor.is_none() && fdata.len() >= 2 => {
                    let v = decode_id3_text(fdata[0], &fdata[1..]);
                    if !v.is_empty() {
                        out.vendor = Some(v);
                    }
                }
                b"PIC" if include_pictures => {
                    if let Some(pic) = parse_pic_v22(fdata, max_pic) {
                        out.pictures.push(pic);
                    }
                }
                _ => {}
            }
        }
    } else {
        while pos + 10 <= body.len() && frames_seen < 512 {
            let id = &body[pos..pos + 4];
            if id == [0, 0, 0, 0] || !id.iter().all(|b| b.is_ascii_alphanumeric()) {
                break;
            }
            let size_bytes = [body[pos + 4], body[pos + 5], body[pos + 6], body[pos + 7]];
            let flen = if major == 4 {
                match decode_syncsafe_u32(size_bytes) {
                    Some(n) => n as usize,
                    None => u32::from_be_bytes(size_bytes) as usize,
                }
            } else {
                u32::from_be_bytes(size_bytes) as usize
            };
            let fflags1 = body[pos + 9];
            pos += 10;
            if flen == 0 || pos.checked_add(flen).is_none_or(|e| e > body.len()) {
                break;
            }
            let raw_fdata = &body[pos..pos + flen];
            pos += flen;
            frames_seen += 1;

            // Skip compressed or encrypted frames safely.
            if major == 3 && (fflags1 & 0xC0) != 0 {
                continue;
            }
            if major == 4 && (fflags1 & 0x0C) != 0 {
                continue;
            }

            let mut fslice = raw_fdata;
            if major == 4 && (fflags1 & 0x01) != 0 {
                // Data length indicator (4 bytes)
                if fslice.len() < 4 {
                    continue;
                }
                fslice = &fslice[4..];
            }
            let owned_frame: Vec<u8>;
            let fdata: &[u8] = if major == 4 && (global_unsync || (fflags1 & 0x02) != 0) {
                owned_frame = remove_unsync(fslice);
                &owned_frame
            } else {
                fslice
            };

            match id {
                b"TIT2" if out.tags.title.is_empty() && fdata.len() >= 2 => {
                    out.tags.title = decode_id3_text(fdata[0], &fdata[1..]);
                }
                b"TPE1" if out.tags.artist.is_empty() && fdata.len() >= 2 => {
                    out.tags.artist = decode_id3_text(fdata[0], &fdata[1..]);
                }
                b"TPE2" if out.tags.album_artist.is_empty() && fdata.len() >= 2 => {
                    out.tags.album_artist = decode_id3_text(fdata[0], &fdata[1..]);
                }
                b"TALB" if out.tags.album.is_empty() && fdata.len() >= 2 => {
                    out.tags.album = decode_id3_text(fdata[0], &fdata[1..]);
                }
                b"TDRC" | b"TYER" if out.tags.date.is_empty() && fdata.len() >= 2 => {
                    out.tags.date = decode_id3_text(fdata[0], &fdata[1..]);
                }
                b"TRCK" if out.tags.track_number.is_empty() && fdata.len() >= 2 => {
                    out.tags.track_number = decode_id3_text(fdata[0], &fdata[1..]);
                }
                b"TPOS" if out.tags.disc_number.is_empty() && fdata.len() >= 2 => {
                    out.tags.disc_number = decode_id3_text(fdata[0], &fdata[1..]);
                }
                b"TSSE" if out.vendor.is_none() && fdata.len() >= 2 => {
                    let v = decode_id3_text(fdata[0], &fdata[1..]);
                    if !v.is_empty() {
                        out.vendor = Some(v);
                    }
                }
                b"APIC" if include_pictures => {
                    if let Some(pic) = parse_apic_v23_v24(fdata, max_pic) {
                        out.pictures.push(pic);
                    }
                }
                _ => {}
            }
        }
    }

    // Prioritize Front Cover (type == 3) first while preserving order otherwise.
    out.pictures
        .sort_by_key(|p| if p.picture_type == 3 { 0u8 } else { 1u8 });
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn id3v23_extended_header_overflow_returns_none_without_panic() {
        for ext_size in [0xFFFF_FFFCu32, 0xFFFF_FFFFu32] {
            let mut buf = Vec::new();
            buf.extend_from_slice(b"ID3");
            buf.push(3); // v2.3
            buf.push(0);
            buf.push(0x40); // extended header flag
            // syncsafe tag size = 16 bytes
            buf.extend_from_slice(&[0, 0, 0, 16]);
            buf.extend_from_slice(&ext_size.to_be_bytes());
            buf.extend_from_slice(&[0u8; 12]);
            assert!(
                parse_id3v2_metadata(&buf, true, MAX_FLAC_IMAGE_BYTES).is_none(),
                "ID3v2.3 extended header size {ext_size:#x} must cleanly return None"
            );
        }
    }
}
