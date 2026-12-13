// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Word-length reduction: dither + quantisation onto the integer grid of the target bit depth.
//!
//! - `Tpdf`: triangular-PDF dither of +/-1 LSB (difference of two uniform variates), then round. The
//!   total error is signal-independent with power LSB^2/4 (RMS = LSB/2).
//! - `Shaped`: the same TPDF dither inside an error-feedback loop with a 5-tap psychoacoustic
//!   (E-weighted, after Lipshitz, Vanderkooy & Wannamaker) noise-transfer function
//!   NTF(z) = 1 - sum(h_k z^-k): noise is pushed out of the 2-5 kHz region where hearing is most
//!   sensitive, toward the top octave. Designed for 44.1/48 kHz; other rates fall back to flat TPDF.
//! - `Off`: plain rounding (truncation distortion on low-level material; offered, never the default).
//!
//! Deterministic: the RNG is seeded per output and channel, so a conversion reproduces bit-for-bit.

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DitherMode {
    Off,
    #[default]
    Tpdf,
    Shaped,
}

impl DitherMode {
    pub fn parse(s: &str) -> Option<DitherMode> {
        Some(match s.to_ascii_lowercase().as_str() {
            "off" | "none" => DitherMode::Off,
            "tpdf" | "flat" => DitherMode::Tpdf,
            "shaped" | "ns" | "noise-shaped" => DitherMode::Shaped,
            _ => return None,
        })
    }
}

/// E-weighted 5-tap shaping filter for 44.1 kHz (Lipshitz et al., "Minimally audible noise shaping").
const E_WEIGHTED: [f64; 5] = [2.033, -2.165, 1.959, -1.590, 0.6149];

struct Chan {
    rng: u64,
    hist: [f64; 5],
}

pub struct Ditherer {
    mode: DitherMode,
    scale: f64,
    chans: Vec<Chan>,
    pub clipped: u64,
}

impl Ditherer {
    pub fn new(mode: DitherMode, bits: u32, channels: usize, sample_rate: u32, seed: u64) -> Self {
        let mode = if mode == DitherMode::Shaped && !(43_000..=49_000).contains(&sample_rate) { DitherMode::Tpdf } else { mode };
        let chans = (0..channels)
            .map(|c| Chan { rng: seed ^ (0x9E37_79B9_7F4A_7C15u64.wrapping_mul(c as u64 + 1)) | 1, hist: [0.0; 5] })
            .collect();
        Self { mode, scale: (1u64 << (bits - 1)) as f64, chans, clipped: 0 }
    }

    pub fn mode(&self) -> DitherMode {
        self.mode
    }

    #[inline]
    fn uniform(state: &mut u64) -> f64 {
        // xorshift64*
        let mut x = *state;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        *state = x;
        (x.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 11) as f64 / (1u64 << 53) as f64
    }

    /// Dithers and quantises channel `ch` in place; output values are exactly k / 2^(bits-1).
    pub fn process(&mut self, ch: usize, x: &mut [f64]) {
        let s = self.scale;
        let (lo, hi) = (-s, s - 1.0);
        let mode = self.mode;
        let c = &mut self.chans[ch];
        for v in x.iter_mut() {
            let mut target = *v * s; // in LSB units
            if mode == DitherMode::Shaped {
                let fb: f64 = E_WEIGHTED.iter().zip(&c.hist).map(|(h, e)| h * e).sum();
                target -= fb;
            }
            let d = match mode {
                DitherMode::Off => 0.0,
                _ => Self::uniform(&mut c.rng) - Self::uniform(&mut c.rng),
            };
            let mut q = (target + d).round();
            if q > hi {
                q = hi;
                self.clipped += 1;
            } else if q < lo {
                q = lo;
                self.clipped += 1;
            }
            if mode == DitherMode::Shaped {
                // total error incl. dither; bounded so a clipped burst cannot destabilise the loop
                let e = (q - target).clamp(-4.0, 4.0);
                c.hist.rotate_right(1);
                c.hist[0] = e;
            }
            *v = q / s;
        }
    }
}
