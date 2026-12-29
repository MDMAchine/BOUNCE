// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! JNI exports for `com.mdmachine.bounce.BounceNative` (SPEC.md:45). Only `BounceService` calls
//! these; the Flutter UI never touches the engine directly (SPEC.md:53).

use std::ffi::{c_char, c_void, CStr, CString};
use std::panic::{catch_unwind, AssertUnwindSafe};

/// Bumped when the JNI surface changes shape; Kotlin checks it after `loadLibrary`.
pub const ABI_VERSION: i32 = 1;
/// `nativeEngineKind` values.
pub const ENGINE_STUB: i32 = 0;
pub const ENGINE_FFMPEG: i32 = 1;

/// Minimal JNI vtable access (standard JNI 1.1+ indices: NewStringUTF=167,
/// GetStringUTFChars=169, ReleaseStringUTFChars=170). Avoids external crate dependencies
/// so offline Android cross-builds stay self-contained.
const JNI_NEW_STRING_UTF: usize = 167;
const JNI_GET_STRING_UTF_CHARS: usize = 169;
const JNI_RELEASE_STRING_UTF_CHARS: usize = 170;

type NewStringUtfFn = unsafe extern "system" fn(*mut c_void, *const c_char) -> *mut c_void;
type GetStringUtfCharsFn = unsafe extern "system" fn(*mut c_void, *mut c_void, *mut u8) -> *const c_char;
type ReleaseStringUtfCharsFn = unsafe extern "system" fn(*mut c_void, *mut c_void, *const c_char);

unsafe fn jstring_to_rust(env: *mut c_void, s: *mut c_void) -> Result<String, String> {
    if env.is_null() || s.is_null() {
        return Err("null JNI string".into());
    }
    let vtable = *(env as *const *const *const c_void);
    let get_utf: GetStringUtfCharsFn = std::mem::transmute(*vtable.add(JNI_GET_STRING_UTF_CHARS));
    let rel_utf: ReleaseStringUtfCharsFn = std::mem::transmute(*vtable.add(JNI_RELEASE_STRING_UTF_CHARS));
    let ptr = get_utf(env, s, std::ptr::null_mut());
    if ptr.is_null() {
        return Err("GetStringUTFChars returned null".into());
    }
    let out = CStr::from_ptr(ptr).to_string_lossy().into_owned();
    rel_utf(env, s, ptr);
    Ok(out)
}

unsafe fn rust_to_jstring(env: *mut c_void, s: &str) -> *mut c_void {
    if env.is_null() {
        return std::ptr::null_mut();
    }
    let vtable = *(env as *const *const *const c_void);
    let new_utf: NewStringUtfFn = std::mem::transmute(*vtable.add(JNI_NEW_STRING_UTF));
    let cstr = CString::new(s.replace('\0', "")).unwrap_or_default();
    new_utf(env, cstr.as_ptr())
}

/// Pure-Rust conversion/analysis entrypoint called by `nativeConvert`.
/// Under `--features engine`, runs `bounce_core::engine::run` (or `diagnose` for `analyze`).
/// Under `--no-default-features` (stub build), returns a clear diagnostic error.
pub fn convert_job(input: &str, preset_id: &str) -> Result<String, String> {
    if input.trim().is_empty() {
        return Err("empty input path".into());
    }
    if preset_id.trim().is_empty() {
        return Err("empty preset id".into());
    }
    #[cfg(feature = "engine")]
    {
        use std::path::Path;
        use bounce_core::engine::{run, JobControl};
        use bounce_core::preset::{PresetStore, ANALYZE};

        let store = PresetStore::builtin_only();
        let preset = store.get(preset_id).ok_or_else(|| format!("unknown preset '{preset_id}'"))?;
        let ctl = JobControl::default();
        if preset.id == ANALYZE {
            bounce_core::diagnose::diagnose(Path::new(input), None, &ctl)?;
            return Ok("ok".into());
        }
        run(&preset.job_for(Path::new(input)), &ctl).map_err(|e| e.to_string())?;
        Ok("ok".into())
    }
    #[cfg(not(feature = "engine"))]
    {
        Err(format!("stub engine: FFmpeg not linked in this build (preset={preset_id})"))
    }
}

/// `external fun nativeAbiVersion(): Int`
#[no_mangle]
pub extern "system" fn Java_com_mdmachine_bounce_BounceNative_nativeAbiVersion(
    _env: *mut c_void,
    _class: *mut c_void,
) -> i32 {
    ABI_VERSION
}

/// `external fun nativeEngineKind(): Int`.
#[no_mangle]
pub extern "system" fn Java_com_mdmachine_bounce_BounceNative_nativeEngineKind(
    _env: *mut c_void,
    _class: *mut c_void,
) -> i32 {
    #[cfg(feature = "engine")]
    {
        ENGINE_FFMPEG
    }
    #[cfg(not(feature = "engine"))]
    {
        ENGINE_STUB
    }
}

/// `external fun nativeConvert(input: String, preset: String): String`
/// Returns `"ok"` on success, or `"err:<message>"` on failure. Never panics across JNI.
#[no_mangle]
pub unsafe extern "system" fn Java_com_mdmachine_bounce_BounceNative_nativeConvert(
    env: *mut c_void,
    _class: *mut c_void,
    j_input: *mut c_void,
    j_preset: *mut c_void,
) -> *mut c_void {
    if env.is_null() {
        return std::ptr::null_mut();
    }
    let result = catch_unwind(AssertUnwindSafe(|| {
        let input = jstring_to_rust(env, j_input)?;
        let preset = jstring_to_rust(env, j_preset)?;
        convert_job(&input, &preset)
    }));
    let reply = match result {
        Ok(Ok(s)) => s,
        Ok(Err(e)) => format!("err:{e}"),
        Err(_) => "err:internal panic in nativeConvert".into(),
    };
    rust_to_jstring(env, &reply)
}
