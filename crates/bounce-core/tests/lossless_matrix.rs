// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Slice 1a teeth: bit-exact lossless round trips.
//! Truth = seeded program material quantised onto the source grid, written by the test kit's own WAV
//! writer. BOUNCE converts it (ONE job, all outputs fanned out from one decode); the ORACLE decoder
//! (separate ffmpeg.exe) decodes every output; every sample must equal truth exactly.

use bounce_core::{run, Bits, Format, Job, JobControl, OutputSpec, OutputStatus, Overwrite, Verify};
use bounce_testkit::{compare_exact, oracle, scratch_dir, signal, wav};

struct Case {
    name: &'static str,
    sr: u32,
    ch: usize,
    src: wav::WavSample,
    bits: Bits,
    targets: &'static [Format],
}

const INT_TARGETS: &[Format] = &[Format::Wav, Format::W64, Format::Aiff, Format::Flac, Format::Alac, Format::WavPack, Format::Ape];
// ALAC stores 16/24-bit only; BOUNCE refuses 32-bit ALAC up front (tested in `refuses_lossy_word_length`).
const INT32_TARGETS: &[Format] = &[Format::Wav, Format::W64, Format::Aiff, Format::Flac, Format::WavPack, Format::Ape];
const FLOAT_TARGETS: &[Format] = &[Format::Wav, Format::W64, Format::Aiff, Format::WavPack];

fn sdk_decode(p: &std::path::Path, ch: usize) -> Vec<Vec<f64>> {
    let mut d = bounce_codec::Decoder::open(p, None).expect("open ape");
    assert!(d.info().codec.contains("Monkey's Audio SDK"), "APE must decode through the SDK, got {}", d.info().codec);
    let mut out = vec![Vec::new(); ch];
    let mut buf = bounce_codec::AudioBuf::new(ch, 8192);
    while d.read(&mut buf, 8192).unwrap() > 0 {
        for c in 0..ch {
            out[c].extend_from_slice(buf.plane(c));
        }
    }
    out
}

fn truth(case: &Case, frames: usize) -> Vec<Vec<f64>> {
    let mut t = signal::program(frames, case.sr as f64, case.ch, 0.97, 0xB0B0_0000 + case.sr as u64);
    for p in t.iter_mut() {
        match case.src {
            wav::WavSample::Int(b) => signal::quantize_int(p, b),
            wav::WavSample::F32 => signal::quantize_f32(p),
            wav::WavSample::F64 => {}
        }
    }
    t
}

/// Guard: this test process must be running BOUNCE's own LGPL libav, not whatever is on PATH.
fn assert_own_libav() {
    let r = bounce_codec::lib_report();
    assert_eq!(r.avcodec_license, "LGPL version 2.1 or later", "test process loaded a foreign libav: {r:?}");
    assert!(!r.configuration.contains("--enable-gpl"));
}

#[test]
fn lossless_matrix_bit_exact() {
    assert_own_libav();
    let cases = [
        Case { name: "s16_44k1_st", sr: 44100, ch: 2, src: wav::WavSample::Int(16), bits: Bits::I16, targets: INT_TARGETS },
        Case { name: "s24_96k_st", sr: 96000, ch: 2, src: wav::WavSample::Int(24), bits: Bits::I24, targets: INT_TARGETS },
        Case { name: "s32_48k_st", sr: 48000, ch: 2, src: wav::WavSample::Int(32), bits: Bits::I32, targets: INT32_TARGETS },
        Case { name: "f32_48k_st", sr: 48000, ch: 2, src: wav::WavSample::F32, bits: Bits::F32, targets: FLOAT_TARGETS },
        Case { name: "s24_48k_5.1", sr: 48000, ch: 6, src: wav::WavSample::Int(24), bits: Bits::I24, targets: &[Format::Wav, Format::Flac, Format::WavPack, Format::Ape] },
    ];
    let dir = scratch_dir("lossless_matrix");
    let frames = 132_301; // odd length on purpose (no frame-size alignment luck)
    let mut failures = Vec::new();
    println!("{:<14} {:<8} {:<7} {:>9} {:>10} {:>12}  result", "source", "target", "bits", "frames", "mismatch", "max|diff|");
    for case in &cases {
        let t = truth(case, frames);
        let src = dir.join(format!("{}.wav", case.name));
        wav::write_wav(&src, case.sr, &t, case.src);
        let outputs: Vec<OutputSpec> = case
            .targets
            .iter()
            .map(|f| {
                let mut o = OutputSpec::new(dir.join(format!("{}_out.{}", case.name, if *f == Format::Alac { "alac.m4a" } else { f.ext() })));
                o.format = Some(*f);
                o.bits = Some(case.bits);
                o
            })
            .collect();
        let job = Job { input: src.clone(), outputs, overwrite: Overwrite::Replace, verify: Verify::Exact, ..Default::default() };
        let report = run(&job, &JobControl::default()).expect("job runs");
        assert_eq!(report.decode_passes, 1);
        for (o, f) in report.outputs.iter().zip(case.targets) {
            let label = format!("{:<14} {:<8} {:<7}", case.name, f.name(), case.bits.label().replace("-bit", "").replace(" float", "f").replace(" int", ""));
            if o.status != OutputStatus::Written {
                println!("{label} {:>9} {:>10} {:>12}  FAIL ({:?})", "-", "-", "-", o.status);
                failures.push(format!("{} -> {}: {:?}", case.name, f.name(), o.status));
                continue;
            }
            // APE: FFmpeg (BOUNCE's and the oracle's) cannot read every file the current Monkey's Audio
            // SDK writes, so the reference decoder for APE is the SDK's own (via bounce_codec::Decoder).
            let got = if *f == Format::Ape { sdk_decode(&o.path, case.ch) } else { oracle::decode(&o.path, case.ch) };
            let (bad, maxd) = if got[0].len() == t[0].len() { compare_exact(&t, &got) } else { (usize::MAX, f64::NAN) };
            let ok = bad == 0 && o.bit_exact == Some(true);
            println!(
                "{label} {:>9} {:>10} {:>12.3e}  {} (engine verify bit_exact={:?})",
                got[0].len(),
                if bad == usize::MAX { "LEN".into() } else { bad.to_string() },
                maxd,
                if ok { "PASS" } else { "FAIL" },
                o.bit_exact
            );
            if !ok {
                failures.push(format!("{} -> {}: oracle mismatches={bad} len={} vs {}", case.name, f.name(), got[0].len(), t[0].len()));
            }
        }
    }
    assert!(failures.is_empty(), "lossless matrix failures:\n{}", failures.join("\n"));
}

/// A request the codec cannot honour losslessly must FAIL up front, never write a quietly-truncated file.
#[test]
fn refuses_lossy_word_length() {
    let dir = scratch_dir("refuse_wordlen");
    let mut t = signal::program(48_000, 48000.0, 2, 0.9, 5);
    t.iter_mut().for_each(|p| signal::quantize_int(p, 32));
    let src = dir.join("s32.wav");
    wav::write_wav(&src, 48000, &t, wav::WavSample::Int(32));
    let mut o = OutputSpec::new(dir.join("s32.m4a"));
    o.format = Some(Format::Alac);
    o.bits = Some(Bits::I32);
    let job = Job { input: src, outputs: vec![o.clone()], overwrite: Overwrite::Replace, ..Default::default() };
    let r = run(&job, &JobControl::default()).unwrap();
    println!("32-bit ALAC request -> {:?}", r.outputs[0].status);
    assert!(matches!(&r.outputs[0].status, OutputStatus::Failed(m) if m.contains("cannot store")));
    assert!(!o.path.exists());
}

/// Teeth for the comparison itself: a single 1-LSB change at 24-bit must be caught.
#[test]
fn comparison_detects_one_lsb() {
    let mut a = vec![signal::sine(10_000, 48000.0, 1000.0, 0.5, 0.0)];
    signal::quantize_int(&mut a[0], 24);
    let mut b = a.clone();
    b[0][4321] += 1.0 / 8_388_608.0;
    let (bad, maxd) = compare_exact(&a, &b);
    println!("one-LSB perturbation: mismatches={bad} max|diff|={maxd:e}");
    assert_eq!(bad, 1);
    assert!((maxd - 1.0 / 8_388_608.0).abs() < 1e-15);
}
