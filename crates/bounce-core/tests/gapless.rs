// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Slice 1b teeth: gapless sample accuracy. Odd-length program material is encoded to every gapless-
//! capable lossy format; the ORACLE decoder must return EXACTLY the source length (0 samples of slack)
//! with 0 samples of alignment lag. AAC files must also carry a correct iTunSMPB atom.

use bounce_codec::{Encoder, EncoderParams, SampleSpec};
use bounce_core::{run, AacEncoder, Format, Job, JobControl, OutputSpec, OutputStatus, Overwrite, Verify};
use bounce_testkit::{measure, oracle, scratch_dir, signal, wav};

const FRAMES: usize = 100_003;

fn source(dir: &std::path::Path, sr: u32) -> (std::path::PathBuf, Vec<Vec<f64>>) {
    let mut t = signal::program(FRAMES, sr as f64, 2, 0.8, 0x6A9);
    t.iter_mut().for_each(|p| signal::quantize_int(p, 16));
    let p = dir.join(format!("src_{sr}.wav"));
    wav::write_wav(&p, sr, &t, wav::WavSample::Int(16));
    (p, t)
}

/// Parses " 00000000 DDDDDDDD PPPPPPPP NNNNNNNNNNNNNNNN ..." from an iTunSMPB freeform atom.
fn itunsmpb(path: &std::path::Path) -> Option<(u64, u64, u64)> {
    let b = std::fs::read(path).ok()?;
    let pos = b.windows(8).position(|w| w == b"iTunSMPB")?;
    let rest = &b[pos..];
    let d = rest.windows(4).position(|w| w == b"data")?;
    let start = pos + d + 4 + 8; // "data" + type(4) + locale(4)
    let size = u32::from_be_bytes(b[pos + d - 4..pos + d].try_into().ok()?) as usize;
    let s = std::str::from_utf8(&b[start..pos + d - 4 + size]).ok()?;
    let f: Vec<&str> = s.split_whitespace().collect();
    Some((u64::from_str_radix(f[1], 16).ok()?, u64::from_str_radix(f[2], 16).ok()?, u64::from_str_radix(f[3], 16).ok()?))
}

/// Independent (test-side) read of the last elst entry: (segment_duration, media_time). Scans for the
/// 'elst' fourcc; assumes a single track (true for BOUNCE's audio-only M4A).
fn elst_last_entry(path: &std::path::Path) -> Option<(u64, i64)> {
    let b = std::fs::read(path).ok()?;
    let i = b.windows(4).position(|w| w == b"elst")?;
    let ver = b[i + 4];
    let count = u32::from_be_bytes(b[i + 8..i + 12].try_into().ok()?) as usize;
    let esz = if ver == 1 { 20 } else { 12 };
    let e = i + 12 + (count - 1) * esz;
    Some(if ver == 1 {
        (u64::from_be_bytes(b[e..e + 8].try_into().ok()?), i64::from_be_bytes(b[e + 8..e + 16].try_into().ok()?))
    } else {
        (u32::from_be_bytes(b[e..e + 4].try_into().ok()?) as u64, i32::from_be_bytes(b[e + 4..e + 8].try_into().ok()?) as i64)
    })
}

#[test]
fn gapless_exact_length_and_alignment() {
    let dir = scratch_dir("gapless");
    struct C {
        name: &'static str,
        sr: u32,
        format: Format,
        bitrate: Option<u64>,
        vbr: Option<f64>,
        aac: AacEncoder,
    }
    let cases = [
        C { name: "mp3_cbr320", sr: 44100, format: Format::Mp3, bitrate: Some(320_000), vbr: None, aac: AacEncoder::Auto },
        C { name: "mp3_vbr_v0", sr: 44100, format: Format::Mp3, bitrate: None, vbr: Some(0.0), aac: AacEncoder::Auto },
        C { name: "aac_native_256", sr: 44100, format: Format::Aac, bitrate: Some(256_000), vbr: None, aac: AacEncoder::Native },
        C { name: "aac_mf_192", sr: 48000, format: Format::Aac, bitrate: Some(192_000), vbr: None, aac: AacEncoder::Os },
        C { name: "opus_160", sr: 48000, format: Format::Opus, bitrate: Some(160_000), vbr: None, aac: AacEncoder::Auto },
        C { name: "vorbis_q6", sr: 44100, format: Format::Vorbis, bitrate: None, vbr: Some(6.0), aac: AacEncoder::Auto },
    ];
    let mut fails = Vec::new();
    println!("{:<16} {:>9} {:>9} {:>6} {:>5}  itunsmpb(delay,pad,count)", "case", "source", "decoded", "slack", "lag");
    for c in &cases {
        let (src, truth) = source(&dir, c.sr);
        let mut o = OutputSpec::new(dir.join(format!("{}.{}", c.name, c.format.ext())));
        o.format = Some(c.format);
        o.bitrate = c.bitrate;
        o.vbr_quality = c.vbr;
        o.aac = c.aac;
        let job = Job { input: src, outputs: vec![o.clone()], overwrite: Overwrite::Replace, verify: Verify::Length, ..Default::default() };
        let r = run(&job, &JobControl::default()).unwrap();
        if r.outputs[0].status != OutputStatus::Written {
            println!("{:<16} FAILED {:?}", c.name, r.outputs[0].status);
            fails.push(format!("{}: {:?}", c.name, r.outputs[0].status));
            continue;
        }
        let dec = oracle::decode(&o.path, 2);
        let slack = dec[0].len() as i64 - FRAMES as i64;
        let n = dec[0].len().min(FRAMES);
        let lag = measure::best_lag(&truth[0][..n], &dec[0][..n], 3000);
        let smpb = if c.format == Format::Aac { itunsmpb(&o.path) } else { None };
        println!("{:<16} {:>9} {:>9} {:>6} {:>5}  {:?}", c.name, FRAMES, dec[0].len(), slack, lag, smpb);
        if lag != 0 {
            fails.push(format!("{}: lag {lag}", c.name));
        }
        if c.format != Format::Aac {
            if slack != 0 {
                fails.push(format!("{}: slack {slack}", c.name));
            }
            continue;
        }
        // AAC in MP4: FFmpeg's demuxer (the oracle) trims the priming but never the end padding, so it
        // must decode EXACTLY source + iTunSMPB padding (proving the padding value is the real one); the
        // edit list (parsed here independently) must declare exactly the source length; and BOUNCE's own
        // decoder, which honours the edit list, must return exactly the source length.
        match smpb {
            Some((delay, pad, count)) => {
                if count != FRAMES as u64 || (delay + count + pad) % 1024 != 0 {
                    fails.push(format!("{}: bad iTunSMPB delay={delay} pad={pad} count={count}", c.name));
                }
                if slack != pad as i64 {
                    fails.push(format!("{}: oracle slack {slack} != iTunSMPB padding {pad}", c.name));
                }
            }
            None => fails.push(format!("{}: no iTunSMPB atom", c.name)),
        }
        let el = elst_last_entry(&o.path);
        let mut d = bounce_core::open_input(&o.path, None).unwrap();
        let mut own = Vec::new();
        let mut buf = bounce_codec::AudioBuf::new(2, 4096);
        while d.read(&mut buf, 4096).unwrap() > 0 {
            own.extend_from_slice(buf.plane(0));
        }
        let own_lag = measure::best_lag(&truth[0][..own.len().min(FRAMES)], &own[..own.len().min(FRAMES)], 3000);
        println!("{:<16} elst (duration, media_time) = {:?}; BOUNCE decoder: {} frames, lag {own_lag}", "", el, own.len());
        if el.map(|e| e.0) != Some(FRAMES as u64) {
            fails.push(format!("{}: edit list duration {el:?} != {FRAMES}", c.name));
        }
        if own.len() != FRAMES || own_lag != 0 {
            fails.push(format!("{}: BOUNCE decoder {} frames lag {own_lag}", c.name, own.len()));
        }
    }
    assert!(fails.is_empty(), "gapless failures:\n{}", fails.join("\n"));
}

/// Teeth: the same MP3 written WITHOUT the Xing/LAME tag must show the classic encoder delay/padding
/// slack, proving the length check above would catch missing gapless metadata.
#[test]
fn teeth_mp3_without_lame_tag_is_not_gapless() {
    let dir = scratch_dir("gapless_teeth");
    let (_, truth) = source(&dir, 44100);
    let path = dir.join("noxing.mp3");
    let mut p = EncoderParams::new("mp3", "libmp3lame", 44100, 2, SampleSpec::EncoderChoice);
    p.bit_rate = Some(320_000);
    p.format_opts.push(("write_xing".into(), "0".into()));
    let mut e = Encoder::open(&path, &p).unwrap();
    let planes: Vec<&[f64]> = truth.iter().map(|v| v.as_slice()).collect();
    e.write(&planes, FRAMES).unwrap();
    e.finish().unwrap();
    let dec = oracle::decode(&path, 2);
    let slack = dec[0].len() as i64 - FRAMES as i64;
    println!("MP3 without LAME tag: decoded {} for {} source frames (slack {slack})", dec[0].len(), FRAMES);
    assert!(slack >= 576, "expected encoder delay+padding slack without the LAME tag, got {slack}");
}
