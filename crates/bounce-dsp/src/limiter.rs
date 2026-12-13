// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Oversampled look-ahead true-peak limiter (channel-linked).
//!
//! Detector: the same 8x/4x polyphase interpolator as the meter gives the inter-sample peak of every
//! input step; required gain g_req = min(1, ceiling / peak). Gain computer: sliding minimum over 2W
//! then a W-long box average, so the gain reaches g_req smoothly and stays there across the peak's
//! neighbourhood; release is exponential (80 ms). The signal is delayed so the gain minimum is
//! centred on the peak. Samples whose neighbourhood cannot reach the ceiling get gain 1.0 exactly
//! (bit-transparent away from peaks). Total output length equals input length (latency removed).

use std::collections::VecDeque;

use crate::oversample::{factor_for, PeakInterpolator};

pub struct TruePeakLimiter {
    ch: usize,
    ceil: f64,
    w: usize,
    mwin: usize,
    delay: usize,
    interp: Vec<PeakInterpolator>,
    sig: Vec<VecDeque<f64>>,
    mins: VecDeque<(u64, f64)>,
    boxbuf: VecDeque<f64>,
    boxsum: f64,
    /// entries in the box that are below 1.0 (0 => gain is exactly 1.0, immune to float drift)
    box_reduced: usize,
    g: f64,
    rel_samples: f64,
    rel_step: f64,
    n_in: u64,
    n_real: u64,
    n_out: u64,
    pub min_gain: f64,
}

impl TruePeakLimiter {
    /// `ceiling_dbtp`: true-peak ceiling. An internal 0.1 dB margin absorbs measurement differences.
    pub fn new(sample_rate: u32, channels: usize, ceiling_dbtp: f64) -> Self {
        let f = factor_for(sample_rate);
        let probe = PeakInterpolator::new(f);
        let d = probe.delay();
        let w = (2 * d + 2).max((sample_rate as f64 * 0.0015).round() as usize);
        let delay = d + w - 1 + w / 2;
        Self {
            ch: channels,
            ceil: 10f64.powf((ceiling_dbtp - 0.1) / 20.0),
            w,
            mwin: 2 * w,
            delay,
            interp: vec![probe; channels],
            sig: vec![VecDeque::with_capacity(delay + 2); channels],
            mins: VecDeque::new(),
            boxbuf: std::iter::repeat_n(1.0, w).collect(),
            boxsum: w as f64,
            box_reduced: 0,
            g: 1.0,
            rel_samples: 0.05 * sample_rate as f64,
            rel_step: 0.0,
            n_in: 0,
            n_real: 0,
            n_out: 0,
            min_gain: 1.0,
        }
    }

    pub fn latency(&self) -> usize {
        self.delay
    }

    fn step(&mut self, frame: &[f64], out: &mut [Vec<f64>], o: &mut usize) {
        let mut p = 0.0f64;
        for (c, &x) in frame.iter().enumerate() {
            p = p.max(self.interp[c].push_gated(x, self.ceil));
            self.sig[c].push_back(x);
        }
        let greq = if p > self.ceil { self.ceil / p } else { 1.0 };
        // sliding minimum over the last mwin values
        while let Some(&(_, v)) = self.mins.back() {
            if v >= greq {
                self.mins.pop_back();
            } else {
                break;
            }
        }
        self.mins.push_back((self.n_in, greq));
        let oldest = self.n_in.saturating_sub(self.mwin as u64 - 1);
        while let Some(&(i, _)) = self.mins.front() {
            if i < oldest {
                self.mins.pop_front();
            } else {
                break;
            }
        }
        let m = self.mins.front().map_or(1.0, |v| v.1);
        let old = self.boxbuf.pop_front().unwrap();
        if old < 1.0 {
            self.box_reduced -= 1;
        }
        if m < 1.0 {
            self.box_reduced += 1;
        }
        self.boxbuf.push_back(m);
        let gbox = if self.box_reduced == 0 {
            self.boxsum = self.w as f64; // re-anchor: exact unity, no accumulated drift
            1.0
        } else {
            self.boxsum += m - old;
            (self.boxsum / self.w as f64).min(1.0)
        };
        if gbox < self.g {
            // attack (already smoothed by the box); schedule a finite linear release back to unity
            self.g = gbox;
            self.rel_step = (1.0 - self.g) / self.rel_samples;
        } else {
            // linear release, never overshooting the box gain; lands exactly on 1.0
            self.g = (self.g + self.rel_step).min(gbox);
        }
        self.n_in += 1;
        if self.n_in > self.delay as u64 {
            let g = self.g;
            if g < self.min_gain {
                self.min_gain = g;
            }
            for c in 0..self.ch {
                let x = self.sig[c].pop_front().unwrap();
                out[c][*o] = if g == 1.0 { x } else { x * g };
            }
            *o += 1;
        }
    }

    fn ensure(&self, out: &mut Vec<Vec<f64>>, cap: usize) {
        out.resize(self.ch, Vec::new());
        for v in out.iter_mut() {
            if v.len() < cap {
                v.resize(cap, 0.0);
            }
        }
    }

    /// Processes `n` frames; writes the delayed, limited output to `out[ch][..m]`, returns m.
    pub fn process(&mut self, input: &[Vec<f64>], n: usize, out: &mut Vec<Vec<f64>>) -> usize {
        self.ensure(out, n);
        let mut o = 0usize;
        let mut frame = vec![0.0; self.ch];
        for i in 0..n {
            for c in 0..self.ch {
                frame[c] = input[c][i];
            }
            self.step(&frame, out, &mut o);
        }
        self.n_real += n as u64;
        self.n_out += o as u64;
        o
    }

    /// Drains the look-ahead delay; total output == total input.
    pub fn flush(&mut self, out: &mut Vec<Vec<f64>>) -> usize {
        let remaining = (self.n_real - self.n_out) as usize;
        self.ensure(out, remaining + self.delay + 1);
        let mut o = 0usize;
        let zero = vec![0.0; self.ch];
        while (o as u64) < remaining as u64 {
            self.step(&zero, out, &mut o);
        }
        self.n_out += o as u64;
        o
    }
}
