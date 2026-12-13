// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Slice 1d teeth: 2-pass BS.1770-4 normalisation (track + album), true-peak ceiling, limiter,
//! ReplayGain 2.0 tags. Outputs are measured by the ORACLE's independent loudnorm analysis.

use bounce_core::{run, run_album, Bits, Format, Job, JobControl, Loudness, LoudnessMode, OutputSpec, OutputStatus, Overwrite, Verify};
use bounce_testkit::{oracle, scratch_dir, signal, wav};

/// Program material scaled so our generator lands near `lufs_hint`; optional sparse peaky transients.
fn material(dir: &std::path::Path, name: &str, secs: f64, gain: f64, transients: bool) -> std::path::PathBuf {
    let sr = 48000.0;
    let n = (sr * secs) as usize;
    let mut t = signal::program(n, sr, 2, 0.5, name.len() as u64 * 131);
    for p in t.iter_mut() {
        for (i, v) in p.iter_mut().enumerate() {
            *v *= gain;
            if transients && i % 24000 < 24 {
                *v += 0.45 * (1.0 - (i % 24000) as f64 / 24.0) * if (i / 24000) % 2 == 0 { 1.0 } else { -1.0 };
            }
        }
        signal::quantize_int(p, 24);
    }
    let path = dir.join(format!("{name}.wav"));
    wav::write_wav(&path, 48000, &t, wav::WavSample::Int(24));
    path
}

fn flac_out(dir: &std::path::Path, name: &str) -> OutputSpec {
    let mut o = OutputSpec::new(dir.join(format!("{name}.flac")));
    o.format = Some(Format::Flac);
    o.bits = Some(Bits::I24);
    o
}

fn job(input: std::path::PathBuf, out: OutputSpec, l: Loudness) -> Job {
    Job { input, outputs: vec![out], overwrite: Overwrite::Replace, verify: Verify::Exact, loudness: Some(l), ..Default::default() }
}

#[test]
fn track_normalise_to_minus_14_with_replaygain() {
    let dir = scratch_dir("norm_track");
    let src = material(&dir, "quiet", 30.0, 0.15, false);
    let (i0, tp0) = oracle::loudness(&src);
    let r = run(&job(src, flac_out(&dir, "quiet_n"), Loudness::target(-14.0, -1.0)), &JobControl::default()).unwrap();
    assert_eq!(r.outputs[0].status, OutputStatus::Written, "{:?}", r.outputs[0]);
    let (i1, tp1) = oracle::loudness(&r.outputs[0].path);
    let tags = oracle::tags(&r.outputs[0].path);
    println!("source {i0:.2} LUFS / {tp0:.2} dBTP -> output {i1:.2} LUFS / {tp1:.2} dBTP; passes {}; tags {:?}; dsp {:?}", r.decode_passes, tags, r.outputs[0].processing);
    assert_eq!(r.decode_passes, 2, "true 2-pass: analysis + render");
    assert!((i1 - -14.0).abs() <= 0.1, "integrated {i1}");
    assert!(tp1 <= -1.0 + 0.1, "true peak {tp1}");
    let rg: f64 = tags.get("replaygain_track_gain").expect("REPLAYGAIN_TRACK_GAIN").trim_end_matches(" dB").parse().unwrap();
    assert!((rg - (-18.0 - i1)).abs() <= 0.1, "RG track gain {rg} vs measured output {i1}");
}

#[test]
fn static_mode_caps_gain_at_the_true_peak_ceiling() {
    let dir = scratch_dir("norm_cap");
    let src = material(&dir, "peaky", 30.0, 0.12, true);
    let (i0, tp0) = oracle::loudness(&src);
    let r = run(&job(src, flac_out(&dir, "peaky_s"), Loudness::target(-14.0, -1.0)), &JobControl::default()).unwrap();
    let o = &r.outputs[0];
    assert_eq!(o.status, OutputStatus::Written, "{o:?}");
    let (i1, tp1) = oracle::loudness(&o.path);
    println!("source {i0:.2} / {tp0:.2} -> static {i1:.2} LUFS / {tp1:.2} dBTP; warnings {:?}", o.warnings);
    assert!(tp0 + (-14.0 - i0) > -1.0, "fixture must need more gain than the ceiling allows");
    assert!(o.warnings.iter().any(|w| w.contains("capped")), "shortfall must be reported");
    assert!(i1 < -14.0 - 1.0, "gain must have been capped");
    assert!(tp1 <= -1.0 + 0.1 && tp1 >= -1.0 - 0.3, "capped gain should land on the ceiling: {tp1}");
}

#[test]
fn limit_mode_hits_target_under_the_ceiling() {
    let dir = scratch_dir("norm_limit");
    let src = material(&dir, "peaky", 30.0, 0.12, true);
    let mut l = Loudness::target(-14.0, -1.0);
    l.mode = LoudnessMode::Limit;
    let r = run(&job(src, flac_out(&dir, "peaky_l"), l), &JobControl::default()).unwrap();
    let o = &r.outputs[0];
    assert_eq!(o.status, OutputStatus::Written, "{o:?}");
    let (i1, tp1) = oracle::loudness(&o.path);
    println!("limit mode -> {i1:.2} LUFS / {tp1:.2} dBTP; dsp {:?}", o.processing);
    assert!((i1 - -14.0).abs() <= 0.3, "integrated {i1}");
    assert!(tp1 <= -1.0 + 0.1, "true peak {tp1}");
}

#[test]
fn album_mode_keeps_relative_loudness() {
    let dir = scratch_dir("norm_album");
    let a = material(&dir, "loud_track", 20.0, 0.30, false);
    let b = material(&dir, "soft_track", 20.0, 0.15, false);
    let (ia, _) = oracle::loudness(&a);
    let (ib, _) = oracle::loudness(&b);
    let jobs = vec![
        Job { input: a, outputs: vec![flac_out(&dir, "loud_n")], overwrite: Overwrite::Replace, verify: Verify::Exact, ..Default::default() },
        Job { input: b, outputs: vec![flac_out(&dir, "soft_n")], overwrite: Overwrite::Replace, verify: Verify::Exact, ..Default::default() },
    ];
    let reps = run_album(&jobs, &Loudness::target(-14.0, -1.0), &JobControl::default()).unwrap();
    let (oa, _) = oracle::loudness(&reps[0].outputs[0].path);
    let (ob, _) = oracle::loudness(&reps[1].outputs[0].path);
    let ta = oracle::tags(&reps[0].outputs[0].path);
    let tb = oracle::tags(&reps[1].outputs[0].path);
    println!("album in: {ia:.2} / {ib:.2} (diff {:.2}) -> out {oa:.2} / {ob:.2} (diff {:.2}); album gain tags {:?} / {:?}", ia - ib, oa - ob, ta.get("replaygain_album_gain"), tb.get("replaygain_album_gain"));
    assert!(((oa - ob) - (ia - ib)).abs() <= 0.1, "album mode must preserve track-to-track differences");
    assert!(oa > ob + 5.0);
    assert_eq!(ta.get("replaygain_album_gain"), tb.get("replaygain_album_gain"));
    assert!(ta.get("replaygain_album_gain").is_some());
}
