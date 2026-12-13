// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Slice 1c teeth: word-length reduction with TPDF and noise-shaped dither.

use bounce_dsp::dither::{DitherMode, Ditherer};
use bounce_testkit::{db, measure, signal};

const LSB16: f64 = 1.0 / 32768.0;

fn reduce(x: &[f64], mode: DitherMode, sr: u32) -> Vec<f64> {
    let mut d = Ditherer::new(mode, 16, 1, sr, 42);
    let mut y = x.to_vec();
    d.process(0, &mut y);
    y
}

#[test]
fn minus_100_dbfs_tone_survives_tpdf_but_not_truncation() {
    let sr = 48000;
    let mut x = signal::sine(sr as usize * 4, sr as f64, 1000.0, 1e-5, 0.0); // -100 dBFS, 0.33 LSB @16-bit
    signal::quantize_int(&mut x, 24);
    let flat = reduce(&x, DitherMode::Tpdf, sr);
    let none = reduce(&x, DitherMode::Off, sr);
    let a_flat = measure::tone_amplitude(&flat, sr as f64, 1000.0);
    let a_none = measure::tone_amplitude(&none, sr as f64, 1000.0);
    println!("-100 dBFS tone after 24->16: TPDF {:.2} dB, plain rounding {:.2} dB (re 1e-5)", db(a_flat / 1e-5), db(a_none.max(1e-30) / 1e-5));
    assert!((db(a_flat / 1e-5)).abs() < 1.0, "tone must survive TPDF dither within 1 dB");
    assert!(a_none < 1e-6, "teeth: plain rounding should erase a 0.33-LSB tone");
}

#[test]
fn tpdf_noise_floor_matches_theory() {
    let sr = 48000;
    let x = signal::white(sr as usize * 4, 0.3, 9); // busy signal, so error statistics are signal-independent
    let mut x24 = x.clone();
    signal::quantize_int(&mut x24, 24);
    let y = reduce(&x24, DitherMode::Tpdf, sr);
    let err: Vec<f64> = y.iter().zip(&x24).map(|(a, b)| a - b).collect();
    let got = db(measure::rms(&err));
    let theory = db(LSB16 / 2.0); // TPDF +/-1 LSB + rounding: total error power LSB^2/4
    let mean = err.iter().sum::<f64>() / err.len() as f64;
    println!("TPDF error RMS {got:.2} dBFS, theory {theory:.2} dBFS, mean {:.3} LSB", mean / LSB16);
    assert!((got - theory).abs() < 1.0, "noise floor off theory by {:.2} dB", got - theory);
    assert!(mean.abs() < 0.01 * LSB16, "dither error must be zero-mean");
    for v in &y {
        let k = v / LSB16;
        assert_eq!(k, k.round(), "output must sit exactly on the 16-bit grid");
    }
}

#[test]
fn noise_shaping_moves_noise_out_of_the_sensitive_band() {
    let sr = 44100;
    let x = signal::white(sr as usize * 6, 0.3, 11);
    let mut x24 = x.clone();
    signal::quantize_int(&mut x24, 24);
    let flat = reduce(&x24, DitherMode::Tpdf, sr);
    let shaped = reduce(&x24, DitherMode::Shaped, sr);
    let spec = |y: &[f64]| {
        let e: Vec<f64> = y.iter().zip(&x24).map(|(a, b)| a - b).collect();
        measure::welch(&e, 4096)
    };
    let (sf, ss) = (spec(&flat), spec(&shaped));
    let band = |s: &[f64], lo, hi| 10.0 * measure::band_power(s, sr as f64, lo, hi).log10();
    let mid_gain = band(&ss, 2000.0, 5000.0) - band(&sf, 2000.0, 5000.0);
    let hf_gain = band(&ss, 17000.0, 21000.0) - band(&sf, 17000.0, 21000.0);
    let pk = shaped.iter().fold(0.0f64, |m, v| m.max(v.abs()));
    println!("shaped vs flat TPDF: 2-5 kHz {mid_gain:+.1} dB, 17-21 kHz {hf_gain:+.1} dB, peak {pk:.4}");
    assert!(mid_gain < -10.0, "shaping must cut 2-5 kHz noise by > 10 dB");
    assert!(hf_gain > 6.0, "the noise must go somewhere: HF should rise");
    assert!(pk < 0.31, "shaper must stay stable (no runaway)");
}
