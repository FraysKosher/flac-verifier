// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 FLAC VERIFIER Contributors
//! Pure-Rust streaming WAV / RF64 (`ds64`) parser and bounded-memory planar PCM decoder.
//!
//! Supported formats:
//! - Standard RIFF/WAVE and 64-bit RF64 (`ds64` chunk for >4 GiB audio streams)
//! - `fmt ` format tag `1` (PCM integer: 8-bit unsigned, 16-bit LE, 24-bit LE, 32-bit LE)
//! - `fmt ` format tag `3` (32-bit IEEE 754 float LE)
//! - `fmt ` format tag `0xFFFE` (`WAVE_FORMAT_EXTENSIBLE` SubFormat GUIDs for PCM & IEEE float)
//! - Metadata chunks: `LIST`/`INFO` (`INAM`, `IART`, `IPRD`, `ICRD`, `ITRK`, `ISFT`)
//!   and embedded `id3 ` / `ID3 ` ID3v2 tags + APIC artwork.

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

const MAX_FMT_CHUNK_BYTES: u64 = 64 * 1024;
const MAX_DS64_CHUNK_BYTES: u64 = 1024 * 1024;
const MAX_LIST_INFO_BYTES: u64 = 1024 * 1024;
const MAX_ID3_CHUNK_BYTES: u64 = (MAX_FLAC_IMAGE_BYTES as u64) + 2 * 1024 * 1024;
const MAX_CHANNELS: u32 = 32;
const MAX_SAMPLE_RATE: u32 = 1_536_000;
const STREAM_CHUNK_FRAMES: usize = 16_384;

/// `KSDATAFORMAT_SUBTYPE_PCM` (`00000001-0000-0010-8000-00aa00389b71`).
const GUID_SUBTYPE_PCM: [u8; 16] = [
    0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x10, 0x00, 0x80, 0x00, 0x00, 0xAA, 0x00, 0x38, 0x9B, 0x71,
];
/// `KSDATAFORMAT_SUBTYPE_IEEE_FLOAT` (`00000003-0000-0010-8000-00aa00389b71`).
const GUID_SUBTYPE_IEEE_FLOAT: [u8; 16] = [
    0x03, 0x00, 0x00, 0x00, 0x00, 0x00, 0x10, 0x00, 0x80, 0x00, 0x00, 0xAA, 0x00, 0x38, 0x9B, 0x71,
];

#[derive(Debug, Default)]
struct Ds64Sizes {
    data_size: u64,
    sample_count: u64,
    table: Vec<([u8; 4], u64)>,
}

impl Ds64Sizes {
    fn lookup(&self, id: &[u8; 4]) -> Option<u64> {
        if id == b"data" {
            return Some(self.data_size);
        }
        self.table
            .iter()
            .find(|(k, _)| k == id)
            .map(|(_, v)| *v)
    }
}

#[derive(Debug, Clone, Copy)]
struct WavFmt {
    channels: u32,
    sample_rate: u32,
    bits_per_sample: u32,
    block_align: u16,
    is_float_pcm: bool,
    layout: PcmStreamLayout,
}

fn describe_unsupported_wav_tag(tag: u16) -> &'static str {
    match tag {
        0x0002 => "Microsoft ADPCM",
        0x0006 => "ITU G.711 A-law",
        0x0007 => "ITU G.711 mu-law",
        0x0011 => "IMA ADPCM",
        0x0031 => "GSM 6.10",
        0x0050 => "MPEG Layer 1/2",
        0x0055 => "MP3-in-WAV",
        0x0160..=0x0163 => "WMA-in-WAV",
        0x2000 => "AC-3-in-WAV",
        0x2001 => "DTS-in-WAV",
        0xF1AC => "FLAC-in-WAV",
        _ => "compressed/non-PCM",
    }
}

fn parse_ds64_chunk(payload: &[u8]) -> Result<Ds64Sizes, String> {
    if payload.len() < 28 {
        return Err("WAVHeaderError: truncated RF64 ds64 chunk".to_string());
    }
    let data_size = u64::from_le_bytes(payload[8..16].try_into().unwrap());
    let sample_count = u64::from_le_bytes(payload[16..24].try_into().unwrap());
    let table_len = u32::from_le_bytes(payload[24..28].try_into().unwrap()) as usize;
    let mut table = Vec::new();
    let max_entries = ((payload.len() - 28) / 12).min(table_len).min(1024);
    for i in 0..max_entries {
        let base = 28 + i * 12;
        let id: [u8; 4] = payload[base..base + 4].try_into().unwrap();
        let sz = u64::from_le_bytes(payload[base + 4..base + 12].try_into().unwrap());
        table.push((id, sz));
    }
    Ok(Ds64Sizes {
        data_size,
        sample_count,
        table,
    })
}

fn parse_fmt_chunk(payload: &[u8]) -> Result<WavFmt, String> {
    if payload.len() < 16 {
        return Err("WAVHeaderError: truncated fmt chunk (< 16 bytes)".to_string());
    }
    let audio_format = u16::from_le_bytes([payload[0], payload[1]]);
    let channels = u16::from_le_bytes([payload[2], payload[3]]) as u32;
    let sample_rate = u32::from_le_bytes([payload[4], payload[5], payload[6], payload[7]]);
    let block_align = u16::from_le_bytes([payload[12], payload[13]]);
    let bits_per_sample = u16::from_le_bytes([payload[14], payload[15]]) as u32;

    if channels == 0 || channels > MAX_CHANNELS {
        return Err(format!(
            "WAVHeaderError: unsupported channel count {channels}"
        ));
    }
    if sample_rate == 0 || sample_rate > MAX_SAMPLE_RATE {
        return Err(format!(
            "WAVHeaderError: invalid sample_rate {sample_rate}"
        ));
    }

    let (is_float, effective_bps) = match audio_format {
        0x0001 => (false, bits_per_sample),
        0x0003 => (true, bits_per_sample),
        0xFFFE => {
            if payload.len() < 40 {
                return Err(
                    "WAVHeaderError: truncated WAVE_FORMAT_EXTENSIBLE fmt chunk (< 40 bytes)"
                        .to_string(),
                );
            }
            let subformat: [u8; 16] = payload[24..40].try_into().unwrap();
            if subformat == GUID_SUBTYPE_PCM {
                (false, bits_per_sample)
            } else if subformat == GUID_SUBTYPE_IEEE_FLOAT {
                (true, bits_per_sample)
            } else {
                return Err(
                    "Unsupported WAV WAVE_FORMAT_EXTENSIBLE SubFormat: only uncompressed PCM (8/16/24/32-bit) and 32-bit IEEE float WAV files are supported"
                        .to_string(),
                );
            }
        }
        other => {
            let desc = describe_unsupported_wav_tag(other);
            return Err(format!(
                "Unsupported compressed WAV format ({desc}, format tag 0x{other:04X}): only uncompressed PCM (8/16/24/32-bit) and 32-bit IEEE float WAV files are supported"
            ));
        }
    };

    let layout = if is_float {
        if effective_bps == 32 {
            PcmStreamLayout::WavFloatLe32
        } else {
            return Err(format!(
                "Unsupported WAV IEEE float bit depth ({effective_bps}-bit): only 32-bit IEEE float and 8/16/24/32-bit integer PCM are supported"
            ));
        }
    } else {
        match effective_bps {
            8 => PcmStreamLayout::WavUnsigned8,
            16 => PcmStreamLayout::WavSignedLe16,
            24 => PcmStreamLayout::WavSignedLe24,
            32 => PcmStreamLayout::WavSignedLe32,
            other => {
                return Err(format!(
                    "Unsupported WAV PCM bit depth ({other}-bit): expected 8, 16, 24, or 32-bit"
                ));
            }
        }
    };

    let bytes_per_sample = effective_bps / 8;
    let min_block_align = channels.saturating_mul(bytes_per_sample);
    if block_align > 0 && (block_align as u32) < min_block_align {
        return Err(format!(
            "WAVHeaderError: invalid block_align {block_align} (expected >= {min_block_align})"
        ));
    }
    if block_align > 0 && (block_align as u32) != min_block_align {
        return Err(format!(
            "WAVHeaderError: unsupported padded block_align {block_align} (expected {min_block_align})"
        ));
    }

    Ok(WavFmt {
        channels,
        sample_rate,
        bits_per_sample: effective_bps,
        block_align: if block_align == 0 {
            min_block_align as u16
        } else {
            block_align
        },
        is_float_pcm: is_float,
        layout,
    })
}

fn parse_list_info_chunk(payload: &[u8], tags: &mut FlacVorbisTags, vendor: &mut Option<String>) {
    if payload.len() < 4 || &payload[0..4] != b"INFO" {
        return;
    }
    let mut pos = 4usize;
    while pos + 8 <= payload.len() {
        let id = &payload[pos..pos + 4];
        let len = u32::from_le_bytes([
            payload[pos + 4],
            payload[pos + 5],
            payload[pos + 6],
            payload[pos + 7],
        ]) as usize;
        pos += 8;
        let end = pos.saturating_add(len).min(payload.len());
        let val = decode_latin1_trimmed(&payload[pos..end]);
        if !val.is_empty() {
            match id {
                b"INAM" if tags.title.is_empty() => tags.title = val,
                b"IART" if tags.artist.is_empty() => tags.artist = val,
                b"IPRD" if tags.album.is_empty() => tags.album = val,
                b"ICRD" if tags.date.is_empty() => tags.date = val,
                b"ITRK" | b"IPRT" if tags.track_number.is_empty() => tags.track_number = val,
                b"ISFT" if vendor.is_none() => *vendor = Some(val),
                _ => {}
            }
        }
        pos = end.saturating_add(len & 1);
    }
}

fn merge_id3_into_tags(id3: &FlacVorbisTags, dst: &mut FlacVorbisTags) {
    // ID3v2 carries Unicode and richer fields than LIST/INFO, so prefer ID3v2
    // when non-empty while keeping LIST/INFO fallbacks.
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

struct ParsedWavContainer {
    header: ParsedFlacHeader,
    tags: FlacVorbisTags,
    pictures: Vec<FlacPicture>,
}

fn scan_wav_container<R: Read + Seek>(
    reader: &mut R,
    include_pictures: bool,
    max_image_bytes: usize,
) -> Result<ParsedWavContainer, String> {
    let file_len = reader
        .seek(SeekFrom::End(0))
        .map_err(|e| format!("WAVHeaderError: {e}"))?;
    reader
        .seek(SeekFrom::Start(0))
        .map_err(|e| format!("WAVHeaderError: {e}"))?;

    let mut head = [0u8; 12];
    reader
        .read_exact(&mut head)
        .map_err(|e| format!("WAVHeaderError: truncated RIFF header ({e})"))?;
    let is_rf64 = &head[0..4] == b"RF64";
    if (!is_rf64 && &head[0..4] != b"RIFF") || &head[8..12] != b"WAVE" {
        return Err("WAVHeaderError: missing RIFF/RF64 WAVE signature".to_string());
    }

    let mut pos: u64 = 12;
    let mut ds64: Option<Ds64Sizes> = None;
    let mut fmt_opt: Option<WavFmt> = None;
    let mut data_offset: Option<u64> = None;
    let mut data_bytes: u64 = 0;
    let mut tags = FlacVorbisTags::default();
    let mut id3_tags_opt: Option<FlacVorbisTags> = None;
    let mut vendor: Option<String> = None;
    let mut pictures: Vec<FlacPicture> = Vec::new();
    let mut chunk_count = 0usize;

    while pos.saturating_add(8) <= file_len && chunk_count < 4096 {
        chunk_count += 1;
        reader
            .seek(SeekFrom::Start(pos))
            .map_err(|e| format!("WAVHeaderError: seek failed ({e})"))?;
        let mut chdr = [0u8; 8];
        if reader.read_exact(&mut chdr).is_err() {
            break;
        }
        let cid: [u8; 4] = chdr[0..4].try_into().unwrap();
        let raw_size = u32::from_le_bytes([chdr[4], chdr[5], chdr[6], chdr[7]]);
        let payload_start = pos + 8;

        let effective_size: u64 = if is_rf64 && raw_size == u32::MAX {
            ds64.as_ref()
                .and_then(|d| d.lookup(&cid))
                .ok_or_else(|| {
                    format!(
                        "WAVHeaderError: RF64 chunk '{}' uses 0xFFFFFFFF size without ds64 entry",
                        String::from_utf8_lossy(&cid)
                    )
                })?
        } else {
            raw_size as u64
        };

        let avail = file_len.saturating_sub(payload_start);

        if &cid == b"ds64" && is_rf64 && ds64.is_none() {
            let take = effective_size.min(avail).min(MAX_DS64_CHUNK_BYTES) as usize;
            let mut buf = vec![0u8; take];
            reader
                .read_exact(&mut buf)
                .map_err(|e| format!("WAVHeaderError: truncated ds64 ({e})"))?;
            ds64 = Some(parse_ds64_chunk(&buf)?);
        } else if &cid == b"fmt " && fmt_opt.is_none() {
            if effective_size > avail {
                return Err("WAVHeaderError: truncated fmt chunk".to_string());
            }
            let take = effective_size.min(MAX_FMT_CHUNK_BYTES) as usize;
            let mut buf = vec![0u8; take];
            reader
                .read_exact(&mut buf)
                .map_err(|e| format!("WAVHeaderError: truncated fmt chunk ({e})"))?;
            fmt_opt = Some(parse_fmt_chunk(&buf)?);
        } else if &cid == b"data" && data_offset.is_none() {
            data_offset = Some(payload_start);
            data_bytes = effective_size;
        } else if &cid == b"LIST" && (4..=MAX_LIST_INFO_BYTES).contains(&effective_size) {
            let take = effective_size.min(avail) as usize;
            let mut buf = vec![0u8; take];
            if reader.read_exact(&mut buf).is_ok() {
                parse_list_info_chunk(&buf, &mut tags, &mut vendor);
            }
        } else if (&cid == b"id3 " || &cid == b"ID3 ")
            && (10..=MAX_ID3_CHUNK_BYTES).contains(&effective_size)
        {
            let take = effective_size.min(avail) as usize;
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

        let pad = effective_size & 1;
        let Some(next) = payload_start
            .checked_add(effective_size)
            .and_then(|v| v.checked_add(pad))
        else {
            break;
        };
        if next <= pos || next > file_len {
            break;
        }
        pos = next;
    }

    let fmt = fmt_opt.ok_or_else(|| "WAVHeaderError: missing fmt chunk".to_string())?;
    let audio_offset =
        data_offset.ok_or_else(|| "WAVHeaderError: missing data chunk".to_string())?;

    if let Some(id3_tags) = id3_tags_opt {
        merge_id3_into_tags(&id3_tags, &mut tags);
    }
    let album_tag = if tags.album.is_empty() {
        None
    } else {
        Some(tags.album.clone())
    };

    let bytes_per_frame = fmt.block_align as u64;
    if bytes_per_frame == 0 {
        return Err("WAVHeaderError: zero bytes_per_frame".to_string());
    }
    let total_samples_from_data = data_bytes / bytes_per_frame;
    let total_samples = if is_rf64 {
        if let Some(ref d) = ds64 {
            if d.sample_count > 0 && d.sample_count <= total_samples_from_data {
                d.sample_count
            } else {
                total_samples_from_data
            }
        } else {
            total_samples_from_data
        }
    } else {
        total_samples_from_data
    };

    // Rewind to start before returning for predictable reader state.
    let _ = reader.seek(SeekFrom::Start(0));

    pictures.sort_by_key(|p| if p.picture_type == 3 { 0u8 } else { 1u8 });

    Ok(ParsedWavContainer {
        header: ParsedFlacHeader {
            sample_rate: fmt.sample_rate,
            channels: fmt.channels,
            bits_per_sample: fmt.bits_per_sample,
            total_samples,
            md5_bytes: [0u8; 16],
            vendor,
            album_tag,
            audio_data_offset: audio_offset,
            format: AudioFormat::Wav,
            is_float_pcm: fmt.is_float_pcm,
            md5_supported: false,
            audio_data_bytes: data_bytes,
            pcm_layout: fmt.layout,
            wavpack_hybrid: false,
            wvc_path: None,
        },
        tags,
        pictures,
    })
}

pub fn parse_wav_header_reader<R: Read + Seek>(reader: &mut R) -> Result<ParsedFlacHeader, String> {
    scan_wav_container(reader, false, 0).map(|c| c.header)
}

pub fn parse_wav_header_bundle_reader<R: Read + Seek>(
    reader: &mut R,
    include_picture: bool,
) -> Result<FlacHeaderMetadataBundle, String> {
    let parsed = scan_wav_container(reader, include_picture, MAX_FLAC_IMAGE_BYTES)?;
    Ok(FlacHeaderMetadataBundle {
        header: parsed.header,
        tags: parsed.tags,
        first_picture: parsed.pictures.into_iter().next(),
    })
}

pub fn read_wav_pictures_reader<R: Read + Seek>(
    reader: &mut R,
    max_bytes: usize,
) -> Vec<FlacPicture> {
    scan_wav_container(reader, true, max_bytes)
        .map(|c| c.pictures)
        .unwrap_or_default()
}

/// Streams WAV / RF64 audio samples in bounded planar `i32` chunks with
/// cooperative cancellation and exact truncation detection.
pub fn stream_wav_planar_cancellable<R, F>(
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
        return Err(FlacIoError::Decode("invalid WAV geometry".to_string()));
    }
    let bytes_per_frame = channels.saturating_mul(bytes_per_sample);
    if bytes_per_frame == 0 {
        return Err(FlacIoError::Decode("invalid WAV frame stride".to_string()));
    }

    reader.seek(SeekFrom::Start(header.audio_data_offset))?;

    let mut raw_buf = vec![0u8; STREAM_CHUNK_FRAMES.saturating_mul(bytes_per_frame)];
    let mut planar: Vec<Vec<i32>> = (0..channels)
        .map(|_| vec![0i32; STREAM_CHUNK_FRAMES])
        .collect();

    let mut total_decoded: u64 = 0;
    let declared_frames = header.total_samples;

    while total_decoded < declared_frames {
        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            return Err(FlacIoError::Cancelled);
        }
        let rem_frames = (declared_frames - total_decoded) as usize;
        let want_frames = rem_frames.min(STREAM_CHUNK_FRAMES);
        let want_bytes = want_frames * bytes_per_frame;
        let got_bytes = read_up_to(&mut reader, &mut raw_buf[..want_bytes])?;
        let got_frames = got_bytes / bytes_per_frame;

        if got_frames > 0 {
            unpack_wav_block(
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

fn unpack_wav_block(
    layout: PcmStreamLayout,
    raw: &[u8],
    channels: usize,
    n_frames: usize,
    planar: &mut [Vec<i32>],
) -> Result<(), FlacIoError> {
    match layout {
        PcmStreamLayout::WavUnsigned8 => {
            let mut idx = 0usize;
            for f in 0..n_frames {
                for ch in 0..channels {
                    planar[ch][f] = (raw[idx] as i32) - 128;
                    idx += 1;
                }
            }
        }
        PcmStreamLayout::WavSignedLe16 => {
            let mut idx = 0usize;
            for f in 0..n_frames {
                for ch in 0..channels {
                    planar[ch][f] = i16::from_le_bytes([raw[idx], raw[idx + 1]]) as i32;
                    idx += 2;
                }
            }
        }
        PcmStreamLayout::WavSignedLe24 => {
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
        PcmStreamLayout::WavSignedLe32 => {
            let mut idx = 0usize;
            for f in 0..n_frames {
                for ch in 0..channels {
                    planar[ch][f] =
                        i32::from_le_bytes([raw[idx], raw[idx + 1], raw[idx + 2], raw[idx + 3]]);
                    idx += 4;
                }
            }
        }
        PcmStreamLayout::WavFloatLe32 => {
            let mut idx = 0usize;
            for f in 0..n_frames {
                for ch in 0..channels {
                    let s =
                        f32::from_le_bytes([raw[idx], raw[idx + 1], raw[idx + 2], raw[idx + 3]]);
                    planar[ch][f] = f32_pcm_to_i32(s);
                    idx += 4;
                }
            }
        }
        other => {
            return Err(FlacIoError::Decode(format!(
                "invalid WAV stream layout {other:?}"
            )));
        }
    }
    Ok(())
}
