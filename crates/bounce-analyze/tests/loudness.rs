// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Slice 1d teeth: ITU-R BS.1770-4 meter (K-weighting, gating, true peak) on synthesised EBU Tech 3341
//! style signals with analytically known answers.

use bounce_analyze::loudness::{kweight_coeffs, Meter};
use bounce_testkit::{db, signal};

fn tone_stereo(sr: u32, secs: f64, dbfs: f64) -> Vec<Vec<f64>> {
    let n = (sr as f64 * secs) as usize;
    let a = 10f64.powf(dbfs / 20.0);
    vec![signal::sine(n, sr as f64, 1000.0, a, 0.0), signal::sine(n, sr as f64, 1000.0, a, 0.0)]
}

fn concat(parts: &[Vec<Vec<f64>>]) -> Vec<Vec<f64>> {
    let mut out = vec![Vec::new(), Vec::new()];
    for p in parts {
        for c in 0..2 {
            out[c].extend_from_slice(&p[c]);
        }
    }
    out
}

fn measure(sr: u32, x: &[Vec<f64>]) -> Meter {
    let mut m = Meter::new(sr, x.len(), 0);
    let refs: Vec<&[f64]> = x.iter().map(|v| v.as_slice()).collect();
    m.add(&refs, x[0].len());
    m
}

#[test]
fn k_weighting_matches_itu_table_at_48k() {
    let (pb, pa, rb, ra) = kweight_coeffs(48000.0);
    let itu_pb = [1.53512485958697, -2.69169618940638, 1.19839281085285];
    let itu_pa = [-1.69065929318241, 0.73248077421585];
    let itu_ra = [-1.99004745483398, 0.99007225036621];
    let err = pb.iter().zip(&itu_pb).chain(pa[1..].iter().zip(&itu_pa)).chain(ra[1..].iter().zip(&itu_ra)).map(|(a, b)| (a - b).abs()).fold(0.0f64, f64::max);
    println!("K-weighting @48k: pre {pb:?} / {pa:?}, RLB {rb:?} / {ra:?}; max |err| vs ITU table {err:.2e}");
    assert!(err < 1e-6);
    assert_eq!(rb, [1.0, -2.0, 1.0]);
}

#[test]
fn ebu_3341_style_integrated_loudness() {
    for sr in [44100u32, 48000, 96000] {
        let c1 = measure(sr, &tone_stereo(sr, 20.0, -23.0)).integrated();
        let c2 = measure(sr, &tone_stereo(sr, 20.0, -33.0)).integrated();
        // case 3: gating (-36 / -23 / -36)
        let c3 = measure(sr, &concat(&[tone_stereo(sr, 10.0, -36.0), tone_stereo(sr, 60.0, -23.0), tone_stereo(sr, 10.0, -36.0)])).integrated();
        // case 4: absolute + relative gate (-72 / -36 / -23 / -36 / -72)
        let c4 = measure(sr, &concat(&[
            tone_stereo(sr, 10.0, -72.0),
            tone_stereo(sr, 10.0, -36.0),
            tone_stereo(sr, 60.0, -23.0),
            tone_stereo(sr, 10.0, -36.0),
            tone_stereo(sr, 10.0, -72.0),
        ]))
        .integrated();
        println!("{sr} Hz: case1 {c1:.3}  case2 {c2:.3}  case3 {c3:.3}  case4 {c4:.3} LUFS");
        for (got, want) in [(c1, -23.0), (c2, -33.0), (c3, -23.0), (c4, -23.0)] {
            assert!((got - want).abs() <= 0.1, "{sr} Hz: {got:.3} vs {want}");
        }
    }
}

#[test]
fn true_peak_catches_inter_sample_peaks() {
    // Known analog peaks: sines whose samples miss the crest.
    let sr = 48000u32;
    let cases = [(12000.0, std::f64::consts::FRAC_PI_4, 0.891), (8000.0, 0.3, 0.7), (16000.0, 1.1, 0.5), (997.0, 0.2, 0.9)];
    for (f, ph, amp) in cases {
        // 10 ms raised-cosine fades: an abrupt onset has a genuinely higher analog peak (Gibbs), so
        // only a smooth signal has a true peak equal to its amplitude.
        let mut s = signal::sine(sr as usize, sr as f64, f, amp, ph);
        let nf = (sr / 100) as usize;
        let len = s.len();
        for i in 0..nf {
            let g = 0.5 - 0.5 * (std::f64::consts::PI * i as f64 / nf as f64).cos();
            s[i] *= g;
            s[len - 1 - i] *= g;
        }
        let x = vec![s];
        let m = measure(sr, &x);
        let tp = m.true_peak_dbtp();
        let sp = db(m.sample_peak());
        println!("{f} Hz phase {ph:.2} amp {:.2} dBFS: true peak {tp:+.3} dBTP, sample peak {sp:+.3} dBFS", db(amp));
        assert!((tp - db(amp)).abs() <= 0.2, "true peak {tp} vs {}", db(amp));
        assert!(tp >= sp - 1e-9);
    }
    // teeth: the fs/4 @ 45 deg case has a sample peak 3 dB under its true peak
    let x = vec![signal::sine(sr as usize, sr as f64, 12000.0, 1.0, std::f64::consts::FRAC_PI_4)];
    let m = measure(sr, &x);
    assert!((db(m.sample_peak()) - (-3.01)).abs() < 0.05 && m.true_peak_dbtp().abs() < 0.2);
}

#[test]
fn album_loudness_gates_over_all_tracks() {
    let sr = 48000;
    let a = measure(sr, &tone_stereo(sr, 20.0, -14.0));
    let b = measure(sr, &tone_stereo(sr, 20.0, -20.0));
    let album = Meter::integrated_multi(&[&a, &b]);
    // equal-length tracks: album = power mean of the two
    let want = 10.0 * ((10f64.powf(-1.4) + 10f64.powf(-2.0)) / 2.0).log10();
    println!("album of -14 / -20 LUFS tracks: {album:.3} LUFS (power mean {want:.3})");
    assert!((album - want).abs() < 0.05);
}
