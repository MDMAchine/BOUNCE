// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! JNI stub surface used by the Android BounceService (SPEC.md:45). These exports take no JNIEnv
//! calls, so they can be exercised on the host with null pointers.

use std::ptr::null_mut;

use bounce_core_ffi::android::{
    convert_job,
    Java_com_mdmachine_bounce_BounceNative_nativeAbiVersion as abi,
    Java_com_mdmachine_bounce_BounceNative_nativeConvert as native_convert,
    Java_com_mdmachine_bounce_BounceNative_nativeEngineKind as kind, ABI_VERSION,
};
#[cfg(feature = "engine")]
use bounce_core_ffi::android::ENGINE_FFMPEG;
#[cfg(not(feature = "engine"))]
use bounce_core_ffi::android::ENGINE_STUB;

#[test]
fn jni_stub_reports_abi_and_engine_kind() {
    let a = abi(null_mut(), null_mut());
    let k = kind(null_mut(), null_mut());
    println!("abi={a} kind={k}");
    assert_eq!(a, ABI_VERSION);
    assert_eq!(a, 1);
    #[cfg(feature = "engine")]
    assert_eq!(k, ENGINE_FFMPEG);
    #[cfg(not(feature = "engine"))]
    assert_eq!(k, ENGINE_STUB);
}

#[test]
fn jni_native_convert_null_env_is_safe_and_validates_args() {
    let p = unsafe { native_convert(null_mut(), null_mut(), null_mut(), null_mut()) };
    assert!(p.is_null());
    assert!(convert_job("", "flac").is_err());
    assert!(convert_job("a.wav", "").is_err());
}
