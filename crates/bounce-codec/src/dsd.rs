// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! BOUNCE's own DSD decoder: DSF and uncompressed DSDIFF (DFF) parsing plus a multistage decimator.
//!
//!   1-bit @ R  --[/8 byte-LUT FIR, 128 taps]-->  R/8  --[/2 FIR, 33 taps]* -->  176.4/192 kHz
//!              --[/2 FIR, 255 taps, flat to ~22 kHz, ~130 dB from ~28 kHz]-->  88.2/96 kHz PCM (f64)
//!
//! The final stage removes the sigma-delta modulator's ultrasonic noise hump rather than passing it
//! on. Bits map to +/-1.0 (0 dB = full modulation; a SACD-level 50% modulation tone reads -6 dBFS).
//! Latency is compensated and the tail flushed with DSD silence, so output length is exactly
//! samples / decimation. All Kaiser-windowed sinc designs are computed at open time.

use std::collections::VecDeque;
use std::fs::File;
use std::io::{self, BufReader, Read, Seek, SeekFrom};
use std::path::Path;

fn bessel_i0(x: f64) -> f64 {
    let (mut sum, mut term, q) = (1.0, 1.0, x * x / 4.0);
    for k in 1..80 {
        term *= q / (k as f64 * k as f64);
        sum += term;
        if term < 1e-18 * sum {
            break;
        }
    }
    sum
}

/// Kaiser-windowed sinc low-pass, unity DC gain.
fn design(fs: f64, fc: f64, taps: usize, beta: f64) -> Vec<f64> {
    let c = (taps - 1) as f64 / 2.0;
    let i0b = bessel_i0(beta);
    let w = 2.0 * fc / fs;
    let mut h: Vec<f64> = (0..taps)
        .map(|k| {
            let t = k as f64 - c;
            let sinc = if t.abs() < 1e-12 { w } else { (std::f64::consts::PI * w * t).sin() / (std::f64::consts::PI * t) };
            let r = 2.0 * t / (taps - 1) as f64;
            sinc * bessel_i0(beta * (1.0 - r * r).max(0.0).sqrt()) / i0b
        })
        .collect();
    let s: f64 = h.iter().sum();
    h.iter_mut().for_each(|v| *v /= s);
    h
}

/// Stage 1: one output per input byte (8 DSD samples, LSB-first = earliest sample).
struct ByteFir {
    luts: Vec<[f64; 256]>,
    ring: Vec<u8>,
    pos: usize,
}

impl ByteFir {
    fn new(h: &[f64]) -> Self {
        let k = h.len() / 8;
        let luts = (0..k)
            .map(|q| {
                let mut t = [0.0; 256];
                for (b, slot) in t.iter_mut().enumerate() {
                    // byte m-q covers samples t-8q-7 .. t-8q; tap 8q+r multiplies sample (7-r) of that byte
                    *slot = (0..8).map(|r| h[8 * q + r] * if (b >> (7 - r)) & 1 == 1 { 1.0 } else { -1.0 }).sum();
                }
                t
            })
            .collect();
        Self { luts, ring: vec![0x69; k], pos: 0 }
    }
    #[inline]
    fn push(&mut self, b: u8) -> f64 {
        let k = self.ring.len();
        self.ring[self.pos] = b;
        let mut acc = 0.0;
        for q in 0..k {
            acc += self.luts[q][self.ring[(self.pos + k - q) % k] as usize];
        }
        self.pos = (self.pos + 1) % k;
        acc
    }
}

/// Decimate-by-2 FIR.
struct Fir2 {
    h: Vec<f64>,
    hist: Vec<f64>,
    pos: usize,
    odd: bool,
}

impl Fir2 {
    fn new(h: Vec<f64>) -> Self {
        let n = h.len();
        Self { h, hist: vec![0.0; 2 * n], pos: 0, odd: false }
    }
    #[inline]
    fn push(&mut self, x: f64) -> Option<f64> {
        let n = self.h.len();
        self.hist[self.pos] = x;
        self.hist[self.pos + n] = x;
        self.pos = (self.pos + 1) % n;
        self.odd = !self.odd;
        if self.odd {
            return None;
        }
        let win = &self.hist[self.pos..self.pos + n]; // oldest..newest
        Some(self.h.iter().rev().zip(win).map(|(a, b)| a * b).sum())
    }
}

struct Chain {
    s1: ByteFir,
    halves: Vec<Fir2>,
}

impl Chain {
    fn push_byte(&mut self, b: u8, out: &mut VecDeque<f64>) {
        let mut v = Some(self.s1.push(b));
        for st in self.halves.iter_mut() {
            v = match v {
                Some(x) => st.push(x),
                None => None,
            };
        }
        if let Some(y) = v {
            out.push_back(y);
        }
    }
}

enum Layout {
    Dsf { block: usize, lsb_first: bool },
    Dff,
}

pub(crate) struct DsdState {
    r: BufReader<File>,
    layout: Layout,
    pub ch: usize,
    pub dsd_rate: u32,
    pub out_rate: u32,
    pub samples: u64,
    bytes_left: u64,
    chains: Vec<Chain>,
    fifo: Vec<VecDeque<f64>>,
    skip: Vec<usize>,
    expected: u64,
    delivered: u64,
    raw: Vec<u8>,
    blocks_done: u64,
    pub format: &'static str,
}

fn bad(m: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, m.to_string())
}

fn rd<const N: usize>(r: &mut impl Read) -> io::Result<[u8; N]> {
    let mut b = [0u8; N];
    r.read_exact(&mut b)?;
    Ok(b)
}

pub(crate) fn sniff(path: &Path) -> bool {
    let mut m = [0u8; 4];
    File::open(path).and_then(|mut f| f.read_exact(&mut m)).is_ok() && (&m == b"DSD " || &m == b"FRM8")
}

impl DsdState {
    pub(crate) fn open(path: &Path) -> io::Result<Self> {
        let mut r = BufReader::with_capacity(1 << 16, File::open(path)?);
        let magic: [u8; 4] = rd(&mut r)?;
        let (layout, ch, rate, samples, bytes, format) = if &magic == b"DSD " {
            let _sz = u64::from_le_bytes(rd(&mut r)?);
            let _total = u64::from_le_bytes(rd(&mut r)?);
            let _meta = u64::from_le_bytes(rd(&mut r)?);
            if &rd::<4>(&mut r)? != b"fmt " {
                return Err(bad("DSF: missing fmt chunk"));
            }
            let fmt_size = u64::from_le_bytes(rd(&mut r)?);
            let _ver = u32::from_le_bytes(rd(&mut r)?);
            let fmt_id = u32::from_le_bytes(rd(&mut r)?);
            let _ct = u32::from_le_bytes(rd(&mut r)?);
            let ch = u32::from_le_bytes(rd(&mut r)?) as usize;
            let rate = u32::from_le_bytes(rd(&mut r)?);
            let bits = u32::from_le_bytes(rd(&mut r)?);
            let samples = u64::from_le_bytes(rd(&mut r)?);
            let block = u32::from_le_bytes(rd(&mut r)?) as usize;
            r.seek(SeekFrom::Current(fmt_size as i64 - 48))?;
            if fmt_id != 0 {
                return Err(bad("DSF: only raw DSD is supported"));
            }
            if &rd::<4>(&mut r)? != b"data" {
                return Err(bad("DSF: missing data chunk"));
            }
            let dsz = u64::from_le_bytes(rd(&mut r)?);
            (Layout::Dsf { block, lsb_first: bits == 1 }, ch, rate, samples, dsz - 12, "dsf")
        } else {
            let _frm = u64::from_be_bytes(rd(&mut r)?);
            if &rd::<4>(&mut r)? != b"DSD " {
                return Err(bad("DFF: not a DSD form"));
            }
            let (mut ch, mut rate, mut data) = (0usize, 0u32, None);
            loop {
                let id: [u8; 4] = match rd(&mut r) {
                    Ok(v) => v,
                    Err(_) => break,
                };
                let size = u64::from_be_bytes(rd(&mut r)?);
                match &id {
                    b"PROP" => {
                        let end = r.stream_position()? + size;
                        let _snd: [u8; 4] = rd(&mut r)?;
                        while r.stream_position()? + 12 <= end {
                            let sid: [u8; 4] = rd(&mut r)?;
                            let ssz = u64::from_be_bytes(rd(&mut r)?);
                            let start = r.stream_position()?;
                            match &sid {
                                b"FS  " => rate = u32::from_be_bytes(rd(&mut r)?),
                                b"CHNL" => ch = u16::from_be_bytes(rd(&mut r)?) as usize,
                                b"CMPR" => {
                                    if &rd::<4>(&mut r)? != b"DSD " {
                                        return Err(bad("DFF: DST-compressed DSDIFF is not supported"));
                                    }
                                }
                                _ => {}
                            }
                            r.seek(SeekFrom::Start(start + ssz + (ssz & 1)))?;
                        }
                        r.seek(SeekFrom::Start(end + (size & 1)))?;
                    }
                    b"DSD " => {
                        data = Some(size);
                        break;
                    }
                    b"DST " => return Err(bad("DFF: DST-compressed DSDIFF is not supported")),
                    _ => {
                        r.seek(SeekFrom::Current((size + (size & 1)) as i64))?;
                    }
                }
            }
            let bytes = data.ok_or_else(|| bad("DFF: no DSD sound data"))?;
            if ch == 0 || rate == 0 {
                return Err(bad("DFF: missing FS/CHNL properties"));
            }
            (Layout::Dff, ch, rate, bytes * 8 / ch as u64, bytes, "dff")
        };
        if ch == 0 || !(rate % 44100 == 0 || rate % 48000 == 0) || rate < 2_822_400 {
            return Err(bad("DSD: unsupported channel count or rate"));
        }
        let base = if rate % 44100 == 0 { 44100u32 } else { 48000 };
        let out_rate = base * 2;
        let mid = base * 4;
        let r1 = rate / 8;
        // stage 1: /8, 128 taps; fc = R/16 (passband far beyond audio, stopband protects every alias of 0-30 kHz)
        let h1 = design(rate as f64, rate as f64 / 16.0, 128, 13.0);
        let mut plan: Vec<Vec<f64>> = Vec::new();
        let mut rr = r1;
        while rr > mid {
            plan.push(design(rr as f64, rr as f64 / 4.0, 33, 13.0));
            rr /= 2;
        }
        let fc_final = 25500.0 * base as f64 / 44100.0;
        plan.push(design(mid as f64, fc_final, 255, 13.0));
        // total group delay in output samples
        let mut delay = (128.0 - 1.0) / 2.0 / (rate / out_rate) as f64;
        let mut rr = r1 as f64;
        for h in &plan {
            delay += (h.len() as f64 - 1.0) / 2.0 / (rr / out_rate as f64);
            rr /= 2.0;
        }
        let skip = delay.round() as usize;
        let chains = (0..ch)
            .map(|_| Chain { s1: ByteFir::new(&h1), halves: plan.iter().map(|h| Fir2::new(h.clone())).collect() })
            .collect();
        let expected = samples / (rate / out_rate) as u64;
        Ok(Self {
            r,
            layout,
            ch,
            dsd_rate: rate,
            out_rate,
            samples,
            bytes_left: bytes,
            chains,
            fifo: vec![VecDeque::new(); ch],
            skip: vec![skip; ch],
            expected,
            delivered: 0,
            raw: Vec::new(),
            blocks_done: 0,
            format,
        })
    }

    pub(crate) fn total_frames(&self) -> u64 {
        self.expected
    }

    fn feed(&mut self, c: usize, b: u8) {
        let before = self.fifo[c].len();
        self.chains[c].push_byte(b, &mut self.fifo[c]);
        if self.fifo[c].len() > before && self.skip[c] > 0 {
            self.fifo[c].pop_back();
            self.skip[c] -= 1;
        }
    }

    /// Pulls more PCM into the FIFOs; returns false once input (and flush) is exhausted.
    fn pump(&mut self) -> io::Result<bool> {
        let ch = self.ch;
        let valid_per_ch = self.samples.div_ceil(8);
        match self.layout {
            Layout::Dsf { block, lsb_first } => {
                if self.bytes_left >= (block * ch) as u64 {
                    self.raw.resize(block * ch, 0);
                    self.r.read_exact(&mut self.raw)?;
                    self.bytes_left -= (block * ch) as u64;
                    let done_per_ch = self.blocks_done * block as u64;
                    for c in 0..ch {
                        for i in 0..block {
                            if done_per_ch + (i as u64) >= valid_per_ch {
                                break;
                            }
                            let b = self.raw[c * block + i];
                            self.feed(c, if lsb_first { b } else { b.reverse_bits() });
                        }
                    }
                    self.blocks_done += 1;
                    return Ok(true);
                }
            }
            Layout::Dff => {
                if self.bytes_left >= ch as u64 {
                    let frames = ((self.bytes_left / ch as u64).min(4096)) as usize;
                    self.raw.resize(frames * ch, 0);
                    self.r.read_exact(&mut self.raw)?;
                    self.bytes_left -= (frames * ch) as u64;
                    for i in 0..frames {
                        for c in 0..ch {
                            let b = self.raw[i * ch + c].reverse_bits();
                            self.feed(c, b);
                        }
                    }
                    return Ok(true);
                }
            }
        }
        // flush: DSD silence until every channel holds the remaining expected frames
        let need = (self.expected - self.delivered) as usize;
        if self.fifo.iter().all(|f| f.len() >= need) {
            return Ok(false);
        }
        for c in 0..ch {
            for _ in 0..64 {
                self.feed(c, 0x69);
            }
        }
        Ok(true)
    }

    pub(crate) fn read(&mut self, planes: &mut [Vec<f64>], max: usize) -> io::Result<usize> {
        let remaining = (self.expected - self.delivered) as usize;
        let want = max.min(remaining);
        while self.fifo.iter().any(|f| f.len() < want) {
            if !self.pump()? {
                break;
            }
        }
        let n = self.fifo.iter().map(|f| f.len()).min().unwrap_or(0).min(want);
        for (c, p) in planes.iter_mut().enumerate().take(self.ch) {
            for (i, v) in self.fifo[c].drain(..n).enumerate() {
                p[i] = v;
            }
        }
        self.delivered += n as u64;
        Ok(n)
    }
}
