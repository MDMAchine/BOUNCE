// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Deterministic test signals. All generators are seeded, so the same call yields the same samples
//! on every machine.

use std::f64::consts::PI;

/// SplitMix64: tiny, fast, well-distributed, deterministic.
#[derive(Clone)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Rng(seed ^ 0x9E37_79B9_7F4A_7C15)
    }
    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    /// Uniform in [-1, 1).
    pub fn uniform(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64 * 2.0 - 1.0
    }
    /// Standard normal via Box-Muller.
    pub fn gauss(&mut self) -> f64 {
        let u1 = ((self.next_u64() >> 11) as f64 + 1.0) / ((1u64 << 53) as f64 + 1.0);
        let u2 = (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64;
        (-2.0 * u1.ln()).sqrt() * (2.0 * PI * u2).cos()
    }
}

pub fn sine(frames: usize, sr: f64, freq: f64, amp: f64, phase: f64) -> Vec<f64> {
    (0..frames).map(|i| amp * (2.0 * PI * freq * i as f64 / sr + phase).sin()).collect()
}

pub fn white(frames: usize, amp: f64, seed: u64) -> Vec<f64> {
    let mut r = Rng::new(seed);
    (0..frames).map(|_| amp * r.uniform()).collect()
}

/// Pink noise (Paul Kellett's refined filter), scaled so peak |x| <= amp.
pub fn pink(frames: usize, amp: f64, seed: u64) -> Vec<f64> {
    let mut r = Rng::new(seed);
    let (mut b0, mut b1, mut b2, mut b3, mut b4, mut b5, mut b6) = (0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0);
    let mut v: Vec<f64> = (0..frames)
        .map(|_| {
            let w = r.gauss() * 0.1;
            b0 = 0.99886 * b0 + w * 0.0555179;
            b1 = 0.99332 * b1 + w * 0.0750759;
            b2 = 0.96900 * b2 + w * 0.1538520;
            b3 = 0.86650 * b3 + w * 0.3104856;
            b4 = 0.55000 * b4 + w * 0.5329522;
            b5 = -0.7616 * b5 - w * 0.0168980;
            let out = b0 + b1 + b2 + b3 + b4 + b5 + b6 + w * 0.5362;
            b6 = w * 0.115926;
            out
        })
        .collect();
    normalize_peak(&mut v, amp);
    v
}

pub fn normalize_peak(v: &mut [f64], amp: f64) {
    let pk = v.iter().fold(0.0f64, |m, x| m.max(x.abs()));
    if pk > 0.0 {
        let g = amp / pk;
        v.iter_mut().for_each(|x| *x *= g);
    }
}

/// Program-like test material: pink noise + two tones, different per channel, peak at `amp`.
pub fn program(frames: usize, sr: f64, channels: usize, amp: f64, seed: u64) -> Vec<Vec<f64>> {
    (0..channels)
        .map(|c| {
            let mut x = pink(frames, 0.5, seed.wrapping_add(c as u64 * 7919));
            let t1 = sine(frames, sr, 997.0 + 13.0 * c as f64, 0.3, 0.1 * c as f64);
            let t2 = sine(frames, sr, 5011.0 - 7.0 * c as f64, 0.15, 0.0);
            for i in 0..frames {
                x[i] += t1[i] + t2[i];
            }
            normalize_peak(&mut x, amp);
            x
        })
        .collect()
}

/// Quantises to a signed integer grid of `bits` (exactly representable values k / 2^(bits-1)).
pub fn quantize_int(v: &mut [f64], bits: u32) {
    let s = (1u64 << (bits - 1)) as f64;
    for x in v.iter_mut() {
        let q = (*x * s).round().clamp(-s, s - 1.0);
        *x = q / s;
    }
}

pub fn quantize_f32(v: &mut [f64]) {
    for x in v.iter_mut() {
        *x = *x as f32 as f64;
    }
}

/// Simple windowed-sinc brickwall low-pass (linear phase, odd length), applied by direct convolution.
/// Used to make "lossy-looking" test material with a steep cutoff.
pub fn brickwall_lowpass(x: &[f64], sr: f64, cutoff_hz: f64, taps: usize) -> Vec<f64> {
    let n = taps | 1;
    let m = (n / 2) as isize;
    let fc = cutoff_hz / sr;
    // Blackman-windowed sinc
    let h: Vec<f64> = (0..n)
        .map(|i| {
            let k = i as isize - m;
            let sinc = if k == 0 { 2.0 * fc } else { (2.0 * PI * fc * k as f64).sin() / (PI * k as f64) };
            let w = 0.42 - 0.5 * (2.0 * PI * i as f64 / (n - 1) as f64).cos() + 0.08 * (4.0 * PI * i as f64 / (n - 1) as f64).cos();
            sinc * w
        })
        .collect();
    let len = x.len() as isize;
    (0..len)
        .map(|i| {
            let mut acc = 0.0;
            for (j, hj) in h.iter().enumerate() {
                let idx = i + m - j as isize;
                if idx >= 0 && idx < len {
                    acc += hj * x[idx as usize];
                }
            }
            acc
        })
        .collect()
}

/// One-pole-pair (2nd-order, 12 dB/oct) Butterworth low-pass, for "naturally dark" material.
pub fn butter2_lowpass(x: &[f64], sr: f64, fc: f64) -> Vec<f64> {
    let k = (PI * fc / sr).tan();
    let q = std::f64::consts::FRAC_1_SQRT_2;
    let norm = 1.0 / (1.0 + k / q + k * k);
    let b0 = k * k * norm;
    let b1 = 2.0 * b0;
    let b2 = b0;
    let a1 = 2.0 * (k * k - 1.0) * norm;
    let a2 = (1.0 - k / q + k * k) * norm;
    let (mut x1, mut x2, mut y1, mut y2) = (0.0, 0.0, 0.0, 0.0);
    x.iter()
        .map(|&x0| {
            let y0 = b0 * x0 + b1 * x1 + b2 * x2 - a1 * y1 - a2 * y2;
            x2 = x1;
            x1 = x0;
            y2 = y1;
            y1 = y0;
            y0
        })
        .collect()
}
