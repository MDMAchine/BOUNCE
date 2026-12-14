// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Safe Rust wrapper over BOUNCE's C shim (`shim/bounce_av.c`), which owns every libav* struct.
//! Audio crosses the boundary as planar `f64` (one buffer per channel), converted exactly.

use std::ffi::{c_char, c_int, CStr, CString};
use std::fmt;
use std::path::Path;

mod dsd;

mod ffi {
    use std::ffi::{c_char, c_int, c_uint};

    #[repr(C)]
    pub struct BavDecoder {
        _p: [u8; 0],
    }
    #[repr(C)]
    pub struct BavEncoder {
        _p: [u8; 0],
    }

    #[repr(C)]
    pub struct BavStreamInfo {
        pub sample_rate: i32,
        pub channels: i32,
        pub channel_mask: u64,
        pub total_frames_est: i64,
        pub bits_per_raw: i32,
        pub sample_kind: i32,
        pub is_lossless: i32,
        pub is_lossy: i32,
        pub stream_index: i32,
        pub audio_stream_count: i32,
        pub bit_rate: i64,
        pub codec_name: [c_char; 64],
        pub format_name: [c_char; 64],
    }

    #[repr(C)]
    pub struct BavStreamEntry {
        pub stream_index: i32,
        pub is_audio: i32,
        pub sample_rate: i32,
        pub channels: i32,
        pub bit_rate: i64,
        pub codec_name: [c_char; 64],
        pub language: [c_char; 16],
        pub title: [c_char; 128],
    }

    #[repr(C)]
    pub struct BavEncParams {
        pub path: *const c_char,
        pub format: *const c_char,
        pub codec: *const c_char,
        pub sample_rate: i32,
        pub channels: i32,
        pub channel_mask: u64,
        pub sample_kind: i32,
        pub bits: i32,
        pub bit_rate: i64,
        pub vbr_quality: f64,
        pub compression_level: i32,
        pub codec_opts: *const c_char,
        pub format_opts: *const c_char,
        pub metadata: *const c_char,
    }

    #[repr(C)]
    pub struct BavEncInfo {
        pub frame_size: i32,
        pub initial_padding: i32,
        pub sample_fmt_bits: i32,
        pub sample_fmt_float: i32,
        pub sample_fmt_name: [c_char; 16],
    }

    extern "C" {
        pub fn bav_dec_open(path: *const c_char, ord: c_int, out: *mut *mut BavDecoder, err: *mut c_char, errlen: c_int) -> c_int;
        pub fn bav_dec_info(d: *const BavDecoder, info: *mut BavStreamInfo) -> c_int;
        pub fn bav_dec_read(d: *mut BavDecoder, planes: *mut *mut f64, max_frames: c_int) -> c_int;
        pub fn bav_dec_decode_errors(d: *const BavDecoder) -> i64;
        pub fn bav_dec_close(d: *mut BavDecoder);

        pub fn bav_probe_streams(path: *const c_char, entries: *mut BavStreamEntry, max: c_int, err: *mut c_char, errlen: c_int) -> c_int;

        pub fn bav_enc_open(p: *const BavEncParams, out: *mut *mut BavEncoder, err: *mut c_char, errlen: c_int) -> c_int;
        pub fn bav_enc_info(e: *const BavEncoder, info: *mut BavEncInfo) -> c_int;
        pub fn bav_enc_write(e: *mut BavEncoder, planes: *const *const f64, frames: c_int) -> c_int;
        pub fn bav_enc_finish(e: *mut BavEncoder, err: *mut c_char, errlen: c_int) -> c_int;
        pub fn bav_enc_frames_in(e: *const BavEncoder) -> i64;
        pub fn bav_enc_free(e: *mut BavEncoder);

        pub fn bav_remux_stream(inp: *const c_char, stream_index: c_int, out: *const c_char, format: *const c_char, err: *mut c_char, errlen: c_int) -> i64;

        pub fn bav_license(lib: c_int) -> *const c_char;
        pub fn bav_configuration() -> *const c_char;
        pub fn bav_version(lib: c_int) -> c_uint;
        pub fn bav_has_encoder(name: *const c_char) -> c_int;
        pub fn bav_strerror(code: c_int, buf: *mut c_char, buflen: c_int);
    }
}

/// Error from the FFmpeg boundary: libav error code plus a human message.
#[derive(Debug, Clone)]
pub struct CodecError {
    pub code: i32,
    pub msg: String,
}

impl fmt::Display for CodecError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} (libav {})", self.msg, self.code)
    }
}
impl std::error::Error for CodecError {}

pub type Result<T> = std::result::Result<T, CodecError>;

fn err_from(code: c_int, buf: &[c_char]) -> CodecError {
    let mut msg = cstr_field(buf);
    if msg.is_empty() {
        let mut b = [0 as c_char; 128];
        unsafe { ffi::bav_strerror(code, b.as_mut_ptr(), b.len() as c_int) };
        msg = cstr_field(&b);
    }
    CodecError { code, msg }
}

fn cstr_field(buf: &[c_char]) -> String {
    let bytes: Vec<u8> = buf.iter().take_while(|&&c| c != 0).map(|&c| c as u8).collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

fn path_cstring(p: &Path) -> Result<CString> {
    let s = p.to_str().ok_or_else(|| CodecError { code: -22, msg: format!("path is not valid UTF-8: {}", p.display()) })?;
    CString::new(s).map_err(|_| CodecError { code: -22, msg: "path contains NUL".into() })
}

fn cstring(s: &str) -> CString {
    CString::new(s.replace('\0', "")).unwrap()
}

/// Escapes a value for av_dict_parse_string (":" and "=" separators, backslash escapes).
fn esc(v: &str) -> String {
    let mut o = String::with_capacity(v.len());
    for ch in v.chars() {
        if matches!(ch, ':' | '=' | '\\' | '\'') {
            o.push('\\');
        }
        o.push(ch);
    }
    o
}

fn join_opts(opts: &[(String, String)]) -> Option<CString> {
    if opts.is_empty() {
        return None;
    }
    let s = opts.iter().map(|(k, v)| format!("{}={}", esc(k), esc(v))).collect::<Vec<_>>().join(":");
    Some(cstring(&s))
}

/// Planar audio buffer: `planes[ch][0..frames]`.
#[derive(Debug, Clone, Default)]
pub struct AudioBuf {
    pub planes: Vec<Vec<f64>>,
    pub frames: usize,
}

impl AudioBuf {
    pub fn new(channels: usize, capacity: usize) -> Self {
        Self { planes: vec![vec![0.0; capacity]; channels], frames: 0 }
    }
    pub fn channels(&self) -> usize {
        self.planes.len()
    }
    pub fn capacity(&self) -> usize {
        self.planes.first().map_or(0, |p| p.len())
    }
    pub fn plane(&self, ch: usize) -> &[f64] {
        &self.planes[ch][..self.frames]
    }
    pub fn plane_mut(&mut self, ch: usize) -> &mut [f64] {
        let n = self.frames;
        &mut self.planes[ch][..n]
    }
    pub fn ensure(&mut self, channels: usize, capacity: usize) {
        if self.planes.len() != channels {
            self.planes = vec![vec![0.0; capacity]; channels];
        }
        for p in &mut self.planes {
            if p.len() < capacity {
                p.resize(capacity, 0.0);
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SampleKind {
    Int,
    F32,
    F64,
}

#[derive(Debug, Clone)]
pub struct StreamInfo {
    pub sample_rate: u32,
    pub channels: u16,
    pub channel_mask: u64,
    pub total_frames: Option<u64>,
    /// Bits of real precision reported by the codec (0 = unknown).
    pub bits_per_raw: u32,
    pub sample_kind: SampleKind,
    pub is_lossless: bool,
    pub is_lossy: bool,
    pub stream_index: u32,
    pub audio_stream_count: u32,
    pub bit_rate: u64,
    pub codec: String,
    pub format: String,
}

/// Streaming decoder for one audio stream. Monkey's Audio files use the SDK's reference decoder;
/// everything else uses BOUNCE's LGPL FFmpeg build.
pub struct Decoder {
    inner: Inner,
    info: StreamInfo,
    /// Stop after this many frames (container-declared gapless length, e.g. an MP4 edit list).
    limit: Option<u64>,
    delivered: u64,
}

enum Inner {
    Av { raw: *mut ffi::BavDecoder, ptrs: Vec<*mut f64> },
    Ape { h: *mut std::ffi::c_void, bytes: Vec<u8>, bits: u32, float: bool, signed8: bool, frames_out: u64 },
    Dsd(Box<dsd::DsdState>),
}

// The C decoders are used from one thread at a time; they own no thread-affine state.
unsafe impl Send for Decoder {}

fn is_ape_file(path: &Path) -> bool {
    use std::io::Read;
    let mut magic = [0u8; 4];
    std::fs::File::open(path).and_then(|mut f| f.read_exact(&mut magic)).is_ok() && &magic == b"MAC "
}

impl Decoder {
    /// Opens `path`. `audio_ordinal` = Nth audio stream (0-based); None = FFmpeg's best stream.
    pub fn open(path: &Path, audio_ordinal: Option<usize>) -> Result<Self> {
        if is_ape_file(path) {
            return Self::open_ape(path);
        }
        if dsd::sniff(path) {
            return Self::open_dsd(path);
        }
        Self::open_av(path, audio_ordinal)
    }

    fn open_dsd(path: &Path) -> Result<Self> {
        let s = dsd::DsdState::open(path).map_err(|e| CodecError { code: -22, msg: format!("DSD: {e}") })?;
        let mult = s.dsd_rate / if s.dsd_rate % 44100 == 0 { 44100 } else { 48000 };
        let info = StreamInfo {
            sample_rate: s.out_rate,
            channels: s.ch as u16,
            channel_mask: 0,
            total_frames: Some(s.total_frames()),
            bits_per_raw: 0,
            sample_kind: SampleKind::F64,
            is_lossless: true,
            is_lossy: false,
            stream_index: 0,
            audio_stream_count: 1,
            bit_rate: s.dsd_rate as u64 * s.ch as u64,
            codec: format!("dsd (DSD{mult} -> {} Hz, BOUNCE multistage decimator)", s.out_rate),
            format: s.format.into(),
        };
        Ok(Self { inner: Inner::Dsd(Box::new(s)), info, limit: None, delivered: 0 })
    }

    fn open_ape(path: &Path) -> Result<Self> {
        #[cfg(windows)]
        let wide: Vec<u16> = {
            use std::os::windows::ffi::OsStrExt;
            path.as_os_str().encode_wide().chain(Some(0)).collect()
        };
        #[cfg(not(windows))]
        let wide: Vec<u16> = path.to_string_lossy().encode_utf16().chain(Some(0)).collect();
        let mut err: c_int = 0;
        let mut inf = [0 as c_int; 6];
        let mut blocks: i64 = 0;
        let h = unsafe { ape_ffi::bape_dec_open(wide.as_ptr(), &mut err, inf.as_mut_ptr(), &mut blocks) };
        if h.is_null() {
            return Err(CodecError { code: err, msg: format!("Monkey's Audio decoder could not open the file (error {err})") });
        }
        let flags = inf[3] as u32;
        let float = flags & (1 << 12) != 0;
        let info = StreamInfo {
            sample_rate: inf[0] as u32,
            channels: inf[1] as u16,
            channel_mask: 0,
            total_frames: (blocks >= 0).then_some(blocks as u64),
            bits_per_raw: inf[2] as u32,
            sample_kind: if float { SampleKind::F32 } else { SampleKind::Int },
            is_lossless: true,
            is_lossy: false,
            stream_index: 0,
            audio_stream_count: 1,
            bit_rate: 0,
            codec: format!("ape (Monkey's Audio SDK, file v{:.2})", inf[5] as f64 / 1000.0),
            format: "ape".into(),
        };
        if flags & (1 << 9) != 0 || !matches!(info.bits_per_raw, 8 | 16 | 24 | 32) {
            unsafe { ape_ffi::bape_dec_free(h) };
            return Err(CodecError { code: -22, msg: format!("unsupported APE sample layout ({} bits, flags 0x{flags:x})", info.bits_per_raw) });
        }
        Ok(Self {
            inner: Inner::Ape { h, bytes: Vec::new(), bits: info.bits_per_raw, float, signed8: flags & (1 << 11) != 0, frames_out: 0 },
            info,
            limit: None,
            delivered: 0,
        })
    }

    fn open_av(path: &Path, audio_ordinal: Option<usize>) -> Result<Self> {
        let cpath = path_cstring(path)?;
        let mut raw = std::ptr::null_mut();
        let mut err = [0 as c_char; 512];
        let ord = audio_ordinal.map_or(-1, |o| o as c_int);
        let rc = unsafe { ffi::bav_dec_open(cpath.as_ptr(), ord, &mut raw, err.as_mut_ptr(), err.len() as c_int) };
        if rc < 0 {
            return Err(err_from(rc, &err));
        }
        let mut si: ffi::BavStreamInfo = unsafe { std::mem::zeroed() };
        unsafe { ffi::bav_dec_info(raw, &mut si) };
        let info = StreamInfo {
            sample_rate: si.sample_rate as u32,
            channels: si.channels as u16,
            channel_mask: si.channel_mask,
            total_frames: (si.total_frames_est >= 0).then_some(si.total_frames_est as u64),
            bits_per_raw: si.bits_per_raw.max(0) as u32,
            sample_kind: match si.sample_kind {
                1 => SampleKind::F32,
                2 => SampleKind::F64,
                _ => SampleKind::Int,
            },
            is_lossless: si.is_lossless != 0,
            is_lossy: si.is_lossy != 0,
            stream_index: si.stream_index as u32,
            audio_stream_count: si.audio_stream_count as u32,
            bit_rate: si.bit_rate.max(0) as u64,
            codec: cstr_field(&si.codec_name),
            format: cstr_field(&si.format_name),
        };
        Ok(Self { inner: Inner::Av { raw, ptrs: Vec::new() }, info, limit: None, delivered: 0 })
    }

    pub fn info(&self) -> &StreamInfo {
        &self.info
    }

    /// Caps the stream at `frames` (end-of-stream gapless trim declared by the container, which
    /// FFmpeg's MP4 demuxer does not apply). Also corrects the reported total.
    pub fn set_frame_limit(&mut self, frames: u64) {
        self.limit = Some(frames);
        self.info.total_frames = Some(frames);
    }

    /// Fills `buf` with up to `max` frames (buf is resized as needed). Returns frames read; 0 = EOF.
    pub fn read(&mut self, buf: &mut AudioBuf, max: usize) -> Result<usize> {
        let max = match self.limit {
            Some(l) => (l.saturating_sub(self.delivered)).min(max as u64) as usize,
            None => max,
        };
        if max == 0 {
            buf.frames = 0;
            return Ok(0);
        }
        let n = self.read_inner(buf, max)?;
        self.delivered += n as u64;
        Ok(n)
    }

    fn read_inner(&mut self, buf: &mut AudioBuf, max: usize) -> Result<usize> {
        let ch = self.info.channels as usize;
        buf.ensure(ch, max);
        match &mut self.inner {
            Inner::Av { raw, ptrs } => {
                ptrs.clear();
                ptrs.extend(buf.planes.iter_mut().map(|p| p.as_mut_ptr()));
                let rc = unsafe { ffi::bav_dec_read(*raw, ptrs.as_mut_ptr(), max as c_int) };
                if rc < 0 {
                    return Err(err_from(rc, &[]));
                }
                buf.frames = rc as usize;
            }
            Inner::Ape { h, bytes, bits, float, signed8, frames_out } => {
                let bps = (*bits / 8) as usize;
                bytes.resize(max * ch * bps, 0);
                let rc = unsafe { ape_ffi::bape_dec_read(*h, bytes.as_mut_ptr(), max as c_int) };
                if rc < 0 {
                    return Err(CodecError { code: rc, msg: format!("Monkey's Audio decode error {rc}") });
                }
                let n = rc as usize;
                for i in 0..n {
                    for c in 0..ch {
                        let o = (i * ch + c) * bps;
                        let s = &bytes[o..o + bps];
                        buf.planes[c][i] = match (bps, *float) {
                            (4, true) => f32::from_le_bytes([s[0], s[1], s[2], s[3]]) as f64,
                            (1, _) => {
                                if *signed8 {
                                    s[0] as i8 as f64 / 128.0
                                } else {
                                    (s[0] as f64 - 128.0) / 128.0
                                }
                            }
                            (2, _) => i16::from_le_bytes([s[0], s[1]]) as f64 / 32768.0,
                            (3, _) => (i32::from_le_bytes([0, s[0], s[1], s[2]]) >> 8) as f64 / 8_388_608.0,
                            _ => i32::from_le_bytes([s[0], s[1], s[2], s[3]]) as f64 / 2_147_483_648.0,
                        };
                    }
                }
                *frames_out += n as u64;
                buf.frames = n;
            }
            Inner::Dsd(s) => {
                let n = s.read(&mut buf.planes, max).map_err(|e| CodecError { code: -5, msg: format!("DSD read: {e}") })?;
                buf.frames = n;
            }
        }
        Ok(buf.frames)
    }

    /// Frames delivered to the caller (after any gapless trim).
    pub fn frames_out(&self) -> u64 {
        self.delivered
    }

    pub fn decode_errors(&self) -> u64 {
        match &self.inner {
            Inner::Av { raw, .. } => unsafe { ffi::bav_dec_decode_errors(*raw) as u64 },
            Inner::Ape { .. } | Inner::Dsd(_) => 0,
        }
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        match &self.inner {
            Inner::Av { raw, .. } => unsafe { ffi::bav_dec_close(*raw) },
            Inner::Ape { h, .. } => unsafe { ape_ffi::bape_dec_free(*h) },
            Inner::Dsd(_) => {}
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SampleSpec {
    /// Integer PCM of this many bits (16, 24 or 32).
    Int(u8),
    F32,
    F64,
    /// Lossy encoders: let the encoder pick its native float/int format.
    EncoderChoice,
}

#[derive(Debug, Clone)]
pub struct EncoderParams {
    pub format: String,
    pub codec: String,
    pub sample_rate: u32,
    pub channels: u16,
    pub channel_mask: u64,
    pub sample: SampleSpec,
    pub bit_rate: Option<u64>,
    pub vbr_quality: Option<f64>,
    pub compression_level: Option<i32>,
    pub codec_opts: Vec<(String, String)>,
    pub format_opts: Vec<(String, String)>,
    pub metadata: Vec<(String, String)>,
}

impl EncoderParams {
    pub fn new(format: &str, codec: &str, sample_rate: u32, channels: u16, sample: SampleSpec) -> Self {
        Self {
            format: format.into(),
            codec: codec.into(),
            sample_rate,
            channels,
            channel_mask: 0,
            sample,
            bit_rate: None,
            vbr_quality: None,
            compression_level: None,
            codec_opts: Vec::new(),
            format_opts: Vec::new(),
            metadata: Vec::new(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct EncoderInfo {
    pub frame_size: u32,
    pub initial_padding: u32,
    pub sample_fmt_bits: u32,
    pub sample_fmt_float: bool,
    pub sample_fmt: String,
}

/// Streaming encoder + muxer writing one file.
pub struct Encoder {
    raw: *mut ffi::BavEncoder,
    info: EncoderInfo,
    channels: usize,
    ptrs: Vec<*const f64>,
}

unsafe impl Send for Encoder {}

impl Encoder {
    pub fn open(path: &Path, p: &EncoderParams) -> Result<Self> {
        let cpath = path_cstring(path)?;
        let fmt = cstring(&p.format);
        let codec = cstring(&p.codec);
        let copts = join_opts(&p.codec_opts);
        let fopts = join_opts(&p.format_opts);
        let md = if p.metadata.is_empty() {
            None
        } else {
            Some(cstring(
                &p.metadata.iter().map(|(k, v)| format!("{k}\u{1f}{v}")).collect::<Vec<_>>().join("\u{1e}"),
            ))
        };
        let (kind, bits) = match p.sample {
            SampleSpec::Int(b) => (0, b as i32),
            SampleSpec::F32 => (1, 32),
            SampleSpec::F64 => (2, 64),
            SampleSpec::EncoderChoice => (3, 0),
        };
        let cp = ffi::BavEncParams {
            path: cpath.as_ptr(),
            format: fmt.as_ptr(),
            codec: codec.as_ptr(),
            sample_rate: p.sample_rate as i32,
            channels: p.channels as i32,
            channel_mask: p.channel_mask,
            sample_kind: kind,
            bits,
            bit_rate: p.bit_rate.unwrap_or(0) as i64,
            vbr_quality: p.vbr_quality.unwrap_or(-1.0),
            compression_level: p.compression_level.unwrap_or(-1),
            codec_opts: copts.as_ref().map_or(std::ptr::null(), |c| c.as_ptr()),
            format_opts: fopts.as_ref().map_or(std::ptr::null(), |c| c.as_ptr()),
            metadata: md.as_ref().map_or(std::ptr::null(), |c| c.as_ptr()),
        };
        let mut raw = std::ptr::null_mut();
        let mut err = [0 as c_char; 512];
        let rc = unsafe { ffi::bav_enc_open(&cp, &mut raw, err.as_mut_ptr(), err.len() as c_int) };
        if rc < 0 {
            return Err(err_from(rc, &err));
        }
        let mut ei: ffi::BavEncInfo = unsafe { std::mem::zeroed() };
        unsafe { ffi::bav_enc_info(raw, &mut ei) };
        let info = EncoderInfo {
            frame_size: ei.frame_size.max(0) as u32,
            initial_padding: ei.initial_padding.max(0) as u32,
            sample_fmt_bits: ei.sample_fmt_bits.max(0) as u32,
            sample_fmt_float: ei.sample_fmt_float != 0,
            sample_fmt: cstr_field(&ei.sample_fmt_name),
        };
        Ok(Self { raw, info, channels: p.channels as usize, ptrs: Vec::new() })
    }

    pub fn info(&self) -> &EncoderInfo {
        &self.info
    }

    /// Writes `frames` frames from per-channel slices (each at least `frames` long).
    pub fn write(&mut self, planes: &[&[f64]], frames: usize) -> Result<()> {
        assert_eq!(planes.len(), self.channels, "channel count mismatch");
        assert!(planes.iter().all(|p| p.len() >= frames));
        self.ptrs.clear();
        self.ptrs.extend(planes.iter().map(|p| p.as_ptr()));
        let rc = unsafe { ffi::bav_enc_write(self.raw, self.ptrs.as_ptr(), frames as c_int) };
        if rc < 0 {
            return Err(err_from(rc, &[]));
        }
        Ok(())
    }

    pub fn write_buf(&mut self, buf: &AudioBuf) -> Result<()> {
        let planes: Vec<&[f64]> = buf.planes.iter().map(|p| &p[..buf.frames]).collect();
        self.write(&planes, buf.frames)
    }

    pub fn frames_in(&self) -> u64 {
        unsafe { ffi::bav_enc_frames_in(self.raw) as u64 }
    }

    /// Flushes the encoder, writes the trailer and closes the file.
    pub fn finish(self) -> Result<()> {
        let mut err = [0 as c_char; 512];
        let rc = unsafe { ffi::bav_enc_finish(self.raw, err.as_mut_ptr(), err.len() as c_int) };
        if rc < 0 {
            return Err(err_from(rc, &err));
        }
        Ok(())
    }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        unsafe { ffi::bav_enc_free(self.raw) };
    }
}

#[derive(Debug, Clone)]
pub struct StreamEntry {
    pub stream_index: u32,
    pub is_audio: bool,
    pub sample_rate: u32,
    pub channels: u16,
    pub bit_rate: u64,
    pub codec: String,
    pub language: String,
    pub title: String,
}

/// Lists every stream in a container (audio and non-audio) for the multi-track picker.
pub fn probe_streams(path: &Path) -> Result<Vec<StreamEntry>> {
    let cpath = path_cstring(path)?;
    let mut entries: Vec<ffi::BavStreamEntry> = (0..64).map(|_| unsafe { std::mem::zeroed() }).collect();
    let mut err = [0 as c_char; 512];
    let n = unsafe {
        ffi::bav_probe_streams(cpath.as_ptr(), entries.as_mut_ptr(), entries.len() as c_int, err.as_mut_ptr(), err.len() as c_int)
    };
    if n < 0 {
        return Err(err_from(n, &err));
    }
    Ok(entries[..n as usize]
        .iter()
        .map(|e| StreamEntry {
            stream_index: e.stream_index as u32,
            is_audio: e.is_audio != 0,
            sample_rate: e.sample_rate.max(0) as u32,
            channels: e.channels.max(0) as u16,
            bit_rate: e.bit_rate.max(0) as u64,
            codec: cstr_field(&e.codec_name),
            language: cstr_field(&e.language),
            title: cstr_field(&e.title),
        })
        .collect())
}

/// Copies one audio stream packet-for-packet (zero re-encode). Returns packets copied.
pub fn remux_stream(input: &Path, stream_index: u32, output: &Path, format: &str) -> Result<u64> {
    let ci = path_cstring(input)?;
    let co = path_cstring(output)?;
    let cf = cstring(format);
    let mut err = [0 as c_char; 512];
    let rc = unsafe {
        ffi::bav_remux_stream(ci.as_ptr(), stream_index as c_int, co.as_ptr(), cf.as_ptr(), err.as_mut_ptr(), err.len() as c_int)
    };
    if rc < 0 {
        return Err(err_from(rc as c_int, &err));
    }
    Ok(rc as u64)
}

/// Licence strings and configuration of the libav* DLLs actually loaded by this process.
#[derive(Debug, Clone)]
pub struct LibReport {
    pub avutil_license: String,
    pub avcodec_license: String,
    pub avformat_license: String,
    pub configuration: String,
    pub avutil_version: u32,
    pub avcodec_version: u32,
    pub avformat_version: u32,
}

fn static_str(p: *const c_char) -> String {
    if p.is_null() {
        return String::new();
    }
    unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
}

pub fn lib_report() -> LibReport {
    unsafe {
        LibReport {
            avutil_license: static_str(ffi::bav_license(0)),
            avcodec_license: static_str(ffi::bav_license(1)),
            avformat_license: static_str(ffi::bav_license(2)),
            configuration: static_str(ffi::bav_configuration()),
            avutil_version: ffi::bav_version(0),
            avcodec_version: ffi::bav_version(1),
            avformat_version: ffi::bav_version(2),
        }
    }
}

pub fn version_string(v: u32) -> String {
    format!("{}.{}.{}", v >> 16, (v >> 8) & 0xff, v & 0xff)
}

mod ape_ffi {
    use std::ffi::c_int;
    extern "C" {
        pub fn bape_open(path: *const u16, sr: c_int, ch: c_int, bits: c_int, level: c_int, err: *mut c_int) -> *mut std::ffi::c_void;
        pub fn bape_add(h: *mut std::ffi::c_void, data: *const u8, n: i64) -> c_int;
        pub fn bape_finish(h: *mut std::ffi::c_void) -> c_int;
        pub fn bape_free(h: *mut std::ffi::c_void);
        pub fn bape_dec_open(path: *const u16, err: *mut c_int, info: *mut c_int, total_blocks: *mut i64) -> *mut std::ffi::c_void;
        pub fn bape_dec_read(h: *mut std::ffi::c_void, buf: *mut u8, blocks: c_int) -> c_int;
        pub fn bape_dec_free(h: *mut std::ffi::c_void);
    }
}

/// Monkey's Audio (.ape) encoder via the BSD-3 SDK. Integer PCM 16/24/32-bit.
pub struct ApeEncoder {
    raw: *mut std::ffi::c_void,
    channels: usize,
    bits: u32,
    frames_in: u64,
    bytes: Vec<u8>,
}

unsafe impl Send for ApeEncoder {}

impl ApeEncoder {
    /// `level`: 1 fast, 2 normal, 3 high, 4 extra high, 5 insane.
    pub fn open(path: &Path, sample_rate: u32, channels: u16, bits: u32, level: u32) -> Result<Self> {
        if !matches!(bits, 16 | 24 | 32) {
            return Err(CodecError { code: -22, msg: format!("APE supports 16/24/32-bit integer, not {bits}") });
        }
        #[cfg(windows)]
        let wide: Vec<u16> = {
            use std::os::windows::ffi::OsStrExt;
            path.as_os_str().encode_wide().chain(Some(0)).collect()
        };
        #[cfg(not(windows))]
        let wide: Vec<u16> = path.to_string_lossy().encode_utf16().chain(Some(0)).collect();
        let lvl = (level.clamp(1, 5) * 1000) as c_int;
        let mut err: c_int = 0;
        let raw = unsafe { ape_ffi::bape_open(wide.as_ptr(), sample_rate as c_int, channels as c_int, bits as c_int, lvl, &mut err) };
        if raw.is_null() {
            return Err(CodecError { code: err, msg: format!("Monkey's Audio encoder start failed (error {err})") });
        }
        Ok(Self { raw, channels: channels as usize, bits, frames_in: 0, bytes: Vec::new() })
    }

    /// Planar samples already on the integer grid (k / 2^(bits-1)) -> interleaved LE PCM.
    pub fn write(&mut self, planes: &[&[f64]], frames: usize) -> Result<()> {
        assert_eq!(planes.len(), self.channels);
        let bps = (self.bits / 8) as usize;
        let scale = (1u64 << (self.bits - 1)) as f64;
        let (lo, hi) = (-scale, scale - 1.0);
        self.bytes.clear();
        self.bytes.reserve(frames * self.channels * bps);
        for i in 0..frames {
            for p in planes {
                let v = (p[i] * scale).round().clamp(lo, hi) as i64;
                self.bytes.extend_from_slice(&v.to_le_bytes()[..bps]);
            }
        }
        let rc = unsafe { ape_ffi::bape_add(self.raw, self.bytes.as_ptr(), self.bytes.len() as i64) };
        if rc != 0 {
            return Err(CodecError { code: rc, msg: format!("Monkey's Audio AddData failed (error {rc})") });
        }
        self.frames_in += frames as u64;
        Ok(())
    }

    pub fn write_buf(&mut self, buf: &AudioBuf) -> Result<()> {
        let planes: Vec<&[f64]> = buf.planes.iter().map(|p| &p[..buf.frames]).collect();
        self.write(&planes, buf.frames)
    }

    pub fn frames_in(&self) -> u64 {
        self.frames_in
    }

    pub fn finish(self) -> Result<()> {
        let rc = unsafe { ape_ffi::bape_finish(self.raw) };
        if rc != 0 {
            return Err(CodecError { code: rc, msg: format!("Monkey's Audio Finish failed (error {rc})") });
        }
        Ok(())
    }
}

impl Drop for ApeEncoder {
    fn drop(&mut self) {
        unsafe { ape_ffi::bape_free(self.raw) };
    }
}

/// True when this build may use FFmpeg's native LGPL `aac` encoder (feature `ffmpeg-aac`).
pub const NATIVE_AAC: bool = cfg!(feature = "ffmpeg-aac");

/// Runtime check of the libav DLLs actually loaded. WARN-ONLY by design: a user who swaps in their
/// own build is exercising their LGPL relinking right; we tell them, we do not block them.
pub fn runtime_licence_warnings() -> Vec<String> {
    let r = lib_report();
    let rep = bounce_licgate::Report {
        avutil_license: r.avutil_license,
        avcodec_license: r.avcodec_license,
        avformat_license: r.avformat_license,
        configuration: r.configuration,
    };
    bounce_licgate::evaluate(&rep)
        .into_iter()
        .map(|v| format!("{v}; this combination must not be redistributed as BOUNCE"))
        .collect()
}

pub fn has_encoder(name: &str) -> bool {
    let c = cstring(name);
    unsafe { ffi::bav_has_encoder(c.as_ptr()) != 0 }
}
