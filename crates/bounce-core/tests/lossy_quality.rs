// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Slice 1b teeth: every lossy encoder really encodes audio. A -6 dBFS 1 kHz tone must come back
//! (oracle decode) within +/- 0.2 dB with THD+N below -45 dB, and CBR files must land within 10% of the
//! requested bitrate.

use bounce_core::{run, AacEncoder, Format, Job, JobControl, OutputSpec, OutputStatus, Overwrite, Verify};
use bounce_testkit::{db, measure, oracle, scratch_dir, signal, wav};

#[test]
fn lossy_tone_fidelity_and_bitrate() {
    let dir = scratch_dir("lossy_quality");
    struct C {
        name: &'static str,
        sr: u32,
        format: Format,
        bitrate: Option<u64>,
        vbr: Option<f64>,
        aac: AacEncoder,
        cbr: bool,
    }
    let cases = [
        C { name: "mp3_cbr320", sr: 44100, format: Format::Mp3, bitrate: Some(320_000), vbr: None, aac: AacEncoder::Auto, cbr: true },
        C { name: "mp3_vbr_v2", sr: 44100, format: Format::Mp3, bitrate: None, vbr: Some(2.0), aac: AacEncoder::Auto, cbr: false },
        C { name: "aac_native_256", sr: 44100, format: Format::Aac, bitrate: Some(256_000), vbr: None, aac: AacEncoder::Native, cbr: false },
        C { name: "aac_mf_192", sr: 48000, format: Format::Aac, bitrate: Some(192_000), vbr: None, aac: AacEncoder::Os, cbr: true },
        C { name: "opus_160", sr: 48000, format: Format::Opus, bitrate: Some(160_000), vbr: None, aac: AacEncoder::Auto, cbr: false },
        C { name: "vorbis_q6", sr: 44100, format: Format::Vorbis, bitrate: None, vbr: Some(6.0), aac: AacEncoder::Auto, cbr: false },
        C { name: "ac3_384", sr: 48000, format: Format::Ac3, bitrate: Some(384_000), vbr: None, aac: AacEncoder::Auto, cbr: true },
    ];
    let secs = 4.0;
    let mut fails = Vec::new();
    println!("{:<16} {:>10} {:>10} {:>12}", "case", "level dB", "THD+N dB", "kb/s (want)");
    for c in &cases {
        let n = (c.sr as f64 * secs) as usize;
        let tone = signal::sine(n, c.sr as f64, 1000.0, 0.5, 0.0);
        let mut t = vec![tone.clone(), tone];
        t.iter_mut().for_each(|p| signal::quantize_int(p, 24));
        let src = dir.join(format!("tone_{}.wav", c.sr));
        wav::write_wav(&src, c.sr, &t, wav::WavSample::Int(24));
        let mut o = OutputSpec::new(dir.join(format!("{}.{}", c.name, c.format.ext())));
        o.format = Some(c.format);
        o.bitrate = c.bitrate;
        o.vbr_quality = c.vbr;
        o.aac = c.aac;
        let job = Job { input: src, outputs: vec![o.clone()], overwrite: Overwrite::Replace, verify: Verify::Length, ..Default::default() };
        let r = run(&job, &JobControl::default()).unwrap();
        if r.outputs[0].status != OutputStatus::Written {
            println!("{:<16} FAILED {:?}", c.name, r.outputs[0].status);
            fails.push(format!("{}: {:?}", c.name, r.outputs[0].status));
            continue;
        }
        let dec = oracle::decode(&o.path, 2);
        let mid = &dec[0][dec[0].len() / 4..dec[0].len() * 3 / 4];
        let level = db(measure::tone_amplitude(mid, c.sr as f64, 1000.0) / 0.5);
        let thdn = measure::thdn_db(mid, c.sr as f64, 1000.0, 20.0, 16000.0);
        let kbps = std::fs::metadata(&o.path).unwrap().len() as f64 * 8.0 / secs / 1000.0;
        let want = c.bitrate.map(|b| b as f64 / 1000.0);
        println!("{:<16} {:>10.3} {:>10.1} {:>7.1} ({})", c.name, level, thdn, kbps, want.map(|w| format!("{w:.0}")).unwrap_or("vbr".into()));
        if level.abs() > 0.2 {
            fails.push(format!("{}: level {level:.3} dB", c.name));
        }
        if thdn > -45.0 {
            fails.push(format!("{}: THD+N {thdn:.1} dB", c.name));
        }
        if let (true, Some(w)) = (c.cbr, want) {
            if (kbps - w).abs() / w > 0.10 {
                fails.push(format!("{}: {kbps:.1} kb/s vs {w}", c.name));
            }
        }
    }
    assert!(fails.is_empty(), "lossy failures:\n{}", fails.join("\n"));
}
