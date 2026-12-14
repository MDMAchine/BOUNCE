// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! One-pass file diagnostics: BS.1770-4 loudness, true peak, fake-lossless/transcode detector,
//! clipping and inter-sample-peak counters.

use std::path::Path;

use bounce_analyze::bandwidth::{BandwidthAnalyzer, BandwidthReport};
use bounce_analyze::clip::{ClipCounter, ClipReport};
use bounce_analyze::loudness::Meter;
use bounce_codec::{AudioBuf, StreamInfo};

use crate::engine::{open_input, JobControl, CHUNK_FRAMES};

#[derive(Debug, Clone)]
pub struct Diagnostics {
    pub source: StreamInfo,
    pub integrated_lufs: f64,
    pub true_peak_dbtp: f64,
    pub momentary_max_lufs: f64,
    pub bandwidth: BandwidthReport,
    pub clip: ClipReport,
}

pub fn diagnose(path: &Path, stream: Option<usize>, ctl: &JobControl) -> Result<Diagnostics, String> {
    let mut d = open_input(path, stream).map_err(|e| e.to_string())?;
    let i = d.info().clone();
    let ch = i.channels as usize;
    let mut meter = Meter::new(i.sample_rate, ch, i.channel_mask);
    let mut bw = BandwidthAnalyzer::new(i.sample_rate, ch);
    let mut clip = ClipCounter::new(i.sample_rate, ch);
    let mut buf = AudioBuf::new(ch, CHUNK_FRAMES);
    loop {
        if ctl.cancelled() {
            return Err("cancelled".into());
        }
        let n = d.read(&mut buf, CHUNK_FRAMES).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        let refs: Vec<&[f64]> = buf.planes.iter().map(|p| &p[..n]).collect();
        meter.add(&refs, n);
        bw.add(&refs, n);
        clip.add(&refs, n);
    }
    Ok(Diagnostics {
        source: i,
        integrated_lufs: meter.integrated(),
        true_peak_dbtp: meter.true_peak_dbtp(),
        momentary_max_lufs: meter.momentary_max(),
        bandwidth: bw.finish(),
        clip: clip.report(),
    })
}
