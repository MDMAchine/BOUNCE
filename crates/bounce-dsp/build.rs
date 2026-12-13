// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Links libsoxr DYNAMICALLY (soxr.dll, LGPL-2.1+) through its import library.
fn main() {
    let deps = std::env::var("BOUNCE_DEPS_DIR").expect("BOUNCE_DEPS_DIR");
    println!("cargo:rerun-if-env-changed=BOUNCE_DEPS_DIR");
    println!("cargo:rustc-link-search=native={deps}/lib");
    println!("cargo:rustc-link-lib=dylib=soxr");
}
