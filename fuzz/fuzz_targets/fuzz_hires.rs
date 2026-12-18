// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 FLAC VERIFIER Contributors
#![no_main]

use libfuzzer_sys::fuzz_target;
use serde_json::Value;

use flac_verifier_core::hires::{
    analyze_quiet_24bit_floor, assess_hires_authenticity, HiresMorphology,
};

const MAX_SPECTRUM_BINS: usize = 8192;
const MAX_QUIET_FLOATS: usize = 65_536;

fn read_opt_f64(bytes: &mut &[u8]) -> Option<f64> {
    if bytes.is_empty() {
        return None;
    }
    let present = (bytes[0] & 1) != 0;
    *bytes = &bytes[1..];
    if !present || bytes.len() < 8 {
        return None;
    }
    let v = f64::from_le_bytes(bytes[..8].try_into().unwrap());
    *bytes = &bytes[8..];
    Some(v)
}

fuzz_target!(|data: &[u8]| {
    if data.len() < 12 {
        return;
    }

    let hires_sr = match data[0] % 6 {
        0 => 44_100,
        1 => 88_200,
        2 => 96_000,
        3 => 176_400,
        4 => 192_000,
        _ => u32::from_le_bytes([data[0], data[1], data[2], data[3]]),
    };
    let quiet_sr = match data[4] % 5 {
        0 => 41_000,
        1 => 44_100,
        2 => 48_000,
        3 => 96_000,
        _ => u32::from_le_bytes([data[4], data[5], data[6], data[7]]),
    };
    let quiet_ch = (data[8] as usize) % 9; // 0..=8
    let is_stationary = (data[9] & 1) != 0;
    let mismatch_len = (data[10] & 1) != 0;

    let mut rest = &data[11..];
    let cutoff_hz = read_opt_f64(&mut rest);
    let ceiling_hz = read_opt_f64(&mut rest);

    // 1. Robustness path: arbitrary/unsorted/mismatched/non-finite inputs
    let raw_f64s: Vec<f64> = rest
        .chunks_exact(8)
        .take(MAX_SPECTRUM_BINS * 2)
        .map(|c| f64::from_le_bytes(c.try_into().unwrap()))
        .collect();
    let half = raw_f64s.len() / 2;
    let (arb_freqs, arb_spec) = raw_f64s.split_at(half);
    let spec_len = if mismatch_len && !arb_spec.is_empty() {
        arb_spec.len() - 1
    } else {
        arb_spec.len()
    };
    let _ = assess_hires_authenticity(
        arb_freqs,
        &arb_spec[..spec_len],
        hires_sr,
        cutoff_hz,
        ceiling_hz,
    );

    if !raw_f64s.is_empty() {
        let n = raw_f64s.len().min(MAX_SPECTRUM_BINS);
        let nyq = (hires_sr as f64) * 0.5;
        let denom = n.saturating_sub(1).max(1) as f64;
        let mono_freqs: Vec<f64> = (0..n).map(|k| (k as f64) * nyq / denom).collect();
        let _ =
            assess_hires_authenticity(&mono_freqs, &raw_f64s[..n], hires_sr, cutoff_hz, ceiling_hz);
    }

    let quiet_audio: Vec<f32> = rest
        .chunks_exact(4)
        .take(MAX_QUIET_FLOATS)
        .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
        .collect();
    let _ = analyze_quiet_24bit_floor(&quiet_audio, quiet_ch, quiet_sr, is_stationary);

    // 2. Valid bounded finite contract path
    let valid_hires_sr = match data[0] % 5 {
        0 => 44_100,
        1 => 88_200,
        2 => 96_000,
        3 => 176_400,
        _ => 192_000,
    };
    if !raw_f64s.is_empty() {
        let n = raw_f64s.len().clamp(2, MAX_SPECTRUM_BINS);
        let nyq = (valid_hires_sr as f64) * 0.5;
        let mono_freqs: Vec<f64> = (0..n)
            .map(|k| (k as f64) * nyq / ((n - 1) as f64))
            .collect();
        let bounded_spec: Vec<f64> = (0..n)
            .map(|i| {
                let v = raw_f64s[i % raw_f64s.len()];
                if v.is_finite() {
                    v.clamp(-160.0, 20.0)
                } else {
                    -60.0
                }
            })
            .collect();
        let valid_cutoff = cutoff_hz
            .filter(|v| v.is_finite())
            .map(|v| v.clamp(0.0, nyq));
        let valid_ceiling = ceiling_hz
            .filter(|v| v.is_finite())
            .map(|v| v.clamp(0.0, nyq));

        let res = assess_hires_authenticity(
            &mono_freqs,
            &bounded_spec,
            valid_hires_sr,
            valid_cutoff,
            valid_ceiling,
        );
        assert!(
            res.nyquist_gradient_db_khz.is_finite(),
            "non-finite nyquist_gradient_db_khz: {}",
            res.nyquist_gradient_db_khz
        );
        assert!(
            res.ultrasonic_jump_db.is_finite(),
            "non-finite ultrasonic_jump_db: {}",
            res.ultrasonic_jump_db
        );
        assert!(
            res.mirror_correlation_22k.is_finite(),
            "non-finite mirror_correlation_22k: {}",
            res.mirror_correlation_22k
        );
        assert!(
            (-1.0001..=1.0001).contains(&res.mirror_correlation_22k),
            "mirror_correlation_22k out of [-1, 1]: {}",
            res.mirror_correlation_22k
        );
        if valid_hires_sr < 88_200 {
            assert_eq!(res.morphology, HiresMorphology::NotApplicable);
        }
    }

    let valid_quiet_ch = ((data[8] as usize) % 8) + 1;
    let valid_quiet_sr = match data[4] % 3 {
        0 => 44_100,
        1 => 48_000,
        _ => 96_000,
    };
    let valid_quiet_audio: Vec<f32> = quiet_audio
        .iter()
        .map(|&v| {
            if v.is_finite() {
                v.clamp(-1.0, 1.0)
            } else {
                0.0
            }
        })
        .collect();
    let quiet_map = analyze_quiet_24bit_floor(
        &valid_quiet_audio,
        valid_quiet_ch,
        valid_quiet_sr,
        is_stationary,
    );
    for (k, v) in &quiet_map {
        if let Value::Number(num) = v {
            assert!(
                num.as_f64().is_some_and(f64::is_finite),
                "non-finite quiet floor metric {k}: {v}"
            );
        }
    }
});
