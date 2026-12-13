// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Hand-rolled argument parsing (no third-party crates).

use std::path::PathBuf;

use bounce_core::{AacEncoder, Bits, DitherMode, Format, Job, Loudness, LoudnessMode, OutputSpec, Overwrite, Phase, Verify};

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
            "--lufs" => {
                let v: f64 = value(&mut it, a)?.parse().map_err(|_| "--lufs needs a number, e.g. -14")?;
                job.loudness.get_or_insert_with(Loudness::scan_only).target_lufs = Some(v);
            }
            "--tp" | "--ceiling" => {
                let v: f64 = value(&mut it, a)?.parse().map_err(|_| "--tp needs dBTP, e.g. -1")?;
                job.loudness.get_or_insert_with(Loudness::scan_only).ceiling_dbtp = v;
            }
            "--limit" => job.loudness.get_or_insert_with(Loudness::scan_only).mode = LoudnessMode::Limit,
            "--replaygain" => job.loudness.get_or_insert_with(Loudness::scan_only).write_replaygain = true,
            "--no-replaygain" => job.loudness.get_or_insert_with(Loudness::scan_only).write_replaygain = false,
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

/// `album <in...> --out-dir D --format F [output opts] [--lufs X --tp Y --limit]`
pub struct Album {
    pub jobs: Vec<Job>,
    pub loudness: Loudness,
    pub json: bool,
}

pub fn parse_album(rest: &[String]) -> Result<Album, String> {
    // Reuse the convert parser for the option grammar: collect inputs, then build one template output.
    let mut inputs = Vec::new();
    let mut opts: Vec<String> = Vec::new();
    let mut out_dir: Option<PathBuf> = None;
    let mut it = rest.iter();
    while let Some(a) = it.next() {
        if a == "--out-dir" {
            out_dir = Some(PathBuf::from(value(&mut it, a)?));
        } else if a.starts_with('-') {
            opts.push(a.clone());
            if !matches!(a.as_str(), "--overwrite" | "--skip-existing" | "--fail-existing" | "--json" | "--abr" | "--limit" | "--replaygain" | "--no-replaygain") {
                opts.push(value(&mut it, a)?.clone());
            }
        } else {
            inputs.push(PathBuf::from(a));
        }
    }
    let out_dir = out_dir.ok_or("album needs --out-dir")?;
    if inputs.len() < 2 {
        return Err("album needs at least two input files".into());
    }
    // job-level options must come before -o; output-level options after it
    let (job_opts, out_opts): (Vec<_>, Vec<_>) = {
        let job_flags = ["--overwrite", "--skip-existing", "--fail-existing", "--json", "--verify", "--lufs", "--tp", "--ceiling", "--limit", "--replaygain", "--no-replaygain"];
        let mut j = Vec::new();
        let mut o = Vec::new();
        let mut k = 0;
        while k < opts.len() {
            let flag = &opts[k];
            let takes = !matches!(flag.as_str(), "--overwrite" | "--skip-existing" | "--fail-existing" | "--json" | "--abr" | "--limit" | "--replaygain" | "--no-replaygain");
            let dst = if job_flags.contains(&flag.as_str()) { &mut j } else { &mut o };
            dst.push(flag.clone());
            if takes {
                dst.push(opts[k + 1].clone());
                k += 1;
            }
            k += 1;
        }
        (j, o)
    };
    let fmt = out_opts.iter().position(|o| o == "--format").and_then(|i| out_opts.get(i + 1)).ok_or("album needs --format")?;
    let format = Format::parse(fmt).ok_or_else(|| format!("unknown format '{fmt}'"))?;
    let mut jobs = Vec::new();
    let mut json = false;
    let mut loudness = None;
    for input in &inputs {
        let stem = input.file_stem().and_then(|s| s.to_str()).unwrap_or("track");
        let out = out_dir.join(format!("{stem}.{}", format.ext()));
        let mut argv: Vec<String> = vec![input.to_string_lossy().into()];
        argv.extend(job_opts.iter().cloned());
        argv.push("-o".into());
        argv.push(out.to_string_lossy().into());
        argv.extend(out_opts.iter().cloned());
        let c = parse_convert(&argv)?;
        json = c.json;
        loudness = c.job.loudness.clone();
        jobs.push(Job { loudness: None, ..c.job });
    }
    let loudness = loudness.unwrap_or_else(|| Loudness::target(-14.0, -1.0));
    Ok(Album { jobs, loudness, json })
}
