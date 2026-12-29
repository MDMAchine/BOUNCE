// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

package com.mdmachine.bounce

import io.flutter.embedding.android.FlutterActivity
import io.flutter.embedding.engine.FlutterEngine
import io.flutter.plugin.common.EventChannel
import io.flutter.plugin.common.MethodChannel

/**
 * Flutter host. The UI reaches the engine only through BounceService (SPEC.md:53).
 * Mutations (start, enqueue, pause, resume) go to the service as intents so they work when
 * it is not running; snapshot and status read the live queue, or the journal when idle.
 */
class MainActivity : FlutterActivity() {
    override fun configureFlutterEngine(flutterEngine: FlutterEngine) {
        super.configureFlutterEngine(flutterEngine)
        MethodChannel(flutterEngine.dartExecutor.binaryMessenger, "com.mdmachine.bounce/service")
            .setMethodCallHandler { call, result ->
                try {
                    when (call.method) {
                        "start" -> { send(BounceService.ACTION_START); result.success(null) }
                        "enqueue" -> {
                            val inputs = call.argument<List<String>>("inputs")
                            val preset = call.argument<String>("preset")
                            if (inputs.isNullOrEmpty() || preset == null) {
                                result.error("bad_args", "enqueue needs inputs and preset", null)
                            } else {
                                send(BounceService.ACTION_ENQUEUE) {
                                    putStringArrayListExtra(BounceService.EXTRA_INPUTS, ArrayList(inputs))
                                    putExtra(BounceService.EXTRA_PRESET, preset)
                                }
                                result.success(null)
                            }
                        }
                        "pause" -> { send(BounceService.ACTION_PAUSE); result.success(null) }
                        "resume" -> { send(BounceService.ACTION_RESUME); result.success(null) }
                        "snapshot", "status" -> result.success(liveOrJournal().handle(call.method, null))
                        "engineInfo" -> result.success(BounceService.engineInfo)
                        else -> result.notImplemented()
                    }
                } catch (t: Throwable) {
                    result.error("${call.method}_failed", t.toString(), null)
                }
            }

        EventChannel(flutterEngine.dartExecutor.binaryMessenger, "com.mdmachine.bounce/events")
            .setStreamHandler(object : EventChannel.StreamHandler {
                private var listener: ((Map<String, Any?>) -> Unit)? = null

                override fun onListen(arguments: Any?, events: EventChannel.EventSink) {
                    val cb: (Map<String, Any?>) -> Unit = { payload -> events.success(payload) }
                    listener = cb
                    BounceService.addEventListener(cb)
                    // Emit current state immediately (live service or restored journal).
                    val h = liveOrJournal()
                    events.success(
                        mapOf(
                            "status" to h.handle("status", null),
                            "jobs" to h.snapshot(),
                        )
                    )
                }

                override fun onCancel(arguments: Any?) {
                    listener?.let { BounceService.removeEventListener(it) }
                    listener = null
                }
            })
    }

    private fun send(action: String, extras: android.content.Intent.() -> Unit = {}) {
        startForegroundService(BounceService.intent(this, action).apply(extras))
    }

    /** Read-only view of the journal when the service is not running (never runs jobs). */
    private fun liveOrJournal(): com.mdmachine.bounce.queue.QueueHost =
        BounceService.host ?: com.mdmachine.bounce.queue.QueueHost(
            com.mdmachine.bounce.queue.BatchQueue(com.mdmachine.bounce.queue.FileJournal(BounceService.journalFile(this))),
            object : com.mdmachine.bounce.queue.Engine {
                override fun convert(job: com.mdmachine.bounce.queue.Job, shouldStop: () -> Boolean) =
                    com.mdmachine.bounce.queue.JobResult.Stopped
            },
            launch = {},
        ).also { it.start() }
}
