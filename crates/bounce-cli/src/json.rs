// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Minimal JSON writer for `--json` reports (no third-party crates).

use bounce_core::{JobReport, OutputStatus};

pub fn esc(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + 2);
    o.push('"');
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            '\r' => o.push_str("\\r"),
            '\t' => o.push_str("\\t"),
            c if (c as u32) < 0x20 => o.push_str(&format!("\\u{:04x}", c as u32)),
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

/// JSON has no -inf/NaN: silent sources report null.
fn num(v: f64) -> String {
    if v.is_finite() {
        format!("{v:.3}")
    } else {
        "null".into()
    }
}

fn opt<T: ToString>(v: Option<T>) -> String {
    v.map(|x| x.to_string()).unwrap_or_else(|| "null".into())
}

fn strs(v: &[String]) -> String {
    format!("[{}]", v.iter().map(|s| esc(s)).collect::<Vec<_>>().join(","))
}

pub fn report(r: &JobReport) -> String {
    let src = match &r.source {
        Some(s) => format!(
            "{{\"format\":{},\"codec\":{},\"sample_rate\":{},\"channels\":{},\"bits\":{},\"lossy\":{},\"frames\":{}}}",
            esc(&s.format),
            esc(&s.codec),
            s.sample_rate,
            s.channels,
            s.bits_per_raw,
            s.is_lossy,
            opt(s.total_frames)
        ),
        None => "null".into(),
    };
    let outs: Vec<String> = r
        .outputs
        .iter()
        .map(|o| {
            let (status, detail) = match &o.status {
                OutputStatus::Written => ("written", String::new()),
                OutputStatus::Skipped(s) => ("skipped", s.clone()),
                OutputStatus::Failed(s) => ("failed", s.clone()),
                OutputStatus::Cancelled => ("cancelled", String::new()),
            };
            format!(
                "{{\"path\":{},\"format\":{},\"codec\":{},\"bits\":{},\"sample_rate\":{},\"status\":{},\"detail\":{},\"frames_written\":{},\"frames_verified\":{},\"bit_exact\":{},\"clipped_samples\":{},\"processing\":{},\"warnings\":{}}}",
                esc(&o.path.to_string_lossy()),
                o.format.map(|f| esc(f.name())).unwrap_or_else(|| "null".into()),
                esc(&o.codec),
                o.bits.map(|b| esc(b.label())).unwrap_or_else(|| "null".into()),
                o.sample_rate,
                esc(status),
                esc(&detail),
                o.frames_written,
                opt(o.frames_verified),
                opt(o.bit_exact),
                o.clipped_samples,
                strs(&o.processing),
                strs(&o.warnings)
            )
        })
        .collect();
    let loud = match &r.loudness {
        Some(g) => format!(
            "{{\"source_lufs\":{},\"source_tp_dbtp\":{},\"gain_db\":{:.3},\"limited\":{},\"out_lufs\":{},\"out_tp_dbtp\":{},\"album_lufs\":{}}}",
            num(g.source_lufs),
            num(g.source_tp_dbtp),
            g.gain_db,
            g.limit,
            num(g.out_lufs),
            num(g.out_tp_dbtp),
            g.album.map(|a| num(a.0)).unwrap_or_else(|| "null".into())
        ),
        None => "null".into(),
    };
    format!(
        "{{\"input\":{},\"source\":{},\"frames_decoded\":{},\"decode_passes\":{},\"decode_errors\":{},\"elapsed_s\":{:.4},\"realtime_factor\":{:.1},\"ok\":{},\"loudness\":{},\"warnings\":{},\"outputs\":[{}]}}",
        esc(&r.input.to_string_lossy()),
        src,
        r.frames_decoded,
        r.decode_passes,
        r.decode_errors,
        r.elapsed_s,
        r.realtime_factor(),
        r.ok(),
        loud,
        strs(&r.warnings),
        outs.join(",")
    )
}
