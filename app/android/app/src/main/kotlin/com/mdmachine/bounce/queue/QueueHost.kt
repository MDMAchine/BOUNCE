// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

package com.mdmachine.bounce.queue

/** What the foreground notification shows. [resumable] = tapping it sends ACTION_RESUME. */
data class Status(val text: String, val resumable: Boolean)

/** Why the queue is held. Null = free to run. */
enum class PauseReason { USER, TIMEOUT, RESTORED }

/**
 * The queue logic BounceService drives, kept free of Android imports so it is JVM-tested.
 *
 * - [start] restores the journal once. Jobs left over from a killed process are held
 *   ([PauseReason.RESTORED]) until the user taps resume; they never auto-run on app open.
 * - [enqueue] adds a batch and starts the worker unless the queue is held.
 * - [pause] / [onTimeout] soft-stop: the running job stops at its next chunk and is re-queued.
 * - [resume] clears the hold and restarts the worker from the journal state.
 *
 * [launch] runs the worker loop off the caller's thread (single-thread executor on device,
 * inline in tests). [onIdle] fires every time the worker exits (queue drained, paused or timed
 * out), so the service can leave the foreground; [status] tells it whether to keep a resume note.
 */
class QueueHost(
    private val queue: BatchQueue,
    private val engine: Engine,
    private val launch: (Runnable) -> Unit,
    private val onStatus: (Status) -> Unit = {},
    private val onIdle: () -> Unit = {},
) {
    private val lock = Any()
    private var restored = false
    @Volatile var running = false
        private set
    @Volatile var pauseReason: PauseReason? = null
        private set

    fun start() {
        synchronized(lock) {
            if (restored) return
            restored = true
            queue.restore()
            if (queue.pendingCount() > 0) {
                pauseReason = PauseReason.RESTORED
                queue.softStop()
            }
        }
        onStatus(status())
    }

    fun enqueue(inputs: List<String>, preset: String): Int {
        start()
        val batch = queue.enqueue(inputs, preset)
        if (pauseReason == null) kick() else onStatus(status())
        return batch
    }

    fun pause() = hold(PauseReason.USER)

    /** Android 15 FGS time limit (Service.onTimeout): soft-stop now, journal keeps the rest. */
    fun onTimeout() = hold(PauseReason.TIMEOUT)

    fun resume() {
        start()
        synchronized(lock) {
            pauseReason = null
            queue.resume()
        }
        kick()
        if (!running) onStatus(status())
    }

    fun snapshot(): List<Map<String, Any?>> = queue.snapshot().map {
        mapOf("id" to it.id, "batch" to it.batch, "input" to it.input, "preset" to it.preset, "state" to it.state.name, "error" to it.error)
    }

    fun status(): Status {
        val left = queue.pendingCount()
        return when (pauseReason) {
            PauseReason.TIMEOUT -> Status("Time limit reached: $left left. Tap to resume", true)
            PauseReason.USER, PauseReason.RESTORED -> Status("Paused: $left left. Tap to resume", left > 0)
            null -> if (running && left > 0) Status("Converting: $left left", false) else Status("Queue idle", false)
        }
    }

    /** MethodChannel surface: enqueue {inputs, preset} -> batch id, snapshot -> jobs, pause, resume, status. */
    fun handle(method: String, args: Map<String, Any?>?): Any? = when (method) {
        "enqueue" -> {
            @Suppress("UNCHECKED_CAST")
            val inputs = (args?.get("inputs") as? List<Any?>)?.mapNotNull { it?.toString() }
                ?: throw IllegalArgumentException("enqueue needs inputs")
            enqueue(inputs, args["preset"]?.toString() ?: throw IllegalArgumentException("enqueue needs preset"))
        }
        "snapshot" -> snapshot()
        "pause" -> { pause(); null }
        "resume" -> { resume(); null }
        "status" -> status().let { mapOf("text" to it.text, "resumable" to it.resumable, "running" to running, "paused" to pauseReason?.name) }
        else -> throw UnsupportedOperationException(method)
    }

    private fun hold(reason: PauseReason) {
        synchronized(lock) {
            pauseReason = reason
            queue.softStop()
        }
        if (!running) onStatus(status())
    }

    private fun kick() {
        synchronized(lock) {
            if (running || pauseReason != null || queue.pendingCount() == 0) return
            running = true
        }
        launch(Runnable { loop() })
    }

    private fun loop() {
        try {
            queue.runAll(engine) { onStatus(status()) }
        } finally {
            val again = synchronized(lock) {
                running = false
                // A batch enqueued while runAll was returning would otherwise sit until the next enqueue.
                pauseReason == null && !queue.isStopRequested && queue.pendingCount() > 0
            }
            if (again) {
                kick()
            } else {
                onStatus(status())
                onIdle()
            }
        }
    }
}
