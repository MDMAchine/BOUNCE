// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! SPEC 5.3 torture test: true 2-pass BS.1770-4 loudness and the true-peak ceiling, held to the
//! standard's tolerances with no extra slack (EBU Tech 3341: integrated +/-0.1 LU; true peak
//! +0.2/-0.4 dB). Vectors: digital silence, -23 LUFS sine, inter-sample-peak sines (EBU 3341
//! cases 15-18 family) at every meter oversampling factor, and a 2-pass normalise into the
//! -1 dBTP limiter.

use bounce_analyze::loudness::Meter;
use bounce_dsp::limiter::TruePeakLimiter;
use bounce_testkit::{db, signal};
use std::f64::consts::PI;

const RATES: [u32; 4] = [44_100, 48_000, 96_000, 192_000];

fn meter(sr: u32, x: &[Vec<f64>]) -> Meter {
    let mut m = Meter::new(sr, x.len(), 0);
    let planes: Vec<&[f64]> = x.iter().map(|c| c.as_slice()).collect();
    m.add(&planes, x[0].len());
    m
}

fn stereo_sine(sr: u32, secs: f64, freq: f64, amp: f64, phase: f64) -> Vec<Vec<f64>> {
    let n = (sr as f64 * secs) as usize;
    let s = signal::sine(n, sr as f64, freq, amp, phase);
    vec![s.clone(), s]
}

/// Raised-cosine fade in/out of `len` samples. An abrupt onset from digital silence rings in any
/// band-limited interpolator (Gibbs) and would put a spurious overshoot on the vector itself; the
/// fades keep the steady-state crest the only true peak in the signal.
fn fade(x: &mut [Vec<f64>], len: usize) {
    let n = x[0].len();
    for c in x.iter_mut() {
        for i in 0..len.min(n / 2) {
            let g = 0.5 - 0.5 * (PI * i as f64 / len as f64).cos();
            c[i] *= g;
            c[n - 1 - i] *= g;
        }
    }
}

#[test]
fn silence_is_minus_infinity_everywhere() {
    for sr in RATES {
        let x = vec![vec![0.0; sr as usize * 5]; 2];
        let m = meter(sr, &x);
        let (i, mm, tp) = (m.integrated(), m.momentary_max(), m.true_peak_dbtp());
        println!("silence {sr:>6} Hz: I {i} LUFS, M max {mm} LUFS, TP {tp} dBTP, SP {}", m.sample_peak());
        assert!(i == f64::NEG_INFINITY, "{sr}: silence integrated must be -inf, got {i}");
        assert!(mm == f64::NEG_INFINITY, "{sr}: silence momentary max must be -inf, got {mm}");
        assert_eq!(m.sample_peak(), 0.0);
        assert!(tp == f64::NEG_INFINITY, "{sr}: silence true peak must be -inf dBTP, got {tp}");
        assert_eq!(m.true_peak_linear(), 0.0);
    }
    // Below the -70 LKFS absolute gate is also -inf (stereo sine at -75 dBFS reads about -75 LUFS).
    let m = meter(48_000, &stereo_sine(48_000, 5.0, 1000.0, 10f64.powf(-75.0 / 20.0), 0.0));
    println!("gated  -75 dBFS sine: I {} LUFS", m.integrated());
    assert!(m.integrated() == f64::NEG_INFINITY);
    // ...while -60 is above the gate and reads correctly.
    let m = meter(48_000, &stereo_sine(48_000, 5.0, 1000.0, 10f64.powf(-60.0 / 20.0), 0.0));
    println!("gated  -60 dBFS sine: I {:.3} LUFS", m.integrated());
    assert!((m.integrated() + 60.0).abs() <= 0.1);
}

#[test]
fn minus_23_lufs_sine_reads_minus_23_within_0_1_lu() {
    // EBU 3341 case 1/2: stereo 1 kHz sine at -23 / -33 dBFS (per channel peak) reads -23 / -33 LUFS.
    for sr in RATES {
        for want in [-23.0, -33.0] {
            let m = meter(sr, &stereo_sine(sr, 20.0, 1000.0, 10f64.powf(want / 20.0), 0.0));
            let (i, mm) = (m.integrated(), m.momentary_max());
            println!("sine {sr:>6} Hz {want} dBFS: I {i:+.4} LUFS (err {:+.4}), M max {mm:+.4}", i - want);
            assert!((i - want).abs() <= 0.1, "{sr}: integrated {i:.4} vs {want}");
            assert!((mm - want).abs() <= 0.1, "{sr}: momentary max {mm:.4} vs {want}");
        }
    }
}

#[test]
fn inter_sample_peaks_read_within_3341_tolerance() {
    // EBU 3341 cases 15-18: 12/8/6 kHz sines at amplitude 0.5 (true peak -6.02 dBTP) with phases
    // that keep samples off the crest, plus an overshoot case (amp 1.41: samples at 0 dBFS, true peak
    // +3.0 dBTP). The in-band tones are held to +0.2/-0.4 dB at every sample rate.
    let ebu: [(f64, f64, f64); 5] = [(12000.0, 0.0, 0.5), (12000.0, 45.0, 0.5), (8000.0, 60.0, 0.5), (6000.0, 67.5, 0.5), (12000.0, 45.0, 1.41)];
    for sr in RATES {
        for (f, ph_deg, amp) in ebu {
            // signal::sine uses sin(); EBU phases refer to cos, so add 90 degrees.
            let mut x = stereo_sine(sr, 1.0, f, amp, (ph_deg + 90.0) * PI / 180.0);
            fade(&mut x, sr as usize / 20);
            let m = meter(sr, &x);
            let (tp, sp, want) = (m.true_peak_dbtp(), db(m.sample_peak()), db(amp));
            println!("ISP {sr:>6} Hz {f:>5} Hz {ph_deg:>5} deg amp {amp}: SP {sp:+.3} dBFS, TP {tp:+.3} dBTP, want {want:+.3} (err {:+.3})", tp - want);
            assert!(tp - want <= 0.2 && tp - want >= -0.4, "{sr} {f} Hz {ph_deg}: TP {tp:.3} vs {want:.3}");
            assert!(tp >= sp - 1e-12);
        }
    }
    // Worst case relative to fs: an fs/4 sine at 45 degrees puts its crest half-way between samples,
    // and between interpolator grid points too. An F-times interpolator can under-read it by at most
    // cos(pi / 4F) (8x: 0.042 dB, 4x: 0.169 dB, 2x at >= 192 kHz: 0.688 dB, where an fs/4 tone is
    // 48 kHz, i.e. ultrasonic); it must never over-read by more than 0.2 dB.
    for sr in RATES {
        let f = bounce_dsp::oversample::factor_for(sr) as f64;
        let bound = 20.0 * (PI / (4.0 * f)).cos().log10();
        let mut x = stereo_sine(sr, 1.0, sr as f64 / 4.0, 0.5, 135.0 * PI / 180.0);
        fade(&mut x, sr as usize / 20);
        let m = meter(sr, &x);
        let (tp, sp, want) = (m.true_peak_dbtp(), db(m.sample_peak()), db(0.5));
        println!("ISP {sr:>6} Hz fs/4 45 deg ({f}x): SP {sp:+.3} dBFS, TP {tp:+.3} dBTP, want {want:+.3} (err {:+.3}, grid bound {bound:+.3})", tp - want);
        assert!(tp - want <= 0.2 && tp - want >= bound - 1e-3, "{sr} fs/4: TP {tp:.3} vs {want:.3} (bound {bound:.3})");
        assert!(tp - sp > 2.0, "{sr}: the inter-sample peak must be caught (SP {sp:.3}, TP {tp:.3})");
    }
}

#[test]
fn two_pass_normalise_hits_target_and_holds_ceiling() {
    let ceiling = -1.0;
    for sr in RATES {
        // ISP-heavy programme: a quiet bed (about -27 LUFS) plus one 20 ms fs/4 45-degree burst per
        // second whose crest sits between samples (samples -3 dB under the true peak). The bursts
        // barely move integrated loudness but put the true peak about 20 dB over it, so every
        // positive-gain target forces the limiter to work on inter-sample peaks only.
        let n = sr as usize * 12;
        let mut x = signal::program(n, sr as f64, 2, 0.05, 7);
        let blen = sr as usize / 50;
        let mut burst = vec![signal::sine(blen, sr as f64, sr as f64 / 4.0, 0.5, 135.0 * PI / 180.0)];
        fade(&mut burst, blen / 4);
        for c in x.iter_mut() {
            for k in 0..12 {
                let at = k * sr as usize + sr as usize / 2;
                for (v, s) in c[at..at + blen].iter_mut().zip(&burst[0]) {
                    *v += s;
                }
            }
        }
        for (target, label) in [(-23.0, "EBU R128"), (-14.0, "Spotify"), (-9.0, "Club")] {
            // Pass 1: analysis only.
            let p1 = meter(sr, &x);
            let gain_db = target - p1.integrated();
            let g = 10f64.powf(gain_db / 20.0);
            // Pass 2a, Static policy: pure gain, capped so gain + TP never crosses the ceiling.
            let cap = (ceiling - p1.true_peak_dbtp()).min(gain_db);
            let gs = 10f64.powf(cap / 20.0);
            let st: Vec<Vec<f64>> = x.iter().map(|c| c.iter().map(|v| v * gs).collect()).collect();
            let m_st = meter(sr, &st);
            // Pass 2b, Hit-target policy: full gain into the true-peak limiter.
            let gained: Vec<Vec<f64>> = x.iter().map(|c| c.iter().map(|v| v * g).collect()).collect();
            let mut lim = TruePeakLimiter::new(sr, 2, ceiling);
            let mut y = vec![Vec::new(), Vec::new()];
            let mut out = Vec::new();
            let mut done = 0;
            while done < n {
                let k = (n - done).min(4096);
                let chunk: Vec<Vec<f64>> = gained.iter().map(|c| c[done..done + k].to_vec()).collect();
                let m = lim.process(&chunk, k, &mut out);
                for c in 0..2 {
                    y[c].extend_from_slice(&out[c][..m]);
                }
                done += k;
            }
            let m = lim.flush(&mut out);
            for c in 0..2 {
                y[c].extend_from_slice(&out[c][..m]);
            }
            assert_eq!(y[0].len(), n, "limiter must keep length");
            let m_lim = meter(sr, &y);
            println!(
                "2-pass {sr:>6} Hz {label:>8} {target}: pass1 I {:+.3} TP {:+.3}; static gain {cap:+.3} -> I {:+.3} TP {:+.3}; limit gain {gain_db:+.3} -> I {:+.3} TP {:+.3} (ceiling {ceiling})",
                p1.integrated(), p1.true_peak_dbtp(), m_st.integrated(), m_st.true_peak_dbtp(), m_lim.integrated(), m_lim.true_peak_dbtp()
            );
            // Static: loudness is exactly pass1 + applied gain, TP never over the ceiling.
            assert!((m_st.integrated() - (p1.integrated() + cap)).abs() <= 0.01);
            assert!(m_st.true_peak_dbtp() <= ceiling + 1e-9, "static TP {:.4}", m_st.true_peak_dbtp());
            if cap == gain_db {
                assert!((m_st.integrated() - target).abs() <= 0.1);
            }
            // Limit: TP never over the ceiling; loudness at target when no limiting was needed.
            assert!(m_lim.true_peak_dbtp() <= ceiling + 1e-9, "{sr} {label}: limited TP {:.4} over {ceiling}", m_lim.true_peak_dbtp());
            assert!(m_lim.integrated() <= target + 0.1);
            if p1.true_peak_dbtp() + gain_db <= ceiling {
                assert!((m_lim.integrated() - target).abs() <= 0.1);
            }
        }
    }
}
