// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Slice 1c teeth at engine level: SRC + dither wired into the fan-out, with auto-bypass.

use bounce_core::{run, Bits, Format, Job, JobControl, OutputSpec, OutputStatus, Overwrite, Verify};
use bounce_testkit::{compare_exact, db, file_hash, measure, oracle, scratch_dir, signal, wav};

fn job(input: &std::path::Path, outs: Vec<OutputSpec>) -> bounce_core::JobReport {
    let j = Job { input: input.to_path_buf(), outputs: outs, overwrite: Overwrite::Replace, verify: Verify::Exact, ..Default::default() };
    run(&j, &JobControl::default()).expect("job")
}

fn out(path: std::path::PathBuf, f: Format, bits: Option<Bits>, rate: Option<u32>) -> OutputSpec {
    let mut o = OutputSpec::new(path);
    o.format = Some(f);
    o.bits = bits;
    o.sample_rate = rate;
    o
}

#[test]
fn resample_96k_to_44k1_in_engine() {
    let dir = scratch_dir("rd_src");
    let n = 96000 * 3 + 7;
    let mut t = vec![signal::sine(n, 96000.0, 1000.0, 0.5, 0.0), signal::sine(n, 96000.0, 1000.0, 0.5, 1.0)];
    t.iter_mut().for_each(|p| signal::quantize_int(p, 24));
    let src = dir.join("hi.wav");
    wav::write_wav(&src, 96000, &t, wav::WavSample::Int(24));
    let r = job(&src, vec![out(dir.join("lo.flac"), Format::Flac, Some(Bits::I24), Some(44100))]);
    assert_eq!(r.outputs[0].status, OutputStatus::Written, "{:?}", r.outputs[0]);
    let d = oracle::decode(&r.outputs[0].path, 2);
    let want = (n as u64 * 44100 + 48000) / 96000;
    let mid = &d[0][d[0].len() / 4..d[0].len() * 3 / 4];
    let lvl = db(measure::tone_amplitude(mid, 44100.0, 1000.0) / 0.5);
    println!("96k->44.1k via engine: {} frames (want {want}), 1 kHz level {lvl:+.4} dB, processing {:?}", d[0].len(), r.outputs[0].processing);
    assert_eq!(d[0].len() as u64, want);
    assert!(lvl.abs() < 0.01);
}

#[test]
fn widening_16_to_24_is_bit_identical_no_dither() {
    let dir = scratch_dir("rd_bypass");
    let mut t = signal::program(77_777, 44100.0, 2, 0.9, 3);
    t.iter_mut().for_each(|p| signal::quantize_int(p, 16));
    let src = dir.join("s16.wav");
    wav::write_wav(&src, 44100, &t, wav::WavSample::Int(16));
    let r = job(&src, vec![out(dir.join("w24.flac"), Format::Flac, Some(Bits::I24), None)]);
    assert_eq!(r.outputs[0].status, OutputStatus::Written);
    let d = oracle::decode(&r.outputs[0].path, 2);
    let (bad, maxd) = compare_exact(&t, &d);
    println!("16 -> 24-bit: mismatches {bad}, max|diff| {maxd:e}, processing {:?}", r.outputs[0].processing);
    assert_eq!(bad, 0, "widening must not add dither");
}

#[test]
fn reduction_24_to_16_is_tpdf_dithered_and_deterministic() {
    let dir = scratch_dir("rd_dither");
    let mut t = signal::program(200_000, 48000.0, 2, 0.8, 21);
    t.iter_mut().for_each(|p| signal::quantize_int(p, 24));
    let src = dir.join("s24.wav");
    wav::write_wav(&src, 48000, &t, wav::WavSample::Int(24));
    let a = job(&src, vec![out(dir.join("a16.wav"), Format::Wav, Some(Bits::I16), None)]);
    let b = job(&src, vec![out(dir.join("b16.wav"), Format::Wav, Some(Bits::I16), None)]);
    assert_eq!(a.outputs[0].status, OutputStatus::Written);
    let d = oracle::decode(&a.outputs[0].path, 2);
    let err: Vec<f64> = d[0].iter().zip(&t[0]).map(|(x, y)| x - y).collect();
    let rms = db(measure::rms(&err));
    let theory = db(1.0 / 65536.0);
    let mut rounded = t[0].clone();
    signal::quantize_int(&mut rounded, 16);
    let differs = d[0].iter().zip(&rounded).filter(|(x, y)| x != y).count() as f64 / d[0].len() as f64;
    let same_bytes = {
        // data chunks must match; headers are identical too since nothing differs
        file_hash(&a.outputs[0].path) == file_hash(&b.outputs[0].path)
    };
    println!("24->16: error RMS {rms:.2} dBFS (TPDF theory {theory:.2}), {:.1}% of samples differ from plain rounding, reruns byte-identical: {same_bytes}, processing {:?}", differs * 100.0, a.outputs[0].processing);
    assert!((rms - theory).abs() < 1.0);
    assert!(differs > 0.2, "dither must actually be applied");
    assert!(same_bytes, "dither must be deterministic");
}

#[test]
fn lossy_targets_pick_a_legal_rate() {
    let dir = scratch_dir("rd_rates");
    let n44 = 44100 * 2 + 3;
    let mut t = signal::program(n44, 44100.0, 2, 0.8, 5);
    t.iter_mut().for_each(|p| signal::quantize_int(p, 16));
    let src44 = dir.join("s44.wav");
    wav::write_wav(&src44, 44100, &t, wav::WavSample::Int(16));
    let r = job(&src44, vec![out(dir.join("o.opus"), Format::Opus, None, None)]);
    assert_eq!(r.outputs[0].status, OutputStatus::Written, "{:?}", r.outputs[0]);
    assert_eq!(r.outputs[0].sample_rate, 48000);
    let d = oracle::decode(&r.outputs[0].path, 2);
    let want = (n44 as u64 * 48000 + 22050) / 44100;
    println!("44.1k -> Opus: rate {} Hz, decoded {} (want {want})", r.outputs[0].sample_rate, d[0].len());
    assert_eq!(d[0].len() as u64, want, "SRC + Opus gapless must stay sample-exact");

    let n96 = 96000 * 2;
    let mut t96 = signal::program(n96, 96000.0, 2, 0.8, 6);
    t96.iter_mut().for_each(|p| signal::quantize_int(p, 24));
    let src96 = dir.join("s96.wav");
    wav::write_wav(&src96, 96000, &t96, wav::WavSample::Int(24));
    let r = job(&src96, vec![out(dir.join("o.mp3"), Format::Mp3, None, None)]);
    println!("96k -> MP3: {:?} at {} Hz", r.outputs[0].status, r.outputs[0].sample_rate);
    assert_eq!(r.outputs[0].status, OutputStatus::Written);
    assert_eq!(r.outputs[0].sample_rate, 48000);
}
