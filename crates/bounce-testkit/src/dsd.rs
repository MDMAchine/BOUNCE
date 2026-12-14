// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! DSD test fixtures: a 5th-order error-feedback sigma-delta modulator (NTF zeros at DC, Butterworth
//! poles chosen so |NTF| at Nyquist = 1.5, Lee's stability rule) and an independent DSF writer.

use std::io::Write;
use std::path::Path;

#[derive(Clone, Copy)]
struct C(f64, f64);
impl C {
    fn mul(self, o: C) -> C {
        C(self.0 * o.0 - self.1 * o.1, self.0 * o.1 + self.1 * o.0)
    }
    fn abs(self) -> f64 {
        (self.0 * self.0 + self.1 * self.1).sqrt()
    }
}

/// Digital Butterworth low-pass poles (bilinear, prewarped) for cutoff `w` rad/sample, order `l`.
fn butter_lp_poles(l: usize, w: f64) -> Vec<C> {
    let wa = 2.0 * (w / 2.0).tan();
    (0..l)
        .map(|k| {
            let th = std::f64::consts::PI * (2 * k + l + 1) as f64 / (2 * l) as f64;
            let s = C(wa * th.cos(), wa * th.sin());
            // z = (1 + s/2) / (1 - s/2)
            let num = C(1.0 + s.0 / 2.0, s.1 / 2.0);
            let den = C(1.0 - s.0 / 2.0, -s.1 / 2.0);
            let d2 = den.0 * den.0 + den.1 * den.1;
            C((num.0 * den.0 + num.1 * den.1) / d2, (num.1 * den.0 - num.0 * den.1) / d2)
        })
        .collect()
}

/// Real polynomial coefficients [1, c1, ..., cl] of prod(1 - p z^-1).
fn poly_from_roots(roots: &[C]) -> Vec<f64> {
    let mut p = vec![C(1.0, 0.0)];
    for r in roots {
        let mut q = vec![C(0.0, 0.0); p.len() + 1];
        for (i, c) in p.iter().enumerate() {
            q[i] = C(q[i].0 + c.0, q[i].1 + c.1);
            let t = c.mul(C(-r.0, -r.1));
            q[i + 1] = C(q[i + 1].0 + t.0, q[i + 1].1 + t.1);
        }
        p = q;
    }
    p.iter().map(|c| c.0).collect()
}

pub struct Sdm {
    n: Vec<f64>,
    d: Vec<f64>,
    e_hist: Vec<f64>,
    u_hist: Vec<f64>,
}

impl Sdm {
    /// 5th order, |NTF(-1)| = 1.5.
    pub fn new() -> Self {
        let l = 5;
        let nz = poly_from_roots(&vec![C(1.0, 0.0); l]); // (1 - z^-1)^5
        let target = 1.5;
        let (mut lo, mut hi) = (1e-4, std::f64::consts::PI - 1e-4);
        let mut d = Vec::new();
        for _ in 0..200 {
            let mid = 0.5 * (lo + hi);
            let hp: Vec<C> = butter_lp_poles(l, std::f64::consts::PI - mid).into_iter().map(|q| C(-q.0, -q.1)).collect();
            let dz = poly_from_roots(&hp);
            let n_at = nz.iter().enumerate().map(|(k, c)| c * if k % 2 == 0 { 1.0 } else { -1.0 }).sum::<f64>();
            let d_at = dz.iter().enumerate().map(|(k, c)| c * if k % 2 == 0 { 1.0 } else { -1.0 }).sum::<f64>();
            let g = (n_at / d_at).abs();
            // larger HP cutoff -> poles closer to the unit circle -> |D(-1)| smaller -> g larger
            if g > target {
                hi = mid;
            } else {
                lo = mid;
            }
            d = dz;
        }
        let _ = C(0.0, 0.0).abs();
        Self { n: nz, d, e_hist: vec![0.0; l], u_hist: vec![0.0; l] }
    }

    /// One modulator step: input in [-1, 1], returns +1.0 or -1.0.
    #[inline]
    pub fn step(&mut self, x: f64) -> f64 {
        // u = ((N - D) / D) e  computed as  u[n] = sum_{k>=1} (n_k - d_k) e[n-k] - sum_{k>=1} d_k u[n-k]
        let mut u = 0.0;
        for k in 1..self.n.len() {
            u += (self.n[k] - self.d[k]) * self.e_hist[k - 1] - self.d[k] * self.u_hist[k - 1];
        }
        let v = x + u;
        let y = if v >= 0.0 { 1.0 } else { -1.0 };
        let e = y - v;
        self.e_hist.rotate_right(1);
        self.e_hist[0] = e;
        self.u_hist.rotate_right(1);
        self.u_hist[0] = u;
        y
    }
}

impl Default for Sdm {
    fn default() -> Self {
        Self::new()
    }
}

/// Modulates `planes` (already at the DSD rate) to 1-bit, packed LSB-first bytes per channel.
pub fn modulate(planes: &[Vec<f64>]) -> Vec<Vec<u8>> {
    planes
        .iter()
        .map(|x| {
            let mut m = Sdm::new();
            let mut out = vec![0u8; x.len().div_ceil(8)];
            for (i, v) in x.iter().enumerate() {
                if m.step(*v) > 0.0 {
                    out[i / 8] |= 1 << (i % 8);
                }
            }
            out
        })
        .collect()
}

/// Writes a DSF file (Sony DSD Stream File) from per-channel LSB-first bit buffers.
pub fn write_dsf(path: &Path, dsd_rate: u32, bits: &[Vec<u8>], samples_per_ch: u64) {
    let ch = bits.len();
    let block = 4096usize;
    let bytes_per_ch = bits[0].len();
    let blocks = bytes_per_ch.div_ceil(block);
    let data_len = (blocks * block * ch) as u64;
    let mut f = std::io::BufWriter::new(std::fs::File::create(path).unwrap());
    let total = 28 + 52 + 12 + data_len;
    f.write_all(b"DSD ").unwrap();
    f.write_all(&28u64.to_le_bytes()).unwrap();
    f.write_all(&total.to_le_bytes()).unwrap();
    f.write_all(&0u64.to_le_bytes()).unwrap();
    f.write_all(b"fmt ").unwrap();
    f.write_all(&52u64.to_le_bytes()).unwrap();
    f.write_all(&1u32.to_le_bytes()).unwrap(); // version
    f.write_all(&0u32.to_le_bytes()).unwrap(); // raw DSD
    f.write_all(&(if ch == 2 { 2u32 } else { 1 }).to_le_bytes()).unwrap(); // channel type
    f.write_all(&(ch as u32).to_le_bytes()).unwrap();
    f.write_all(&dsd_rate.to_le_bytes()).unwrap();
    f.write_all(&1u32.to_le_bytes()).unwrap(); // bits per sample (1 = LSB first)
    f.write_all(&samples_per_ch.to_le_bytes()).unwrap();
    f.write_all(&(block as u32).to_le_bytes()).unwrap();
    f.write_all(&0u32.to_le_bytes()).unwrap();
    f.write_all(b"data").unwrap();
    f.write_all(&(12 + data_len).to_le_bytes()).unwrap();
    for b in 0..blocks {
        for c in bits {
            let s = b * block;
            let e = (s + block).min(c.len());
            let mut chunk = c[s..e].to_vec();
            chunk.resize(block, 0x69); // DSD idle pattern (silence)
            f.write_all(&chunk).unwrap();
        }
    }
    f.flush().unwrap();
}
