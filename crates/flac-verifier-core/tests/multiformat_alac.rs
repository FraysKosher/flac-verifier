// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 FLAC VERIFIER Contributors
//! Standalone pure-Rust tests for Milestone M1 (`alac_io.rs`):
//! bounded ISO-BMFF probing, AAC/non-ALAC rejection, deterministic multi-track
//! selection, `ilst`/`covr` metadata extraction, adversarial bounds checks,
//! streaming cancellation/truncation, non-`faststart` (`moov` after `mdat`),
//! and bit-exact 16/24/32-bit mono/stereo/multichannel PCM parity.

use std::f64::consts::PI;
use std::io::{Cursor, Seek, SeekFrom, Write};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};

use flac_verifier_core::alac_io::{
    is_lossless_m4a_path, parse_alac_header_bundle_reader, parse_alac_header_reader,
    probe_m4a_codec_reader, read_alac_pictures_reader, stream_alac_planar_cancellable, M4aCodec,
    ERR_AAC_IN_M4A,
};
use flac_verifier_core::audio_io::{parse_audio_header_reader, stream_audio_planar_cancellable, AudioFormat, PcmStreamLayout};
use flac_verifier_core::flac_io::{FlacIoError, MAX_FLAC_IMAGE_BYTES};

// ─── PURE-RUST ISO-BMFF + UNCOMPRESSED ALAC BUILDER ──────────────────────────

struct MsbBitWriter {
    bytes: Vec<u8>,
    cur: u8,
    bits_used: u8,
}

impl MsbBitWriter {
    fn new() -> Self {
        Self {
            bytes: Vec::new(),
            cur: 0,
            bits_used: 0,
        }
    }

    fn write_bits(&mut self, val: u64, n: u32) {
        for shift in (0..n).rev() {
            let bit = ((val >> shift) & 1) as u8;
            self.cur = (self.cur << 1) | bit;
            self.bits_used += 1;
            if self.bits_used == 8 {
                self.bytes.push(self.cur);
                self.cur = 0;
                self.bits_used = 0;
            }
        }
    }

    fn write_signed_bits(&mut self, val: i32, n: u32) {
        let mask = if n == 32 {
            u64::MAX
        } else {
            (1u64 << n) - 1
        };
        self.write_bits((val as u32 as u64) & mask, n);
    }

    fn finish(mut self) -> Vec<u8> {
        if self.bits_used > 0 {
            self.cur <<= 8 - self.bits_used;
            self.bytes.push(self.cur);
        }
        self.bytes
    }
}

fn mp4_box(fourcc: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let total = (8 + payload.len()) as u32;
    let mut out = Vec::with_capacity(total as usize);
    out.extend_from_slice(&total.to_be_bytes());
    out.extend_from_slice(fourcc);
    out.extend_from_slice(payload);
    out
}

fn mp4_box64(fourcc: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let total = (16 + payload.len()) as u64;
    let mut out = Vec::with_capacity(total as usize);
    out.extend_from_slice(&1u32.to_be_bytes());
    out.extend_from_slice(fourcc);
    out.extend_from_slice(&total.to_be_bytes());
    out.extend_from_slice(payload);
    out
}

fn mp4_fullbox(fourcc: &[u8; 4], version: u8, flags: u32, payload: &[u8]) -> Vec<u8> {
    let mut body = Vec::with_capacity(4 + payload.len());
    body.push(version);
    body.extend_from_slice(&flags.to_be_bytes()[1..4]);
    body.extend_from_slice(payload);
    mp4_box(fourcc, &body)
}

fn build_alac_magic_cookie(
    frame_length: u32,
    bit_depth: u8,
    channels: u8,
    sample_rate: u32,
    with_48_byte_chan: bool,
) -> Vec<u8> {
    let mut cookie = Vec::with_capacity(if with_48_byte_chan { 48 } else { 24 });
    cookie.extend_from_slice(&frame_length.to_be_bytes());
    cookie.push(0); // compatible_version
    cookie.push(bit_depth);
    cookie.push(40); // pb
    cookie.push(10); // mb
    cookie.push(14); // kb
    cookie.push(channels);
    cookie.extend_from_slice(&255u16.to_be_bytes()); // max_run
    cookie.extend_from_slice(&0u32.to_be_bytes()); // max_frame_bytes
    cookie.extend_from_slice(&0u32.to_be_bytes()); // avg_bit_rate
    cookie.extend_from_slice(&sample_rate.to_be_bytes());

    if with_48_byte_chan {
        let layout_tag: u32 = match channels {
            1 => 0x64_0001,
            2 => 0x65_0002,
            3 => 0x71_0003,
            4 => 0x74_0004,
            5 => 0x78_0005,
            6 => 0x7C_0006,
            7 => 0x8E_0007,
            8 => 0x7F_0008,
            _ => 0x65_0002,
        };
        cookie.extend_from_slice(&24u32.to_be_bytes());
        cookie.extend_from_slice(b"chan");
        cookie.extend_from_slice(&0u32.to_be_bytes());
        cookie.extend_from_slice(&layout_tag.to_be_bytes());
        cookie.extend_from_slice(&0u32.to_be_bytes());
        cookie.extend_from_slice(&0u32.to_be_bytes());
    }
    cookie
}

/// Encodes an uncompressed ALAC packet (`is_uncompressed = 1`) compatible with
/// Symphonia's `AlacDecoder` for 1, 2, or 6 channels (`FL, FR, FC, LFE, SL, SR`).
fn encode_uncompressed_alac_packet(
    planar: &[&[i32]],
    start: usize,
    n_frames: usize,
    frame_length: usize,
    bit_depth: u32,
) -> Vec<u8> {
    let channels = planar.len();
    let is_partial = n_frames != frame_length;
    let mut bw = MsbBitWriter::new();

    let write_elem_hdr = |bw: &mut MsbBitWriter, tag: u32| {
        bw.write_bits(u64::from(tag), 3);
        bw.write_bits(0, 4); // elem_instance_tag
        bw.write_bits(0, 12); // unused
        bw.write_bits(u64::from(is_partial), 1);
        bw.write_bits(0, 2); // shift = 0
        bw.write_bits(1, 1); // is_uncompressed = 1
        if is_partial {
            bw.write_bits(n_frames as u64, 32);
        }
    };

    match channels {
        1 => {
            write_elem_hdr(&mut bw, 0); // SCE
            for i in 0..n_frames {
                bw.write_signed_bits(planar[0][start + i], bit_depth);
            }
        }
        2 => {
            write_elem_hdr(&mut bw, 1); // CPE
            for i in 0..n_frames {
                bw.write_signed_bits(planar[0][start + i], bit_depth);
                bw.write_signed_bits(planar[1][start + i], bit_depth);
            }
        }
        6 => {
            // ALAC Mpeg5p1D order: SCE(FC=2), CPE(FL=0, FR=1), CPE(SL=4, SR=5), LFE(LFE=3)
            write_elem_hdr(&mut bw, 0);
            for i in 0..n_frames {
                bw.write_signed_bits(planar[2][start + i], bit_depth);
            }
            write_elem_hdr(&mut bw, 1);
            for i in 0..n_frames {
                bw.write_signed_bits(planar[0][start + i], bit_depth);
                bw.write_signed_bits(planar[1][start + i], bit_depth);
            }
            write_elem_hdr(&mut bw, 1);
            for i in 0..n_frames {
                bw.write_signed_bits(planar[4][start + i], bit_depth);
                bw.write_signed_bits(planar[5][start + i], bit_depth);
            }
            write_elem_hdr(&mut bw, 3);
            for i in 0..n_frames {
                bw.write_signed_bits(planar[3][start + i], bit_depth);
            }
        }
        _ => panic!("test encoder supports 1, 2, or 6 channels"),
    }

    bw.write_bits(7, 3); // ALAC_ELEM_TAG_END
    bw.finish()
}

fn build_hdlr(handler_type: &[u8; 4]) -> Vec<u8> {
    let mut p = Vec::new();
    p.extend_from_slice(&0u32.to_be_bytes()); // pre_defined
    p.extend_from_slice(handler_type);
    p.extend_from_slice(&[0u8; 12]); // reserved
    p.extend_from_slice(b"TrackHandler\0");
    mp4_fullbox(b"hdlr", 0, 0, &p)
}

fn build_mdhd(timescale: u32, duration: u32) -> Vec<u8> {
    let mut p = Vec::new();
    p.extend_from_slice(&0u32.to_be_bytes()); // creation_time
    p.extend_from_slice(&0u32.to_be_bytes()); // modification_time
    p.extend_from_slice(&timescale.to_be_bytes());
    p.extend_from_slice(&duration.to_be_bytes());
    p.extend_from_slice(&0x55C4_0000u32.to_be_bytes()); // language + pre_defined
    mp4_fullbox(b"mdhd", 0, 0, &p)
}

fn build_stsd_single(sample_entry_fourcc: &[u8; 4], channels: u16, bps: u16, sr: u32, extra_boxes: &[u8]) -> Vec<u8> {
    let mut entry_payload = Vec::new();
    entry_payload.extend_from_slice(&[0u8; 6]); // reserved
    entry_payload.extend_from_slice(&1u16.to_be_bytes()); // data_ref_index
    entry_payload.extend_from_slice(&0u16.to_be_bytes()); // version 0
    entry_payload.extend_from_slice(&0u16.to_be_bytes()); // revision
    entry_payload.extend_from_slice(&0u32.to_be_bytes()); // vendor
    entry_payload.extend_from_slice(&channels.to_be_bytes());
    entry_payload.extend_from_slice(&bps.to_be_bytes());
    entry_payload.extend_from_slice(&0u16.to_be_bytes()); // compression_id
    entry_payload.extend_from_slice(&0u16.to_be_bytes()); // packet_size
    entry_payload.extend_from_slice(&(sr << 16).to_be_bytes()); // 16.16 fixed point
    entry_payload.extend_from_slice(extra_boxes);
    let entry = mp4_box(sample_entry_fourcc, &entry_payload);

    let mut stsd_payload = Vec::new();
    stsd_payload.extend_from_slice(&1u32.to_be_bytes()); // entry_count = 1
    stsd_payload.extend_from_slice(&entry);
    mp4_fullbox(b"stsd", 0, 0, &stsd_payload)
}

fn build_stts(runs: &[(u32, u32)]) -> Vec<u8> {
    let mut p = Vec::new();
    p.extend_from_slice(&(runs.len() as u32).to_be_bytes());
    for &(cnt, delta) in runs {
        p.extend_from_slice(&cnt.to_be_bytes());
        p.extend_from_slice(&delta.to_be_bytes());
    }
    mp4_fullbox(b"stts", 0, 0, &p)
}

fn build_stsz(constant_size: u32, sample_count: u32, var_sizes: &[u32]) -> Vec<u8> {
    let mut p = Vec::new();
    p.extend_from_slice(&constant_size.to_be_bytes());
    p.extend_from_slice(&sample_count.to_be_bytes());
    if constant_size == 0 {
        for &sz in var_sizes {
            p.extend_from_slice(&sz.to_be_bytes());
        }
    }
    mp4_fullbox(b"stsz", 0, 0, &p)
}

fn build_stsc(entries: &[(u32, u32, u32)]) -> Vec<u8> {
    let mut p = Vec::new();
    p.extend_from_slice(&(entries.len() as u32).to_be_bytes());
    for &(first_chunk, spc, sdi) in entries {
        p.extend_from_slice(&first_chunk.to_be_bytes());
        p.extend_from_slice(&spc.to_be_bytes());
        p.extend_from_slice(&sdi.to_be_bytes());
    }
    mp4_fullbox(b"stsc", 0, 0, &p)
}

fn build_stco(offsets: &[u32]) -> Vec<u8> {
    let mut p = Vec::new();
    p.extend_from_slice(&(offsets.len() as u32).to_be_bytes());
    for &off in offsets {
        p.extend_from_slice(&off.to_be_bytes());
    }
    mp4_fullbox(b"stco", 0, 0, &p)
}

fn build_co64(offsets: &[u64]) -> Vec<u8> {
    let mut p = Vec::new();
    p.extend_from_slice(&(offsets.len() as u32).to_be_bytes());
    for &off in offsets {
        p.extend_from_slice(&off.to_be_bytes());
    }
    mp4_fullbox(b"co64", 0, 0, &p)
}

fn build_ilst_data_item(item_id: &[u8; 4], type_ind: u32, payload: &[u8]) -> Vec<u8> {
    let mut data_body = Vec::with_capacity(8 + payload.len());
    data_body.extend_from_slice(&type_ind.to_be_bytes());
    data_body.extend_from_slice(&0u32.to_be_bytes());
    data_body.extend_from_slice(payload);
    let data_box = mp4_box(b"data", &data_body);
    mp4_box(item_id, &data_box)
}

#[derive(Default)]
struct M4aBuildOpts {
    faststart: bool,
    constant_stsz: bool,
    use_co64: bool,
    cookie_48_byte: bool,
    cookie_zero_sr: bool,
    include_video_track: bool,
    ilst_items: Vec<Vec<u8>>,
    meta_direct_under_moov: bool,
}

fn build_alac_m4a(
    sr: u32,
    bps: u32,
    planar: &[Vec<i32>],
    frame_length: usize,
    opts: &M4aBuildOpts,
) -> Vec<u8> {
    let channels = planar.len();
    let total_frames = planar[0].len();
    let slices: Vec<&[i32]> = planar.iter().map(|v| v.as_slice()).collect();

    let mut packets: Vec<Vec<u8>> = Vec::new();
    let mut pkt_durs: Vec<u32> = Vec::new();
    let mut pos = 0usize;
    while pos < total_frames {
        let nf = if opts.constant_stsz {
            frame_length
        } else {
            frame_length.min(total_frames - pos)
        };
        let actual_avail = nf.min(total_frames - pos);
        let pkt = if actual_avail < nf {
            // Pad last packet to full frame_length for constant stsz test while stts trims it.
            let mut padded = vec![vec![0i32; nf]; channels];
            for ch in 0..channels {
                padded[ch][..actual_avail].copy_from_slice(&slices[ch][pos..pos + actual_avail]);
            }
            let p_refs: Vec<&[i32]> = padded.iter().map(|v| v.as_slice()).collect();
            encode_uncompressed_alac_packet(&p_refs, 0, nf, frame_length, bps)
        } else {
            encode_uncompressed_alac_packet(&slices, pos, nf, frame_length, bps)
        };
        packets.push(pkt);
        pkt_durs.push(actual_avail as u32);
        pos += actual_avail;
    }

    let cookie_sr = if opts.cookie_zero_sr { 0 } else { sr };
    let cookie = build_alac_magic_cookie(
        frame_length as u32,
        bps as u8,
        channels as u8,
        cookie_sr,
        opts.cookie_48_byte,
    );
    let alac_box = mp4_fullbox(b"alac", 0, 0, &cookie);
    let stsd = build_stsd_single(b"alac", channels as u16, bps as u16, sr, &alac_box);

    let mut stts_runs: Vec<(u32, u32)> = Vec::new();
    for d in pkt_durs {
        if let Some(last) = stts_runs.last_mut() {
            if last.1 == d {
                last.0 += 1;
                continue;
            }
        }
        stts_runs.push((1, d));
    }
    let stts = build_stts(&stts_runs);
    let stsz = if opts.constant_stsz {
        let pkt_sz = packets[0].len() as u32;
        build_stsz(pkt_sz, packets.len() as u32, &[])
    } else {
        let sizes: Vec<u32> = packets.iter().map(|p| p.len() as u32).collect();
        build_stsz(0, sizes.len() as u32, &sizes)
    };
    // Put packets across 2 chunks when possible to test stsc multi-chunk iteration.
    let first_chunk_pkts = (packets.len() / 2).max(1) as u32;
    let second_chunk_pkts = (packets.len() as u32).saturating_sub(first_chunk_pkts);
    let stsc_entries = if second_chunk_pkts > 0 && first_chunk_pkts != second_chunk_pkts {
        vec![(1, first_chunk_pkts, 1), (2, second_chunk_pkts, 1)]
    } else {
        vec![(1, first_chunk_pkts, 1)]
    };
    let stsc = build_stsc(&stsc_entries);

    let mut mdat_payload = Vec::new();
    let mut rel_chunk_offsets = Vec::new();
    let mut pkt_cursor = 0usize;
    let c1 = first_chunk_pkts as usize;
    rel_chunk_offsets.push(0u64);
    for p in &packets[..c1.min(packets.len())] {
        mdat_payload.extend_from_slice(p);
        pkt_cursor += 1;
    }
    if pkt_cursor < packets.len() {
        rel_chunk_offsets.push(mdat_payload.len() as u64);
        for p in &packets[pkt_cursor..] {
            mdat_payload.extend_from_slice(p);
        }
    }

    let make_moov = |chunk_base: u64| -> Vec<u8> {
        let abs_offsets: Vec<u64> = rel_chunk_offsets.iter().map(|&r| chunk_base + r).collect();
        let stco = if opts.use_co64 {
            build_co64(&abs_offsets)
        } else {
            let u32_offs: Vec<u32> = abs_offsets.iter().map(|&v| v as u32).collect();
            build_stco(&u32_offs)
        };
        let mut stbl_body = Vec::new();
        stbl_body.extend_from_slice(&stsd);
        stbl_body.extend_from_slice(&stts);
        stbl_body.extend_from_slice(&stsc);
        stbl_body.extend_from_slice(&stsz);
        stbl_body.extend_from_slice(&stco);
        let stbl = mp4_box(b"stbl", &stbl_body);
        let minf = mp4_box(b"minf", &stbl);
        let mut mdia_body = Vec::new();
        mdia_body.extend_from_slice(&build_mdhd(sr, total_frames as u32));
        mdia_body.extend_from_slice(&build_hdlr(b"soun"));
        mdia_body.extend_from_slice(&minf);
        let mdia = mp4_box(b"mdia", &mdia_body);
        let soun_trak = mp4_box(b"trak", &mdia);

        let mut moov_body = Vec::new();
        if opts.include_video_track {
            let v_stsd = build_stsd_single(b"avc1", 0, 0, 0, &[]);
            let mut v_stbl = Vec::new();
            v_stbl.extend_from_slice(&v_stsd);
            v_stbl.extend_from_slice(&build_stts(&[(1, 1000)]));
            v_stbl.extend_from_slice(&build_stsc(&[(1, 1, 1)]));
            v_stbl.extend_from_slice(&build_stsz(16, 1, &[]));
            v_stbl.extend_from_slice(&build_stco(&[0]));
            let v_minf = mp4_box(b"minf", &mp4_box(b"stbl", &v_stbl));
            let mut v_mdia = Vec::new();
            v_mdia.extend_from_slice(&build_mdhd(1000, 1000));
            v_mdia.extend_from_slice(&build_hdlr(b"vide"));
            v_mdia.extend_from_slice(&v_minf);
            moov_body.extend_from_slice(&mp4_box(b"trak", &mp4_box(b"mdia", &v_mdia)));
        }
        moov_body.extend_from_slice(&soun_trak);

        if !opts.ilst_items.is_empty() {
            let mut ilst_body = Vec::new();
            for item in &opts.ilst_items {
                ilst_body.extend_from_slice(item);
            }
            let ilst = mp4_box(b"ilst", &ilst_body);
            let meta = mp4_fullbox(b"meta", 0, 0, &ilst);
            if opts.meta_direct_under_moov {
                moov_body.extend_from_slice(&meta);
            } else {
                moov_body.extend_from_slice(&mp4_box(b"udta", &meta));
            }
        }
        mp4_box(b"moov", &moov_body)
    };

    let mut ftyp_body = Vec::new();
    ftyp_body.extend_from_slice(b"M4A ");
    ftyp_body.extend_from_slice(&0u32.to_be_bytes());
    ftyp_body.extend_from_slice(b"M4A isom");
    let ftyp = mp4_box(b"ftyp", &ftyp_body);

    let mdat = mp4_box(b"mdat", &mdat_payload);

    if opts.faststart {
        // Compute moov size once with dummy base 0, then rebuild with final mdat payload offset.
        let dummy_moov = make_moov(0);
        let chunk_base = (ftyp.len() + dummy_moov.len() + 8) as u64;
        let real_moov = make_moov(chunk_base);
        assert_eq!(dummy_moov.len(), real_moov.len());
        let mut out = Vec::with_capacity(ftyp.len() + real_moov.len() + mdat.len());
        out.extend_from_slice(&ftyp);
        out.extend_from_slice(&real_moov);
        out.extend_from_slice(&mdat);
        out
    } else {
        let chunk_base = (ftyp.len() + 8) as u64;
        let real_moov = make_moov(chunk_base);
        let mut out = Vec::with_capacity(ftyp.len() + mdat.len() + real_moov.len());
        out.extend_from_slice(&ftyp);
        out.extend_from_slice(&mdat);
        out.extend_from_slice(&real_moov);
        out
    }
}

fn build_non_alac_m4a(sample_entry_fourcc: &[u8; 4], include_video: bool) -> Vec<u8> {
    let mut ftyp_body = Vec::new();
    ftyp_body.extend_from_slice(b"M4A ");
    ftyp_body.extend_from_slice(&0u32.to_be_bytes());
    ftyp_body.extend_from_slice(b"M4A mp42");
    let ftyp = mp4_box(b"ftyp", &ftyp_body);

    let mut moov_body = Vec::new();
    if include_video {
        let v_stbl = mp4_box(b"stbl", &build_stsd_single(b"avc1", 0, 0, 0, &[]));
        let v_minf = mp4_box(b"minf", &v_stbl);
        let mut v_mdia = Vec::new();
        v_mdia.extend_from_slice(&build_mdhd(1000, 1000));
        v_mdia.extend_from_slice(&build_hdlr(b"vide"));
        v_mdia.extend_from_slice(&v_minf);
        moov_body.extend_from_slice(&mp4_box(b"trak", &mp4_box(b"mdia", &v_mdia)));
    }

    let mut stbl_body = Vec::new();
    stbl_body.extend_from_slice(&build_stsd_single(sample_entry_fourcc, 2, 16, 44100, &[]));
    stbl_body.extend_from_slice(&build_stts(&[(1, 1024)]));
    stbl_body.extend_from_slice(&build_stsc(&[(1, 1, 1)]));
    stbl_body.extend_from_slice(&build_stsz(64, 1, &[]));
    stbl_body.extend_from_slice(&build_stco(&[100]));
    let stbl = mp4_box(b"stbl", &stbl_body);
    let minf = mp4_box(b"minf", &stbl);
    let mut mdia = Vec::new();
    mdia.extend_from_slice(&build_mdhd(44100, 1024));
    mdia.extend_from_slice(&build_hdlr(b"soun"));
    mdia.extend_from_slice(&minf);
    moov_body.extend_from_slice(&mp4_box(b"trak", &mp4_box(b"mdia", &mdia)));

    let moov = mp4_box(b"moov", &moov_body);
    let mut out = Vec::with_capacity(ftyp.len() + moov.len());
    out.extend_from_slice(&ftyp);
    out.extend_from_slice(&moov);
    out
}

fn gen_planar_test_pcm(sr: u32, channels: usize, bps: u32, n_frames: usize) -> Vec<Vec<i32>> {
    let max_amp = match bps {
        16 => 28_000.0,
        24 => 6_500_000.0,
        32 => 1_500_000_000.0,
        _ => unreachable!(),
    };
    let mut out = vec![vec![0i32; n_frames]; channels];
    for (ch, ch_buf) in out.iter_mut().enumerate() {
        let freq = 330.0 + (ch as f64) * 210.0;
        for (i, sample) in ch_buf.iter_mut().enumerate() {
            let t = (i as f64) / (sr as f64);
            let s = 0.6 * (2.0 * PI * freq * t).sin() + 0.3 * (2.0 * PI * (freq * 3.1) * t).cos();
            *sample = (s * max_amp).round() as i32;
        }
    }
    out
}

// ─── TESTS ───────────────────────────────────────────────────────────────────

#[test]
fn probe_rejects_aac_opus_and_missing_ftyp_or_audio_track() {
    let pcm = gen_planar_test_pcm(44100, 2, 16, 4096);
    let alac = build_alac_m4a(44100, 16, &pcm, 4096, &M4aBuildOpts::default());
    assert_eq!(
        probe_m4a_codec_reader(&mut Cursor::new(&alac)).unwrap(),
        M4aCodec::Alac
    );

    let aac = build_non_alac_m4a(b"mp4a", true);
    assert_eq!(
        probe_m4a_codec_reader(&mut Cursor::new(&aac)).unwrap(),
        M4aCodec::Aac
    );
    let aac_err = parse_alac_header_reader(&mut Cursor::new(&aac)).unwrap_err();
    assert_eq!(aac_err, ERR_AAC_IN_M4A);
    let aac_bundle_err = parse_alac_header_bundle_reader(&mut Cursor::new(&aac), true).unwrap_err();
    assert_eq!(aac_bundle_err, ERR_AAC_IN_M4A);

    let opus = build_non_alac_m4a(b"Opus", false);
    assert_eq!(
        probe_m4a_codec_reader(&mut Cursor::new(&opus)).unwrap(),
        M4aCodec::Other("Opus".to_string())
    );
    let opus_err = parse_alac_header_reader(&mut Cursor::new(&opus)).unwrap_err();
    assert_eq!(
        opus_err,
        "Unsupported non-ALAC codec inside .m4a container (Opus)"
    );

    let no_ftyp = b"fLaC\x00\x00\x00\x22somebyteshere";
    let ftyp_err = probe_m4a_codec_reader(&mut Cursor::new(no_ftyp)).unwrap_err();
    assert!(ftyp_err.contains("missing ftyp"), "got: {ftyp_err}");

    // Video-only MP4 must report no audio track
    let ftyp = mp4_box(b"ftyp", b"mp42\x00\x00\x00\x00mp42");
    let v_stbl = mp4_box(b"stbl", &build_stsd_single(b"avc1", 0, 0, 0, &[]));
    let mut v_mdia = Vec::new();
    v_mdia.extend_from_slice(&build_mdhd(1000, 1000));
    v_mdia.extend_from_slice(&build_hdlr(b"vide"));
    v_mdia.extend_from_slice(&mp4_box(b"minf", &v_stbl));
    let moov = mp4_box(b"moov", &mp4_box(b"trak", &mp4_box(b"mdia", &v_mdia)));
    let mut vide_only = Vec::new();
    vide_only.extend_from_slice(&ftyp);
    vide_only.extend_from_slice(&moov);
    let no_audio_err = probe_m4a_codec_reader(&mut Cursor::new(&vide_only)).unwrap_err();
    assert_eq!(no_audio_err, "M4A container has no audio track");

    // Disk helper `is_lossless_m4a_path`
    let tmp_dir = std::env::temp_dir().join(format!("fv_alac_probe_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();
    let alac_path = tmp_dir.join("lossless.m4a");
    let aac_path = tmp_dir.join("lossy.m4a");
    std::fs::write(&alac_path, &alac).unwrap();
    std::fs::write(&aac_path, &aac).unwrap();
    assert!(is_lossless_m4a_path(&alac_path));
    assert!(!is_lossless_m4a_path(&aac_path));
    assert!(!is_lossless_m4a_path(&tmp_dir.join("missing.m4a")));
    let _ = std::fs::remove_dir_all(&tmp_dir);
}

#[test]
fn alac_bit_exact_pcm_parity_across_16_24_32bit_mono_stereo_6ch_faststart_and_non_faststart() {
    let cases = [
        ("mono_16_44k1_non_faststart", 44_100u32, 1usize, 16u32, 10_000usize, 4096usize, false, false, false),
        ("stereo_16_48k_faststart_const_stsz", 48_000, 2, 16, 10_000, 4096, true, true, false),
        ("stereo_24_96k_non_faststart_co64", 96_000, 2, 24, 9_500, 4096, false, false, true),
        ("stereo_32_48k_faststart_48byte_chan", 48_000, 2, 32, 8_500, 4096, true, false, false),
        ("mc_6ch_24_48k_vide_and_soun", 48_000, 6, 24, 6_000, 2048, true, false, false),
    ];

    for (label, sr, ch, bps, n_frames, flen, faststart, const_stsz, use_co64) in cases {
        let expected = gen_planar_test_pcm(sr, ch, bps, n_frames);
        let opts = M4aBuildOpts {
            faststart,
            constant_stsz: const_stsz,
            use_co64,
            cookie_48_byte: label.contains("48byte_chan"),
            cookie_zero_sr: label.contains("co64"),
            include_video_track: label.contains("vide_and_soun"),
            ..Default::default()
        };
        let m4a = build_alac_m4a(sr, bps, &expected, flen, &opts);

        assert_eq!(
            probe_m4a_codec_reader(&mut Cursor::new(&m4a)).unwrap(),
            M4aCodec::Alac,
            "{label}"
        );
        let hdr = parse_alac_header_reader(&mut Cursor::new(&m4a)).expect(label);
        assert_eq!(hdr.format, AudioFormat::Alac, "{label}");
        assert_eq!(hdr.pcm_layout, PcmStreamLayout::Alac, "{label}");
        assert!(!hdr.is_float_pcm, "{label}");
        assert!(!hdr.md5_supported, "{label}");
        assert_eq!(hdr.md5_bytes, [0u8; 16], "{label}");
        assert_eq!(hdr.sample_rate, sr, "{label}");
        assert_eq!(hdr.channels, ch as u32, "{label}");
        assert_eq!(hdr.bits_per_sample, bps, "{label}");
        assert_eq!(hdr.total_samples, n_frames as u64, "{label}");

        let mut decoded = vec![Vec::<i32>::new(); ch];
        let mut expected_off = 0u64;
        let total = stream_alac_planar_cancellable(
            Cursor::new(&m4a),
            &hdr,
            None,
            |planes, nf, off| {
                assert_eq!(planes.len(), ch, "{label}");
                assert_eq!(off, expected_off, "{label}");
                expected_off += nf as u64;
                for c in 0..ch {
                    decoded[c].extend_from_slice(planes[c]);
                }
            },
        )
        .expect(label);

        assert_eq!(total, n_frames as u64, "{label}");
        for c in 0..ch {
            assert_eq!(decoded[c], expected[c], "{label} channel {c} bit-exact parity failed");
        }
    }
}

#[test]
fn ilst_tags_trkn_4_6_8_bytes_and_covr_extraction_and_oversized_skip() {
    let pcm = gen_planar_test_pcm(44100, 2, 16, 4096);
    let fake_jpg = b"\xFF\xD8\xFF\xE0ALACJPEG";
    let fake_png = b"\x89PNG\r\n\x1A\nALACPNG";

    for (trkn_payload, expected_trk, meta_direct) in [
        (vec![0u8, 0, 0, 4], "4", false),
        (vec![0u8, 0, 0, 7, 0, 12], "7", true),
        (vec![0u8, 0, 0, 11, 0, 15, 0, 0], "11", false),
    ] {
        let opts = M4aBuildOpts {
            faststart: true,
            meta_direct_under_moov: meta_direct,
            ilst_items: vec![
                build_ilst_data_item(b"\xA9nam", 1, b"ALAC Track Title"),
                build_ilst_data_item(b"\xA9ART", 1, b"ALAC Artist"),
                build_ilst_data_item(b"aART", 1, b"ALAC Album Artist"),
                build_ilst_data_item(b"\xA9alb", 1, b"ALAC Album"),
                build_ilst_data_item(b"\xA9day", 1, b"2026"),
                build_ilst_data_item(b"\xA9too", 1, b"Lavf61.3"),
                build_ilst_data_item(b"trkn", 0, &trkn_payload),
                build_ilst_data_item(b"disk", 0, &[0, 0, 0, 2, 0, 3]),
                build_ilst_data_item(b"covr", 14, fake_png),
                build_ilst_data_item(b"covr", 13, fake_jpg),
            ],
            ..Default::default()
        };
        let m4a = build_alac_m4a(44100, 16, &pcm, 4096, &opts);
        let bundle = parse_alac_header_bundle_reader(&mut Cursor::new(&m4a), true).unwrap();
        assert_eq!(bundle.tags.title, "ALAC Track Title");
        assert_eq!(bundle.tags.artist, "ALAC Artist");
        assert_eq!(bundle.tags.album_artist, "ALAC Album Artist");
        assert_eq!(bundle.tags.album, "ALAC Album");
        assert_eq!(bundle.header.album_tag.as_deref(), Some("ALAC Album"));
        assert_eq!(bundle.tags.date, "2026");
        assert_eq!(bundle.header.vendor.as_deref(), Some("Lavf61.3"));
        assert_eq!(bundle.tags.track_number, expected_trk);
        assert_eq!(bundle.tags.disc_number, "2");
        let pic = bundle.first_picture.expect("front cover from covr");
        assert_eq!(pic.picture_type, 3);
        assert_eq!(pic.mime_type, "image/png");
        assert_eq!(pic.data, fake_png);

        let pics = read_alac_pictures_reader(&mut Cursor::new(&m4a), 1024);
        assert_eq!(pics.len(), 2);
        assert_eq!(pics[1].mime_type, "image/jpeg");
        assert_eq!(pics[1].data, fake_jpg);

        // `max_bytes` smaller than payload skips without reading
        let skipped = read_alac_pictures_reader(&mut Cursor::new(&m4a), 8);
        assert!(skipped.is_empty());
    }

    // Sparse file on disk with `covr` payload > 25 MiB (`MAX_FLAC_IMAGE_BYTES`) must be skipped
    // without allocating or failing header/bundle parse.
    let tmp_dir = std::env::temp_dir().join(format!("fv_alac_covr_cap_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();
    let big_covr_path = tmp_dir.join("big_covr.m4a");

    let oversized_len = MAX_FLAC_IMAGE_BYTES + 128;
    let mut big_data_hdr = Vec::new();
    big_data_hdr.extend_from_slice(&((8 + 8 + oversized_len) as u32).to_be_bytes());
    big_data_hdr.extend_from_slice(b"data");
    big_data_hdr.extend_from_slice(&13u32.to_be_bytes());
    big_data_hdr.extend_from_slice(&0u32.to_be_bytes());
    let covr_hdr_len = 8 + big_data_hdr.len() + oversized_len;
    let mut covr_box_hdr = Vec::new();
    covr_box_hdr.extend_from_slice(&(covr_hdr_len as u32).to_be_bytes());
    covr_box_hdr.extend_from_slice(b"covr");
    covr_box_hdr.extend_from_slice(&big_data_hdr);

    // Build a valid ALAC file with small covr first, then write custom sparse moov with >25 MiB covr.
    let small_jpg = b"\xFF\xD8\xFF\xE0SMALL";
    let ilst_inner = [
        build_ilst_data_item(b"\xA9nam", 1, b"Oversized Cover Track"),
        build_ilst_data_item(b"covr", 13, small_jpg),
    ]
    .concat();
    let ilst_box = mp4_box(b"ilst", &ilst_inner);
    assert!(ilst_box.len() < 1024);

    // Construct a sparse moov containing >25 MiB covr followed by valid small covr using 64-bit boxes.
    let ftyp = mp4_box(b"ftyp", b"M4A \x00\x00\x00\x00M4A isom");
    let pkt = encode_uncompressed_alac_packet(
        &[&pcm[0][..], &pcm[1][..]],
        0,
        4096,
        4096,
        16,
    );
    let mdat = mp4_box(b"mdat", &pkt);
    let mdat_payload_off = (ftyp.len() + 8) as u32;

    let cookie = build_alac_magic_cookie(4096, 16, 2, 44100, false);
    let stsd = build_stsd_single(b"alac", 2, 16, 44100, &mp4_fullbox(b"alac", 0, 0, &cookie));
    let mut stbl = Vec::new();
    stbl.extend_from_slice(&stsd);
    stbl.extend_from_slice(&build_stts(&[(1, 4096)]));
    stbl.extend_from_slice(&build_stsc(&[(1, 1, 1)]));
    stbl.extend_from_slice(&build_stsz(0, 1, &[pkt.len() as u32]));
    stbl.extend_from_slice(&build_stco(&[mdat_payload_off]));
    let mut mdia = Vec::new();
    mdia.extend_from_slice(&build_mdhd(44100, 4096));
    mdia.extend_from_slice(&build_hdlr(b"soun"));
    mdia.extend_from_slice(&mp4_box(b"minf", &mp4_box(b"stbl", &stbl)));
    let trak = mp4_box(b"trak", &mp4_box(b"mdia", &mdia));

    let title_item = build_ilst_data_item(b"\xA9nam", 1, b"Big Cover Skip");
    let small_covr_item = build_ilst_data_item(b"covr", 13, small_jpg);
    let ilst_total_len = 8 + title_item.len() + covr_hdr_len + small_covr_item.len();
    let meta_total_len = 12 + ilst_total_len;
    let udta_total_len = 8 + meta_total_len;
    let moov_total_len = 8 + trak.len() + udta_total_len;

    {
        let mut f = std::fs::File::create(&big_covr_path).unwrap();
        f.write_all(&ftyp).unwrap();
        f.write_all(&mdat).unwrap();
        f.write_all(&(moov_total_len as u32).to_be_bytes()).unwrap();
        f.write_all(b"moov").unwrap();
        f.write_all(&trak).unwrap();
        f.write_all(&(udta_total_len as u32).to_be_bytes()).unwrap();
        f.write_all(b"udta").unwrap();
        f.write_all(&(meta_total_len as u32).to_be_bytes()).unwrap();
        f.write_all(b"meta").unwrap();
        f.write_all(&0u32.to_be_bytes()).unwrap();
        f.write_all(&(ilst_total_len as u32).to_be_bytes()).unwrap();
        f.write_all(b"ilst").unwrap();
        f.write_all(&title_item).unwrap();
        f.write_all(&covr_box_hdr).unwrap();
        f.seek(SeekFrom::Current(oversized_len as i64)).unwrap();
        f.write_all(&small_covr_item).unwrap();
    }

    let mut f = std::fs::File::open(&big_covr_path).unwrap();
    let bundle = parse_alac_header_bundle_reader(&mut f, true).unwrap();
    assert_eq!(bundle.tags.title, "Big Cover Skip");
    let pic = bundle.first_picture.expect("small fallback covr kept");
    assert_eq!(pic.data, small_jpg);
    let _ = std::fs::remove_dir_all(&tmp_dir);
}

#[test]
fn adversarial_bounds_64bit_boxes_truncation_and_cancellation() {
    let pcm = gen_planar_test_pcm(44100, 2, 16, 8192);
    let m4a = build_alac_m4a(
        44100,
        16,
        &pcm,
        4096,
        &M4aBuildOpts {
            faststart: true,
            ..Default::default()
        },
    );
    let hdr = parse_alac_header_reader(&mut Cursor::new(&m4a)).unwrap();

    // 1. Truncated `mdat` -> `FlacIoError::TruncatedStream`
    let trunc = &m4a[..m4a.len() - 200];
    let trunc_err = stream_alac_planar_cancellable(
        Cursor::new(trunc),
        &hdr,
        None,
        |_, _, _| {},
    )
    .unwrap_err();
    assert!(
        matches!(trunc_err, FlacIoError::TruncatedStream { .. }),
        "expected TruncatedStream on truncated mdat, got: {trunc_err:?}"
    );

    // 2. Cooperative cancellation (immediate and mid-stream)
    let cancel_now = AtomicBool::new(true);
    let err_now = stream_alac_planar_cancellable(
        Cursor::new(&m4a),
        &hdr,
        Some(&cancel_now),
        |_, _, _| {},
    )
    .unwrap_err();
    assert!(matches!(err_now, FlacIoError::Cancelled));

    let cancel_mid = AtomicBool::new(false);
    let err_mid = stream_alac_planar_cancellable(
        Cursor::new(&m4a),
        &hdr,
        Some(&cancel_mid),
        |_, _, _| {
            cancel_mid.store(true, Ordering::Relaxed);
        },
    )
    .unwrap_err();
    assert!(matches!(err_mid, FlacIoError::Cancelled));

    // 3. Crafted `frame_length = 0`, `frame_length = u32::MAX`, `bit_depth = 0`, `channels = 9`
    for &(bad_flen, bad_bps, bad_ch, expect_substr) in &[
        (0u32, 16u8, 2u8, "frame_length"),
        (u32::MAX, 16, 2, "frame_length"),
        (4096, 0, 2, "bit depth"),
        (4096, 16, 9, "channel count"),
    ] {
        let bad_cookie = build_alac_magic_cookie(bad_flen, bad_bps, bad_ch, 44100, false);
        let stsd = build_stsd_single(
            b"alac",
            bad_ch as u16,
            bad_bps as u16,
            44100,
            &mp4_fullbox(b"alac", 0, 0, &bad_cookie),
        );
        let mut stbl = Vec::new();
        stbl.extend_from_slice(&stsd);
        stbl.extend_from_slice(&build_stts(&[(1, 4096)]));
        stbl.extend_from_slice(&build_stsc(&[(1, 1, 1)]));
        stbl.extend_from_slice(&build_stsz(64, 1, &[]));
        stbl.extend_from_slice(&build_stco(&[100]));
        let mut mdia = Vec::new();
        mdia.extend_from_slice(&build_mdhd(44100, 4096));
        mdia.extend_from_slice(&build_hdlr(b"soun"));
        mdia.extend_from_slice(&mp4_box(b"minf", &mp4_box(b"stbl", &stbl)));
        let moov = mp4_box64(b"moov", &mp4_box(b"trak", &mp4_box(b"mdia", &mdia)));
        let mut crafted = mp4_box(b"ftyp", b"M4A \x00\x00\x00\x00M4A isom");
        crafted.extend_from_slice(&moov);
        let err = parse_alac_header_reader(&mut Cursor::new(&crafted)).unwrap_err();
        assert!(
            err.to_ascii_lowercase().contains(expect_substr),
            "expected '{expect_substr}' in error, got: {err}"
        );
    }

    // 4. Truncated `stsz` claiming 4,000,000 samples in a 20-byte box -> must fail cleanly without OOM
    let cookie = build_alac_magic_cookie(4096, 16, 2, 44100, false);
    let stsd = build_stsd_single(b"alac", 2, 16, 44100, &mp4_fullbox(b"alac", 0, 0, &cookie));
    let mut bad_stsz_payload = Vec::new();
    bad_stsz_payload.extend_from_slice(&0u32.to_be_bytes()); // variable
    bad_stsz_payload.extend_from_slice(&4_000_000u32.to_be_bytes());
    let bad_stsz = mp4_fullbox(b"stsz", 0, 0, &bad_stsz_payload);
    let mut stbl = Vec::new();
    stbl.extend_from_slice(&stsd);
    stbl.extend_from_slice(&bad_stsz);
    stbl.extend_from_slice(&build_stsc(&[(1, 1, 1)]));
    stbl.extend_from_slice(&build_stco(&[100]));
    let mut mdia = Vec::new();
    mdia.extend_from_slice(&build_mdhd(44100, 4096));
    mdia.extend_from_slice(&build_hdlr(b"soun"));
    mdia.extend_from_slice(&mp4_box(b"minf", &mp4_box(b"stbl", &stbl)));
    let mut crafted_stsz = mp4_box(b"ftyp", b"M4A \x00\x00\x00\x00M4A isom");
    crafted_stsz.extend_from_slice(&mp4_box(b"moov", &mp4_box(b"trak", &mp4_box(b"mdia", &mdia))));
    let stsz_err = parse_alac_header_reader(&mut Cursor::new(&crafted_stsz)).unwrap_err();
    assert!(stsz_err.contains("stsz sample_count exceeds box bounds"), "got: {stsz_err}");

    // 5. Invalid `stsc` (first_chunk == 0 or non-monotonic)
    let mut stbl_bad_stsc = Vec::new();
    stbl_bad_stsc.extend_from_slice(&stsd);
    stbl_bad_stsc.extend_from_slice(&build_stsz(64, 2, &[]));
    stbl_bad_stsc.extend_from_slice(&build_stsc(&[(2, 1, 1), (1, 1, 1)]));
    stbl_bad_stsc.extend_from_slice(&build_stco(&[100, 200]));
    let mut mdia_bad_stsc = Vec::new();
    mdia_bad_stsc.extend_from_slice(&build_mdhd(44100, 8192));
    mdia_bad_stsc.extend_from_slice(&build_hdlr(b"soun"));
    mdia_bad_stsc.extend_from_slice(&mp4_box(b"minf", &mp4_box(b"stbl", &stbl_bad_stsc)));
    let mut crafted_stsc = mp4_box(b"ftyp", b"M4A \x00\x00\x00\x00M4A isom");
    crafted_stsc.extend_from_slice(&mp4_box(b"moov", &mp4_box(b"trak", &mp4_box(b"mdia", &mdia_bad_stsc))));
    let stsc_err = parse_alac_header_reader(&mut Cursor::new(&crafted_stsc)).unwrap_err();
    assert!(stsc_err.contains("stsc"), "got: {stsc_err}");
}

#[test]
fn ffmpeg_differential_alac_parity_and_aac_rejection_when_available() {
    let has_ffmpeg = Command::new("ffmpeg")
        .arg("-version")
        .output()
        .is_ok_and(|o| o.status.success());
    if !has_ffmpeg {
        eprintln!("skipping ffmpeg differential ALAC parity test: ffmpeg not on PATH");
        return;
    }

    let tmp_dir = std::env::temp_dir().join(format!("fv_alac_ffmpeg_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();

    for (label, sr, ch, bps, faststart) in [
        ("16_stereo_faststart", 44_100u32, 2usize, 16u32, true),
        ("24_stereo_nonfaststart", 48_000, 2, 24, false),
        ("16_mono_faststart", 44_100, 1, 16, true),
        ("24_51_faststart", 48_000, 6, 24, true),
    ] {
        let wav_path = tmp_dir.join(format!("{label}.wav"));
        let m4a_path = tmp_dir.join(format!("{label}.m4a"));
        let pcm = gen_planar_test_pcm(sr, ch, bps, sr as usize / 2);

        // Write reference PCM WAV
        let mut wav_data = Vec::new();
        let bytes_per_sample = (bps / 8) as usize;
        for f in 0..pcm[0].len() {
            for ch_pcm in pcm.iter().take(ch) {
                let s = ch_pcm[f];
                if bps == 16 {
                    wav_data.extend_from_slice(&(s as i16).to_le_bytes());
                } else {
                    wav_data.extend_from_slice(&s.to_le_bytes()[0..bytes_per_sample]);
                }
            }
        }
        let block_align = (ch * bytes_per_sample) as u16;
        let byte_rate = sr * (block_align as u32);
        let mut wav = Vec::new();
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&((36 + wav_data.len()) as u32).to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        wav.extend_from_slice(&16u32.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&(ch as u16).to_le_bytes());
        wav.extend_from_slice(&sr.to_le_bytes());
        wav.extend_from_slice(&byte_rate.to_le_bytes());
        wav.extend_from_slice(&block_align.to_le_bytes());
        wav.extend_from_slice(&(bps as u16).to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&(wav_data.len() as u32).to_le_bytes());
        wav.extend_from_slice(&wav_data);
        std::fs::write(&wav_path, &wav).unwrap();

        let mut args = vec![
            "-y".to_string(),
            "-i".to_string(),
            wav_path.to_string_lossy().into_owned(),
            "-c:a".to_string(),
            "alac".to_string(),
        ];
        if faststart {
            args.push("-movflags".to_string());
            args.push("+faststart".to_string());
        }
        args.push(m4a_path.to_string_lossy().into_owned());
        let st = Command::new("ffmpeg").args(&args).output().unwrap();
        assert!(st.status.success(), "ffmpeg failed for {label}");

        let m4a_bytes = std::fs::read(&m4a_path).unwrap();
        let wav_hdr = parse_audio_header_reader(&mut Cursor::new(&wav)).unwrap();
        let alac_hdr = parse_alac_header_reader(&mut Cursor::new(&m4a_bytes)).unwrap();

        let mut wav_planar = vec![Vec::<i32>::new(); ch];
        stream_audio_planar_cancellable(Cursor::new(&wav), &wav_hdr, None, |pl, _, _| {
            for c in 0..ch {
                wav_planar[c].extend_from_slice(pl[c]);
            }
        })
        .unwrap();

        let mut alac_planar = vec![Vec::<i32>::new(); ch];
        stream_alac_planar_cancellable(Cursor::new(&m4a_bytes), &alac_hdr, None, |pl, _, _| {
            for c in 0..ch {
                alac_planar[c].extend_from_slice(pl[c]);
            }
        })
        .unwrap();

        for c in 0..ch {
            assert_eq!(alac_planar[c], wav_planar[c], "ffmpeg parity failed {label} ch {c}");
        }
    }

    // AAC control
    let wav_ref = tmp_dir.join("16_stereo_faststart.wav");
    let aac_path = tmp_dir.join("aac_ctrl.m4a");
    let st = Command::new("ffmpeg")
        .args([
            "-y",
            "-i",
            &wav_ref.to_string_lossy(),
            "-c:a",
            "aac",
            &aac_path.to_string_lossy(),
        ])
        .output()
        .unwrap();
    assert!(st.status.success());
    let aac_bytes = std::fs::read(&aac_path).unwrap();
    assert_eq!(
        probe_m4a_codec_reader(&mut Cursor::new(&aac_bytes)).unwrap(),
        M4aCodec::Aac
    );
    assert_eq!(
        parse_alac_header_reader(&mut Cursor::new(&aac_bytes)).unwrap_err(),
        ERR_AAC_IN_M4A
    );

    let _ = std::fs::remove_dir_all(&tmp_dir);
}

#[test]
fn multitrack_vide_sbtl_tmcd_mp4a_and_alac_deterministic_binding_and_size_zero_box() {
    let pcm = gen_planar_test_pcm(44100, 2, 16, 4096);
    let pkt = encode_uncompressed_alac_packet(&[&pcm[0][..], &pcm[1][..]], 0, 4096, 4096, 16);
    let ftyp = mp4_box(b"ftyp", b"M4A \x00\x00\x00\x00M4A isom");
    let mdat = mp4_box(b"mdat", &pkt);
    let mdat_off = (ftyp.len() + 8) as u32;

    let make_dummy_trak = |handler: &[u8; 4], fourcc: &[u8; 4]| {
        let mut stbl = Vec::new();
        stbl.extend_from_slice(&build_stsd_single(fourcc, 2, 16, 44100, &[]));
        stbl.extend_from_slice(&build_stts(&[(1, 1024)]));
        stbl.extend_from_slice(&build_stsc(&[(1, 1, 1)]));
        stbl.extend_from_slice(&build_stsz(32, 1, &[]));
        stbl.extend_from_slice(&build_stco(&[mdat_off]));
        let mut mdia = Vec::new();
        mdia.extend_from_slice(&build_mdhd(44100, 1024));
        mdia.extend_from_slice(&build_hdlr(handler));
        mdia.extend_from_slice(&mp4_box(b"minf", &mp4_box(b"stbl", &stbl)));
        mp4_box(b"trak", &mp4_box(b"mdia", &mdia))
    };

    // AudioSampleEntry v1 with `wave` wrapper around `alac` cookie
    let cookie = build_alac_magic_cookie(4096, 16, 2, 44100, false);
    let wave = mp4_box(b"wave", &mp4_fullbox(b"alac", 0, 0, &cookie));
    let mut entry_payload = Vec::new();
    entry_payload.extend_from_slice(&[0u8; 6]);
    entry_payload.extend_from_slice(&1u16.to_be_bytes());
    entry_payload.extend_from_slice(&1u16.to_be_bytes()); // version 1
    entry_payload.extend_from_slice(&0u16.to_be_bytes());
    entry_payload.extend_from_slice(&0u32.to_be_bytes());
    entry_payload.extend_from_slice(&2u16.to_be_bytes());
    entry_payload.extend_from_slice(&16u16.to_be_bytes());
    entry_payload.extend_from_slice(&0u16.to_be_bytes());
    entry_payload.extend_from_slice(&0u16.to_be_bytes());
    entry_payload.extend_from_slice(&(44100u32 << 16).to_be_bytes());
    entry_payload.extend_from_slice(&[0u8; 16]); // v1 sound extra fields
    entry_payload.extend_from_slice(&wave);
    let mut stsd_p = Vec::new();
    stsd_p.extend_from_slice(&1u32.to_be_bytes());
    stsd_p.extend_from_slice(&mp4_box(b"alac", &entry_payload));
    let stsd = mp4_fullbox(b"stsd", 0, 0, &stsd_p);

    let mut stbl = Vec::new();
    stbl.extend_from_slice(&stsd);
    stbl.extend_from_slice(&build_stts(&[(1, 4096)]));
    stbl.extend_from_slice(&build_stsc(&[(1, 1, 1)]));
    stbl.extend_from_slice(&build_stsz(0, 1, &[pkt.len() as u32]));
    stbl.extend_from_slice(&build_stco(&[mdat_off]));
    let mut mdia = Vec::new();
    mdia.extend_from_slice(&build_mdhd(44100, 4096));
    mdia.extend_from_slice(&build_hdlr(b"soun"));
    mdia.extend_from_slice(&mp4_box(b"minf", &mp4_box(b"stbl", &stbl)));
    let alac_trak = mp4_box(b"trak", &mp4_box(b"mdia", &mdia));

    let mut moov_body = Vec::new();
    moov_body.extend_from_slice(&make_dummy_trak(b"vide", b"avc1"));
    moov_body.extend_from_slice(&make_dummy_trak(b"sbtl", b"tx3g"));
    moov_body.extend_from_slice(&make_dummy_trak(b"tmcd", b"tmcd"));
    moov_body.extend_from_slice(&make_dummy_trak(b"soun", b"mp4a"));
    moov_body.extend_from_slice(&alac_trak);

    // Encode `moov` with size == 0 (extends to EOF)
    let mut moov = Vec::new();
    moov.extend_from_slice(&0u32.to_be_bytes());
    moov.extend_from_slice(b"moov");
    moov.extend_from_slice(&moov_body);

    let mut m4a = Vec::new();
    m4a.extend_from_slice(&ftyp);
    m4a.extend_from_slice(&mdat);
    m4a.extend_from_slice(&moov);

    assert_eq!(
        probe_m4a_codec_reader(&mut Cursor::new(&m4a)).unwrap(),
        M4aCodec::Alac
    );
    let hdr = parse_alac_header_reader(&mut Cursor::new(&m4a)).unwrap();
    let mut decoded = vec![Vec::<i32>::new(); 2];
    let n = stream_alac_planar_cancellable(Cursor::new(&m4a), &hdr, None, |pl, _, _| {
        decoded[0].extend_from_slice(pl[0]);
        decoded[1].extend_from_slice(pl[1]);
    })
    .unwrap();
    assert_eq!(n, 4096);
    assert_eq!(decoded, pcm);
}

#[test]
fn alac_rejects_excessive_sample_rate_above_max_limit() {
    let pcm = gen_planar_test_pcm(44_100, 2, 16, 1024);
    let m4a = build_alac_m4a(2_000_000, 16, &pcm, 1024, &M4aBuildOpts::default());
    let err = parse_alac_header_reader(&mut Cursor::new(&m4a))
        .expect_err("ALAC sample_rate > 1_536_000 must be rejected");
    assert!(
        err.contains("Invalid ALAC sample_rate 2000000"),
        "unexpected error: {err}"
    );
}
