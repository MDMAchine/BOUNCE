// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `bounce-licgate [<dir>] [--notices <THIRD_PARTY_NOTICES.md>]`: exit 0 if the libav* DLLs in <dir>
//! are pure LGPL-2.1+ and the notices file (when given) carries every required third-party notice,
//! exit 1 on any violation (a missing notices file is a violation), exit 2 on usage / load errors.

const USAGE: &str = "usage: bounce-licgate [<dir-with-avcodec-dll>] [--notices <THIRD_PARTY_NOTICES.md>]";

fn main() {
    let mut dir: Option<String> = None;
    let mut notices: Option<String> = None;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        if a == "--notices" {
            notices = Some(args.next().unwrap_or_else(|| {
                eprintln!("{USAGE}");
                std::process::exit(2)
            }));
        } else if dir.is_none() && !a.starts_with("--") {
            dir = Some(a);
        } else {
            eprintln!("licgate: unexpected argument {a}\n{USAGE}");
            std::process::exit(2);
        }
    }
    if dir.is_none() && notices.is_none() {
        eprintln!("{USAGE}");
        std::process::exit(2);
    }

    let mut v = Vec::new();
    if let Some(dir) = &dir {
        let report = match bounce_licgate::load_report(std::path::Path::new(dir)) {
            Ok(r) => r,
            Err(e) => {
                eprintln!("licgate: {e}");
                std::process::exit(2)
            }
        };
        println!("avutil   : {}", report.avutil_license);
        println!("avcodec  : {}", report.avcodec_license);
        println!("avformat : {}", report.avformat_license);
        v.extend(bounce_licgate::evaluate(&report));
    }
    if let Some(n) = &notices {
        println!("notices  : {n}");
        v.extend(bounce_licgate::check_notices_file(std::path::Path::new(n)));
    }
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
