// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Slice 1e teeth: slope-aware fake-lossless / transcode detector and the clip/ISP counter.

use bounce_analyze::bandwidth::Verdict;
use bounce_core::{diagnose, run, Bits, Format, Job, JobControl, OutputSpec, OutputStatus, Overwrite, Verify};
use bounce_testkit::{scratch_dir, signal, wav};

const SR: u32 = 44100;

fn wav_src(dir: &std::path::Path, name: &str, planes: Vec<Vec<f64>>) -> std::path::PathBuf {
    let mut t = planes;
    t.iter_mut().for_each(|p| signal::quantize_int(p, 16));
    let p = dir.join(format!("{name}.wav"));
    wav::write_wav(&p, SR, &t, wav::WavSample::Int(16));
    p
}

fn convert(input: &std::path::Path, out: std::path::PathBuf, f: Format, bitrate: Option<u64>) -> std::path::PathBuf {
    let mut o = OutputSpec::new(&out);
    o.format = Some(f);
    o.bitrate = bitrate;
    if f.lossless() {
        o.bits = Some(Bits::I16);
    }
    let j = Job { input: input.to_path_buf(), outputs: vec![o], overwrite: Overwrite::Replace, verify: Verify::Length, ..Default::default() };
    let r = run(&j, &JobControl::default()).unwrap();
    assert_eq!(r.outputs[0].status, OutputStatus::Written, "{:?}", r.outputs[0]);
    out
}

#[test]
fn fake_lossless_detector_five_cases() {
    let dir = scratch_dir("fake320");
    let n = SR as usize * 20;
    let pink = |seed| vec![signal::pink(n, 0.7, seed), signal::pink(n, 0.7, seed + 1)];

    // 1) 16 kHz brickwall -> MP3 320k -> "lossless" FLAC
    let bw: Vec<Vec<f64>> = pink(1).iter().map(|p| signal::brickwall_lowpass(p, SR as f64, 16000.0, 511)).collect();
    let s1 = wav_src(&dir, "bw16", bw);
    let m1 = convert(&s1, dir.join("bw16.mp3"), Format::Mp3, Some(320_000));
    let f1 = convert(&m1, dir.join("bw16_fake.flac"), Format::Flac, None);
    // 2) real 128k MP3 -> FLAC
    let s2 = wav_src(&dir, "full", pink(5));
    let m2 = convert(&s2, dir.join("full128.mp3"), Format::Mp3, Some(128_000));
    let f2 = convert(&m2, dir.join("full128_fake.flac"), Format::Flac, None);
    // 3) full-band lossless (true FLAC from the WAV)
    let f3 = convert(&s2, dir.join("full_true.flac"), Format::Flac, None);
    // 4) dark ambient: pink through a gentle 12 dB/oct 4 kHz low-pass, lossless
    let dark: Vec<Vec<f64>> = pink(9).iter().map(|p| {
        let mut v = signal::butter2_lowpass(p, SR as f64, 4000.0);
        signal::normalize_peak(&mut v, 0.7);
        v
    }).collect();
    let f4 = convert(&wav_src(&dir, "dark", dark), dir.join("dark.flac"), Format::Flac, None);
    // 5) white noise up to Nyquist, lossless
    let white = vec![signal::white(n, 0.5, 3), signal::white(n, 0.5, 4)];
    let f5 = convert(&wav_src(&dir, "white", white), dir.join("white.flac"), Format::Flac, None);

    let cases = [
        ("16k brickwall via MP3 320 -> FLAC", &f1, Some(Verdict::LikelyTranscode)),
        ("MP3 128k -> FLAC", &f2, Some(Verdict::LikelyTranscode)),
        ("full-band lossless", &f3, Some(Verdict::Clean)),
        ("dark ambient (12 dB/oct @ 4k)", &f4, Some(Verdict::Clean)),
        ("white to Nyquist", &f5, Some(Verdict::Clean)),
    ];
    let mut fails = Vec::new();
    for (name, path, want) in cases {
        let d = diagnose(path, None, &JobControl::default()).unwrap();
        let b = &d.bandwidth;
        println!(
            "{name:<36} -> {:?} cutoff {:?} slope {:.0} dB/oct depth {:.1} dB alive {:.1} dB consistency {:.0}% conds {:?} class {:?}",
            b.verdict, b.cutoff_hz.map(|c| c.round()), b.slope_db_oct, b.depth_db, b.alive_db, b.consistency * 100.0, b.conditions, b.source_class
        );
        if Some(b.verdict) != want {
            fails.push(format!("{name}: {:?}", b.verdict));
        }
        if name.starts_with("16k") {
            match b.cutoff_hz {
                Some(c) if (c - 16000.0).abs() <= 500.0 => {}
                c => fails.push(format!("{name}: cutoff {c:?} not 16 kHz +/- 0.5")),
            }
        }
    }
    assert!(fails.is_empty(), "detector failures:\n{}", fails.join("\n"));
}

/// The lossy->lossless guard fires during a normal conversion (detector tapped into the single decode
/// pass) when a "lossless" source is really a transcode, and stays silent for a genuine one.
#[test]
fn conversion_warns_on_fake_lossless_source() {
    let dir = scratch_dir("guard");
    let n = SR as usize * 15;
    let pinkv = vec![signal::pink(n, 0.7, 21), signal::pink(n, 0.7, 22)];
    let src = wav_src(&dir, "g_full", pinkv);
    let mp3 = convert(&src, dir.join("g.mp3"), Format::Mp3, Some(128_000));
    let fake = convert(&mp3, dir.join("g_fake.flac"), Format::Flac, None);
    let genuine = convert(&src, dir.join("g_true.flac"), Format::Flac, None);
    let run1 = |input: &std::path::Path, out: &str| {
        let mut o = OutputSpec::new(dir.join(out));
        o.format = Some(Format::Wav);
        let j = Job { input: input.to_path_buf(), outputs: vec![o], overwrite: Overwrite::Replace, ..Default::default() };
        let r = run(&j, &JobControl::default()).unwrap();
        (r.decode_passes, r.outputs[0].warnings.clone())
    };
    let (p_fake, w_fake) = run1(&fake, "from_fake.wav");
    let (p_true, w_true) = run1(&genuine, "from_true.wav");
    println!("fake FLAC -> WAV: passes {p_fake}, warnings {w_fake:?}\ngenuine FLAC -> WAV: passes {p_true}, warnings {w_true:?}");
    assert!(w_fake.iter().any(|w| w.contains("transcode")), "fake-lossless source must be flagged");
    assert!(!w_true.iter().any(|w| w.contains("transcode")), "genuine lossless must not be flagged");
    assert_eq!(p_fake, 1, "the detector must ride along in the single decode pass");
}

#[test]
fn clip_and_isp_counter() {
    let dir = scratch_dir("clipisp");
    let n = SR as usize * 2;
    // hard-clipped sine: 100 Hz at 1.5x full scale -> 2 clipped runs per cycle
    let clipped: Vec<f64> = signal::sine(n, SR as f64, 100.0, 1.5, 0.0).into_iter().map(|v| v.clamp(-1.0, 1.0)).collect();
    // ISP: fs/4 at 45 deg, samples at 0.85 * 1.0 = true peak +1.4 dB above the samples
    let isp: Vec<f64> = signal::sine(n, SR as f64, SR as f64 / 4.0, 1.2, std::f64::consts::FRAC_PI_4);
    let clean = signal::sine(n, SR as f64, 1000.0, 0.5, 0.0);
    let pc = dir.join("clipped.wav");
    let pi = dir.join("isp.wav");
    let pk = dir.join("clean.wav");
    wav::write_wav(&pc, SR, &[clipped.clone(), clipped], wav::WavSample::F32);
    wav::write_wav(&pi, SR, &[isp.clone(), isp], wav::WavSample::F32);
    wav::write_wav(&pk, SR, &[clean.clone(), clean], wav::WavSample::F32);
    let c = diagnose(&pc, None, &JobControl::default()).unwrap().clip;
    let i = diagnose(&pi, None, &JobControl::default()).unwrap().clip;
    let k = diagnose(&pk, None, &JobControl::default()).unwrap().clip;
    println!("clipped sine: {c:?}\nISP sine:     {i:?}\nclean sine:   {k:?}");
    // 100 Hz for 2 s = 200 cycles, 2 flat-tops each, both channels
    assert!((790..=810).contains(&c.clipped_runs), "clipped runs {}", c.clipped_runs);
    assert_eq!(i.clipped_runs, 0);
    assert!(i.isp_events > 1000 && i.isp_max_dbtp > 1.0, "ISP events {} max {}", i.isp_events, i.isp_max_dbtp);
    assert_eq!((k.clipped_runs, k.isp_events), (0, 0));
}
