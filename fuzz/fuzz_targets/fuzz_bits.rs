// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 FLAC VERIFIER Contributors
#![no_main]

use libfuzzer_sys::fuzz_target;

use flac_verifier_core::bits::{
    classify_from_clip_stats, peak_abs_planar, ClippingAccumulator, DrAccumulator,
    ForensicBitsAccumulator, StreamingBitDepthAccumulator, FRAMES_BY_BLOCK,
};
use flac_verifier_core::model::ClipStats;

const MAX_FUZZ_SAMPLES: usize = 65_536;

fn next_f64_opt(bytes: &mut &[u8]) -> Option<f64> {
    if bytes.is_empty() {
        return None;
    }
    let present = (bytes[0] & 1) != 0;
    *bytes = &bytes[1..];
    if !present || bytes.len() < 8 {
        return None;
    }
    let val = f64::from_le_bytes(bytes[..8].try_into().unwrap());
    *bytes = &bytes[8..];
    Some(val)
}

fn assert_dr_equiv(dr_int: Option<f64>, dr_pln: Option<f64>) {
    match (dr_int, dr_pln) {
        (None, None) => {}
        (Some(a), Some(b)) => {
            assert!(
                a.is_finite() && b.is_finite(),
                "non-finite DR output: int={a}, pln={b}"
            );
            assert!(
                (a - b).abs() <= 0.1 + 1e-9,
                "DR interleaved vs planar mismatch: int={a}, pln={b}"
            );
        }
        _ => panic!("DR presence mismatch: int={dr_int:?}, pln={dr_pln:?}"),
    }
}

fuzz_target!(|data: &[u8]| {
    if data.len() < 16 {
        return;
    }

    let raw_ch = data[0] as usize;
    let channels_arg = raw_ch % 17; // 0..=16 (0 tests internal clamping)
    let eff_ch = channels_arg.max(1);

    let bits = match data[1] % 8 {
        0 => 8,
        1 => 16,
        2 => 20,
        3 => 24,
        4 => 32,
        _ => (data[1] % 32) as u32 + 1,
    };

    let sample_rate = match data[2] % 6 {
        0 => 44_100,
        1 => 48_000,
        2 => 96_000,
        3 => 176_400,
        4 => 192_000,
        _ => u32::from_le_bytes([data[2], data[3], data[4], data[5]]),
    };

    let total_frames = u64::from_le_bytes([
        data[6], data[7], data[8], data[9], data[10], data[11], data[12], data[13],
    ]);
    let split_seed = data[14] as usize;
    let flags = data[15];

    let mut rest = &data[16..];
    let ceiling_hz = next_f64_opt(&mut rest);
    let cutoff_hz = next_f64_opt(&mut rest);
    let nyquist_hz = next_f64_opt(&mut rest);
    let edge_grad = next_f64_opt(&mut rest);

    let samples: Vec<i32> = rest
        .chunks_exact(4)
        .take(MAX_FUZZ_SAMPLES)
        .map(|c| i32::from_le_bytes([c[0], c[1], c[2], c[3]]))
        .collect();

    let n_frames_int = samples.len() / eff_ch;
    let aligned = &samples[..n_frames_int * eff_ch];

    let mut planar_vecs: Vec<Vec<i32>> = vec![Vec::with_capacity(n_frames_int); eff_ch];
    for frame in aligned.chunks_exact(eff_ch) {
        for ch in 0..eff_ch {
            planar_vecs[ch].push(frame[ch]);
        }
    }

    let has_codec_sig = (flags & 1) != 0;
    let smooth_acoustic = (flags & 2) != 0;
    let valid_contract = channels_arg >= 1
        && sample_rate >= 8000
        && matches!(bits, 8 | 16 | 20 | 24 | 32)
        && n_frames_int > 0;

    if valid_contract {
        // 1. Differential oracle between interleaved and planar accumulators
        let mut dr_int = DrAccumulator::new(sample_rate, channels_arg, bits);
        let mut fb_int = ForensicBitsAccumulator::new(bits, sample_rate, channels_arg);
        let mut bdi_int = StreamingBitDepthAccumulator::new(bits, total_frames);
        let mut clip_int = ClippingAccumulator::new(channels_arg, bits);

        let mut dr_pln = DrAccumulator::new(sample_rate, channels_arg, bits);
        let mut fb_pln = ForensicBitsAccumulator::new(bits, sample_rate, channels_arg);
        let mut bdi_pln = StreamingBitDepthAccumulator::new(bits, total_frames);
        let mut clip_pln = ClippingAccumulator::new(channels_arg, bits);

        // Feed identical FRAMES_BY_BLOCK-aligned chunks to both paths
        let step = (split_seed % 64) + 1;
        let mut pos = 0usize;
        while pos < n_frames_int {
            let cur_off = pos as u64;
            let rem_in_blk = FRAMES_BY_BLOCK - ((cur_off as usize) % FRAMES_BY_BLOCK);
            let take = step.min(n_frames_int - pos).min(rem_in_blk);
            let int_slice = &aligned[pos * eff_ch..(pos + take) * eff_ch];
            let slices: Vec<&[i32]> = planar_vecs.iter().map(|v| &v[pos..pos + take]).collect();
            let block_max = peak_abs_planar(&slices, take) as i64;

            dr_int.add_interleaved_i32(int_slice);
            fb_int.add_interleaved_i32(int_slice);
            bdi_int.add_block_i32(int_slice, take, cur_off);
            clip_int.add_interleaved_i32(int_slice, block_max);

            dr_pln.update_planar(&slices, take);
            fb_pln.update_planar(&slices, take);
            bdi_pln.update_planar(&slices, take, cur_off);
            clip_pln.update_planar(&slices, take, block_max);

            pos += take;
        }

        assert_dr_equiv(dr_int.finalize(), dr_pln.finalize());

        let fb_int_rep = fb_int.finalize();
        let fb_pln_rep = fb_pln.finalize();
        assert_eq!(
            serde_json::to_value(&fb_int_rep).unwrap(),
            serde_json::to_value(&fb_pln_rep).unwrap(),
            "ForensicBitsReport planar vs interleaved mismatch"
        );

        let bdi_int_rep = bdi_int.finalize(Some(fb_int_rep));
        let bdi_pln_rep = bdi_pln.finalize(Some(fb_pln_rep));
        assert_eq!(
            serde_json::to_value(&bdi_int_rep).unwrap(),
            serde_json::to_value(&bdi_pln_rep).unwrap(),
            "BitDepthReport planar vs interleaved mismatch"
        );

        let (clip_rep_int, clip_stats_int) = clip_int.finalize();
        let (clip_rep_pln, clip_stats_pln) = clip_pln.finalize();
        assert_eq!(
            serde_json::to_value(&clip_rep_int).unwrap(),
            serde_json::to_value(&clip_rep_pln).unwrap(),
            "ClipReport planar vs interleaved mismatch"
        );
        assert_eq!(
            serde_json::to_value(clip_stats_int).unwrap(),
            serde_json::to_value(clip_stats_pln).unwrap(),
            "ClipStats planar vs interleaved mismatch"
        );

        let cls_int = classify_from_clip_stats(
            clip_stats_int,
            ceiling_hz,
            cutoff_hz,
            nyquist_hz,
            edge_grad,
            has_codec_sig,
            smooth_acoustic,
        );
        let cls_pln = classify_from_clip_stats(
            clip_stats_pln,
            ceiling_hz,
            cutoff_hz,
            nyquist_hz,
            edge_grad,
            has_codec_sig,
            smooth_acoustic,
        );
        assert_eq!(
            cls_int, cls_pln,
            "classify_from_clip_stats planar vs interleaved mismatch"
        );
    } else {
        // 2. Arbitrary-input robustness path (0 channels, non-standard bits/rates, empty blocks)
        let mut dr_int = DrAccumulator::new(sample_rate, channels_arg, bits);
        let mut fb_int = ForensicBitsAccumulator::new(bits, sample_rate, channels_arg);
        let mut bdi_int = StreamingBitDepthAccumulator::new(bits, total_frames);
        let mut clip_int = ClippingAccumulator::new(channels_arg, bits);

        if !aligned.is_empty() {
            let mut block_max_abs = 0i64;
            for &s in aligned {
                let a = s.unsigned_abs() as i64;
                if a > block_max_abs {
                    block_max_abs = a;
                }
            }
            dr_int.add_interleaved_i32(aligned);
            fb_int.add_interleaved_i32(aligned);
            bdi_int.add_block_i32(aligned, n_frames_int, 0);
            clip_int.add_interleaved_i32(aligned, block_max_abs);
        }

        let _ = dr_int.finalize();
        let fb_int_rep = fb_int.finalize();
        let _ = bdi_int.finalize(Some(fb_int_rep));
        let (_, clip_stats_int) = clip_int.finalize();

        let mut dr_pln = DrAccumulator::new(sample_rate, channels_arg, bits);
        let mut fb_pln = ForensicBitsAccumulator::new(bits, sample_rate, channels_arg);
        let mut bdi_pln = StreamingBitDepthAccumulator::new(bits, total_frames);
        let mut clip_pln = ClippingAccumulator::new(channels_arg, bits);

        let step = (split_seed % 64) + 1;
        let mut pos = 0usize;
        while pos < n_frames_int {
            let take = step.min(n_frames_int - pos);
            let slices: Vec<&[i32]> = planar_vecs.iter().map(|v| &v[pos..pos + take]).collect();
            let block_max = peak_abs_planar(&slices, take) as i64;
            dr_pln.update_planar(&slices, take);
            fb_pln.update_planar(&slices, take);
            bdi_pln.update_planar(&slices, take, pos as u64);
            clip_pln.update_planar(&slices, take, block_max);
            pos += take;
        }

        let _ = dr_pln.finalize();
        let fb_pln_rep = fb_pln.finalize();
        let _ = bdi_pln.finalize(Some(fb_pln_rep));
        let (_, clip_stats_pln) = clip_pln.finalize();

        let _ = classify_from_clip_stats(
            clip_stats_int,
            ceiling_hz,
            cutoff_hz,
            nyquist_hz,
            edge_grad,
            has_codec_sig,
            smooth_acoustic,
        );
        let _ = classify_from_clip_stats(
            clip_stats_pln,
            ceiling_hz,
            cutoff_hz,
            nyquist_hz,
            edge_grad,
            has_codec_sig,
            smooth_acoustic,
        );
    }

    // 3. Vector 6 synthetic ClipStats classification robustness (including NaN/Inf floats)
    let synth_stats = ClipStats {
        events: split_seed,
        short_events: split_seed / 2,
        total_samples: samples.len(),
        max_streak: (flags as usize) + 1,
        clip_runs: (flags as usize) & 0x0F,
    };
    let _ = classify_from_clip_stats(
        synth_stats,
        ceiling_hz,
        cutoff_hz,
        nyquist_hz,
        edge_grad,
        has_codec_sig,
        smooth_acoustic,
    );
});
