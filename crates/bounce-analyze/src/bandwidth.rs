// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Slope-aware fake-lossless / transcode detector.
//!
//! Lossy encoders low-pass the signal with a BRICKWALL: a cliff of well over 60 dB/octave somewhere in
//! 15.5-20.5 kHz, energy alive right up to it, nothing but the noise floor above it, and the edge at
//! the same frequency in every loud frame. Naturally dark material (ambient pads, bass stems, old
//! recordings) rolls off gradually and its spectral edge moves with the content. The verdict needs all
//! five conditions:
//!   1. slope across +/- 1/6 octave at the edge > 60 dB/oct
//!   2. depth: plateau below the edge minus level above it >= 25 dB
//!   3. above the edge the spectrum is a flat floor: within 6 dB of the noise floor AND its fitted
//!      slope within +/- 24 dB/oct (a digital bilinear low-pass instead keeps plunging toward its zero
//!      at Nyquist, which otherwise fakes a "cliff" just under 0.93 x Nyquist)
//!   4. alive below: just under the edge is within 20 dB of the 8-12 kHz band
//!   5. in >= 80% of loud frames the per-frame edge is within +/- 250 Hz of the global edge
//! All five -> LikelyTranscode; 1+2+3 -> Suspicious; else Clean. The search stops at 0.93 x
//! Nyquist, so a source's own anti-alias edge is never flagged.

use crate::fft::Fft;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Clean,
    Suspicious,
    LikelyTranscode,
}

#[derive(Debug, Clone)]
pub struct BandwidthReport {
    pub verdict: Verdict,
    pub cutoff_hz: Option<f64>,
    pub slope_db_oct: f64,
    pub depth_db: f64,
    /// 8-12 kHz band level minus the level just below the edge (small = energy alive to the cliff)
    pub alive_db: f64,
    /// level above the edge minus the noise floor
    pub flatness_db: f64,
    /// fraction of loud frames whose own edge sits within +/- 250 Hz of the global edge
    pub consistency: f64,
    pub conditions: [bool; 5],
    pub source_class: Option<String>,
}

impl BandwidthReport {
    fn clean() -> Self {
        Self {
            verdict: Verdict::Clean,
            cutoff_hz: None,
            slope_db_oct: 0.0,
            depth_db: 0.0,
            alive_db: 0.0,
            flatness_db: 0.0,
            consistency: 0.0,
            conditions: [false; 5],
            source_class: None,
        }
    }
}

const N: usize = 8192;
const HOP: usize = 4096;

pub struct BandwidthAnalyzer {
    sr: f64,
    fft: Fft,
    win: Vec<f64>,
    buf: Vec<Vec<f64>>,
    ltas: Vec<f64>,
    frames: usize,
    edges: Vec<f64>,
    re: Vec<f64>,
    im: Vec<f64>,
    p: Vec<f64>,
}

fn bh4(i: usize, n: usize) -> f64 {
    let t = 2.0 * std::f64::consts::PI * i as f64 / n as f64;
    0.35875 - 0.48829 * t.cos() + 0.14128 * (2.0 * t).cos() - 0.01168 * (3.0 * t).cos()
}

fn db(p: f64) -> f64 {
    10.0 * p.max(1e-300).log10()
}

impl BandwidthAnalyzer {
    pub fn new(sr: u32, channels: usize) -> Self {
        Self {
            sr: sr as f64,
            fft: Fft::new(N),
            win: (0..N).map(|i| bh4(i, N)).collect(),
            buf: vec![Vec::with_capacity(N); channels],
            ltas: vec![0.0; N / 2 + 1],
            frames: 0,
            edges: Vec::new(),
            re: vec![0.0; N],
            im: vec![0.0; N],
            p: vec![0.0; N / 2 + 1],
        }
    }

    fn bin(&self, f: f64) -> usize {
        ((f / self.sr * N as f64).round() as usize).min(N / 2)
    }

    fn freq(&self, k: usize) -> f64 {
        k as f64 * self.sr / N as f64
    }

    pub fn add(&mut self, planes: &[&[f64]], n: usize) {
        let mut i = 0;
        while i < n {
            let take = (N - self.buf[0].len()).min(n - i);
            for (b, p) in self.buf.iter_mut().zip(planes) {
                b.extend_from_slice(&p[i..i + take]);
            }
            i += take;
            if self.buf[0].len() == N {
                self.frame();
                for b in self.buf.iter_mut() {
                    b.drain(..HOP);
                }
            }
        }
    }

    fn frame(&mut self) {
        let ms: f64 = self.buf.iter().map(|b| b.iter().map(|v| v * v).sum::<f64>()).sum::<f64>() / (N * self.buf.len()) as f64;
        if db(ms) < -60.0 {
            return;
        }
        self.p.iter_mut().for_each(|v| *v = 0.0);
        for b in &self.buf {
            for k in 0..N {
                self.re[k] = b[k] * self.win[k];
                self.im[k] = 0.0;
            }
            self.fft.run(&mut self.re, &mut self.im);
            for k in 0..=N / 2 {
                self.p[k] += self.re[k] * self.re[k] + self.im[k] * self.im[k];
            }
        }
        for (a, v) in self.ltas.iter_mut().zip(&self.p) {
            *a += v;
        }
        self.frames += 1;
        // per-frame edge: highest frequency still within 30 dB of this frame's 8-12 kHz level
        let (k8, k12) = (self.bin(8000.0), self.bin(12000.0));
        let refl = db(self.p[k8..=k12].iter().sum::<f64>() / (k12 - k8 + 1) as f64);
        let kmax = self.bin(0.97 * self.sr / 2.0);
        let kmin = self.bin(1000.0);
        let mut edge = self.freq(kmax);
        let mut k = kmax;
        while k > kmin {
            let lo = k.saturating_sub(4);
            let hi = (k + 4).min(N / 2);
            let lvl = db(self.p[lo..=hi].iter().sum::<f64>() / (hi - lo + 1) as f64);
            if lvl > refl - 30.0 {
                edge = self.freq(k);
                break;
            }
            k -= 1;
        }
        self.edges.push(edge);
    }

    /// Band level (dB) of the long-term spectrum over [f * 2^-1/48, f * 2^1/48].
    fn level(&self, f: f64) -> f64 {
        let lo = self.bin(f * 2f64.powf(-1.0 / 48.0));
        let hi = self.bin(f * 2f64.powf(1.0 / 48.0)).max(lo);
        db(self.ltas[lo..=hi].iter().sum::<f64>() / ((hi - lo + 1) * self.frames.max(1)) as f64)
    }

    fn mean_level(&self, f_lo: f64, f_hi: f64) -> f64 {
        let mut f = f_lo;
        let (mut s, mut c) = (0.0, 0);
        while f <= f_hi {
            s += self.level(f);
            c += 1;
            f *= 2f64.powf(1.0 / 48.0);
        }
        if c == 0 {
            self.level(f_lo)
        } else {
            s / c as f64
        }
    }

    pub fn finish(&self) -> BandwidthReport {
        let nyq = self.sr / 2.0;
        if self.frames < 10 || nyq < 17000.0 {
            return BandwidthReport::clean();
        }
        let top = 20500.0f64.min(0.93 * nyq);
        // 1. steepest edge in the search band
        let (mut fbest, mut sbest) = (15500.0, f64::MIN);
        let mut f = 15500.0;
        while f <= top {
            let s = (self.level(f * 2f64.powf(-1.0 / 6.0)) - self.level(f * 2f64.powf(1.0 / 6.0))) * 3.0;
            if s > sbest {
                sbest = s;
                fbest = f;
            }
            f += 25.0;
        }
        // locate the cliff: first bin above the knee that is 20 dB under the plateau
        let plateau = self.mean_level(fbest * 2f64.powf(-0.5), fbest * 2f64.powf(-1.0 / 6.0));
        let mut cutoff = fbest;
        let k0 = self.bin(fbest * 2f64.powf(-1.0 / 6.0));
        let k1 = self.bin((fbest * 2f64.powf(1.0 / 6.0)).min(0.97 * nyq));
        for k in k0..=k1 {
            let lo = k.saturating_sub(4);
            let hi = (k + 4).min(N / 2);
            let lvl = db(self.ltas[lo..=hi].iter().sum::<f64>() / ((hi - lo + 1) * self.frames) as f64);
            if lvl < plateau - 20.0 {
                cutoff = self.freq(k);
                break;
            }
        }
        // 2. depth, 3. at the floor
        let a_lo = cutoff * 2f64.powf(1.0 / 12.0);
        let a_hi = (cutoff * 2f64.powf(0.5)).min(0.97 * nyq);
        let above = self.mean_level(a_lo, a_hi.max(a_lo));
        let depth = plateau - above;
        let mut floor_samples = Vec::new();
        let mut g = a_lo;
        while g <= 0.97 * nyq {
            floor_samples.push(self.level(g));
            g *= 2f64.powf(1.0 / 48.0);
        }
        // the region above a codec cliff is a FLAT noise floor; a digital (bilinear) low-pass instead
        // keeps plunging toward its zero at Nyquist. Least-squares slope of the above region, dB/oct:
        let above_slope = {
            let pts: Vec<(f64, f64)> = {
                let mut v = Vec::new();
                let mut g = a_lo;
                while g <= 0.97 * nyq {
                    v.push((g.log2(), self.level(g)));
                    g *= 2f64.powf(1.0 / 96.0);
                }
                v
            };
            if pts.len() >= 3 {
                let n = pts.len() as f64;
                let (sx, sy) = pts.iter().fold((0.0, 0.0), |a, p| (a.0 + p.0, a.1 + p.1));
                let (mx, my) = (sx / n, sy / n);
                let num: f64 = pts.iter().map(|p| (p.0 - mx) * (p.1 - my)).sum();
                let den: f64 = pts.iter().map(|p| (p.0 - mx).powi(2)).sum();
                if den > 0.0 { num / den } else { 0.0 }
            } else {
                0.0
            }
        };
        floor_samples.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let floor = floor_samples.get(floor_samples.len() / 10).copied().unwrap_or(above);
        let flatness = (above - floor).max(above_slope.abs() / 4.0);
        // 4. alive right up to the edge
        let alive = self.mean_level(8000.0, 12000.0) - self.mean_level(cutoff * 2f64.powf(-1.0 / 3.0), cutoff * 2f64.powf(-1.0 / 6.0));
        // 5. frame-to-frame consistency of the edge
        let consistent = self.edges.iter().filter(|e| (**e - cutoff).abs() <= 250.0).count() as f64 / self.edges.len().max(1) as f64;
        let conditions = [sbest > 60.0, depth >= 25.0, flatness <= 6.0, alive <= 20.0, consistent >= 0.8];
        let verdict = if conditions.iter().all(|c| *c) {
            Verdict::LikelyTranscode
        } else if conditions[0] && conditions[1] && conditions[2] {
            Verdict::Suspicious
        } else {
            Verdict::Clean
        };
        let source_class = (verdict != Verdict::Clean).then(|| {
            match cutoff {
                c if c < 16500.0 => "lossy ~128 kb/s or lower (MP3/AAC)",
                c if c < 17500.0 => "lossy ~160 kb/s",
                c if c < 19500.0 => "lossy ~192 kb/s",
                _ => "lossy ~256-320 kb/s",
            }
            .to_string()
        });
        BandwidthReport {
            verdict,
            cutoff_hz: (verdict != Verdict::Clean).then_some(cutoff),
            slope_db_oct: sbest,
            depth_db: depth,
            alive_db: alive,
            flatness_db: flatness,
            consistency: consistent,
            conditions,
            source_class,
        }
    }
}
