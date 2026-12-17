// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

package com.mdmachine.bounce

/** JNI surface of libbounce_core_ffi.so (crates/bounce-ffi/src/android.rs). Only BounceService calls it. */
object BounceNative {
    const val ENGINE_STUB = 0
    const val ENGINE_FFMPEG = 1

    private val loadError: Throwable? =
        try {
            System.loadLibrary("bounce_core_ffi")
            null
        } catch (t: Throwable) {
            t
        }

    @JvmStatic external fun nativeAbiVersion(): Int
    @JvmStatic external fun nativeEngineKind(): Int

    /** One line for the UI and logcat, e.g. "abi=1 engine=stub". Never throws. */
    fun describe(): String {
        loadError?.let { return "engine not loaded: ${it.message}" }
        return try {
            val kind = when (nativeEngineKind()) {
                ENGINE_STUB -> "stub"
                ENGINE_FFMPEG -> "ffmpeg"
                else -> "unknown"
            }
            "abi=${nativeAbiVersion()} engine=$kind"
        } catch (t: Throwable) {
            "engine call failed: $t"
        }
    }
}
