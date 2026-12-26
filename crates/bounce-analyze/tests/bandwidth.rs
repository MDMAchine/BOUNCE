// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! SPEC 5.4 teeth: slope-aware fake-320 / transcode detector on synthetic fixtures, straight into
//! `BandwidthAnalyzer` (no codec in the loop). True-lossless full-band pink must stay Clean; pink
//! brickwalled at 16 kHz and at 20 kHz (the classic "fake 320" edges) must read LikelyTranscode with
//! the cutoff within SPEC tolerance, every one of the five SPEC thresholds met, and the right bitrate
//! class. Naturally dark material (12 dB/oct at 4 kHz) must stay Clean.

use bounce_analyze::bandwidth::{BandwidthAnalyzer, BandwidthReport, Verdict};
use bounce_testkit::signal;

const SR: u32 = 44_100;
const SECS: f64 = 6.0;
/// SPEC 6 table: the cutoff reads within +/- 0.5 kHz of the true edge.
const CUTOFF_TOL_HZ: f64 = 500.0;

fn frames() -> usize {
    (SR as f64 * SECS) as usize
}

/// Stereo pink noise, independent channels, peak 0.5.
fn pink_stereo() -> Vec<Vec<f64>> {
    (0..2u64).map(|c| signal::pink(frames(), 0.5, 0xB0_0C + c)).collect()
}

/// Brickwall at `fc`, then a -96 dBFS white floor (what a 16-bit decode leaves above the cliff).
fn fake_320(fc: f64) -> Vec<Vec<f64>> {
    pink_stereo()
        .iter()
        .enumerate()
        .map(|(c, p)| {
            let floor = signal::white(p.len(), 10f64.powf(-96.0 / 20.0), 0xF1_00 + c as u64);
            signal::brickwall_lowpass(p, SR as f64, fc, 511).iter().zip(&floor).map(|(a, b)| a + b).collect()
        })
        .collect()
}

fn analyze(x: &[Vec<f64>]) -> BandwidthReport {
    let mut a = BandwidthAnalyzer::new(SR, x.len());
    let refs: Vec<&[f64]> = x.iter().map(|v| v.as_slice()).collect();
    // feed in odd-sized blocks so the frame buffering is exercised too
    let n = x[0].len();
    let mut i = 0;
    while i < n {
        let take = 3001.min(n - i);
        let blk: Vec<&[f64]> = refs.iter().map(|r| &r[i..i + take]).collect();
        a.add(&blk, take);
        i += take;
    }
    a.finish()
}

fn show(name: &str, b: &BandwidthReport) {
    println!(
        "{name:<28} verdict {:?} cutoff {:?} slope {:.1} dB/oct depth {:.1} dB flat {:.2} dB alive {:.2} dB consistency {:.1}% conds {:?} class {:?}",
        b.verdict,
        b.cutoff_hz.map(|c| c.round()),
        b.slope_db_oct,
        b.depth_db,
        b.flatness_db,
        b.alive_db,
        b.consistency * 100.0,
        b.conditions,
        b.source_class
    );
}

/// Every SPEC 5.4 threshold, checked against the report's own numbers (not just its bool array).
fn assert_all_thresholds(name: &str, b: &BandwidthReport) {
    assert!(b.slope_db_oct > 60.0, "{name}: slope {:.1} dB/oct not > 60", b.slope_db_oct);
    assert!(b.depth_db >= 25.0, "{name}: depth {:.1} dB not >= 25", b.depth_db);
    assert!(b.flatness_db <= 6.0, "{name}: above-edge {:.2} dB not within 6 dB of floor", b.flatness_db);
    assert!(b.alive_db <= 20.0, "{name}: alive {:.2} dB not within 20 dB of 8-12 kHz", b.alive_db);
    assert!(b.consistency >= 0.8, "{name}: consistency {:.1}% < 80%", b.consistency * 100.0);
    assert_eq!(b.conditions, [true; 5], "{name}: conditions array disagrees with the numbers");
}

fn assert_fake(name: &str, fc: f64, class: &str) {
    let b = analyze(&fake_320(fc));
    show(name, &b);
    assert_eq!(b.verdict, Verdict::LikelyTranscode, "{name}: verdict");
    let cut = b.cutoff_hz.expect("cutoff reported for a flagged file");
    assert!((cut - fc).abs() <= CUTOFF_TOL_HZ, "{name}: cutoff {cut:.0} Hz not {fc:.0} +/- {CUTOFF_TOL_HZ:.0}");
    assert_all_thresholds(name, &b);
    assert_eq!(b.source_class.as_deref(), Some(class), "{name}: bitrate class");
}

#[test]
fn true_lossless_full_band_is_clean() {
    let b = analyze(&pink_stereo());
    show("true lossless (pink)", &b);
    assert_eq!(b.verdict, Verdict::Clean);
    assert_eq!(b.cutoff_hz, None);
    assert_eq!(b.source_class, None);
    // no cliff anywhere in 15.5-20.5 kHz: pink falls ~3 dB/oct, nowhere near the 60 dB/oct gate
    assert!(b.slope_db_oct < 20.0, "full-band slope {:.1} dB/oct should be far under 60", b.slope_db_oct);
}

#[test]
fn fake_320_lowpass_16k_is_likely_transcode() {
    assert_fake("fake-320 (LP 16 kHz)", 16_000.0, "lossy ~128 kb/s or lower (MP3/AAC)");
}

#[test]
fn fake_320_lowpass_20k_is_likely_transcode() {
    assert_fake("fake-320 (LP 20 kHz)", 20_000.0, "lossy ~256-320 kb/s");
}

#[test]
fn dark_ambient_gentle_rolloff_is_clean() {
    let x: Vec<Vec<f64>> = pink_stereo()
        .iter()
        .map(|p| {
            let mut v = signal::butter2_lowpass(p, SR as f64, 4000.0);
            signal::normalize_peak(&mut v, 0.5);
            v
        })
        .collect();
    let b = analyze(&x);
    show("dark ambient (12 dB/oct 4k)", &b);
    assert_eq!(b.verdict, Verdict::Clean);
    assert_eq!(b.cutoff_hz, None);
    // A bilinear 2nd-order LP keeps plunging toward its zero at Nyquist, so the +1/6-oct slope probe
    // (clamped to the Nyquist bin near the top of the search band) reads a fake "cliff" over 60 dB/oct.
    // The guard that keeps it Clean is gate 3: above the edge is not a flat floor (> 6 dB / steep fit).
    assert!(!b.conditions[2], "gate 3 (flat floor above edge) must reject a bilinear roll-off (flat {:.2} dB)", b.flatness_db);
    assert!(b.flatness_db > 6.0, "above-edge flatness {:.2} dB should be well over the 6 dB gate", b.flatness_db);
}
