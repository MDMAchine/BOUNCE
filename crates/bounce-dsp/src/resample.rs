// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Streaming sample-rate conversion on libsoxr (LGPL-2.1+, dynamically linked soxr.dll).
//! 32-bit-precision recipe, planar f64 in/out, linear / intermediate / minimum phase.
//! The total output length is exactly round(input_frames * out_rate / in_rate).

use std::ffi::{c_char, c_int, c_uint, c_ulong, c_void, CStr};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Phase {
    #[default]
    Linear,
    Intermediate,
    Minimum,
}

impl Phase {
    pub fn parse(s: &str) -> Option<Phase> {
        Some(match s.to_ascii_lowercase().as_str() {
            "linear" | "lin" => Phase::Linear,
            "intermediate" | "int" => Phase::Intermediate,
            "minimum" | "min" => Phase::Minimum,
            _ => return None,
        })
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
struct IoSpec {
    itype: c_int,
    otype: c_int,
    scale: f64,
    e: *mut c_void,
    flags: c_ulong,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct QualitySpec {
    precision: f64,
    phase_response: f64,
    passband_end: f64,
    stopband_begin: f64,
    e: *mut c_void,
    flags: c_ulong,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct RuntimeSpec {
    log2_min_dft_size: c_uint,
    log2_large_dft_size: c_uint,
    coef_size_kbytes: c_uint,
    num_threads: c_uint,
    e: *mut c_void,
    flags: c_ulong,
}

const SOXR_FLOAT64_S: c_int = 5;
/// Largest frame count passed to one soxr_process call.
const MAX_CALL_FRAMES: usize = c_int::MAX as usize;
const SOXR_32_BITQ: c_ulong = 7;
const SOXR_LINEAR_PHASE: c_ulong = 0x00;
const SOXR_INTERMEDIATE_PHASE: c_ulong = 0x10;
const SOXR_MINIMUM_PHASE: c_ulong = 0x30;

extern "C" {
    fn soxr_create(
        input_rate: f64,
        output_rate: f64,
        num_channels: c_uint,
        err: *mut *const c_char,
        io: *const IoSpec,
        q: *const QualitySpec,
        rt: *const RuntimeSpec,
    ) -> *mut c_void;
    fn soxr_process(
        h: *mut c_void,
        input: *const c_void,
        ilen: usize,
        idone: *mut usize,
        output: *const c_void,
        olen: usize,
        odone: *mut usize,
    ) -> *const c_char;
    fn soxr_delete(h: *mut c_void);
    fn soxr_io_spec(itype: c_int, otype: c_int) -> IoSpec;
    fn soxr_quality_spec(recipe: c_ulong, flags: c_ulong) -> QualitySpec;
    fn soxr_runtime_spec(num_threads: c_uint) -> RuntimeSpec;
}

fn soxr_err(e: *const c_char) -> Option<String> {
    if e.is_null() {
        None
    } else {
        Some(unsafe { CStr::from_ptr(e) }.to_string_lossy().into_owned())
    }
}

pub struct Resampler {
    h: *mut c_void,
    channels: usize,
    in_rate: u32,
    out_rate: u32,
    in_total: u64,
    out_total: u64,
    in_ptrs: Vec<*const f64>,
    out_ptrs: Vec<*mut f64>,
}

unsafe impl Send for Resampler {}

impl Resampler {
    pub fn new(in_rate: u32, out_rate: u32, channels: usize, phase: Phase) -> Result<Self, String> {
        let flags = match phase {
            Phase::Linear => SOXR_LINEAR_PHASE,
            Phase::Intermediate => SOXR_INTERMEDIATE_PHASE,
            Phase::Minimum => SOXR_MINIMUM_PHASE,
        };
        let io = unsafe { soxr_io_spec(SOXR_FLOAT64_S, SOXR_FLOAT64_S) };
        let q = unsafe { soxr_quality_spec(SOXR_32_BITQ, flags) };
        let rt = unsafe { soxr_runtime_spec(1) };
        let mut err: *const c_char = std::ptr::null();
        let h = unsafe { soxr_create(in_rate as f64, out_rate as f64, channels as c_uint, &mut err, &io, &q, &rt) };
        if let Some(e) = soxr_err(err) {
            return Err(format!("soxr_create: {e}"));
        }
        if h.is_null() {
            return Err("soxr_create returned null".into());
        }
        Ok(Self { h, channels, in_rate, out_rate, in_total: 0, out_total: 0, in_ptrs: Vec::new(), out_ptrs: Vec::new() })
    }

    fn expected_total(&self) -> u64 {
        ((self.in_total as u128 * self.out_rate as u128 + self.in_rate as u128 / 2) / self.in_rate as u128) as u64
    }

    fn ensure_out(&mut self, out: &mut Vec<Vec<f64>>, cap: usize) {
        out.resize(self.channels, Vec::new());
        for o in out.iter_mut() {
            if o.len() < cap {
                o.resize(cap, 0.0);
            }
        }
        self.out_ptrs.clear();
        self.out_ptrs.extend(out.iter_mut().map(|o| o.as_mut_ptr()));
    }

    /// Converts `frames` frames from `input` (one slice per channel). Output goes to `out[ch][..n]`;
    /// returns n. `out` is resized as needed and reused across calls.
    pub fn process(&mut self, input: &[&[f64]], frames: usize, out: &mut Vec<Vec<f64>>) -> Result<usize, String> {
        assert_eq!(input.len(), self.channels);
        let mut cap = (frames as u128 * self.out_rate as u128 / self.in_rate as u128) as usize + 4096;
        self.ensure_out(out, cap);
        self.in_ptrs.clear();
        self.in_ptrs.extend(input.iter().map(|s| s.as_ptr()));
        let mut produced = 0usize;
        let mut consumed = 0usize;
        loop {
            if cap - produced < 1024 {
                cap *= 2;
                self.ensure_out(out, cap);
            }
            let mut idone = 0usize;
            let mut odone = 0usize;
            let room = (cap - produced).min(MAX_CALL_FRAMES);
            // feed at most c_int::MAX frames per soxr call (safe chunking for huge buffers)
            let ilen = (frames - consumed).min(MAX_CALL_FRAMES);
            let ins: Vec<*const f64> = self.in_ptrs.iter().map(|p| unsafe { p.add(consumed) }).collect();
            let outs: Vec<*mut f64> = self.out_ptrs.iter().map(|p| unsafe { p.add(produced) }).collect();
            let e = unsafe {
                soxr_process(self.h, ins.as_ptr() as *const c_void, ilen, &mut idone, outs.as_ptr() as *const c_void, room, &mut odone)
            };
            if let Some(e) = soxr_err(e) {
                return Err(format!("soxr_process: {e}"));
            }
            consumed += idone;
            produced += odone;
            // done once all input is taken and soxr did not fill the space it was given
            if consumed >= frames && odone < room {
                break;
            }
            if idone == 0 && odone == 0 {
                break;
            }
        }
        self.in_total += consumed as u64;
        // Emit every frame soxr produced. Clamping here to the running round(in * ratio) budget
        // dropped samples mid-stream (phase click, RC-INF-05); the exact-length trim/pad happens
        // once, in flush().
        self.out_total += produced as u64;
        Ok(produced)
    }

    /// Drains the filter tail and applies the one exact-length trim/pad: total output across
    /// process()+flush() == round(in * out_rate / in_rate). (If process() ever ran past that total,
    /// those frames are already emitted and flush() returns 0.)
    pub fn flush(&mut self, out: &mut Vec<Vec<f64>>) -> Result<usize, String> {
        let want = self.expected_total().saturating_sub(self.out_total) as usize;
        self.ensure_out(out, want + 1024);
        let mut produced = 0usize;
        loop {
            let mut odone = 0usize;
            let outs: Vec<*mut f64> = self.out_ptrs.iter().map(|p| unsafe { p.add(produced) }).collect();
            let room = want + 1024 - produced;
            let e = unsafe { soxr_process(self.h, std::ptr::null(), 0, std::ptr::null_mut(), outs.as_ptr() as *const c_void, room, &mut odone) };
            if let Some(e) = soxr_err(e) {
                return Err(format!("soxr flush: {e}"));
            }
            produced += odone;
            if odone == 0 || produced >= want {
                break;
            }
        }
        if produced < want {
            // soxr ended short of the exact length (rounding): pad the last few samples with silence.
            for o in out.iter_mut() {
                o[produced..want].iter_mut().for_each(|v| *v = 0.0);
            }
        }
        self.out_total += want as u64;
        Ok(want)
    }
}

impl Drop for Resampler {
    fn drop(&mut self) {
        unsafe { soxr_delete(self.h) };
    }
}
