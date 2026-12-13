// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Final word-length stage: puts samples exactly onto the output grid so the C shim's conversion is
//! lossless. Integer targets: k / 2^(bits-1), clamped (clips counted). Float32 targets: round to f32.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    Int(u32),
    F32,
    F64,
}

#[derive(Debug, Clone)]
pub struct Quantizer {
    target: Target,
    scale: f64,
    pub clipped: u64,
}

impl Quantizer {
    pub fn new(target: Target) -> Self {
        let scale = match target {
            Target::Int(b) => (1u64 << (b - 1)) as f64,
            _ => 1.0,
        };
        Self { target, scale, clipped: 0 }
    }

    pub fn target(&self) -> Target {
        self.target
    }

    /// Rounds `x` (already dithered if a dither stage precedes this) onto the target grid in place.
    pub fn process(&mut self, x: &mut [f64]) {
        match self.target {
            Target::Int(_) => {
                let s = self.scale;
                let hi = s - 1.0;
                for v in x.iter_mut() {
                    let mut q = (*v * s).round();
                    if q > hi {
                        q = hi;
                        self.clipped += 1;
                    } else if q < -s {
                        q = -s;
                        self.clipped += 1;
                    }
                    *v = q / s;
                }
            }
            Target::F32 => {
                for v in x.iter_mut() {
                    *v = *v as f32 as f64;
                }
            }
            Target::F64 => {}
        }
    }

    /// Size of one LSB in full-scale units (for dither scaling).
    pub fn lsb(&self) -> f64 {
        1.0 / self.scale
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grid_values_pass_through_exactly() {
        let mut q = Quantizer::new(Target::Int(24));
        let src: Vec<f64> = (-1000..1000).map(|k| k as f64 * 4099.0 / 8388608.0).collect();
        let mut x = src.clone();
        q.process(&mut x);
        assert_eq!(x, src);
        assert_eq!(q.clipped, 0);
    }

    #[test]
    fn clamps_and_counts() {
        let mut q = Quantizer::new(Target::Int(16));
        let mut x = vec![1.0, -1.0, 1.5, 0.99999];
        q.process(&mut x);
        assert_eq!(x[0], 32767.0 / 32768.0);
        assert_eq!(x[1], -1.0);
        assert_eq!(x[2], 32767.0 / 32768.0);
        assert_eq!(q.clipped, 3, "1.0, 1.5 and 0.99999 (rounds to 32768) all exceed +32767");
    }
}
