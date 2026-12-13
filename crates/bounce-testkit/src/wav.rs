// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Independent RIFF/WAVE writer for fixtures (WAVE_FORMAT_EXTENSIBLE for >2 ch or >16-bit).
//! Deliberately does not use BOUNCE's codec path, so fixture truth is independent of the code under test.

use std::io::Write;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum WavSample {
    Int(u32),
    F32,
    F64,
}

/// Streams a long 16/24-bit PCM WAV by repeating `block` `repeats` times (gain varies per repeat so the
/// content is not periodic at the file level). Never holds more than one block in memory.
pub fn write_wav_repeat(path: &Path, sr: u32, block: &[Vec<f64>], repeats: usize, bits: u32) -> u64 {
    assert!(bits == 16 || bits == 24);
    let ch = block.len();
    let frames = block[0].len();
    let bps = (bits / 8) as usize;
    let data_len = (frames * repeats * ch * bps) as u64;
    assert!(data_len < u32::MAX as u64 - 64, "use RF64 for >4 GB fixtures");
    let mut f = std::io::BufWriter::with_capacity(1 << 20, std::fs::File::create(path).expect("create"));
    let ext = bits > 16 || ch > 2;
    let fmt_len: u32 = if ext { 40 } else { 16 };
    f.write_all(b"RIFF").unwrap();
    f.write_all(&((4 + 8 + fmt_len as u64 + 8 + data_len) as u32).to_le_bytes()).unwrap();
    f.write_all(b"WAVEfmt ").unwrap();
    f.write_all(&fmt_len.to_le_bytes()).unwrap();
    f.write_all(&(if ext { 0xFFFEu16 } else { 1 }).to_le_bytes()).unwrap();
    f.write_all(&(ch as u16).to_le_bytes()).unwrap();
    f.write_all(&sr.to_le_bytes()).unwrap();
    f.write_all(&(sr * (ch * bps) as u32).to_le_bytes()).unwrap();
    f.write_all(&((ch * bps) as u16).to_le_bytes()).unwrap();
    f.write_all(&(bits as u16).to_le_bytes()).unwrap();
    if ext {
        f.write_all(&22u16.to_le_bytes()).unwrap();
        f.write_all(&(bits as u16).to_le_bytes()).unwrap();
        f.write_all(&(if ch == 2 { 3u32 } else { (1u32 << ch) - 1 }).to_le_bytes()).unwrap();
        f.write_all(&[1, 0, 0, 0, 0, 0, 0x10, 0, 0x80, 0, 0, 0xAA, 0, 0x38, 0x9B, 0x71]).unwrap();
    }
    f.write_all(b"data").unwrap();
    f.write_all(&(data_len as u32).to_le_bytes()).unwrap();
    let s = (1i64 << (bits - 1)) as f64;
    let mut buf = Vec::with_capacity(frames * ch * bps);
    for r in 0..repeats {
        let g = 0.55 + 0.45 * ((r * 7919) % 101) as f64 / 100.0;
        buf.clear();
        for i in 0..frames {
            for p in block {
                let v = (p[i] * g * s).round().clamp(-s, s - 1.0) as i64;
                buf.extend_from_slice(&v.to_le_bytes()[..bps]);
            }
        }
        f.write_all(&buf).unwrap();
    }
    f.flush().unwrap();
    (frames * repeats) as u64
}

pub fn write_wav(path: &Path, sr: u32, planes: &[Vec<f64>], fmt: WavSample) {
    let ch = planes.len();
    let frames = planes[0].len();
    let (bits, float) = match fmt {
        WavSample::Int(b) => (b, false),
        WavSample::F32 => (32, true),
        WavSample::F64 => (64, true),
    };
    let bps = (bits / 8) as usize;
    let mut data = Vec::with_capacity(frames * ch * bps);
    for i in 0..frames {
        for p in planes {
            let x = p[i];
            match fmt {
                WavSample::Int(b) => {
                    let s = (1i64 << (b - 1)) as f64;
                    let v = (x * s).round().clamp(-s, s - 1.0) as i64;
                    let bytes = v.to_le_bytes();
                    if b == 8 {
                        data.push((v + 128) as u8);
                    } else {
                        data.extend_from_slice(&bytes[..bps]);
                    }
                }
                WavSample::F32 => data.extend_from_slice(&(x as f32).to_le_bytes()),
                WavSample::F64 => data.extend_from_slice(&x.to_le_bytes()),
            }
        }
    }
    let extensible = ch > 2 || bits > 16;
    let mut fmt_chunk = Vec::new();
    let tag: u16 = if extensible { 0xFFFE } else if float { 3 } else { 1 };
    fmt_chunk.extend_from_slice(&tag.to_le_bytes());
    fmt_chunk.extend_from_slice(&(ch as u16).to_le_bytes());
    fmt_chunk.extend_from_slice(&sr.to_le_bytes());
    fmt_chunk.extend_from_slice(&(sr * (ch * bps) as u32).to_le_bytes());
    fmt_chunk.extend_from_slice(&((ch * bps) as u16).to_le_bytes());
    fmt_chunk.extend_from_slice(&(bits as u16).to_le_bytes());
    if extensible {
        fmt_chunk.extend_from_slice(&22u16.to_le_bytes());
        fmt_chunk.extend_from_slice(&(bits as u16).to_le_bytes());
        let mask: u32 = match ch {
            1 => 0x4,
            2 => 0x3,
            6 => 0x3F,
            8 => 0x63F,
            _ => (1u32 << ch) - 1,
        };
        fmt_chunk.extend_from_slice(&mask.to_le_bytes());
        // KSDATAFORMAT_SUBTYPE_PCM / IEEE_FLOAT GUID
        let sub: u16 = if float { 3 } else { 1 };
        fmt_chunk.extend_from_slice(&sub.to_le_bytes());
        fmt_chunk.extend_from_slice(&[0x00, 0x00, 0x00, 0x00, 0x10, 0x00, 0x80, 0x00, 0x00, 0xAA, 0x00, 0x38, 0x9B, 0x71]);
    }
    let mut f = std::io::BufWriter::new(std::fs::File::create(path).unwrap_or_else(|e| panic!("create {}: {e}", path.display())));
    let riff_len = 4 + (8 + fmt_chunk.len()) + (8 + data.len() + data.len() % 2);
    f.write_all(b"RIFF").unwrap();
    f.write_all(&(riff_len as u32).to_le_bytes()).unwrap();
    f.write_all(b"WAVE").unwrap();
    f.write_all(b"fmt ").unwrap();
    f.write_all(&(fmt_chunk.len() as u32).to_le_bytes()).unwrap();
    f.write_all(&fmt_chunk).unwrap();
    f.write_all(b"data").unwrap();
    f.write_all(&(data.len() as u32).to_le_bytes()).unwrap();
    f.write_all(&data).unwrap();
    if data.len() % 2 == 1 {
        f.write_all(&[0]).unwrap();
    }
    f.flush().unwrap();
}
