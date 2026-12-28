// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 FLAC VERIFIER Contributors
//! Comprehensive pure-Rust unit, integration, and `ffmpeg` differential parity
//! tests for `wavpack_io.rs` (Milestone M2).

#![allow(clippy::needless_range_loop)]

use std::f64::consts::PI;
use std::io::{Cursor, Read, Seek, SeekFrom};
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};

use flac_verifier_core::audio_io::AudioFormat;
use flac_verifier_core::bits::Md5Accumulator;
use flac_verifier_core::flac_io::{
    parse_flac_header, stream_flac_planar_cancellable, FlacIoError, MAX_FLAC_IMAGE_BYTES,
};
use flac_verifier_core::model::{Md5Report, Md5Status};
use flac_verifier_core::wavpack_io::{
    find_wavpack_correction_path, parse_wavpack_header_bundle_reader,
    parse_wavpack_header_reader, read_wavpack_pictures_reader, read_wavpack_tags_reader,
    stream_wavpack_pair_cancellable, stream_wavpack_planar_cancellable,
    stream_wavpack_planar_with_md5, ERR_WAVPACK_HYBRID_NO_WVC,
};
use md5::{Digest, Md5};

// ─── SYNTHETIC PURE-RUST WAVPACK ENCODER HELPERS ────────────────────────────

const FLAG_MONO: u32 = 0x0000_0004;
const FLAG_HYBRID: u32 = 0x0000_0008;
const FLAG_JOINT_STEREO: u32 = 0x0000_0010;
const FLAG_FLOAT_DATA: u32 = 0x0000_0080;
const FLAG_INT32_DATA: u32 = 0x0000_0100;
const FLAG_INITIAL_BLOCK: u32 = 0x0000_0800;
const FLAG_FINAL_BLOCK: u32 = 0x0000_1000;
const SHIFT_LSB: u32 = 13;
const SRATE_LSB: u32 = 23;
const FLAG_FALSE_STEREO: u32 = 0x4000_0000;
const FLAG_DSD: u32 = 0x8000_0000;

struct WvBitWriter {
    out: Vec<u8>,
    sr: u32,
    bc: u32,
}

impl WvBitWriter {
    fn new() -> Self {
        Self {
            out: Vec::new(),
            sr: 0,
            bc: 0,
        }
    }

    fn put_bit(&mut self, bit: u32) {
        self.sr |= (bit & 1) << self.bc;
        self.bc += 1;
        if self.bc == 8 {
            self.out.push(self.sr as u8);
            self.sr = 0;
            self.bc = 0;
        }
    }

    fn put_bits(&mut self, val: u32, n: u32) {
        for i in 0..n {
            self.put_bit((val >> i) & 1);
        }
    }

    fn flush_to_u16_words(&mut self) -> Vec<u8> {
        if self.bc > 0 {
            self.out.push(self.sr as u8);
            self.sr = 0;
            self.bc = 0;
        }
        if self.out.len() % 2 == 1 {
            self.out.push(0);
        }
        self.out.clone()
    }
}

fn push_sub_block(payload: &mut Vec<u8>, func_id: u8, data: &[u8]) {
    let odd = data.len() % 2 == 1;
    let word_count = data.len().div_ceil(2);
    let mut id = func_id & 0x3F;
    if odd {
        id |= 0x40;
    }
    if word_count > 255 {
        id |= 0x80;
        payload.push(id);
        payload.push((word_count & 0xFF) as u8);
        payload.push(((word_count >> 8) & 0xFF) as u8);
        payload.push(((word_count >> 16) & 0xFF) as u8);
    } else {
        payload.push(id);
        payload.push(word_count as u8);
    }
    payload.extend_from_slice(data);
    if odd {
        payload.push(0);
    }
}

fn srate_code(sr: u32) -> u32 {
    const TABLE: [u32; 15] = [
        6000, 8000, 9600, 11025, 12000, 16000, 22050, 24000, 32000, 44100, 48000, 64000, 88200,
        96000, 192000,
    ];
    TABLE
        .iter()
        .position(|&x| x == sr)
        .map(|i| i as u32)
        .unwrap_or(15)
}

#[allow(clippy::too_many_arguments)]
fn build_wvpk_block(
    version: u16,
    total_samples: u64,
    block_index: u64,
    block_samples: u32,
    flags: u32,
    crc: u32,
    payload: &[u8],
) -> Vec<u8> {
    let ck_size = (24 + payload.len()) as u32;
    let mut out = Vec::with_capacity(8 + ck_size as usize);
    out.extend_from_slice(b"wvpk");
    out.extend_from_slice(&ck_size.to_le_bytes());
    out.extend_from_slice(&version.to_le_bytes());
    out.push(((block_index >> 32) & 0xFF) as u8);
    out.push(((total_samples >> 32) & 0xFF) as u8);
    out.extend_from_slice(&(total_samples as u32).to_le_bytes());
    out.extend_from_slice(&(block_index as u32).to_le_bytes());
    out.extend_from_slice(&block_samples.to_le_bytes());
    out.extend_from_slice(&flags.to_le_bytes());
    out.extend_from_slice(&crc.to_le_bytes());
    out.extend_from_slice(payload);
    out
}

/// Clean two-pass WavPack lossless entropy encoder (exact inverse of `decode_lossless_word`)
/// supporting arbitrary integer residuals and stereo/mono streams.
fn encode_lossless_words_pair(
    ch0: &[i32],
    ch1: Option<&[i32]>,
) -> Vec<u8> {
    let n_frames = ch0.len();
    let is_stereo = ch1.is_some();

    // Pass 1: compute `(ones_count, code, low, high, sign)` for each word.
    struct Token {
        ones_count: u32,
        rem: u32,
        maxcode: u32,
        sign: u32,
    }
    let mut tokens = Vec::with_capacity(n_frames * if is_stereo { 2 } else { 1 });
    let mut median = [[0u32; 3]; 2];

    for i in 0..n_frames {
        let nch = if is_stereo { 2 } else { 1 };
        for ch in 0..nch {
            let w = if ch == 0 { ch0[i] } else { ch1.unwrap()[i] };
            let (code, sign) = if w < 0 {
                ((!w) as u32, 1u32)
            } else {
                (w as u32, 0u32)
            };

            let m0 = (median[ch][0] >> 4) + 1;
            let m1 = (median[ch][1] >> 4) + 1;
            let m2 = (median[ch][2] >> 4) + 1;

            let (oc, low, high) = if code < m0 {
                median[ch][0] = median[ch][0].saturating_sub(((median[ch][0] + 126) >> 7) * 2);
                (0u32, 0u32, m0 - 1)
            } else if code < m0 + m1 {
                let l = m0;
                median[ch][0] = median[ch][0].wrapping_add(((median[ch][0] + 128) >> 7) * 5);
                median[ch][1] = median[ch][1].saturating_sub(((median[ch][1] + 62) >> 6) * 2);
                (1u32, l, l + m1 - 1)
            } else if code < m0 + m1 + m2 {
                let l = m0 + m1;
                median[ch][0] = median[ch][0].wrapping_add(((median[ch][0] + 128) >> 7) * 5);
                median[ch][1] = median[ch][1].wrapping_add(((median[ch][1] + 64) >> 6) * 5);
                median[ch][2] = median[ch][2].saturating_sub(((median[ch][2] + 30) >> 5) * 2);
                (2u32, l, l + m2 - 1)
            } else {
                let oc = 2 + (code - m0 - m1) / m2;
                let l = m0 + m1 + (oc - 2) * m2;
                median[ch][0] = median[ch][0].wrapping_add(((median[ch][0] + 128) >> 7) * 5);
                median[ch][1] = median[ch][1].wrapping_add(((median[ch][1] + 64) >> 6) * 5);
                median[ch][2] = median[ch][2].wrapping_add(((median[ch][2] + 32) >> 5) * 5);
                (oc, l, l + m2 - 1)
            };

            tokens.push(Token {
                ones_count: oc,
                rem: code - low,
                maxcode: high - low,
                sign,
            });
        }
    }

    // Pass 2: emit exact holding_zero/holding_one + zero-run guard bits with lookahead.
    let mut bw = WvBitWriter::new();
    let write_raw = |bw: &mut WvBitWriter, raw: u32| {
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
            let rem = raw - 16;
            if rem < 2 {
                for _ in 0..rem {
                    bw.put_bit(1);
                }
                bw.put_bit(0);
            } else {
                let cbits = 32 - rem.leading_zeros();
                for _ in 0..cbits {
                    bw.put_bit(1);
                }
                bw.put_bit(0);
                bw.put_bits(rem, cbits - 1);
            }
        }
    };

    let write_code = |bw: &mut WvBitWriter, code: u32, maxcode: u32| {
        if maxcode == 0 {
            return;
        }
        let bitcount = 32 - maxcode.leading_zeros();
        let extras = (1u64 << bitcount) - (maxcode as u64) - 1;
        if (code as u64) < extras {
            bw.put_bits(code, bitcount - 1);
        } else {
            let shifted = code + (extras as u32);
            bw.put_bits(shifted >> 1, bitcount - 1);
            bw.put_bit(shifted & 1);
        }
    };

    let mut m_sim = [[0u32; 3]; 2];
    let mut h_zero = false;
    let mut h_one = false;
    let nch = if is_stereo { 2 } else { 1 };
    for idx in 0..tokens.len() {
        let ch = idx % nch;
        let tok = &tokens[idx];
        if ch == 0
            && (m_sim[0][0] & !1) == 0
            && !h_zero
            && !h_one
            && (!is_stereo || (m_sim[1][0] & !1) == 0)
        {
            bw.put_bit(0); // zeros_acc = 0 (no zero run)
        }

        // Update simulated median identically to Pass 1.
        let m0 = (m_sim[ch][0] >> 4) + 1;
        let m1 = (m_sim[ch][1] >> 4) + 1;
        let m2 = (m_sim[ch][2] >> 4) + 1;
        let _ = (m0, m1, m2);
        match tok.ones_count {
            0 => m_sim[ch][0] = m_sim[ch][0].saturating_sub(((m_sim[ch][0] + 126) >> 7) * 2),
            1 => {
                m_sim[ch][0] = m_sim[ch][0].wrapping_add(((m_sim[ch][0] + 128) >> 7) * 5);
                m_sim[ch][1] = m_sim[ch][1].saturating_sub(((m_sim[ch][1] + 62) >> 6) * 2);
            }
            2 => {
                m_sim[ch][0] = m_sim[ch][0].wrapping_add(((m_sim[ch][0] + 128) >> 7) * 5);
                m_sim[ch][1] = m_sim[ch][1].wrapping_add(((m_sim[ch][1] + 64) >> 6) * 5);
                m_sim[ch][2] = m_sim[ch][2].saturating_sub(((m_sim[ch][2] + 30) >> 5) * 2);
            }
            _ => {
                m_sim[ch][0] = m_sim[ch][0].wrapping_add(((m_sim[ch][0] + 128) >> 7) * 5);
                m_sim[ch][1] = m_sim[ch][1].wrapping_add(((m_sim[ch][1] + 64) >> 6) * 5);
                m_sim[ch][2] = m_sim[ch][2].wrapping_add(((m_sim[ch][2] + 32) >> 5) * 5);
            }
        }

        if h_zero {
            assert_eq!(tok.ones_count, 0);
            h_zero = false;
        } else {
            let next_nz = tokens.get(idx + 1).is_some_and(|n| n.ones_count > 0);
            let base = if h_one {
                (tok.ones_count - 1) << 1
            } else {
                tok.ones_count << 1
            };
            let raw = base | (if next_nz { 1 } else { 0 });
            write_raw(&mut bw, raw);
            h_one = (raw & 1) != 0;
            h_zero = !h_one;
        }

        write_code(&mut bw, tok.rem, tok.maxcode);
        bw.put_bit(tok.sign);
    }

    bw.flush_to_u16_words()
}

#[allow(clippy::too_many_arguments)]
fn encode_synthetic_wavpack_lossless(
    sr: u32,
    channels: u32,
    bps: u32,
    samples_interleaved: &[i32],
    block_frames: usize,
    joint_stereo: bool,
    false_stereo: bool,
    md5_placement: Option<(bool, [u8; 16])>, // Some((in_block0, md5))
) -> Vec<u8> {
    let total_frames = samples_interleaved.len() / (channels as usize);
    let bytes_per_sample = bps / 8;
    let sr_idx = srate_code(sr);
    let mut out = Vec::new();
    let mut pos = 0usize;

    while pos < total_frames {
        let nf = block_frames.min(total_frames - pos);
        let mut ch_cursor = 0usize;
        while ch_cursor < channels as usize {
            let blk_ch = if false_stereo || (channels as usize - ch_cursor) == 1 {
                1
            } else {
                2
            };
            let is_init = ch_cursor == 0;
            let is_final = ch_cursor + blk_ch >= channels as usize || false_stereo;
            let mut flags = (bytes_per_sample - 1) | (sr_idx << SRATE_LSB);
            if is_init {
                flags |= FLAG_INITIAL_BLOCK;
            }
            if is_final {
                flags |= FLAG_FINAL_BLOCK;
            }
            if false_stereo {
                flags |= FLAG_FALSE_STEREO;
            } else if blk_ch == 1 {
                flags |= FLAG_MONO;
            } else if joint_stereo {
                flags |= FLAG_JOINT_STEREO;
            }

            let mut c0 = Vec::with_capacity(nf);
            let mut c1 = Vec::with_capacity(nf);
            for i in 0..nf {
                let base = (pos + i) * (channels as usize) + ch_cursor;
                c0.push(samples_interleaved[base]);
                if blk_ch == 2 {
                    c1.push(samples_interleaved[base + 1]);
                }
            }

            let mut crc: u32 = 0xFFFF_FFFF;
            for i in 0..nf {
                crc = crc.wrapping_mul(3).wrapping_add(c0[i] as u32);
                if blk_ch == 2 {
                    crc = crc.wrapping_mul(3).wrapping_add(c1[i] as u32);
                }
            }

            if blk_ch == 2 && joint_stereo {
                for i in 0..nf {
                    let l = c0[i];
                    let r = c1[i];
                    let diff = l.wrapping_sub(r);
                    c0[i] = diff;
                    c1[i] = r.wrapping_add(diff >> 1);
                }
            }

            let mut payload = Vec::new();
            if is_init && channels > 2 {
                let mask: u32 = (1u32 << channels.min(31)) - 1;
                let mut ci = vec![channels as u8];
                ci.extend_from_slice(&mask.to_le_bytes());
                push_sub_block(&mut payload, 0x0D, &ci);
            }
            if sr_idx == 15 && is_init {
                push_sub_block(&mut payload, 0x27, &sr.to_le_bytes());
            }
            if pos == 0 && is_init {
                if let Some((true, md5)) = md5_placement {
                    push_sub_block(&mut payload, 0x26, &md5);
                }
            }
            let ev_len = if blk_ch == 1 { 6 } else { 12 };
            push_sub_block(&mut payload, 0x05, &vec![0u8; ev_len]);
            let bs = encode_lossless_words_pair(&c0, (blk_ch == 2).then_some(c1.as_slice()));
            push_sub_block(&mut payload, 0x0A, &bs);

            let blk = build_wvpk_block(
                0x0410,
                total_frames as u64,
                pos as u64,
                nf as u32,
                flags,
                crc,
                &payload,
            );
            out.extend_from_slice(&blk);
            ch_cursor += if false_stereo { 2 } else { blk_ch };
        }
        pos += nf;
    }

    if let Some((false, md5)) = md5_placement {
        let mut payload = Vec::new();
        push_sub_block(&mut payload, 0x26, &md5);
        let flags = (bytes_per_sample - 1)
            | (sr_idx << SRATE_LSB)
            | FLAG_INITIAL_BLOCK
            | FLAG_FINAL_BLOCK
            | if channels == 1 { FLAG_MONO } else { 0 };
        let blk = build_wvpk_block(
            0x0410,
            total_frames as u64,
            total_frames as u64,
            0,
            flags,
            0xFFFF_FFFF,
            &payload,
        );
        out.extend_from_slice(&blk);
    }

    out
}

fn build_apev2_tag_block(text_items: &[(&str, &str)], binary_items: &[(&str, &[u8])]) -> Vec<u8> {
    let mut items_buf = Vec::new();
    for (k, v) in text_items {
        let vb = v.as_bytes();
        items_buf.extend_from_slice(&(vb.len() as u32).to_le_bytes());
        items_buf.extend_from_slice(&0u32.to_le_bytes()); // UTF-8 text
        items_buf.extend_from_slice(k.as_bytes());
        items_buf.push(0);
        items_buf.extend_from_slice(vb);
    }
    for (k, v) in binary_items {
        items_buf.extend_from_slice(&(v.len() as u32).to_le_bytes());
        items_buf.extend_from_slice(&(1u32 << 1).to_le_bytes()); // binary
        items_buf.extend_from_slice(k.as_bytes());
        items_buf.push(0);
        items_buf.extend_from_slice(v);
    }

    let item_count = (text_items.len() + binary_items.len()) as u32;
    let tag_size = (items_buf.len() + 32) as u32;
    let mut out = Vec::with_capacity(64 + items_buf.len());
    // Header (32 bytes, bit 31 set | bit 29 set = is header)
    out.extend_from_slice(b"APETAGEX");
    out.extend_from_slice(&2000u32.to_le_bytes());
    out.extend_from_slice(&tag_size.to_le_bytes());
    out.extend_from_slice(&item_count.to_le_bytes());
    out.extend_from_slice(&0xA000_0000u32.to_le_bytes());
    out.extend_from_slice(&[0u8; 8]);
    out.extend_from_slice(&items_buf);
    // Footer (32 bytes, bit 31 set, bit 29 clear)
    out.extend_from_slice(b"APETAGEX");
    out.extend_from_slice(&2000u32.to_le_bytes());
    out.extend_from_slice(&tag_size.to_le_bytes());
    out.extend_from_slice(&item_count.to_le_bytes());
    out.extend_from_slice(&0x8000_0000u32.to_le_bytes());
    out.extend_from_slice(&[0u8; 8]);
    out
}

fn build_id3v1_tag(title: &str, artist: &str, album: &str, year: &str, track: u8) -> [u8; 128] {
    let mut tag = [0u8; 128];
    tag[0..3].copy_from_slice(b"TAG");
    let copy_field = |dst: &mut [u8], s: &str| {
        let b = s.as_bytes();
        let n = b.len().min(dst.len());
        dst[..n].copy_from_slice(&b[..n]);
    };
    copy_field(&mut tag[3..33], title);
    copy_field(&mut tag[33..63], artist);
    copy_field(&mut tag[63..93], album);
    copy_field(&mut tag[93..97], year);
    tag[125] = 0;
    tag[126] = track;
    tag[127] = 255;
    tag
}

fn decode_all_planar(wv: &[u8]) -> Result<(Vec<Vec<i32>>, Option<Md5Report>), FlacIoError> {
    let hdr = parse_wavpack_header_reader(&mut Cursor::new(wv)).map_err(FlacIoError::Decode)?;
    let mut out = vec![Vec::new(); hdr.channels as usize];
    let mut md5_slot = None;
    let total = stream_wavpack_planar_with_md5(
        Cursor::new(wv),
        &hdr,
        None,
        Some(&mut md5_slot),
        |ch_slices, n, _| {
            for c in 0..ch_slices.len() {
                out[c].extend_from_slice(&ch_slices[c][..n]);
            }
        },
    )?;
    assert_eq!(out[0].len() as u64, total);
    Ok((out, md5_slot))
}

// ─── TESTS ───────────────────────────────────────────────────────────────────

#[test]
fn synthetic_lossless_modes_bit_depths_channels_and_md5() {
    let sr = 44100u32;
    let n_frames = 2048usize;

    // 1. 16-bit stereo with JOINT_STEREO and MD5 in block 0
    let mut pcm16 = Vec::with_capacity(n_frames * 2);
    for i in 0..n_frames {
        let l = ((2.0 * PI * 440.0 * (i as f64) / (sr as f64)).sin() * 14000.0) as i32;
        let r = ((2.0 * PI * 554.37 * (i as f64) / (sr as f64)).sin() * 12000.0) as i32;
        pcm16.push(l);
        pcm16.push(r);
    }
    let mut md5_acc = Md5::new();
    for &s in &pcm16 {
        md5_acc.update((s as i16).to_le_bytes());
    }
    let md5_16: [u8; 16] = md5_acc.finalize().into();

    let wv16 = encode_synthetic_wavpack_lossless(
        sr,
        2,
        16,
        &pcm16,
        512,
        true,
        false,
        Some((true, md5_16)),
    );
    let hdr16 = parse_wavpack_header_reader(&mut Cursor::new(&wv16)).unwrap();
    assert_eq!(hdr16.format, AudioFormat::WavPack);
    assert_eq!(hdr16.sample_rate, 44100);
    assert_eq!(hdr16.channels, 2);
    assert_eq!(hdr16.bits_per_sample, 16);
    assert_eq!(hdr16.md5_bytes, md5_16);
    assert!(hdr16.md5_supported);
    assert!(!hdr16.wavpack_hybrid);

    let (dec16, _) = decode_all_planar(&wv16).unwrap();
    let mut acc16 = Md5Accumulator::new(16, hdr16.md5_bytes);
    let refs16: [&[i32]; 2] = [&dec16[0], &dec16[1]];
    acc16.update_planar(&refs16, n_frames);
    assert_eq!(acc16.finalize().status, Md5Status::Match);
    for i in 0..n_frames {
        assert_eq!(dec16[0][i], pcm16[i * 2]);
        assert_eq!(dec16[1][i], pcm16[i * 2 + 1]);
    }

    // 2. 8-bit unsigned inline MD5 (match & mismatch & absent)
    let mut pcm8 = Vec::with_capacity(n_frames);
    let mut md5_u8 = Md5::new();
    for i in 0..n_frames {
        let s = ((2.0 * PI * 330.0 * (i as f64) / (sr as f64)).sin() * 110.0) as i32;
        pcm8.push(s);
        md5_u8.update([(s + 128) as u8]);
    }
    let md5_8: [u8; 16] = md5_u8.finalize().into();
    let wv8 = encode_synthetic_wavpack_lossless(
        sr,
        1,
        8,
        &pcm8,
        1024,
        false,
        false,
        Some((false, md5_8)),
    );
    let (dec8, rep8) = decode_all_planar(&wv8).unwrap();
    assert_eq!(dec8[0], pcm8);
    assert_eq!(rep8.unwrap().status, Md5Status::Match);

    let wv8_absent =
        encode_synthetic_wavpack_lossless(sr, 1, 8, &pcm8, 1024, false, false, None);
    let (_, rep8_absent) = decode_all_planar(&wv8_absent).unwrap();
    let rep8_absent = rep8_absent.unwrap();
    assert_eq!(rep8_absent.status, Md5Status::Absent);
    assert_eq!(
        rep8_absent.detail.as_deref(),
        Some("WavPack stream has no MD5 checksum sub-block recorded")
    );

    let mut wrong_md5 = md5_8;
    wrong_md5[0] ^= 0xFF;
    let wv8_bad = encode_synthetic_wavpack_lossless(
        sr,
        1,
        8,
        &pcm8,
        1024,
        false,
        false,
        Some((true, wrong_md5)),
    );
    let (_, rep8_bad) = decode_all_planar(&wv8_bad).unwrap();
    assert_eq!(rep8_bad.unwrap().status, Md5Status::Mismatch);

    // 3. 24-bit multichannel (5.1 = 6 channels) with custom sample rate (176400 Hz)
    let sr_custom = 176400u32;
    let n_mc = 320usize;
    let mut pcm51 = Vec::with_capacity(n_mc * 6);
    for i in 0..n_mc {
        for ch in 0..6i32 {
            let v = ((i as i32 * (ch + 1) * 197) % 500_000) - 250_000;
            pcm51.push(v);
        }
    }
    let wv51 = encode_synthetic_wavpack_lossless(
        sr_custom,
        6,
        24,
        &pcm51,
        160,
        true,
        false,
        None,
    );
    let hdr51 = parse_wavpack_header_reader(&mut Cursor::new(&wv51)).unwrap();
    assert_eq!(hdr51.sample_rate, 176400);
    assert_eq!(hdr51.channels, 6);
    assert_eq!(hdr51.bits_per_sample, 24);
    let (dec51, _) = decode_all_planar(&wv51).unwrap();
    for i in 0..n_mc {
        for ch in 0..6 {
            assert_eq!(dec51[ch][i], pcm51[i * 6 + ch]);
        }
    }

    // 4. FALSE_STEREO duplication
    let pcm_mono_for_fs: Vec<i32> = (0..256).map(|i| (i * 37) - 4000).collect();
    let wv_fs = encode_synthetic_wavpack_lossless(
        48000,
        2,
        16,
        &pcm_mono_for_fs
            .iter()
            .flat_map(|&s| [s, s])
            .collect::<Vec<_>>(),
        256,
        false,
        true,
        None,
    );
    let (dec_fs, _) = decode_all_planar(&wv_fs).unwrap();
    assert_eq!(dec_fs[0], pcm_mono_for_fs);
    assert_eq!(dec_fs[1], pcm_mono_for_fs);
}

#[test]
fn tail_md5_scan_discovers_checksum_beyond_256_kib_within_2_mib_window() {
    // Build a stream > 300 KiB with MD5 only in the trailing block_samples == 0 block.
    let n_frames = 120_000usize; // 24-bit stereo uncompressed entropy -> > 600 KiB
    let mut pcm = Vec::with_capacity(n_frames * 2);
    let mut md5_acc = Md5::new();
    for i in 0..n_frames {
        let l = (((i as i32).wrapping_mul(1103515245)) >> 14) & 0xFFFF;
        let r = (((i as i32).wrapping_mul(214013)) >> 14) & 0xFFFF;
        pcm.push(l);
        pcm.push(r);
        md5_acc.update(&l.to_le_bytes()[0..3]);
        md5_acc.update(&r.to_le_bytes()[0..3]);
    }
    let md5_expected: [u8; 16] = md5_acc.finalize().into();

    let mut wv = encode_synthetic_wavpack_lossless(
        44100,
        2,
        24,
        &pcm,
        20_000,
        false,
        false,
        Some((false, md5_expected)),
    );
    assert!(wv.len() > 300 * 1024, "expected > 300 KiB, got {}", wv.len());
    // Append APEv2 + ID3v1 tags after the trailing MD5 block to test exact boundary.
    wv.extend_from_slice(&build_apev2_tag_block(&[("Title", "Tail MD5 Track")], &[]));
    wv.extend_from_slice(&build_id3v1_tag("Ignored", "Ignored", "Ignored", "2026", 1));

    let hdr = parse_wavpack_header_reader(&mut Cursor::new(&wv)).unwrap();
    assert_eq!(hdr.md5_bytes, md5_expected);

    let (dec, _) = decode_all_planar(&wv).unwrap();
    let mut acc = Md5Accumulator::new(24, hdr.md5_bytes);
    let refs: [&[i32]; 2] = [&dec[0], &dec[1]];
    acc.update_planar(&refs, n_frames);
    assert_eq!(acc.finalize().status, Md5Status::Match);
}

#[test]
fn float32_and_int32_data_with_wvx_and_shift_mask() {
    // 1. Synthetic 32-bit FLOAT_DATA block with ID_FLOAT_INFO + ID_WVX_BITSTREAM + inline MD5
    let n_frames = 128usize;
    let mut floats = Vec::with_capacity(n_frames * 2);
    let mut mantissas = Vec::with_capacity(n_frames * 2);
    let mut wvx_bw = WvBitWriter::new();
    let max_exp = 126u8; // amplitude <= 0.5 -> exp <= 126

    let mut md5_f = Md5::new();
    for i in 0..n_frames {
        for ch in 0..2 {
            let phase = (i as f64) * 0.1 + (ch as f64) * 0.7;
            let raw = (phase.sin() * 0.45) as f32;
            // Quantize to exact representable bits aligned to max_exp for clean encoding:
            let bits = raw.to_bits();
            let sign = (bits >> 31) & 1;
            let exp = ((bits >> 23) & 0xFF) as u8;
            let mut full_mant = (bits & 0x7F_FFFF) | 0x80_0000;
            let val = if exp == 0 || exp > max_exp {
                0.0f32
            } else {
                let shift = (max_exp - exp) as u32;
                if shift >= 24 {
                    0.0f32
                } else {
                    let dropped = if shift > 0 {
                        full_mant & ((1u32 << shift) - 1)
                    } else {
                        0
                    };
                    full_mant >>= shift;
                    let signed_m = if sign != 0 {
                        -(full_mant as i32)
                    } else {
                        full_mant as i32
                    };
                    mantissas.push(signed_m);
                    if shift > 0 {
                        wvx_bw.put_bits(dropped, shift);
                    }
                    f32::from_bits(bits)
                }
            };
            if mantissas.len() <= i * 2 + ch {
                mantissas.push(0);
            }
            floats.push(val);
            md5_f.update(val.to_le_bytes());
        }
    }
    let md5_expected: [u8; 16] = md5_f.finalize().into();

    let mut crc = 0xFFFF_FFFFu32;
    let mut c0 = Vec::with_capacity(n_frames);
    let mut c1 = Vec::with_capacity(n_frames);
    for i in 0..n_frames {
        let a = mantissas[i * 2];
        let b = mantissas[i * 2 + 1];
        c0.push(a);
        c1.push(b);
        crc = crc.wrapping_mul(3).wrapping_add(a as u32);
        crc = crc.wrapping_mul(3).wrapping_add(b as u32);
    }

    let mut payload = Vec::new();
    push_sub_block(&mut payload, 0x26, &md5_expected);
    push_sub_block(&mut payload, 0x05, &[0u8; 12]);
    // FLOAT_SHIFT_SENT = 0x04, shift = 0, max_exp = 126, norm_exp = 127
    push_sub_block(&mut payload, 0x08, &[0x04, 0, max_exp, 127]);
    let wv_bs = encode_lossless_words_pair(&c0, Some(&c1));
    push_sub_block(&mut payload, 0x0A, &wv_bs);
    let mut wvx_bs = vec![0xFF, 0xFF, 0xFF, 0xFF];
    wvx_bs.extend_from_slice(&wvx_bw.flush_to_u16_words());
    push_sub_block(&mut payload, 0x0C, &wvx_bs);

    let flags = 3 | FLAG_FLOAT_DATA | FLAG_INITIAL_BLOCK | FLAG_FINAL_BLOCK | (10 << SRATE_LSB);
    let wv_flt = build_wvpk_block(0x0410, n_frames as u64, 0, n_frames as u32, flags, crc, &payload);

    let hdr = parse_wavpack_header_reader(&mut Cursor::new(&wv_flt)).unwrap();
    assert!(hdr.is_float_pcm);
    assert_eq!(hdr.bits_per_sample, 32);
    assert_eq!(hdr.sample_rate, 48000);

    let (dec_f, md5_rep) = decode_all_planar(&wv_flt).unwrap();
    assert_eq!(md5_rep.unwrap().status, Md5Status::Match);
    assert_eq!(dec_f[0].len(), n_frames);

    // 2. Synthetic INT32_DATA with sent_bits = 4, zeros = 4 + ID_WVX_BITSTREAM
    let n_i32 = 64usize;
    let mut i32_samples = Vec::with_capacity(n_i32);
    let mut i32_base = Vec::with_capacity(n_i32);
    let mut wvx_i32 = WvBitWriter::new();
    let mut crc_i32 = 0xFFFF_FFFFu32;
    for i in 0..n_i32 {
        let full = (((i as i32) - 32) * 0x0123_4560) & !0xF; // zeros = 4
        let extra = ((full >> 4) & 0xF) as u32;
        let base = full >> 8;
        i32_samples.push(full);
        i32_base.push(base);
        wvx_i32.put_bits(extra, 4);
        crc_i32 = crc_i32.wrapping_mul(3).wrapping_add(base as u32);
    }
    let mut p_i32 = Vec::new();
    push_sub_block(&mut p_i32, 0x05, &[0u8; 6]);
    push_sub_block(&mut p_i32, 0x09, &[4, 4, 0, 0]);
    push_sub_block(&mut p_i32, 0x0A, &encode_lossless_words_pair(&i32_base, None));
    let mut wvx_i32_bs = vec![0xFF, 0xFF, 0xFF, 0xFF];
    wvx_i32_bs.extend_from_slice(&wvx_i32.flush_to_u16_words());
    push_sub_block(&mut p_i32, 0x0C, &wvx_i32_bs);
    let wv_i32 = build_wvpk_block(
        0x0410,
        n_i32 as u64,
        0,
        n_i32 as u32,
        3 | FLAG_MONO | FLAG_INT32_DATA | FLAG_INITIAL_BLOCK | FLAG_FINAL_BLOCK | (9 << SRATE_LSB),
        crc_i32,
        &p_i32,
    );
    let (dec_i32, _) = decode_all_planar(&wv_i32).unwrap();
    assert_eq!(dec_i32[0], i32_samples);

    // 3. SHIFT_MASK (16-in-24 with shift = 8)
    let base_s: Vec<i32> = (0..32).map(|i| (i - 16) * 200).collect();
    let mut crc_sh = 0xFFFF_FFFFu32;
    for &s in &base_s {
        crc_sh = crc_sh.wrapping_mul(3).wrapping_add(s as u32);
    }
    let mut p_sh = Vec::new();
    push_sub_block(&mut p_sh, 0x05, &[0u8; 6]);
    push_sub_block(&mut p_sh, 0x0A, &encode_lossless_words_pair(&base_s, None));
    let wv_sh = build_wvpk_block(
        0x0410,
        32,
        0,
        32,
        2 | FLAG_MONO | (8 << SHIFT_LSB) | FLAG_INITIAL_BLOCK | FLAG_FINAL_BLOCK | (9 << SRATE_LSB),
        crc_sh,
        &p_sh,
    );
    let (dec_sh, _) = decode_all_planar(&wv_sh).unwrap();
    for i in 0..32 {
        assert_eq!(dec_sh[0][i], base_s[i] << 8);
    }
}

#[test]
fn apev2_tags_cover_art_oversize_skip_and_id3v1_fallback() {
    let pcm = vec![0i32; 64];
    let base_wv = encode_synthetic_wavpack_lossless(44100, 1, 16, &pcm, 64, false, false, None);

    // JPEG front cover + PNG other cover
    let mut front_val = b"Cover Art (Front).jpg\0".to_vec();
    front_val.extend_from_slice(&[0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10]);
    let mut other_val = b"back.png\0".to_vec();
    other_val.extend_from_slice(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]);

    let mut tagged = base_wv.clone();
    tagged.extend_from_slice(&build_apev2_tag_block(
        &[
            ("Title", "Wave Song"),
            ("Artist", "The Coders"),
            ("Album Artist", "Various Artists"),
            ("Album", "Lossless Anthology"),
            ("Year", "2026"),
            ("Track", "3/12"),
            ("Part", "2"),
        ],
        &[
            ("Cover Art (Other)", &other_val),
            ("Cover Art (Front)", &front_val),
        ],
    ));
    tagged.extend_from_slice(&build_id3v1_tag("Old Title", "Old Artist", "Old Album", "1999", 9));

    let bundle = parse_wavpack_header_bundle_reader(&mut Cursor::new(&tagged), true).unwrap();
    assert_eq!(bundle.tags.title, "Wave Song");
    assert_eq!(bundle.tags.artist, "The Coders");
    assert_eq!(bundle.tags.album_artist, "Various Artists");
    assert_eq!(bundle.tags.album, "Lossless Anthology");
    assert_eq!(bundle.tags.date, "2026");
    assert_eq!(bundle.tags.track_number, "3/12");
    assert_eq!(bundle.tags.disc_number, "2");
    assert_eq!(bundle.header.album_tag.as_deref(), Some("Lossless Anthology"));

    let pic = bundle.first_picture.expect("front picture");
    assert_eq!(pic.picture_type, 3);
    assert_eq!(pic.mime_type, "image/jpeg");
    assert_eq!(pic.data, &[0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10]);

    let pics = read_wavpack_pictures_reader(&mut Cursor::new(&tagged), MAX_FLAC_IMAGE_BYTES);
    assert_eq!(pics.len(), 2);
    assert_eq!(pics[0].picture_type, 3);
    assert_eq!(pics[1].picture_type, 0);
    assert_eq!(pics[1].mime_type, "image/png");

    // > max_bytes cover skip (> 25 MiB cap enforcement)
    let small_cap = read_wavpack_pictures_reader(&mut Cursor::new(&tagged), 4);
    assert!(small_cap.is_empty());

    // Oversized > 25 MiB synthetic cover skipped cleanly without failing tags
    let mut big_cover = b"huge.jpg\0".to_vec();
    big_cover.extend_from_slice(&[0xFF, 0xD8, 0xFF]);
    big_cover.resize(MAX_FLAC_IMAGE_BYTES + 128, 0xAA);
    let mut big_tagged = base_wv.clone();
    big_tagged.extend_from_slice(&build_apev2_tag_block(
        &[("Title", "Big Cover")],
        &[("Cover Art (Front)", &big_cover)],
    ));
    let big_bundle =
        parse_wavpack_header_bundle_reader(&mut Cursor::new(&big_tagged), true).unwrap();
    assert_eq!(big_bundle.tags.title, "Big Cover");
    assert!(big_bundle.first_picture.is_none());

    // ID3v1-only fallback (no APEv2)
    let mut id3_only = base_wv;
    id3_only.extend_from_slice(&build_id3v1_tag("ID3 Title", "ID3 Artist", "ID3 Album", "2024", 7));
    let id3_tags = read_wavpack_tags_reader(&mut Cursor::new(&id3_only)).unwrap();
    assert_eq!(id3_tags.title, "ID3 Title");
    assert_eq!(id3_tags.artist, "ID3 Artist");
    assert_eq!(id3_tags.album, "ID3 Album");
    assert_eq!(id3_tags.date, "2024");
    assert_eq!(id3_tags.track_number, "7");
}

#[test]
fn hybrid_without_wvc_rejected_and_paired_wv_wvc_decodes_losslessly() {
    // Build a synthetic hybrid .wv + .wvc pair with constant `error_limit = 0` vs `> 0`:
    // With `ID_HYBRID_PROFILE` bitrate_acc = 0x0300 (exp2s(0x0300) = 0? No: 0x0900 -> 256 -> error_limit=0?
    // Wait: without HYBRID_BITRATE, error_limit = exp2s(bitrate_0):
    // Let's set bitrate_0 = 0x0A00 -> exp2s(0x0A00) = 512, or bitrate_0 = 0x0900 -> 256 -> error_limit = 256;
    // Actually with `median = [0,0,0]`, if sample values are in [0, 3], high <= 3 so we can test
    // exact hybrid quantization + .wvc refinement!
    let n = 16usize;
    let true_samples = vec![
        0i32, 1, -1, 2, -2, 3, -3, 1, 0, -2, 3, -1, 2, 0, -3, 1,
    ];
    let mut crc_lossless = 0xFFFF_FFFFu32;
    for &s in &true_samples {
        crc_lossless = crc_lossless.wrapping_mul(3).wrapping_add(s as u32);
    }

    // Encode with `HYBRID_FLAG` (no HYBRID_BITRATE), bitrate_acc = 0x0A00 (error_limit = 512).
    // With error_limit = 512 and median = [0, 0, 0], `low == high` (`maxcode == 0`), wait:
    // If `median` starts at 0x0500 (exp2s = 32 -> GET_MED(0) = 3), then `ones_count = 0` gives
    // `low = 0, high = 2` (high - low = 2 <= error_limit 512!).
    // Then `wv` encodes `ones_count = 0` (`raw` unary) + `mid = (0 + 2 + 1) >> 1 = 1` + `sign`,
    // and `.wvc` encodes `read_code(wvc, 2)` for exact `[0, 1, 2]`!
    let mut wv_bw = WvBitWriter::new();
    let mut wvc_bw = WvBitWriter::new();
    // Pre-pass: use median0_init = 0x0500 -> wp_exp2s(0x0500) = 16 -> GET_MED(0) = (16 >> 4) + 1 = 2 -> [0..1]
    // Wait: let's use median0_init = 0x0600 -> wp_exp2s(0x0600) = 32 -> GET_MED(0) = (32 >> 4) + 1 = 3 -> [0..2],
    // median1_init = 0x0600 -> GET_MED(1) = 3 -> [3..5].
    let med_init = 0x0600u16;
    let mut med = [32u32, 32, 0];
    let mut h_zero = false;
    let mut h_one = false;

    struct HybTok {
        oc: u32,
        rem: u32,
        maxcode: u32,
        sign: u32,
    }
    let mut toks = Vec::new();
    for &s in &true_samples {
        let mag = s.unsigned_abs();
        let sign = if s < 0 { 1u32 } else { 0u32 };
        let m0 = (med[0] >> 4) + 1;
        let m1 = (med[1] >> 4) + 1;
        let (oc, low, high) = if mag < m0 {
            med[0] = med[0].saturating_sub(((med[0] + 126) >> 7) * 2);
            (0, 0, m0 - 1)
        } else {
            med[0] = med[0].wrapping_add(((med[0] + 128) >> 7) * 5);
            med[1] = med[1].saturating_sub(((med[1] + 62) >> 6) * 2);
            (1, m0, m0 + m1 - 1)
        };
        assert!(mag <= high);
        toks.push(HybTok {
            oc,
            rem: mag - low,
            maxcode: high - low,
            sign,
        });
    }

    let write_raw = |bw: &mut WvBitWriter, raw: u32| {
        for _ in 0..raw {
            bw.put_bit(1);
        }
        bw.put_bit(0);
    };
    let write_code = |bw: &mut WvBitWriter, code: u32, maxcode: u32| {
        if maxcode == 0 {
            return;
        }
        let bitcount = 32 - maxcode.leading_zeros();
        let extras = (1u64 << bitcount) - (maxcode as u64) - 1;
        if (code as u64) < extras {
            bw.put_bits(code, bitcount - 1);
        } else {
            let shifted = code + (extras as u32);
            bw.put_bits(shifted >> 1, bitcount - 1);
            bw.put_bit(shifted & 1);
        }
    };

    for idx in 0..toks.len() {
        let t = &toks[idx];
        if h_zero {
            assert_eq!(t.oc, 0);
            h_zero = false;
        } else {
            let next_nz = toks.get(idx + 1).is_some_and(|nt| nt.oc > 0);
            let base = if h_one { (t.oc - 1) << 1 } else { t.oc << 1 };
            let raw = base | (if next_nz { 1 } else { 0 });
            write_raw(&mut wv_bw, raw);
            h_one = (raw & 1) != 0;
            h_zero = !h_one;
        }
        // error_limit = 512 >= maxcode, so `mid` is always > 0 -> sign goes to wv_bw,
        // and `rem` in [0..maxcode] goes to wvc_bw!
        wv_bw.put_bit(t.sign);
        write_code(&mut wvc_bw, t.rem, t.maxcode);
    }

    let mut ev = Vec::new();
    ev.extend_from_slice(&med_init.to_le_bytes());
    ev.extend_from_slice(&med_init.to_le_bytes());
    ev.extend_from_slice(&0u16.to_le_bytes());

    let mut wv_payload = Vec::new();
    push_sub_block(&mut wv_payload, 0x05, &ev);
    push_sub_block(&mut wv_payload, 0x06, &0x0A00u16.to_le_bytes());
    push_sub_block(&mut wv_payload, 0x0A, &wv_bw.flush_to_u16_words());

    let mut wvc_payload = Vec::new();
    push_sub_block(&mut wvc_payload, 0x0B, &wvc_bw.flush_to_u16_words());

    let flags = 1 | FLAG_MONO | FLAG_HYBRID | FLAG_INITIAL_BLOCK | FLAG_FINAL_BLOCK | (9 << SRATE_LSB);
    let wv_bytes = build_wvpk_block(0x0410, n as u64, 0, n as u32, flags, 0x1234_5678, &wv_payload);
    let wvc_bytes = build_wvpk_block(0x0410, n as u64, 0, n as u32, flags, crc_lossless, &wvc_payload);

    let hdr = parse_wavpack_header_reader(&mut Cursor::new(&wv_bytes)).unwrap();
    assert!(hdr.wavpack_hybrid);

    // 1. Standalone hybrid .wv without .wvc must return ERR_WAVPACK_HYBRID_NO_WVC.
    let err = stream_wavpack_planar_cancellable(Cursor::new(&wv_bytes), &hdr, None, |_, _, _| {})
        .unwrap_err();
    assert_eq!(err.to_string(), format!("FLAC decode error: {ERR_WAVPACK_HYBRID_NO_WVC}"));

    // 2. Paired .wv + .wvc in-memory decodes exact lossless samples and checks .wvc CRC.
    let mut out = Vec::new();
    let total = stream_wavpack_pair_cancellable(
        Cursor::new(&wv_bytes),
        Some(Cursor::new(&wvc_bytes)),
        &hdr,
        None,
        None,
        |ch, nf, _| out.extend_from_slice(&ch[0][..nf]),
    )
    .unwrap();
    assert_eq!(total, n as u64);
    assert_eq!(out, true_samples);

    // 3. Disk companion `.wvc` resolution via `find_wavpack_correction_path` & `stream_wavpack_planar_with_md5`.
    let dir = std::env::temp_dir().join("fv_wv_hybrid_test");
    let _ = std::fs::create_dir_all(&dir);
    let wv_path = dir.join("track.wv");
    let wvc_path = dir.join("track.wvc");
    std::fs::write(&wv_path, &wv_bytes).unwrap();
    std::fs::write(&wvc_path, &wvc_bytes).unwrap();

    let found_wvc = find_wavpack_correction_path(&wv_path).expect("find .wvc");
    assert_eq!(found_wvc, wvc_path);
    let mut hdr_disk = hdr.clone();
    hdr_disk.wvc_path = Some(found_wvc);
    let mut disk_out = Vec::new();
    stream_wavpack_planar_with_md5(
        std::fs::File::open(&wv_path).unwrap(),
        &hdr_disk,
        None,
        None,
        |ch, nf, _| disk_out.extend_from_slice(&ch[0][..nf]),
    )
    .unwrap();
    assert_eq!(disk_out, true_samples);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn dsd_crc_mismatch_truncated_and_cancel_errors() {
    // 1. DSD rejection
    let dsd_blk = build_wvpk_block(
        0x0410,
        100,
        0,
        100,
        FLAG_DSD | FLAG_INITIAL_BLOCK | FLAG_FINAL_BLOCK | (10 << SRATE_LSB),
        0,
        &[],
    );
    let err_dsd = parse_wavpack_header_reader(&mut Cursor::new(&dsd_blk)).unwrap_err();
    assert_eq!(err_dsd, "WavPack DSD streams are not supported (PCM only)");

    // 2. Block CRC mismatch
    let pcm = vec![10i32, -20, 30, -40];
    let mut wv = encode_synthetic_wavpack_lossless(44100, 1, 16, &pcm, 4, false, false, None);
    wv[28] ^= 0x01; // flip CRC LSB
    let err_crc = decode_all_planar(&wv).unwrap_err();
    assert!(
        matches!(err_crc, FlacIoError::Decode(ref m) if m == "WavPack block CRC mismatch"),
        "got {err_crc:?}"
    );

    // 3. Truncated stream -> FlacIoError::TruncatedStream
    let long_pcm = vec![5i32; 512];
    let full = encode_synthetic_wavpack_lossless(44100, 1, 16, &long_pcm, 256, false, false, None);
    let trunc = &full[..full.len() - 10];
    let err_trunc = decode_all_planar(trunc).unwrap_err();
    assert!(
        matches!(
            err_trunc,
            FlacIoError::TruncatedStream {
                decoded: 256,
                declared: 512
            }
        ),
        "got {err_trunc:?}"
    );

    // 4. Cancellation
    let hdr = parse_wavpack_header_reader(&mut Cursor::new(&full)).unwrap();
    let cancel = AtomicBool::new(true);
    let err_cancel = stream_wavpack_planar_cancellable(
        Cursor::new(&full),
        &hdr,
        Some(&cancel),
        |_, _, _| {},
    )
    .unwrap_err();
    assert!(matches!(err_cancel, FlacIoError::Cancelled));
    cancel.store(false, Ordering::Relaxed);
}

// ─── FFMPEG DIFFERENTIAL PARITY TESTS ───────────────────────────────────────

fn ffmpeg_available() -> bool {
    Command::new("ffmpeg")
        .arg("-version")
        .output()
        .is_ok_and(|o| o.status.success())
}

fn read_wav_pcm_bytes(wav: &[u8]) -> Vec<u8> {
    let mut pos = 12usize;
    while pos + 8 <= wav.len() {
        let id = &wav[pos..pos + 4];
        let sz = u32::from_le_bytes([wav[pos + 4], wav[pos + 5], wav[pos + 6], wav[pos + 7]])
            as usize;
        pos += 8;
        if id == b"data" {
            let end = pos.saturating_add(sz).min(wav.len());
            return wav[pos..end].to_vec();
        }
        pos += sz + (sz & 1);
    }
    panic!("missing data chunk in ffmpeg wav");
}

fn inject_trailing_md5_block(wv_path: &PathBuf, md5: [u8; 16]) -> Vec<u8> {
    let orig = std::fs::read(wv_path).unwrap();
    let mut cur = Cursor::new(&orig);
    // Find end of wvpk blocks before APETAGEX.
    let mut pos = 0usize;
    let mut last_flags = 0u32;
    let mut total_samples = 0u64;
    while pos + 32 <= orig.len() && &orig[pos..pos + 4] == b"wvpk" {
        let ck = u32::from_le_bytes([orig[pos + 4], orig[pos + 5], orig[pos + 6], orig[pos + 7]])
            as usize;
        last_flags = u32::from_le_bytes([
            orig[pos + 24],
            orig[pos + 25],
            orig[pos + 26],
            orig[pos + 27],
        ]);
        let ts_hi = orig[pos + 11] as u64;
        let ts_lo = u32::from_le_bytes([
            orig[pos + 12],
            orig[pos + 13],
            orig[pos + 14],
            orig[pos + 15],
        ]) as u64;
        total_samples = (ts_hi << 32) | ts_lo;
        pos += 8 + ck;
    }
    let _ = cur.seek(SeekFrom::Start(0));
    let _ = cur.read(&mut []);

    let mut payload = Vec::new();
    push_sub_block(&mut payload, 0x26, &md5);
    let md5_blk = build_wvpk_block(
        0x0410,
        total_samples,
        total_samples,
        0,
        last_flags | FLAG_INITIAL_BLOCK | FLAG_FINAL_BLOCK,
        0xFFFF_FFFF,
        &payload,
    );
    let mut out = Vec::with_capacity(orig.len() + md5_blk.len());
    out.extend_from_slice(&orig[..pos]);
    out.extend_from_slice(&md5_blk);
    out.extend_from_slice(&orig[pos..]);
    out
}

#[test]
fn ffmpeg_wavpack_differential_parity_all_modes_and_depths() {
    if !ffmpeg_available() {
        eprintln!("skipping ffmpeg WavPack parity tests (ffmpeg not on PATH)");
        return;
    }

    let tmp = std::env::temp_dir().join("fv_wv_ffmpeg_parity");
    let _ = std::fs::create_dir_all(&tmp);

    // 1. Compression levels 0 (fast), 2 (normal), 4 (high), 8 (very high) on 16-bit stereo
    for lvl in [0u32, 2, 4, 8] {
        let wv = tmp.join(format!("lvl_{lvl}.wv"));
        let wav = tmp.join(format!("lvl_{lvl}.wav"));
        let st1 = Command::new("ffmpeg")
            .args([
                "-v", "error", "-y", "-f", "lavfi",
                "-i", "aevalsrc=0.4*sin(2*PI*440*t)+0.2*cos(2*PI*1100*t)|0.3*sin(2*PI*554*t):s=44100:d=0.15",
                "-sample_fmt", "s16p", "-c:a", "wavpack",
                "-compression_level", &lvl.to_string(),
            ])
            .arg(&wv)
            .status()
            .unwrap();
        assert!(st1.success(), "ffmpeg encode lvl {lvl}");

        let st2 = Command::new("ffmpeg")
            .args(["-v", "error", "-y", "-i"])
            .arg(&wv)
            .args(["-c:a", "pcm_s16le"])
            .arg(&wav)
            .status()
            .unwrap();
        assert!(st2.success(), "ffmpeg decode lvl {lvl}");

        let wv_bytes = std::fs::read(&wv).unwrap();
        let ref_pcm = read_wav_pcm_bytes(&std::fs::read(&wav).unwrap());
        let (dec, _) = decode_all_planar(&wv_bytes).unwrap();
        assert_eq!(dec.len(), 2);
        let n_frames = dec[0].len();
        assert_eq!(ref_pcm.len(), n_frames * 4);
        for i in 0..n_frames {
            let exp_l = i16::from_le_bytes([ref_pcm[i * 4], ref_pcm[i * 4 + 1]]) as i32;
            let exp_r = i16::from_le_bytes([ref_pcm[i * 4 + 2], ref_pcm[i * 4 + 3]]) as i32;
            assert_eq!(dec[0][i], exp_l, "lvl {lvl} frame {i} ch0");
            assert_eq!(dec[1][i], exp_r, "lvl {lvl} frame {i} ch1");
        }
    }

    // 2. Sample formats & channel layouts: u8p stereo, s32p stereo, fltp stereo, s16p mono, s16p 5.1
    struct Case {
        name: &'static str,
        in_expr: &'static str,
        ac: &'static str,
        sfmt: &'static str,
        wav_codec: &'static str,
        bps: u32,
        is_float: bool,
    }
    let cases = [
        Case {
            name: "u8_stereo",
            in_expr: "aevalsrc=0.4*sin(2*PI*440*t)|0.3*cos(2*PI*660*t):s=44100:d=0.1",
            ac: "2",
            sfmt: "u8p",
            wav_codec: "pcm_u8",
            bps: 8,
            is_float: false,
        },
        Case {
            name: "s32_stereo",
            in_expr: "aevalsrc=0.6*sin(2*PI*440*t)|0.5*cos(2*PI*660*t):s=48000:d=0.1",
            ac: "2",
            sfmt: "s32p",
            wav_codec: "pcm_s32le",
            bps: 32,
            is_float: false,
        },
        Case {
            name: "flt_stereo",
            in_expr: "aevalsrc=0.45*sin(2*PI*440*t)+0.05*cos(2*PI*3000*t)|0.35*cos(2*PI*550*t):s=48000:d=0.1",
            ac: "2",
            sfmt: "fltp",
            wav_codec: "pcm_f32le",
            bps: 32,
            is_float: true,
        },
        Case {
            name: "flt_with_zeros",
            in_expr: "aevalsrc=if(lt(t\\,0.03)\\,0\\,0.25*sin(2*PI*440*t))|if(lt(t\\,0.05)\\,0\\,0.2*cos(2*PI*550*t)):s=44100:d=0.1",
            ac: "2",
            sfmt: "fltp",
            wav_codec: "pcm_f32le",
            bps: 32,
            is_float: true,
        },
        Case {
            name: "s16_mono",
            in_expr: "aevalsrc=0.5*sin(2*PI*440*t):s=44100:d=0.1",
            ac: "1",
            sfmt: "s16p",
            wav_codec: "pcm_s16le",
            bps: 16,
            is_float: false,
        },
        Case {
            name: "s16_51",
            in_expr: "sine=frequency=440:duration=0.1:sample_rate=44100",
            ac: "6",
            sfmt: "s16p",
            wav_codec: "pcm_s16le",
            bps: 16,
            is_float: false,
        },
    ];

    for c in cases {
        let wv = tmp.join(format!("{}.wv", c.name));
        let wav = tmp.join(format!("{}.wav", c.name));
        let st1 = Command::new("ffmpeg")
            .args([
                "-v", "error", "-y", "-f", "lavfi", "-i", c.in_expr,
                "-ac", c.ac, "-sample_fmt", c.sfmt, "-c:a", "wavpack",
                "-compression_level", "4",
            ])
            .arg(&wv)
            .status()
            .unwrap();
        assert!(st1.success(), "ffmpeg encode {}", c.name);

        let st2 = Command::new("ffmpeg")
            .args(["-v", "error", "-y", "-i"])
            .arg(&wv)
            .args(["-c:a", c.wav_codec])
            .arg(&wav)
            .status()
            .unwrap();
        assert!(st2.success(), "ffmpeg decode {}", c.name);

        let ref_pcm = read_wav_pcm_bytes(&std::fs::read(&wav).unwrap());
        let ref_md5: [u8; 16] = Md5::digest(&ref_pcm).into();
        let wv_with_md5 = inject_trailing_md5_block(&wv, ref_md5);

        let hdr = parse_wavpack_header_reader(&mut Cursor::new(&wv_with_md5)).unwrap();
        assert_eq!(hdr.bits_per_sample, c.bps, "{}", c.name);
        assert_eq!(hdr.is_float_pcm, c.is_float, "{}", c.name);
        assert_eq!(hdr.md5_bytes, ref_md5, "{}", c.name);

        let (dec, inline_md5) = decode_all_planar(&wv_with_md5).unwrap();
        let n_ch = dec.len();
        let n_frames = dec[0].len();
        let bytes_per_sample = (c.bps / 8) as usize;
        assert_eq!(ref_pcm.len(), n_frames * n_ch * bytes_per_sample, "{}", c.name);

        if c.is_float || c.bps == 8 {
            assert_eq!(inline_md5.unwrap().status, Md5Status::Match, "{} inline MD5", c.name);
        } else {
            let mut acc = Md5Accumulator::new(c.bps, hdr.md5_bytes);
            let refs: Vec<&[i32]> = dec.iter().map(|v| v.as_slice()).collect();
            acc.update_planar(&refs, n_frames);
            assert_eq!(acc.finalize().status, Md5Status::Match, "{} MD5", c.name);
        }

        for i in 0..n_frames {
            for ch in 0..n_ch {
                let off = (i * n_ch + ch) * bytes_per_sample;
                match (c.is_float, c.bps) {
                    (false, 8) => {
                        let exp = (ref_pcm[off] as i32) - 128;
                        assert_eq!(dec[ch][i], exp, "{} f{i} c{ch}", c.name);
                    }
                    (false, 16) => {
                        let exp = i16::from_le_bytes([ref_pcm[off], ref_pcm[off + 1]]) as i32;
                        assert_eq!(dec[ch][i], exp, "{} f{i} c{ch}", c.name);
                    }
                    (false, 32) => {
                        let exp = i32::from_le_bytes([
                            ref_pcm[off],
                            ref_pcm[off + 1],
                            ref_pcm[off + 2],
                            ref_pcm[off + 3],
                        ]);
                        assert_eq!(dec[ch][i], exp, "{} f{i} c{ch}", c.name);
                    }
                    (true, 32) => {
                        let f = f32::from_le_bytes([
                            ref_pcm[off],
                            ref_pcm[off + 1],
                            ref_pcm[off + 2],
                            ref_pcm[off + 3],
                        ]);
                        let exp = ((f.clamp(-1.0, 1.0) as f64) * 2_147_483_648.0).round_ties_even()
                            as i32;
                        assert_eq!(dec[ch][i], exp, "{} f{i} c{ch}", c.name);
                    }
                    _ => unreachable!(),
                }
            }
        }
    }

    // 3. Quantized float32 (`float_shift > 0`) and 24-bit WAV -> WavPack
    {
        let s16_wav = tmp.join("q16.wav");
        let f32_wav = tmp.join("qf32.wav");
        let qf_wv = tmp.join("qf32.wv");
        let qf_dec_wav = tmp.join("qf32_dec.wav");
        assert!(Command::new("ffmpeg")
            .args([
                "-v", "error", "-y", "-f", "lavfi",
                "-i", "sine=frequency=440:duration=0.05:sample_rate=44100",
                "-ac", "2", "-c:a", "pcm_s16le",
            ])
            .arg(&s16_wav)
            .status()
            .unwrap()
            .success());
        assert!(Command::new("ffmpeg")
            .args(["-v", "error", "-y", "-i"])
            .arg(&s16_wav)
            .args(["-c:a", "pcm_f32le"])
            .arg(&f32_wav)
            .status()
            .unwrap()
            .success());
        assert!(Command::new("ffmpeg")
            .args(["-v", "error", "-y", "-i"])
            .arg(&f32_wav)
            .args(["-c:a", "wavpack"])
            .arg(&qf_wv)
            .status()
            .unwrap()
            .success());
        assert!(Command::new("ffmpeg")
            .args(["-v", "error", "-y", "-i"])
            .arg(&qf_wv)
            .args(["-c:a", "pcm_f32le"])
            .arg(&qf_dec_wav)
            .status()
            .unwrap()
            .success());

        let ref_pcm = read_wav_pcm_bytes(&std::fs::read(&qf_dec_wav).unwrap());
        let ref_md5: [u8; 16] = Md5::digest(&ref_pcm).into();
        let wv_with_md5 = inject_trailing_md5_block(&qf_wv, ref_md5);
        let (dec, inline_md5) = decode_all_planar(&wv_with_md5).unwrap();
        assert_eq!(inline_md5.unwrap().status, Md5Status::Match);
        assert_eq!(dec[0].len() * 8, ref_pcm.len());
    }

    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn headerless_apev2_apev1_and_unary_escape_and_adversarial_float_shifts() {
    // 1. Unary escape (`ones_count >= 16`) with large residual impulses
    let pcm_impulse = vec![0i32, 30000, -30000, 12345, -12345, 0, 500, -500];
    let wv_imp =
        encode_synthetic_wavpack_lossless(44100, 1, 16, &pcm_impulse, 8, false, false, None);
    let (dec_imp, _) = decode_all_planar(&wv_imp).unwrap();
    assert_eq!(dec_imp[0], pcm_impulse);

    // 2. Headerless APEv2 (`flags = 0`) and APEv1 (`version = 1000`, `flags = 0`)
    // Previously `read_next_wvpk_block` ignored `header.audio_data_bytes` and read into raw
    // APE item bytes (which do not start with `APETAGEX`), causing `invalid block signature`.
    let base_wv = encode_synthetic_wavpack_lossless(
        44100,
        2,
        16,
        &[100, -100, 200, -200, 300, -300, 400, -400],
        4,
        false,
        false,
        None,
    );
    for (version, title) in [(2000u32, "Headerless APEv2"), (1000u32, "APEv1 Track")] {
        let mut items_buf = Vec::new();
        let val = title.as_bytes();
        items_buf.extend_from_slice(&(val.len() as u32).to_le_bytes());
        items_buf.extend_from_slice(&0u32.to_le_bytes());
        items_buf.extend_from_slice(b"Title\0");
        items_buf.extend_from_slice(val);

        let tag_size = (items_buf.len() + 32) as u32;
        let mut tagged = base_wv.clone();
        tagged.extend_from_slice(&items_buf);
        // Footer only (flags = 0 -> no APE header before items!)
        tagged.extend_from_slice(b"APETAGEX");
        tagged.extend_from_slice(&version.to_le_bytes());
        tagged.extend_from_slice(&tag_size.to_le_bytes());
        tagged.extend_from_slice(&1u32.to_le_bytes());
        tagged.extend_from_slice(&0u32.to_le_bytes());
        tagged.extend_from_slice(&[0u8; 8]);

        let bundle = parse_wavpack_header_bundle_reader(&mut Cursor::new(&tagged), false).unwrap();
        assert_eq!(bundle.tags.title, title);
        assert_eq!(bundle.header.audio_data_bytes, base_wv.len() as u64);

        let (dec, _) = decode_all_planar(&tagged).unwrap();
        assert_eq!(dec[0], vec![100, 200, 300, 400]);
        assert_eq!(dec[1], vec![-100, -200, -300, -400]);
    }

    // 3. Adversarial crafted FLOAT_INFO with shift >= 32 and high max_exp (`shift_count >= 32`)
    let mant = vec![1i32, -1, 0, 2];
    let mut crc_f = 0xFFFF_FFFFu32;
    for &m in &mant {
        crc_f = crc_f.wrapping_mul(3).wrapping_add(m as u32);
    }
    let mut p_adv = Vec::new();
    push_sub_block(&mut p_adv, 0x05, &[0u8; 6]);
    // FLOAT_SHIFT_SAME (0x02), shift = 40 (>= 32!), max_exp = 250 (`shift_count` up to 23..40)
    push_sub_block(&mut p_adv, 0x08, &[0x02, 40, 250, 127]);
    push_sub_block(&mut p_adv, 0x0A, &encode_lossless_words_pair(&mant, None));
    let wv_adv = build_wvpk_block(
        0x0410,
        4,
        0,
        4,
        3 | FLAG_MONO | FLAG_FLOAT_DATA | FLAG_INITIAL_BLOCK | FLAG_FINAL_BLOCK | (9 << SRATE_LSB),
        crc_f,
        &p_adv,
    );
    let (dec_adv, _) = decode_all_planar(&wv_adv).unwrap();
    assert_eq!(dec_adv[0].len(), 4);
}

#[test]
fn ffmpeg_real_audio_samples_parity_across_modes_and_24bit() {
    if !ffmpeg_available() {
        eprintln!("skipping ffmpeg real-audio WavPack parity tests (ffmpeg not on PATH)");
        return;
    }

    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .expect("workspace root")
        .to_path_buf();
    let samples_dir = repo_root.join("web").join("samples");
    let flac_files = [
        samples_dir.join("demo_lossless_reference.flac"),
        samples_dir.join("demo_mp3_320_transcode.flac"),
    ];
    for f in &flac_files {
        assert!(f.is_file(), "missing real sample {}", f.display());
    }

    let tmp = std::env::temp_dir().join("fv_wv_real_audio_parity");
    let _ = std::fs::create_dir_all(&tmp);

    for flac_path in &flac_files {
        let flac_hdr = parse_flac_header(flac_path).unwrap();
        let mut flac_pcm = vec![Vec::<i32>::new(); flac_hdr.channels as usize];
        let flac_file = std::fs::File::open(flac_path).unwrap();
        let total = stream_flac_planar_cancellable(flac_file, &flac_hdr, None, |ch, nf, _| {
            for c in 0..ch.len() {
                flac_pcm[c].extend_from_slice(&ch[c][..nf]);
            }
        })
        .unwrap();
        assert_eq!(total, flac_hdr.total_samples);

        let stem = flac_path.file_stem().unwrap().to_string_lossy();
        for &(lvl, js) in &[
            (0u32, "true"),
            (2u32, "false"),
            (4u32, "true"),
            (8u32, "true"),
        ] {
            let wv_path = tmp.join(format!("{stem}_l{lvl}_js{js}.wv"));
            let st = Command::new("ffmpeg")
                .args(["-v", "error", "-y", "-i"])
                .arg(flac_path)
                .args([
                    "-c:a",
                    "wavpack",
                    "-compression_level",
                    &lvl.to_string(),
                    "-joint_stereo",
                    js,
                ])
                .arg(&wv_path)
                .status()
                .unwrap();
            assert!(st.success(), "ffmpeg encode {stem} lvl {lvl} js {js}");

            let wv_bytes = std::fs::read(&wv_path).unwrap();
            let wv_hdr = parse_wavpack_header_reader(&mut Cursor::new(&wv_bytes)).unwrap();
            assert_eq!(wv_hdr.sample_rate, flac_hdr.sample_rate);
            assert_eq!(wv_hdr.channels, flac_hdr.channels);
            assert_eq!(wv_hdr.bits_per_sample, flac_hdr.bits_per_sample);

            let (wv_pcm, _) = decode_all_planar(&wv_bytes).unwrap();
            assert_eq!(wv_pcm.len(), flac_pcm.len(), "{stem} l{lvl} js{js}");
            assert_eq!(wv_pcm[0].len(), flac_pcm[0].len(), "{stem} l{lvl} js{js}");
            for c in 0..flac_pcm.len() {
                assert_eq!(
                    wv_pcm[c], flac_pcm[c],
                    "bit-exact PCM mismatch for {stem} lvl={lvl} js={js} ch={c}"
                );
            }
        }
    }

    // Check 24-bit WAV -> ffmpeg WavPack encoding flags and sample parity.
    let ref_flac = &flac_files[0];
    let wav24 = tmp.join("ref_24.wav");
    let wv24 = tmp.join("ref_24.wv");
    let dec24 = tmp.join("ref_24_dec.wav");
    assert!(Command::new("ffmpeg")
        .args(["-v", "error", "-y", "-i"])
        .arg(ref_flac)
        .args(["-c:a", "pcm_s24le"])
        .arg(&wav24)
        .status()
        .unwrap()
        .success());
    assert!(Command::new("ffmpeg")
        .args(["-v", "error", "-y", "-i"])
        .arg(&wav24)
        .args(["-c:a", "wavpack", "-compression_level", "4"])
        .arg(&wv24)
        .status()
        .unwrap()
        .success());
    assert!(Command::new("ffmpeg")
        .args(["-v", "error", "-y", "-i"])
        .arg(&wv24)
        .args(["-c:a", "pcm_s32le"])
        .arg(&dec24)
        .status()
        .unwrap()
        .success());

    let wv24_bytes = std::fs::read(&wv24).unwrap();
    let hdr24 = parse_wavpack_header_reader(&mut Cursor::new(&wv24_bytes)).unwrap();
    // ffmpeg promotes 24-bit input via s32p (`bytes_stored = 4`, `INT32_DATA` with `zeros = 8`).
    assert_eq!(hdr24.bits_per_sample, 32);
    let (wv24_pcm, _) = decode_all_planar(&wv24_bytes).unwrap();
    let ref_s32 = read_wav_pcm_bytes(&std::fs::read(&dec24).unwrap());
    assert_eq!(ref_s32.len(), wv24_pcm[0].len() * 8);
    for i in 0..wv24_pcm[0].len() {
        let exp_l = i32::from_le_bytes(ref_s32[i * 8..i * 8 + 4].try_into().unwrap());
        let exp_r = i32::from_le_bytes(ref_s32[i * 8 + 4..i * 8 + 8].try_into().unwrap());
        assert_eq!(wv24_pcm[0][i], exp_l, "24-bit ffmpeg s32p L frame {i}");
        assert_eq!(wv24_pcm[1][i], exp_r, "24-bit ffmpeg s32p R frame {i}");
    }

    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn wavpack_rejects_excessive_sample_rate_and_oversized_multichannel_allocations() {
    // 1. Custom ID_SAMPLE_RATE = 2_000_000 Hz (> MAX_SAMPLE_RATE = 1_536_000) must fail cleanly.
    let pcm = vec![0i32; 64];
    let wv_bad_sr =
        encode_synthetic_wavpack_lossless(2_000_000, 1, 16, &pcm, 64, false, false, None);
    let err = parse_wavpack_header_reader(&mut Cursor::new(&wv_bad_sr))
        .expect_err("WavPack sample_rate > 1_536_000 must be rejected");
    assert!(
        err.contains("unsupported sample rate 2000000"),
        "unexpected error: {err}"
    );

    // 2. Multichannel stream declaring > 32 channels (64ch) falls back / fails safely without
    //    allowing > MAX_CHANNELS allocations; and a 32-channel block declaring 524,288 frames
    //    (32 * 524,288 = 16,777,216 > MAX_GROUP_SAMPLES_TOTAL = 8,388,608) is rejected cleanly.
    let mut payload = Vec::new();
    // ID_CHANNEL_INFO = 0x0D, 32 channels
    payload.extend_from_slice(&[0x0D, 1, 32, 0]);
    let flags: u32 = 1 | 0x0000_0004 | 0x0000_0800 | (9 << 23); // 16-bit, mono blk, initial, 44.1 kHz
    let block_samples = 524_288u32;
    let ck_size = (24 + payload.len()) as u32;
    let mut hdr_blk = Vec::with_capacity(32 + payload.len());
    hdr_blk.extend_from_slice(b"wvpk");
    hdr_blk.extend_from_slice(&ck_size.to_le_bytes());
    hdr_blk.extend_from_slice(&0x0410u16.to_le_bytes());
    hdr_blk.extend_from_slice(&[0u8; 2]);
    hdr_blk.extend_from_slice(&block_samples.to_le_bytes());
    hdr_blk.extend_from_slice(&0u32.to_le_bytes());
    hdr_blk.extend_from_slice(&block_samples.to_le_bytes());
    hdr_blk.extend_from_slice(&flags.to_le_bytes());
    hdr_blk.extend_from_slice(&0u32.to_le_bytes());
    hdr_blk.extend_from_slice(&payload);

    let parsed = parse_wavpack_header_reader(&mut Cursor::new(&hdr_blk)).unwrap();
    assert_eq!(parsed.channels, 32);
    let stream_err =
        stream_wavpack_planar_with_md5(Cursor::new(&hdr_blk), &parsed, None, None, |_, _, _| {})
            .expect_err("32ch x 524,288 frames must exceed MAX_GROUP_SAMPLES_TOTAL");
    assert!(
        stream_err.to_string().contains("exceeds limit"),
        "unexpected error: {stream_err:?}"
    );
}
