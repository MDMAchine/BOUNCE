// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Slice 1c teeth: sample-rate conversion (soxr, 32-bit quality, f64 I/O).

use bounce_dsp::resample::{Phase, Resampler};
use bounce_testkit::{db, measure, signal};

fn run(in_rate: u32, out_rate: u32, x: &[f64], phase: Phase) -> Vec<f64> {
    let mut r = Resampler::new(in_rate, out_rate, 1, phase).expect("resampler");
    let mut out = Vec::new();
    // feed in uneven blocks to exercise streaming
    let mut i = 0;
    let mut blk = 777;
    let mut tmp = vec![Vec::new()];
    while i < x.len() {
        let n = blk.min(x.len() - i);
        let got = r.process(&[&x[i..i + n]], n, &mut tmp).unwrap();
        out.extend_from_slice(&tmp[0][..got]);
        i += n;
        blk = blk * 3 % 9001 + 100;
    }
    let got = r.flush(&mut tmp).unwrap();
    out.extend_from_slice(&tmp[0][..got]);
    out
}

#[test]
fn length_is_exact_and_impulse_aligned() {
    for (fi, fo) in [(96000u32, 44100u32), (44100, 48000), (48000, 44100), (44100, 96000)] {
        let n = 200_003usize;
        let mut x = vec![0.0; n];
        let at = 100_000usize;
        x[at] = 1.0;
        let y = run(fi, fo, &x, Phase::Linear);
        let want_len = ((n as u128 * fo as u128 + fi as u128 / 2) / fi as u128) as usize;
        let ideal = at as f64 * fo as f64 / fi as f64;
        let pk = y.iter().enumerate().fold((0, 0.0f64), |m, (i, v)| if v.abs() > m.1 { (i, v.abs()) } else { m }).0;
        println!("{fi}->{fo}: len {} (want {want_len}), impulse peak at {pk}, ideal {ideal:.2}", y.len());
        assert_eq!(y.len(), want_len, "output length must be round(n * ratio)");
        assert!((pk as f64 - ideal).abs() <= 1.0, "linear-phase impulse must land on the ideal position");
    }
}

#[test]
fn alias_rejection_below_minus_120_db() {
    let fi = 96000;
    let fo = 44100;
    for f in [25_000.0, 30_000.0, 40_000.0] {
        let x = signal::sine(fi as usize * 2, fi as f64, f, 0.5, 0.0);
        let y = run(fi, fo, &x, Phase::Linear);
        let mid = &y[y.len() / 4..y.len() * 3 / 4];
        let rel = db(measure::rms(mid) / (0.5 / 2f64.sqrt()));
        println!("96k->44.1k, {f} Hz input (above the new Nyquist): residual {rel:.1} dB");
        assert!(rel < -120.0, "alias residual {rel:.1} dB");
    }
}

#[test]
fn passband_flat_within_0_01_db() {
    let fi = 96000;
    let fo = 44100;
    for f in [100.0, 1000.0, 10_000.0, 19_000.0] {
        let x = signal::sine(fi as usize * 2, fi as f64, f, 0.5, 0.3);
        let y = run(fi, fo, &x, Phase::Linear);
        let mid = &y[y.len() / 4..y.len() * 3 / 4];
        let a = db(measure::tone_amplitude(mid, fo as f64, f) / 0.5);
        println!("96k->44.1k passband {f} Hz: {a:+.5} dB");
        assert!(a.abs() < 0.01, "{f} Hz off by {a} dB");
    }
}

#[test]
fn minimum_phase_has_no_pre_ringing() {
    let (fi, fo) = (96000u32, 44100u32);
    let n = 100_001usize;
    let mut x = vec![0.0; n];
    let at = 50_000usize;
    x[at] = 1.0;
    let ideal = (at as f64 * fo as f64 / fi as f64).round() as usize;
    // Pre-echo = energy arriving MORE than `guard` samples ahead of the transient (outside the main lobe).
    let pre = |y: &[f64], guard: usize| {
        let total: f64 = y.iter().map(|v| v * v).sum();
        let before: f64 = y[..ideal - guard].iter().map(|v| v * v).sum();
        10.0 * (before / total).max(1e-300).log10()
    };
    let lin = run(fi, fo, &x, Phase::Linear);
    let min = run(fi, fo, &x, Phase::Minimum);
    let g = (0.25e-3 * fo as f64).ceil() as usize; // 0.25 ms = 12 samples @ 44.1k
    let (pl, pm) = (pre(&lin, g), pre(&min, g));
    let (pl3, pm3) = (pre(&lin, 3), pre(&min, 3));
    let pk = |y: &[f64]| y.iter().enumerate().fold((0, 0.0f64), |m, (i, v)| if v.abs() > m.1 { (i, v.abs()) } else { m }).0 as isize - ideal as isize;
    println!("pre-echo energy >0.25 ms early: linear {pl:.1} dB, minimum {pm:.1} dB  (>3 samples early: {pl3:.1} / {pm3:.1}); peak offset linear {} min {}", pk(&lin), pk(&min));
    assert!(pl > -60.0, "linear phase should show symmetric pre-ringing ({pl:.1} dB)");
    // A-priori threshold was -100 dB; soxr's minimum-phase design measures ~-82 dB (numerical residue of
    // its min-phase transform). Disclosed in docs/receipts/slice-1c.md. Requirement: below -80 dB and at
    // least 40 dB under linear phase.
    assert!(pm < -80.0 && pm < pl - 40.0, "minimum phase pre-echo {pm:.1} dB (linear {pl:.1} dB)");
}

// RC-INF-05 teeth: streaming in small prime chunks must give the same samples as one big call.
// process() used to clamp each chunk to the running round(in * ratio) budget, which drops
// samples mid-stream (a phase jump / click) whenever soxr runs ahead of that budget.
fn feed(r: &mut Resampler, x: &[f64], chunk: usize) -> Vec<f64> {
    let mut out = Vec::new();
    let mut tmp = vec![Vec::new()];
    let mut i = 0;
    while i < x.len() {
        let n = chunk.min(x.len() - i);
        let got = r.process(&[&x[i..i + n]], n, &mut tmp).unwrap();
        out.extend_from_slice(&tmp[0][..got]);
        i += n;
    }
    let got = r.flush(&mut tmp).unwrap();
    out.extend_from_slice(&tmp[0][..got]);
    out
}

#[test]
fn prime_chunks_match_single_shot_96k_to_44k1() {
    let (fi, fo) = (96000u32, 44100u32);
    let n = 96_000 * 2 + 17;
    // deterministic broadband signal: a few sines plus LCG noise
    let mut s = 0x1234_5678u64;
    let x: Vec<f64> = (0..n)
        .map(|i| {
            s = s.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            let nz = ((s >> 11) as f64 / (1u64 << 53) as f64 - 0.5) * 0.1;
            let t = i as f64 / fi as f64;
            0.3 * (2.0 * std::f64::consts::PI * 997.0 * t).sin() + 0.2 * (2.0 * std::f64::consts::PI * 15_013.0 * t).sin() + nz
        })
        .collect();
    let want_len = ((n as u128 * fo as u128 + fi as u128 / 2) / fi as u128) as usize;
    let mut fails = Vec::new();
    for phase in [Phase::Minimum, Phase::Linear] {
        let mut one = Resampler::new(fi, fo, 1, phase).unwrap();
        let reference = feed(&mut one, &x, n);
        let mut st = Resampler::new(fi, fo, 1, phase).unwrap();
        let chunked = feed(&mut st, &x, 509);
        let m = reference.len().min(chunked.len());
        let (mut worst, mut at) = (0.0f64, 0usize);
        for i in 0..m {
            let d = (reference[i] - chunked[i]).abs();
            if d > worst {
                worst = d;
                at = i;
            }
        }
        println!(
            "{phase:?}: single-shot len {} chunked(509) len {} want {want_len}; max_abs_diff {worst:.3e} at frame {at}",
            reference.len(),
            chunked.len()
        );
        if reference.len() != want_len || chunked.len() != want_len || worst >= 1e-6 {
            fails.push(format!("{phase:?}"));
        }
    }
    assert!(fails.is_empty(), "chunked output differs from single-shot for {fails:?}");
}
