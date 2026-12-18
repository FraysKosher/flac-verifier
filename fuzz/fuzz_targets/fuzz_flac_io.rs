// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 FLAC VERIFIER Contributors
#![no_main]

use std::io::Cursor;
use std::sync::atomic::{AtomicBool, Ordering};

use libfuzzer_sys::fuzz_target;

use flac_verifier_core::analyze_flac_bytes;
use flac_verifier_core::flac_io::{
    parse_flac_header_reader, stream_flac_planar_cancellable, verify_signature_reader,
};
use flac_verifier_core::spectral::SpectralMode;

const MAX_FUZZ_FLAC_BYTES: usize = 2 * 1024 * 1024;
const MAX_FUZZ_DECODED_SAMPLES: u64 = 524_288;
const MAX_FULL_ANALYSIS_CHANNELS: u32 = 8;
const MAX_FULL_ANALYSIS_SAMPLE_RATE: u32 = 384_000;
const MAX_FULL_ANALYSIS_TOTAL_SAMPLES: u64 = 262_144;

fuzz_target!(|data: &[u8]| {
    if data.is_empty() || data.len() > MAX_FUZZ_FLAC_BYTES {
        return;
    }

    // Separate control bits from valid `fLaC` / `ID3` magic prefixes so valid
    // FLAC streams never get sliced or have their SpectralMode locked to `102 % 3`.
    let (ctrl, payload) = if data.starts_with(b"fLaC") || data.starts_with(b"ID3") {
        let ctrl = data.last().copied().unwrap_or(0) ^ (data.len() as u8);
        (ctrl, data)
    } else {
        (data[0], &data[1..])
    };

    let op = ctrl & 0x03;
    match op {
        0 => {
            // Path 0: signature and metadata header parser robustness
            let mut sig_cursor = Cursor::new(payload);
            let _ = verify_signature_reader(&mut sig_cursor);

            let mut hdr_cursor = Cursor::new(payload);
            if let Ok(header) = parse_flac_header_reader(&mut hdr_cursor) {
                let _ = header.to_metadata();
            }
        }
        1 => {
            // Path 1: bounded streaming decoder robustness
            let mut hdr_cursor = Cursor::new(payload);
            if let Ok(header) = parse_flac_header_reader(&mut hdr_cursor) {
                let _ = header.to_metadata();
                let cancel = AtomicBool::new(false);
                let mut decoded_samples = 0u64;
                let stream_cursor = Cursor::new(payload);
                let _ = stream_flac_planar_cancellable(
                    stream_cursor,
                    &header,
                    Some(&cancel),
                    |ch_slices, n_frames, _offset| {
                        let frame_samples =
                            (n_frames as u64).saturating_mul(ch_slices.len() as u64);
                        decoded_samples = decoded_samples.saturating_add(frame_samples);
                        if decoded_samples >= MAX_FUZZ_DECODED_SAMPLES {
                            cancel.store(true, Ordering::Relaxed);
                        }
                    },
                );
            }
        }
        _ => {
            // Path 2 | 3: full pipeline analysis only after pre-flight bounds and
            // bounded streaming pass succeed (prevents constant-subframe bombs).
            let mut hdr_cursor = Cursor::new(payload);
            let Ok(header) = parse_flac_header_reader(&mut hdr_cursor) else {
                return;
            };
            if header.channels == 0
                || header.channels > MAX_FULL_ANALYSIS_CHANNELS
                || !(1..=MAX_FULL_ANALYSIS_SAMPLE_RATE).contains(&header.sample_rate)
                || header.total_samples > MAX_FULL_ANALYSIS_TOTAL_SAMPLES
            {
                return;
            }

            let cancel = AtomicBool::new(false);
            let mut decoded_samples = 0u64;
            let preflight_cursor = Cursor::new(payload);
            let preflight = stream_flac_planar_cancellable(
                preflight_cursor,
                &header,
                Some(&cancel),
                |ch_slices, n_frames, _offset| {
                    let frame_samples = (n_frames as u64).saturating_mul(ch_slices.len() as u64);
                    decoded_samples = decoded_samples.saturating_add(frame_samples);
                    if decoded_samples > MAX_FUZZ_DECODED_SAMPLES {
                        cancel.store(true, Ordering::Relaxed);
                    }
                },
            );
            if preflight.is_err()
                || cancel.load(Ordering::Relaxed)
                || decoded_samples > MAX_FUZZ_DECODED_SAMPLES
            {
                return;
            }

            let mode = match (ctrl >> 2) % 3 {
                0 => SpectralMode::Center,
                1 => SpectralMode::Full,
                _ => SpectralMode::Seconds,
            };
            let seconds = if mode == SpectralMode::Seconds {
                Some(1.0)
            } else {
                None
            };
            let _ = analyze_flac_bytes(payload, "fuzz_track.flac", mode, seconds);
        }
    }
});
