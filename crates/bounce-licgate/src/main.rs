// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `bounce-licgate <dir>`: exit 0 if the libav* DLLs in <dir> are pure LGPL-2.1+, exit 1 otherwise.

fn main() {
    let dir = std::env::args().nth(1).unwrap_or_else(|| {
        eprintln!("usage: bounce-licgate <dir-with-avcodec-dll>");
        std::process::exit(2)
    });
    let report = match bounce_licgate::load_report(std::path::Path::new(&dir)) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("licgate: {e}");
            std::process::exit(2)
        }
    };
    println!("avutil   : {}", report.avutil_license);
    println!("avcodec  : {}", report.avcodec_license);
    println!("avformat : {}", report.avformat_license);
    let v = bounce_licgate::evaluate(&report);
    if v.is_empty() {
        println!("LICGATE PASS: pure {}", bounce_licgate::REQUIRED_LICENSE);
    } else {
        for x in &v {
            println!("VIOLATION: {x}");
        }
        println!("LICGATE FAIL: {} violation(s)", v.len());
        std::process::exit(1);
    }
}
