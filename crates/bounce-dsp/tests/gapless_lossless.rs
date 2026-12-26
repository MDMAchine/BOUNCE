// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! SPEC 5.5 teeth: lossless gapless sample accuracy through the codec boundary. WAV and FLAC
//! fixtures at awkward lengths (1 frame, FLAC block size +/- 1, odd program length) are encoded and
//! decoded in uneven blocks; the decoder must return EXACTLY the source frame count (0 slack) and the
//! same samples bit for bit. Two segments encoded separately and concatenated after decode must equal
//! the whole program encoded once (no gap or overlap at the seam), and a container-style end trim
//! (`Decoder::set_frame_limit`) must cut padding to the exact frame.

use bounce_codec::{AudioBuf, Decoder, Encoder, EncoderParams, SampleSpec};
use bounce_testkit::{scratch_dir, signal};
use std::path::Path;

const SR: u32 = 44_100;
const CH: usize = 2;

struct Fmt {
    name: &'static str,
    ext: &'static str,
    format: &'static str,
    codec: &'static str,
    spec: SampleSpec,
}

const FMTS: [Fmt; 5] = [
    Fmt { name: "wav_s16", ext: "wav", format: "wav", codec: "pcm_s16le", spec: SampleSpec::Int(16) },
    Fmt { name: "wav_s24", ext: "wav", format: "wav", codec: "pcm_s24le", spec: SampleSpec::Int(24) },
    Fmt { name: "wav_f32", ext: "wav", format: "wav", codec: "pcm_f32le", spec: SampleSpec::F32 },
    Fmt { name: "flac_s16", ext: "flac", format: "flac", codec: "flac", spec: SampleSpec::Int(16) },
    Fmt { name: "flac_s24", ext: "flac", format: "flac", codec: "flac", spec: SampleSpec::Int(24) },
];

/// Program material quantised to the target format so a lossless roundtrip must be bit exact.
fn source(frames: usize, spec: SampleSpec, seed: u64) -> Vec<Vec<f64>> {
    let mut t = signal::program(frames, SR as f64, CH, 0.8, seed);
    for p in &mut t {
        match spec {
            SampleSpec::Int(b) => signal::quantize_int(p, b as u32),
            SampleSpec::F32 => signal::quantize_f32(p),
            _ => {}
        }
    }
    t
}

/// Uneven block sizes so no block boundary lines up with a codec frame.
fn next_blk(b: usize) -> usize {
    b * 7 % 5003 + 61
}

/// Encodes `planes` in uneven blocks; returns the encoder's own input frame count.
fn encode(path: &Path, f: &Fmt, planes: &[Vec<f64>]) -> u64 {
    let p = EncoderParams::new(f.format, f.codec, SR, CH as u16, f.spec);
    let mut e = Encoder::open(path, &p).unwrap_or_else(|er| panic!("{} open: {er:?}", f.name));
    let n = planes[0].len();
    let (mut i, mut blk) = (0, 333);
    while i < n {
        let k = blk.min(n - i);
        let refs: Vec<&[f64]> = planes.iter().map(|p| &p[i..i + k]).collect();
        e.write(&refs, k).unwrap();
        i += k;
        blk = next_blk(blk);
    }
    let fin = e.frames_in();
    e.finish().unwrap();
    fin
}

/// Decodes in uneven read sizes; optional end trim. Returns (planes, reported total, frames_out).
fn decode(path: &Path, limit: Option<u64>) -> (Vec<Vec<f64>>, Option<u64>, u64) {
    let mut d = Decoder::open(path, None).unwrap_or_else(|er| panic!("decode open {}: {er:?}", path.display()));
    if let Some(l) = limit {
        d.set_frame_limit(l);
    }
    let total = d.info().total_frames;
    let ch = d.info().channels as usize;
    let mut out = vec![Vec::new(); ch];
    let mut buf = AudioBuf::new(ch, 8192);
    let mut blk = 517;
    loop {
        let n = d.read(&mut buf, blk).unwrap();
        if n == 0 {
            break;
        }
        for c in 0..ch {
            out[c].extend_from_slice(buf.plane(c));
        }
        blk = next_blk(blk).min(8192);
    }
    let fo = d.frames_out();
    (out, total, fo)
}

/// Gapless verdict: exact length and bit-exact samples. Returns (slack, mismatching samples).
fn check(truth: &[Vec<f64>], got: &[Vec<f64>]) -> (i64, usize) {
    let slack = got.first().map_or(0, |p| p.len()) as i64 - truth[0].len() as i64;
    let mut bad = (truth.len() as i64 - got.len() as i64).unsigned_abs() as usize;
    for (a, b) in truth.iter().zip(got) {
        bad += a.len().abs_diff(b.len());
        bad += a.iter().zip(b).filter(|(x, y)| x.to_bits() != y.to_bits()).count();
    }
    (slack, bad)
}

fn concat(a: &[Vec<f64>], b: &[Vec<f64>]) -> Vec<Vec<f64>> {
    a.iter().zip(b).map(|(x, y)| x.iter().chain(y).copied().collect()).collect()
}

#[test]
fn lossless_roundtrip_exact_frame_count() {
    let dir = scratch_dir("gapless_lossless");
    // 4608 = FFmpeg FLAC block size at 44.1 kHz: test one short, exact, one over, plus odd lengths.
    let lens = [1usize, 4607, 4608, 4609, 100_003];
    let mut fails = Vec::new();
    println!("{:<10} {:>8} {:>8} {:>8} {:>9} {:>6} {:>6}", "fmt", "source", "enc_in", "decoded", "reported", "slack", "diff");
    for f in &FMTS {
        for (k, &n) in lens.iter().enumerate() {
            let truth = source(n, f.spec, 0x5A5 + k as u64);
            let path = dir.join(format!("{}_{n}.{}", f.name, f.ext));
            let fin = encode(&path, f, &truth);
            let (got, total, fo) = decode(&path, None);
            let (slack, bad) = check(&truth, &got);
            println!("{:<10} {:>8} {:>8} {:>8} {:>9} {:>6} {:>6}", f.name, n, fin, got[0].len(), format!("{total:?}"), slack, bad);
            if fin != n as u64 || slack != 0 || bad != 0 || fo != n as u64 {
                fails.push(format!("{} n={n}: enc_in={fin} slack={slack} diff={bad} frames_out={fo}", f.name));
            }
            if total.is_some_and(|t| t != n as u64) {
                fails.push(format!("{} n={n}: reported total {total:?}", f.name));
            }
        }
    }
    assert!(fails.is_empty(), "lossless gapless failures:\n{}", fails.join("\n"));
}

#[test]
fn concat_of_segments_equals_whole_no_seam_gap() {
    let dir = scratch_dir("gapless_concat");
    let (na, nb) = (44_101usize, 55_557usize);
    let mut fails = Vec::new();
    println!("{:<10} {:>8} {:>8} {:>8} {:>6} {:>6} {:>10}", "fmt", "a", "b", "joined", "slack", "diff", "seam_diff");
    for f in &FMTS {
        let whole = source(na + nb, f.spec, 0xC0C);
        let a: Vec<Vec<f64>> = whole.iter().map(|p| p[..na].to_vec()).collect();
        let b: Vec<Vec<f64>> = whole.iter().map(|p| p[na..].to_vec()).collect();
        let (pa, pb, pw) = (dir.join(format!("{}_a.{}", f.name, f.ext)), dir.join(format!("{}_b.{}", f.name, f.ext)), dir.join(format!("{}_w.{}", f.name, f.ext)));
        encode(&pa, f, &a);
        encode(&pb, f, &b);
        encode(&pw, f, &whole);
        let joined = concat(&decode(&pa, None).0, &decode(&pb, None).0);
        let (dw, _, _) = decode(&pw, None);
        let (slack, bad) = check(&whole, &joined);
        let (wslack, wbad) = check(&dw, &joined);
        // the 64 samples either side of the seam, compared on their own so a seam fault is named
        let seam: usize = if joined[0].len() >= na + 64 {
            (0..CH).map(|c| (na - 64..na + 64).filter(|&i| joined[c][i].to_bits() != whole[c][i].to_bits()).count()).sum()
        } else {
            usize::MAX
        };
        println!("{:<10} {:>8} {:>8} {:>8} {:>6} {:>6} {:>10}", f.name, na, nb, joined[0].len(), slack, bad, seam);
        if slack != 0 || bad != 0 || wslack != 0 || wbad != 0 || seam != 0 {
            fails.push(format!("{}: slack={slack} diff={bad} vs_whole=({wslack},{wbad}) seam={seam}", f.name));
        }
    }
    assert!(fails.is_empty(), "concat seam failures:\n{}", fails.join("\n"));
}

#[test]
fn end_trim_cuts_padding_to_the_exact_frame() {
    let dir = scratch_dir("gapless_trim");
    let n = 100_003usize;
    let mut fails = Vec::new();
    println!("{:<10} {:>8} {:>8} {:>8} {:>9} {:>6}", "fmt", "file", "limit", "decoded", "reported", "diff");
    for f in &FMTS {
        let truth = source(n, f.spec, 0x7E1);
        let path = dir.join(format!("{}.{}", f.name, f.ext));
        encode(&path, f, &truth);
        // trim to a length that is not a block multiple, to exactly the file length, and past the end
        for limit in [n as u64 - 1234, n as u64 - 1, n as u64, n as u64 + 999] {
            let want = (limit as usize).min(n);
            let prefix: Vec<Vec<f64>> = truth.iter().map(|p| p[..want].to_vec()).collect();
            let (got, total, fo) = decode(&path, Some(limit));
            let (slack, bad) = check(&prefix, &got);
            println!("{:<10} {:>8} {:>8} {:>8} {:>9} {:>6}", f.name, n, limit, got[0].len(), format!("{total:?}"), bad);
            if slack != 0 || bad != 0 || fo != want as u64 {
                fails.push(format!("{} limit={limit}: decoded {} want {want} diff={bad} frames_out={fo}", f.name, got[0].len()));
            }
        }
    }
    assert!(fails.is_empty(), "end-trim failures:\n{}", fails.join("\n"));
}

/// Negative control: the verdict must flag one frame of padding, one dropped frame, a one-frame
/// seam shift and a single flipped LSB; otherwise the tests above could pass vacuously.
#[test]
fn teeth_check_flags_one_frame_faults() {
    let truth = source(10_007, SampleSpec::Int(16), 0x1EE);
    let pad: Vec<Vec<f64>> = truth.iter().map(|p| p.iter().copied().chain([0.0]).collect()).collect();
    let drop: Vec<Vec<f64>> = truth.iter().map(|p| p[..p.len() - 1].to_vec()).collect();
    let shift: Vec<Vec<f64>> = truth.iter().map(|p| [&p[..5000], &[0.0][..], &p[5000..p.len() - 1]].concat()).collect();
    let mut lsb = truth.clone();
    lsb[1][7777] += 1.0 / 32768.0;
    let cases = [("clean", check(&truth, &truth)), ("pad+1", check(&truth, &pad)), ("drop-1", check(&truth, &drop)), ("seam_shift", check(&truth, &shift)), ("lsb_flip", check(&truth, &lsb))];
    for (name, (slack, bad)) in &cases {
        println!("{name:<11} slack={slack:>3} diff={bad}");
    }
    assert_eq!(cases[0].1, (0, 0));
    assert_eq!(cases[1].1 .0, 1);
    assert_eq!(cases[2].1 .0, -1);
    assert!(cases[3].1 .0 == 0 && cases[3].1 .1 > 1000, "seam shift must corrupt >1000 samples: {:?}", cases[3].1);
    assert_eq!(cases[4].1, (0, 1));
}
