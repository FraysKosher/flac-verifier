// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 FLAC VERIFIER Contributors
//! Zero-dependency pure-Rust `f32` FFT / RFFT / IRFFT / orthogonal DCT-IV engine.
//!
//! - `Radix2Plan`: fast in-place power-of-2 complex FFT.
//! - `MixedRadixPlan`: Cooley-Tukey `2^a * 3^b * 5^c` complex FFT (accelerates
//!   CELT-960 `M=480`, EnCodec `15360`, Musepack `36`, and MDCT-36 `M=9`).
//! - `BluesteinPlan`: O(N log N) chirp-z fallback for arbitrary prime factors.
//! - `RealFftPlan`: half-size complex packing for even `N` (forward & inverse),
//!   matching `pypocketfft.r2c` (`fct = 0`) and `pypocketfft.c2r` (`fct = 1/N`).
//! - `Dct4Plan`: fast orthogonal DCT-IV for even `N` via `N/2`-point complex FFT,
//!   matching `scipy.fft.dct(..., type=4, norm="ortho")` / `pypocketfft.dct`.

#![allow(clippy::needless_range_loop)]

use std::f64::consts::PI;
#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
use std::sync::OnceLock;

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
#[inline]
pub(crate) fn cpu_has_avx2_fma() -> bool {
    static FLAG: OnceLock<bool> = OnceLock::new();
    *FLAG.get_or_init(|| {
        std::arch::is_x86_feature_detected!("avx2") && std::arch::is_x86_feature_detected!("fma")
    })
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Complex32 {
    pub re: f32,
    pub im: f32,
}

impl Complex32 {
    #[inline]
    pub const fn new(re: f32, im: f32) -> Self {
        Self { re, im }
    }

    #[inline]
    #[allow(clippy::should_implement_trait)]
    pub fn add(self, rhs: Self) -> Self {
        Self {
            re: self.re + rhs.re,
            im: self.im + rhs.im,
        }
    }

    #[inline]
    #[allow(clippy::should_implement_trait)]
    pub fn sub(self, rhs: Self) -> Self {
        Self {
            re: self.re - rhs.re,
            im: self.im - rhs.im,
        }
    }

    #[inline]
    #[allow(clippy::should_implement_trait)]
    pub fn mul(self, rhs: Self) -> Self {
        Self {
            re: self.re * rhs.re - self.im * rhs.im,
            im: self.re * rhs.im + self.im * rhs.re,
        }
    }

    #[inline]
    pub fn conj(self) -> Self {
        Self {
            re: self.re,
            im: -self.im,
        }
    }
}

#[inline(always)]
fn add8(a: [f32; 8], b: [f32; 8]) -> [f32; 8] {
    [
        a[0] + b[0], a[1] + b[1], a[2] + b[2], a[3] + b[3],
        a[4] + b[4], a[5] + b[5], a[6] + b[6], a[7] + b[7],
    ]
}

#[inline(always)]
fn sub8(a: [f32; 8], b: [f32; 8]) -> [f32; 8] {
    [
        a[0] - b[0], a[1] - b[1], a[2] - b[2], a[3] - b[3],
        a[4] - b[4], a[5] - b[5], a[6] - b[6], a[7] - b[7],
    ]
}

#[inline(always)]
fn scale8(a: [f32; 8], s: f32) -> [f32; 8] {
    [
        a[0] * s, a[1] * s, a[2] * s, a[3] * s,
        a[4] * s, a[5] * s, a[6] * s, a[7] * s,
    ]
}

#[inline(always)]
fn cmul_s8(ar: [f32; 8], ai: [f32; 8], tw: Complex32) -> ([f32; 8], [f32; 8]) {
    let tr = tw.re;
    let ti = tw.im;
    (
        [
            ar[0] * tr - ai[0] * ti, ar[1] * tr - ai[1] * ti,
            ar[2] * tr - ai[2] * ti, ar[3] * tr - ai[3] * ti,
            ar[4] * tr - ai[4] * ti, ar[5] * tr - ai[5] * ti,
            ar[6] * tr - ai[6] * ti, ar[7] * tr - ai[7] * ti,
        ],
        [
            ar[0] * ti + ai[0] * tr, ar[1] * ti + ai[1] * tr,
            ar[2] * ti + ai[2] * tr, ar[3] * ti + ai[3] * tr,
            ar[4] * ti + ai[4] * tr, ar[5] * ti + ai[5] * tr,
            ar[6] * ti + ai[6] * tr, ar[7] * ti + ai[7] * tr,
        ],
    )
}

/// Precomputed power-of-2 complex FFT plan (forward or inverse, unnormalized).
pub struct Radix2Plan {
    n: usize,
    bitrev: Vec<usize>,
    twiddles_fwd: Vec<Complex32>,
    twiddles_inv: Vec<Complex32>,
}

impl Radix2Plan {
    pub fn new(n: usize) -> Self {
        assert!(n.is_power_of_two() && n >= 1);
        let bits = n.trailing_zeros();
        let bitrev: Vec<usize> = (0..n)
            .map(|i| {
                if bits == 0 {
                    0
                } else {
                    i.reverse_bits() >> (usize::BITS - bits)
                }
            })
            .collect();

        let mut twiddles_fwd = Vec::with_capacity(n);
        let mut twiddles_inv = Vec::with_capacity(n);
        let mut len = 2;
        while len <= n {
            let half = len / 2;
            let step = -2.0 * PI / (len as f64);
            for k in 0..half {
                let ang = step * (k as f64);
                let c = ang.cos() as f32;
                let s = ang.sin() as f32;
                twiddles_fwd.push(Complex32::new(c, s));
                twiddles_inv.push(Complex32::new(c, -s));
            }
            len <<= 1;
        }

        Self {
            n,
            bitrev,
            twiddles_fwd,
            twiddles_inv,
        }
    }

    pub fn process_in_place(&self, buf: &mut [Complex32], inverse: bool) {
        let n = self.n;
        assert_eq!(buf.len(), n, "Radix2Plan::process_in_place buffer length mismatch");
        if n <= 1 {
            return;
        }
        #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
        if n >= 8 && cpu_has_avx2_fma() {
            // SAFETY: `buf.len() == self.n` checked above and runtime CPU features (`avx2` + `fma`) verified.
            unsafe {
                self.process_in_place_avx2(buf, inverse);
            }
            return;
        }
        #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
        if n >= 8 {
            // SAFETY: `buf.len() == self.n` checked above and compile-time `target_feature = "simd128"` active.
            unsafe {
                self.process_in_place_wasm_simd128(buf, inverse);
            }
            return;
        }
        self.process_in_place_scalar(buf, inverse);
    }

    fn process_in_place_scalar(&self, buf: &mut [Complex32], inverse: bool) {
        let n = self.n;
        for i in 0..n {
            let j = self.bitrev[i];
            if i < j {
                buf.swap(i, j);
            }
        }

        // Stage len = 2 (twiddle = 1).
        for base in (0..n).step_by(2) {
            let u = buf[base];
            let v = buf[base + 1];
            buf[base] = u.add(v);
            buf[base + 1] = u.sub(v);
        }
        if n == 2 {
            return;
        }

        // Stage len = 4 (twiddles = 1, +-i).
        if inverse {
            for base in (0..n).step_by(4) {
                let u0 = buf[base];
                let v0 = buf[base + 2];
                buf[base] = u0.add(v0);
                buf[base + 2] = u0.sub(v0);

                let u1 = buf[base + 1];
                let v1 = buf[base + 3];
                let rot = Complex32::new(-v1.im, v1.re);
                buf[base + 1] = u1.add(rot);
                buf[base + 3] = u1.sub(rot);
            }
        } else {
            for base in (0..n).step_by(4) {
                let u0 = buf[base];
                let v0 = buf[base + 2];
                buf[base] = u0.add(v0);
                buf[base + 2] = u0.sub(v0);

                let u1 = buf[base + 1];
                let v1 = buf[base + 3];
                let rot = Complex32::new(v1.im, -v1.re);
                buf[base + 1] = u1.add(rot);
                buf[base + 3] = u1.sub(rot);
            }
        }
        if n == 4 {
            return;
        }

        // Stages len >= 8: fuse pairs (len, 2*len) into Radix-4 butterflies.
        let tw = if inverse {
            &self.twiddles_inv
        } else {
            &self.twiddles_fwd
        };
        let mut tw_off = 1usize + 2usize;
        let mut len = 8usize;
        while len * 2 <= n {
            let q = len >> 1;
            let len4 = len << 1;
            let tw1 = &tw[tw_off..tw_off + q];
            let tw2 = &tw[tw_off + q..tw_off + q + len];
            for base in (0..n).step_by(len4) {
                for k in 0..q {
                    let i0 = base + k;
                    let i1 = i0 + q;
                    let i2 = i1 + q;
                    let i3 = i2 + q;

                    let w1 = tw1[k];
                    let w2 = tw2[k];
                    let w2_q = if inverse {
                        Complex32::new(-w2.im, w2.re)
                    } else {
                        Complex32::new(w2.im, -w2.re)
                    };

                    let x0 = buf[i0];
                    let t1 = buf[i1].mul(w1);
                    let a0 = x0.add(t1);
                    let a1 = x0.sub(t1);

                    let x2 = buf[i2];
                    let t3 = buf[i3].mul(w1);
                    let a2 = x2.add(t3);
                    let a3 = x2.sub(t3);

                    let p2 = a2.mul(w2);
                    let p3 = a3.mul(w2_q);

                    buf[i0] = a0.add(p2);
                    buf[i2] = a0.sub(p2);
                    buf[i1] = a1.add(p3);
                    buf[i3] = a1.sub(p3);
                }
            }
            tw_off += q + len;
            len <<= 2;
        }

        if len == n {
            let half = len >> 1;
            let stage_tw = &tw[tw_off..tw_off + half];
            for k in 0..half {
                let u = buf[k];
                let v = buf[k + half].mul(stage_tw[k]);
                buf[k] = u.add(v);
                buf[k + half] = u.sub(v);
            }
        }
    }

    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    #[target_feature(enable = "avx2", enable = "fma")]
    unsafe fn process_in_place_avx2(&self, buf: &mut [Complex32], inverse: bool) {
        #[cfg(target_arch = "x86")]
        use std::arch::x86::*;
        #[cfg(target_arch = "x86_64")]
        use std::arch::x86_64::*;

        #[inline(always)]
        unsafe fn cmul4(v: __m256, w: __m256) -> __m256 {
            let wr = _mm256_moveldup_ps(w);
            let wi = _mm256_movehdup_ps(w);
            let v_swap = _mm256_permute_ps(v, 0xB1);
            _mm256_fmaddsub_ps(v, wr, _mm256_mul_ps(v_swap, wi))
        }

        let n = self.n;
        for i in 0..n {
            let j = *self.bitrev.get_unchecked(i);
            if i < j {
                buf.swap(i, j);
            }
        }

        // Stage len = 2 (twiddle = 1).
        for base in (0..n).step_by(2) {
            let u = *buf.get_unchecked(base);
            let v = *buf.get_unchecked(base + 1);
            *buf.get_unchecked_mut(base) = u.add(v);
            *buf.get_unchecked_mut(base + 1) = u.sub(v);
        }

        // Stage len = 4 (twiddles = 1, +-i).
        if inverse {
            for base in (0..n).step_by(4) {
                let u0 = *buf.get_unchecked(base);
                let v0 = *buf.get_unchecked(base + 2);
                *buf.get_unchecked_mut(base) = u0.add(v0);
                *buf.get_unchecked_mut(base + 2) = u0.sub(v0);

                let u1 = *buf.get_unchecked(base + 1);
                let v1 = *buf.get_unchecked(base + 3);
                let rot = Complex32::new(-v1.im, v1.re);
                *buf.get_unchecked_mut(base + 1) = u1.add(rot);
                *buf.get_unchecked_mut(base + 3) = u1.sub(rot);
            }
        } else {
            for base in (0..n).step_by(4) {
                let u0 = *buf.get_unchecked(base);
                let v0 = *buf.get_unchecked(base + 2);
                *buf.get_unchecked_mut(base) = u0.add(v0);
                *buf.get_unchecked_mut(base + 2) = u0.sub(v0);

                let u1 = *buf.get_unchecked(base + 1);
                let v1 = *buf.get_unchecked(base + 3);
                let rot = Complex32::new(v1.im, -v1.re);
                *buf.get_unchecked_mut(base + 1) = u1.add(rot);
                *buf.get_unchecked_mut(base + 3) = u1.sub(rot);
            }
        }

        // Stages len >= 8: 4-complex-wide AVX2+FMA fused Radix-4 butterflies.
        let tw = if inverse {
            &self.twiddles_inv
        } else {
            &self.twiddles_fwd
        };
        let rot_sign = if inverse {
            _mm256_setr_ps(-0.0, 0.0, -0.0, 0.0, -0.0, 0.0, -0.0, 0.0)
        } else {
            _mm256_setr_ps(0.0, -0.0, 0.0, -0.0, 0.0, -0.0, 0.0, -0.0)
        };
        let buf_ptr = buf.as_mut_ptr() as *mut f32;
        let tw_ptr = tw.as_ptr() as *const f32;

        let mut tw_off = 1usize + 2usize;
        let mut len = 8usize;
        while len * 2 <= n {
            let q = len >> 1; // multiple of 4 since len >= 8
            let len4 = len << 1;
            let tw1_base = tw_ptr.add(tw_off * 2);
            let tw2_base = tw_ptr.add((tw_off + q) * 2);

            let mut base = 0usize;
            while base < n {
                let mut k = 0usize;
                while k < q {
                    let i0 = (base + k) * 2;
                    let i1 = i0 + q * 2;
                    let i2 = i1 + q * 2;
                    let i3 = i2 + q * 2;

                    let w1 = _mm256_loadu_ps(tw1_base.add(k * 2));
                    let w2 = _mm256_loadu_ps(tw2_base.add(k * 2));
                    let w2_q = _mm256_xor_ps(_mm256_permute_ps(w2, 0xB1), rot_sign);

                    let x0 = _mm256_loadu_ps(buf_ptr.add(i0));
                    let t1 = cmul4(_mm256_loadu_ps(buf_ptr.add(i1)), w1);
                    let a0 = _mm256_add_ps(x0, t1);
                    let a1 = _mm256_sub_ps(x0, t1);

                    let x2 = _mm256_loadu_ps(buf_ptr.add(i2));
                    let t3 = cmul4(_mm256_loadu_ps(buf_ptr.add(i3)), w1);
                    let a2 = _mm256_add_ps(x2, t3);
                    let a3 = _mm256_sub_ps(x2, t3);

                    let p2 = cmul4(a2, w2);
                    let p3 = cmul4(a3, w2_q);

                    _mm256_storeu_ps(buf_ptr.add(i0), _mm256_add_ps(a0, p2));
                    _mm256_storeu_ps(buf_ptr.add(i2), _mm256_sub_ps(a0, p2));
                    _mm256_storeu_ps(buf_ptr.add(i1), _mm256_add_ps(a1, p3));
                    _mm256_storeu_ps(buf_ptr.add(i3), _mm256_sub_ps(a1, p3));

                    k += 4;
                }
                base += len4;
            }
            tw_off += q + len;
            len <<= 2;
        }

        // Optional final radix-2 stage when log2(n) is odd (e.g. n = 8, 32, 128, 512, 2048, 8192).
        if len == n {
            let half = len >> 1; // multiple of 4 since len >= 8
            let stw_base = tw_ptr.add(tw_off * 2);
            let mut k = 0usize;
            while k < half {
                let i0 = k * 2;
                let i1 = (k + half) * 2;
                let u = _mm256_loadu_ps(buf_ptr.add(i0));
                let w = _mm256_loadu_ps(stw_base.add(k * 2));
                let v = cmul4(_mm256_loadu_ps(buf_ptr.add(i1)), w);
                _mm256_storeu_ps(buf_ptr.add(i0), _mm256_add_ps(u, v));
                _mm256_storeu_ps(buf_ptr.add(i1), _mm256_sub_ps(u, v));
                k += 4;
            }
        }
    }

    #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
    unsafe fn process_in_place_wasm_simd128(&self, buf: &mut [Complex32], inverse: bool) {
        use core::arch::wasm32::*;

        #[inline(always)]
        unsafe fn cmul2(v: v128, w: v128, neg_even: v128) -> v128 {
            let wr = i32x4_shuffle::<0, 0, 2, 2>(w, w);
            let wi = i32x4_shuffle::<1, 1, 3, 3>(w, w);
            let v_swap = i32x4_shuffle::<1, 0, 3, 2>(v, v);
            let p1 = f32x4_mul(v, wr);
            let p2 = v128_xor(f32x4_mul(v_swap, wi), neg_even);
            f32x4_add(p1, p2)
        }

        let n = self.n;
        for i in 0..n {
            let j = *self.bitrev.get_unchecked(i);
            if i < j {
                buf.swap(i, j);
            }
        }

        for base in (0..n).step_by(2) {
            let u = *buf.get_unchecked(base);
            let v = *buf.get_unchecked(base + 1);
            *buf.get_unchecked_mut(base) = u.add(v);
            *buf.get_unchecked_mut(base + 1) = u.sub(v);
        }

        if inverse {
            for base in (0..n).step_by(4) {
                let u0 = *buf.get_unchecked(base);
                let v0 = *buf.get_unchecked(base + 2);
                *buf.get_unchecked_mut(base) = u0.add(v0);
                *buf.get_unchecked_mut(base + 2) = u0.sub(v0);

                let u1 = *buf.get_unchecked(base + 1);
                let v1 = *buf.get_unchecked(base + 3);
                let rot = Complex32::new(-v1.im, v1.re);
                *buf.get_unchecked_mut(base + 1) = u1.add(rot);
                *buf.get_unchecked_mut(base + 3) = u1.sub(rot);
            }
        } else {
            for base in (0..n).step_by(4) {
                let u0 = *buf.get_unchecked(base);
                let v0 = *buf.get_unchecked(base + 2);
                *buf.get_unchecked_mut(base) = u0.add(v0);
                *buf.get_unchecked_mut(base + 2) = u0.sub(v0);

                let u1 = *buf.get_unchecked(base + 1);
                let v1 = *buf.get_unchecked(base + 3);
                let rot = Complex32::new(v1.im, -v1.re);
                *buf.get_unchecked_mut(base + 1) = u1.add(rot);
                *buf.get_unchecked_mut(base + 3) = u1.sub(rot);
            }
        }

        let tw = if inverse {
            &self.twiddles_inv
        } else {
            &self.twiddles_fwd
        };
        let neg_even = f32x4(-0.0, 0.0, -0.0, 0.0);
        let rot_sign = if inverse {
            f32x4(-0.0, 0.0, -0.0, 0.0)
        } else {
            f32x4(0.0, -0.0, 0.0, -0.0)
        };
        let buf_ptr = buf.as_mut_ptr() as *mut v128;
        let tw_cptr = tw.as_ptr();

        let mut tw_off = 1usize + 2usize;
        let mut len = 8usize;
        while len * 2 <= n {
            let q = len >> 1; // multiple of 4 (so multiple of 2 complex pairs)
            let q2 = q >> 1;
            let len4 = len << 1;
            let tw1_base = tw_cptr.add(tw_off) as *const v128;
            let tw2_base = tw_cptr.add(tw_off + q) as *const v128;

            let mut base = 0usize;
            while base < n {
                let b2 = base >> 1;
                let mut k2 = 0usize;
                while k2 < q2 {
                    let i0 = b2 + k2;
                    let i1 = i0 + q2;
                    let i2 = i1 + q2;
                    let i3 = i2 + q2;

                    let w1 = v128_load(tw1_base.add(k2));
                    let w2 = v128_load(tw2_base.add(k2));
                    let w2_q = v128_xor(i32x4_shuffle::<1, 0, 3, 2>(w2, w2), rot_sign);

                    let x0 = v128_load(buf_ptr.add(i0));
                    let t1 = cmul2(v128_load(buf_ptr.add(i1)), w1, neg_even);
                    let a0 = f32x4_add(x0, t1);
                    let a1 = f32x4_sub(x0, t1);

                    let x2 = v128_load(buf_ptr.add(i2));
                    let t3 = cmul2(v128_load(buf_ptr.add(i3)), w1, neg_even);
                    let a2 = f32x4_add(x2, t3);
                    let a3 = f32x4_sub(x2, t3);

                    let p2 = cmul2(a2, w2, neg_even);
                    let p3 = cmul2(a3, w2_q, neg_even);

                    v128_store(buf_ptr.add(i0), f32x4_add(a0, p2));
                    v128_store(buf_ptr.add(i2), f32x4_sub(a0, p2));
                    v128_store(buf_ptr.add(i1), f32x4_add(a1, p3));
                    v128_store(buf_ptr.add(i3), f32x4_sub(a1, p3));

                    k2 += 1;
                }
                base += len4;
            }
            tw_off += q + len;
            len <<= 2;
        }

        if len == n {
            let half2 = len >> 2;
            let stw_base = tw_cptr.add(tw_off) as *const v128;
            let mut k2 = 0usize;
            while k2 < half2 {
                let u = v128_load(buf_ptr.add(k2));
                let w = v128_load(stw_base.add(k2));
                let v = cmul2(v128_load(buf_ptr.add(k2 + half2)), w, neg_even);
                v128_store(buf_ptr.add(k2), f32x4_add(u, v));
                v128_store(buf_ptr.add(k2 + half2), f32x4_sub(u, v));
                k2 += 1;
            }
        }
    }

    /// Forward FFT across 8 independent frames simultaneously in SoA `[f32; 8]` lanes,
    /// using multiplication-free len=2/4 stages and fused Radix-4 butterflies for len>=8.
    #[inline(always)]
    pub fn process_batch8_fwd(&self, re: &mut [[f32; 8]], im: &mut [[f32; 8]]) {
        let n = self.n;
        debug_assert_eq!(re.len(), n);
        debug_assert_eq!(im.len(), n);
        if n <= 1 {
            return;
        }
        for i in 0..n {
            let j = self.bitrev[i];
            if i < j {
                re.swap(i, j);
                im.swap(i, j);
            }
        }

        // Stage len = 2 (twiddle = 1).
        for base in (0..n).step_by(2) {
            let (ur, ui) = (re[base], im[base]);
            let (vr, vi) = (re[base + 1], im[base + 1]);
            re[base] = add8(ur, vr);
            im[base] = add8(ui, vi);
            re[base + 1] = sub8(ur, vr);
            im[base + 1] = sub8(ui, vi);
        }
        if n == 2 {
            return;
        }

        // Stage len = 4 (twiddles = 1, -i).
        for base in (0..n).step_by(4) {
            let (u0r, u0i) = (re[base], im[base]);
            let (v0r, v0i) = (re[base + 2], im[base + 2]);
            re[base] = add8(u0r, v0r);
            im[base] = add8(u0i, v0i);
            re[base + 2] = sub8(u0r, v0r);
            im[base + 2] = sub8(u0i, v0i);

            let (u1r, u1i) = (re[base + 1], im[base + 1]);
            let (v1r, v1i) = (re[base + 3], im[base + 3]);
            re[base + 1] = add8(u1r, v1i);
            im[base + 1] = sub8(u1i, v1r);
            re[base + 3] = sub8(u1r, v1i);
            im[base + 3] = add8(u1i, v1r);
        }
        if n == 4 {
            return;
        }

        // Stages len >= 8: fuse pairs (len, 2*len) into Radix-4 butterflies.
        let tw = &self.twiddles_fwd;
        let mut tw_off = 1usize + 2usize; // skipped len=2 (1) and len=4 (2)
        let mut len = 8usize;
        while len * 2 <= n {
            let q = len >> 1;
            let len4 = len << 1;
            let tw1 = &tw[tw_off..tw_off + q];
            let tw2 = &tw[tw_off + q..tw_off + q + len];
            for base in (0..n).step_by(len4) {
                for k in 0..q {
                    let i0 = base + k;
                    let i1 = i0 + q;
                    let i2 = i1 + q;
                    let i3 = i2 + q;

                    let w1 = tw1[k];
                    let w2 = tw2[k];
                    let w2_q = Complex32::new(w2.im, -w2.re); // -i * w2

                    let (x0r, x0i) = (re[i0], im[i0]);
                    let (t1r, t1i) = cmul_s8(re[i1], im[i1], w1);
                    let (a0r, a0i) = (add8(x0r, t1r), add8(x0i, t1i));
                    let (a1r, a1i) = (sub8(x0r, t1r), sub8(x0i, t1i));

                    let (x2r, x2i) = (re[i2], im[i2]);
                    let (t3r, t3i) = cmul_s8(re[i3], im[i3], w1);
                    let (a2r, a2i) = (add8(x2r, t3r), add8(x2i, t3i));
                    let (a3r, a3i) = (sub8(x2r, t3r), sub8(x2i, t3i));

                    let (p2r, p2i) = cmul_s8(a2r, a2i, w2);
                    let (p3r, p3i) = cmul_s8(a3r, a3i, w2_q);

                    re[i0] = add8(a0r, p2r);
                    im[i0] = add8(a0i, p2i);
                    re[i2] = sub8(a0r, p2r);
                    im[i2] = sub8(a0i, p2i);

                    re[i1] = add8(a1r, p3r);
                    im[i1] = add8(a1i, p3i);
                    re[i3] = sub8(a1r, p3r);
                    im[i3] = sub8(a1i, p3i);
                }
            }
            tw_off += q + len;
            len <<= 2;
        }

        // Optional final radix-2 stage when log2(n) is odd (e.g. n = 128, 512).
        if len == n {
            let half = len >> 1;
            let stage_tw = &tw[tw_off..tw_off + half];
            for k in 0..half {
                let (ur, ui) = (re[k], im[k]);
                let (vr, vi) = cmul_s8(re[k + half], im[k + half], stage_tw[k]);
                re[k] = add8(ur, vr);
                im[k] = add8(ui, vi);
                re[k + half] = sub8(ur, vr);
                im[k + half] = sub8(ui, vi);
            }
        }
    }
}

/// Fast Cooley-Tukey complex FFT for 5-smooth sizes `N = 2^a * 3^b * 5^c`.
struct MixedRadixPlan {
    n: usize,
    base2: usize,
    radix2: Radix2Plan,
    /// Odd radix factors (each 3 or 5) applied bottom-up on top of `base2`.
    odd_factors: Vec<usize>,
    /// Precomputed input permutation grouping strided `base2` sub-blocks contiguously.
    input_perm: Vec<usize>,
    /// Per-stage twiddles `exp(-2*pi*i * j * k / m_new)` for `k in 0..m_prev, j in 1..r`.
    stage_twiddles_fwd: Vec<Vec<Complex32>>,
    stage_twiddles_inv: Vec<Vec<Complex32>>,
}

impl MixedRadixPlan {
    fn try_new(n: usize) -> Option<Self> {
        if n < 2 || n.is_power_of_two() {
            return None;
        }
        let mut rem = n;
        let mut base2 = 1usize;
        while rem.is_multiple_of(2) {
            rem /= 2;
            base2 *= 2;
        }
        let mut odd_factors = Vec::new();
        while rem.is_multiple_of(3) {
            rem /= 3;
            odd_factors.push(3);
        }
        while rem.is_multiple_of(5) {
            rem /= 5;
            odd_factors.push(5);
        }
        if rem != 1 {
            return None;
        }

        // Build input permutation: recursively de-interleave by the odd factors in reverse
        // (outermost factor is the last in `odd_factors`), so the bottom `base2`-length chunks
        // sit contiguously in memory for `Radix2Plan`.
        let mut perm: Vec<usize> = (0..n).collect();
        let mut cur_blocks = 1usize;
        let mut cur_len = n;
        for &r in odd_factors.iter().rev() {
            let sub_len = cur_len / r;
            let mut next_perm = vec![0usize; n];
            for b in 0..cur_blocks {
                let src_base = b * cur_len;
                for j in 0..r {
                    let dst_base = (b * r + j) * sub_len;
                    for k in 0..sub_len {
                        next_perm[dst_base + k] = perm[src_base + k * r + j];
                    }
                }
            }
            perm = next_perm;
            cur_blocks *= r;
            cur_len = sub_len;
        }

        let mut stage_twiddles_fwd = Vec::with_capacity(odd_factors.len());
        let mut stage_twiddles_inv = Vec::with_capacity(odd_factors.len());
        let mut m_prev = base2;
        for &r in &odd_factors {
            let m_new = m_prev * r;
            let mut tw_f = Vec::with_capacity(m_prev * (r - 1));
            let mut tw_i = Vec::with_capacity(m_prev * (r - 1));
            let step = -2.0 * PI / (m_new as f64);
            for k in 0..m_prev {
                for j in 1..r {
                    let ang = step * ((j * k) as f64);
                    let c = ang.cos() as f32;
                    let s = ang.sin() as f32;
                    tw_f.push(Complex32::new(c, s));
                    tw_i.push(Complex32::new(c, -s));
                }
            }
            stage_twiddles_fwd.push(tw_f);
            stage_twiddles_inv.push(tw_i);
            m_prev = m_new;
        }

        Some(Self {
            n,
            base2,
            radix2: Radix2Plan::new(base2),
            odd_factors,
            input_perm: perm,
            stage_twiddles_fwd,
            stage_twiddles_inv,
        })
    }

    fn process_in_place(&self, buf: &mut [Complex32], aux: &mut Vec<Complex32>, inverse: bool) {
        let n = self.n;
        debug_assert_eq!(buf.len(), n);
        aux.resize(n, Complex32::default());
        for i in 0..n {
            aux[i] = buf[self.input_perm[i]];
        }
        if self.base2 > 1 {
            for chunk in aux.chunks_exact_mut(self.base2) {
                self.radix2.process_in_place(chunk, inverse);
            }
        }

        // Precomputed small-radix butterfly constants.
        const COS_2PI_3: f32 = -0.5;
        const SIN_2PI_3: f32 = 0.866_025_4;
        const C5_1: f32 = 0.309_017; // cos(2*pi/5)
        const S5_1: f32 = 0.951_056_5; // sin(2*pi/5)
        const C5_2: f32 = -0.809_017; // cos(4*pi/5)
        const S5_2: f32 = 0.587_785_24; // sin(4*pi/5)

        let sign: f32 = if inverse { 1.0 } else { -1.0 };
        let w3_s = sign * SIN_2PI_3;
        let w5_s1 = sign * S5_1;
        let w5_s2 = sign * S5_2;

        // Ping-pong: current data starts in `aux`, alternates with `buf`.
        let mut in_aux = true;
        let mut m_prev = self.base2;
        for (stage_idx, &r) in self.odd_factors.iter().enumerate() {
            let m_new = m_prev * r;
            let tw = if inverse {
                &self.stage_twiddles_inv[stage_idx]
            } else {
                &self.stage_twiddles_fwd[stage_idx]
            };
            let (src, dst): (&[Complex32], &mut [Complex32]) = if in_aux {
                (aux.as_slice(), buf)
            } else {
                (&*buf, aux.as_mut_slice())
            };

            if r == 3 {
                for base in (0..n).step_by(m_new) {
                    for k in 0..m_prev {
                        let a0 = src[base + k];
                        let a1 = src[base + m_prev + k].mul(tw[2 * k]);
                        let a2 = src[base + 2 * m_prev + k].mul(tw[2 * k + 1]);
                        let t1 = a1.add(a2);
                        let t2 = a1.sub(a2);
                        let m1 = Complex32::new(a0.re + COS_2PI_3 * t1.re, a0.im + COS_2PI_3 * t1.im);
                        // i * w3_s * t2 = (-w3_s * t2.im, +w3_s * t2.re)
                        let m2 = Complex32::new(-w3_s * t2.im, w3_s * t2.re);
                        dst[base + k] = a0.add(t1);
                        dst[base + m_prev + k] = m1.add(m2);
                        dst[base + 2 * m_prev + k] = m1.sub(m2);
                    }
                }
            } else {
                // r == 5
                for base in (0..n).step_by(m_new) {
                    for k in 0..m_prev {
                        let a0 = src[base + k];
                        let a1 = src[base + m_prev + k].mul(tw[4 * k]);
                        let a2 = src[base + 2 * m_prev + k].mul(tw[4 * k + 1]);
                        let a3 = src[base + 3 * m_prev + k].mul(tw[4 * k + 2]);
                        let a4 = src[base + 4 * m_prev + k].mul(tw[4 * k + 3]);

                        let s14 = a1.add(a4);
                        let d14 = a1.sub(a4);
                        let s23 = a2.add(a3);
                        let d23 = a2.sub(a3);

                        dst[base + k] = a0.add(s14).add(s23);

                        let r1 = Complex32::new(
                            a0.re + C5_1 * s14.re + C5_2 * s23.re,
                            a0.im + C5_1 * s14.im + C5_2 * s23.im,
                        );
                        let i1 = Complex32::new(
                            -(w5_s1 * d14.im + w5_s2 * d23.im),
                            w5_s1 * d14.re + w5_s2 * d23.re,
                        );
                        dst[base + m_prev + k] = r1.add(i1);
                        dst[base + 4 * m_prev + k] = r1.sub(i1);

                        let r2 = Complex32::new(
                            a0.re + C5_2 * s14.re + C5_1 * s23.re,
                            a0.im + C5_2 * s14.im + C5_1 * s23.im,
                        );
                        let i2 = Complex32::new(
                            -(w5_s2 * d14.im - w5_s1 * d23.im),
                            w5_s2 * d14.re - w5_s1 * d23.re,
                        );
                        dst[base + 2 * m_prev + k] = r2.add(i2);
                        dst[base + 3 * m_prev + k] = r2.sub(i2);
                    }
                }
            }

            in_aux = !in_aux;
            m_prev = m_new;
        }

        if in_aux {
            buf.copy_from_slice(&aux[..n]);
        }
    }

    #[inline(always)]
    fn process_batch8_fwd(
        &self,
        re: &mut [[f32; 8]],
        im: &mut [[f32; 8]],
        aux_re: &mut Vec<[f32; 8]>,
        aux_im: &mut Vec<[f32; 8]>,
    ) {
        let n = self.n;
        debug_assert_eq!(re.len(), n);
        debug_assert_eq!(im.len(), n);
        aux_re.resize(n, [0.0; 8]);
        aux_im.resize(n, [0.0; 8]);
        for i in 0..n {
            let src_i = self.input_perm[i];
            aux_re[i] = re[src_i];
            aux_im[i] = im[src_i];
        }
        if self.base2 > 1 {
            for (cr, ci) in aux_re
                .chunks_exact_mut(self.base2)
                .zip(aux_im.chunks_exact_mut(self.base2))
            {
                self.radix2.process_batch8_fwd(cr, ci);
            }
        }

        const COS_2PI_3: f32 = -0.5;
        const SIN_2PI_3: f32 = 0.866_025_4;
        const C5_1: f32 = 0.309_017;
        const S5_1: f32 = 0.951_056_5;
        const C5_2: f32 = -0.809_017;
        const S5_2: f32 = 0.587_785_24;
        const W3_S: f32 = -SIN_2PI_3;
        const W5_S1: f32 = -S5_1;
        const W5_S2: f32 = -S5_2;

        let mut in_aux = true;
        let mut m_prev = self.base2;
        for (stage_idx, &r) in self.odd_factors.iter().enumerate() {
            let m_new = m_prev * r;
            let tw = &self.stage_twiddles_fwd[stage_idx];
            #[allow(clippy::type_complexity)]
            let (sr, si, dr, di): (
                &[[f32; 8]],
                &[[f32; 8]],
                &mut [[f32; 8]],
                &mut [[f32; 8]],
            ) = if in_aux {
                (aux_re.as_slice(), aux_im.as_slice(), re, im)
            } else {
                (&*re, &*im, aux_re.as_mut_slice(), aux_im.as_mut_slice())
            };

            if r == 3 {
                for base in (0..n).step_by(m_new) {
                    for k in 0..m_prev {
                        let (a0r, a0i) = (sr[base + k], si[base + k]);
                        let (a1r, a1i) =
                            cmul_s8(sr[base + m_prev + k], si[base + m_prev + k], tw[2 * k]);
                        let (a2r, a2i) = cmul_s8(
                            sr[base + 2 * m_prev + k],
                            si[base + 2 * m_prev + k],
                            tw[2 * k + 1],
                        );
                        let (t1r, t1i) = (add8(a1r, a2r), add8(a1i, a2i));
                        let (t2r, t2i) = (sub8(a1r, a2r), sub8(a1i, a2i));
                        let m1r = add8(a0r, scale8(t1r, COS_2PI_3));
                        let m1i = add8(a0i, scale8(t1i, COS_2PI_3));
                        let m2r = scale8(t2i, -W3_S);
                        let m2i = scale8(t2r, W3_S);
                        dr[base + k] = add8(a0r, t1r);
                        di[base + k] = add8(a0i, t1i);
                        dr[base + m_prev + k] = add8(m1r, m2r);
                        di[base + m_prev + k] = add8(m1i, m2i);
                        dr[base + 2 * m_prev + k] = sub8(m1r, m2r);
                        di[base + 2 * m_prev + k] = sub8(m1i, m2i);
                    }
                }
            } else {
                for base in (0..n).step_by(m_new) {
                    for k in 0..m_prev {
                        let (a0r, a0i) = (sr[base + k], si[base + k]);
                        let (a1r, a1i) =
                            cmul_s8(sr[base + m_prev + k], si[base + m_prev + k], tw[4 * k]);
                        let (a2r, a2i) = cmul_s8(
                            sr[base + 2 * m_prev + k],
                            si[base + 2 * m_prev + k],
                            tw[4 * k + 1],
                        );
                        let (a3r, a3i) = cmul_s8(
                            sr[base + 3 * m_prev + k],
                            si[base + 3 * m_prev + k],
                            tw[4 * k + 2],
                        );
                        let (a4r, a4i) = cmul_s8(
                            sr[base + 4 * m_prev + k],
                            si[base + 4 * m_prev + k],
                            tw[4 * k + 3],
                        );

                        let (s14r, s14i) = (add8(a1r, a4r), add8(a1i, a4i));
                        let (d14r, d14i) = (sub8(a1r, a4r), sub8(a1i, a4i));
                        let (s23r, s23i) = (add8(a2r, a3r), add8(a2i, a3i));
                        let (d23r, d23i) = (sub8(a2r, a3r), sub8(a2i, a3i));

                        dr[base + k] = add8(add8(a0r, s14r), s23r);
                        di[base + k] = add8(add8(a0i, s14i), s23i);

                        let r1r = add8(add8(a0r, scale8(s14r, C5_1)), scale8(s23r, C5_2));
                        let r1i = add8(add8(a0i, scale8(s14i, C5_1)), scale8(s23i, C5_2));
                        let i1r = scale8(add8(scale8(d14i, W5_S1), scale8(d23i, W5_S2)), -1.0);
                        let i1i = add8(scale8(d14r, W5_S1), scale8(d23r, W5_S2));
                        dr[base + m_prev + k] = add8(r1r, i1r);
                        di[base + m_prev + k] = add8(r1i, i1i);
                        dr[base + 4 * m_prev + k] = sub8(r1r, i1r);
                        di[base + 4 * m_prev + k] = sub8(r1i, i1i);

                        let r2r = add8(add8(a0r, scale8(s14r, C5_2)), scale8(s23r, C5_1));
                        let r2i = add8(add8(a0i, scale8(s14i, C5_2)), scale8(s23i, C5_1));
                        let i2r = scale8(sub8(scale8(d14i, W5_S2), scale8(d23i, W5_S1)), -1.0);
                        let i2i = sub8(scale8(d14r, W5_S2), scale8(d23r, W5_S1));
                        dr[base + 2 * m_prev + k] = add8(r2r, i2r);
                        di[base + 2 * m_prev + k] = add8(r2i, i2i);
                        dr[base + 3 * m_prev + k] = sub8(r2r, i2r);
                        di[base + 3 * m_prev + k] = sub8(r2i, i2i);
                    }
                }
            }
            in_aux = !in_aux;
            m_prev = m_new;
        }

        if in_aux {
            re.copy_from_slice(&aux_re[..n]);
            im.copy_from_slice(&aux_im[..n]);
        }
    }
}

/// Arbitrary-length complex FFT via Bluestein chirp-z transform (O(N log N)).
struct BluesteinPlan {
    n: usize,
    m: usize,
    fft_m: Radix2Plan,
    chirp: Vec<Complex32>,
    b_fft: Vec<Complex32>,
}

impl BluesteinPlan {
    fn new(n: usize) -> Self {
        let m = (2 * n - 1).next_power_of_two();
        let fft_m = Radix2Plan::new(m);
        let mut chirp = Vec::with_capacity(n);
        for k in 0..n {
            // Exact modular reduction keeps angle accurate for large k^2.
            let k2 = ((k as u128) * (k as u128)) % ((2 * n) as u128);
            let ang = -PI * (k2 as f64) / (n as f64);
            chirp.push(Complex32::new(ang.cos() as f32, ang.sin() as f32));
        }
        let mut b = vec![Complex32::new(0.0, 0.0); m];
        b[0] = chirp[0].conj();
        for k in 1..n {
            let c = chirp[k].conj();
            b[k] = c;
            b[m - k] = c;
        }
        fft_m.process_in_place(&mut b, false);
        Self {
            n,
            m,
            fft_m,
            chirp,
            b_fft: b,
        }
    }

    fn process_in_place(&self, buf: &mut [Complex32], scratch: &mut Vec<Complex32>, inverse: bool) {
        let n = self.n;
        let m = self.m;
        scratch.clear();
        scratch.resize(m, Complex32::new(0.0, 0.0));
        if inverse {
            for k in 0..n {
                scratch[k] = buf[k].conj().mul(self.chirp[k]);
            }
        } else {
            for k in 0..n {
                scratch[k] = buf[k].mul(self.chirp[k]);
            }
        }
        self.fft_m.process_in_place(scratch, false);
        for k in 0..m {
            scratch[k] = scratch[k].mul(self.b_fft[k]);
        }
        self.fft_m.process_in_place(scratch, true);
        let inv_m = 1.0_f32 / (m as f32);
        for k in 0..n {
            let v = Complex32::new(scratch[k].re * inv_m, scratch[k].im * inv_m).mul(self.chirp[k]);
            buf[k] = if inverse { v.conj() } else { v };
        }
    }
}

enum ComplexKernel {
    Radix2(Radix2Plan),
    MixedRadix(MixedRadixPlan),
    Bluestein(BluesteinPlan),
}

impl ComplexKernel {
    fn new(n: usize) -> Self {
        if n.is_power_of_two() {
            ComplexKernel::Radix2(Radix2Plan::new(n))
        } else if let Some(mixed) = MixedRadixPlan::try_new(n) {
            ComplexKernel::MixedRadix(mixed)
        } else {
            ComplexKernel::Bluestein(BluesteinPlan::new(n))
        }
    }

    #[inline]
    fn process_in_place(&self, buf: &mut [Complex32], aux: &mut Vec<Complex32>, inverse: bool) {
        match self {
            ComplexKernel::Radix2(p) => p.process_in_place(buf, inverse),
            ComplexKernel::MixedRadix(p) => p.process_in_place(buf, aux, inverse),
            ComplexKernel::Bluestein(p) => p.process_in_place(buf, aux, inverse),
        }
    }
}

/// Real-to-complex forward/inverse FFT plan for any length `N >= 2`.
pub struct RealFftPlan {
    n: usize,
    even_half_pack: bool,
    kernel: ComplexKernel,
    /// Unpack twiddles `exp(-i * 2 * pi * k / N)` for `k = 0..=N/2` (even N).
    unpack_tw: Vec<Complex32>,
}

pub struct RealFftScratch {
    buf: Vec<Complex32>,
    aux: Vec<Complex32>,
}

impl RealFftPlan {
    pub fn new(n: usize) -> Self {
        assert!(n >= 2);
        if n.is_multiple_of(2) {
            let half = n / 2;
            let kernel = ComplexKernel::new(half);
            let unpack_tw: Vec<Complex32> = (0..=half)
                .map(|k| {
                    let ang = -2.0 * PI * (k as f64) / (n as f64);
                    Complex32::new(ang.cos() as f32, ang.sin() as f32)
                })
                .collect();
            Self {
                n,
                even_half_pack: true,
                kernel,
                unpack_tw,
            }
        } else {
            let kernel = ComplexKernel::new(n);
            Self {
                n,
                even_half_pack: false,
                kernel,
                unpack_tw: Vec::new(),
            }
        }
    }

    pub fn make_scratch(&self) -> RealFftScratch {
        let sz = if self.even_half_pack { self.n / 2 } else { self.n };
        RealFftScratch {
            buf: vec![Complex32::new(0.0, 0.0); sz],
            aux: Vec::new(),
        }
    }

    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    #[target_feature(enable = "avx2", enable = "fma")]
    unsafe fn unpack_even_fwd_avx2(&self, buf: &[Complex32], output: &mut [Complex32]) {
        #[cfg(target_arch = "x86")]
        use std::arch::x86::*;
        #[cfg(target_arch = "x86_64")]
        use std::arch::x86_64::*;

        let half = self.n / 2;
        assert!(
            half >= 4 && buf.len() >= half && output.len() > half && self.unpack_tw.len() >= half,
            "RealFftPlan::unpack_even_fwd_avx2 buffer invariant violated"
        );
        let buf_ptr = buf.as_ptr() as *const f32;
        let tw_ptr = self.unpack_tw.as_ptr() as *const f32;
        let out_ptr = output.as_mut_ptr() as *mut f32;

        let half_v = _mm256_set1_ps(0.5_f32);
        let conj_mask = _mm256_setr_ps(0.0, -0.0, 0.0, -0.0, 0.0, -0.0, 0.0, -0.0);

        let mut k = 1usize;
        while k + 4 <= half {
            let zk = _mm256_loadu_ps(buf_ptr.add(k * 2));
            // Load [c(h-k-3), c(h-k-2), c(h-k-1), c(h-k)] and reverse complex pair order.
            let raw_rev = _mm256_loadu_ps(buf_ptr.add((half - k - 3) * 2));
            let h_swap = _mm256_permute2f128_ps(raw_rev, raw_rev, 0x01);
            let rev = _mm256_permute_ps(h_swap, 0x4E);
            let zmk_conj = _mm256_xor_ps(rev, conj_mask);

            let even = _mm256_mul_ps(half_v, _mm256_add_ps(zk, zmk_conj));
            let diff = _mm256_mul_ps(half_v, _mm256_sub_ps(zk, zmk_conj));
            let odd = _mm256_xor_ps(_mm256_permute_ps(diff, 0xB1), conj_mask);

            let w = _mm256_loadu_ps(tw_ptr.add(k * 2));
            let wr = _mm256_moveldup_ps(w);
            let wi = _mm256_movehdup_ps(w);
            let odd_swap = _mm256_permute_ps(odd, 0xB1);
            let tw_odd = _mm256_fmaddsub_ps(odd, wr, _mm256_mul_ps(odd_swap, wi));

            _mm256_storeu_ps(out_ptr.add(k * 2), _mm256_add_ps(even, tw_odd));
            k += 4;
        }
        while k < half {
            let zk = *buf.get_unchecked(k);
            let zmk_conj = buf.get_unchecked(half - k).conj();
            let even = Complex32::new(0.5 * (zk.re + zmk_conj.re), 0.5 * (zk.im + zmk_conj.im));
            let odd = Complex32::new(0.5 * (zk.im - zmk_conj.im), -0.5 * (zk.re - zmk_conj.re));
            let tw_odd = odd.mul(*self.unpack_tw.get_unchecked(k));
            *output.get_unchecked_mut(k) = even.add(tw_odd);
            k += 1;
        }
    }

    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    #[target_feature(enable = "avx2", enable = "fma")]
    unsafe fn pack_even_inv_avx2(&self, input: &[Complex32], buf: &mut [Complex32]) {
        #[cfg(target_arch = "x86")]
        use std::arch::x86::*;
        #[cfg(target_arch = "x86_64")]
        use std::arch::x86_64::*;

        let half = self.n / 2;
        assert!(
            half >= 4 && input.len() > half && buf.len() >= half && self.unpack_tw.len() >= half,
            "RealFftPlan::pack_even_inv_avx2 buffer invariant violated"
        );
        let in_ptr = input.as_ptr() as *const f32;
        let tw_ptr = self.unpack_tw.as_ptr() as *const f32;
        let buf_ptr = buf.as_mut_ptr() as *mut f32;

        let half_v = _mm256_set1_ps(0.5_f32);
        let conj_mask = _mm256_setr_ps(0.0, -0.0, 0.0, -0.0, 0.0, -0.0, 0.0, -0.0);
        let i_rot_mask = _mm256_setr_ps(-0.0, 0.0, -0.0, 0.0, -0.0, 0.0, -0.0, 0.0);

        let mut k = 0usize;
        while k + 4 <= half {
            let zk = _mm256_loadu_ps(in_ptr.add(k * 2));
            let raw_rev = _mm256_loadu_ps(in_ptr.add((half - k - 3) * 2));
            let h_swap = _mm256_permute2f128_ps(raw_rev, raw_rev, 0x01);
            let rev = _mm256_permute_ps(h_swap, 0x4E);
            let zmk_conj = _mm256_xor_ps(rev, conj_mask);

            let even = _mm256_mul_ps(half_v, _mm256_add_ps(zk, zmk_conj));
            let diff = _mm256_mul_ps(half_v, _mm256_sub_ps(zk, zmk_conj));
            let w_conj = _mm256_xor_ps(_mm256_loadu_ps(tw_ptr.add(k * 2)), conj_mask);
            let wr = _mm256_moveldup_ps(w_conj);
            let wi = _mm256_movehdup_ps(w_conj);
            let diff_swap = _mm256_permute_ps(diff, 0xB1);
            let rot = _mm256_fmaddsub_ps(diff, wr, _mm256_mul_ps(diff_swap, wi));
            // even + i * rot = (even.re - rot.im, even.im + rot.re)
            let i_rot = _mm256_xor_ps(_mm256_permute_ps(rot, 0xB1), i_rot_mask);
            _mm256_storeu_ps(buf_ptr.add(k * 2), _mm256_add_ps(even, i_rot));
            k += 4;
        }
        while k < half {
            let zk = *input.get_unchecked(k);
            let zmk_conj = input.get_unchecked(half - k).conj();
            let even = Complex32::new(0.5 * (zk.re + zmk_conj.re), 0.5 * (zk.im + zmk_conj.im));
            let diff = Complex32::new(0.5 * (zk.re - zmk_conj.re), 0.5 * (zk.im - zmk_conj.im));
            let rot = diff.mul(self.unpack_tw.get_unchecked(k).conj());
            *buf.get_unchecked_mut(k) = Complex32::new(even.re - rot.im, even.im + rot.re);
            k += 1;
        }
    }

    /// Computes forward unnormalized real-to-complex FFT (`output.len() == N/2 + 1`).
    pub fn process(&self, input: &[f32], output: &mut [Complex32], scratch: &mut RealFftScratch) {
        let n = self.n;
        let n_bins = n / 2 + 1;
        assert_eq!(input.len(), n, "RealFftPlan::process input length mismatch");
        assert_eq!(output.len(), n_bins, "RealFftPlan::process output length mismatch");

        if self.even_half_pack {
            let half = n / 2;
            assert!(
                scratch.buf.len() >= half,
                "RealFftPlan::process scratch buffer too small"
            );
            for (dst, pair) in scratch.buf[..half].iter_mut().zip(input.as_chunks::<2>().0.iter()) {
                *dst = Complex32::new(pair[0], pair[1]);
            }
            self.kernel
                .process_in_place(&mut scratch.buf[..half], &mut scratch.aux, false);
            let z0 = scratch.buf[0];
            output[0] = Complex32::new(z0.re + z0.im, 0.0);
            output[half] = Complex32::new(z0.re - z0.im, 0.0);
            #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
            if half >= 8 && cpu_has_avx2_fma() {
                // SAFETY: `scratch.buf.len() >= half`, `output.len() == half + 1`, and runtime `avx2` + `fma` verified.
                unsafe {
                    self.unpack_even_fwd_avx2(&scratch.buf[..half], output);
                }
                return;
            }
            for k in 1..half {
                let zk = scratch.buf[k];
                let zmk_conj = scratch.buf[half - k].conj();
                let even = Complex32::new(0.5 * (zk.re + zmk_conj.re), 0.5 * (zk.im + zmk_conj.im));
                let odd = Complex32::new(0.5 * (zk.im - zmk_conj.im), -0.5 * (zk.re - zmk_conj.re));
                let tw_odd = odd.mul(self.unpack_tw[k]);
                output[k] = even.add(tw_odd);
            }
        } else {
            assert!(
                scratch.buf.len() >= n,
                "RealFftPlan::process scratch buffer too small"
            );
            for k in 0..n {
                scratch.buf[k] = Complex32::new(input[k], 0.0);
            }
            self.kernel
                .process_in_place(&mut scratch.buf[..n], &mut scratch.aux, false);
            output.copy_from_slice(&scratch.buf[..n_bins]);
        }
    }

    /// Computes normalized inverse complex-to-real FFT (`output.len() == N`),
    /// matching `np.fft.irfft(input, n=N)` and `pypocketfft.c2r(..., fct=1/N)`.
    pub fn process_inverse(
        &self,
        input: &[Complex32],
        output: &mut [f32],
        scratch: &mut RealFftScratch,
    ) {
        let n = self.n;
        let n_bins = n / 2 + 1;
        assert_eq!(input.len(), n_bins, "RealFftPlan::process_inverse input length mismatch");
        assert_eq!(output.len(), n, "RealFftPlan::process_inverse output length mismatch");

        if self.even_half_pack {
            let half = n / 2;
            assert!(
                scratch.buf.len() >= half,
                "RealFftPlan::process_inverse scratch buffer too small"
            );
            #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
            let used_avx2 = if half >= 4 && cpu_has_avx2_fma() {
                // SAFETY: `input.len() == half + 1`, `scratch.buf.len() >= half`, and runtime `avx2` + `fma` verified.
                unsafe {
                    self.pack_even_inv_avx2(input, &mut scratch.buf[..half]);
                }
                true
            } else {
                false
            };
            #[cfg(not(any(target_arch = "x86", target_arch = "x86_64")))]
            let used_avx2 = false;

            if !used_avx2 {
                for k in 0..half {
                    let zk = input[k];
                    let zmk_conj = input[half - k].conj();
                    let even = Complex32::new(0.5 * (zk.re + zmk_conj.re), 0.5 * (zk.im + zmk_conj.im));
                    let diff = Complex32::new(0.5 * (zk.re - zmk_conj.re), 0.5 * (zk.im - zmk_conj.im));
                    let rot = diff.mul(self.unpack_tw[k].conj());
                    scratch.buf[k] = Complex32::new(even.re - rot.im, even.im + rot.re);
                }
            }
            self.kernel
                .process_in_place(&mut scratch.buf[..half], &mut scratch.aux, true);
            let inv_half = 1.0_f32 / (half as f32);
            for (dst, &z) in output.as_chunks_mut::<2>().0.iter_mut().zip(scratch.buf[..half].iter()) {
                dst[0] = z.re * inv_half;
                dst[1] = z.im * inv_half;
            }
        } else {
            assert!(
                scratch.buf.len() >= n,
                "RealFftPlan::process_inverse scratch buffer too small"
            );
            scratch.buf[0] = Complex32::new(input[0].re, 0.0);
            for k in 1..n_bins {
                scratch.buf[k] = input[k];
                scratch.buf[n - k] = input[k].conj();
            }
            self.kernel
                .process_in_place(&mut scratch.buf[..n], &mut scratch.aux, true);
            let inv_n = 1.0_f32 / (n as f32);
            for k in 0..n {
                output[k] = scratch.buf[k].re * inv_n;
            }
        }
    }
}

/// Fast orthogonal DCT-IV plan for any even length `N >= 2` via `N/2`-point complex FFT.
///
/// Computes:
///   `y[k] = sqrt(2 / N) * sum_{n=0}^{N-1} x[n] * cos(pi / N * (n + 0.5) * (k + 0.5))`
/// matching `scipy.fft.dct(x, type=4, norm="ortho")` and `pypocketfft.dct`.
pub struct Dct4Plan {
    n: usize,
    half: usize,
    kernel: ComplexKernel,
    pre_tw: Vec<Complex32>,
    post_tw: Vec<Complex32>,
}

pub struct Dct4Scratch {
    buf: Vec<Complex32>,
    aux: Vec<Complex32>,
}

/// Reusable SoA scratch space for 8-frame batched orthogonal DCT-IV.
pub struct Dct4Batch8Scratch {
    re: Vec<[f32; 8]>,
    im: Vec<[f32; 8]>,
    aux_re: Vec<[f32; 8]>,
    aux_im: Vec<[f32; 8]>,
    /// Output coefficients stored as `[bin][lane]` (length `N`).
    pub out: Vec<[f32; 8]>,
}

impl Dct4Plan {
    pub fn new(n: usize) -> Self {
        assert!(n >= 2 && n.is_multiple_of(2), "Dct4Plan requires even N >= 2");
        let half = n / 2;
        let kernel = ComplexKernel::new(half);
        let scale = (2.0 / (n as f64)).sqrt();
        let pre_tw: Vec<Complex32> = (0..half)
            .map(|m| {
                let ang = -PI * (m as f64) / (n as f64);
                Complex32::new(ang.cos() as f32, ang.sin() as f32)
            })
            .collect();
        let post_tw: Vec<Complex32> = (0..half)
            .map(|r| {
                let ang = -PI * ((r as f64) + 0.25) / (n as f64);
                Complex32::new((scale * ang.cos()) as f32, (scale * ang.sin()) as f32)
            })
            .collect();
        Self {
            n,
            half,
            kernel,
            pre_tw,
            post_tw,
        }
    }

    pub fn make_scratch(&self) -> Dct4Scratch {
        Dct4Scratch {
            buf: vec![Complex32::default(); self.half],
            aux: Vec::with_capacity(self.half),
        }
    }

    pub fn make_batch8_scratch(&self) -> Dct4Batch8Scratch {
        Dct4Batch8Scratch {
            re: vec![[0.0; 8]; self.half],
            im: vec![[0.0; 8]; self.half],
            aux_re: Vec::with_capacity(self.half),
            aux_im: Vec::with_capacity(self.half),
            out: vec![[0.0; 8]; self.n],
        }
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.n
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.n == 0
    }

    /// Computes orthogonal DCT-IV of `input` into `output` (both length `N`).
    pub fn process(&self, input: &[f32], output: &mut [f32], scratch: &mut Dct4Scratch) {
        let n = self.n;
        let half = self.half;
        debug_assert_eq!(input.len(), n);
        debug_assert_eq!(output.len(), n);

        for m in 0..half {
            let z = Complex32::new(input[2 * m], input[n - 1 - 2 * m]);
            scratch.buf[m] = z.mul(self.pre_tw[m]);
        }
        self.kernel
            .process_in_place(&mut scratch.buf, &mut scratch.aux, false);
        for r in 0..half {
            let v = scratch.buf[r].mul(self.post_tw[r]);
            output[2 * r] = v.re;
            output[n - 1 - 2 * r] = -v.im;
        }
    }

    /// Fused TDAC folding + orthogonal DCT-IV for 8 consecutive sliding frames
    /// `sig[base + lane .. base + lane + 2*N]` (`lane = 0..8`), storing results
    /// in `scratch.out[k][lane]` (`k = 0..N`). Uses runtime AVX2+FMA dispatch
    /// on x86/x86_64 while keeping full baseline SSE2/portable compatibility.
    pub fn mdct_sliding_batch8(
        &self,
        sig: &[f32],
        base: usize,
        window: &[f32],
        scratch: &mut Dct4Batch8Scratch,
    ) {
        #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
        {
            if cpu_has_avx2_fma() {
                // SAFETY: guarded by runtime CPU feature detection (`avx2` + `fma`).
                unsafe {
                    self.mdct_sliding_batch8_avx2(sig, base, window, scratch);
                }
                return;
            }
        }
        self.mdct_sliding_batch8_impl(sig, base, window, scratch);
    }

    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    #[target_feature(enable = "avx2", enable = "fma")]
    unsafe fn mdct_sliding_batch8_avx2(
        &self,
        sig: &[f32],
        base: usize,
        window: &[f32],
        scratch: &mut Dct4Batch8Scratch,
    ) {
        self.mdct_sliding_batch8_impl(sig, base, window, scratch);
    }

    #[inline(always)]
    fn mdct_sliding_batch8_impl(
        &self,
        sig: &[f32],
        base: usize,
        window: &[f32],
        scratch: &mut Dct4Batch8Scratch,
    ) {
        let n = self.n;
        let half = self.half; // n / 2
        debug_assert!(base + 7 + 2 * n <= sig.len());
        debug_assert_eq!(window.len(), 2 * n);

        // Folded indices:
        //   f[i]      = -sig[b + n + half - 1 - i]*w[n + half - 1 - i] - sig[b + n + half + i]*w[n + half + i]  for i in 0..half
        //   f[half+i] =  sig[b + i]*w[i] - sig[b + n - 1 - i]*w[n - 1 - i]                                        for i in 0..half
        // Pre-pack directly into SoA complex input z[m] = f[2*m] + i*f[n - 1 - 2*m] * pre_tw[m].
        let q = half / 2; // n / 4 (all even-half DCT sizes: 256, 960, 1024, 2048 have n % 4 == 0)
        assert_eq!(n % 4, 0);

        for m in 0..q {
            // Re part: i_re = 2*m in 0..half => folded[i_re]
            let i_re = 2 * m;
            let idx_c = n + half - 1 - i_re;
            let idx_d = n + half + i_re;
            let wc = window[idx_c];
            let wd = window[idx_d];
            let sc = &sig[base + idx_c..base + idx_c + 8];
            let sd = &sig[base + idx_d..base + idx_d + 8];
            let zr = [
                -(sc[0] * wc) - (sd[0] * wd), -(sc[1] * wc) - (sd[1] * wd),
                -(sc[2] * wc) - (sd[2] * wd), -(sc[3] * wc) - (sd[3] * wd),
                -(sc[4] * wc) - (sd[4] * wd), -(sc[5] * wc) - (sd[5] * wd),
                -(sc[6] * wc) - (sd[6] * wd), -(sc[7] * wc) - (sd[7] * wd),
            ];

            // Im part: n - 1 - 2*m = half + (half - 1 - 2*m) => folded[half + j_im]
            let j_im = half - 1 - i_re;
            let idx_a = j_im;
            let idx_b = n - 1 - j_im;
            let wa = window[idx_a];
            let wb = window[idx_b];
            let sa = &sig[base + idx_a..base + idx_a + 8];
            let sb = &sig[base + idx_b..base + idx_b + 8];
            let zi = [
                sa[0] * wa - sb[0] * wb, sa[1] * wa - sb[1] * wb,
                sa[2] * wa - sb[2] * wb, sa[3] * wa - sb[3] * wb,
                sa[4] * wa - sb[4] * wb, sa[5] * wa - sb[5] * wb,
                sa[6] * wa - sb[6] * wb, sa[7] * wa - sb[7] * wb,
            ];

            let (pr, pi) = cmul_s8(zr, zi, self.pre_tw[m]);
            scratch.re[m] = pr;
            scratch.im[m] = pi;
        }

        for m in q..half {
            // Re part: 2*m = half + j_re => folded[half + j_re]
            let j_re = 2 * m - half;
            let idx_a = j_re;
            let idx_b = n - 1 - j_re;
            let wa = window[idx_a];
            let wb = window[idx_b];
            let sa = &sig[base + idx_a..base + idx_a + 8];
            let sb = &sig[base + idx_b..base + idx_b + 8];
            let zr = [
                sa[0] * wa - sb[0] * wb, sa[1] * wa - sb[1] * wb,
                sa[2] * wa - sb[2] * wb, sa[3] * wa - sb[3] * wb,
                sa[4] * wa - sb[4] * wb, sa[5] * wa - sb[5] * wb,
                sa[6] * wa - sb[6] * wb, sa[7] * wa - sb[7] * wb,
            ];

            // Im part: i_im = n - 1 - 2*m in 0..half => folded[i_im]
            let i_im = n - 1 - 2 * m;
            let idx_c = n + half - 1 - i_im;
            let idx_d = n + half + i_im;
            let wc = window[idx_c];
            let wd = window[idx_d];
            let sc = &sig[base + idx_c..base + idx_c + 8];
            let sd = &sig[base + idx_d..base + idx_d + 8];
            let zi = [
                -(sc[0] * wc) - (sd[0] * wd), -(sc[1] * wc) - (sd[1] * wd),
                -(sc[2] * wc) - (sd[2] * wd), -(sc[3] * wc) - (sd[3] * wd),
                -(sc[4] * wc) - (sd[4] * wd), -(sc[5] * wc) - (sd[5] * wd),
                -(sc[6] * wc) - (sd[6] * wd), -(sc[7] * wc) - (sd[7] * wd),
            ];

            let (pr, pi) = cmul_s8(zr, zi, self.pre_tw[m]);
            scratch.re[m] = pr;
            scratch.im[m] = pi;
        }

        match &self.kernel {
            ComplexKernel::Radix2(p) => {
                p.process_batch8_fwd(&mut scratch.re, &mut scratch.im);
            }
            ComplexKernel::MixedRadix(p) => {
                p.process_batch8_fwd(
                    &mut scratch.re,
                    &mut scratch.im,
                    &mut scratch.aux_re,
                    &mut scratch.aux_im,
                );
            }
            ComplexKernel::Bluestein(p) => {
                let mut tmp = vec![Complex32::default(); half];
                let mut aux = Vec::new();
                for lane in 0..8 {
                    for m in 0..half {
                        tmp[m] = Complex32::new(scratch.re[m][lane], scratch.im[m][lane]);
                    }
                    p.process_in_place(&mut tmp, &mut aux, false);
                    for m in 0..half {
                        scratch.re[m][lane] = tmp[m].re;
                        scratch.im[m][lane] = tmp[m].im;
                    }
                }
            }
        }

        for r in 0..half {
            let (vr, vi) = cmul_s8(scratch.re[r], scratch.im[r], self.post_tw[r]);
            scratch.out[2 * r] = vr;
            scratch.out[n - 1 - 2 * r] = scale8(vi, -1.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn naive_rfft(x: &[f32]) -> Vec<Complex32> {
        let n = x.len();
        let n_bins = n / 2 + 1;
        let mut out = Vec::with_capacity(n_bins);
        for k in 0..n_bins {
            let mut re = 0.0_f64;
            let mut im = 0.0_f64;
            for (t, &v) in x.iter().enumerate() {
                let ang = -2.0 * PI * ((k * t) as f64) / (n as f64);
                re += (v as f64) * ang.cos();
                im += (v as f64) * ang.sin();
            }
            out.push(Complex32::new(re as f32, im as f32));
        }
        out
    }

    fn naive_dct4_ortho(x: &[f32]) -> Vec<f32> {
        let n = x.len();
        let scale = (2.0 / (n as f64)).sqrt();
        let mut out = vec![0.0_f32; n];
        for k in 0..n {
            let mut sum = 0.0_f64;
            for (i, &v) in x.iter().enumerate() {
                let ang = PI * ((i as f64) + 0.5) * ((k as f64) + 0.5) / (n as f64);
                sum += (v as f64) * ang.cos();
            }
            out[k] = (scale * sum) as f32;
        }
        out
    }

    #[test]
    fn rfft_matches_naive_dft_for_pow2_5smooth_even_and_odd() {
        for &n in &[32usize, 36, 90, 100, 127, 256, 480] {
            let x: Vec<f32> = (0..n)
                .map(|i| ((i as f32) * 0.37).sin() + 0.5 * ((i as f32) * 1.13).cos())
                .collect();
            let plan = RealFftPlan::new(n);
            let mut scratch = plan.make_scratch();
            let mut got = vec![Complex32::default(); n / 2 + 1];
            plan.process(&x, &mut got, &mut scratch);
            let expected = naive_rfft(&x);
            for (k, (g, e)) in got.iter().zip(expected.iter()).enumerate() {
                let err = ((g.re - e.re).powi(2) + (g.im - e.im).powi(2)).sqrt();
                assert!(
                    err < 5e-4,
                    "n={n} bin={k}: got=({}, {}), expected=({}, {}), err={err}",
                    g.re, g.im, e.re, e.im
                );
            }
            let mut recon = vec![0.0_f32; n];
            plan.process_inverse(&got, &mut recon, &mut scratch);
            for (i, (&orig, &rec)) in x.iter().zip(recon.iter()).enumerate() {
                assert!(
                    (orig - rec).abs() < 5e-4,
                    "irfft n={n} i={i}: orig={orig}, rec={rec}"
                );
            }
        }
    }

    #[test]
    fn dct4_ortho_matches_naive_and_is_self_inverse() {
        for &n in &[18usize, 64, 256, 960, 1024] {
            let x: Vec<f32> = (0..n)
                .map(|i| ((i as f32) * 0.23).sin() - 0.4 * ((i as f32) * 0.71).cos())
                .collect();
            let plan = Dct4Plan::new(n);
            let mut scratch = plan.make_scratch();
            let mut got = vec![0.0_f32; n];
            plan.process(&x, &mut got, &mut scratch);
            let expected = naive_dct4_ortho(&x);
            for (k, (&g, &e)) in got.iter().zip(expected.iter()).enumerate() {
                assert!(
                    (g - e).abs() < 2e-4,
                    "dct4 n={n} k={k}: got={g}, expected={e}"
                );
            }
            // Orthogonal DCT-IV is its own inverse.
            let mut back = vec![0.0_f32; n];
            plan.process(&got, &mut back, &mut scratch);
            for (i, (&orig, &rec)) in x.iter().zip(back.iter()).enumerate() {
                assert!(
                    (orig - rec).abs() < 2e-4,
                    "dct4 inverse n={n} i={i}: orig={orig}, rec={rec}"
                );
            }
        }
    }

    #[test]
    fn mdct_sliding_batch8_matches_scalar_dct4() {
        for &n in &[256usize, 960, 1024, 2048] {
            let two_n = 2 * n;
            let sig: Vec<f32> = (0..two_n + 16)
                .map(|i| ((i as f32) * 0.19).sin() + 0.3 * ((i as f32) * 0.83).cos())
                .collect();
            let win: Vec<f32> = (0..two_n)
                .map(|i| (PI / (two_n as f64) * ((i as f64) + 0.5)).sin() as f32)
                .collect();
            let plan = Dct4Plan::new(n);
            let mut sc = plan.make_scratch();
            let mut b8 = plan.make_batch8_scratch();
            plan.mdct_sliding_batch8(&sig, 3, &win, &mut b8);

            let half = n / 2;
            let mut folded = vec![0.0_f32; n];
            let mut scalar_out = vec![0.0_f32; n];
            for lane in 0..8 {
                let frame = &sig[3 + lane..3 + lane + two_n];
                for i in 0..half {
                    folded[i] = -(frame[n + half - 1 - i] * win[n + half - 1 - i])
                        - (frame[n + half + i] * win[n + half + i]);
                    folded[half + i] =
                        frame[i] * win[i] - frame[n - 1 - i] * win[n - 1 - i];
                }
                plan.process(&folded, &mut scalar_out, &mut sc);
                for k in 0..n {
                    let g = b8.out[k][lane];
                    let e = scalar_out[k];
                    assert!(
                        (g - e).abs() < 5e-5,
                        "batch8 n={n} lane={lane} k={k}: got={g}, exp={e}"
                    );
                }
            }
        }
    }

    #[test]
    fn radix2_avx2_matches_scalar_for_even_and_odd_log2_sizes() {
        for &n in &[8usize, 16, 32, 64, 128, 512, 1024, 2048, 4096] {
            let plan = Radix2Plan::new(n);
            let base: Vec<Complex32> = (0..n)
                .map(|i| {
                    Complex32::new(
                        ((i as f32) * 0.17).sin() + 0.3 * ((i as f32) * 0.73).cos(),
                        ((i as f32) * 0.29).cos() - 0.4 * ((i as f32) * 0.53).sin(),
                    )
                })
                .collect();
            for &inv in &[false, true] {
                let mut sc = base.clone();
                plan.process_in_place_scalar(&mut sc, inv);
                let mut got = base.clone();
                plan.process_in_place(&mut got, inv);
                for (k, (g, s)) in got.iter().zip(sc.iter()).enumerate() {
                    let err = ((g.re - s.re).powi(2) + (g.im - s.im).powi(2)).sqrt();
                    assert!(
                        err < 2e-3,
                        "radix2 n={n} inv={inv} k={k}: got=({}, {}), scalar=({}, {}), err={err}",
                        g.re, g.im, s.re, s.im
                    );
                }
            }
        }
    }

    #[test]
    fn real_fft_even_unpack_pack_roundtrip_and_avx2_parity() {
        for &n in &[8usize, 12, 16, 20, 24, 30, 100, 192, 480, 960, 4096] {
            let plan = RealFftPlan::new(n);
            let mut scratch = plan.make_scratch();
            let input: Vec<f32> = (0..n)
                .map(|i| ((i as f32) * 0.13).sin() - 0.45 * ((i as f32) * 0.61).cos())
                .collect();
            let mut spec = vec![Complex32::default(); n / 2 + 1];
            plan.process(&input, &mut spec, &mut scratch);

            #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
            if cpu_has_avx2_fma() {
                let half = n / 2;
                let mut packed_fwd = vec![Complex32::default(); half];
                for k in 0..half {
                    packed_fwd[k] = Complex32::new(input[2 * k], input[2 * k + 1]);
                }
                plan.kernel
                    .process_in_place(&mut packed_fwd, &mut scratch.aux, false);
                let mut scalar_spec = vec![Complex32::default(); n / 2 + 1];
                let z0 = packed_fwd[0];
                scalar_spec[0] = Complex32::new(z0.re + z0.im, 0.0);
                scalar_spec[half] = Complex32::new(z0.re - z0.im, 0.0);
                for k in 1..half {
                    let zk = packed_fwd[k];
                    let zmk_conj = packed_fwd[half - k].conj();
                    let even = Complex32::new(0.5 * (zk.re + zmk_conj.re), 0.5 * (zk.im + zmk_conj.im));
                    let odd = Complex32::new(0.5 * (zk.im - zmk_conj.im), -0.5 * (zk.re - zmk_conj.re));
                    let tw_odd = odd.mul(plan.unpack_tw[k]);
                    scalar_spec[k] = even.add(tw_odd);
                }
                for (k, (g, s)) in spec.iter().zip(scalar_spec.iter()).enumerate() {
                    let err = ((g.re - s.re).powi(2) + (g.im - s.im).powi(2)).sqrt();
                    assert!(err < 1e-4, "rfft unpack n={n} k={k}: err={err}");
                }

                let mut avx_packed = vec![Complex32::default(); half];
                unsafe {
                    plan.pack_even_inv_avx2(&spec, &mut avx_packed);
                }
                for k in 0..half {
                    let zk = spec[k];
                    let zmk_conj = spec[half - k].conj();
                    let even = Complex32::new(0.5 * (zk.re + zmk_conj.re), 0.5 * (zk.im + zmk_conj.im));
                    let diff = Complex32::new(0.5 * (zk.re - zmk_conj.re), 0.5 * (zk.im - zmk_conj.im));
                    let rot = diff.mul(plan.unpack_tw[k].conj());
                    let sc = Complex32::new(even.re - rot.im, even.im + rot.re);
                    let err = ((avx_packed[k].re - sc.re).powi(2)
                        + (avx_packed[k].im - sc.im).powi(2))
                    .sqrt();
                    assert!(err < 1e-4, "irfft pack n={n} k={k}: err={err}");
                }
            }

            let mut recon = vec![0.0_f32; n];
            plan.process_inverse(&spec, &mut recon, &mut scratch);
            for (i, (&got, &exp)) in recon.iter().zip(input.iter()).enumerate() {
                assert!(
                    (got - exp).abs() < 2e-4,
                    "rfft roundtrip n={n} i={i}: got={got}, exp={exp}"
                );
            }
        }
    }

    #[test]
    #[should_panic(expected = "buffer length mismatch")]
    fn radix2_process_in_place_panics_safely_on_short_buffer() {
        let plan = Radix2Plan::new(16);
        let mut short = vec![Complex32::default(); 4];
        plan.process_in_place(&mut short, false);
    }

    #[test]
    #[should_panic(expected = "scratch buffer too small")]
    fn real_fft_inverse_panics_safely_on_undersized_scratch() {
        let plan = RealFftPlan::new(64);
        let small = RealFftPlan::new(8);
        let mut small_scratch = small.make_scratch();
        let spec = vec![Complex32::default(); 33];
        let mut out = vec![0.0_f32; 64];
        plan.process_inverse(&spec, &mut out, &mut small_scratch);
    }
}
