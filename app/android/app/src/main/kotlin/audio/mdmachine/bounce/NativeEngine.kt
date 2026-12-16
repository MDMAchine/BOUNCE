package audio.mdmachine.bounce

import audio.mdmachine.bounce.queue.Engine
import audio.mdmachine.bounce.queue.Job
import audio.mdmachine.bounce.queue.JobResult

/**
 * Engine backed by the Rust core (libbounce_core_ffi.so in jniLibs). Until the NDK .so
 * build and the JNI surface land (SPEC.md Slice 4), loading fails and every job fails
 * with a clear message instead of pretending to convert.
 */
class NativeEngine : Engine {
    private val loadError: String? = try {
        System.loadLibrary("bounce_core_ffi"); null
    } catch (e: UnsatisfiedLinkError) {
        "BOUNCE engine library is not bundled in this build (${e.message})"
    }

    override fun convert(job: Job, shouldStop: () -> Boolean): JobResult {
        loadError?.let { return JobResult.Failed(it) }
        return JobResult.Failed("JNI convert surface not wired yet")
    }
}
