// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The BOUNCE job engine: decode ONCE, fan out to N outputs.
//!
//! ```text
//! decoder thread --chunk (Arc, 16384 frames)--> bounded channel (8) --> branch 1: stages -> quantize -> encoder -> .bounce.tmp
//!                                           \--> bounded channel (8) --> branch 2: ...
//! ```
//! Peak memory per job ~ chunk x channels x 8 B x (channel capacity + 2) x branches, independent of
//! file length. Backpressure: the slowest encoder sets the pace. After every branch finishes, the
//! source decoder is closed, each tmp file is verified (frame count; bit-exact hash for lossless),
//! flushed and atomically renamed over its target.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender};
use std::sync::Arc;
use std::time::Instant;

use bounce_codec::{ApeEncoder, AudioBuf, Decoder, Encoder, EncoderParams, SampleSpec, StreamInfo};
use bounce_dsp::dither::{DitherMode, Ditherer};
use bounce_dsp::quant::{Quantizer, Target};
use bounce_dsp::resample::{Phase, Resampler};

use bounce_analyze::loudness::Meter;
use bounce_dsp::limiter::TruePeakLimiter;

use crate::atomic::{same_file, AtomicOutput};
use crate::format::{AacEncoder, Bits, Format};
use crate::loudness::{analyze, plan_gain, replaygain_tags, AlbumContext, GainPlan, Loudness};

pub const CHUNK_FRAMES: usize = 16384;
pub const CHANNEL_DEPTH: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Overwrite {
    /// Skip outputs whose target already exists (resume-friendly batch default).
    #[default]
    Skip,
    /// Replace existing targets (atomically). Required for in-place conversion.
    Replace,
    /// Treat an existing target as an error.
    Fail,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Verify {
    Off,
    /// Re-decode the finished file and compare its frame count with what was encoded.
    Length,
    /// Length check plus, for lossless outputs, a bit-exact sample hash comparison.
    #[default]
    Exact,
}

#[derive(Debug, Clone, Default)]
pub struct OutputSpec {
    pub path: PathBuf,
    pub format: Option<Format>,
    pub bits: Option<Bits>,
    pub sample_rate: Option<u32>,
    pub compression: Option<i32>,
    pub bitrate: Option<u64>,
    pub vbr_quality: Option<f64>,
    pub abr: bool,
    pub aac: AacEncoder,
    /// Word-length reduction dither (default TPDF; only applied when precision is actually reduced).
    pub dither: Option<DitherMode>,
    /// Sample-rate conversion phase response.
    pub phase: Phase,
}

impl OutputSpec {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into(), ..Default::default() }
    }
}

#[derive(Debug, Clone, Default)]
pub struct Job {
    pub input: PathBuf,
    /// Nth audio stream (0-based); None = best stream.
    pub stream: Option<usize>,
    pub outputs: Vec<OutputSpec>,
    pub overwrite: Overwrite,
    pub verify: Verify,
    /// Stream copy: move the picked audio stream's packets into each output container, no re-encode.
    pub copy: bool,
    /// 2-pass BS.1770-4 loudness normalisation / ReplayGain tagging.
    pub loudness: Option<crate::loudness::Loudness>,
    /// Set by `run_album`: album + track measurements, so the render skips its own analysis pass.
    pub album_context: Option<AlbumContext>,
}

/// Album mode: pass 1 measures every track; album loudness gates over the union of all tracks'
/// blocks; ONE static gain (or gain + limiter) is applied to every track, preserving the relative
/// loudness between tracks. ReplayGain album tags are identical on every track.
pub fn run_album(jobs: &[Job], l: &Loudness, ctl: &JobControl) -> Result<Vec<JobReport>, EngineError> {
    let mut meters = Vec::new();
    let mut tracks = Vec::new();
    for j in jobs {
        let (a, m) = analyze(&j.input, j.stream, ctl).map_err(EngineError::Open)?;
        tracks.push((a.integrated, a.true_peak_dbtp));
        meters.push(m);
    }
    let refs: Vec<&Meter> = meters.iter().collect();
    let album_lufs = Meter::integrated_multi(&refs);
    let album_tp = tracks.iter().map(|t| t.1).fold(f64::NEG_INFINITY, f64::max);
    jobs.iter()
        .zip(&tracks)
        .map(|(j, t)| {
            let ctx = AlbumContext { album_lufs, album_tp_dbtp: album_tp, track_lufs: t.0, track_tp_dbtp: t.1 };
            run(&Job { loudness: Some(l.clone()), album_context: Some(ctx), ..j.clone() }, ctl)
        })
        .collect()
}

/// Cancellation + progress shared with the caller (UI, CLI, tests).
#[derive(Default)]
pub struct JobControl {
    pub cancel: AtomicBool,
    pub frames_done: AtomicU64,
    pub frames_total: AtomicU64,
}

impl JobControl {
    pub fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum OutputStatus {
    Written,
    Skipped(String),
    Failed(String),
    Cancelled,
}

#[derive(Debug, Clone)]
pub struct OutputReport {
    pub path: PathBuf,
    pub format: Option<Format>,
    pub codec: String,
    pub bits: Option<Bits>,
    pub sample_rate: u32,
    pub status: OutputStatus,
    pub frames_written: u64,
    pub frames_verified: Option<u64>,
    pub bit_exact: Option<bool>,
    pub clipped_samples: u64,
    /// AAC/MP4: (priming, padding) written to the edit list + iTunSMPB.
    pub gapless: Option<(u64, u64)>,
    /// Human-readable DSP chain actually applied (e.g. "soxr 96000->44100 Hz linear", "TPDF dither to 16-bit").
    pub processing: Vec<String>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct JobReport {
    pub input: PathBuf,
    pub source: Option<StreamInfo>,
    pub frames_decoded: u64,
    pub decode_passes: u32,
    pub decode_errors: u64,
    pub outputs: Vec<OutputReport>,
    pub elapsed_s: f64,
    pub warnings: Vec<String>,
    /// Loudness pass result and the gain decision (when normalisation / ReplayGain was requested).
    pub loudness: Option<GainPlan>,
}

impl JobReport {
    pub fn ok(&self) -> bool {
        self.outputs.iter().all(|o| matches!(o.status, OutputStatus::Written | OutputStatus::Skipped(_)))
    }
    pub fn realtime_factor(&self) -> f64 {
        match &self.source {
            Some(s) if self.elapsed_s > 0.0 => self.frames_decoded as f64 / s.sample_rate as f64 / self.elapsed_s,
            _ => 0.0,
        }
    }
}

#[derive(Debug)]
pub enum EngineError {
    Open(String),
    Usage(String),
}

impl std::fmt::Display for EngineError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            EngineError::Open(s) => write!(f, "cannot open input: {s}"),
            EngineError::Usage(s) => write!(f, "{s}"),
        }
    }
}
impl std::error::Error for EngineError {}

/// Per-channel running FNV-1a over the f64 bit patterns of every sample handed to the encoder.
#[derive(Clone)]
struct SampleHash(Vec<u64>);

impl SampleHash {
    fn new(ch: usize) -> Self {
        SampleHash(vec![0xcbf2_9ce4_8422_2325; ch])
    }
    fn update(&mut self, planes: &[Vec<f64>], frames: usize) {
        for (h, p) in self.0.iter_mut().zip(planes) {
            for v in &p[..frames] {
                // +0.0 and -0.0 decode identically from integer formats; normalise.
                let bits = if *v == 0.0 { 0u64 } else { v.to_bits() };
                for b in bits.to_le_bytes() {
                    *h ^= b as u64;
                    *h = h.wrapping_mul(0x0000_0100_0000_01b3);
                }
            }
        }
    }
}

/// Everything decided about one output before its thread starts.
struct Plan {
    idx: usize,
    spec: OutputSpec,
    format: Format,
    codec: &'static str,
    bits: Option<Bits>,
    rate: u32,
    atomic: AtomicOutput,
    warnings: Vec<String>,
    /// ReplayGain / R128 tags (muxer metadata, or MP4 freeform atoms for M4A)
    tags: Vec<(String, String)>,
}

enum Msg {
    Chunk(Arc<AudioBuf>),
    End,
}

#[derive(Default)]
struct BranchResult {
    frames_written: u64,
    hash: Option<SampleHash>,
    clipped: u64,
    error: Option<String>,
    cancelled: bool,
    /// Encoder frame length (AAC 1024, MP3 1152, ...); 0 for variable/unknown. Carried for the
    /// progress/diagnostics UI (Slice 2); not read by the engine itself yet.
    #[allow(dead_code)]
    frame_size: u32,
}

/// Opens a decoder and applies container-declared gapless trims FFmpeg itself ignores: for AAC in MP4,
/// the edit list's exact sample count caps the stream (FFmpeg trims only the start priming).
pub fn open_input(path: &Path, ordinal: Option<usize>) -> bounce_codec::Result<Decoder> {
    let mut d = Decoder::open(path, ordinal)?;
    let i = d.info();
    if i.format.contains("mp4") && i.codec == "aac" && i.audio_stream_count == 1 {
        if let Ok(Some((_priming, samples))) = crate::mp4::read_gapless(path) {
            let plausible = match i.total_frames {
                Some(t) => samples <= t + 4096 && samples + 4096 >= t.saturating_sub(4096),
                None => true,
            };
            if plausible {
                d.set_frame_limit(samples);
            }
        }
    }
    Ok(d)
}

/// Default output sample format for `format` given the source.
fn default_bits(format: Format, src: &StreamInfo) -> Option<Bits> {
    if !format.lossless() {
        return None;
    }
    let float_src = !matches!(src.sample_kind, bounce_codec::SampleKind::Int);
    if src.is_lossy {
        return Some(Bits::I16);
    }
    if float_src {
        return Some(match format {
            Format::Wav | Format::W64 | Format::Aiff | Format::WavPack => {
                if matches!(src.sample_kind, bounce_codec::SampleKind::F64) && matches!(format, Format::Wav | Format::W64) {
                    Bits::F64
                } else {
                    Bits::F32
                }
            }
            _ => Bits::I24,
        });
    }
    Some(match src.bits_per_raw {
        0..=16 => Bits::I16,
        17..=24 => Bits::I24,
        _ => Bits::I32,
    })
}

fn quant_target(bits: Option<Bits>) -> Target {
    match bits {
        Some(Bits::I16) => Target::Int(16),
        Some(Bits::I24) => Target::Int(24),
        Some(Bits::I32) => Target::Int(32),
        Some(Bits::F32) => Target::F32,
        Some(Bits::F64) | None => Target::F64,
    }
}

fn encoder_params(p: &Plan, src: &StreamInfo) -> EncoderParams {
    let sample = match p.bits {
        Some(Bits::I16) => SampleSpec::Int(16),
        Some(Bits::I24) => SampleSpec::Int(24),
        Some(Bits::I32) => SampleSpec::Int(32),
        Some(Bits::F32) => SampleSpec::F32,
        Some(Bits::F64) => SampleSpec::F64,
        None => SampleSpec::EncoderChoice,
    };
    let mut ep = EncoderParams::new(p.format.muxer().unwrap_or(""), p.codec, p.rate, src.channels, sample);
    ep.channel_mask = src.channel_mask;
    if p.format.muxer() != Some("ipod") {
        ep.metadata = p.tags.clone(); // M4A gets them as freeform atoms after muxing
    }
    ep.compression_level = p.spec.compression;
    if p.format == Format::Flac && ep.compression_level.is_none() {
        ep.compression_level = Some(8);
    }
    if p.format == Format::Flac && p.bits == Some(Bits::I32) {
        // 32-bit FLAC is valid per FLAC 1.4 / RFC 9639; FFmpeg gates it behind "experimental".
        ep.codec_opts.push(("strict".into(), "experimental".into()));
    }
    if matches!(p.format, Format::Wav) {
        // RF64 auto-upgrade when the data chunk would pass 4 GB.
        ep.format_opts.push(("rf64".into(), "auto".into()));
    }
    ep.bit_rate = p.spec.bitrate;
    ep.vbr_quality = p.spec.vbr_quality;
    if p.spec.abr && p.codec == "libmp3lame" {
        ep.codec_opts.push(("abr".into(), "1".into()));
    }
    // Lossy defaults when the user gave neither a bitrate nor a quality.
    if ep.bit_rate.is_none() && ep.vbr_quality.is_none() {
        match p.codec {
            "libmp3lame" => ep.vbr_quality = Some(0.0), // LAME V0
            "aac" => ep.bit_rate = Some(256_000),
            "aac_mf" => ep.bit_rate = Some(192_000),
            "libopus" => ep.bit_rate = Some(160_000),
            "libvorbis" => ep.vbr_quality = Some(6.0),
            "ac3" => ep.bit_rate = Some(if src.channels > 2 { 448_000 } else { 384_000 }),
            _ => {}
        }
    }
    if p.format.muxer() == Some("ipod") {
        // Sample-exact edit lists (FFmpeg's default movie timescale is 1/1000 s).
        ep.format_opts.push(("movie_timescale".into(), p.rate.to_string()));
    }
    ep
}

/// Muxer for a stream-copy output, from an explicit format or the file extension.
fn copy_muxer(spec: &OutputSpec) -> Option<&'static str> {
    if let Some(f) = spec.format {
        return f.muxer();
    }
    let ext = spec.path.extension()?.to_str()?.to_ascii_lowercase();
    Some(match ext.as_str() {
        "m4a" | "m4b" => "ipod",
        "mp4" => "mp4",
        "mka" | "mkv" => "matroska",
        "webm" => "webm",
        "flac" => "flac",
        "ogg" | "oga" => "ogg",
        "opus" => "opus",
        "mp3" => "mp3",
        "ac3" => "ac3",
        "aac" | "adts" => "adts",
        "wav" => "wav",
        "w64" => "w64",
        "wv" => "wv",
        "caf" => "caf",
        "aif" | "aiff" => "aiff",
        _ => return None,
    })
}

/// Decodes stream `ordinal` of `path` fully: (frames, per-channel sample hash). Deliberately RAW
/// (no container gapless trim): copy-verify proves packet fidelity, and a target container may declare
/// an end trim (MP4 edit list) that the source container (e.g. MKV) could not express.
fn decode_hash(path: &Path, ordinal: Option<usize>) -> Result<(u64, SampleHash, u16), String> {
    let mut d = Decoder::open(path, ordinal).map_err(|e| e.to_string())?;
    let ch = d.info().channels as usize;
    let mut buf = AudioBuf::new(ch, CHUNK_FRAMES);
    let mut h = SampleHash::new(ch);
    let mut frames = 0u64;
    loop {
        let n = d.read(&mut buf, CHUNK_FRAMES).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        h.update(&buf.planes, n);
        frames += n as u64;
    }
    Ok((frames, h, ch as u16))
}

/// Stream copy: packets of the picked audio stream go into each output container untouched.
fn run_copy(job: &Job, ctl: &JobControl) -> Result<JobReport, EngineError> {
    let t0 = Instant::now();
    let probe = open_input(&job.input, job.stream).map_err(|e| EngineError::Open(e.to_string()))?;
    let src = probe.info().clone();
    drop(probe);
    let mut reports = Vec::new();
    let mut src_decoded: Option<(u64, SampleHash)> = None;
    for spec in &job.outputs {
        let mut rep = OutputReport {
            path: spec.path.clone(),
            format: spec.format.or_else(|| Format::from_path(&spec.path)),
            codec: format!("{} (copy)", src.codec),
            bits: None,
            sample_rate: src.sample_rate,
            status: OutputStatus::Written,
            frames_written: 0,
            frames_verified: None,
            bit_exact: None,
            clipped_samples: 0,
            gapless: None,
            processing: vec!["stream copy (no re-encode)".into()],
            warnings: Vec::new(),
        };
        let res = (|| -> Result<Option<AtomicOutput>, String> {
            if ctl.cancelled() {
                return Err("cancelled".into());
            }
            let muxer = copy_muxer(spec).ok_or_else(|| format!("cannot tell the container from '{}'", spec.path.display()))?;
            if spec.path.exists() {
                match job.overwrite {
                    Overwrite::Skip => {
                        rep.status = OutputStatus::Skipped("target exists".into());
                        return Ok(None);
                    }
                    Overwrite::Fail => return Err("target exists (use --overwrite to replace it)".into()),
                    Overwrite::Replace => {}
                }
            }
            if same_file(&job.input, &spec.path) {
                return Err("stream copy cannot write over its own input".into());
            }
            let atomic = AtomicOutput::new(&spec.path).map_err(|e| format!("prepare output: {e}"))?;
            bounce_codec::remux_stream(&job.input, src.stream_index, atomic.tmp(), muxer).map_err(|e| e.to_string())?;
            if job.verify != Verify::Off {
                if src_decoded.is_none() {
                    let (n, h, _) = decode_hash(&job.input, job.stream)?;
                    src_decoded = Some((n, h));
                }
                let (want_n, want_h) = src_decoded.as_ref().unwrap();
                let (n, h, _) = decode_hash(atomic.tmp(), None)?;
                rep.frames_written = n;
                rep.frames_verified = Some(n);
                rep.bit_exact = Some(h.0 == want_h.0 && n == *want_n);
                if rep.bit_exact != Some(true) {
                    return Err(format!("verify: copy decodes to {n} frames vs source {want_n} (hash match {})", h.0 == want_h.0));
                }
            }
            Ok(Some(atomic))
        })();
        match res {
            Ok(Some(atomic)) => match atomic.commit() {
                Ok(_) => rep.status = OutputStatus::Written,
                Err(e) => rep.status = OutputStatus::Failed(format!("commit: {e}")),
            },
            Ok(None) => {}
            Err(e) if e == "cancelled" => rep.status = OutputStatus::Cancelled,
            Err(e) => rep.status = OutputStatus::Failed(e),
        }
        reports.push(rep);
    }
    Ok(JobReport {
        input: job.input.clone(),
        frames_decoded: src_decoded.as_ref().map_or(0, |s| s.0),
        source: Some(src),
        decode_passes: 0,
        decode_errors: 0,
        outputs: reports,
        elapsed_s: t0.elapsed().as_secs_f64(),
        warnings: vec!["stream copy: no re-encode; decoding was used only to verify".into()],
        loudness: None,
    })
}

/// Runs one job to completion (or cancellation). Never leaves a partial file at a target path.
pub fn run(job: &Job, ctl: &JobControl) -> Result<JobReport, EngineError> {
    let t0 = Instant::now();
    if job.outputs.is_empty() {
        return Err(EngineError::Usage("job has no outputs".into()));
    }
    if job.copy {
        return run_copy(job, ctl);
    }
    // ---- pass 1 (only when loudness work was requested): BS.1770-4 analysis of the whole source
    let mut decode_passes = 1u32;
    let gain_plan: Option<GainPlan> = match &job.loudness {
        None => None,
        Some(l) => {
            let (track, album) = match job.album_context {
                Some(a) => ((a.track_lufs, a.track_tp_dbtp), Some((a.album_lufs, a.album_tp_dbtp))),
                None => {
                    let (a, _) = analyze(&job.input, job.stream, ctl).map_err(EngineError::Open)?;
                    ((a.integrated, a.true_peak_dbtp), None)
                }
            };
            decode_passes += 1;
            let mut g = plan_gain(l, track, album);
            // Limit mode, track: limiting lowers integrated loudness slightly; close the loop so the
            // render hits the target (each iteration is one extra decode pass, max 3).
            if g.limit && album.is_none() {
                if let Some(target) = l.target_lufs {
                    for _ in 0..3 {
                        let (lu, tp) = crate::loudness::measure_limited(&job.input, job.stream, g.gain_db, l.ceiling_dbtp, ctl).map_err(EngineError::Open)?;
                        decode_passes += 1;
                        g.out_lufs = lu;
                        g.out_tp_dbtp = tp;
                        let err = target - lu;
                        if err.abs() < 0.05 {
                            break;
                        }
                        g.gain_db += err;
                    }
                }
            }
            Some(g)
        }
    };
    let mut decoder = open_input(&job.input, job.stream).map_err(|e| EngineError::Open(e.to_string()))?;
    let src = decoder.info().clone();
    let ch = src.channels as usize;
    ctl.frames_total.store(src.total_frames.unwrap_or(0), Ordering::Relaxed);
    let mut job_warnings: Vec<String> = gain_plan.as_ref().map(|g| g.warnings.clone()).unwrap_or_default();
    if src.audio_stream_count > 1 && job.stream.is_none() {
        job_warnings.push(format!("input has {} audio streams; using stream {} (pick with --stream)", src.audio_stream_count, src.stream_index));
    }

    // ---- plan every output (validation happens before any thread or file exists)
    let mut reports: Vec<OutputReport> = Vec::new();
    let mut plans: Vec<Plan> = Vec::new();
    for (idx, spec) in job.outputs.iter().enumerate() {
        let mut rep = OutputReport {
            path: spec.path.clone(),
            format: None,
            codec: String::new(),
            bits: None,
            sample_rate: 0,
            status: OutputStatus::Written,
            frames_written: 0,
            frames_verified: None,
            bit_exact: None,
            clipped_samples: 0,
            gapless: None,
            processing: Vec::new(),
            warnings: Vec::new(),
        };
        let plan = (|| -> Result<Option<Plan>, String> {
            let format = spec.format.or_else(|| Format::from_path(&spec.path)).ok_or_else(|| {
                format!("cannot tell the output format from '{}'; pass --format", spec.path.display())
            })?;
            rep.format = Some(format);
            let bits = spec.bits.or_else(|| default_bits(format, &src));
            if !format.lossless() && spec.bits.is_some() {
                return Err(format!("{} is lossy; --bits does not apply", format.name()));
            }
            let codec = format.codec(bits, spec.aac)?;
            if codec == "aac_mf" || codec == "aac" || codec == "libmp3lame" || codec == "libopus" || codec == "libvorbis" || codec == "ac3" {
                if !bounce_codec::has_encoder(codec) {
                    return Err(format!("encoder {codec} is not available in this build"));
                }
            }
            let want_rate = spec.sample_rate.unwrap_or(src.sample_rate);
            let rate = format.pick_rate(codec, want_rate);
            if rate != want_rate {
                rep.warnings.push(format!("{} does not support {want_rate} Hz; using {rate} Hz", format.name()));
            }
            rep.codec = codec.to_string();
            rep.bits = bits;
            rep.sample_rate = rate;
            let exists = spec.path.exists();
            let in_place = same_file(&job.input, &spec.path);
            if exists {
                match job.overwrite {
                    Overwrite::Skip => {
                        rep.status = OutputStatus::Skipped("target exists".into());
                        return Ok(None);
                    }
                    Overwrite::Fail => return Err("target exists (use --overwrite to replace it)".into()),
                    Overwrite::Replace => {}
                }
            }
            let mut warnings = Vec::new();
            if in_place {
                warnings.push("in-place conversion: the source is replaced only after the new file is verified".into());
            }
            if src.is_lossy && format.lossless() {
                warnings.push(format!(
                    "lossy -> lossless: source is {} ({}); the output cannot restore what the lossy encoder removed and will be larger",
                    src.codec,
                    if src.bit_rate > 0 { format!("{} kb/s", src.bit_rate / 1000) } else { "lossy".into() }
                ));
            }
            if format == Format::Flac && bits == Some(Bits::I32) {
                warnings.push("32-bit FLAC needs a FLAC 1.4+ decoder; many players stop at 24-bit".into());
            }
            if let (Some(b), false) = (bits, src.is_lossy) {
                let src_prec = match src.sample_kind {
                    bounce_codec::SampleKind::Int => src.bits_per_raw.max(1),
                    bounce_codec::SampleKind::F32 => 24,
                    bounce_codec::SampleKind::F64 => 53,
                };
                if b.precision() < src_prec {
                    warnings.push(format!("word length reduced from {src_prec} to {} bits", b.precision()));
                }
            }
            let mut tags = Vec::new();
            if let (Some(g), Some(l)) = (gain_plan.as_ref(), job.loudness.as_ref()) {
                if l.write_replaygain {
                    tags = replaygain_tags(format, g);
                    if tags.is_empty() && g.out_lufs.is_finite() {
                        warnings.push(format!("{} cannot carry ReplayGain tags (values are in the report)", format.name()));
                    }
                }
            }
            let atomic = AtomicOutput::new(&spec.path).map_err(|e| format!("prepare output: {e}"))?;
            Ok(Some(Plan { idx, spec: spec.clone(), format, codec, bits, rate, atomic, warnings, tags }))
        })();
        match plan {
            Ok(Some(p)) => {
                if let Some(g) = gain_plan.as_ref() {
                    rep.warnings.extend(g.warnings.iter().cloned());
                }
                rep.warnings.extend(p.warnings.iter().cloned());
                plans.push(p);
            }
            Ok(None) => {}
            Err(e) => rep.status = OutputStatus::Failed(e),
        }
        reports.push(rep);
    }

    if plans.is_empty() {
        return Ok(JobReport {
            input: job.input.clone(),
            source: Some(src),
            frames_decoded: 0,
            decode_passes: 0,
            decode_errors: 0,
            outputs: reports,
            elapsed_s: t0.elapsed().as_secs_f64(),
            warnings: job_warnings,
            loudness: gain_plan,
        });
    }

    // ---- open encoders (on tmp paths) and start branch threads
    let mut senders: Vec<(usize, SyncSender<Msg>)> = Vec::new();
    let mut handles = Vec::new();
    let mut opened: Vec<Plan> = Vec::new();
    for plan in plans {
        let opened_sink = if plan.format == Format::Ape {
            let bits = plan.bits.and_then(|b| b.int_bits()).unwrap_or(16);
            let level = plan.spec.compression.map(|l| l.clamp(1, 5) as u32).unwrap_or(4);
            ApeEncoder::open(plan.atomic.tmp(), plan.rate, src.channels, bits, level).map(Sink::Ape)
        } else {
            let params = encoder_params(&plan, &src);
            Encoder::open(plan.atomic.tmp(), &params).map(Sink::Av)
        };
        let dsp = match build_dsp(&plan, &src, ch, gain_plan.as_ref(), job.loudness.as_ref()) {
            Ok((d, notes)) => {
                reports[plan.idx].processing = notes;
                d
            }
            Err(e) => {
                reports[plan.idx].status = OutputStatus::Failed(e);
                continue;
            }
        };
        match opened_sink {
            Ok(enc) => {
                let (tx, rx) = sync_channel::<Msg>(CHANNEL_DEPTH);
                let want_hash = plan.format.lossless() && job.verify == Verify::Exact;
                let channels = ch;
                handles.push(std::thread::Builder::new().name(format!("bounce-out-{}", plan.idx)).spawn(move || {
                    branch_main(rx, enc, dsp, channels, want_hash)
                }).expect("spawn branch"));
                senders.push((plan.idx, tx));
                opened.push(plan);
            }
            Err(e) => {
                reports[plan.idx].status = OutputStatus::Failed(format!("open encoder {}: {e}", plan.codec));
            }
        }
    }

    // Lossy->lossless guard: a "lossless" source feeding lossless outputs gets the slope-aware
    // transcode detector tapped into this same decode pass (no extra pass).
    let mut bw_tap = (!src.is_lossy && opened.iter().any(|p| p.format.lossless()))
        .then(|| bounce_analyze::bandwidth::BandwidthAnalyzer::new(src.sample_rate, ch));

    // ---- decode once, broadcast
    let mut cancelled = false;
    let mut decode_error: Option<String> = None;
    let mut live: Vec<Option<SyncSender<Msg>>> = senders.iter().map(|(_, s)| Some(s.clone())).collect();
    drop(senders);
    loop {
        if ctl.cancelled() {
            cancelled = true;
            break;
        }
        let mut buf = AudioBuf::new(ch, CHUNK_FRAMES);
        match decoder.read(&mut buf, CHUNK_FRAMES) {
            Ok(0) => break,
            Ok(n) => {
                ctl.frames_done.fetch_add(n as u64, Ordering::Relaxed);
                if let Some(t) = bw_tap.as_mut() {
                    let refs: Vec<&[f64]> = buf.planes.iter().map(|p| &p[..n]).collect();
                    t.add(&refs, n);
                }
                let chunk = Arc::new(buf);
                for slot in live.iter_mut() {
                    if let Some(tx) = slot {
                        if tx.send(Msg::Chunk(chunk.clone())).is_err() {
                            *slot = None; // branch died; its own result carries the error
                        }
                    }
                }
                if live.iter().all(|s| s.is_none()) {
                    break;
                }
            }
            Err(e) => {
                decode_error = Some(e.to_string());
                break;
            }
        }
    }
    let ok_to_finish = !cancelled && decode_error.is_none();
    for tx in live.iter().flatten() {
        if ok_to_finish {
            let _ = tx.send(Msg::End);
        }
    }
    drop(live); // disconnect: branches without End abort
    if let Some(t) = bw_tap.take() {
        let b = t.finish();
        if b.verdict != bounce_analyze::bandwidth::Verdict::Clean {
            let msg = format!(
                "source looks like a lossy transcode ({:?}): brickwall at {:.1} kHz, {:.0} dB/oct, {} ; a lossless output cannot restore what was removed",
                b.verdict,
                b.cutoff_hz.unwrap_or(0.0) / 1000.0,
                b.slope_db_oct,
                b.source_class.clone().unwrap_or_default()
            );
            for p in &opened {
                if p.format.lossless() {
                    reports[p.idx].warnings.push(msg.clone());
                }
            }
            job_warnings.push(msg);
        }
    }
    let frames_decoded = decoder.frames_out();
    let decode_errors = decoder.decode_errors();
    let results: Vec<BranchResult> = handles
        .into_iter()
        .map(|h| h.join().unwrap_or_else(|_| BranchResult { error: Some("output thread panicked".into()), ..Default::default() }))
        .collect();
    drop(decoder); // close the source BEFORE any rename (in-place safety on Windows)

    // ---- verify + commit
    for (plan, res) in opened.into_iter().zip(results) {
        let rep = &mut reports[plan.idx];
        rep.frames_written = res.frames_written;
        rep.clipped_samples = res.clipped;
        if res.clipped > 0 {
            rep.warnings.push(format!("{} samples clipped at the output word length", res.clipped));
        }
        if cancelled || res.cancelled {
            rep.status = OutputStatus::Cancelled;
            continue; // AtomicOutput drop removes the tmp file
        }
        if let Some(e) = decode_error.as_ref() {
            rep.status = OutputStatus::Failed(format!("decode error: {e}"));
            continue;
        }
        if let Some(e) = res.error {
            rep.status = OutputStatus::Failed(e);
            continue;
        }
        if plan.format == Format::Aac {
            // AAC-LC frames are always 1024 samples (aac_mf reports no fixed frame size).
            match crate::mp4::fix_aac_gapless(plan.atomic.tmp(), res.frames_written, 1024) {
                Ok((priming, padding)) => rep.gapless = Some((priming, padding)),
                Err(e) => {
                    rep.status = OutputStatus::Failed(format!("gapless fix-up: {e}"));
                    continue;
                }
            }
        }
        if plan.format.muxer() == Some("ipod") && !plan.tags.is_empty() {
            if let Err(e) = crate::mp4::add_freeforms(plan.atomic.tmp(), &plan.tags) {
                rep.status = OutputStatus::Failed(format!("m4a tags: {e}"));
                continue;
            }
        }
        if plan.format == Format::W64 {
            if let Some(b) = plan.bits {
                let bytes_per_sample = match b {
                    Bits::I16 => 2,
                    Bits::I24 => 3,
                    Bits::I32 | Bits::F32 => 4,
                    Bits::F64 => 8,
                };
                if let Err(e) = crate::w64::fix_data_size(plan.atomic.tmp(), res.frames_written * (ch * bytes_per_sample) as u64) {
                    rep.status = OutputStatus::Failed(format!("w64 header fix: {e}"));
                    continue;
                }
            }
        }
        if job.verify != Verify::Off {
            match verify_file(plan.atomic.tmp(), ch, res.hash.as_ref()) {
                Ok((frames, hash)) => {
                    rep.frames_verified = Some(frames);
                    if let (Some(want), Some(got)) = (res.hash.as_ref(), hash.as_ref()) {
                        rep.bit_exact = Some(want.0 == got.0);
                    }
                    let lossless = plan.format.lossless();
                    if lossless && frames != res.frames_written {
                        rep.status = OutputStatus::Failed(format!("verify: decoded {frames} frames, wrote {}", res.frames_written));
                        continue;
                    }
                    if rep.bit_exact == Some(false) {
                        rep.status = OutputStatus::Failed("verify: decoded samples differ from encoded samples".into());
                        continue;
                    }
                    if !lossless && frames != res.frames_written {
                        rep.warnings.push(format!("length: decoded {frames} frames vs {} written", res.frames_written));
                    }
                }
                Err(e) => {
                    rep.status = OutputStatus::Failed(format!("verify: {e}"));
                    continue;
                }
            }
        }
        match plan.atomic.commit() {
            Ok(_) => rep.status = OutputStatus::Written,
            Err(e) => rep.status = OutputStatus::Failed(format!("commit: {e}")),
        }
    }

    Ok(JobReport {
        input: job.input.clone(),
        source: Some(src),
        frames_decoded,
        decode_passes,
        decode_errors,
        outputs: reports,
        elapsed_s: t0.elapsed().as_secs_f64(),
        warnings: job_warnings,
        loudness: gain_plan,
    })
}

/// Final word-length stage of a branch.
enum WordLen {
    /// Exact grid rounding (identity for on-grid input; float targets).
    Plain(Quantizer),
    /// TPDF / noise-shaped dither + quantisation.
    Dither(Ditherer),
}

impl WordLen {
    fn process(&mut self, ch: usize, x: &mut [f64]) {
        match self {
            WordLen::Plain(q) => q.process(x),
            WordLen::Dither(d) => d.process(ch, x),
        }
    }
    fn clipped(&self) -> u64 {
        match self {
            WordLen::Plain(q) => q.clipped,
            WordLen::Dither(d) => d.clipped,
        }
    }
}

/// Per-output DSP chain: [SRC] -> [static gain] -> [true-peak limiter] -> word length.
struct BranchDsp {
    rs: Option<Resampler>,
    gain: f64,
    lim: Option<TruePeakLimiter>,
    wl: WordLen,
}

/// Decides the DSP chain for one output and describes it for the report.
/// Auto-bypass: integer output that does not reduce precision of unprocessed integer input is plain
/// (identity) rounding, so it stays bit-exact; dither is applied only when precision really drops.
fn build_dsp(plan: &Plan, src: &StreamInfo, ch: usize, g: Option<&GainPlan>, l: Option<&Loudness>) -> Result<(BranchDsp, Vec<String>), String> {
    let mut notes = Vec::new();
    let rs = if plan.rate != src.sample_rate {
        notes.push(format!("soxr {} -> {} Hz, {:?} phase, 32-bit precision", src.sample_rate, plan.rate, plan.spec.phase));
        Some(Resampler::new(src.sample_rate, plan.rate, ch, plan.spec.phase)?)
    } else {
        None
    };
    let gain_db = g.map_or(0.0, |g| g.gain_db);
    let gain = if gain_db == 0.0 { 1.0 } else { 10f64.powf(gain_db / 20.0) };
    if gain != 1.0 {
        notes.push(format!("static gain {gain_db:+.2} dB (BS.1770-4 {})", if g.and_then(|g| g.album).is_some() { "album" } else { "track" }));
    }
    let lim = match (g, l) {
        (Some(g), Some(l)) if g.limit => {
            notes.push(format!("true-peak limiter at {:.1} dBTP (8x oversampled look-ahead)", l.ceiling_dbtp));
            Some(TruePeakLimiter::new(plan.rate, ch, l.ceiling_dbtp))
        }
        _ => None,
    };
    let processed = rs.is_some() || gain != 1.0 || lim.is_some();
    let wl = match plan.bits.and_then(|b| b.int_bits()) {
        Some(bits) => {
            let on_grid = !processed
                && !src.is_lossy
                && src.sample_kind == bounce_codec::SampleKind::Int
                && src.bits_per_raw > 0
                && src.bits_per_raw <= bits;
            let mode = plan.spec.dither.unwrap_or(DitherMode::Tpdf);
            if on_grid {
                notes.push(format!("{}-bit passthrough (no dither needed)", bits));
                WordLen::Plain(Quantizer::new(Target::Int(bits)))
            } else if mode == DitherMode::Off {
                notes.push(format!("plain rounding to {bits}-bit (dither off)"));
                WordLen::Plain(Quantizer::new(Target::Int(bits)))
            } else {
                let d = Ditherer::new(mode, bits, ch, plan.rate, 0xB0C3_0000 + plan.idx as u64);
                notes.push(match d.mode() {
                    DitherMode::Shaped => format!("E-weighted noise-shaped TPDF dither to {bits}-bit"),
                    _ => format!("TPDF dither to {bits}-bit"),
                });
                WordLen::Dither(d)
            }
        }
        None => WordLen::Plain(Quantizer::new(quant_target(plan.bits))),
    };
    Ok((BranchDsp { rs, gain, lim, wl }, notes))
}

/// Where a branch's samples go: an FFmpeg encoder+muxer, or the Monkey's Audio SDK.
enum Sink {
    Av(Encoder),
    Ape(ApeEncoder),
}

impl Sink {
    fn write(&mut self, planes: &[&[f64]], n: usize) -> bounce_codec::Result<()> {
        match self {
            Sink::Av(e) => e.write(planes, n),
            Sink::Ape(e) => e.write(planes, n),
        }
    }
    fn finish(self) -> bounce_codec::Result<()> {
        match self {
            Sink::Av(e) => e.finish(),
            Sink::Ape(e) => e.finish(),
        }
    }
}

/// Word-length stage + hash + encode for `n` frames of `planes`.
fn emit(wl: &mut WordLen, hash: &mut Option<SampleHash>, enc: &mut Sink, planes: &mut [Vec<f64>], n: usize) -> Result<(), String> {
    if n == 0 {
        return Ok(());
    }
    for (c, p) in planes.iter_mut().enumerate() {
        wl.process(c, &mut p[..n]);
    }
    if let Some(h) = hash.as_mut() {
        h.update(planes, n);
    }
    let refs: Vec<&[f64]> = planes.iter().map(|p| &p[..n]).collect();
    enc.write(&refs, n).map_err(|e| format!("encode: {e}"))
}

/// Gain -> limiter -> word length -> encode. Returns frames handed to the encoder.
fn post(dsp: &mut BranchDsp, hash: &mut Option<SampleHash>, enc: &mut Sink, planes: &mut [Vec<f64>], n: usize, limout: &mut Vec<Vec<f64>>) -> Result<usize, String> {
    if dsp.gain != 1.0 {
        for p in planes.iter_mut() {
            p[..n].iter_mut().for_each(|v| *v *= dsp.gain);
        }
    }
    match dsp.lim.as_mut() {
        Some(lim) => {
            let m = lim.process(planes, n, limout);
            emit(&mut dsp.wl, hash, enc, limout, m)?;
            Ok(m)
        }
        None => {
            emit(&mut dsp.wl, hash, enc, planes, n)?;
            Ok(n)
        }
    }
}

fn branch_main(rx: Receiver<Msg>, mut enc: Sink, mut dsp: BranchDsp, ch: usize, want_hash: bool) -> BranchResult {
    let mut hash = want_hash.then(|| SampleHash::new(ch));
    let mut work: Vec<Vec<f64>> = vec![vec![0.0; CHUNK_FRAMES]; ch];
    let mut rsout: Vec<Vec<f64>> = Vec::new();
    let mut limout: Vec<Vec<f64>> = Vec::new();
    let mut written = 0u64;
    let frame_size = match &enc {
        Sink::Av(e) => e.info().frame_size,
        Sink::Ape(_) => 0,
    };
    let fail = |written: u64, dsp: &BranchDsp, e: String| BranchResult {
        frames_written: written,
        clipped: dsp.wl.clipped(),
        error: Some(e),
        frame_size,
        ..Default::default()
    };
    loop {
        match rx.recv() {
            Ok(Msg::Chunk(c)) => {
                let n = c.frames;
                let r = if dsp.rs.is_some() {
                    let ins: Vec<&[f64]> = c.planes.iter().map(|p| &p[..n]).collect();
                    match dsp.rs.as_mut().unwrap().process(&ins, n, &mut rsout) {
                        Ok(m) => post(&mut dsp, &mut hash, &mut enc, &mut rsout, m, &mut limout),
                        Err(e) => Err(format!("resample: {e}")),
                    }
                } else {
                    for (dst, src) in work.iter_mut().zip(&c.planes) {
                        if dst.len() < n {
                            dst.resize(n, 0.0);
                        }
                        dst[..n].copy_from_slice(&src[..n]);
                    }
                    post(&mut dsp, &mut hash, &mut enc, &mut work, n, &mut limout)
                };
                match r {
                    Ok(m) => written += m as u64,
                    Err(e) => return fail(written, &dsp, e),
                }
            }
            Ok(Msg::End) => {
                if dsp.rs.is_some() {
                    match dsp.rs.as_mut().unwrap().flush(&mut rsout) {
                        Ok(m) => match post(&mut dsp, &mut hash, &mut enc, &mut rsout, m, &mut limout) {
                            Ok(k) => written += k as u64,
                            Err(e) => return fail(written, &dsp, e),
                        },
                        Err(e) => return fail(written, &dsp, format!("resample flush: {e}")),
                    }
                }
                if dsp.lim.is_some() {
                    let m = dsp.lim.as_mut().unwrap().flush(&mut limout);
                    match emit(&mut dsp.wl, &mut hash, &mut enc, &mut limout, m) {
                        Ok(()) => written += m as u64,
                        Err(e) => return fail(written, &dsp, e),
                    }
                }
                return match enc.finish() {
                    Ok(()) => BranchResult { frames_written: written, hash, clipped: dsp.wl.clipped(), frame_size, ..Default::default() },
                    Err(e) => fail(written, &dsp, format!("finish: {e}")),
                };
            }
            Err(_) => {
                // Disconnected without End: cancelled or decode failure. Drop the encoder unfinished.
                return BranchResult { frames_written: written, clipped: dsp.wl.clipped(), cancelled: true, frame_size, ..Default::default() };
            }
        }
    }
}

/// Re-decodes a finished file: frame count and (optionally) the per-channel sample hash.
fn verify_file(path: &Path, ch: usize, want_hash: Option<&SampleHash>) -> Result<(u64, Option<SampleHash>), String> {
    let mut d = open_input(path, None).map_err(|e| e.to_string())?;
    if d.info().channels as usize != ch {
        return Err(format!("decoded {} channels, expected {ch}", d.info().channels));
    }
    let mut buf = AudioBuf::new(ch, CHUNK_FRAMES);
    let mut h = want_hash.map(|_| SampleHash::new(ch));
    let mut frames = 0u64;
    loop {
        let n = d.read(&mut buf, CHUNK_FRAMES).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        if let Some(h) = h.as_mut() {
            h.update(&buf.planes, n);
        }
        frames += n as u64;
    }
    Ok((frames, h))
}
