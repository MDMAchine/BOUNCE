// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! ITU-R BS.1770-4 loudness meter (own implementation).
//! - K-weighting: pre-filter (high shelf) + RLB high-pass, designed for any sample rate by bilinear
//!   transform of the analog prototypes; at 48 kHz the coefficients equal the BS.1770 table.
//! - Gating: 400 ms blocks, 75% overlap; absolute gate -70 LKFS; relative gate -10 LU.
//! - Channel weights: L/R/C 1.0, surrounds 1.41, LFE excluded.
//! - True peak: 4x (2x >= 96 kHz) polyphase oversampling, max over channels.
//! - Album: gating over the union of all tracks' blocks.

use bounce_dsp::oversample::{factor_for, PeakInterpolator};

/// (pre-filter b, pre-filter a, RLB b, RLB a) for sample rate `sr`.
#[allow(clippy::type_complexity)]
pub fn kweight_coeffs(sr: f64) -> ([f64; 3], [f64; 3], [f64; 3], [f64; 3]) {
    // Stage 1: high shelf (analog prototype parameters reproduce the BS.1770 48 kHz table).
    let f0 = 1681.974450955533;
    let g = 3.999843853973347;
    let q = 0.7071752369554196;
    let k = (std::f64::consts::PI * f0 / sr).tan();
    let vh = 10f64.powf(g / 20.0);
    let vb = vh.powf(0.4996667741545416);
    let a0 = 1.0 + k / q + k * k;
    let pb = [(vh + vb * k / q + k * k) / a0, 2.0 * (k * k - vh) / a0, (vh - vb * k / q + k * k) / a0];
    let pa = [1.0, 2.0 * (k * k - 1.0) / a0, (1.0 - k / q + k * k) / a0];
    // Stage 2: RLB high-pass.
    let f0 = 38.13547087602444;
    let q = 0.5003270373238773;
    let k = (std::f64::consts::PI * f0 / sr).tan();
    let a0 = 1.0 + k / q + k * k;
    let rb = [1.0, -2.0, 1.0];
    let ra = [1.0, 2.0 * (k * k - 1.0) / a0, (1.0 - k / q + k * k) / a0];
    (pb, pa, rb, ra)
}

#[derive(Clone, Copy, Default)]
struct Biquad {
    b: [f64; 3],
    a: [f64; 3],
    z1: f64,
    z2: f64,
}

impl Biquad {
    #[inline]
    fn run(&mut self, x: f64) -> f64 {
        // transposed direct form II
        let y = self.b[0] * x + self.z1;
        self.z1 = self.b[1] * x - self.a[1] * y + self.z2;
        self.z2 = self.b[2] * x - self.a[2] * y;
        y
    }
}

/// BS.1770 channel weight for a WAVEFORMATEXTENSIBLE-style mask bit.
fn weight_for_bit(bit: u32) -> f64 {
    match bit {
        3 => 0.0,                     // LFE
        4 | 5 | 8 | 9 | 10 => 1.41,   // back L/R, back centre, side L/R
        _ => 1.0,
    }
}

pub fn channel_weights(channels: usize, mask: u64) -> Vec<f64> {
    if mask != 0 && mask.count_ones() as usize == channels {
        return (0..64).filter(|b| mask & (1u64 << b) != 0).map(weight_for_bit).collect();
    }
    match channels {
        6 => vec![1.0, 1.0, 1.0, 0.0, 1.41, 1.41],
        8 => vec![1.0, 1.0, 1.0, 0.0, 1.41, 1.41, 1.41, 1.41],
        n => vec![1.0; n],
    }
}

pub struct Meter {
    sr: u32,
    weights: Vec<f64>,
    pre: Vec<Biquad>,
    rlb: Vec<Biquad>,
    sub_index: u64,
    sub_len: usize,
    sub_fill: usize,
    sub_acc: Vec<f64>,
    /// last 4 completed 100 ms sub-blocks: (per-channel sum of squares, frames)
    recent: std::collections::VecDeque<(Vec<f64>, usize)>,
    /// weighted mean-square power of every complete 400 ms gating block
    blocks: Vec<f64>,
    tp: Vec<PeakInterpolator>,
    tp_max: f64,
    sp_max: f64,
    frames: u64,
}

impl Meter {
    pub fn new(sr: u32, channels: usize, mask: u64) -> Self {
        let (pb, pa, rb, ra) = kweight_coeffs(sr as f64);
        let mut m = Self {
            sr,
            weights: channel_weights(channels, mask),
            pre: vec![Biquad { b: pb, a: pa, ..Default::default() }; channels],
            rlb: vec![Biquad { b: rb, a: ra, ..Default::default() }; channels],
            sub_index: 0,
            sub_len: 0,
            sub_fill: 0,
            sub_acc: vec![0.0; channels],
            recent: std::collections::VecDeque::with_capacity(4),
            blocks: Vec::new(),
            tp: vec![PeakInterpolator::new(factor_for(sr)); channels],
            tp_max: 0.0,
            sp_max: 0.0,
            frames: 0,
        };
        m.sub_len = m.sub_len_for(0);
        m
    }

    /// Exact 100 ms sub-block lengths even when sr is not a multiple of 10.
    fn sub_len_for(&self, k: u64) -> usize {
        let s = self.sr as u64;
        (((k + 1) * s) / 10 - (k * s) / 10) as usize
    }

    pub fn add(&mut self, planes: &[&[f64]], n: usize) {
        let ch = self.weights.len();
        for i in 0..n {
            for c in 0..ch {
                let x = planes[c][i];
                let ax = x.abs();
                if ax > self.sp_max {
                    self.sp_max = ax;
                }
                let tp = self.tp[c].push_gated(x, self.tp_max);
                if tp > self.tp_max {
                    self.tp_max = tp;
                }
                let y = self.rlb[c].run(self.pre[c].run(x));
                self.sub_acc[c] += y * y;
            }
            self.sub_fill += 1;
            if self.sub_fill == self.sub_len {
                self.close_sub();
            }
        }
        self.frames += n as u64;
    }

    fn close_sub(&mut self) {
        let acc = std::mem::replace(&mut self.sub_acc, vec![0.0; self.weights.len()]);
        if self.recent.len() == 4 {
            self.recent.pop_front();
        }
        self.recent.push_back((acc, self.sub_fill));
        if self.recent.len() == 4 {
            let frames: usize = self.recent.iter().map(|r| r.1).sum();
            let mut p = 0.0;
            for (c, w) in self.weights.iter().enumerate() {
                let s: f64 = self.recent.iter().map(|r| r.0[c]).sum();
                p += w * s / frames as f64;
            }
            self.blocks.push(p);
        }
        self.sub_index += 1;
        self.sub_fill = 0;
        self.sub_len = self.sub_len_for(self.sub_index);
    }

    fn lufs(p: f64) -> f64 {
        -0.691 + 10.0 * p.log10()
    }

    fn gated(blocks: &[f64]) -> f64 {
        let abs: Vec<f64> = blocks.iter().copied().filter(|&p| p > 0.0 && Self::lufs(p) > -70.0).collect();
        if abs.is_empty() {
            return f64::NEG_INFINITY;
        }
        let rel = Self::lufs(abs.iter().sum::<f64>() / abs.len() as f64) - 10.0;
        let kept: Vec<f64> = abs.into_iter().filter(|&p| Self::lufs(p) > rel).collect();
        if kept.is_empty() {
            return f64::NEG_INFINITY;
        }
        Self::lufs(kept.iter().sum::<f64>() / kept.len() as f64)
    }

    /// Integrated loudness, LUFS (-inf if no block passes the gates).
    pub fn integrated(&self) -> f64 {
        Self::gated(&self.blocks)
    }

    /// Album loudness: gating applied to the union of every track's blocks.
    pub fn integrated_multi(meters: &[&Meter]) -> f64 {
        let all: Vec<f64> = meters.iter().flat_map(|m| m.blocks.iter().copied()).collect();
        Self::gated(&all)
    }

    /// Highest momentary (400 ms) loudness, LUFS.
    pub fn momentary_max(&self) -> f64 {
        self.blocks.iter().copied().fold(f64::NEG_INFINITY, |m, p| m.max(Self::lufs(p)))
    }

    /// True peak in dBTP (max over channels; never below the sample peak). Digital silence is
    /// -inf dBTP, like integrated loudness (JSON reports it as null), never a finite sentinel.
    pub fn true_peak_dbtp(&self) -> f64 {
        let p = self.tp_max.max(self.sp_max);
        if p > 0.0 {
            20.0 * p.log10()
        } else {
            f64::NEG_INFINITY
        }
    }

    pub fn true_peak_linear(&self) -> f64 {
        self.tp_max.max(self.sp_max)
    }

    pub fn sample_peak(&self) -> f64 {
        self.sp_max
    }

    pub fn frames(&self) -> u64 {
        self.frames
    }
}
