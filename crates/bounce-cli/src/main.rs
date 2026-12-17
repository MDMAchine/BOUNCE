// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! bounce-cli: scriptable, offline BOUNCE converter.

mod args;
mod json;
mod serve;

use std::path::PathBuf;
use std::process::ExitCode;

use bounce_core::{run, Job, JobControl, OutputStatus};

const USAGE: &str = "\
BOUNCE command-line converter (offline, no telemetry). https://mdmachine.audio

USAGE:
  bounce-cli convert <input> [job options] -o <output> [output options] [-o <output> [output options] ...]
  bounce-cli info <file>          stream and codec details
  bounce-cli analyze <file> [--json]   loudness, true peak, clipping, fake-lossless/transcode check
  bounce-cli streams <file>       list all streams (audio track picker for video files)
  bounce-cli libs                 codec library versions and licenses in use
  bounce-cli serve [--log F] [--idle-exit MS] [--coalesce MS]
                                  headless single-instance receiver for Explorer / app batches
                                  (--run converts them through the queue; --journal F resumes)
  bounce-cli queue --journal F [--preset ID] [--priority N] [--workers N] [--json] [files...]
                                  journalled batch queue: add files, run until idle, resume after a crash

JOB OPTIONS (before the first -o):
  --stream N            use the Nth audio stream (0-based)
  --copy                stream copy: no re-encode (container from output extension)
  --overwrite           replace existing outputs (needed for in-place conversion)
  --skip-existing       skip outputs that already exist (default)
  --fail-existing       treat an existing output as an error
  --verify exact|length|off   post-write verification (default exact)
  --json                machine-readable report on stdout
  --lufs X              2-pass BS.1770-4 normalization to X LUFS (e.g. -14 Spotify, -16 Apple, -23 EBU)
  --tp Y                true-peak ceiling in dBTP (default -1.0)
  --limit               hit the target with the true-peak limiter instead of capping the gain
  --replaygain / --no-replaygain   write ReplayGain 2.0 (or Opus R128) tags (default on with --lufs)

ALBUM MODE (one static gain for all tracks, relative loudness preserved):
  bounce-cli album <in1> <in2> ... --out-dir DIR --format F [--lufs X --tp Y --limit] [output options]

OUTPUT OPTIONS (apply to the preceding -o):
  --format F            wav w64 aiff flac alac wavpack ape mp3 aac opus vorbis ac3 (default: from extension)
  --bits B              16 24 32 f32 f64 (lossless formats)
  --rate HZ             output sample rate
  --level N             compression level (FLAC 0-8, default 8)
  --bitrate R           e.g. 320k, 256000
  --vbr Q               VBR quality (LAME 0-9, Vorbis 0-10)
  --abr                 MP3 average bitrate mode (with --bitrate)
  --aac auto|native|os  AAC encoder choice
  --dither off|tpdf|shaped   word-length reduction dither (default tpdf; skipped when not needed)
  --phase linear|intermediate|minimum   sample-rate conversion phase (default linear)

EXAMPLES:
  bounce-cli convert master.wav -o master.flac --level 8 -o promo.mp3 --bitrate 320k
  bounce-cli convert in.flac -o in.flac --bits 16 --overwrite
";

fn main() -> ExitCode {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let Some(cmd) = argv.first() else {
        eprint!("{USAGE}");
        return ExitCode::from(2);
    };
    let rest = &argv[1..];
    let result = match cmd.as_str() {
        "convert" => cmd_convert(rest),
        "album" => cmd_album(rest),
        "info" => cmd_info(rest),
        "analyze" | "analyse" => cmd_analyze(rest),
        "streams" => cmd_streams(rest),
        "libs" => cmd_libs(),
        "serve" => serve::cmd_serve(rest, None),
        "queue" => serve::cmd_queue(rest),
        // How the Explorer menu launches BOUNCE on a cold start.
        "--batch-list" => match rest.split_first() {
            Some((list, more)) => serve::cmd_serve(more, Some(list)),
            None => Err("--batch-list needs a file".into()),
        },
        "-h" | "--help" | "help" => {
            print!("{USAGE}");
            Ok(0)
        }
        other => Err(format!("unknown command '{other}'\n\n{USAGE}")),
    };
    match result {
        Ok(code) => ExitCode::from(code),
        Err(e) => {
            eprintln!("bounce-cli: {e}");
            ExitCode::from(2)
        }
    }
}

fn cmd_album(rest: &[String]) -> Result<u8, String> {
    let a = args::parse_album(rest)?;
    let ctl = JobControl::default();
    let reports = bounce_core::run_album(&a.jobs, &a.loudness, &ctl).map_err(|e| e.to_string())?;
    let mut ok = true;
    for r in &reports {
        ok &= r.ok();
        if a.json {
            println!("{}", json::report(r));
        } else {
            print_report(r);
        }
    }
    Ok(if ok { 0 } else { 1 })
}

fn cmd_convert(rest: &[String]) -> Result<u8, String> {
    let parsed = args::parse_convert(rest)?;
    let job: Job = parsed.job;
    let ctl = JobControl::default();
    let report = run(&job, &ctl).map_err(|e| e.to_string())?;
    if parsed.json {
        println!("{}", json::report(&report));
    } else {
        print_report(&report);
    }
    Ok(if report.ok() { 0 } else { 1 })
}

fn print_report(report: &bounce_core::JobReport) {
    {
        if let Some(s) = &report.source {
            println!(
                "source: {} [{} / {}] {} Hz, {} ch, {}",
                report.input.display(),
                s.format,
                s.codec,
                s.sample_rate,
                s.channels,
                if s.is_lossy { "lossy".to_string() } else { format!("{}-bit", s.bits_per_raw) }
            );
        }
        if let Some(g) = &report.loudness {
            println!(
                "loudness: source {:.2} LUFS / {:.2} dBTP -> gain {:+.2} dB -> {:.2} LUFS / {:.2} dBTP{}{}",
                g.source_lufs,
                g.source_tp_dbtp,
                g.gain_db,
                g.out_lufs,
                g.out_tp_dbtp,
                if g.limit { " (limited)" } else { "" },
                g.album.map(|(a, _)| format!(", album {a:.2} LUFS")).unwrap_or_default()
            );
        }
        for w in &report.warnings {
            println!("warning: {w}");
        }
        for o in &report.outputs {
            let status = match &o.status {
                OutputStatus::Written => "written".to_string(),
                OutputStatus::Skipped(r) => format!("skipped ({r})"),
                OutputStatus::Failed(e) => format!("FAILED: {e}"),
                OutputStatus::Cancelled => "cancelled".to_string(),
            };
            let exact = match o.bit_exact {
                Some(true) => ", verified bit-exact",
                Some(false) => ", NOT bit-exact",
                None if o.frames_verified.is_some() => ", length verified",
                None => "",
            };
            println!(
                "  -> {} [{} {}{} {} Hz] {} frames{}: {}",
                o.path.display(),
                o.format.map(|f| f.name()).unwrap_or("?"),
                o.codec,
                o.bits.map(|b| format!(" {}", b.label())).unwrap_or_default(),
                o.sample_rate,
                o.frames_written,
                exact,
                status
            );
            if !o.processing.is_empty() {
                println!("     dsp: {}", o.processing.join(" | "));
            }
            for w in &o.warnings {
                println!("     warning: {w}");
            }
        }
        println!(
            "decoded {} frames in {} pass(es), {:.2}s ({:.0}x realtime)",
            report.frames_decoded,
            report.decode_passes,
            report.elapsed_s,
            report.realtime_factor()
        );
    }
}

fn one_path(rest: &[String]) -> Result<PathBuf, String> {
    match rest {
        [p] => Ok(PathBuf::from(p)),
        _ => Err("expected exactly one file path".into()),
    }
}

fn cmd_info(rest: &[String]) -> Result<u8, String> {
    let p = one_path(rest)?;
    let d = bounce_codec::Decoder::open(&p, None).map_err(|e| e.to_string())?;
    let i = d.info();
    println!("file:        {}", p.display());
    println!("container:   {}", i.format);
    println!("codec:       {} ({})", i.codec, if i.is_lossless { "lossless" } else if i.is_lossy { "lossy" } else { "pcm/other" });
    println!("rate:        {} Hz", i.sample_rate);
    println!("channels:    {} (mask 0x{:x})", i.channels, i.channel_mask);
    println!("bits:        {}", i.bits_per_raw);
    println!("frames:      {}", i.total_frames.map(|f| f.to_string()).unwrap_or_else(|| "unknown".into()));
    println!("bit rate:    {} b/s", i.bit_rate);
    println!("audio streams in file: {}", i.audio_stream_count);
    Ok(0)
}

fn cmd_analyze(rest: &[String]) -> Result<u8, String> {
    let mut path = None;
    let mut stream = None;
    let mut as_json = false;
    let mut it = rest.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--json" => as_json = true,
            "--stream" => stream = Some(it.next().ok_or("--stream needs a number")?.parse().map_err(|_| "--stream needs a number")?),
            s if s.starts_with('-') => return Err(format!("unknown option '{s}'")),
            s => path = Some(PathBuf::from(s)),
        }
    }
    let p = path.ok_or("analyze needs a file")?;
    let d = bounce_core::diagnose(&p, stream, &JobControl::default())?;
    let b = &d.bandwidth;
    if as_json {
        println!("{}", json::diagnostics(&p, &d));
        return Ok(0);
    }
    println!("file:          {}", p.display());
    println!("source:        {} / {}, {} Hz, {} ch", d.source.format, d.source.codec, d.source.sample_rate, d.source.channels);
    println!("loudness:      {:.2} LUFS integrated, {:.2} LUFS momentary max", d.integrated_lufs, d.momentary_max_lufs);
    println!("true peak:     {:.2} dBTP (8x oversampled)", d.true_peak_dbtp);
    println!("clipping:      {} clipped runs ({} samples), {} inter-sample overs", d.clip.clipped_runs, d.clip.clipped_samples, d.clip.isp_events);
    println!(
        "bandwidth:     {:?}{}",
        b.verdict,
        b.cutoff_hz.map(|c| format!(" - brickwall at {:.1} kHz ({})", c / 1000.0, b.source_class.clone().unwrap_or_default())).unwrap_or_default()
    );
    println!(
        "  evidence:    slope {:.0} dB/oct, depth {:.1} dB, floor-flatness {:.1} dB, alive {:.1} dB, frame consistency {:.0}%  [cliff {} depth {} floor {} alive {} consistent {}]",
        b.slope_db_oct,
        b.depth_db,
        b.flatness_db,
        b.alive_db,
        b.consistency * 100.0,
        b.conditions[0],
        b.conditions[1],
        b.conditions[2],
        b.conditions[3],
        b.conditions[4]
    );
    if d.source.is_lossy {
        println!("note:          the source codec itself is lossy; converting it to a lossless format only makes it bigger");
    }
    Ok(0)
}

fn cmd_streams(rest: &[String]) -> Result<u8, String> {
    let p = one_path(rest)?;
    let list = bounce_codec::probe_streams(&p).map_err(|e| e.to_string())?;
    let mut ord = 0;
    for s in &list {
        if s.is_audio {
            println!(
                "audio #{ord}  (stream {})  {}  {} Hz  {} ch  {} kb/s  lang={} title={}",
                s.stream_index,
                s.codec,
                s.sample_rate,
                s.channels,
                s.bit_rate / 1000,
                if s.language.is_empty() { "-" } else { &s.language },
                if s.title.is_empty() { "-" } else { &s.title }
            );
            ord += 1;
        } else {
            println!("other     (stream {})  {}", s.stream_index, s.codec);
        }
    }
    Ok(0)
}

fn cmd_libs() -> Result<u8, String> {
    let r = bounce_codec::lib_report();
    println!("avutil   {}  {}", bounce_codec::version_string(r.avutil_version), r.avutil_license);
    println!("avcodec  {}  {}", bounce_codec::version_string(r.avcodec_version), r.avcodec_license);
    println!("avformat {}  {}", bounce_codec::version_string(r.avformat_version), r.avformat_license);
    println!("native aac encoder: {}", if bounce_codec::NATIVE_AAC { "included (ffmpeg-aac)" } else { "not included (os-aac-only)" });
    for enc in ["flac", "alac", "wavpack", "libmp3lame", "aac", "aac_mf", "libopus", "libvorbis", "ac3"] {
        println!("  encoder {enc:<11} {}", if bounce_codec::has_encoder(enc) { "yes" } else { "no" });
    }
    let w = bounce_codec::runtime_licence_warnings();
    if w.is_empty() {
        println!("license check: pure LGPL-2.1+ (OK to redistribute)");
    } else {
        for x in w {
            println!("WARNING: {x}");
        }
    }
    Ok(0)
}
