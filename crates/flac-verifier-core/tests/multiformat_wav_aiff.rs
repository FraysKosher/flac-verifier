// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 FLAC VERIFIER Contributors
//! Comprehensive synthetic tests for Stage 1 multi-format support:
//! `audio_io` abstraction, pure-Rust WAV/RF64 and AIFF/AIFC streaming decoders,
//! 32-bit IEEE float PCM handling, ID3v2/LIST-INFO/NAME-AUTH metadata + APIC
//! artwork, `Md5Status::NotSupported` coherence/PDF handling, and bit-exact
//! FLAC == WAV == AIFF parity (verdict, score, findings, DR, BDI, ESP, spectrogram).

use std::f64::consts::PI;
use std::io::Cursor;

use flac_verifier_core::aiff_io::decode_ieee754_extended_80;
use flac_verifier_core::audio_io::{
    detect_format_reader, is_supported_audio_filename, is_supported_audio_path,
    parse_audio_header_reader, read_audio_header_bundle_reader, strip_supported_audio_extension,
    AudioFormat, FLOAT_PCM_BDI_SKIPPED_NOTE,
};
use flac_verifier_core::diagnostic::{
    build_track_diagnostic, build_verdict_issue_url, DiagnosticContext,
};
use flac_verifier_core::flac_io::FlacIoError;
use flac_verifier_core::model::Md5Status;
use flac_verifier_core::report_pdf::generate_pdf_report;
use flac_verifier_core::spectral::SpectralMode;
use flac_verifier_core::spectrogram::compute_spectrogram_grid_bytes;
use flac_verifier_core::verdict::{
    apply_album_coherence, calculate_score, deserves_album_coherence, forensic_evidence, FindingCode,
};
use flac_verifier_core::wav_io::{parse_wav_header_reader, stream_wav_planar_cancellable};
use flac_verifier_core::{
    analyze_file_phase1, analyze_flac_bytes, analyze_flac_bytes_with_spectrogram, ENGINE_VERSION,
};
use md5::{Digest, Md5};
use serde_json::{json, Map, Value};

// ─── SYNTHETIC IN-MEMORY ENCODERS (ZERO EXTERNAL FILES / ZERO FFMPEG) ────────

fn crc8(data: &[u8]) -> u8 {
    let mut crc = 0u8;
    for &b in data {
        crc ^= b;
        for _ in 0..8 {
            crc = if (crc & 0x80) != 0 {
                (crc << 1) ^ 0x07
            } else {
                crc << 1
            };
        }
    }
    crc
}

fn crc16(data: &[u8]) -> u16 {
    let mut crc = 0u16;
    for &b in data {
        crc ^= (b as u16) << 8;
        for _ in 0..8 {
            crc = if (crc & 0x8000) != 0 {
                (crc << 1) ^ 0x8005
            } else {
                crc << 1
            };
        }
    }
    crc
}

fn push_utf8_u64(out: &mut Vec<u8>, v: u64) {
    if v < 0x80 {
        out.push(v as u8);
    } else if v < 0x800 {
        out.push(0xC0 | ((v >> 6) as u8));
        out.push(0x80 | ((v & 0x3F) as u8));
    } else if v < 0x10000 {
        out.push(0xE0 | ((v >> 12) as u8));
        out.push(0x80 | (((v >> 6) & 0x3F) as u8));
        out.push(0x80 | ((v & 0x3F) as u8));
    } else {
        out.push(0xF0 | ((v >> 18) as u8));
        out.push(0x80 | (((v >> 12) & 0x3F) as u8));
        out.push(0x80 | (((v >> 6) & 0x3F) as u8));
        out.push(0x80 | ((v & 0x3F) as u8));
    }
}

fn encode_verbatim_flac(
    sr: u32,
    channels: u32,
    bps: u32,
    samples_interleaved: &[i32],
    block_size: usize,
) -> Vec<u8> {
    let n_ch = channels as usize;
    let total_frames = (samples_interleaved.len() / n_ch) as u64;
    let byte_w = (bps / 8) as usize;
    let mut hasher = Md5::new();
    for &s in samples_interleaved {
        hasher.update(&s.to_le_bytes()[..byte_w]);
    }
    let md5_bytes: [u8; 16] = hasher.finalize().into();

    let mut out = Vec::new();
    out.extend_from_slice(b"fLaC");
    out.push(0x80); // last = 1, STREAMINFO
    out.extend_from_slice(&34u32.to_be_bytes()[1..4]);
    let bs = (block_size as u16).to_be_bytes();
    out.extend_from_slice(&bs);
    out.extend_from_slice(&bs);
    out.extend_from_slice(&[0u8; 6]);
    let packed = ((sr as u64) << 44)
        | (((channels as u64) - 1) << 41)
        | (((bps as u64) - 1) << 36)
        | total_frames;
    out.extend_from_slice(&packed.to_be_bytes());
    out.extend_from_slice(&md5_bytes);

    let sr_code = match sr {
        44100 => 9u8,
        48000 => 10u8,
        96000 => 11u8,
        _ => 0u8,
    };
    let bps_code = match bps {
        16 => 4u8,
        24 => 6u8,
        32 => 0u8, // RFC 9639: get from STREAMINFO
        _ => 0u8,
    };

    let mut pos = 0usize;
    let mut frame_no = 0u64;
    while pos < total_frames as usize {
        let nf = block_size.min(total_frames as usize - pos);
        let mut hdr = vec![
            0xFF,
            0xF8,
            (7u8 << 4) | sr_code,
            (((n_ch as u8) - 1) << 4) | (bps_code << 1),
        ];
        push_utf8_u64(&mut hdr, frame_no);
        hdr.extend_from_slice(&((nf - 1) as u16).to_be_bytes());
        hdr.push(crc8(&hdr));

        for ch in 0..n_ch {
            hdr.push(0x02); // VERBATIM subframe
            for i in 0..nf {
                let s = samples_interleaved[(pos + i) * n_ch + ch];
                for b in (0..byte_w).rev() {
                    hdr.push(((s as u32) >> (b * 8)) as u8);
                }
            }
        }
        let c16 = crc16(&hdr);
        hdr.extend_from_slice(&c16.to_be_bytes());
        out.extend_from_slice(&hdr);

        pos += nf;
        frame_no += 1;
    }
    out
}

fn push_riff_chunk(buf: &mut Vec<u8>, id: &[u8; 4], payload: &[u8]) {
    buf.extend_from_slice(id);
    buf.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    buf.extend_from_slice(payload);
    if payload.len() % 2 == 1 {
        buf.push(0);
    }
}

fn encode_pcm_wav_bytes(
    sr: u32,
    channels: u16,
    bps: u16,
    samples_interleaved: &[i32],
    extensible: bool,
    rf64: bool,
    extra_chunks: &[(&[u8; 4], Vec<u8>)],
) -> Vec<u8> {
    let bytes_per_sample = (bps / 8) as usize;
    let block_align = channels * (bytes_per_sample as u16);
    let byte_rate = sr * (block_align as u32);

    let mut data_payload = Vec::with_capacity(samples_interleaved.len() * bytes_per_sample);
    for &s in samples_interleaved {
        match bps {
            8 => data_payload.push((s + 128).clamp(0, 255) as u8),
            16 => data_payload.extend_from_slice(&(s as i16).to_le_bytes()),
            24 => {
                let le = s.to_le_bytes();
                data_payload.extend_from_slice(&le[0..3]);
            }
            32 => data_payload.extend_from_slice(&s.to_le_bytes()),
            _ => unreachable!(),
        }
    }

    let mut fmt_payload = Vec::new();
    let tag: u16 = if extensible { 0xFFFE } else { 0x0001 };
    fmt_payload.extend_from_slice(&tag.to_le_bytes());
    fmt_payload.extend_from_slice(&channels.to_le_bytes());
    fmt_payload.extend_from_slice(&sr.to_le_bytes());
    fmt_payload.extend_from_slice(&byte_rate.to_le_bytes());
    fmt_payload.extend_from_slice(&block_align.to_le_bytes());
    fmt_payload.extend_from_slice(&bps.to_le_bytes());
    if extensible {
        fmt_payload.extend_from_slice(&22u16.to_le_bytes()); // cbSize
        fmt_payload.extend_from_slice(&bps.to_le_bytes()); // wValidBitsPerSample
        fmt_payload.extend_from_slice(&0x0000_0003u32.to_le_bytes()); // dwChannelMask
        // KSDATAFORMAT_SUBTYPE_PCM
        fmt_payload.extend_from_slice(&[
            0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x10, 0x00, 0x80, 0x00, 0x00, 0xAA, 0x00, 0x38,
            0x9B, 0x71,
        ]);
    }

    let mut body = Vec::new();
    body.extend_from_slice(b"WAVE");
    if rf64 {
        let total_frames = (samples_interleaved.len() / channels as usize) as u64;
        let mut ds64 = Vec::new();
        ds64.extend_from_slice(&0u64.to_le_bytes()); // riffSize (patched below)
        ds64.extend_from_slice(&(data_payload.len() as u64).to_le_bytes());
        ds64.extend_from_slice(&total_frames.to_le_bytes());
        ds64.extend_from_slice(&0u32.to_le_bytes()); // tableLength
        push_riff_chunk(&mut body, b"ds64", &ds64);
    }
    push_riff_chunk(&mut body, b"fmt ", &fmt_payload);

    if rf64 {
        body.extend_from_slice(b"data");
        body.extend_from_slice(&u32::MAX.to_le_bytes());
        body.extend_from_slice(&data_payload);
        if data_payload.len() % 2 == 1 {
            body.push(0);
        }
    } else {
        push_riff_chunk(&mut body, b"data", &data_payload);
    }

    for (cid, payload) in extra_chunks {
        push_riff_chunk(&mut body, cid, payload);
    }

    let mut out = Vec::with_capacity(8 + body.len());
    if rf64 {
        out.extend_from_slice(b"RF64");
        out.extend_from_slice(&u32::MAX.to_le_bytes());
        // Patch ds64 riffSize at body offset 12 (4 WAVE + 8 ds64 header)
        let riff_size = body.len() as u64;
        body[12..20].copy_from_slice(&riff_size.to_le_bytes());
    } else {
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    }
    out.extend_from_slice(&body);
    out
}

fn encode_float32_wav_bytes(
    sr: u32,
    channels: u16,
    samples_interleaved: &[f32],
    extensible: bool,
) -> Vec<u8> {
    let block_align = channels * 4;
    let byte_rate = sr * (block_align as u32);
    let mut fmt_payload = Vec::new();
    let tag: u16 = if extensible { 0xFFFE } else { 0x0003 };
    fmt_payload.extend_from_slice(&tag.to_le_bytes());
    fmt_payload.extend_from_slice(&channels.to_le_bytes());
    fmt_payload.extend_from_slice(&sr.to_le_bytes());
    fmt_payload.extend_from_slice(&byte_rate.to_le_bytes());
    fmt_payload.extend_from_slice(&block_align.to_le_bytes());
    fmt_payload.extend_from_slice(&32u16.to_le_bytes());
    if extensible {
        fmt_payload.extend_from_slice(&22u16.to_le_bytes());
        fmt_payload.extend_from_slice(&32u16.to_le_bytes());
        fmt_payload.extend_from_slice(&0x0000_0003u32.to_le_bytes());
        // KSDATAFORMAT_SUBTYPE_IEEE_FLOAT
        fmt_payload.extend_from_slice(&[
            0x03, 0x00, 0x00, 0x00, 0x00, 0x00, 0x10, 0x00, 0x80, 0x00, 0x00, 0xAA, 0x00, 0x38,
            0x9B, 0x71,
        ]);
    }

    let mut data_payload = Vec::with_capacity(samples_interleaved.len() * 4);
    for &s in samples_interleaved {
        data_payload.extend_from_slice(&s.to_le_bytes());
    }

    let mut body = Vec::new();
    body.extend_from_slice(b"WAVE");
    push_riff_chunk(&mut body, b"fmt ", &fmt_payload);
    push_riff_chunk(&mut body, b"data", &data_payload);

    let mut out = Vec::with_capacity(8 + body.len());
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(&body);
    out
}

fn encode_ieee754_extended_80(sr: u32) -> [u8; 10] {
    if sr == 0 {
        return [0u8; 10];
    }
    let val = sr as u64;
    let msb = 63 - val.leading_zeros();
    let exp: u16 = 16_383 + (msb as u16);
    let mant: u64 = val << (63 - msb);
    let mut out = [0u8; 10];
    out[0..2].copy_from_slice(&exp.to_be_bytes());
    out[2..10].copy_from_slice(&mant.to_be_bytes());
    out
}

fn push_iff_chunk(buf: &mut Vec<u8>, id: &[u8; 4], payload: &[u8]) {
    buf.extend_from_slice(id);
    buf.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    buf.extend_from_slice(payload);
    if payload.len() % 2 == 1 {
        buf.push(0);
    }
}

fn encode_aiff_pcm_bytes(
    sr: u32,
    channels: u16,
    bps: u16,
    samples_interleaved: &[i32],
    aifc_comp: Option<&[u8; 4]>,
    ssnd_offset: u32,
    extra_chunks: &[(&[u8; 4], Vec<u8>)],
) -> Vec<u8> {
    let n_frames = (samples_interleaved.len() / channels as usize) as u32;
    let is_le = aifc_comp == Some(b"sowt");
    let mut comm = Vec::new();
    comm.extend_from_slice(&channels.to_be_bytes());
    comm.extend_from_slice(&n_frames.to_be_bytes());
    comm.extend_from_slice(&bps.to_be_bytes());
    comm.extend_from_slice(&encode_ieee754_extended_80(sr));
    if let Some(comp) = aifc_comp {
        comm.extend_from_slice(comp);
        comm.push(0); // empty pstring
    }

    let mut ssnd = Vec::new();
    ssnd.extend_from_slice(&ssnd_offset.to_be_bytes());
    ssnd.extend_from_slice(&0u32.to_be_bytes()); // blockSize
    ssnd.extend(std::iter::repeat_n(0xAAu8, ssnd_offset as usize));
    for &s in samples_interleaved {
        match bps {
            8 => ssnd.push((s as i8) as u8),
            16 => {
                let bytes = if is_le {
                    (s as i16).to_le_bytes()
                } else {
                    (s as i16).to_be_bytes()
                };
                ssnd.extend_from_slice(&bytes);
            }
            24 => {
                if is_le {
                    let le = s.to_le_bytes();
                    ssnd.extend_from_slice(&le[0..3]);
                } else {
                    let be = s.to_be_bytes();
                    ssnd.extend_from_slice(&be[1..4]);
                }
            }
            32 => {
                let bytes = if is_le {
                    s.to_le_bytes()
                } else {
                    s.to_be_bytes()
                };
                ssnd.extend_from_slice(&bytes);
            }
            _ => unreachable!(),
        }
    }

    let mut body = Vec::new();
    body.extend_from_slice(if aifc_comp.is_some() { b"AIFC" } else { b"AIFF" });
    for (cid, payload) in extra_chunks {
        push_iff_chunk(&mut body, cid, payload);
    }
    push_iff_chunk(&mut body, b"COMM", &comm);
    push_iff_chunk(&mut body, b"SSND", &ssnd);

    let mut out = Vec::with_capacity(8 + body.len());
    out.extend_from_slice(b"FORM");
    out.extend_from_slice(&(body.len() as u32).to_be_bytes());
    out.extend_from_slice(&body);
    out
}

fn encode_aifc_float32_bytes(sr: u32, channels: u16, samples_interleaved: &[f32]) -> Vec<u8> {
    let n_frames = (samples_interleaved.len() / channels as usize) as u32;
    let mut comm = Vec::new();
    comm.extend_from_slice(&channels.to_be_bytes());
    comm.extend_from_slice(&n_frames.to_be_bytes());
    comm.extend_from_slice(&32u16.to_be_bytes());
    comm.extend_from_slice(&encode_ieee754_extended_80(sr));
    comm.extend_from_slice(b"fl32");
    comm.push(0);

    let mut ssnd = Vec::new();
    ssnd.extend_from_slice(&0u32.to_be_bytes());
    ssnd.extend_from_slice(&0u32.to_be_bytes());
    for &s in samples_interleaved {
        ssnd.extend_from_slice(&s.to_be_bytes());
    }

    let mut body = Vec::new();
    body.extend_from_slice(b"AIFC");
    push_iff_chunk(&mut body, b"COMM", &comm);
    push_iff_chunk(&mut body, b"SSND", &ssnd);

    let mut out = Vec::with_capacity(8 + body.len());
    out.extend_from_slice(b"FORM");
    out.extend_from_slice(&(body.len() as u32).to_be_bytes());
    out.extend_from_slice(&body);
    out
}

fn encode_syncsafe_u32(v: u32) -> [u8; 4] {
    [
        ((v >> 21) & 0x7F) as u8,
        ((v >> 14) & 0x7F) as u8,
        ((v >> 7) & 0x7F) as u8,
        (v & 0x7F) as u8,
    ]
}

fn build_id3v23_chunk(
    title: &str,
    artist: &str,
    album: &str,
    year: &str,
    track: &str,
    pictures: &[(u8, &str, &[u8])],
) -> Vec<u8> {
    let mut frames = Vec::new();
    let push_text = |dst: &mut Vec<u8>, id: &[u8; 4], text: &str| {
        if text.is_empty() {
            return;
        }
        // UTF-16 with BOM (encoding 1) to verify Unicode decoding in v2.3
        let mut payload = vec![1u8, 0xFF, 0xFE];
        for u in text.encode_utf16() {
            payload.extend_from_slice(&u.to_le_bytes());
        }
        dst.extend_from_slice(id);
        dst.extend_from_slice(&(payload.len() as u32).to_be_bytes());
        dst.extend_from_slice(&[0u8, 0u8]);
        dst.extend_from_slice(&payload);
    };
    push_text(&mut frames, b"TIT2", title);
    push_text(&mut frames, b"TPE1", artist);
    push_text(&mut frames, b"TALB", album);
    push_text(&mut frames, b"TYER", year);
    push_text(&mut frames, b"TRCK", track);

    for &(pic_type, mime, img) in pictures {
        let mut payload = Vec::new();
        payload.push(0u8); // Latin-1 description
        payload.extend_from_slice(mime.as_bytes());
        payload.push(0u8);
        payload.push(pic_type);
        payload.push(0u8); // empty description NUL
        payload.extend_from_slice(img);

        frames.extend_from_slice(b"APIC");
        frames.extend_from_slice(&(payload.len() as u32).to_be_bytes());
        frames.extend_from_slice(&[0u8, 0u8]);
        frames.extend_from_slice(&payload);
    }

    let mut id3 = Vec::with_capacity(10 + frames.len());
    id3.extend_from_slice(b"ID3");
    id3.push(3); // v2.3
    id3.push(0);
    id3.push(0);
    id3.extend_from_slice(&encode_syncsafe_u32(frames.len() as u32));
    id3.extend_from_slice(&frames);
    id3
}

fn build_list_info_chunk(entries: &[(&[u8; 4], &str)]) -> Vec<u8> {
    let mut payload = Vec::new();
    payload.extend_from_slice(b"INFO");
    for (id, val) in entries {
        let mut raw = val.as_bytes().to_vec();
        raw.push(0); // NUL terminator
        push_riff_chunk(&mut payload, id, &raw);
    }
    payload
}

// ─── DETERMINISTIC SIGNAL GENERATORS ─────────────────────────────────────────

fn gen_broadband_pcm(sr: u32, bps: u32, n_frames: usize) -> Vec<i32> {
    let scale = ((1u64 << (bps - 1)) as f64) * 0.45;
    let mut rng: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut out = Vec::with_capacity(n_frames * 2);
    for i in 0..n_frames {
        let t = (i as f64) / (sr as f64);
        let mut l = 0.25 * (2.0 * PI * 440.0 * t).sin()
            + 0.15 * (2.0 * PI * 3_700.0 * t).sin()
            + 0.12 * (2.0 * PI * 14_200.0 * t).cos()
            + 0.10 * (2.0 * PI * (sr as f64 * 0.45) * t).sin();
        let mut r = 0.25 * (2.0 * PI * 660.0 * t).cos()
            + 0.15 * (2.0 * PI * 5_100.0 * t).sin()
            + 0.12 * (2.0 * PI * 16_800.0 * t).sin()
            + 0.10 * (2.0 * PI * (sr as f64 * 0.46) * t).cos();
        rng = rng.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        let n1 = ((rng >> 33) as f64 / ((1u64 << 31) as f64)) * 2.0 - 1.0;
        rng = rng.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        let n2 = ((rng >> 33) as f64 / ((1u64 << 31) as f64)) * 2.0 - 1.0;
        l += 0.22 * n1;
        r += 0.22 * n2;
        out.push((l.clamp(-0.98, 0.98) * scale).round() as i32);
        out.push((r.clamp(-0.98, 0.98) * scale).round() as i32);
    }
    out
}

/// Generates a deterministic stereo signal with rich broadband energy strictly
/// below `cutoff_hz` and a brickwall drop above `cutoff_hz` (sinc lowpass).
fn gen_bandlimited_f64(sr: u32, n_frames: usize, cutoff_hz: f64) -> Vec<f64> {
    let taps = 129usize;
    let half = taps / 2;
    let fc = cutoff_hz / (sr as f64);
    let mut kernel = vec![0.0f64; taps];
    let mut sum = 0.0f64;
    for (i, slot) in kernel.iter_mut().enumerate() {
        let m = i as f64 - half as f64;
        let sinc = if m.abs() < 1e-12 {
            2.0 * fc
        } else {
            (2.0 * PI * fc * m).sin() / (PI * m)
        };
        let win = 0.42 - 0.5 * (2.0 * PI * (i as f64) / ((taps - 1) as f64)).cos()
            + 0.08 * (4.0 * PI * (i as f64) / ((taps - 1) as f64)).cos();
        *slot = sinc * win;
        sum += *slot;
    }
    for k in &mut kernel {
        *k /= sum;
    }

    let raw_len = n_frames + taps;
    let mut raw_l = vec![0.0f64; raw_len];
    let mut raw_r = vec![0.0f64; raw_len];
    let mut rng: u64 = 0xD1B5_4A32_D192_ED03;
    for i in 0..raw_len {
        rng = rng.wrapping_mul(6364136223846793005).wrapping_add(1);
        let n1 = ((rng >> 33) as f64 / ((1u64 << 31) as f64)) * 2.0 - 1.0;
        rng = rng.wrapping_mul(6364136223846793005).wrapping_add(1);
        let n2 = ((rng >> 33) as f64 / ((1u64 << 31) as f64)) * 2.0 - 1.0;
        raw_l[i] = 0.55 * n1;
        raw_r[i] = 0.55 * n2;
    }

    let mut out = Vec::with_capacity(n_frames * 2);
    for i in 0..n_frames {
        let mut sl = 0.0f64;
        let mut sr_v = 0.0f64;
        for j in 0..taps {
            sl += raw_l[i + j] * kernel[j];
            sr_v += raw_r[i + j] * kernel[j];
        }
        out.push(sl.clamp(-0.95, 0.95));
        out.push(sr_v.clamp(-0.95, 0.95));
    }
    out
}

fn assert_forensic_parity(label: &str, flac_res: &Value, other_res: &Value, expected_fmt: &str) {
    assert!(
        flac_res.get("error").is_none(),
        "{label}: FLAC error: {flac_res}"
    );
    assert!(
        other_res.get("error").is_none(),
        "{label}: {expected_fmt} error: {other_res}"
    );
    assert_eq!(
        flac_res["meta"].get("format"),
        None,
        "{label}: FLAC meta.format must stay omitted for snapshot compatibility"
    );
    assert_eq!(
        other_res["meta"]["format"].as_str(),
        Some(expected_fmt),
        "{label}: expected container format {expected_fmt}"
    );
    assert_eq!(
        other_res["md5"]["estado"].as_str(),
        Some("not_supported"),
        "{label}: expected md5.estado == not_supported for {expected_fmt}"
    );
    assert_eq!(
        other_res["veredicto"], flac_res["veredicto"],
        "{label}: veredicto mismatch ({expected_fmt} vs FLAC)"
    );
    assert_eq!(
        other_res["score"], flac_res["score"],
        "{label}: score mismatch ({expected_fmt} vs FLAC)"
    );
    assert_eq!(
        other_res["esp"]["finding_codes"], flac_res["esp"]["finding_codes"],
        "{label}: finding_codes mismatch ({expected_fmt} vs FLAC)"
    );
    assert_eq!(
        other_res["dr"], flac_res["dr"],
        "{label}: dr mismatch ({expected_fmt} vs FLAC)"
    );
    assert_eq!(
        other_res["bdi"], flac_res["bdi"],
        "{label}: bdi mismatch ({expected_fmt} vs FLAC)"
    );
    for key in [
        "techo_hz",
        "techo_rel_nyquist",
        "frecuencia_corte",
        "clase_corte",
        "corte_artificial",
        "muro_brickwall_nyquist",
        "gradiente_borde_db_khz",
    ] {
        assert_eq!(
            other_res["esp"][key], flac_res["esp"][key],
            "{label}: esp.{key} mismatch ({expected_fmt} vs FLAC)"
        );
    }
}

// ─── TESTS ───────────────────────────────────────────────────────────────────

#[test]
fn audio_format_helpers_and_magic_detection_ignore_fake_extensions() {
    assert_eq!(
        AudioFormat::supported_extensions(),
        &["flac", "wav", "aif", "aiff", "m4a", "wv"]
    );
    assert_eq!(AudioFormat::Flac.as_str(), "FLAC");
    assert_eq!(AudioFormat::Wav.as_str(), "WAV");
    assert_eq!(AudioFormat::Aiff.as_str(), "AIFF");
    assert_eq!(AudioFormat::Alac.as_str(), "ALAC");
    assert_eq!(AudioFormat::WavPack.as_str(), "WavPack");

    assert!(AudioFormat::Flac.supports_md5());
    assert!(!AudioFormat::Wav.supports_md5());
    assert!(!AudioFormat::Aiff.supports_md5());
    assert!(!AudioFormat::Alac.supports_md5());
    assert!(AudioFormat::WavPack.supports_md5());

    assert!(is_supported_audio_filename("01.FLAC"));
    assert!(is_supported_audio_filename("02.wav"));
    assert!(is_supported_audio_filename("03.AIF"));
    assert!(is_supported_audio_filename("04.aiff"));
    assert!(is_supported_audio_filename("05.m4a"));
    assert!(is_supported_audio_filename("06.wv"));
    assert!(!is_supported_audio_filename("06.wvc"));
    assert!(!is_supported_audio_filename("cover.jpg"));
    assert!(!is_supported_audio_filename("track.mp3"));
    assert!(is_supported_audio_path(std::path::Path::new("album/track.aiff")));
    assert!(is_supported_audio_path(std::path::Path::new("album/track.m4a")));
    assert!(is_supported_audio_path(std::path::Path::new("album/track.wv")));
    assert!(!is_supported_audio_path(std::path::Path::new("album/track.wvc")));
    assert_eq!(strip_supported_audio_extension("01 - Song.wav"), "01 - Song");
    assert_eq!(strip_supported_audio_extension("02 - Song.AIFF"), "02 - Song");
    assert_eq!(strip_supported_audio_extension("03 - Song.aif"), "03 - Song");
    assert_eq!(strip_supported_audio_extension("04 - Song.flac"), "04 - Song");
    assert_eq!(strip_supported_audio_extension("05 - Song.m4a"), "05 - Song");
    assert_eq!(strip_supported_audio_extension("06 - Song.wv"), "06 - Song");
    assert_eq!(strip_supported_audio_extension("readme.txt"), "readme.txt");

    assert_eq!(AudioFormat::from_magic(b"fLaC\x00\x00\x00\x22"), Some(AudioFormat::Flac));
    assert_eq!(AudioFormat::from_magic(b"RIFF\x24\x00\x00\x00WAVE"), Some(AudioFormat::Wav));
    assert_eq!(AudioFormat::from_magic(b"RF64\xFF\xFF\xFF\xFFWAVE"), Some(AudioFormat::Wav));
    assert_eq!(AudioFormat::from_magic(b"FORM\x00\x00\x01\x00AIFF"), Some(AudioFormat::Aiff));
    assert_eq!(AudioFormat::from_magic(b"FORM\x00\x00\x01\x00AIFC"), Some(AudioFormat::Aiff));
    assert_eq!(AudioFormat::from_magic(b"\x00\x00\x00\x14ftypM4A "), Some(AudioFormat::Alac));
    assert_eq!(AudioFormat::from_magic(b"wvpk\x20\x00\x00\x00"), Some(AudioFormat::WavPack));
    assert_eq!(AudioFormat::from_magic(b"OggS\x00\x02"), None);

    // Mismatched extension test: WAV bytes named `.flac` and AIFF bytes named `.wav`
    let pcm = gen_broadband_pcm(44100, 16, 44100);
    let wav = encode_pcm_wav_bytes(44100, 2, 16, &pcm, false, false, &[]);
    let aiff = encode_aiff_pcm_bytes(44100, 2, 16, &pcm, None, 0, &[]);

    assert_eq!(
        detect_format_reader(&mut Cursor::new(&wav)).unwrap(),
        Some(AudioFormat::Wav)
    );
    assert_eq!(
        detect_format_reader(&mut Cursor::new(&aiff)).unwrap(),
        Some(AudioFormat::Aiff)
    );

    let wav_as_flac = analyze_flac_bytes(&wav, "disguised.flac", SpectralMode::Full, None);
    assert_eq!(wav_as_flac["meta"]["format"].as_str(), Some("WAV"));
    assert_eq!(wav_as_flac["md5"]["estado"].as_str(), Some("not_supported"));

    let aiff_as_wav = analyze_flac_bytes(&aiff, "disguised.wav", SpectralMode::Full, None);
    assert_eq!(aiff_as_wav["meta"]["format"].as_str(), Some("AIFF"));
    assert_eq!(aiff_as_wav["md5"]["estado"].as_str(), Some("not_supported"));
}

#[test]
fn ieee754_extended_80_decodes_standard_sample_rates_exactly() {
    for &sr in &[8000u32, 22050, 44100, 48000, 88200, 96000, 176400, 192000, 384000] {
        let encoded = encode_ieee754_extended_80(sr);
        let decoded = decode_ieee754_extended_80(encoded).expect("valid extended 80");
        assert_eq!(decoded.round() as u32, sr, "rate {sr}");
    }
    // NaN / Inf exponent 0x7FFF returns None
    assert_eq!(decode_ieee754_extended_80([0x7F, 0xFF, 0x80, 0, 0, 0, 0, 0, 0, 0]), None);
}

#[test]
fn wav_variants_8_16_24_32_extensible_rf64_tags_artwork_and_errors() {
    // 8-bit unsigned, 16-bit, 24-bit, 32-bit int, WAVE_FORMAT_EXTENSIBLE, and RF64
    for &(bps, extensible, rf64) in &[
        (8u16, false, false),
        (16, false, false),
        (24, false, false),
        (32, false, false),
        (24, true, false),
        (16, false, true),
    ] {
        let pcm = gen_broadband_pcm(44100, bps as u32, 44100);
        let wav = encode_pcm_wav_bytes(44100, 2, bps, &pcm, extensible, rf64, &[]);
        let res = analyze_flac_bytes(&wav, "variant.wav", SpectralMode::Full, None);
        assert!(res.get("error").is_none(), "bps={bps} ext={extensible} rf64={rf64}: {res}");
        assert_eq!(res["meta"]["format"].as_str(), Some("WAV"));
        assert_eq!(res["meta"]["bits_per_sample"].as_u64(), Some(bps as u64));
        assert_eq!(res["meta"]["sample_rate"].as_u64(), Some(44100));
        assert_eq!(res["md5"]["estado"].as_str(), Some("not_supported"));
        assert!(res["meta"].get("is_float_pcm").is_none());
    }

    // Metadata: LIST/INFO + embedded `id3 ` with APIC front-cover prioritization
    let pcm = gen_broadband_pcm(44100, 16, 4096);
    let list_info = build_list_info_chunk(&[
        (b"INAM", "List Title"),
        (b"IART", "List Artist"),
        (b"IPRD", "List Album"),
        (b"ICRD", "2024"),
        (b"ITRK", "07"),
        (b"ISFT", "Lavf61.1"),
    ]);
    let fake_back = b"\x89PNGback";
    let fake_front = b"\xFF\xD8\xFF\xE0frontjpeg";
    let id3 = build_id3v23_chunk(
        "ID3 Title",
        "ID3 Artist",
        "ID3 Album",
        "2025",
        "03/10",
        &[(4, "image/png", fake_back), (3, "image/jpeg", fake_front)],
    );
    let wav_meta = encode_pcm_wav_bytes(
        44100,
        2,
        16,
        &pcm,
        false,
        false,
        &[(b"LIST", list_info), (b"id3 ", id3)],
    );
    let bundle = read_audio_header_bundle_reader(&mut Cursor::new(&wav_meta), true).unwrap();
    assert_eq!(bundle.header.format, AudioFormat::Wav);
    assert_eq!(bundle.tags.title, "ID3 Title");
    assert_eq!(bundle.tags.artist, "ID3 Artist");
    assert_eq!(bundle.tags.album, "ID3 Album");
    assert_eq!(bundle.tags.date, "2025");
    assert_eq!(bundle.tags.track_number, "03/10");
    assert_eq!(bundle.header.vendor.as_deref(), Some("Lavf61.1"));
    let pic = bundle.first_picture.expect("front cover from WAV id3 APIC");
    assert_eq!(pic.picture_type, 3);
    assert_eq!(pic.data, fake_front);

    // Truncated WAV returns clear truncated WAV error
    let full_wav = encode_pcm_wav_bytes(44100, 2, 16, &pcm, false, false, &[]);
    let trunc_wav = &full_wav[..full_wav.len() - 500];
    let trunc_res = analyze_flac_bytes(trunc_wav, "trunc.wav", SpectralMode::Full, None);
    let trunc_err = trunc_res["error"].as_str().unwrap_or("");
    assert!(
        trunc_err.to_ascii_lowercase().contains("truncated wav stream"),
        "expected truncated WAV error, got: {trunc_err}"
    );

    // Compressed non-PCM WAV (ADPCM 0x0002, mu-law 0x0007, MP3-in-WAV 0x0055) rejected clearly
    for &(tag, expect_substr) in &[
        (0x0002u16, "ADPCM"),
        (0x0007u16, "mu-law"),
        (0x0055u16, "MP3-in-WAV"),
    ] {
        let mut bad_wav = full_wav.clone();
        // `fmt ` payload starts at byte 20 (12 RIFF/WAVE + 8 fmt header)
        bad_wav[20..22].copy_from_slice(&tag.to_le_bytes());
        let err = parse_audio_header_reader(&mut Cursor::new(&bad_wav)).unwrap_err();
        assert!(
            err.contains(expect_substr) && err.contains("Unsupported compressed WAV"),
            "tag 0x{tag:04X}: unexpected error: {err}"
        );
    }
}

#[test]
fn aiff_aifc_variants_ssnd_offset_odd_chunks_metadata_and_errors() {
    let pcm16 = gen_broadband_pcm(44100, 16, 44100);
    let pcm24 = gen_broadband_pcm(48000, 24, 48000);

    // AIFF 16-bit BE with non-zero SSND offset (17 bytes -> exercises odd-length chunk pad too)
    // plus odd-length NAME/AUTH chunks and embedded ID3v2 with APIC
    let fake_cover = b"\xFF\xD8\xFF\xE0aiffcover";
    let id3 = build_id3v23_chunk(
        "",
        "",
        "AIFF Album",
        "2026",
        "02",
        &[(3, "image/jpeg", fake_cover)],
    );
    let aiff_16 = encode_aiff_pcm_bytes(
        44100,
        2,
        16,
        &pcm16,
        None,
        17,
        &[
            (b"NAME", b"Odd Name!".to_vec()),
            (b"AUTH", b"Odd Author!".to_vec()),
            (b"ID3 ", id3),
        ],
    );
    let bundle = read_audio_header_bundle_reader(&mut Cursor::new(&aiff_16), true).unwrap();
    assert_eq!(bundle.header.format, AudioFormat::Aiff);
    assert_eq!(bundle.tags.title, "Odd Name!");
    assert_eq!(bundle.tags.artist, "Odd Author!");
    assert_eq!(bundle.tags.album, "AIFF Album");
    assert_eq!(bundle.first_picture.expect("AIFF APIC").data, fake_cover);

    let res16 = analyze_flac_bytes(&aiff_16, "track.aiff", SpectralMode::Full, None);
    assert!(res16.get("error").is_none(), "AIFF 16-bit error: {res16}");
    assert_eq!(res16["meta"]["format"].as_str(), Some("AIFF"));
    assert_eq!(res16["md5"]["estado"].as_str(), Some("not_supported"));

    // AIFC `sowt` little-endian 24-bit
    let aifc_sowt = encode_aiff_pcm_bytes(48000, 2, 24, &pcm24, Some(b"sowt"), 0, &[]);
    let res_sowt = analyze_flac_bytes(&aifc_sowt, "sowt.aifc", SpectralMode::Full, None);
    assert!(res_sowt.get("error").is_none(), "AIFC sowt error: {res_sowt}");
    assert_eq!(res_sowt["meta"]["bits_per_sample"].as_u64(), Some(24));

    // Truncated AIFF
    let trunc_aiff = &aiff_16[..aiff_16.len() - 400];
    let trunc_res = analyze_flac_bytes(trunc_aiff, "trunc.aif", SpectralMode::Full, None);
    let trunc_err = trunc_res["error"].as_str().unwrap_or("");
    assert!(
        trunc_err.to_ascii_lowercase().contains("truncated aiff stream"),
        "expected truncated AIFF error, got: {trunc_err}"
    );

    // Unsupported compressed AIFC (`ulaw`, `ima4`)
    for comp in [b"ulaw", b"ima4"] {
        let bad_aifc = encode_aiff_pcm_bytes(44100, 2, 16, &pcm16[..512], Some(comp), 0, &[]);
        let err = parse_audio_header_reader(&mut Cursor::new(&bad_aifc)).unwrap_err();
        let fourcc = std::str::from_utf8(comp).unwrap();
        assert!(
            err.contains(fourcc) && err.contains("Unsupported compressed AIFC"),
            "comp {fourcc}: unexpected error: {err}"
        );
    }
}

#[test]
fn float32_wav_and_aifc_skip_integer_bdi_handle_non_finite_and_detect_cutoff() {
    // 1. Clean broadband 32-bit float (WAV tag 3, WAV extensible, and AIFC fl32) with NaN/Inf injected
    let sr = 44100u32;
    let n_frames = 88_200usize; // 2 seconds
    let pcm24 = gen_broadband_pcm(sr, 24, n_frames);
    let mut f32_clean: Vec<f32> = pcm24
        .iter()
        .map(|&s| (s as f32) / 8_388_608.0_f32)
        .collect();
    // Inject non-finite samples to verify NH1.1 sanitization
    f32_clean[100] = f32::NAN;
    f32_clean[101] = f32::INFINITY;
    f32_clean[102] = f32::NEG_INFINITY;

    let wav_f32 = encode_float32_wav_bytes(sr, 2, &f32_clean, false);
    let wav_ext_f32 = encode_float32_wav_bytes(sr, 2, &f32_clean, true);
    let aifc_f32 = encode_aifc_float32_bytes(sr, 2, &f32_clean);

    for (label, bytes, expected_fmt) in [
        ("wav_f32", &wav_f32, "WAV"),
        ("wav_ext_f32", &wav_ext_f32, "WAV"),
        ("aifc_f32", &aifc_f32, "AIFF"),
    ] {
        let res = analyze_flac_bytes(bytes, label, SpectralMode::Full, None);
        assert!(res.get("error").is_none(), "{label}: {res}");
        assert_eq!(res["meta"]["format"].as_str(), Some(expected_fmt));
        assert_eq!(res["meta"]["is_float_pcm"].as_bool(), Some(true));
        assert_eq!(res["bdi"]["aplica"].as_bool(), Some(false), "{label}: float must skip integer BDI");
        let codes: Vec<&str> = res["esp"]["finding_codes"]
            .as_array()
            .map(|a| a.iter().filter_map(|v| v.as_str()).collect())
            .unwrap_or_default();
        assert!(
            !codes.contains(&"fake_24bit"),
            "{label}: float container must never trigger fake_24bit: {codes:?}"
        );
        let notes: Vec<&str> = res["notes"]
            .as_array()
            .map(|a| a.iter().filter_map(|v| v.as_str()).collect())
            .unwrap_or_default();
        assert!(
            notes.contains(&FLOAT_PCM_BDI_SKIPPED_NOTE),
            "{label}: expected float PCM note in {notes:?}"
        );
        assert!(
            matches!(
                res["veredicto"].as_str(),
                Some("GENUINE LOSSLESS" | "PROBABLY LOSSLESS")
            ),
            "{label}: expected lossless verdict on broadband float, got {}",
            res["veredicto"]
        );
    }

    // 2. Band-limited 15.5 kHz brickwall cutoff encoded as 32-bit float WAV & AIFC MUST be detected
    let bandlimited = gen_bandlimited_f64(sr, n_frames, 15_500.0);
    let f32_cut: Vec<f32> = bandlimited.iter().map(|&v| v as f32).collect();
    let wav_cut = encode_float32_wav_bytes(sr, 2, &f32_cut, false);
    let aifc_cut = encode_aifc_float32_bytes(sr, 2, &f32_cut);

    for (label, bytes) in [("wav_f32_cut", &wav_cut), ("aifc_f32_cut", &aifc_cut)] {
        let res = analyze_flac_bytes(bytes, label, SpectralMode::Full, None);
        assert!(res.get("error").is_none(), "{label}: {res}");
        assert_eq!(res["bdi"]["aplica"].as_bool(), Some(false));
        let ceiling = res["esp"]["techo_hz"].as_f64().unwrap_or(22050.0);
        assert!(
            ceiling < 17_500.0,
            "{label}: expected low ceiling < 17.5 kHz, got {ceiling}"
        );
        assert!(
            matches!(
                res["veredicto"].as_str(),
                Some("PROBABLE UPSCALE" | "SUSPICIOUS")
            ),
            "{label}: expected upscale/suspicious on 15.5 kHz brickwall float, got {} (esp={})",
            res["veredicto"],
            res["esp"]
        );
    }
}

#[test]
fn bit_exact_synthetic_parity_flac_wav_aiff_and_spectrogram() {
    // Case 1: Clean broadband 16-bit / 44.1 kHz
    let pcm_16_clean = gen_broadband_pcm(44100, 16, 88_200);
    // Case 2: Genuine Hi-Res 24-bit / 96 kHz
    let pcm_24_96 = gen_broadband_pcm(96000, 24, 96_000);
    // Case 3: Inflated 16-in-24 zero-padded (bottom 8 bits == 0)
    let pcm_16_in_24: Vec<i32> = pcm_16_clean.iter().map(|&s| s << 8).collect();
    // Case 4: Artificial MP3-like sharp lowpass cutoff at 15.5 kHz (16-bit / 44.1 kHz)
    let bandlimited = gen_bandlimited_f64(44100, 88_200, 15_500.0);
    let pcm_16_cutoff: Vec<i32> = bandlimited
        .iter()
        .map(|&v| (v * 30_000.0).round() as i32)
        .collect();

    let cases: [(&str, u32, u32, &[i32]); 4] = [
        ("clean_16_44100", 44100, 16, &pcm_16_clean),
        ("hires_24_96000", 96000, 24, &pcm_24_96),
        ("padded_16_in_24", 44100, 24, &pcm_16_in_24),
        ("cutoff_15k5_16_44100", 44100, 16, &pcm_16_cutoff),
    ];

    for (label, sr, bps, pcm) in cases {
        let flac = encode_verbatim_flac(sr, 2, bps, pcm, 4096);
        let wav = encode_pcm_wav_bytes(sr, 2, bps as u16, pcm, false, false, &[]);
        let aiff = encode_aiff_pcm_bytes(sr, 2, bps as u16, pcm, None, 0, &[]);
        let aifc_sowt = encode_aiff_pcm_bytes(sr, 2, bps as u16, pcm, Some(b"sowt"), 0, &[]);

        let (flac_res, flac_spec) = analyze_flac_bytes_with_spectrogram(
            &flac,
            &format!("{label}.flac"),
            SpectralMode::Full,
            None,
            128,
            64,
        );
        let (wav_res, wav_spec) = analyze_flac_bytes_with_spectrogram(
            &wav,
            &format!("{label}.wav"),
            SpectralMode::Full,
            None,
            128,
            64,
        );
        let (aiff_res, aiff_spec) = analyze_flac_bytes_with_spectrogram(
            &aiff,
            &format!("{label}.aiff"),
            SpectralMode::Full,
            None,
            128,
            64,
        );
        let (sowt_res, sowt_spec) = analyze_flac_bytes_with_spectrogram(
            &aifc_sowt,
            &format!("{label}_sowt.aif"),
            SpectralMode::Full,
            None,
            128,
            64,
        );

        assert_forensic_parity(label, &flac_res, &wav_res, "WAV");
        assert_forensic_parity(label, &flac_res, &aiff_res, "AIFF");
        assert_forensic_parity(label, &flac_res, &sowt_res, "AIFF");

        // Verify spectrogram grids match bit-for-bit (maxPixelDiff == 0)
        let f_grid = flac_spec.expect("FLAC spectrogram");
        for (fmt_lbl, spec_opt, raw_bytes) in [
            ("WAV", wav_spec, &wav),
            ("AIFF", aiff_spec, &aiff),
            ("AIFC_sowt", sowt_spec, &aifc_sowt),
        ] {
            let g = spec_opt.expect("spectrogram");
            assert_eq!(g.width, f_grid.width);
            assert_eq!(g.height, f_grid.height);
            let max_diff = f_grid
                .grid_bytes
                .iter()
                .zip(g.grid_bytes.iter())
                .map(|(&a, &b)| a.abs_diff(b))
                .max()
                .unwrap_or(0);
            assert_eq!(
                max_diff, 0,
                "{label} ({fmt_lbl}): spectrogram maxPixelDiff expected 0, got {max_diff}"
            );
            // Standalone on-demand spectrogram path matches single-pass bit-for-bit too
            let standalone = compute_spectrogram_grid_bytes(raw_bytes, 128, 64).unwrap();
            assert_eq!(standalone.grid_bytes, f_grid.grid_bytes);
        }
    }
}

#[test]
fn md5_not_supported_behaves_like_absent_in_coherence_evidence_and_pdf() {
    // 1. Evidence wording for WAV and AIFF
    let wav_clean = json!({
        "archivo": "01.wav",
        "veredicto": "GENUINE LOSSLESS",
        "score": 1.0,
        "meta": { "format": "WAV", "sample_rate": 44100, "bits_per_sample": 16, "canales": 2, "duracion_s": 120.0 },
        "md5": { "estado": "not_supported", "embebido": "", "calculado": "", "detalle": "Not supported by container (WAV)" },
        "esp": { "techo_hz": 22050.0, "techo_rel_nyquist": 1.0, "finding_codes": [] },
        "bdi": { "aplica": false },
        "clip": { "hay_clipping": false },
        "problemas": [],
        "notes": []
    });
    let ev_wav = forensic_evidence(wav_clean.as_object().unwrap());
    assert!(
        ev_wav.iter().any(|txt| txt.contains("Not supported by container (WAV)")),
        "expected WAV MD5 evidence note, got: {ev_wav:?}"
    );
    assert!(
        !ev_wav.iter().any(|txt| txt.to_ascii_lowercase().contains("corrupt")),
        "not_supported must never be flagged as corrupt evidence: {ev_wav:?}"
    );

    let aiff_clean = json!({
        "archivo": "02.aiff",
        "veredicto": "GENUINE LOSSLESS",
        "score": 1.0,
        "meta": { "format": "AIFF", "sample_rate": 44100, "bits_per_sample": 16, "canales": 2, "duracion_s": 120.0 },
        "md5": { "estado": "not_supported", "embebido": "", "calculado": "", "detalle": "Not supported by container (AIFF)" },
        "esp": { "techo_hz": 22050.0, "techo_rel_nyquist": 1.0, "finding_codes": [] },
        "bdi": { "aplica": false },
        "clip": { "hay_clipping": false },
        "problemas": [],
        "notes": []
    });
    let ev_aiff = forensic_evidence(aiff_clean.as_object().unwrap());
    assert!(
        ev_aiff.iter().any(|txt| txt.contains("Not supported by container (AIFF)")),
        "expected AIFF MD5 evidence note, got: {ev_aiff:?}"
    );

    // 2. Album coherence: WAV/AIFF clean tracks support clean album coherence (like `absent`),
    // never fail as MD5 mismatch, and do NOT trigger FLAC MD5-match-only rescues.
    let make_clean_wav = |name: &str| {
        json!({
            "archivo": name,
            "ruta": format!("/album/{name}"),
            "veredicto": "GENUINE LOSSLESS",
            "score": 1.0,
            "meta": { "format": "WAV", "sample_rate": 44100, "bits_per_sample": 16, "canales": 2, "duracion_s": 180.0 },
            "md5": { "estado": "not_supported", "embebido": "", "calculado": "", "detalle": "Not supported by container (WAV)" },
            "esp": { "techo_hz": 22050.0, "techo_rel_nyquist": 1.0, "finding_codes": [], "familias_evidencia_lossy": [] },
            "bdi": { "aplica": false },
            "clip": { "hay_clipping": false },
            "problemas": [],
            "notes": []
        })
    };
    let mut album = vec![
        make_clean_wav("01.wav"),
        make_clean_wav("02.wav"),
        make_clean_wav("03.wav"),
        make_clean_wav("04.wav"),
    ];
    let _updated = apply_album_coherence(&mut album);
    for t in &album {
        assert_eq!(t["veredicto"].as_str(), Some("GENUINE LOSSLESS"));
        assert_eq!(t["md5"]["estado"].as_str(), Some("not_supported"));
    }

    // 3. PDF report renders cleanly for WAV, AIFF, and 32-bit float WAV
    let wav_float = json!({
        "archivo": "03_master_32f.wav",
        "veredicto": "GENUINE LOSSLESS",
        "score": 1.0,
        "meta": { "format": "WAV", "is_float_pcm": true, "sample_rate": 48000, "bits_per_sample": 32, "canales": 2, "duracion_s": 60.0 },
        "md5": { "estado": "not_supported", "embebido": "", "calculado": "", "detalle": "Not supported by container (WAV)" },
        "esp": { "techo_hz": 24000.0, "techo_rel_nyquist": 1.0, "finding_codes": [] },
        "bdi": { "aplica": false },
        "clip": { "hay_clipping": false },
        "problemas": [],
        "notes": [FLOAT_PCM_BDI_SKIPPED_NOTE]
    });
    let pdf_dir = std::env::temp_dir().join(format!("fv_multiformat_pdf_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&pdf_dir);
    std::fs::create_dir_all(&pdf_dir).unwrap();
    let outcome = generate_pdf_report(
        &pdf_dir,
        &[wav_clean, aiff_clean, wav_float],
        Some(&pdf_dir),
        |_| None,
    );
    assert!(outcome.ok, "PDF generation failed: {:?}", outcome.error);
    let pdf_path = outcome.ruta.expect("PDF path");
    let pdf = std::fs::read(&pdf_path).unwrap();
    assert!(pdf.starts_with(b"%PDF-1.4"), "expected valid PDF 1.4 header");
    assert!(pdf.len() > 1000, "expected non-empty PDF payload");
    let _ = std::fs::remove_dir_all(&pdf_dir);
    assert_eq!(ENGINE_VERSION, "18.0");
}

#[test]
fn m3a_verdict_diagnostic_pdf_and_wavpack_inline_md5_integration() {
    // 1. verdict::forensic_evidence wording: WavPack vs FLAC vs ALAC
    let wv_ev = forensic_evidence(
        json!({
            "veredicto": "GENUINE LOSSLESS",
            "meta": { "format": "WavPack", "bits_per_sample": 16, "sample_rate": 44100, "canales": 2 },
            "md5": { "estado": "match" },
            "esp": { "techo_hz": 22050.0, "techo_rel_nyquist": 1.0, "finding_codes": [] },
            "bdi": { "aplica": false }
        })
        .as_object()
        .unwrap(),
    );
    assert!(wv_ev.iter().any(|s| s == "WavPack MD5 verified (match)"));
    assert!(!wv_ev.iter().any(|s| s.contains("STREAMINFO MD5")));

    let wv_err_ev = forensic_evidence(
        json!({
            "md5": { "estado": "match" },
            "meta": { "format": "WavPack" },
            "esp": { "error": "too short" }
        })
        .as_object()
        .unwrap(),
    );
    assert!(wv_err_ev.iter().any(|s| s == "WavPack MD5 verified (match)"));

    let flac_ev = forensic_evidence(
        json!({
            "veredicto": "GENUINE LOSSLESS",
            "meta": { "bits_per_sample": 16, "sample_rate": 44100, "canales": 2 },
            "md5": { "estado": "match" },
            "esp": { "techo_hz": 22050.0, "techo_rel_nyquist": 1.0, "finding_codes": [] },
            "bdi": { "aplica": false }
        })
        .as_object()
        .unwrap(),
    );
    assert!(flac_ev.iter().any(|s| s == "STREAMINFO MD5 verified (match)"));

    let alac_ev = forensic_evidence(
        json!({
            "veredicto": "GENUINE LOSSLESS",
            "meta": { "format": "ALAC", "bits_per_sample": 16, "sample_rate": 44100, "canales": 2 },
            "md5": { "estado": "not_supported" },
            "esp": { "techo_hz": 22050.0, "techo_rel_nyquist": 1.0, "finding_codes": [] },
            "bdi": { "aplica": false }
        })
        .as_object()
        .unwrap(),
    );
    assert!(alac_ev.iter().any(|s| s == "Not supported by container (ALAC)"));

    // 2. diagnostic::build_verdict_issue_url strips .m4a and .wv extensions
    let ctx = DiagnosticContext::new("4.4.0", "Windows");
    for (fname, expected_diag) in [
        ("01 - Sample.m4a", "01 - Sample - Diagnostic.json"),
        ("02 - Sample.wv", "02 - Sample - Diagnostic.json"),
    ] {
        let diag = build_track_diagnostic(
            &json!({ "archivo": fname, "veredicto": "GENUINE LOSSLESS" }),
            None,
            &ctx,
        );
        let url_info = build_verdict_issue_url(&diag);
        assert_eq!(url_info.suggested_filename, expected_diag);
    }

    // 3. report_pdf::generate_pdf_report treats .m4a and .wv paths as single-track
    let tmp_dir = std::env::temp_dir().join(format!("fv_m3a_pdf_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();
    for (fname, fmt) in [("01 - ALAC Track.m4a", "ALAC"), ("02 - WV Track.wv", "WavPack")] {
        let track_path = tmp_dir.join(fname);
        let res = json!({
            "archivo": fname,
            "veredicto": "GENUINE LOSSLESS",
            "score": 1.0,
            "meta": { "format": fmt, "sample_rate": 44100, "bits_per_sample": 16, "canales": 2, "duracion": 30.0 },
            "md5": { "estado": if fmt == "WavPack" { "match" } else { "not_supported" } },
            "esp": { "techo_hz": 22050.0, "techo_rel_nyquist": 1.0 },
            "bdi": { "aplica": false },
            "clip": { "hay_clipping": false },
            "problemas": [],
            "notes": []
        });
        let outcome = generate_pdf_report(&track_path, &[res], Some(&tmp_dir), |_| None);
        assert!(outcome.ok, "{fname}: {:?}", outcome.error);
    }
    let _ = std::fs::remove_dir_all(&tmp_dir);

    // 4. WavPack 8-bit unsigned and 32-bit float inline MD5 match, mismatch, and absent
    //    through both `analyze_flac_bytes` and `analyze_file_phase1`.
    fn push_sub(payload: &mut Vec<u8>, func_id: u8, data: &[u8]) {
        let odd = data.len() % 2 == 1;
        let wc = data.len().div_ceil(2);
        let mut id = func_id & 0x3F;
        if odd {
            id |= 0x40;
        }
        if wc > 255 {
            id |= 0x80;
            payload.push(id);
            payload.push((wc & 0xFF) as u8);
            payload.push(((wc >> 8) & 0xFF) as u8);
            payload.push(((wc >> 16) & 0xFF) as u8);
        } else {
            payload.push(id);
            payload.push(wc as u8);
        }
        payload.extend_from_slice(data);
        if odd {
            payload.push(0);
        }
    }
    fn encode_wv_lossless_mono(samples: &[i32]) -> (Vec<u8>, u32) {
        struct Bw {
            out: Vec<u8>,
            sr: u32,
            bc: u32,
        }
        impl Bw {
            fn put_bit(&mut self, b: u32) {
                self.sr |= (b & 1) << self.bc;
                self.bc += 1;
                if self.bc == 8 {
                    self.out.push(self.sr as u8);
                    self.sr = 0;
                    self.bc = 0;
                }
            }
            fn put_bits(&mut self, v: u32, n: u32) {
                for i in 0..n {
                    self.put_bit((v >> i) & 1);
                }
            }
            fn finish(mut self) -> Vec<u8> {
                if self.bc > 0 {
                    self.out.push(self.sr as u8);
                }
                if self.out.len() % 2 == 1 {
                    self.out.push(0);
                }
                self.out
            }
        }
        let mut crc = 0xFFFF_FFFFu32;
        for &s in samples {
            crc = crc.wrapping_mul(3).wrapping_add(s as u32);
        }
        let mut med = [0u32; 3];
        let mut toks = Vec::with_capacity(samples.len());
        for &w in samples {
            let (code, sign) = if w < 0 { ((!w) as u32, 1u32) } else { (w as u32, 0u32) };
            let m0 = (med[0] >> 4) + 1;
            let m1 = (med[1] >> 4) + 1;
            let m2 = (med[2] >> 4) + 1;
            let (oc, low, high) = if code < m0 {
                med[0] = med[0].saturating_sub(((med[0] + 126) >> 7) * 2);
                (0u32, 0u32, m0 - 1)
            } else if code < m0 + m1 {
                med[0] = med[0].wrapping_add(((med[0] + 128) >> 7) * 5);
                med[1] = med[1].saturating_sub(((med[1] + 62) >> 6) * 2);
                (1u32, m0, m0 + m1 - 1)
            } else if code < m0 + m1 + m2 {
                med[0] = med[0].wrapping_add(((med[0] + 128) >> 7) * 5);
                med[1] = med[1].wrapping_add(((med[1] + 64) >> 6) * 5);
                med[2] = med[2].saturating_sub(((med[2] + 30) >> 5) * 2);
                (2u32, m0 + m1, m0 + m1 + m2 - 1)
            } else {
                let oc = 2 + (code - m0 - m1) / m2;
                let l = m0 + m1 + (oc - 2) * m2;
                med[0] = med[0].wrapping_add(((med[0] + 128) >> 7) * 5);
                med[1] = med[1].wrapping_add(((med[1] + 64) >> 6) * 5);
                med[2] = med[2].wrapping_add(((med[2] + 32) >> 5) * 5);
                (oc, l, l + m2 - 1)
            };
            toks.push((oc, code - low, high - low, sign));
        }
        let mut bw = Bw {
            out: Vec::new(),
            sr: 0,
            bc: 0,
        };
        let mut m_sim = [0u32; 3];
        let mut h_zero = false;
        let mut h_one = false;
        for idx in 0..toks.len() {
            let (oc, rem, maxcode, sign) = toks[idx];
            if (m_sim[0] & !1) == 0 && !h_zero && !h_one {
                bw.put_bit(0);
            }
            match oc {
                0 => m_sim[0] = m_sim[0].saturating_sub(((m_sim[0] + 126) >> 7) * 2),
                1 => {
                    m_sim[0] = m_sim[0].wrapping_add(((m_sim[0] + 128) >> 7) * 5);
                    m_sim[1] = m_sim[1].saturating_sub(((m_sim[1] + 62) >> 6) * 2);
                }
                2 => {
                    m_sim[0] = m_sim[0].wrapping_add(((m_sim[0] + 128) >> 7) * 5);
                    m_sim[1] = m_sim[1].wrapping_add(((m_sim[1] + 64) >> 6) * 5);
                    m_sim[2] = m_sim[2].saturating_sub(((m_sim[2] + 30) >> 5) * 2);
                }
                _ => {
                    m_sim[0] = m_sim[0].wrapping_add(((m_sim[0] + 128) >> 7) * 5);
                    m_sim[1] = m_sim[1].wrapping_add(((m_sim[1] + 64) >> 6) * 5);
                    m_sim[2] = m_sim[2].wrapping_add(((m_sim[2] + 32) >> 5) * 5);
                }
            }
            if h_zero {
                h_zero = false;
            } else {
                let next_nz = toks.get(idx + 1).is_some_and(|n| n.0 > 0);
                let base = if h_one { (oc - 1) << 1 } else { oc << 1 };
                let raw = base | (next_nz as u32);
                if raw < 16 {
                    for _ in 0..raw {
                        bw.put_bit(1);
                    }
                    bw.put_bit(0);
                } else {
                    for _ in 0..16 {
                        bw.put_bit(1);
                    }
                    bw.put_bit(0);
                    let r2 = raw - 16;
                    if r2 < 2 {
                        for _ in 0..r2 {
                            bw.put_bit(1);
                        }
                        bw.put_bit(0);
                    } else {
                        let cb = 32 - r2.leading_zeros();
                        for _ in 0..cb {
                            bw.put_bit(1);
                        }
                        bw.put_bit(0);
                        bw.put_bits(r2, cb - 1);
                    }
                }
                h_one = (raw & 1) != 0;
                h_zero = !h_one;
            }
            if maxcode > 0 {
                let bc = 32 - maxcode.leading_zeros();
                let ex = (1u64 << bc) - (maxcode as u64) - 1;
                if (rem as u64) < ex {
                    bw.put_bits(rem, bc - 1);
                } else {
                    let sh = rem + (ex as u32);
                    bw.put_bits(sh >> 1, bc - 1);
                    bw.put_bit(sh & 1);
                }
            }
            bw.put_bit(sign);
        }
        (bw.finish(), crc)
    }
    fn wrap_wvpk(n_frames: u32, flags: u32, crc: u32, payload: &[u8]) -> Vec<u8> {
        let ck_size = (24 + payload.len()) as u32;
        let mut out = Vec::with_capacity(8 + ck_size as usize);
        out.extend_from_slice(b"wvpk");
        out.extend_from_slice(&ck_size.to_le_bytes());
        out.extend_from_slice(&0x0410u16.to_le_bytes());
        out.push(0);
        out.push(0);
        out.extend_from_slice(&n_frames.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&n_frames.to_le_bytes());
        out.extend_from_slice(&flags.to_le_bytes());
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(payload);
        out
    }

    // 4a. 8-bit unsigned WavPack mono: match, mismatch, and absent
    let n8 = 4096usize;
    let s8: Vec<i32> = (0..n8)
        .map(|i| (40.0 * (2.0 * PI * 1000.0 * (i as f64) / 44100.0).sin()).round() as i32)
        .collect();
    let mut h8 = Md5::new();
    for &v in &s8 {
        h8.update([(v + 128) as u8]);
    }
    let md5_8: [u8; 16] = h8.finalize().into();
    let (bs8, crc8) = encode_wv_lossless_mono(&s8);
    let flags8 = 0x0000_0004 | 0x0000_0800 | 0x0000_1000 | (9 << 23);

    let mut p8_ok = Vec::new();
    push_sub(&mut p8_ok, 0x26, &md5_8);
    push_sub(&mut p8_ok, 0x05, &[0u8; 6]);
    push_sub(&mut p8_ok, 0x0A, &bs8);
    let wv8_ok = wrap_wvpk(n8 as u32, flags8, crc8, &p8_ok);
    let res8_ok = analyze_flac_bytes(&wv8_ok, "u8.wv", SpectralMode::Full, None);
    assert_eq!(res8_ok["md5"]["estado"].as_str(), Some("match"), "{res8_ok}");

    let mut bad_md5 = md5_8;
    bad_md5[0] ^= 0xFF;
    let mut p8_bad = Vec::new();
    push_sub(&mut p8_bad, 0x26, &bad_md5);
    push_sub(&mut p8_bad, 0x05, &[0u8; 6]);
    push_sub(&mut p8_bad, 0x0A, &bs8);
    let wv8_bad = wrap_wvpk(n8 as u32, flags8, crc8, &p8_bad);
    let res8_bad = analyze_flac_bytes(&wv8_bad, "u8_bad.wv", SpectralMode::Full, None);
    assert_eq!(res8_bad["md5"]["estado"].as_str(), Some("mismatch"));
    assert_eq!(
        res8_bad["error"].as_str(),
        Some("WavPack MD5 does not match the decoded audio - file corrupt or modified")
    );

    let mut p8_abs = Vec::new();
    push_sub(&mut p8_abs, 0x05, &[0u8; 6]);
    push_sub(&mut p8_abs, 0x0A, &bs8);
    let wv8_abs = wrap_wvpk(n8 as u32, flags8, crc8, &p8_abs);
    let res8_abs = analyze_flac_bytes(&wv8_abs, "u8_abs.wv", SpectralMode::Full, None);
    assert_eq!(res8_abs["md5"]["estado"].as_str(), Some("absent"));
    assert_eq!(
        res8_abs["md5"]["detalle"].as_str(),
        Some("WavPack stream has no MD5 checksum sub-block recorded")
    );

    // 4b. 32-bit float WavPack mono: exact 0.5 / -0.5 / 0.25 powers-of-two (zero dropped mantissa bits)
    let nf = 4096usize;
    let mut flt_vals = Vec::with_capacity(nf);
    let mut mantissas = Vec::with_capacity(nf);
    let mut md5_f = Md5::new();
    for i in 0..nf {
        let v: f32 = if i % 4 == 0 {
            0.5
        } else if i % 4 == 1 {
            -0.5
        } else if i % 4 == 2 {
            0.25
        } else {
            -0.25
        };
        flt_vals.push(v);
        md5_f.update(v.to_le_bytes());
        let bits = v.to_bits();
        let sign = (bits >> 31) != 0;
        let exp = ((bits >> 23) & 0xFF) as i32;
        let raw_m = ((0x80_0000u32 >> (126 - exp)) as i32) * if sign { -1 } else { 1 };
        mantissas.push(raw_m);
    }
    let md5_flt: [u8; 16] = md5_f.finalize().into();
    let (bs_f, crc_f) = encode_wv_lossless_mono(&mantissas);
    let mut pf = Vec::new();
    push_sub(&mut pf, 0x26, &md5_flt);
    push_sub(&mut pf, 0x05, &[0u8; 6]);
    push_sub(&mut pf, 0x08, &[0x04, 0, 126, 127]);
    push_sub(&mut pf, 0x0A, &bs_f);
    let flags_f = 3 | 0x0000_0004 | 0x0000_0080 | 0x0000_0800 | 0x0000_1000 | (9 << 23);
    let wv_flt = wrap_wvpk(nf as u32, flags_f, crc_f, &pf);

    let res_f = analyze_flac_bytes(&wv_flt, "float32.wv", SpectralMode::Full, None);
    assert_eq!(res_f["meta"]["format"].as_str(), Some("WavPack"), "{res_f}");
    assert_eq!(res_f["meta"]["is_float_pcm"].as_bool(), Some(true));
    assert_eq!(res_f["md5"]["estado"].as_str(), Some("match"));
    assert_eq!(res_f["bdi"]["aplica"].as_bool(), Some(false));
    assert!(res_f["notes"]
        .as_array()
        .unwrap()
        .iter()
        .any(|v| v.as_str() == Some(FLOAT_PCM_BDI_SKIPPED_NOTE)));

    let p1_dir = std::env::temp_dir().join(format!("fv_m3a_p1_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&p1_dir);
    std::fs::create_dir_all(&p1_dir).unwrap();
    let flt_path = p1_dir.join("float32.wv");
    std::fs::write(&flt_path, &wv_flt).unwrap();
    let p1 = analyze_file_phase1(&flt_path);
    assert!(p1.error.is_none());
    assert_eq!(p1.md5.unwrap().status, Md5Status::Match);
    assert!(!p1.bdi.unwrap().applies);
    let _ = std::fs::remove_dir_all(&p1_dir);
}

#[test]
fn float32_pcm_avoids_container_not_backed_and_passes_hires_album_coherence() {
    let make_clean_esp = |sr: i64, rel: f64| -> Map<String, Value> {
        let nyq = (sr as f64) / 2.0;
        let ceiling = nyq * rel;
        json!({
            "techo_hz": ceiling,
            "techo_rel_nyquist": rel,
            "clase_corte": "no_cutoff",
            "corte_artificial": false,
            "gradiente_borde_db_khz": 12.0,
            "iqr_corte_hz": 120.0,
            "ratio_huecos_mdct": 0.0,
            "mdct_lattice_snr": 0.0,
            "centroide_hz": 1200.0,
            "energia_sobre_24khz_db": -95.0,
            "energia_sobre_22khz_db": -90.0
        })
        .as_object()
        .unwrap()
        .clone()
    };

    // 1. Clean 32-bit float 44.1 kHz at 90% Nyquist (bdi.aplica = false) must NOT trigger
    //    ContainerNotBacked or SUSPICIOUS.
    let meta_f32_44k = json!({
        "sample_rate": 44100,
        "bits_per_sample": 32,
        "canales": 2,
        "format": "WAV",
        "is_float_pcm": true
    })
    .as_object()
    .unwrap()
    .clone();
    let bdi_float = json!({ "aplica": false }).as_object().unwrap().clone();
    let mut esp_f32 = make_clean_esp(44100, 0.90);
    let eval_f32 = calculate_score(&meta_f32_44k, &mut esp_f32, &bdi_float);
    assert!(
        !eval_f32
            .finding_codes
            .iter()
            .any(|c| c == FindingCode::ContainerNotBacked.as_str()),
        "32-bit float master must not trigger ContainerNotBacked: {:?}",
        eval_f32.finding_codes
    );
    assert!(
        matches!(
            eval_f32.verdict.as_str(),
            "GENUINE LOSSLESS" | "PROBABLY LOSSLESS"
        ),
        "expected GENUINE/PROBABLY LOSSLESS for clean 32-bit float, got {}",
        eval_f32.verdict.as_str()
    );
    assert!(
        eval_f32
            .notes
            .iter()
            .any(|n| n.contains("Genuine 32-bit float master") && !n.contains("active LSB lattice")),
        "expected 32-bit float note without LSB lattice claim: {:?}",
        eval_f32.notes
    );

    // 2. Integer 24-bit FLAC without active LSBs MUST keep exact prior ContainerNotBacked behavior.
    let meta_int24_44k = json!({
        "sample_rate": 44100,
        "bits_per_sample": 24,
        "canales": 2
    })
    .as_object()
    .unwrap()
    .clone();
    let bdi_int_inactive = json!({ "aplica": true, "lsbs": "inactive" })
        .as_object()
        .unwrap()
        .clone();
    let mut esp_int24 = make_clean_esp(44100, 0.90);
    let eval_int24 = calculate_score(&meta_int24_44k, &mut esp_int24, &bdi_int_inactive);
    assert!(
        eval_int24
            .finding_codes
            .iter()
            .any(|c| c == FindingCode::ContainerNotBacked.as_str()),
        "integer 24-bit FLAC without active LSBs must keep ContainerNotBacked: {:?}",
        eval_int24.finding_codes
    );
    assert_eq!(eval_int24.verdict.as_str(), "SUSPICIOUS");

    // 3. Hi-Res 96 kHz / 32-bit float album (bdi.aplica = false) passes deserves_album_coherence
    //    and allows album coherence rescue, whereas integer 96 kHz / 24-bit without active LSBs
    //    remains blocked (`deserves_album_coherence == false`).
    let build_track = |name: &str, is_float: bool, bits: i64, rel: f64, verdict: &str, score: f64, codes: Value, problems: Value| -> Value {
        let mut meta = json!({
            "sample_rate": 96000,
            "bits_per_sample": bits,
            "canales": 2,
            "duracion": 120.0
        });
        if is_float {
            meta["format"] = json!("WAV");
            meta["is_float_pcm"] = json!(true);
        }
        let bdi = if is_float {
            json!({ "aplica": false })
        } else {
            json!({ "aplica": true, "lsbs": "inactive" })
        };
        let mut esp = make_clean_esp(96000, rel);
        esp.insert("finding_codes".into(), codes);
        json!({
            "archivo": name,
            "ruta": format!("/albums/hires_float/{name}"),
            "meta": meta,
            "md5": { "estado": if is_float { "not_supported" } else { "match" } },
            "bdi": bdi,
            "esp": Value::Object(esp),
            "veredicto": verdict,
            "score": score,
            "problemas": problems,
            "notes": []
        })
    };

    let low_float = build_track(
        "01_quiet.wav",
        true,
        32,
        0.38,
        "SUSPICIOUS",
        0.55,
        json!([FindingCode::HiresNoUltrasonic.as_str()]),
        json!(["96 kHz without ultrasonic energy"]),
    );
    assert!(
        deserves_album_coherence(low_float.as_object().unwrap()),
        "96 kHz / 32-bit float track must pass deserves_album_coherence"
    );

    let low_int24 = build_track(
        "01_quiet.flac",
        false,
        24,
        0.38,
        "SUSPICIOUS",
        0.55,
        json!([FindingCode::HiresNoUltrasonic.as_str()]),
        json!(["96 kHz without ultrasonic energy"]),
    );
    assert!(
        !deserves_album_coherence(low_int24.as_object().unwrap()),
        "integer 96 kHz / 24-bit FLAC without active LSBs must stay blocked from coherence"
    );

    let mut album = vec![
        low_float,
        build_track("02_full.wav", true, 32, 0.92, "GENUINE LOSSLESS", 0.98, json!([]), json!([])),
        build_track("03_full.wav", true, 32, 0.91, "GENUINE LOSSLESS", 0.97, json!([]), json!([])),
        build_track("04_full.wav", true, 32, 0.93, "GENUINE LOSSLESS", 0.99, json!([]), json!([])),
    ];
    let rescued = apply_album_coherence(&mut album);
    assert!(rescued >= 1, "expected Hi-Res 32-bit float album coherence rescue");
    assert_eq!(album[0]["veredicto"].as_str(), Some("PROBABLY LOSSLESS"));
}

#[test]
fn rf64_with_over_4g_declared_frames_returns_truncated_immediately() {
    // Crafted 92-byte RF64 WAV declaring ds64.data_size = 0x4_0000_0000 (16 GiB)
    // and sample_count = 0x1_0000_0000 (2^32 frames, which wraps to 0 when cast
    // directly to 32-bit usize on wasm32). Must return TruncatedStream immediately.
    let mut rf64 = Vec::with_capacity(92);
    rf64.extend_from_slice(b"RF64");
    rf64.extend_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
    rf64.extend_from_slice(b"WAVE");
    // ds64 chunk (28 bytes payload)
    rf64.extend_from_slice(b"ds64");
    rf64.extend_from_slice(&28u32.to_le_bytes());
    rf64.extend_from_slice(&0x4_0000_005Cu64.to_le_bytes()); // riff_size
    rf64.extend_from_slice(&0x4_0000_0000u64.to_le_bytes()); // data_size
    rf64.extend_from_slice(&0x1_0000_0000u64.to_le_bytes()); // sample_count (2^32)
    rf64.extend_from_slice(&0u32.to_le_bytes()); // table_length
    // fmt chunk (16 bytes payload: 16-bit stereo 44.1 kHz PCM)
    rf64.extend_from_slice(b"fmt ");
    rf64.extend_from_slice(&16u32.to_le_bytes());
    rf64.extend_from_slice(&1u16.to_le_bytes()); // PCM
    rf64.extend_from_slice(&2u16.to_le_bytes()); // stereo
    rf64.extend_from_slice(&44_100u32.to_le_bytes());
    rf64.extend_from_slice(&(44_100u32 * 4).to_le_bytes());
    rf64.extend_from_slice(&4u16.to_le_bytes());
    rf64.extend_from_slice(&16u16.to_le_bytes());
    // empty data chunk with RF64 0xFFFFFFFF sentinel size
    rf64.extend_from_slice(b"data");
    rf64.extend_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
    assert_eq!(rf64.len(), 80);

    let hdr = parse_wav_header_reader(&mut Cursor::new(&rf64)).expect("parse RF64 header");
    assert_eq!(hdr.total_samples, 0x1_0000_0000u64);
    let err = stream_wav_planar_cancellable(Cursor::new(&rf64), &hdr, None, |_, _, _| {})
        .expect_err("must immediately detect truncated RF64 stream");
    assert!(
        matches!(
            err,
            FlacIoError::TruncatedStream {
                decoded: 0,
                declared: 0x1_0000_0000
            }
        ),
        "unexpected error: {err:?}"
    );
}
