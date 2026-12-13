// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! True 2-pass BS.1770-4 loudness normalisation and ReplayGain 2.0.
//! Pass 1 (`analyze`) decodes the source once into the meter (integrated loudness + 8x true peak).
//! `plan_gain` turns that into ONE static gain for the whole file (track mode) or for every track of
//! an album (album mode, gating over all tracks' blocks). Static mode caps the gain at the true-peak
//! ceiling and reports the shortfall; Limit mode applies the full gain and engages the oversampled
//! look-ahead limiter only where peaks would cross the ceiling.

use std::path::Path;

use bounce_analyze::loudness::Meter;
use bounce_codec::AudioBuf;

use crate::engine::{open_input, JobControl, CHUNK_FRAMES};
use crate::format::Format;

/// ReplayGain 2.0 reference loudness.
pub const RG2_REFERENCE_LUFS: f64 = -18.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LoudnessMode {
    /// Pure static gain; if the target would break the true-peak ceiling the gain is capped.
    #[default]
    Static,
    /// Full gain to hit the target; an oversampled look-ahead true-peak limiter holds the ceiling.
    Limit,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Loudness {
    /// Target integrated loudness (None = ReplayGain scan/tag only, no gain change).
    pub target_lufs: Option<f64>,
    pub ceiling_dbtp: f64,
    pub mode: LoudnessMode,
    pub write_replaygain: bool,
}

impl Loudness {
    pub fn target(lufs: f64, ceiling_dbtp: f64) -> Self {
        Self { target_lufs: Some(lufs), ceiling_dbtp, mode: LoudnessMode::Static, write_replaygain: true }
    }
    pub fn scan_only() -> Self {
        Self { target_lufs: None, ceiling_dbtp: -1.0, mode: LoudnessMode::Static, write_replaygain: true }
    }
}

/// Measurements carried from album analysis into each track's render.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AlbumContext {
    pub album_lufs: f64,
    pub album_tp_dbtp: f64,
    pub track_lufs: f64,
    pub track_tp_dbtp: f64,
}

#[derive(Debug, Clone)]
pub struct Analysis {
    pub integrated: f64,
    pub true_peak_dbtp: f64,
    pub sample_peak: f64,
    pub momentary_max: f64,
    pub frames: u64,
}

/// Pass 1: decode the source fully into a BS.1770-4 meter.
pub fn analyze(path: &Path, stream: Option<usize>, ctl: &JobControl) -> Result<(Analysis, Meter), String> {
    let mut d = open_input(path, stream).map_err(|e| e.to_string())?;
    let i = d.info().clone();
    let ch = i.channels as usize;
    let mut meter = Meter::new(i.sample_rate, ch, i.channel_mask);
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
    }
    let a = Analysis {
        integrated: meter.integrated(),
        true_peak_dbtp: meter.true_peak_dbtp(),
        sample_peak: meter.sample_peak(),
        momentary_max: meter.momentary_max(),
        frames: meter.frames(),
    };
    Ok((a, meter))
}

/// Limit mode closed loop: decode, apply `gain_db`, run the true-peak limiter, meter the result.
/// Returns (integrated LUFS, true peak dBTP) of what the render would produce at the source rate.
pub fn measure_limited(path: &Path, stream: Option<usize>, gain_db: f64, ceiling_dbtp: f64, ctl: &JobControl) -> Result<(f64, f64), String> {
    use bounce_dsp::limiter::TruePeakLimiter;
    let mut d = open_input(path, stream).map_err(|e| e.to_string())?;
    let i = d.info().clone();
    let ch = i.channels as usize;
    let mut meter = Meter::new(i.sample_rate, ch, i.channel_mask);
    let mut lim = TruePeakLimiter::new(i.sample_rate, ch, ceiling_dbtp);
    let g = 10f64.powf(gain_db / 20.0);
    let mut buf = AudioBuf::new(ch, CHUNK_FRAMES);
    let mut work: Vec<Vec<f64>> = vec![Vec::new(); ch];
    let mut out: Vec<Vec<f64>> = Vec::new();
    loop {
        if ctl.cancelled() {
            return Err("cancelled".into());
        }
        let n = d.read(&mut buf, CHUNK_FRAMES).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        for (w, p) in work.iter_mut().zip(&buf.planes) {
            w.clear();
            w.extend(p[..n].iter().map(|v| v * g));
        }
        let m = lim.process(&work, n, &mut out);
        let refs: Vec<&[f64]> = out.iter().map(|p| &p[..m]).collect();
        meter.add(&refs, m);
    }
    let m = lim.flush(&mut out);
    let refs: Vec<&[f64]> = out.iter().map(|p| &p[..m]).collect();
    meter.add(&refs, m);
    Ok((meter.integrated(), meter.true_peak_dbtp()))
}

#[derive(Debug, Clone, PartialEq)]
pub struct GainPlan {
    pub gain_db: f64,
    pub limit: bool,
    /// dB of gain withheld because of the true-peak ceiling (Static mode)
    pub capped_by_db: f64,
    pub source_lufs: f64,
    pub source_tp_dbtp: f64,
    pub out_lufs: f64,
    pub out_tp_dbtp: f64,
    pub album: Option<(f64, f64)>,
    pub warnings: Vec<String>,
}

/// Decides the static gain. Reference = album measurements in album mode, else the track's.
pub fn plan_gain(l: &Loudness, track: (f64, f64), album: Option<(f64, f64)>) -> GainPlan {
    let (ref_lufs, ref_tp) = album.unwrap_or(track);
    let mut warnings = Vec::new();
    let mut gain = 0.0;
    let mut limit = false;
    let mut capped = 0.0;
    if let Some(target) = l.target_lufs {
        if !ref_lufs.is_finite() {
            warnings.push("source is silent (below the -70 LUFS gate); no gain applied".into());
        } else {
            let want = target - ref_lufs;
            match l.mode {
                LoudnessMode::Static => {
                    let room = l.ceiling_dbtp - 0.05 - ref_tp;
                    if want > room {
                        gain = room;
                        capped = want - room;
                        warnings.push(format!(
                            "gain capped by {capped:.2} dB to hold the {:.1} dBTP ceiling: loudness reaches {:.2} LUFS instead of {target:.1} (use --limit to hit the target)",
                            l.ceiling_dbtp,
                            ref_lufs + gain
                        ));
                    } else {
                        gain = want;
                    }
                }
                LoudnessMode::Limit => {
                    gain = want;
                    limit = ref_tp + want > l.ceiling_dbtp - 0.1;
                }
            }
        }
    }
    let out_tp = if limit { l.ceiling_dbtp.min(track.1 + gain) } else { track.1 + gain };
    GainPlan {
        gain_db: gain,
        limit,
        capped_by_db: capped,
        source_lufs: track.0,
        source_tp_dbtp: track.1,
        out_lufs: track.0 + gain,
        out_tp_dbtp: out_tp,
        album: album.map(|(lu, tp)| (lu + gain, if limit { l.ceiling_dbtp.min(tp + gain) } else { tp + gain })),
        warnings,
    }
}

/// ReplayGain / R128 tags for `format`, from the post-gain loudness. Empty = container cannot carry them.
pub fn replaygain_tags(format: Format, p: &GainPlan) -> Vec<(String, String)> {
    if !p.out_lufs.is_finite() {
        return Vec::new();
    }
    let lin = |db: f64| 10f64.powf(db / 20.0);
    match format {
        Format::Opus => {
            // RFC 7845: Q7.8 dB relative to -23 LUFS (EBU R128)
            let q = |lufs: f64| ((-23.0 - lufs) * 256.0).round().clamp(-32768.0, 32767.0) as i32;
            let mut v = vec![("R128_TRACK_GAIN".to_string(), q(p.out_lufs).to_string())];
            if let Some((alu, _)) = p.album {
                v.push(("R128_ALBUM_GAIN".into(), q(alu).to_string()));
            }
            v
        }
        Format::Wav | Format::W64 | Format::Aiff | Format::Ape | Format::Ac3 => Vec::new(),
        _ => {
            let mut v = vec![
                ("REPLAYGAIN_TRACK_GAIN".to_string(), format!("{:.2} dB", RG2_REFERENCE_LUFS - p.out_lufs)),
                ("REPLAYGAIN_TRACK_PEAK".to_string(), format!("{:.6}", lin(p.out_tp_dbtp))),
            ];
            if let Some((alu, atp)) = p.album {
                v.push(("REPLAYGAIN_ALBUM_GAIN".into(), format!("{:.2} dB", RG2_REFERENCE_LUFS - alu)));
                v.push(("REPLAYGAIN_ALBUM_PEAK".into(), format!("{:.6}", lin(atp))));
            }
            v.push(("REPLAYGAIN_REFERENCE_LOUDNESS".into(), format!("{RG2_REFERENCE_LUFS:.2} LUFS")));
            v
        }
    }
}
