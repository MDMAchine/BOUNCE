// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Hand-rolled argument parsing (no third-party crates).

use std::path::PathBuf;

use bounce_core::{AacEncoder, Bits, DitherMode, Format, Job, OutputSpec, Overwrite, Phase, Verify};

pub struct Convert {
    pub job: Job,
    pub json: bool,
}

fn value<'a>(it: &mut std::slice::Iter<'a, String>, flag: &str) -> Result<&'a String, String> {
    it.next().ok_or_else(|| format!("{flag} needs a value"))
}

pub fn parse_bitrate(s: &str) -> Result<u64, String> {
    let t = s.trim().to_ascii_lowercase();
    let (num, mul) = if let Some(n) = t.strip_suffix('k') {
        (n, 1000.0)
    } else if let Some(n) = t.strip_suffix('m') {
        (n, 1_000_000.0)
    } else {
        (t.as_str(), 1.0)
    };
    let v: f64 = num.parse().map_err(|_| format!("bad bitrate '{s}'"))?;
    if v <= 0.0 {
        return Err(format!("bad bitrate '{s}'"));
    }
    Ok((v * mul).round() as u64)
}

pub fn parse_convert(rest: &[String]) -> Result<Convert, String> {
    let mut it = rest.iter();
    let mut job = Job { verify: Verify::Exact, overwrite: Overwrite::Skip, ..Default::default() };
    let mut json = false;
    let mut input: Option<PathBuf> = None;
    let mut cur: Option<OutputSpec> = None;
    while let Some(a) = it.next() {
        match a.as_str() {
            "-o" | "--output" => {
                if let Some(o) = cur.take() {
                    job.outputs.push(o);
                }
                cur = Some(OutputSpec::new(value(&mut it, a)?));
            }
            "--stream" => job.stream = Some(value(&mut it, a)?.parse().map_err(|_| "--stream needs a number")?),
            "--overwrite" => job.overwrite = Overwrite::Replace,
            "--skip-existing" => job.overwrite = Overwrite::Skip,
            "--fail-existing" => job.overwrite = Overwrite::Fail,
            "--verify" => {
                job.verify = match value(&mut it, a)?.as_str() {
                    "exact" => Verify::Exact,
                    "length" => Verify::Length,
                    "off" => Verify::Off,
                    v => return Err(format!("--verify: unknown mode '{v}'")),
                }
            }
            "--json" => json = true,
            "--copy" => job.copy = true,
            "--format" | "--bits" | "--rate" | "--level" | "--bitrate" | "--vbr" | "--aac" | "--abr" | "--dither" | "--phase" => {
                let o = cur.as_mut().ok_or_else(|| format!("{a} must follow an -o <output>"))?;
                match a.as_str() {
                    "--format" => {
                        let v = value(&mut it, a)?;
                        o.format = Some(Format::parse(v).ok_or_else(|| format!("unknown format '{v}'"))?);
                    }
                    "--bits" => {
                        let v = value(&mut it, a)?;
                        o.bits = Some(Bits::parse(v).ok_or_else(|| format!("unknown bit depth '{v}'"))?);
                    }
                    "--rate" => o.sample_rate = Some(value(&mut it, a)?.parse().map_err(|_| "--rate needs Hz")?),
                    "--level" => o.compression = Some(value(&mut it, a)?.parse().map_err(|_| "--level needs a number")?),
                    "--bitrate" => o.bitrate = Some(parse_bitrate(value(&mut it, a)?)?),
                    "--vbr" => o.vbr_quality = Some(value(&mut it, a)?.parse().map_err(|_| "--vbr needs a number")?),
                    "--abr" => o.abr = true,
                    "--dither" => {
                        let v = value(&mut it, a)?;
                        o.dither = Some(DitherMode::parse(v).ok_or_else(|| format!("--dither: use off, tpdf or shaped (got '{v}')"))?);
                    }
                    "--phase" => {
                        let v = value(&mut it, a)?;
                        o.phase = Phase::parse(v).ok_or_else(|| format!("--phase: use linear, intermediate or minimum (got '{v}')"))?;
                    }
                    "--aac" => {
                        o.aac = match value(&mut it, a)?.as_str() {
                            "auto" => AacEncoder::Auto,
                            "native" => AacEncoder::Native,
                            "os" | "mf" => AacEncoder::Os,
                            v => return Err(format!("--aac: unknown encoder '{v}'")),
                        }
                    }
                    _ => unreachable!(),
                }
            }
            s if s.starts_with('-') => return Err(format!("unknown option '{s}'")),
            s => {
                if input.is_some() {
                    return Err(format!("unexpected argument '{s}' (outputs need -o)"));
                }
                input = Some(PathBuf::from(s));
            }
        }
    }
    if let Some(o) = cur.take() {
        job.outputs.push(o);
    }
    job.input = input.ok_or("convert needs an input file")?;
    if job.outputs.is_empty() {
        return Err("convert needs at least one -o <output>".into());
    }
    Ok(Convert { job, json })
}
