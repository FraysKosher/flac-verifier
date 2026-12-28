// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 FLAC VERIFIER Contributors
//! Pure-Rust streaming AIFF / AIFF-C (IFF) parser and bounded-memory planar PCM decoder.
//!
//! Supported formats:
//! - `FORM`/`AIFF` and `FORM`/`AIFC`
//! - `NONE` / `twos`: 8-bit signed, 16-bit, 24-bit, and 32-bit integer big-endian PCM
//! - `sowt`: 16-bit, 24-bit, and 32-bit integer little-endian PCM (macOS CoreAudio)
//! - `fl32` / `FL32`: 32-bit IEEE 754 float big-endian PCM
//! - Exact IEEE 754 80-bit extended-precision `sampleRate` decoding (`COMM`)
//! - Correct `SSND` `offset` handling and IFF odd-byte chunk padding
//! - Metadata chunks: `NAME`, `AUTH`, and embedded `ID3 ` tags + APIC artwork.

#![allow(clippy::needless_range_loop)]

use std::io::{Read, Seek, SeekFrom};
use std::sync::atomic::{AtomicBool, Ordering};

use crate::audio_io::{
    decode_latin1_trimmed, f32_pcm_to_i32, parse_id3v2_metadata, read_up_to, AudioFormat,
    PcmStreamLayout,
};
use crate::flac_io::{
    FlacHeaderMetadataBundle, FlacIoError, FlacPicture, FlacVorbisTags, ParsedFlacHeader,
    MAX_FLAC_IMAGE_BYTES,
};

const MAX_COMM_CHUNK_BYTES: u64 = 64 * 1024;
const MAX_TEXT_CHUNK_BYTES: u64 = 64 * 1024;
const MAX_ID3_CHUNK_BYTES: u64 = (MAX_FLAC_IMAGE_BYTES as u64) + 2 * 1024 * 1024;
const MAX_CHANNELS: u32 = 32;
const MAX_SAMPLE_RATE: u32 = 1_536_000;
const STREAM_CHUNK_FRAMES: usize = 16_384;

/// Decodes an IEEE 754 80-bit extended-precision big-endian float (`COMM.sampleRate`).
pub fn decode_ieee754_extended_80(bytes: [u8; 10]) -> Option<f64> {
    let sign = (bytes[0] & 0x80) != 0;
    let exp = (((bytes[0] & 0x7F) as u16) << 8) | (bytes[1] as u16);
    let mant = u64::from_be_bytes([
        bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7], bytes[8], bytes[9],
    ]);
    if exp == 0 && mant == 0 {
        return Some(0.0);
    }
    if exp == 0x7FFF {
        return None;
    }
    let shift = (exp as i32) - 16_383 - 63;
    let val = (mant as f64) * 2.0_f64.powi(shift);
    if !val.is_finite() {
        return None;
    }
    Some(if sign { -val } else { val })
}

#[derive(Debug, Clone, Copy)]
struct AiffComm {
    channels: u32,
    num_sample_frames: u64,
    bits_per_sample: u32,
    sample_rate: u32,
    is_float_pcm: bool,
    layout: PcmStreamLayout,
}

fn parse_comm_chunk(payload: &[u8], is_aifc: bool) -> Result<AiffComm, String> {
    let min_len = if is_aifc { 22 } else { 18 };
    if payload.len() < min_len {
        return Err(format!(
            "AIFFHeaderError: truncated COMM chunk (< {min_len} bytes)"
        ));
    }
    let channels = u16::from_be_bytes([payload[0], payload[1]]) as u32;
    let num_sample_frames =
        u32::from_be_bytes([payload[2], payload[3], payload[4], payload[5]]) as u64;
    let sample_size = u16::from_be_bytes([payload[6], payload[7]]) as u32;
    let sr_bytes: [u8; 10] = payload[8..18].try_into().unwrap();
    let sr_f64 = decode_ieee754_extended_80(sr_bytes)
        .ok_or_else(|| "AIFFHeaderError: invalid IEEE 754 80-bit sampleRate".to_string())?;
    if !sr_f64.is_finite() || sr_f64 < 1.0 || sr_f64 > (MAX_SAMPLE_RATE as f64) {
        return Err(format!("AIFFHeaderError: invalid sample_rate {sr_f64}"));
    }
    let sample_rate = sr_f64.round_ties_even() as u32;

    if channels == 0 || channels > MAX_CHANNELS {
        return Err(format!(
            "AIFFHeaderError: unsupported channel count {channels}"
        ));
    }

    let comp_id: [u8; 4] = if is_aifc {
        payload[18..22].try_into().unwrap()
    } else {
        *b"NONE"
    };

    let (layout, is_float_pcm, bits_per_sample) = match &comp_id {
        b"NONE" | b"twos" => match sample_size {
            8 => (PcmStreamLayout::AiffSignedBe8, false, 8),
            16 => (PcmStreamLayout::AiffSignedBe16, false, 16),
            24 => (PcmStreamLayout::AiffSignedBe24, false, 24),
            32 => (PcmStreamLayout::AiffSignedBe32, false, 32),
            other => {
                return Err(format!(
                    "Unsupported AIFF PCM bit depth ({other}-bit): expected 8, 16, 24, or 32-bit"
                ));
            }
        },
        b"sowt" => match sample_size {
            8 => (PcmStreamLayout::AiffSignedBe8, false, 8),
            16 => (PcmStreamLayout::AiffSignedLe16, false, 16),
            24 => (PcmStreamLayout::AiffSignedLe24, false, 24),
            32 => (PcmStreamLayout::AiffSignedLe32, false, 32),
            other => {
                return Err(format!(
                    "Unsupported AIFC sowt bit depth ({other}-bit): expected 8, 16, 24, or 32-bit"
                ));
            }
        },
        b"fl32" | b"FL32" => {
            if sample_size == 32 || sample_size == 0 {
                (PcmStreamLayout::AiffFloatBe32, true, 32)
            } else {
                return Err(format!(
                    "Unsupported AIFC fl32 sample size ({sample_size}-bit): expected 32-bit IEEE float"
                ));
            }
        }
        other => {
            let fourcc = String::from_utf8_lossy(other);
            return Err(format!(
                "Unsupported compressed AIFC format ('{fourcc}'): only uncompressed PCM (NONE/sowt 8/16/24/32-bit) and 32-bit IEEE float (fl32) AIFF files are supported"
            ));
        }
    };

    Ok(AiffComm {
        channels,
        num_sample_frames,
        bits_per_sample,
        sample_rate,
        is_float_pcm,
        layout,
    })
}

fn merge_id3_into_tags(id3: &FlacVorbisTags, dst: &mut FlacVorbisTags) {
    if !id3.title.is_empty() {
        dst.title = id3.title.clone();
    }
    if !id3.artist.is_empty() {
        dst.artist = id3.artist.clone();
    }
    if !id3.album_artist.is_empty() {
        dst.album_artist = id3.album_artist.clone();
    }
    if !id3.album.is_empty() {
        dst.album = id3.album.clone();
    }
    if !id3.date.is_empty() {
        dst.date = id3.date.clone();
    }
    if !id3.track_number.is_empty() {
        dst.track_number = id3.track_number.clone();
    }
    if !id3.disc_number.is_empty() {
        dst.disc_number = id3.disc_number.clone();
    }
}

struct ParsedAiffContainer {
    header: ParsedFlacHeader,
    tags: FlacVorbisTags,
    pictures: Vec<FlacPicture>,
}

fn scan_aiff_container<R: Read + Seek>(
    reader: &mut R,
    include_pictures: bool,
    max_image_bytes: usize,
) -> Result<ParsedAiffContainer, String> {
    let file_len = reader
        .seek(SeekFrom::End(0))
        .map_err(|e| format!("AIFFHeaderError: {e}"))?;
    reader
        .seek(SeekFrom::Start(0))
        .map_err(|e| format!("AIFFHeaderError: {e}"))?;

    let mut head = [0u8; 12];
    reader
        .read_exact(&mut head)
        .map_err(|e| format!("AIFFHeaderError: truncated FORM header ({e})"))?;
    let is_aifc = &head[8..12] == b"AIFC";
    if &head[0..4] != b"FORM" || (!is_aifc && &head[8..12] != b"AIFF") {
        return Err("AIFFHeaderError: missing FORM AIFF/AIFC signature".to_string());
    }

    let mut pos: u64 = 12;
    let mut comm_opt: Option<AiffComm> = None;
    let mut ssnd_info: Option<(u64, u64)> = None; // (audio_start_offset, ssnd_audio_bytes)
    let mut tags = FlacVorbisTags::default();
    let mut id3_tags_opt: Option<FlacVorbisTags> = None;
    let mut vendor: Option<String> = None;
    let mut pictures: Vec<FlacPicture> = Vec::new();
    let mut chunk_count = 0usize;

    while pos.saturating_add(8) <= file_len && chunk_count < 4096 {
        chunk_count += 1;
        reader
            .seek(SeekFrom::Start(pos))
            .map_err(|e| format!("AIFFHeaderError: seek failed ({e})"))?;
        let mut chdr = [0u8; 8];
        if reader.read_exact(&mut chdr).is_err() {
            break;
        }
        let cid: [u8; 4] = chdr[0..4].try_into().unwrap();
        let chunk_size = u32::from_be_bytes([chdr[4], chdr[5], chdr[6], chdr[7]]) as u64;
        let payload_start = pos + 8;
        let avail = file_len.saturating_sub(payload_start);

        if &cid == b"COMM" && comm_opt.is_none() {
            if chunk_size > avail {
                return Err("AIFFHeaderError: truncated COMM chunk".to_string());
            }
            let take = chunk_size.min(MAX_COMM_CHUNK_BYTES) as usize;
            let mut buf = vec![0u8; take];
            reader
                .read_exact(&mut buf)
                .map_err(|e| format!("AIFFHeaderError: truncated COMM chunk ({e})"))?;
            comm_opt = Some(parse_comm_chunk(&buf, is_aifc)?);
        } else if &cid == b"SSND" && ssnd_info.is_none() {
            if chunk_size < 8 || avail < 8 {
                return Err("AIFFHeaderError: truncated SSND chunk (< 8 bytes)".to_string());
            }
            let mut ssnd_hdr = [0u8; 8];
            reader
                .read_exact(&mut ssnd_hdr)
                .map_err(|e| format!("AIFFHeaderError: truncated SSND header ({e})"))?;
            let ssnd_offset =
                u32::from_be_bytes([ssnd_hdr[0], ssnd_hdr[1], ssnd_hdr[2], ssnd_hdr[3]]) as u64;
            let header_plus_offset = 8u64.saturating_add(ssnd_offset);
            if header_plus_offset > chunk_size {
                return Err(
                    "AIFFHeaderError: SSND offset exceeds SSND chunk size".to_string(),
                );
            }
            let audio_start = payload_start.saturating_add(header_plus_offset);
            let audio_bytes = chunk_size.saturating_sub(header_plus_offset);
            ssnd_info = Some((audio_start, audio_bytes));
        } else if &cid == b"NAME" && tags.title.is_empty() && chunk_size > 0 {
            let take = chunk_size.min(avail).min(MAX_TEXT_CHUNK_BYTES) as usize;
            let mut buf = vec![0u8; take];
            if reader.read_exact(&mut buf).is_ok() {
                let s = decode_latin1_trimmed(&buf);
                if !s.is_empty() {
                    tags.title = s;
                }
            }
        } else if &cid == b"AUTH" && tags.artist.is_empty() && chunk_size > 0 {
            let take = chunk_size.min(avail).min(MAX_TEXT_CHUNK_BYTES) as usize;
            let mut buf = vec![0u8; take];
            if reader.read_exact(&mut buf).is_ok() {
                let s = decode_latin1_trimmed(&buf);
                if !s.is_empty() {
                    tags.artist = s;
                }
            }
        } else if (&cid == b"ID3 " || &cid == b"id3 ")
            && (10..=MAX_ID3_CHUNK_BYTES).contains(&chunk_size)
        {
            let take = chunk_size.min(avail) as usize;
            let mut buf = vec![0u8; take];
            if reader.read_exact(&mut buf).is_ok() {
                if let Some(parsed) = parse_id3v2_metadata(&buf, include_pictures, max_image_bytes)
                {
                    if vendor.is_none() {
                        vendor = parsed.vendor;
                    }
                    if id3_tags_opt.is_none() {
                        id3_tags_opt = Some(parsed.tags);
                    }
                    if include_pictures && !parsed.pictures.is_empty() {
                        pictures.extend(parsed.pictures);
                    }
                }
            }
        }

        let pad = chunk_size & 1;
        let Some(next) = payload_start
            .checked_add(chunk_size)
            .and_then(|v| v.checked_add(pad))
        else {
            break;
        };
        if next <= pos || next > file_len {
            break;
        }
        pos = next;
    }

    let comm = comm_opt.ok_or_else(|| "AIFFHeaderError: missing COMM chunk".to_string())?;
    let (audio_offset, ssnd_audio_bytes) = if comm.num_sample_frames == 0 {
        ssnd_info.unwrap_or((file_len, 0))
    } else {
        ssnd_info.ok_or_else(|| "AIFFHeaderError: missing SSND chunk".to_string())?
    };

    if let Some(id3_tags) = id3_tags_opt {
        merge_id3_into_tags(&id3_tags, &mut tags);
    }
    let album_tag = if tags.album.is_empty() {
        None
    } else {
        Some(tags.album.clone())
    };

    let _ = reader.seek(SeekFrom::Start(0));
    pictures.sort_by_key(|p| if p.picture_type == 3 { 0u8 } else { 1u8 });

    Ok(ParsedAiffContainer {
        header: ParsedFlacHeader {
            sample_rate: comm.sample_rate,
            channels: comm.channels,
            bits_per_sample: comm.bits_per_sample,
            total_samples: comm.num_sample_frames,
            md5_bytes: [0u8; 16],
            vendor,
            album_tag,
            audio_data_offset: audio_offset,
            format: AudioFormat::Aiff,
            is_float_pcm: comm.is_float_pcm,
            md5_supported: false,
            audio_data_bytes: ssnd_audio_bytes,
            pcm_layout: comm.layout,
            wavpack_hybrid: false,
            wvc_path: None,
        },
        tags,
        pictures,
    })
}

pub fn parse_aiff_header_reader<R: Read + Seek>(
    reader: &mut R,
) -> Result<ParsedFlacHeader, String> {
    scan_aiff_container(reader, false, 0).map(|c| c.header)
}

pub fn parse_aiff_header_bundle_reader<R: Read + Seek>(
    reader: &mut R,
    include_picture: bool,
) -> Result<FlacHeaderMetadataBundle, String> {
    let parsed = scan_aiff_container(reader, include_picture, MAX_FLAC_IMAGE_BYTES)?;
    Ok(FlacHeaderMetadataBundle {
        header: parsed.header,
        tags: parsed.tags,
        first_picture: parsed.pictures.into_iter().next(),
    })
}

pub fn read_aiff_pictures_reader<R: Read + Seek>(
    reader: &mut R,
    max_bytes: usize,
) -> Vec<FlacPicture> {
    scan_aiff_container(reader, true, max_bytes)
        .map(|c| c.pictures)
        .unwrap_or_default()
}

/// Streams AIFF / AIFC audio samples in bounded planar `i32` chunks with
/// cooperative cancellation and exact truncation detection.
pub fn stream_aiff_planar_cancellable<R, F>(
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
    let channels = header.channels as usize;
    let bytes_per_sample = (header.bits_per_sample / 8) as usize;
    if channels == 0 || bytes_per_sample == 0 {
        return Err(FlacIoError::Decode("invalid AIFF geometry".to_string()));
    }
    let bytes_per_frame = channels.saturating_mul(bytes_per_sample);
    if bytes_per_frame == 0 {
        return Err(FlacIoError::Decode("invalid AIFF frame stride".to_string()));
    }

    reader.seek(SeekFrom::Start(header.audio_data_offset))?;

    let mut raw_buf = vec![0u8; STREAM_CHUNK_FRAMES.saturating_mul(bytes_per_frame)];
    let mut planar: Vec<Vec<i32>> = (0..channels)
        .map(|_| vec![0i32; STREAM_CHUNK_FRAMES])
        .collect();

    let declared_frames = header.total_samples;
    let max_chunk_bytes = header.audio_data_bytes;
    let mut bytes_consumed: u64 = 0;
    let mut total_decoded: u64 = 0;

    while total_decoded < declared_frames {
        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            return Err(FlacIoError::Cancelled);
        }
        let rem_frames = (declared_frames - total_decoded) as usize;
        let want_frames = rem_frames.min(STREAM_CHUNK_FRAMES);
        let want_bytes = want_frames * bytes_per_frame;
        let rem_ssnd_bytes = max_chunk_bytes.saturating_sub(bytes_consumed);
        let capped_bytes = (want_bytes as u64).min(rem_ssnd_bytes) as usize;

        let got_bytes = if capped_bytes > 0 {
            read_up_to(&mut reader, &mut raw_buf[..capped_bytes])?
        } else {
            0
        };
        bytes_consumed = bytes_consumed.saturating_add(got_bytes as u64);
        let got_frames = got_bytes / bytes_per_frame;

        if got_frames > 0 {
            unpack_aiff_block(
                header.pcm_layout,
                &raw_buf[..got_frames * bytes_per_frame],
                channels,
                got_frames,
                &mut planar,
            )?;
            if channels <= 8 {
                let mut slices: [&[i32]; 8] = [&[]; 8];
                for ch in 0..channels {
                    slices[ch] = &planar[ch][..got_frames];
                }
                on_block(&slices[..channels], got_frames, total_decoded);
            } else {
                let slices: Vec<&[i32]> = planar.iter().map(|v| &v[..got_frames]).collect();
                on_block(&slices, got_frames, total_decoded);
            }
            total_decoded += got_frames as u64;
        }

        if got_bytes < want_bytes {
            return Err(FlacIoError::TruncatedStream {
                decoded: total_decoded,
                declared: declared_frames,
            });
        }
    }

    Ok(total_decoded)
}

fn unpack_aiff_block(
    layout: PcmStreamLayout,
    raw: &[u8],
    channels: usize,
    n_frames: usize,
    planar: &mut [Vec<i32>],
) -> Result<(), FlacIoError> {
    match layout {
        PcmStreamLayout::AiffSignedBe8 => {
            let mut idx = 0usize;
            for f in 0..n_frames {
                for ch in 0..channels {
                    planar[ch][f] = (raw[idx] as i8) as i32;
                    idx += 1;
                }
            }
        }
        PcmStreamLayout::AiffSignedBe16 => {
            let mut idx = 0usize;
            for f in 0..n_frames {
                for ch in 0..channels {
                    planar[ch][f] = i16::from_be_bytes([raw[idx], raw[idx + 1]]) as i32;
                    idx += 2;
                }
            }
        }
        PcmStreamLayout::AiffSignedBe24 => {
            let mut idx = 0usize;
            for f in 0..n_frames {
                for ch in 0..channels {
                    let u = ((raw[idx] as u32) << 16)
                        | ((raw[idx + 1] as u32) << 8)
                        | (raw[idx + 2] as u32);
                    planar[ch][f] = ((u << 8) as i32) >> 8;
                    idx += 3;
                }
            }
        }
        PcmStreamLayout::AiffSignedBe32 => {
            let mut idx = 0usize;
            for f in 0..n_frames {
                for ch in 0..channels {
                    planar[ch][f] =
                        i32::from_be_bytes([raw[idx], raw[idx + 1], raw[idx + 2], raw[idx + 3]]);
                    idx += 4;
                }
            }
        }
        PcmStreamLayout::AiffSignedLe16 => {
            let mut idx = 0usize;
            for f in 0..n_frames {
                for ch in 0..channels {
                    planar[ch][f] = i16::from_le_bytes([raw[idx], raw[idx + 1]]) as i32;
                    idx += 2;
                }
            }
        }
        PcmStreamLayout::AiffSignedLe24 => {
            let mut idx = 0usize;
            for f in 0..n_frames {
                for ch in 0..channels {
                    let u = (raw[idx] as u32)
                        | ((raw[idx + 1] as u32) << 8)
                        | ((raw[idx + 2] as u32) << 16);
                    planar[ch][f] = ((u << 8) as i32) >> 8;
                    idx += 3;
                }
            }
        }
        PcmStreamLayout::AiffSignedLe32 => {
            let mut idx = 0usize;
            for f in 0..n_frames {
                for ch in 0..channels {
                    planar[ch][f] =
                        i32::from_le_bytes([raw[idx], raw[idx + 1], raw[idx + 2], raw[idx + 3]]);
                    idx += 4;
                }
            }
        }
        PcmStreamLayout::AiffFloatBe32 => {
            let mut idx = 0usize;
            for f in 0..n_frames {
                for ch in 0..channels {
                    let s =
                        f32::from_be_bytes([raw[idx], raw[idx + 1], raw[idx + 2], raw[idx + 3]]);
                    planar[ch][f] = f32_pcm_to_i32(s);
                    idx += 4;
                }
            }
        }
        other => {
            return Err(FlacIoError::Decode(format!(
                "invalid AIFF stream layout {other:?}"
            )));
        }
    }
    Ok(())
}
