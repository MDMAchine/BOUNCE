// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Slice 1d teeth: the true-peak limiter holds the ceiling, is bit-transparent away from peaks and
//! keeps exact length/alignment.

use bounce_analyze::loudness::Meter;
use bounce_dsp::limiter::TruePeakLimiter;
use bounce_testkit::{db, signal};

#[test]
fn limiter_holds_ceiling_and_is_transparent_elsewhere() {
    let sr = 48000u32;
    let n = sr as usize * 10;
    let mut x = signal::program(n, sr as f64, 2, 0.35, 4);
    // sparse inter-sample-peak spikes: 12 kHz bursts (fs/4 at 45 deg) reaching ~+6 dBTP
    let spikes: Vec<usize> = (1..10).map(|k| k * sr as usize).collect();
    for &s in &spikes {
        for i in 0..200 {
            let v = 2.0 * (2.0 * std::f64::consts::PI * 12000.0 * i as f64 / sr as f64 + std::f64::consts::FRAC_PI_4).sin() * (std::f64::consts::PI * i as f64 / 200.0).sin();
            x[0][s + i] += v;
            x[1][s + i] -= v;
        }
    }
    let mut m_in = Meter::new(sr, 2, 0);
    m_in.add(&[&x[0], &x[1]], n);
    let mut lim = TruePeakLimiter::new(sr, 2, -1.0);
    let mut y: Vec<Vec<f64>> = vec![Vec::new(), Vec::new()];
    let mut tmp = Vec::new();
    let mut i = 0;
    while i < n {
        let k = 4096.min(n - i);
        let blk = vec![x[0][i..i + k].to_vec(), x[1][i..i + k].to_vec()];
        let m = lim.process(&blk, k, &mut tmp);
        for c in 0..2 {
            y[c].extend_from_slice(&tmp[c][..m]);
        }
        i += k;
    }
    let m = lim.flush(&mut tmp);
    for c in 0..2 {
        y[c].extend_from_slice(&tmp[c][..m]);
    }
    let mut m_out = Meter::new(sr, 2, 0);
    m_out.add(&[&y[0], &y[1]], y[0].len());
    // transparency: compare samples > 250 ms from any spike
    let guard = sr as usize / 4;
    let far = |idx: usize| spikes.iter().all(|&s| idx + guard < s || idx > s + 200 + guard);
    let mut checked = 0usize;
    let mut diff = 0usize;
    for idx in 0..n {
        if far(idx) {
            checked += 1;
            if y[0][idx] != x[0][idx] || y[1][idx] != x[1][idx] {
                diff += 1;
            }
        }
    }
    println!(
        "limiter: in TP {:+.2} dBTP -> out TP {:+.2} dBTP (ceiling -1.0); max reduction {:.2} dB; len {} -> {}; far-from-peak samples identical: {}/{} (latency {} samples)",
        m_in.true_peak_dbtp(),
        m_out.true_peak_dbtp(),
        db(lim.min_gain),
        n,
        y[0].len(),
        checked - diff,
        checked,
        lim.latency()
    );
    assert!(m_in.true_peak_dbtp() > 4.0, "fixture must exceed the ceiling by a lot");
    assert!(m_out.true_peak_dbtp() <= -1.0, "ceiling violated");
    assert_eq!(y[0].len(), n, "length must be exact");
    assert_eq!(diff, 0, "limiter must be bit-transparent away from peaks (and correctly aligned)");
}
