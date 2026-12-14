// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Clipping and inter-sample-peak (ISP) counters.
//! - Clipped run: 3 or more consecutive samples at full scale (|x| >= 0.9999) on one channel.
//! - ISP event: an input step whose 8x-interpolated (4x >= 96 kHz) waveform exceeds 0 dBFS, i.e. a
//!   peak a DAC will reconstruct above full scale even if no sample does.

use bounce_dsp::oversample::{factor_for, PeakInterpolator};

pub const CLIP_LEVEL: f64 = 0.9999;
pub const MIN_RUN: u64 = 3;

#[derive(Debug, Clone, Default)]
pub struct ClipReport {
    pub clipped_runs: u64,
    pub clipped_samples: u64,
    pub isp_events: u64,
    /// highest true peak seen, dBTP
    pub isp_max_dbtp: f64,
}

pub struct ClipCounter {
    run: Vec<u64>,
    interp: Vec<PeakInterpolator>,
    rep: ClipReport,
    tp_max: f64,
}

impl ClipCounter {
    pub fn new(sr: u32, channels: usize) -> Self {
        Self {
            run: vec![0; channels],
            interp: vec![PeakInterpolator::new(factor_for(sr)); channels],
            rep: ClipReport::default(),
            tp_max: 0.0,
        }
    }

    fn close_run(rep: &mut ClipReport, run: &mut u64) {
        if *run >= MIN_RUN {
            rep.clipped_runs += 1;
            rep.clipped_samples += *run;
        }
        *run = 0;
    }

    pub fn add(&mut self, planes: &[&[f64]], n: usize) {
        for (c, p) in planes.iter().enumerate() {
            for &x in &p[..n] {
                if x.abs() >= CLIP_LEVEL {
                    self.run[c] += 1;
                } else {
                    Self::close_run(&mut self.rep, &mut self.run[c]);
                }
                // gated at 0 dBFS: the convolution only runs where an over is possible
                let pk = self.interp[c].push_gated(x, 1.0);
                if pk > 1.0 {
                    self.rep.isp_events += 1;
                }
                if pk > self.tp_max {
                    self.tp_max = pk;
                }
                if x.abs() > self.tp_max {
                    self.tp_max = x.abs();
                }
            }
        }
    }

    pub fn report(&self) -> ClipReport {
        let mut r = self.rep.clone();
        for run in &self.run {
            let mut tmp = *run;
            Self::close_run(&mut r, &mut tmp);
        }
        r.isp_max_dbtp = 20.0 * self.tp_max.max(1e-300).log10();
        r
    }
}
