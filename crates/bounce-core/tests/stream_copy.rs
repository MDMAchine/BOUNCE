// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Slice 1b teeth: video-to-audio. A test MKV (video + FLAC "eng" + AAC "jpn"), built by the oracle:
//! - the stream picker lists every stream with codec + language,
//! - stream copy is packet-identical (oracle streamhash of source track == output track),
//! - transcoding a picked stream decodes exactly the samples of that stream.

use bounce_core::{probe_streams, run, Format, Job, JobControl, OutputSpec, OutputStatus, Overwrite, Verify};
use bounce_testkit::{compare_exact, oracle, scratch_dir};

fn fixture(dir: &std::path::Path) -> std::path::PathBuf {
    let p = dir.join("movie.mkv");
    let ps = p.to_string_lossy().to_string();
    oracle::run(&[
        "-f", "lavfi", "-i", "testsrc=size=320x240:rate=25:duration=5",
        "-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000:duration=5",
        "-f", "lavfi", "-i", "sine=frequency=880:sample_rate=44100:duration=5",
        "-map", "0:v", "-map", "1:a", "-map", "2:a",
        "-c:v", "mpeg4", "-q:v", "5",
        "-c:a:0", "flac", "-ac:a:0", "2",
        "-c:a:1", "aac", "-b:a:1", "192k", "-ac:a:1", "2",
        "-metadata:s:a:0", "language=eng", "-metadata:s:a:1", "language=jpn",
        &ps,
    ]);
    p
}

fn streamhash(path: &std::path::Path, map: &str) -> String {
    let (ok, out, err) = oracle::run_capture(&["-v", "error", "-i", &path.to_string_lossy(), "-map", map, "-c", "copy", "-f", "streamhash", "-hash", "sha256", "-"]);
    assert!(ok, "streamhash failed: {err}");
    out.lines().find(|l| l.contains("SHA256")).unwrap_or("").split(',').last().unwrap_or("").to_string()
}

#[test]
fn stream_picker_lists_tracks() {
    let dir = scratch_dir("stream_pick");
    let mkv = fixture(&dir);
    let s = probe_streams(&mkv).expect("probe");
    for e in &s {
        println!("{e:?}");
    }
    let audio: Vec<_> = s.iter().filter(|e| e.is_audio).collect();
    assert_eq!(s.len(), 3);
    assert_eq!(audio.len(), 2);
    assert_eq!((audio[0].codec.as_str(), audio[0].language.as_str()), ("flac", "eng"));
    assert_eq!((audio[1].codec.as_str(), audio[1].language.as_str()), ("aac", "jpn"));
}

#[test]
fn stream_copy_is_packet_identical() {
    let dir = scratch_dir("stream_copy");
    let mkv = fixture(&dir);
    let cases = [(1usize, "jpn_aac.m4a", "0:a:1"), (0usize, "eng_flac.flac", "0:a:0"), (1usize, "jpn_aac.mka", "0:a:1")];
    for (ord, name, map) in cases {
        let out = dir.join(name);
        let job = Job { input: mkv.clone(), stream: Some(ord), copy: true, outputs: vec![OutputSpec::new(&out)], overwrite: Overwrite::Replace, verify: Verify::Exact, ..Default::default() };
        let r = run(&job, &JobControl::default()).expect("copy job");
        println!("copy a:{ord} -> {name}: {:?} frames_written={} decoded_passes={}", r.outputs[0].status, r.outputs[0].frames_written, r.decode_passes);
        assert_eq!(r.outputs[0].status, OutputStatus::Written);
        let a = streamhash(&mkv, map);
        let b = streamhash(&out, "0:a:0");
        println!("   source {map} sha256 {a}\n   output 0:a:0 sha256 {b}");
        assert!(!a.is_empty() && a == b, "packets differ after stream copy");
    }
}

#[test]
fn transcode_picked_stream_exact() {
    let dir = scratch_dir("stream_transcode");
    let mkv = fixture(&dir);
    let out = dir.join("eng.wav");
    let mut o = OutputSpec::new(&out);
    o.format = Some(Format::Wav);
    let job = Job { input: mkv.clone(), stream: Some(0), outputs: vec![o], overwrite: Overwrite::Replace, verify: Verify::Exact, ..Default::default() };
    let r = run(&job, &JobControl::default()).unwrap();
    assert_eq!(r.outputs[0].status, OutputStatus::Written);
    let want = oracle::decode_stream(&mkv, 0, 2);
    let got = oracle::decode(&out, 2);
    let (bad, maxd) = compare_exact(&want, &got);
    println!("stream a:0 (flac) -> wav: {} frames, mismatches {bad}, max|diff| {maxd:e}", got[0].len());
    assert_eq!(bad, 0);
}
