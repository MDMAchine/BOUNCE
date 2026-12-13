// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Compiles the C shim and links libav* DYNAMICALLY (import libs only; LGPL section 6 relinking
//! stays possible by swapping the DLLs). Also copies the runtime DLLs next to test/bin outputs.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};

fn main() {
    let deps = PathBuf::from(
        env::var("BOUNCE_DEPS_DIR").expect("BOUNCE_DEPS_DIR must point at the third_party build prefix"),
    );
    println!("cargo:rerun-if-env-changed=BOUNCE_DEPS_DIR");
    println!("cargo:rerun-if-changed=shim/bounce_av.c");
    println!("cargo:rerun-if-changed=shim/bounce_av.h");

    licence_gate(&deps.join("bin"));

    cc::Build::new()
        .file("shim/bounce_av.c")
        .include(deps.join("include"))
        .warnings(true)
        .flag_if_supported("/W3")
        .compile("bounce_av");

    // Monkey's Audio SDK (BSD-3-Clause): static, through a small C++ shim.
    println!("cargo:rerun-if-changed=shim/bounce_ape.cpp");
    let mut ape = cc::Build::new();
    ape.cpp(true).file("shim/bounce_ape.cpp").include(deps.join("include").join("mac")).warnings(false);
    if cfg!(windows) {
        ape.define("PLATFORM_WINDOWS", None).define("UNICODE", None).define("_UNICODE", None).flag_if_supported("/EHsc");
    }
    ape.compile("bounce_ape");
    println!("cargo:rustc-link-lib=static=MAC");

    println!("cargo:rustc-link-search=native={}", deps.join("bin").display());
    println!("cargo:rustc-link-search=native={}", deps.join("lib").display());
    for lib in ["avformat", "avcodec", "avutil"] {
        println!("cargo:rustc-link-lib=dylib={lib}");
    }
    println!("cargo:include={}", deps.join("include").display());

    copy_runtime_dlls(&deps.join("bin"));
}

/// Build-time assertion: the libav DLLs we are about to link must be pure LGPL-2.1+ and match the
/// selected AAC feature. Any violation FAILS the build (this is the packaging gate).
fn licence_gate(bin: &Path) {
    let report = bounce_licgate::load_report(bin).unwrap_or_else(|e| panic!("licence gate: cannot load libav from {}: {e}", bin.display()));
    let violations = bounce_licgate::evaluate(&report);
    if !violations.is_empty() {
        let list = violations.iter().map(|v| format!("  - {v}")).collect::<Vec<_>>().join("\n");
        panic!("LICENCE GATE FAILED for {}:\n{list}\nBOUNCE only links pure LGPL-2.1+ FFmpeg builds.", bin.display());
    }
    let native = env::var_os("CARGO_FEATURE_FFMPEG_AAC").is_some();
    let os_only = env::var_os("CARGO_FEATURE_OS_AAC_ONLY").is_some();
    if native && os_only {
        panic!("features `ffmpeg-aac` and `os-aac-only` are mutually exclusive (use --no-default-features --features os-aac-only)");
    }
    let has_aac = bounce_licgate::dir_has_encoder(bin, "aac").unwrap_or_else(|e| panic!("licence gate: {e}"));
    if os_only && has_aac {
        panic!("feature `os-aac-only` selected but {} contains FFmpeg's native `aac` encoder; rebuild with build_windows.ps1 -OsAacOnly", bin.display());
    }
    if native && !has_aac {
        panic!("feature `ffmpeg-aac` selected but {} lacks the native `aac` encoder", bin.display());
    }
    println!("cargo:warning=licence gate: {} (native aac: {has_aac})", report.avcodec_license);
}

/// The directory final binaries land in (target/<profile>). Found by walking up from OUT_DIR to the
/// ancestor named after PROFILE, so it works with both the classic and the newer cargo build-dir layouts.
fn profile_dir() -> PathBuf {
    let out = PathBuf::from(env::var("OUT_DIR").unwrap());
    let profile = env::var("PROFILE").unwrap_or_else(|_| "debug".into());
    out.ancestors()
        .find(|p| p.file_name().and_then(|n| n.to_str()) == Some(profile.as_str()))
        .unwrap_or_else(|| out.ancestors().nth(3).unwrap())
        .to_path_buf()
}

fn copy_runtime_dlls(bin: &Path) {
    let prof = profile_dir();
    // Next to bounce-cli.exe etc. (test executables get the DLL dir on PATH from cargo itself).
    let targets = [prof.clone(), prof.join("examples")];
    let Ok(rd) = fs::read_dir(bin) else { return };
    for entry in rd.flatten() {
        let p = entry.path();
        if p.extension().and_then(|e| e.to_str()) != Some("dll") {
            continue;
        }
        for t in &targets {
            let _ = fs::create_dir_all(t);
            let dst = t.join(p.file_name().unwrap());
            let fresh = match (fs::metadata(&p), fs::metadata(&dst)) {
                (Ok(a), Ok(b)) => a.len() == b.len() && a.modified().ok() <= b.modified().ok(),
                _ => false,
            };
            if !fresh {
                let _ = fs::copy(&p, &dst);
            }
        }
    }
}
