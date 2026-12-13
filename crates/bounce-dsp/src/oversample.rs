// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Polyphase oversampling peak detector for true-peak metering and limiting (BS.1770-4 Annex 2
//! method: >= 4x below 96 kHz, 2x up to 192 kHz). Own Kaiser-windowed-sinc design, 48 taps per
//! phase (~100 dB stopband), every phase normalised to unity DC gain.

use std::f64::consts::PI;

fn bessel_i0(x: f64) -> f64 {
    let mut sum = 1.0;
    let mut term = 1.0;
    let q = x * x / 4.0;
    for k in 1..60 {
        term *= q / (k as f64 * k as f64);
        sum += term;
        if term < 1e-18 * sum {
            break;
        }
    }
    sum
}

/// Oversampling factor used for a given sample rate. BS.1770-4 asks for at least 4x below 96 kHz;
/// BOUNCE uses 8x there (worst-case under-read at 16 kHz/48k drops from ~0.3 dB to ~0.08 dB), 4x up to
/// 192 kHz and 2x above.
pub fn factor_for(sample_rate: u32) -> usize {
    if sample_rate >= 192_000 {
        2
    } else if sample_rate >= 96_000 {
        4
    } else {
        8
    }
}

#[derive(Clone)]
pub struct PeakInterpolator {
    factor: usize,
    taps: usize,
    /// phases[p][t]
    phases: Vec<Vec<f64>>,
    hist: Vec<f64>,
    pos: usize,
    /// max over phases of sum |h|: any interpolated point <= bound * max|x| in the window
    bound: f64,
    /// sliding-window max of |x| over the last `taps` inputs: (input index, |x|), decreasing
    win: std::collections::VecDeque<(u64, f64)>,
    n: u64,
}

impl PeakInterpolator {
    pub fn new(factor: usize) -> Self {
        let taps = 48;
        if factor <= 1 {
            return Self { factor: 1, taps: 1, phases: vec![vec![1.0]], hist: vec![0.0; 1], pos: 0, bound: 1.0, win: Default::default(), n: 0 };
        }
        let len = factor * taps;
        let c = (len - 1) as f64 / 2.0;
        let beta = 10.0;
        let i0b = bessel_i0(beta);
        let proto: Vec<f64> = (0..len)
            .map(|k| {
                let t = (k as f64 - c) / factor as f64;
                let sinc = if t.abs() < 1e-12 { 1.0 } else { (PI * t).sin() / (PI * t) };
                let r = 2.0 * (k as f64 - c) / (len - 1) as f64;
                let w = bessel_i0(beta * (1.0 - r * r).max(0.0).sqrt()) / i0b;
                sinc * w
            })
            .collect();
        let mut phases = vec![vec![0.0; taps]; factor];
        for (k, v) in proto.iter().enumerate() {
            phases[k % factor][k / factor] = *v;
        }
        for p in phases.iter_mut() {
            let s: f64 = p.iter().sum();
            p.iter_mut().for_each(|v| *v /= s);
        }
        let bound = phases.iter().map(|p| p.iter().map(|v| v.abs()).sum::<f64>()).fold(0.0, f64::max);
        Self { factor, taps, phases, hist: vec![0.0; taps * 2], pos: 0, bound, win: Default::default(), n: 0 }
    }

    /// Like `push`, but skips the convolution when it provably cannot exceed `floor`
    /// (bound * window max <= floor); then returns |x| (a valid lower estimate). Exact otherwise.
    #[inline]
    pub fn push_gated(&mut self, x: f64, floor: f64) -> f64 {
        if self.factor <= 1 {
            return x.abs();
        }
        let ax = x.abs();
        while let Some(&(_, v)) = self.win.back() {
            if v <= ax {
                self.win.pop_back();
            } else {
                break;
            }
        }
        self.win.push_back((self.n, ax));
        let oldest = self.n.saturating_sub(self.taps as u64 - 1);
        while let Some(&(i, _)) = self.win.front() {
            if i < oldest {
                self.win.pop_front();
            } else {
                break;
            }
        }
        self.n += 1;
        let wmax = self.win.front().map_or(0.0, |w| w.1);
        if wmax * self.bound <= floor {
            // still maintain the history ring
            let t = self.taps;
            self.hist[self.pos] = x;
            self.hist[self.pos + t] = x;
            self.pos = (self.pos + 1) % t;
            return ax;
        }
        self.push(x)
    }

    pub fn factor(&self) -> usize {
        self.factor
    }

    /// Group delay of the interpolator in input samples.
    pub fn delay(&self) -> usize {
        if self.factor <= 1 {
            0
        } else {
            self.taps / 2
        }
    }

    /// Pushes one input sample; returns the largest |value| among the `factor` interpolated points
    /// produced for this input step.
    #[inline]
    pub fn push(&mut self, x: f64) -> f64 {
        if self.factor <= 1 {
            return x.abs();
        }
        // circular buffer mirrored so a contiguous window is always available
        let t = self.taps;
        self.hist[self.pos] = x;
        self.hist[self.pos + t] = x;
        self.pos = (self.pos + 1) % t;
        let win = &self.hist[self.pos..self.pos + t]; // oldest .. newest
        let mut pk = 0.0f64;
        for ph in &self.phases {
            let mut acc = 0.0;
            for (h, v) in ph.iter().rev().zip(win) {
                acc += h * v;
            }
            pk = pk.max(acc.abs());
        }
        pk
    }
}
