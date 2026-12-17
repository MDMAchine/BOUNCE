// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! JNI stub surface used by the Android BounceService (SPEC.md:45). These exports take no JNIEnv
//! calls, so they can be exercised on the host with null pointers.

use std::ptr::null_mut;

use bounce_core_ffi::android::{
    Java_com_mdmachine_bounce_BounceNative_nativeAbiVersion as abi,
    Java_com_mdmachine_bounce_BounceNative_nativeEngineKind as kind, ABI_VERSION, ENGINE_STUB,
};

#[test]
fn jni_stub_reports_abi_and_stub_engine() {
    let a = abi(null_mut(), null_mut());
    let k = kind(null_mut(), null_mut());
    println!("abi={a} kind={k}");
    assert_eq!(a, ABI_VERSION);
    assert_eq!(a, 1);
    assert_eq!(k, ENGINE_STUB);
}
