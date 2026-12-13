// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Measurements on decoded buffers.

use crate::fft::{bh4, power_spectrum};

pub fn rms(x: &[f64]) -> f64 {
    (x.iter().map(|v| v * v).sum::<f64>() / x.len().max(1) as f64).sqrt()
}

pub fn peak(x: &[f64]) -> f64 {
    x.iter().fold(0.0f64, |m, v| m.max(v.abs()))
}

/// Averaged power spectrum (Welch, BH4, 50% overlap) in linear power per bin, bins 0..=n/2.
pub fn welch(x: &[f64], n: usize) -> Vec<f64> {
    let mut acc = vec![0.0; n / 2 + 1];
    let mut count = 0;
    let mut start = 0;
    while start + n <= x.len() {
        let p = power_spectrum(&x[start..start + n]);
        for (a, b) in acc.iter_mut().zip(p) {
            *a += b;
        }
        count += 1;
        start += n / 2;
    }
    let w2: f64 = (0..n).map(|i| bh4(i, n).powi(2)).sum();
    acc.iter_mut().for_each(|a| *a /= count.max(1) as f64 * w2);
    acc
}

/// Energy (sum of bin powers, normalised so a full-scale sine reads ~0.5) in [f_lo, f_hi).
pub fn band_power(spec: &[f64], sr: f64, f_lo: f64, f_hi: f64) -> f64 {
    let n = (spec.len() - 1) * 2;
    let lo = ((f_lo / sr) * n as f64).ceil() as usize;
    let hi = (((f_hi / sr) * n as f64).floor() as usize).min(spec.len() - 1);
    spec[lo.min(spec.len() - 1)..=hi].iter().sum::<f64>()
}

/// THD+N in dB of a single tone at f0 over [f_lo, f_hi]: (band power minus +/- `guard` bins around f0)
/// relative to the tone power. Uses one long BH4 block (n = largest power of two <= len).
pub fn thdn_db(x: &[f64], sr: f64, f0: f64, f_lo: f64, f_hi: f64) -> f64 {
    let mut n = 1;
    while n * 2 <= x.len() {
        n *= 2;
    }
    let start = (x.len() - n) / 2;
    let p = power_spectrum(&x[start..start + n]);
    let k0 = (f0 / sr * n as f64).round() as usize;
    let guard = 6;
    let tone: f64 = p[k0.saturating_sub(guard)..=(k0 + guard).min(p.len() - 1)].iter().sum();
    let lo = ((f_lo / sr) * n as f64).ceil() as usize;
    let hi = (((f_hi / sr) * n as f64).floor() as usize).min(p.len() - 1);
    let mut rest = 0.0;
    for (k, v) in p.iter().enumerate().take(hi + 1).skip(lo) {
        if k + guard < k0 || k > k0 + guard {
            rest += v;
        }
    }
    10.0 * (rest / tone).max(1e-300).log10()
}

/// Amplitude of a known-frequency tone by least-squares fit (sin, cos, DC). Robust to noise.
pub fn tone_amplitude(x: &[f64], sr: f64, f0: f64) -> f64 {
    let w = 2.0 * std::f64::consts::PI * f0 / sr;
    let (mut ss, mut cc, mut sc, mut xs, mut xc) = (0.0, 0.0, 0.0, 0.0, 0.0);
    for (i, v) in x.iter().enumerate() {
        let s = (w * i as f64).sin();
        let c = (w * i as f64).cos();
        ss += s * s;
        cc += c * c;
        sc += s * c;
        xs += v * s;
        xc += v * c;
    }
    let det = ss * cc - sc * sc;
    let a = (xs * cc - xc * sc) / det;
    let b = (xc * ss - xs * sc) / det;
    (a * a + b * b).sqrt()
}

/// Best alignment lag of `b` relative to `a` in [-max_lag, max_lag] by normalised cross-correlation.
pub fn best_lag(a: &[f64], b: &[f64], max_lag: isize) -> isize {
    let n = a.len().min(b.len()) as isize;
    let mut best = (0isize, f64::MIN);
    for lag in -max_lag..=max_lag {
        let mut acc = 0.0;
        let lo = 0.max(-lag);
        let hi = n.min(n - lag);
        let mut i = lo;
        while i < hi {
            acc += a[i as usize] * b[(i + lag) as usize];
            i += 7; // decimated correlation is plenty for a sharp peak on broadband material
        }
        if acc > best.1 {
            best = (lag, acc);
        }
    }
    best.0
}
