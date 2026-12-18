// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 FLAC VERIFIER Contributors
#![no_main]

use libfuzzer_sys::fuzz_target;

use flac_verifier_core::fft::{Complex32, Dct4Plan, RealFftPlan};

const MAX_FINITE_AMP: f32 = 1.0e3;

fuzz_target!(|data: &[u8]| {
    if data.len() < 3 {
        return;
    }

    // Valid even sizes in 2..=16384 as required by RealFftPlan (even packing) and Dct4Plan.
    let raw_half = u16::from_le_bytes([data[0], data[1]]) as usize;
    let n = ((raw_half % 8192) + 1) * 2;
    let fill_mode = data[2];
    let payload = &data[3..];

    let mut input = vec![0.0_f32; n];
    if !payload.is_empty() {
        let mut idx = 0usize;
        for chunk in payload.chunks_exact(4) {
            if idx >= n {
                break;
            }
            input[idx] = f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
            idx += 1;
        }
        if fill_mode & 1 != 0 && idx > 0 && idx < n {
            for i in idx..n {
                input[i] = input[i % idx];
            }
        }
    }

    let rfft = RealFftPlan::new(n);
    let n_bins = n / 2 + 1;
    let mut rfft_out = vec![Complex32::default(); n_bins];
    let mut rfft_inv = vec![0.0_f32; n];
    let mut rfft_scratch = rfft.make_scratch();

    let dct4 = Dct4Plan::new(n);
    let mut dct_out = vec![0.0_f32; n];
    let mut dct_scratch = dct4.make_scratch();

    // 1. Robustness path: arbitrary f32 / Complex32 bit patterns (including NaN/Inf/subnormals)
    rfft.process(&input, &mut rfft_out, &mut rfft_scratch);
    rfft.process_inverse(&rfft_out, &mut rfft_inv, &mut rfft_scratch);

    let mut arb_spec = vec![Complex32::default(); n_bins];
    for (i, chunk) in payload.chunks_exact(8).take(n_bins).enumerate() {
        let re = f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
        let im = f32::from_le_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]);
        arb_spec[i] = Complex32::new(re, im);
    }
    rfft.process_inverse(&arb_spec, &mut rfft_inv, &mut rfft_scratch);
    dct4.process(&input, &mut dct_out, &mut dct_scratch);

    // 2. Valid bounded finite numerical invariants path (|x| <= 1e3)
    let bounded_input: Vec<f32> = input
        .iter()
        .map(|&v| {
            if v.is_finite() {
                v.clamp(-MAX_FINITE_AMP, MAX_FINITE_AMP)
            } else {
                0.0
            }
        })
        .collect();
    let max_abs = bounded_input
        .iter()
        .copied()
        .map(f32::abs)
        .fold(0.0_f32, f32::max);
    let scale_tol = 1e-3 * (max_abs + 1.0) * (n as f32).sqrt();
    let rel_tol = 1e-3_f64 * (n as f64).sqrt() * 0.1 + 1e-4;
    let time_energy: f64 = bounded_input.iter().map(|&x| (x as f64) * (x as f64)).sum();

    // 2a. RFFT roundtrip and Parseval energy conservation
    rfft.process(&bounded_input, &mut rfft_out, &mut rfft_scratch);
    rfft.process_inverse(&rfft_out, &mut rfft_inv, &mut rfft_scratch);
    for (i, (&orig, &rec)) in bounded_input.iter().zip(rfft_inv.iter()).enumerate() {
        assert!(rec.is_finite(), "non-finite IRFFT output n={n} i={i}");
        assert!(
            (orig - rec).abs() <= scale_tol,
            "RFFT reconstruction mismatch n={n} i={i}: orig={orig}, rec={rec}, tol={scale_tol}"
        );
    }

    let half = n / 2;
    let dc_sq = (rfft_out[0].re as f64).powi(2) + (rfft_out[0].im as f64).powi(2);
    let nyq_sq = (rfft_out[half].re as f64).powi(2) + (rfft_out[half].im as f64).powi(2);
    let mut interior_sq = 0.0_f64;
    for c in &rfft_out[1..half] {
        interior_sq += (c.re as f64).powi(2) + (c.im as f64).powi(2);
    }
    let rfft_energy = (dc_sq + nyq_sq + 2.0 * interior_sq) / (n as f64);
    assert!(rfft_energy.is_finite(), "non-finite RFFT energy n={n}");
    assert!(
        (time_energy - rfft_energy).abs() <= rel_tol * time_energy.max(1.0),
        "RFFT Parseval mismatch n={n}: time={time_energy}, freq={rfft_energy}, tol={rel_tol}"
    );

    // 2b. Orthogonal DCT-IV involution and Parseval energy conservation
    dct4.process(&bounded_input, &mut dct_out, &mut dct_scratch);
    let mut dct_back = vec![0.0_f32; n];
    dct4.process(&dct_out, &mut dct_back, &mut dct_scratch);
    let mut dct_energy = 0.0_f64;
    for (i, (&orig, (&coef, &rec))) in bounded_input
        .iter()
        .zip(dct_out.iter().zip(dct_back.iter()))
        .enumerate()
    {
        assert!(
            coef.is_finite() && rec.is_finite(),
            "non-finite DCT4 output n={n} i={i}"
        );
        assert!(
            (orig - rec).abs() <= scale_tol,
            "DCT4 involution mismatch n={n} i={i}: orig={orig}, rec={rec}, tol={scale_tol}"
        );
        dct_energy += (coef as f64) * (coef as f64);
    }
    assert!(
        (time_energy - dct_energy).abs() <= rel_tol * time_energy.max(1.0),
        "DCT4 Parseval mismatch n={n}: time={time_energy}, dct={dct_energy}, tol={rel_tol}"
    );

    // 3. Fused 8-frame MDCT sliding batch when N % 4 == 0 (robustness + scalar parity)
    if n.is_multiple_of(4) && n <= 4096 {
        let window = vec![0.5_f32; 2 * n];
        let mut batch_scratch = dct4.make_batch8_scratch();

        let mut sig_arb = vec![0.0_f32; 2 * n + 8];
        let copy_len = input.len().min(sig_arb.len());
        sig_arb[..copy_len].copy_from_slice(&input[..copy_len]);
        dct4.mdct_sliding_batch8(&sig_arb, 0, &window, &mut batch_scratch);

        let mut sig_fin = vec![0.0_f32; 2 * n + 8];
        sig_fin[..copy_len].copy_from_slice(&bounded_input[..copy_len]);
        dct4.mdct_sliding_batch8(&sig_fin, 0, &window, &mut batch_scratch);

        let mut folded = vec![0.0_f32; n];
        let mut scalar_out = vec![0.0_f32; n];
        for lane in 0..8 {
            let frame = &sig_fin[lane..lane + 2 * n];
            for i in 0..half {
                folded[i] = -(frame[n + half - 1 - i] * window[n + half - 1 - i])
                    - (frame[n + half + i] * window[n + half + i]);
                folded[half + i] = frame[i] * window[i] - frame[n - 1 - i] * window[n - 1 - i];
            }
            dct4.process(&folded, &mut scalar_out, &mut dct_scratch);
            for (k, (row, &e)) in batch_scratch.out.iter().zip(scalar_out.iter()).enumerate() {
                let g = row[lane];
                assert!(
                    g.is_finite(),
                    "non-finite MDCT batch8 output n={n} lane={lane} k={k}"
                );
                assert!(
                    (g - e).abs() <= scale_tol,
                    "MDCT batch8 vs scalar mismatch n={n} lane={lane} k={k}: got={g}, exp={e}, tol={scale_tol}"
                );
            }
        }
    }
});
