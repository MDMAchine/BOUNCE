// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `libbounce_core_ffi`: the C ABI for the Windows Flutter UI (`engine`, default feature) and the
//! JNI surface for the Android `BounceService` (`android`, always built).

#[cfg(feature = "engine")]
mod engine;
#[cfg(feature = "engine")]
pub use engine::*;

pub mod android;
