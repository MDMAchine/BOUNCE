// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Slice 1e teeth: DSD (DSF) decode with BOUNCE's own multistage decimator.
//! A priori criteria (set before the first run, see docs/receipts/slice-1e.md):
//!  - output 88.2 kHz, exactly n_dsd / 32 frames (DSD64), tone level within 0.05 dB;
//!  - in-band (20 Hz-20 kHz) THD+N within 1 dB of the 1-bit stream's OWN in-band THD+N (measured
//!    directly on the +/-1 stream: the decimator must not add noise or distortion) and below -95 dB;
//!  - ultrasonic residual 30-44 kHz at least 100 dB below the tone (the SDM noise hump is removed).

use bounce_testkit::{db, dsd, fft, measure, oracle, scratch_dir, signal};

#[test]
fn dsd64_decimation_is_clean() {
    let dir = scratch_dir("dsd");
    let rate = 2_822_400u32;
    let n = 1usize << 22; // 1.486 s
    let fade = rate as usize / 50;
    let mk = |ph: f64| {
        let mut x = signal::sine(n, rate as f64, 1000.0, 0.5, ph);
        for i in 0..fade {
            let g = 0.5 - 0.5 * (std::f64::consts::PI * i as f64 / fade as f64).cos();
            x[i] *= g;
            x[n - 1 - i] *= g;
        }
        x
    };
    let planes = vec![mk(0.0), mk(0.7)];
    let bits = dsd::modulate(&planes);
    let path = dir.join("tone_dsd64.dsf");
    dsd::write_dsf(&path, rate, &bits, n as u64);

    // reference: in-band THD+N of the 1-bit stream itself, measured at the DSD rate
    let pm: Vec<f64> = (0..n).map(|i| if bits[0][i / 8] >> (i % 8) & 1 == 1 { 1.0 } else { -1.0 }).collect();
    let ref_thdn = measure::thdn_db(&pm, rate as f64, 1000.0, 20.0, 20000.0);

    let mut d = bounce_codec::Decoder::open(&path, None).expect("BOUNCE must open DSF");
    let info = d.info().clone();
    let mut out = vec![Vec::new(), Vec::new()];
    let mut buf = bounce_codec::AudioBuf::new(2, 8192);
    while d.read(&mut buf, 8192).unwrap() > 0 {
        for c in 0..2 {
            out[c].extend_from_slice(buf.plane(c));
        }
    }
    let y = &out[0];
    let mid = &y[y.len() / 6..y.len() * 5 / 6];
    let lvl = db(measure::tone_amplitude(mid, info.sample_rate as f64, 1000.0) / 0.5);
    let thdn = measure::thdn_db(mid, info.sample_rate as f64, 1000.0, 20.0, 20000.0);
    let spec = fft::power_spectrum(&mid[..1 << 16]);
    let tone = measure::band_power(&spec, info.sample_rate as f64, 990.0, 1010.0);
    let hump = measure::band_power(&spec, info.sample_rate as f64, 30000.0, 44000.0);
    let ultra = 10.0 * (hump / tone).log10();
    // informational cross-check with the oracle's dsd decoder
    let ff = oracle::decode(&path, 2);
    let ff_thdn = measure::thdn_db(&ff[0][ff[0].len() / 6..ff[0].len() * 5 / 6], 352800.0, 1000.0, 20.0, 20000.0);
    println!(
        "DSF {} -> {} Hz, {} frames (want {}), level {lvl:+.3} dB, THD+N {thdn:.1} dB (1-bit stream itself {ref_thdn:.1} dB; oracle ffmpeg {ff_thdn:.1} dB), 30-44 kHz residual {ultra:.1} dB re tone, codec {}",
        rate, info.sample_rate, y.len(), n / 32, info.codec
    );
    assert_eq!(info.sample_rate, 88200);
    assert_eq!(y.len(), n / 32);
    assert!(lvl.abs() < 0.05);
    assert!(thdn <= ref_thdn + 1.0 && thdn < -95.0, "THD+N {thdn:.1} vs stream {ref_thdn:.1}");
    assert!(ultra < -100.0, "ultrasonic residual {ultra:.1} dB");
}
