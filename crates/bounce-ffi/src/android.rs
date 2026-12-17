// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! JNI exports for `com.mdmachine.bounce.BounceNative` (SPEC.md:45). Only `BounceService` calls
//! these; the Flutter UI never touches the engine directly (SPEC.md:53).
//!
//! Slice 1 is a stub: it proves the .so loads and the symbols resolve. None of these functions
//! touch the `JNIEnv`, so they stay panic-free and callable on the host with null pointers.

use std::ffi::c_void;

/// Bumped when the JNI surface changes shape; Kotlin checks it after `loadLibrary`.
pub const ABI_VERSION: i32 = 1;
/// `nativeEngineKind` values.
pub const ENGINE_STUB: i32 = 0;
pub const ENGINE_FFMPEG: i32 = 1;

/// `external fun nativeAbiVersion(): Int`
#[no_mangle]
pub extern "system" fn Java_com_mdmachine_bounce_BounceNative_nativeAbiVersion(
    _env: *mut c_void,
    _class: *mut c_void,
) -> i32 {
    ABI_VERSION
}

/// `external fun nativeEngineKind(): Int`. Stays `ENGINE_STUB` until the Android FFmpeg build
/// (card 2) wires the real queue in behind JNI.
#[no_mangle]
pub extern "system" fn Java_com_mdmachine_bounce_BounceNative_nativeEngineKind(
    _env: *mut c_void,
    _class: *mut c_void,
) -> i32 {
    ENGINE_STUB
}
