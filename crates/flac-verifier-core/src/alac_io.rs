// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 FLAC VERIFIER Contributors
//! ALAC (`.m4a` / ISO-BMFF) bounded container probing, `ilst`/`covr` metadata
//! extraction, and single-pass planar streaming decode via a pure-Rust ISO-BMFF
//! walker and `symphonia` (`alac`).
//!
//! Uses a strict bounded pure-Rust ISO-BMFF atom walker for probing, metadata/artwork
//! parsing, and sample tables so:
//! - Lossy AAC (`mp4a`) and other non-ALAC codecs are rejected before decoding.
//! - Oversized `covr` artwork (> 25 MiB) is skipped via `Seek` without reading into RAM.
//! - Non-`faststart` files (`moov` after `mdat`) work over generic `Read + Seek` streams,
//!   including in-memory `Cursor<&[u8]>` on `wasm32-unknown-unknown`.
//! - Crafted ALAC magic cookies (`frame_length == 0` or `> 65_536`, unsupported bit depths,
//!   invalid channel counts) are rejected before instantiating `AlacDecoder`.

#![allow(clippy::needless_range_loop)]

#[cfg(not(target_arch = "wasm32"))]
use std::fs::File;
#[cfg(not(target_arch = "wasm32"))]
use std::io::BufReader;
use std::io::{ErrorKind, Read, Seek, SeekFrom};
#[cfg(not(target_arch = "wasm32"))]
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use symphonia::core::audio::{AudioBufferRef, Signal};
use symphonia::core::codecs::{CodecParameters, DecoderOptions, CODEC_TYPE_ALAC};
use symphonia::core::formats::Packet;

use crate::audio_io::{AudioFormat, PcmStreamLayout};
#[cfg(not(target_arch = "wasm32"))]
use crate::flac_io::{normalize_path_fs, retry_io};
use crate::flac_io::{
    FlacHeaderMetadataBundle, FlacIoError, FlacPicture, FlacVorbisTags, ParsedFlacHeader,
    MAX_FLAC_IMAGE_BYTES,
};

pub const ERR_AAC_IN_M4A: &str = "Lossy AAC inside .m4a container (not ALAC lossless)";

const MAX_BOX_DEPTH: usize = 16;
const MAX_MOOV_BYTES: u64 = 64 * 1024 * 1024;
const MAX_ILST_BYTES: u64 = 32 * 1024 * 1024;
const MAX_TEXT_TAG_BYTES: u64 = 1024 * 1024;
const MAX_STSZ_SAMPLES: usize = 4_000_000;
const MAX_STSC_ENTRIES: usize = 1_000_000;
const MAX_STCO_ENTRIES: usize = 1_000_000;
const MAX_STTS_ENTRIES: usize = 1_000_000;
const MAX_SAMPLE_PACKET_BYTES: usize = 16 * 1024 * 1024;
const MAX_BOXES_PER_LEVEL: usize = 4096;
const MAX_ALAC_FRAME_LENGTH: u32 = 65_536;
const MAX_SAMPLE_RATE: u32 = 1_536_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum M4aCodec {
    Alac,
    Aac,
    Other(String),
}

#[derive(Debug, Clone, Copy)]
struct BoxSpan {
    fourcc: [u8; 4],
    payload_start: u64,
    end: u64,
}

#[derive(Debug, Clone, Copy)]
struct StscEntry {
    first_chunk: u32,
    samples_per_chunk: u32,
}

#[derive(Debug, Clone, Copy)]
struct SttsEntry {
    sample_count: u32,
    sample_delta: u32,
}

#[derive(Debug, Clone)]
enum StszTable {
    Constant { sample_size: u32, sample_count: u32 },
    Variable { sizes: Vec<u32> },
}

impl StszTable {
    fn sample_count(&self) -> usize {
        match self {
            StszTable::Constant { sample_count, .. } => *sample_count as usize,
            StszTable::Variable { sizes } => sizes.len(),
        }
    }

    fn size_at(&self, idx: usize) -> Option<u32> {
        match self {
            StszTable::Constant {
                sample_size,
                sample_count,
            } => {
                if idx < (*sample_count as usize) {
                    Some(*sample_size)
                } else {
                    None
                }
            }
            StszTable::Variable { sizes } => sizes.get(idx).copied(),
        }
    }

    fn total_bytes(&self) -> u64 {
        match self {
            StszTable::Constant {
                sample_size,
                sample_count,
            } => (*sample_size as u64).saturating_mul(*sample_count as u64),
            StszTable::Variable { sizes } => sizes.iter().map(|&s| s as u64).sum(),
        }
    }
}

#[derive(Debug, Clone)]
struct AlacCookieInfo {
    raw_cookie: Vec<u8>,
    frame_length: u32,
    bits_per_sample: u32,
    channels: u32,
    sample_rate: u32,
}

#[derive(Debug, Clone, Default)]
struct TrackScan {
    handler_type: Option<[u8; 4]>,
    sample_entry_fourcc: Option<[u8; 4]>,
    is_audio_candidate: bool,
    mdhd_timescale: u32,
    mdhd_duration: u64,
    cookie: Option<AlacCookieInfo>,
    cookie_error: Option<String>,
    stts_span: Option<BoxSpan>,
    stsz_span: Option<BoxSpan>,
    stsc_span: Option<BoxSpan>,
    stco_span: Option<(BoxSpan, bool)>,
}

#[derive(Debug, Default)]
struct IlstScan {
    tags: FlacVorbisTags,
    vendor: Option<String>,
    pictures: Vec<FlacPicture>,
}

fn read_exact_at<R: Read + Seek>(
    reader: &mut R,
    offset: u64,
    buf: &mut [u8],
) -> Result<(), String> {
    reader
        .seek(SeekFrom::Start(offset))
        .map_err(|e| format!("MP4 seek error: {e}"))?;
    reader
        .read_exact(buf)
        .map_err(|e| format!("MP4 truncated read: {e}"))
}

fn read_box_header_strict<R: Read + Seek>(
    reader: &mut R,
    pos: u64,
    parent_end: u64,
) -> Result<Option<BoxSpan>, String> {
    if pos.saturating_add(8) > parent_end {
        return Ok(None);
    }
    let mut hdr = [0u8; 8];
    read_exact_at(reader, pos, &mut hdr)?;
    let size32 = u32::from_be_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]);
    let fourcc: [u8; 4] = hdr[4..8].try_into().unwrap();
    let (payload_start, end) = if size32 == 1 {
        if pos.saturating_add(16) > parent_end {
            return Err("MP4 extended 64-bit box header exceeds parent bounds".to_string());
        }
        let mut ext = [0u8; 8];
        reader
            .read_exact(&mut ext)
            .map_err(|e| format!("MP4 truncated 64-bit box size: {e}"))?;
        let size64 = u64::from_be_bytes(ext);
        if size64 < 16 {
            return Err("MP4 invalid 64-bit box size (< 16)".to_string());
        }
        let end = pos
            .checked_add(size64)
            .ok_or_else(|| "MP4 64-bit box size overflow".to_string())?;
        (pos + 16, end)
    } else if size32 == 0 {
        (pos + 8, parent_end)
    } else {
        if size32 < 8 {
            return Err(format!("MP4 invalid box size {size32} (< 8)"));
        }
        let end = pos
            .checked_add(size32 as u64)
            .ok_or_else(|| "MP4 box size overflow".to_string())?;
        (pos + 8, end)
    };
    if end > parent_end {
        return Err(format!(
            "MP4 box '{}' exceeds parent bounds ({end} > {parent_end})",
            format_fourcc(&fourcc)
        ));
    }
    Ok(Some(BoxSpan {
        fourcc,
        payload_start,
        end,
    }))
}

/// Top-level box reader that tolerates a truncated trailing `mdat` so that
/// streaming can detect `FlacIoError::TruncatedStream` cleanly on `faststart` files.
fn read_top_level_box<R: Read + Seek>(
    reader: &mut R,
    pos: u64,
    file_len: u64,
) -> Result<Option<(BoxSpan, bool)>, String> {
    if pos.saturating_add(8) > file_len {
        return Ok(None);
    }
    let mut hdr = [0u8; 8];
    read_exact_at(reader, pos, &mut hdr)?;
    let size32 = u32::from_be_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]);
    let fourcc: [u8; 4] = hdr[4..8].try_into().unwrap();
    let (payload_start, raw_end) = if size32 == 1 {
        if pos.saturating_add(16) > file_len {
            return Err("MP4 extended 64-bit box header truncated".to_string());
        }
        let mut ext = [0u8; 8];
        reader
            .read_exact(&mut ext)
            .map_err(|e| format!("MP4 truncated 64-bit box size: {e}"))?;
        let size64 = u64::from_be_bytes(ext);
        if size64 < 16 {
            return Err("MP4 invalid 64-bit box size (< 16)".to_string());
        }
        let end = pos
            .checked_add(size64)
            .ok_or_else(|| "MP4 64-bit box size overflow".to_string())?;
        (pos + 16, end)
    } else if size32 == 0 {
        (pos + 8, file_len)
    } else {
        if size32 < 8 {
            return Err(format!("MP4 invalid box size {size32} (< 8)"));
        }
        let end = pos
            .checked_add(size32 as u64)
            .ok_or_else(|| "MP4 box size overflow".to_string())?;
        (pos + 8, end)
    };
    let exceeds_eof = raw_end > file_len;
    Ok(Some((
        BoxSpan {
            fourcc,
            payload_start,
            end: raw_end,
        },
        exceeds_eof,
    )))
}

fn format_fourcc(fourcc: &[u8; 4]) -> String {
    let mut out = String::with_capacity(4);
    for &b in fourcc {
        if b.is_ascii_graphic() || b == b' ' {
            out.push(b as char);
        } else {
            out.push('?');
        }
    }
    out
}

fn is_recognized_audio_fourcc(fourcc: &[u8; 4]) -> bool {
    matches!(
        fourcc,
        b"alac"
            | b"mp4a"
            | b"Opus"
            | b"mp3 "
            | b".mp3"
            | b"ac-3"
            | b"ec-3"
            | b"ulaw"
            | b"alaw"
            | b"lpcm"
            | b"sowt"
            | b"twos"
            | b"in24"
            | b"in32"
            | b"fl32"
            | b"fl64"
            | b"fLaC"
            | b"samr"
            | b"sawb"
    )
}

fn find_moov_box<R: Read + Seek>(reader: &mut R) -> Result<BoxSpan, String> {
    let file_len = reader
        .seek(SeekFrom::End(0))
        .map_err(|e| format!("MP4 seek error: {e}"))?;
    if file_len < 12 {
        return Err("Not a valid MP4/M4A container (missing ftyp box)".to_string());
    }
    let Some((first, first_exceeds)) = read_top_level_box(reader, 0, file_len)? else {
        return Err("Not a valid MP4/M4A container (missing ftyp box)".to_string());
    };
    if &first.fourcc != b"ftyp" {
        return Err("Not a valid MP4/M4A container (missing ftyp box)".to_string());
    }
    if first_exceeds {
        return Err("MP4 ftyp box truncated".to_string());
    }

    let mut pos = first.end;
    let mut seen = 0usize;
    while pos < file_len && seen < MAX_BOXES_PER_LEVEL {
        seen += 1;
        let Some((span, exceeds_eof)) = read_top_level_box(reader, pos, file_len)? else {
            break;
        };
        if &span.fourcc == b"moov" {
            if exceeds_eof {
                return Err("MP4 moov box truncated".to_string());
            }
            let payload_len = span.end.saturating_sub(span.payload_start);
            if payload_len > MAX_MOOV_BYTES {
                return Err(format!(
                    "MP4 moov box exceeds 64 MiB limit ({payload_len} bytes)"
                ));
            }
            return Ok(span);
        }
        if exceeds_eof || span.end <= pos {
            break;
        }
        pos = span.end;
    }

    Err("MP4 container missing moov box".to_string())
}

fn validate_and_build_cookie(raw_cookie: &[u8]) -> Result<AlacCookieInfo, String> {
    if raw_cookie.len() != 24 && raw_cookie.len() != 48 {
        return Err(format!(
            "Invalid ALAC magic cookie length {} (expected 24 or 48)",
            raw_cookie.len()
        ));
    }
    let frame_length =
        u32::from_be_bytes([raw_cookie[0], raw_cookie[1], raw_cookie[2], raw_cookie[3]]);
    let compatible_version = raw_cookie[4];
    let bits_per_sample = raw_cookie[5] as u32;
    let channels = raw_cookie[9] as u32;
    let sample_rate =
        u32::from_be_bytes([raw_cookie[20], raw_cookie[21], raw_cookie[22], raw_cookie[23]]);

    if compatible_version != 0 {
        return Err(format!(
            "Unsupported ALAC compatible version {compatible_version}"
        ));
    }
    if frame_length == 0 || frame_length > MAX_ALAC_FRAME_LENGTH {
        return Err(format!(
            "Invalid ALAC frame_length {frame_length} (expected 1..={MAX_ALAC_FRAME_LENGTH})"
        ));
    }
    if !matches!(bits_per_sample, 16 | 24 | 32) {
        return Err(format!(
            "Unsupported ALAC bit depth {bits_per_sample} (expected 16, 24, or 32)"
        ));
    }
    if !(1..=8).contains(&channels) {
        return Err(format!(
            "Unsupported ALAC channel count {channels} (expected 1..=8)"
        ));
    }

    if raw_cookie.len() == 48 {
        let info_size =
            u32::from_be_bytes([raw_cookie[24], raw_cookie[25], raw_cookie[26], raw_cookie[27]]);
        let info_id = &raw_cookie[28..32];
        let info_ver =
            u32::from_be_bytes([raw_cookie[32], raw_cookie[33], raw_cookie[34], raw_cookie[35]]);
        let layout_tag =
            u32::from_be_bytes([raw_cookie[36], raw_cookie[37], raw_cookie[38], raw_cookie[39]]);
        let res1 =
            u32::from_be_bytes([raw_cookie[40], raw_cookie[41], raw_cookie[42], raw_cookie[43]]);
        let res2 =
            u32::from_be_bytes([raw_cookie[44], raw_cookie[45], raw_cookie[46], raw_cookie[47]]);
        if info_size != 24 || info_id != b"chan" || info_ver != 0 || res1 != 0 || res2 != 0 {
            return Err("Invalid ALAC 48-byte channel layout box".to_string());
        }
        let expected_ch = match layout_tag {
            0x64_0001 => 1,
            0x65_0002 => 2,
            0x71_0003 => 3,
            0x74_0004 => 4,
            0x78_0005 => 5,
            0x7C_0006 => 6,
            0x8E_0007 => 7,
            0x7F_0008 => 8,
            _ => return Err(format!("Invalid ALAC channel layout tag 0x{layout_tag:08X}")),
        };
        if channels != expected_ch {
            return Err(format!(
                "ALAC channel count {channels} does not match channel layout tag ({expected_ch})"
            ));
        }
    }

    Ok(AlacCookieInfo {
        raw_cookie: raw_cookie.to_vec(),
        frame_length,
        bits_per_sample,
        channels,
        sample_rate,
    })
}

fn find_alac_cookie_in_boxes<R: Read + Seek>(
    reader: &mut R,
    start: u64,
    end: u64,
    depth: usize,
) -> Result<Option<AlacCookieInfo>, String> {
    if depth > MAX_BOX_DEPTH {
        return Err("MP4 box nesting depth exceeded limit".to_string());
    }
    let mut pos = start;
    let mut seen = 0usize;
    while pos < end && seen < MAX_BOXES_PER_LEVEL {
        seen += 1;
        let Some(child) = read_box_header_strict(reader, pos, end)? else {
            break;
        };
        if &child.fourcc == b"alac" {
            let plen = child.end.saturating_sub(child.payload_start);
            if plen == 28 || plen == 52 {
                let mut buf = vec![0u8; plen as usize];
                read_exact_at(reader, child.payload_start, &mut buf)?;
                if buf[0..4] != [0, 0, 0, 0] {
                    return Err("Unsupported ALAC magic cookie box version/flags".to_string());
                }
                return validate_and_build_cookie(&buf[4..]).map(Some);
            } else if plen == 24 || plen == 48 {
                let mut buf = vec![0u8; plen as usize];
                read_exact_at(reader, child.payload_start, &mut buf)?;
                return validate_and_build_cookie(&buf).map(Some);
            } else {
                return Err(format!("Invalid ALAC magic cookie box length {plen}"));
            }
        } else if &child.fourcc == b"wave" {
            if let Some(found) =
                find_alac_cookie_in_boxes(reader, child.payload_start, child.end, depth + 1)?
            {
                return Ok(Some(found));
            }
        }
        if child.end <= pos {
            break;
        }
        pos = child.end;
    }
    Ok(None)
}

fn parse_stsd_box<R: Read + Seek>(
    reader: &mut R,
    stsd: BoxSpan,
    depth: usize,
    track: &mut TrackScan,
) -> Result<(), String> {
    if depth > MAX_BOX_DEPTH {
        return Err("MP4 box nesting depth exceeded limit".to_string());
    }
    let plen = stsd.end.saturating_sub(stsd.payload_start);
    if plen < 16 {
        return Ok(());
    }
    let mut hdr = [0u8; 8];
    read_exact_at(reader, stsd.payload_start, &mut hdr)?;
    let entry_count = u32::from_be_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]);
    if entry_count == 0 {
        return Ok(());
    }
    let Some(entry) = read_box_header_strict(reader, stsd.payload_start + 8, stsd.end)? else {
        return Ok(());
    };
    track.sample_entry_fourcc = Some(entry.fourcc);
    if track.handler_type.is_none() && is_recognized_audio_fourcc(&entry.fourcc) {
        track.is_audio_candidate = true;
    }
    if &entry.fourcc == b"alac" && (track.handler_type == Some(*b"soun") || track.is_audio_candidate)
    {
        let e_plen = entry.end.saturating_sub(entry.payload_start);
        if e_plen < 28 {
            track.cookie_error = Some("Truncated ALAC AudioSampleEntry".to_string());
            return Ok(());
        }
        let mut entry_head = [0u8; 28];
        read_exact_at(reader, entry.payload_start, &mut entry_head)?;
        let version = u16::from_be_bytes([entry_head[8], entry_head[9]]);
        let child_off = match version {
            0 => 28u64,
            1 => 44u64,
            2 => 64u64,
            _ => {
                track.cookie_error =
                    Some(format!("Unsupported AudioSampleEntry version {version}"));
                return Ok(());
            }
        };
        let child_start = entry.payload_start.saturating_add(child_off);
        if child_start > entry.end {
            track.cookie_error = Some("Truncated ALAC AudioSampleEntry extension".to_string());
            return Ok(());
        }
        match find_alac_cookie_in_boxes(reader, child_start, entry.end, depth + 1) {
            Ok(Some(cookie)) => track.cookie = Some(cookie),
            Ok(None) => track.cookie_error = Some("Missing ALAC magic cookie box".to_string()),
            Err(e) => track.cookie_error = Some(e),
        }
    }
    Ok(())
}

fn scan_stbl_box<R: Read + Seek>(
    reader: &mut R,
    stbl: BoxSpan,
    depth: usize,
    track: &mut TrackScan,
) -> Result<(), String> {
    if depth > MAX_BOX_DEPTH {
        return Err("MP4 box nesting depth exceeded limit".to_string());
    }
    let mut pos = stbl.payload_start;
    let mut seen = 0usize;
    while pos < stbl.end && seen < MAX_BOXES_PER_LEVEL {
        seen += 1;
        let Some(child) = read_box_header_strict(reader, pos, stbl.end)? else {
            break;
        };
        match &child.fourcc {
            b"stsd" if track.sample_entry_fourcc.is_none() => {
                parse_stsd_box(reader, child, depth + 1, track)?;
            }
            b"stts" if track.stts_span.is_none() => track.stts_span = Some(child),
            b"stsz" if track.stsz_span.is_none() => track.stsz_span = Some(child),
            b"stsc" if track.stsc_span.is_none() => track.stsc_span = Some(child),
            b"stco" if track.stco_span.is_none() => track.stco_span = Some((child, false)),
            b"co64" if track.stco_span.is_none() => track.stco_span = Some((child, true)),
            _ => {}
        }
        if child.end <= pos {
            break;
        }
        pos = child.end;
    }
    Ok(())
}

fn scan_minf_box<R: Read + Seek>(
    reader: &mut R,
    minf: BoxSpan,
    depth: usize,
    track: &mut TrackScan,
) -> Result<(), String> {
    if depth > MAX_BOX_DEPTH {
        return Err("MP4 box nesting depth exceeded limit".to_string());
    }
    let mut pos = minf.payload_start;
    let mut seen = 0usize;
    while pos < minf.end && seen < MAX_BOXES_PER_LEVEL {
        seen += 1;
        let Some(child) = read_box_header_strict(reader, pos, minf.end)? else {
            break;
        };
        if &child.fourcc == b"stbl" {
            scan_stbl_box(reader, child, depth + 1, track)?;
        }
        if child.end <= pos {
            break;
        }
        pos = child.end;
    }
    Ok(())
}

fn scan_mdia_box<R: Read + Seek>(
    reader: &mut R,
    mdia: BoxSpan,
    depth: usize,
    track: &mut TrackScan,
) -> Result<(), String> {
    if depth > MAX_BOX_DEPTH {
        return Err("MP4 box nesting depth exceeded limit".to_string());
    }
    let mut pos = mdia.payload_start;
    let mut seen = 0usize;
    while pos < mdia.end && seen < MAX_BOXES_PER_LEVEL {
        seen += 1;
        let Some(child) = read_box_header_strict(reader, pos, mdia.end)? else {
            break;
        };
        match &child.fourcc {
            b"hdlr" => {
                let plen = child.end.saturating_sub(child.payload_start);
                if plen >= 12 {
                    let mut buf = [0u8; 12];
                    read_exact_at(reader, child.payload_start, &mut buf)?;
                    let htype: [u8; 4] = buf[8..12].try_into().unwrap();
                    track.handler_type = Some(htype);
                    track.is_audio_candidate = &htype == b"soun";
                }
            }
            b"mdhd" => {
                let plen = child.end.saturating_sub(child.payload_start);
                if plen >= 20 {
                    let mut buf = [0u8; 32];
                    let take = (plen as usize).min(buf.len());
                    read_exact_at(reader, child.payload_start, &mut buf[..take])?;
                    let version = buf[0];
                    if version == 0 && take >= 20 {
                        track.mdhd_timescale =
                            u32::from_be_bytes([buf[12], buf[13], buf[14], buf[15]]);
                        track.mdhd_duration =
                            u32::from_be_bytes([buf[16], buf[17], buf[18], buf[19]]) as u64;
                    } else if version == 1 && take >= 32 {
                        track.mdhd_timescale =
                            u32::from_be_bytes([buf[20], buf[21], buf[22], buf[23]]);
                        track.mdhd_duration = u64::from_be_bytes([
                            buf[24], buf[25], buf[26], buf[27], buf[28], buf[29], buf[30], buf[31],
                        ]);
                    }
                }
            }
            b"minf" => scan_minf_box(reader, child, depth + 1, track)?,
            _ => {}
        }
        if child.end <= pos {
            break;
        }
        pos = child.end;
    }
    Ok(())
}

fn scan_trak_box<R: Read + Seek>(
    reader: &mut R,
    trak: BoxSpan,
    depth: usize,
) -> Result<TrackScan, String> {
    if depth > MAX_BOX_DEPTH {
        return Err("MP4 box nesting depth exceeded limit".to_string());
    }
    let mut track = TrackScan::default();
    let mut pos = trak.payload_start;
    let mut seen = 0usize;
    while pos < trak.end && seen < MAX_BOXES_PER_LEVEL {
        seen += 1;
        let Some(child) = read_box_header_strict(reader, pos, trak.end)? else {
            break;
        };
        if &child.fourcc == b"mdia" {
            scan_mdia_box(reader, child, depth + 1, &mut track)?;
        }
        if child.end <= pos {
            break;
        }
        pos = child.end;
    }
    Ok(track)
}

fn select_audio_track(tracks: Vec<TrackScan>) -> Result<TrackScan, String> {
    let audio_tracks: Vec<TrackScan> = tracks
        .into_iter()
        .filter(|t| {
            if let Some(ht) = t.handler_type {
                &ht == b"soun"
            } else {
                t.is_audio_candidate
            }
        })
        .collect();
    if audio_tracks.is_empty() {
        return Err("M4A container has no audio track".to_string());
    }
    if let Some(pos) = audio_tracks
        .iter()
        .position(|t| t.sample_entry_fourcc == Some(*b"alac"))
    {
        return Ok(audio_tracks.into_iter().nth(pos).unwrap());
    }
    Ok(audio_tracks.into_iter().next().unwrap())
}

fn parse_stts_box<R: Read + Seek>(
    reader: &mut R,
    span: BoxSpan,
) -> Result<(Vec<SttsEntry>, u64, u64), String> {
    let plen = span.end.saturating_sub(span.payload_start);
    if plen < 8 {
        return Err("MP4 truncated stts box".to_string());
    }
    let mut hdr = [0u8; 8];
    read_exact_at(reader, span.payload_start, &mut hdr)?;
    let entry_count = u32::from_be_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]) as usize;
    let remaining = plen - 8;
    if (entry_count as u64).saturating_mul(8) > remaining {
        return Err("MP4 stts entry_count exceeds box bounds".to_string());
    }
    if entry_count > MAX_STTS_ENTRIES {
        return Err(format!("MP4 stts entry_count {entry_count} exceeds cap"));
    }
    let mut raw = vec![0u8; entry_count * 8];
    reader
        .read_exact(&mut raw)
        .map_err(|e| format!("MP4 truncated stts entries: {e}"))?;

    let mut entries = Vec::with_capacity(entry_count);
    let mut total_packets = 0u64;
    let mut total_samples = 0u64;
    for chunk in raw.as_chunks::<8>().0 {
        let count = u32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
        let delta = u32::from_be_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]);
        total_packets = total_packets.saturating_add(count as u64);
        total_samples = total_samples.saturating_add((count as u64).saturating_mul(delta as u64));
        entries.push(SttsEntry {
            sample_count: count,
            sample_delta: delta,
        });
    }
    Ok((entries, total_packets, total_samples))
}

fn parse_stsz_box<R: Read + Seek>(reader: &mut R, span: BoxSpan) -> Result<StszTable, String> {
    let plen = span.end.saturating_sub(span.payload_start);
    if plen < 12 {
        return Err("MP4 truncated stsz box".to_string());
    }
    let mut hdr = [0u8; 12];
    read_exact_at(reader, span.payload_start, &mut hdr)?;
    let sample_size = u32::from_be_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]);
    let sample_count = u32::from_be_bytes([hdr[8], hdr[9], hdr[10], hdr[11]]);
    if sample_size != 0 {
        if sample_size as usize > MAX_SAMPLE_PACKET_BYTES {
            return Err(format!(
                "MP4 constant stsz sample_size {sample_size} exceeds 16 MiB packet cap"
            ));
        }
        return Ok(StszTable::Constant {
            sample_size,
            sample_count,
        });
    }
    let count = sample_count as usize;
    let remaining = plen - 12;
    if (count as u64).saturating_mul(4) > remaining {
        return Err("MP4 stsz sample_count exceeds box bounds".to_string());
    }
    if count > MAX_STSZ_SAMPLES {
        return Err(format!(
            "MP4 stsz sample_count {count} exceeds limit ({MAX_STSZ_SAMPLES})"
        ));
    }
    let mut raw = vec![0u8; count * 4];
    reader
        .read_exact(&mut raw)
        .map_err(|e| format!("MP4 truncated stsz table: {e}"))?;
    let mut sizes = Vec::with_capacity(count);
    for chunk in raw.as_chunks::<4>().0 {
        let sz = u32::from_be_bytes(*chunk);
        if sz as usize > MAX_SAMPLE_PACKET_BYTES {
            return Err(format!(
                "MP4 stsz packet size {sz} exceeds 16 MiB packet cap"
            ));
        }
        sizes.push(sz);
    }
    Ok(StszTable::Variable { sizes })
}

fn parse_stsc_box<R: Read + Seek>(reader: &mut R, span: BoxSpan) -> Result<Vec<StscEntry>, String> {
    let plen = span.end.saturating_sub(span.payload_start);
    if plen < 8 {
        return Err("MP4 truncated stsc box".to_string());
    }
    let mut hdr = [0u8; 8];
    read_exact_at(reader, span.payload_start, &mut hdr)?;
    let entry_count = u32::from_be_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]) as usize;
    let remaining = plen - 8;
    if (entry_count as u64).saturating_mul(12) > remaining {
        return Err("MP4 stsc entry_count exceeds box bounds".to_string());
    }
    if entry_count > MAX_STSC_ENTRIES {
        return Err(format!("MP4 stsc entry_count {entry_count} exceeds cap"));
    }
    let mut raw = vec![0u8; entry_count * 12];
    reader
        .read_exact(&mut raw)
        .map_err(|e| format!("MP4 truncated stsc table: {e}"))?;
    let mut entries = Vec::with_capacity(entry_count);
    let mut prev_first = 0u32;
    for chunk in raw.as_chunks::<12>().0 {
        let first_chunk = u32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
        let samples_per_chunk = u32::from_be_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]);
        if first_chunk < 1 {
            return Err("MP4 stsc first_chunk must be >= 1".to_string());
        }
        if first_chunk <= prev_first {
            return Err("MP4 stsc first_chunk values must be strictly increasing".to_string());
        }
        if samples_per_chunk == 0 {
            return Err("MP4 stsc samples_per_chunk must be >= 1".to_string());
        }
        prev_first = first_chunk;
        entries.push(StscEntry {
            first_chunk,
            samples_per_chunk,
        });
    }
    Ok(entries)
}

fn parse_stco_or_co64_box<R: Read + Seek>(
    reader: &mut R,
    span: BoxSpan,
    is_co64: bool,
) -> Result<Vec<u64>, String> {
    let plen = span.end.saturating_sub(span.payload_start);
    if plen < 8 {
        return Err("MP4 truncated stco/co64 box".to_string());
    }
    let mut hdr = [0u8; 8];
    read_exact_at(reader, span.payload_start, &mut hdr)?;
    let entry_count = u32::from_be_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]) as usize;
    let elem_size = if is_co64 { 8u64 } else { 4u64 };
    let remaining = plen - 8;
    if (entry_count as u64).saturating_mul(elem_size) > remaining {
        return Err("MP4 stco/co64 entry_count exceeds box bounds".to_string());
    }
    if entry_count > MAX_STCO_ENTRIES {
        return Err(format!(
            "MP4 stco/co64 entry_count {entry_count} exceeds cap"
        ));
    }
    let mut raw = vec![0u8; entry_count * (elem_size as usize)];
    reader
        .read_exact(&mut raw)
        .map_err(|e| format!("MP4 truncated stco/co64 table: {e}"))?;
    let mut offsets = Vec::with_capacity(entry_count);
    if is_co64 {
        for chunk in raw.as_chunks::<8>().0 {
            offsets.push(u64::from_be_bytes(*chunk));
        }
    } else {
        for chunk in raw.as_chunks::<4>().0 {
            offsets.push(u32::from_be_bytes(*chunk) as u64);
        }
    }
    Ok(offsets)
}

fn validate_chunk_sample_mapping(
    stsc: &[StscEntry],
    chunk_count: usize,
    total_packets: usize,
) -> Result<(), String> {
    if total_packets == 0 {
        return Ok(());
    }
    if stsc.is_empty() || chunk_count == 0 {
        return Err("MP4 missing stsc or stco/co64 chunk mapping".to_string());
    }
    if stsc[0].first_chunk != 1 {
        return Err("MP4 stsc first entry must start at chunk 1".to_string());
    }
    let mut mapped_packets = 0u64;
    for i in 0..stsc.len() {
        let start_chunk = stsc[i].first_chunk as usize;
        if start_chunk > chunk_count {
            return Err("MP4 stsc references chunk beyond stco/co64 count".to_string());
        }
        let end_chunk_excl = if i + 1 < stsc.len() {
            (stsc[i + 1].first_chunk as usize).min(chunk_count + 1)
        } else {
            chunk_count + 1
        };
        let n_chunks = end_chunk_excl.saturating_sub(start_chunk) as u64;
        mapped_packets = mapped_packets
            .saturating_add(n_chunks.saturating_mul(stsc[i].samples_per_chunk as u64));
        if mapped_packets >= total_packets as u64 {
            return Ok(());
        }
    }
    Err(format!(
        "MP4 stsc/stco maps only {mapped_packets} samples, expected {total_packets}"
    ))
}

fn decode_itunes_text(type_indicator: u32, payload: &[u8]) -> String {
    if type_indicator == 2 {
        let mut units = Vec::with_capacity(payload.len() / 2);
        for pair in payload.as_chunks::<2>().0 {
            let u = u16::from_be_bytes(*pair);
            if u == 0 {
                break;
            }
            units.push(u);
        }
        String::from_utf16_lossy(&units).trim().to_string()
    } else {
        let end = payload.iter().position(|&b| b == 0).unwrap_or(payload.len());
        String::from_utf8_lossy(&payload[..end]).trim().to_string()
    }
}

fn sniff_cover_mime(type_indicator: u32, data: &[u8]) -> String {
    if data.len() >= 3 && data[0] == 0xFF && data[1] == 0xD8 && data[2] == 0xFF {
        return "image/jpeg".to_string();
    }
    if data.len() >= 8 && &data[0..8] == b"\x89PNG\r\n\x1A\n" {
        return "image/png".to_string();
    }
    if data.len() >= 12 && &data[0..4] == b"RIFF" && &data[8..12] == b"WEBP" {
        return "image/webp".to_string();
    }
    match type_indicator {
        13 => "image/jpeg".to_string(),
        14 => "image/png".to_string(),
        _ => "application/octet-stream".to_string(),
    }
}

fn parse_ilst_box<R: Read + Seek>(
    reader: &mut R,
    ilst: BoxSpan,
    include_pictures: bool,
    max_image_bytes: usize,
    out: &mut IlstScan,
) -> Result<(), String> {
    let ilst_len = ilst.end.saturating_sub(ilst.payload_start);
    if ilst_len > MAX_ILST_BYTES {
        return Ok(());
    }
    let pic_cap = max_image_bytes.min(MAX_FLAC_IMAGE_BYTES) as u64;
    let mut pos = ilst.payload_start;
    let mut items_seen = 0usize;
    while pos < ilst.end && items_seen < MAX_BOXES_PER_LEVEL {
        items_seen += 1;
        let Some(item) = read_box_header_strict(reader, pos, ilst.end)? else {
            break;
        };
        let mut child_pos = item.payload_start;
        let mut children_seen = 0usize;
        while child_pos < item.end && children_seen < 64 {
            children_seen += 1;
            let Some(data_box) = read_box_header_strict(reader, child_pos, item.end)? else {
                break;
            };
            if &data_box.fourcc == b"data" {
                let dlen = data_box.end.saturating_sub(data_box.payload_start);
                if dlen >= 8 {
                    let mut dhdr = [0u8; 8];
                    read_exact_at(reader, data_box.payload_start, &mut dhdr)?;
                    let type_ind = u32::from_be_bytes([0, dhdr[1], dhdr[2], dhdr[3]]);
                    let payload_off = data_box.payload_start + 8;
                    let payload_len = dlen - 8;

                    if &item.fourcc == b"covr" {
                        if include_pictures && payload_len > 0 && payload_len <= pic_cap {
                            let mut img = vec![0u8; payload_len as usize];
                            read_exact_at(reader, payload_off, &mut img)?;
                            let mime_type = sniff_cover_mime(type_ind, &img);
                            out.pictures.push(FlacPicture {
                                picture_type: 3,
                                mime_type,
                                data: img,
                            });
                        }
                    } else if payload_len > 0 && payload_len <= MAX_TEXT_TAG_BYTES {
                        let mut payload = vec![0u8; payload_len as usize];
                        read_exact_at(reader, payload_off, &mut payload)?;
                        match &item.fourcc {
                            b"\xA9nam" if out.tags.title.is_empty() => {
                                out.tags.title = decode_itunes_text(type_ind, &payload);
                            }
                            b"\xA9ART" if out.tags.artist.is_empty() => {
                                out.tags.artist = decode_itunes_text(type_ind, &payload);
                            }
                            b"aART" if out.tags.album_artist.is_empty() => {
                                out.tags.album_artist = decode_itunes_text(type_ind, &payload);
                            }
                            b"\xA9alb" if out.tags.album.is_empty() => {
                                out.tags.album = decode_itunes_text(type_ind, &payload);
                            }
                            b"\xA9day" if out.tags.date.is_empty() => {
                                out.tags.date = decode_itunes_text(type_ind, &payload);
                            }
                            b"\xA9too" if out.vendor.is_none() => {
                                let v = decode_itunes_text(type_ind, &payload);
                                if !v.is_empty() {
                                    out.vendor = Some(v);
                                }
                            }
                            b"trkn" if out.tags.track_number.is_empty() && payload.len() >= 4 => {
                                let trk = u16::from_be_bytes([payload[2], payload[3]]);
                                if trk > 0 {
                                    out.tags.track_number = trk.to_string();
                                }
                            }
                            b"disk" if out.tags.disc_number.is_empty() && payload.len() >= 4 => {
                                let disc = u16::from_be_bytes([payload[2], payload[3]]);
                                if disc > 0 {
                                    out.tags.disc_number = disc.to_string();
                                }
                            }
                            _ => {}
                        }
                    }
                }
            }
            if data_box.end <= child_pos {
                break;
            }
            child_pos = data_box.end;
        }
        if item.end <= pos {
            break;
        }
        pos = item.end;
    }
    Ok(())
}

fn find_and_parse_ilst_in_meta<R: Read + Seek>(
    reader: &mut R,
    meta: BoxSpan,
    depth: usize,
    include_pictures: bool,
    max_image_bytes: usize,
    out: &mut IlstScan,
) -> Result<(), String> {
    if depth > MAX_BOX_DEPTH {
        return Err("MP4 box nesting depth exceeded limit".to_string());
    }
    let plen = meta.end.saturating_sub(meta.payload_start);
    if plen < 8 {
        return Ok(());
    }
    let mut probe = [0u8; 12];
    let take = (plen as usize).min(12);
    read_exact_at(reader, meta.payload_start, &mut probe[..take])?;

    // ISO 14496-12 `meta` is a FullBox (4-byte version/flags before child atoms),
    // though some legacy writers omit the 4-byte FullBox header.
    let child_start = if take >= 12
        && probe[0] == 0
        && matches!(&probe[8..12], b"hdlr" | b"ilst" | b"keys")
    {
        meta.payload_start + 4
    } else if take >= 8 && matches!(&probe[4..8], b"hdlr" | b"ilst" | b"keys") {
        meta.payload_start
    } else if probe[0..4] == [0, 0, 0, 0] {
        meta.payload_start + 4
    } else {
        meta.payload_start
    };

    let mut pos = child_start;
    let mut seen = 0usize;
    while pos < meta.end && seen < MAX_BOXES_PER_LEVEL {
        seen += 1;
        let Some(child) = read_box_header_strict(reader, pos, meta.end)? else {
            break;
        };
        if &child.fourcc == b"ilst" {
            parse_ilst_box(reader, child, include_pictures, max_image_bytes, out)?;
        }
        if child.end <= pos {
            break;
        }
        pos = child.end;
    }
    Ok(())
}

fn scan_udta_for_ilst<R: Read + Seek>(
    reader: &mut R,
    udta: BoxSpan,
    depth: usize,
    include_pictures: bool,
    max_image_bytes: usize,
    out: &mut IlstScan,
) -> Result<(), String> {
    if depth > MAX_BOX_DEPTH {
        return Err("MP4 box nesting depth exceeded limit".to_string());
    }
    let mut pos = udta.payload_start;
    let mut seen = 0usize;
    while pos < udta.end && seen < MAX_BOXES_PER_LEVEL {
        seen += 1;
        let Some(child) = read_box_header_strict(reader, pos, udta.end)? else {
            break;
        };
        if &child.fourcc == b"meta" {
            find_and_parse_ilst_in_meta(
                reader,
                child,
                depth + 1,
                include_pictures,
                max_image_bytes,
                out,
            )?;
        }
        if child.end <= pos {
            break;
        }
        pos = child.end;
    }
    Ok(())
}

struct MoovScanResult {
    selected_track: TrackScan,
    ilst: IlstScan,
}

fn scan_moov_box<R: Read + Seek>(
    reader: &mut R,
    parse_ilst: bool,
    include_pictures: bool,
    max_image_bytes: usize,
) -> Result<MoovScanResult, String> {
    let moov = find_moov_box(reader)?;
    let mut tracks = Vec::new();
    let mut ilst = IlstScan::default();
    let mut pos = moov.payload_start;
    let mut seen = 0usize;

    while pos < moov.end && seen < MAX_BOXES_PER_LEVEL {
        seen += 1;
        let Some(child) = read_box_header_strict(reader, pos, moov.end)? else {
            break;
        };
        match &child.fourcc {
            b"trak" => tracks.push(scan_trak_box(reader, child, 2)?),
            b"udta" if parse_ilst => {
                scan_udta_for_ilst(reader, child, 2, include_pictures, max_image_bytes, &mut ilst)?;
            }
            b"meta" if parse_ilst => {
                find_and_parse_ilst_in_meta(
                    reader,
                    child,
                    2,
                    include_pictures,
                    max_image_bytes,
                    &mut ilst,
                )?;
            }
            _ => {}
        }
        if child.end <= pos {
            break;
        }
        pos = child.end;
    }

    let selected_track = select_audio_track(tracks)?;
    Ok(MoovScanResult {
        selected_track,
        ilst,
    })
}

fn classify_track_codec(track: &TrackScan) -> Result<M4aCodec, String> {
    let Some(fourcc) = track.sample_entry_fourcc else {
        return Err("M4A container audio track has no sample entry in stsd".to_string());
    };
    match &fourcc {
        b"alac" => Ok(M4aCodec::Alac),
        b"mp4a" => Ok(M4aCodec::Aac),
        _ => Ok(M4aCodec::Other(format_fourcc(&fourcc))),
    }
}

pub fn probe_m4a_codec_reader<R: Read + Seek>(reader: &mut R) -> Result<M4aCodec, String> {
    let scan = scan_moov_box(reader, false, false, 0)?;
    let codec = classify_track_codec(&scan.selected_track);
    let _ = reader.seek(SeekFrom::Start(0));
    codec
}

#[cfg(not(target_arch = "wasm32"))]
pub fn is_lossless_m4a_path(path: &Path) -> bool {
    let norm = normalize_path_fs(path);
    let Ok(file) = retry_io(|| File::open(&norm)) else {
        return false;
    };
    let mut reader = BufReader::with_capacity(16 * 1024, file);
    matches!(probe_m4a_codec_reader(&mut reader), Ok(M4aCodec::Alac))
}

struct ParsedAlacTables {
    header: ParsedFlacHeader,
    cookie: AlacCookieInfo,
    mdhd_timescale: u32,
    stts: Vec<SttsEntry>,
    stsz: StszTable,
    stsc: Vec<StscEntry>,
    chunk_offsets: Vec<u64>,
    ilst: IlstScan,
}

fn parse_alac_tables_inner<R: Read + Seek>(
    reader: &mut R,
    parse_ilst: bool,
    include_pictures: bool,
    max_image_bytes: usize,
) -> Result<ParsedAlacTables, String> {
    let scan = scan_moov_box(reader, parse_ilst, include_pictures, max_image_bytes)?;
    let track = scan.selected_track;
    match classify_track_codec(&track)? {
        M4aCodec::Alac => {}
        M4aCodec::Aac => return Err(ERR_AAC_IN_M4A.to_string()),
        M4aCodec::Other(c) => {
            return Err(format!(
                "Unsupported non-ALAC codec inside .m4a container ({c})"
            ));
        }
    }

    if let Some(err) = track.cookie_error {
        return Err(err);
    }
    let mut cookie = track
        .cookie
        .ok_or_else(|| "Missing ALAC magic cookie box".to_string())?;
    let sample_rate = if cookie.sample_rate > 0 {
        cookie.sample_rate
    } else {
        track.mdhd_timescale
    };
    if sample_rate == 0 || sample_rate > MAX_SAMPLE_RATE {
        return Err(format!("Invalid ALAC sample_rate {sample_rate}"));
    }
    if cookie.sample_rate == 0 {
        cookie.raw_cookie[20..24].copy_from_slice(&sample_rate.to_be_bytes());
        cookie.sample_rate = sample_rate;
    }

    let stsz_span = track
        .stsz_span
        .ok_or_else(|| "MP4 ALAC track missing stsz box".to_string())?;
    let stsc_span = track
        .stsc_span
        .ok_or_else(|| "MP4 ALAC track missing stsc box".to_string())?;
    let (stco_span, is_co64) = track
        .stco_span
        .ok_or_else(|| "MP4 ALAC track missing stco/co64 box".to_string())?;

    let stsz = parse_stsz_box(reader, stsz_span)?;
    let stsc = parse_stsc_box(reader, stsc_span)?;
    let chunk_offsets = parse_stco_or_co64_box(reader, stco_span, is_co64)?;
    let packet_count = stsz.sample_count();
    validate_chunk_sample_mapping(&stsc, chunk_offsets.len(), packet_count)?;

    let (stts, stts_packets, stts_samples) = if let Some(stts_span) = track.stts_span {
        parse_stts_box(reader, stts_span)?
    } else {
        (Vec::new(), 0, 0)
    };
    if !stts.is_empty() && stts_packets != packet_count as u64 {
        return Err(format!(
            "MP4 stts sample count ({stts_packets}) does not match stsz sample count ({packet_count})"
        ));
    }

    let total_samples = if stts_samples > 0 {
        stts_samples
    } else {
        track.mdhd_duration
    };
    let audio_data_offset = chunk_offsets.first().copied().unwrap_or(0);
    let audio_data_bytes = stsz.total_bytes();
    let album_tag = if scan.ilst.tags.album.is_empty() {
        None
    } else {
        Some(scan.ilst.tags.album.clone())
    };

    let header = ParsedFlacHeader {
        sample_rate,
        channels: cookie.channels,
        bits_per_sample: cookie.bits_per_sample,
        total_samples,
        md5_bytes: [0u8; 16],
        vendor: scan.ilst.vendor.clone(),
        album_tag,
        audio_data_offset,
        format: AudioFormat::Alac,
        is_float_pcm: false,
        md5_supported: false,
        audio_data_bytes,
        pcm_layout: PcmStreamLayout::Alac,
        wavpack_hybrid: false,
        wvc_path: None,
    };

    let _ = reader.seek(SeekFrom::Start(0));

    Ok(ParsedAlacTables {
        header,
        cookie,
        mdhd_timescale: track.mdhd_timescale,
        stts,
        stsz,
        stsc,
        chunk_offsets,
        ilst: scan.ilst,
    })
}

pub fn parse_alac_header_reader<R: Read + Seek>(reader: &mut R) -> Result<ParsedFlacHeader, String> {
    parse_alac_tables_inner(reader, true, false, 0).map(|t| t.header)
}

pub fn parse_alac_header_bundle_reader<R: Read + Seek>(
    reader: &mut R,
    include_picture: bool,
) -> Result<FlacHeaderMetadataBundle, String> {
    let parsed = parse_alac_tables_inner(reader, true, include_picture, MAX_FLAC_IMAGE_BYTES)?;
    Ok(FlacHeaderMetadataBundle {
        header: parsed.header,
        tags: parsed.ilst.tags,
        first_picture: parsed.ilst.pictures.into_iter().next(),
    })
}

pub fn read_alac_pictures_reader<R: Read + Seek>(
    reader: &mut R,
    max_bytes: usize,
) -> Vec<FlacPicture> {
    let Ok(scan) = scan_moov_box(reader, true, true, max_bytes) else {
        return Vec::new();
    };
    let _ = reader.seek(SeekFrom::Start(0));
    scan.ilst.pictures
}

pub fn stream_alac_planar_cancellable<R, F>(
    mut reader: R,
    header: &ParsedFlacHeader,
    cancel: Option<&AtomicBool>,
    mut on_block: F,
) -> Result<u64, FlacIoError>
where
    R: Read + Seek,
    F: FnMut(&[&[i32]], usize, u64),
{
    if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
        return Err(FlacIoError::Cancelled);
    }

    let tables = parse_alac_tables_inner(&mut reader, false, false, 0)
        .map_err(FlacIoError::Decode)?;
    let channels = tables.cookie.channels as usize;
    let bits_per_sample = tables.cookie.bits_per_sample;
    let frame_length = tables.cookie.frame_length as usize;
    let shift = 32u32.saturating_sub(bits_per_sample);

    if header.channels != 0 && header.channels as usize != channels {
        return Err(FlacIoError::Decode(format!(
            "ALAC channel count mismatch: header {}, stream {}",
            header.channels, channels
        )));
    }
    if header.bits_per_sample != 0 && header.bits_per_sample != bits_per_sample {
        return Err(FlacIoError::Decode(format!(
            "ALAC bit depth mismatch: header {}, stream {}",
            header.bits_per_sample, bits_per_sample
        )));
    }

    let total_packets = tables.stsz.sample_count();
    let declared_frames = if header.total_samples > 0 {
        header.total_samples
    } else {
        tables.header.total_samples
    };

    if total_packets == 0 {
        if declared_frames > 0 {
            return Err(FlacIoError::TruncatedStream {
                decoded: 0,
                declared: declared_frames,
            });
        }
        return Ok(0);
    }

    let mut params = CodecParameters::new();
    params
        .for_codec(CODEC_TYPE_ALAC)
        .with_sample_rate(tables.cookie.sample_rate)
        .with_bits_per_sample(bits_per_sample)
        .with_max_frames_per_packet(u64::from(tables.cookie.frame_length))
        .with_extra_data(tables.cookie.raw_cookie.into_boxed_slice());

    let mut decoder = symphonia::default::get_codecs()
        .make(&params, &DecoderOptions::default())
        .map_err(|e| FlacIoError::Decode(format!("ALAC decoder init failed: {e}")))?;

    let mut pkt_buf: Vec<u8> = Vec::with_capacity(64 * 1024);
    let mut planar: Vec<Vec<i32>> = (0..channels)
        .map(|_| vec![0i32; frame_length])
        .collect();

    let mut decoded_frames: u64 = 0;
    let mut pkt_idx: usize = 0;
    let mut stsc_idx: usize = 0;
    let mut stts_idx: usize = 0;
    let mut stts_rem: u32 = tables.stts.first().map(|e| e.sample_count).unwrap_or(0);
    let timescale_is_sample_rate =
        tables.mdhd_timescale == 0 || tables.mdhd_timescale == tables.cookie.sample_rate;

    for chunk_idx in 0..tables.chunk_offsets.len() {
        if pkt_idx >= total_packets {
            break;
        }
        let chunk_num = (chunk_idx as u32) + 1;
        while stsc_idx + 1 < tables.stsc.len()
            && chunk_num >= tables.stsc[stsc_idx + 1].first_chunk
        {
            stsc_idx += 1;
        }
        let samples_in_chunk = tables.stsc[stsc_idx].samples_per_chunk as usize;
        let chunk_offset = tables.chunk_offsets[chunk_idx];
        reader.seek(SeekFrom::Start(chunk_offset))?;

        for _ in 0..samples_in_chunk {
            if pkt_idx >= total_packets {
                break;
            }
            if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                return Err(FlacIoError::Cancelled);
            }

            let pkt_size = tables
                .stsz
                .size_at(pkt_idx)
                .ok_or_else(|| FlacIoError::Decode("ALAC stsz index out of bounds".to_string()))?
                as usize;
            if pkt_size > MAX_SAMPLE_PACKET_BYTES {
                return Err(FlacIoError::Decode(format!(
                    "ALAC packet size {pkt_size} exceeds 16 MiB limit"
                )));
            }

            pkt_buf.resize(pkt_size, 0);
            if let Err(e) = reader.read_exact(&mut pkt_buf) {
                return if e.kind() == ErrorKind::UnexpectedEof {
                    Err(FlacIoError::TruncatedStream {
                        decoded: decoded_frames,
                        declared: declared_frames,
                    })
                } else {
                    Err(FlacIoError::Io(e))
                };
            }

            let mut stts_dur: u64 = 0;
            if stts_idx < tables.stts.len() {
                while stts_rem == 0 && stts_idx + 1 < tables.stts.len() {
                    stts_idx += 1;
                    stts_rem = tables.stts[stts_idx].sample_count;
                }
                if stts_rem > 0 {
                    stts_dur = tables.stts[stts_idx].sample_delta as u64;
                    stts_rem -= 1;
                }
            }

            let packet = Packet::new_from_slice(0, decoded_frames, stts_dur, &pkt_buf);
            let decoded = decoder
                .decode(&packet)
                .map_err(|e| FlacIoError::Decode(format!("ALAC packet decode failed: {e}")))?;

            let AudioBufferRef::S32(buf) = decoded else {
                return Err(FlacIoError::Decode(
                    "ALAC decoder produced non-S32 sample buffer".to_string(),
                ));
            };

            let buf_ch = buf.spec().channels.count();
            if buf_ch != channels {
                return Err(FlacIoError::Decode(format!(
                    "ALAC packet channel count changed: expected {channels}, got {buf_ch}"
                )));
            }

            let raw_frames = buf.frames();
            let mut emit_frames = raw_frames;
            if timescale_is_sample_rate && stts_dur > 0 && stts_dur < (emit_frames as u64) {
                emit_frames = stts_dur as usize;
            }
            if declared_frames > 0 {
                let remaining = declared_frames.saturating_sub(decoded_frames);
                if (emit_frames as u64) > remaining {
                    emit_frames = remaining as usize;
                }
            }

            if emit_frames > 0 {
                for ch in 0..channels {
                    if planar[ch].len() < emit_frames {
                        planar[ch].resize(emit_frames, 0);
                    }
                    let src = &buf.chan(ch)[..emit_frames];
                    let dst = &mut planar[ch][..emit_frames];
                    if shift == 0 {
                        dst.copy_from_slice(src);
                    } else {
                        for i in 0..emit_frames {
                            dst[i] = src[i] >> shift;
                        }
                    }
                }

                let mut slices: [&[i32]; 8] = [&[]; 8];
                for ch in 0..channels {
                    slices[ch] = &planar[ch][..emit_frames];
                }
                on_block(&slices[..channels], emit_frames, decoded_frames);
                decoded_frames += emit_frames as u64;
            }

            pkt_idx += 1;
        }
    }

    if declared_frames > 0 && decoded_frames < declared_frames {
        return Err(FlacIoError::TruncatedStream {
            decoded: decoded_frames,
            declared: declared_frames,
        });
    }

    Ok(decoded_frames)
}
