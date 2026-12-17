// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Presets: a named recipe that turns one input path into a `Job` (one or more outputs, optional
//! loudness normalisation). Built-ins cover the Explorer menu; user presets live in a JSON file and
//! can override a built-in by id.

use std::path::{Path, PathBuf};

use bounce_dsp::dither::DitherMode;
use bounce_dsp::resample::Phase;

use crate::atomic::same_file;
use crate::engine::{Job, OutputSpec, Overwrite, Verify};
use crate::format::{AacEncoder, Bits, Format};
use crate::json::{self, Value};
use crate::loudness::{Loudness, LoudnessMode};

/// Where an output goes.
#[derive(Debug, Clone, PartialEq)]
pub enum Dest {
    /// Next to the source.
    SameFolder,
    /// A sub-folder of the source's folder (e.g. "FLAC").
    Subfolder(String),
    /// One fixed folder.
    Folder(PathBuf),
}

#[derive(Debug, Clone, PartialEq)]
pub struct OutputTemplate {
    pub format: Format,
    pub bits: Option<Bits>,
    pub sample_rate: Option<u32>,
    pub compression: Option<i32>,
    pub bitrate: Option<u64>,
    pub vbr_quality: Option<f64>,
    pub abr: bool,
    pub aac: AacEncoder,
    pub dither: Option<DitherMode>,
    pub phase: Phase,
    pub dest: Dest,
    /// Appended to the file stem (e.g. " (master)").
    pub suffix: String,
}

impl OutputTemplate {
    pub fn new(format: Format) -> Self {
        Self {
            format,
            bits: None,
            sample_rate: None,
            compression: None,
            bitrate: None,
            vbr_quality: None,
            abr: false,
            aac: AacEncoder::Auto,
            dither: None,
            phase: Phase::Linear,
            dest: Dest::SameFolder,
            suffix: String::new(),
        }
    }

    /// Output path for `input`. If that would be the input file itself, " (BOUNCE)" is appended to the
    /// stem: a preset never silently overwrites (or "skips as existing") its own source.
    pub fn path_for(&self, input: &Path) -> PathBuf {
        let dir = match &self.dest {
            Dest::SameFolder => input.parent().map(Path::to_path_buf).unwrap_or_default(),
            Dest::Subfolder(s) => input.parent().map(|p| p.join(s)).unwrap_or_else(|| PathBuf::from(s)),
            Dest::Folder(f) => f.clone(),
        };
        let stem = input.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "output".into());
        let p = dir.join(format!("{stem}{}.{}", self.suffix, self.format.ext()));
        if same_file(input, &p) {
            dir.join(format!("{stem}{} (BOUNCE).{}", self.suffix, self.format.ext()))
        } else {
            p
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Preset {
    pub id: String,
    pub name: String,
    pub outputs: Vec<OutputTemplate>,
    pub loudness: Option<Loudness>,
    pub overwrite: Overwrite,
    pub verify: Verify,
    pub builtin: bool,
}

/// Preset id that runs the analyzer instead of a conversion.
pub const ANALYZE: &str = "analyze";

impl Preset {
    pub fn job_for(&self, input: &Path) -> Job {
        Job {
            input: input.to_path_buf(),
            outputs: self
                .outputs
                .iter()
                .map(|t| OutputSpec {
                    path: t.path_for(input),
                    format: Some(t.format),
                    bits: t.bits,
                    sample_rate: t.sample_rate,
                    compression: t.compression,
                    bitrate: t.bitrate,
                    vbr_quality: t.vbr_quality,
                    abr: t.abr,
                    aac: t.aac,
                    dither: t.dither,
                    phase: t.phase,
                })
                .collect(),
            overwrite: self.overwrite,
            verify: self.verify,
            loudness: self.loudness.clone(),
            ..Default::default()
        }
    }

    pub fn to_json(&self) -> Value {
        let outs: Vec<Value> = self
            .outputs
            .iter()
            .map(|t| {
                let mut o = Value::obj([("format", t.format.name().into())]);
                if let Some(b) = t.bits {
                    o.push("bits", bits_name(b).into());
                }
                if let Some(r) = t.sample_rate {
                    o.push("rate", r.into());
                }
                if let Some(c) = t.compression {
                    o.push("level", c.into());
                }
                if let Some(b) = t.bitrate {
                    o.push("bitrate", b.into());
                }
                if let Some(q) = t.vbr_quality {
                    o.push("vbr", q.into());
                }
                if t.abr {
                    o.push("abr", true.into());
                }
                if t.aac != AacEncoder::Auto {
                    o.push("aac", (if t.aac == AacEncoder::Native { "native" } else { "os" }).into());
                }
                if let Some(d) = t.dither {
                    o.push("dither", dither_name(d).into());
                }
                if t.phase != Phase::Linear {
                    o.push("phase", (if t.phase == Phase::Minimum { "minimum" } else { "intermediate" }).into());
                }
                match &t.dest {
                    Dest::SameFolder => {}
                    Dest::Subfolder(s) => o.push("subfolder", s.as_str().into()),
                    Dest::Folder(f) => o.push("folder", f.to_string_lossy().into_owned().into()),
                }
                if !t.suffix.is_empty() {
                    o.push("suffix", t.suffix.as_str().into());
                }
                o
            })
            .collect();
        let mut v = Value::obj([("id", self.id.as_str().into()), ("name", self.name.as_str().into()), ("outputs", Value::Arr(outs))]);
        if let Some(l) = &self.loudness {
            let mut lo = Value::obj([("tp", l.ceiling_dbtp.into()), ("limit", (l.mode == LoudnessMode::Limit).into()), ("replaygain", l.write_replaygain.into())]);
            if let Some(t) = l.target_lufs {
                lo.push("lufs", t.into());
            }
            v.push("loudness", lo);
        }
        v.push(
            "overwrite",
            match self.overwrite {
                Overwrite::Skip => "skip",
                Overwrite::Replace => "replace",
                Overwrite::Fail => "fail",
            }
            .into(),
        );
        v.push(
            "verify",
            match self.verify {
                Verify::Off => "off",
                Verify::Length => "length",
                Verify::Exact => "exact",
            }
            .into(),
        );
        if self.builtin {
            v.push("builtin", true.into());
        }
        v
    }

    pub fn from_json(v: &Value) -> Result<Preset, String> {
        let id = v.str_of("id").filter(|s| !s.is_empty() && s.len() <= 64).ok_or("preset needs an id (1-64 chars)")?.to_string();
        if id.contains(['\t', '\n', '\r']) {
            return Err("preset id contains a control character".into());
        }
        let name = v.str_of("name").unwrap_or(&id).to_string();
        let err = |m: String| format!("preset '{id}': {m}");
        let arr = v.get("outputs").and_then(Value::as_arr).ok_or_else(|| err("needs an outputs array".into()))?;
        if arr.is_empty() && id != ANALYZE {
            return Err(err("needs at least one output".into()));
        }
        let mut outputs = Vec::new();
        for (i, o) in arr.iter().enumerate() {
            let fmt = o.str_of("format").ok_or_else(|| err(format!("output {i} needs a format")))?;
            let mut t = OutputTemplate::new(Format::parse(fmt).ok_or_else(|| err(format!("unknown format '{fmt}'")))?);
            if let Some(b) = o.get("bits") {
                let s = match b {
                    Value::Str(s) => s.clone(),
                    Value::Num(n) => format!("{n}"),
                    _ => String::new(),
                };
                t.bits = Some(Bits::parse(&s).ok_or_else(|| err(format!("bad bits '{s}'")))?);
            }
            let int = |k: &str| -> Result<Option<i64>, String> {
                match o.get(k) {
                    None | Some(Value::Null) => Ok(None),
                    Some(x) => x.as_i64().map(Some).ok_or_else(|| err(format!("'{k}' must be an integer"))),
                }
            };
            t.sample_rate = int("rate")?.map(|r| r as u32);
            if t.sample_rate.is_some_and(|r| !(8000..=768_000).contains(&r)) {
                return Err(err("rate out of range".into()));
            }
            t.compression = int("level")?.map(|c| c as i32);
            t.bitrate = int("bitrate")?.map(|b| b as u64);
            t.vbr_quality = o.get("vbr").and_then(Value::as_f64);
            t.abr = o.get("abr").and_then(Value::as_bool).unwrap_or(false);
            t.aac = match o.str_of("aac").unwrap_or("auto") {
                "auto" => AacEncoder::Auto,
                "native" => AacEncoder::Native,
                "os" => AacEncoder::Os,
                x => return Err(err(format!("bad aac '{x}'"))),
            };
            t.dither = match o.str_of("dither") {
                None => None,
                Some(d) => Some(DitherMode::parse(d).ok_or_else(|| err(format!("bad dither '{d}'")))?),
            };
            t.phase = match o.str_of("phase") {
                None => Phase::Linear,
                Some(p) => Phase::parse(p).ok_or_else(|| err(format!("bad phase '{p}'")))?,
            };
            t.dest = match (o.str_of("subfolder"), o.str_of("folder")) {
                (Some(s), None) => {
                    if s.is_empty() || s.contains(['/', '\\', ':']) || s == ".." {
                        return Err(err("subfolder must be a plain folder name".into()));
                    }
                    Dest::Subfolder(s.to_string())
                }
                (None, Some(f)) => Dest::Folder(PathBuf::from(f)),
                (None, None) => Dest::SameFolder,
                _ => return Err(err("give subfolder or folder, not both".into())),
            };
            t.suffix = o.str_of("suffix").unwrap_or("").to_string();
            if t.suffix.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|']) {
                return Err(err("suffix contains a character not allowed in file names".into()));
            }
            outputs.push(t);
        }
        let loudness = match v.get("loudness") {
            None | Some(Value::Null) => None,
            Some(l) => Some(Loudness {
                target_lufs: l.get("lufs").and_then(Value::as_f64),
                ceiling_dbtp: l.get("tp").and_then(Value::as_f64).unwrap_or(-1.0),
                mode: if l.get("limit").and_then(Value::as_bool).unwrap_or(false) { LoudnessMode::Limit } else { LoudnessMode::Static },
                write_replaygain: l.get("replaygain").and_then(Value::as_bool).unwrap_or(true),
            }),
        };
        let overwrite = match v.str_of("overwrite").unwrap_or("skip") {
            "skip" => Overwrite::Skip,
            "replace" => Overwrite::Replace,
            "fail" => Overwrite::Fail,
            x => return Err(err(format!("bad overwrite '{x}'"))),
        };
        let verify = match v.str_of("verify").unwrap_or("exact") {
            "off" => Verify::Off,
            "length" => Verify::Length,
            "exact" => Verify::Exact,
            x => return Err(err(format!("bad verify '{x}'"))),
        };
        Ok(Preset { id, name, outputs, loudness, overwrite, verify, builtin: false })
    }
}

fn bits_name(b: Bits) -> &'static str {
    match b {
        Bits::I16 => "16",
        Bits::I24 => "24",
        Bits::I32 => "32",
        Bits::F32 => "f32",
        Bits::F64 => "f64",
    }
}

fn dither_name(d: DitherMode) -> &'static str {
    match d {
        DitherMode::Off => "off",
        DitherMode::Tpdf => "tpdf",
        DitherMode::Shaped => "shaped",
    }
}

/// The built-in presets. Their ids are what the Explorer menu sends as `preset:<id>`.
pub fn builtin() -> Vec<Preset> {
    let mk = |id: &str, name: &str, outputs: Vec<OutputTemplate>, loudness: Option<Loudness>| Preset {
        id: id.into(),
        name: name.into(),
        outputs,
        loudness,
        overwrite: Overwrite::Skip,
        verify: Verify::Exact,
        builtin: true,
    };
    let with = |f: Format, edit: &dyn Fn(&mut OutputTemplate)| {
        let mut t = OutputTemplate::new(f);
        edit(&mut t);
        t
    };
    vec![
        mk("flac", "FLAC (lossless, level 8)", vec![with(Format::Flac, &|t| t.compression = Some(8))], None),
        mk("mp3-320", "MP3 320k CBR", vec![with(Format::Mp3, &|t| t.bitrate = Some(320_000))], None),
        mk("mp3-v0", "MP3 V0 (VBR)", vec![with(Format::Mp3, &|t| t.vbr_quality = Some(0.0))], None),
        mk("aac-256", "AAC 256k (M4A)", vec![with(Format::Aac, &|t| t.bitrate = Some(256_000))], None),
        mk("opus-160", "Opus 160k", vec![with(Format::Opus, &|t| t.bitrate = Some(160_000))], None),
        mk("wav-16", "WAV 16-bit / 44.1 kHz (CD)", vec![with(Format::Wav, &|t| {
            t.bits = Some(Bits::I16);
            t.sample_rate = Some(44_100);
        })], None),
        mk("norm-14", "Normalize -14 LUFS / -1 dBTP (FLAC)", vec![with(Format::Flac, &|t| t.suffix = " (-14 LUFS)".into())], Some(Loudness::target(-14.0, -1.0))),
        mk(ANALYZE, "Analyze loudness and quality", vec![], None),
    ]
}

/// Built-ins merged with the user's preset file (user presets override built-ins with the same id).
#[derive(Debug, Clone)]
pub struct PresetStore {
    pub file: Option<PathBuf>,
    presets: Vec<Preset>,
}

impl PresetStore {
    pub fn builtin_only() -> Self {
        Self { file: None, presets: builtin() }
    }

    /// Loads `file` (missing file = built-ins only). A malformed file is an error, never silently dropped.
    pub fn load(file: &Path) -> Result<Self, String> {
        let mut s = Self { file: Some(file.to_path_buf()), presets: builtin() };
        match std::fs::read_to_string(file) {
            Ok(text) => {
                let v = json::parse(&text).map_err(|e| format!("{}: {e}", file.display()))?;
                let arr = v.get("presets").and_then(Value::as_arr).ok_or_else(|| format!("{}: expected {{\"presets\": [...]}}", file.display()))?;
                for p in arr {
                    s.upsert(Preset::from_json(p).map_err(|e| format!("{}: {e}", file.display()))?);
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("{}: {e}", file.display())),
        }
        Ok(s)
    }

    pub fn get(&self, id: &str) -> Option<&Preset> {
        self.presets.iter().find(|p| p.id == id)
    }

    pub fn all(&self) -> &[Preset] {
        &self.presets
    }

    pub fn upsert(&mut self, p: Preset) {
        match self.presets.iter_mut().find(|x| x.id == p.id) {
            Some(x) => *x = p,
            None => self.presets.push(p),
        }
    }

    /// Removes a user preset; a built-in id reverts to the built-in definition.
    pub fn remove(&mut self, id: &str) -> bool {
        let Some(i) = self.presets.iter().position(|p| p.id == id) else { return false };
        match builtin().into_iter().find(|b| b.id == id) {
            Some(b) => self.presets[i] = b,
            None => {
                self.presets.remove(i);
            }
        }
        true
    }

    /// Writes the user (non-built-in) presets atomically.
    pub fn save(&self) -> Result<(), String> {
        let Some(file) = &self.file else { return Ok(()) };
        let user: Vec<Value> = self.presets.iter().filter(|p| !p.builtin).map(Preset::to_json).collect();
        let text = Value::obj([("presets", Value::Arr(user))]).to_string();
        if let Some(d) = file.parent() {
            std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
        }
        let tmp = crate::atomic::tmp_path_for(file);
        std::fs::write(&tmp, text).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, file).map_err(|e| e.to_string())
    }
}
