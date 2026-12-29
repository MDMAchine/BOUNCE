// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

package com.mdmachine.bounce

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.os.Build
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.util.Log
import com.mdmachine.bounce.queue.BatchQueue
import com.mdmachine.bounce.queue.Engine
import com.mdmachine.bounce.queue.FileJournal
import com.mdmachine.bounce.queue.Job
import com.mdmachine.bounce.queue.JobResult
import com.mdmachine.bounce.queue.QueueHost
import com.mdmachine.bounce.queue.ServiceType
import com.mdmachine.bounce.queue.Status
import java.io.File
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.ExecutorService
import java.util.concurrent.Executors

/**
 * Foreground service that owns the engine through JNI and the batch queue, so the queue
 * survives the Flutter UI dying (SPEC.md:45). Type mediaProcessing on API 35+, dataSync below.
 * All queue logic lives in [QueueHost]; this class only maps intents, the notification and
 * the FGS lifecycle onto it.
 */
class BounceService : Service() {
    companion object {
        private const val TAG = "BounceService"
        private const val CHANNEL = "bounce_queue"
        private const val NOTE_ID = 1

        const val ACTION_START = "com.mdmachine.bounce.START"
        const val ACTION_ENQUEUE = "com.mdmachine.bounce.ENQUEUE"
        const val ACTION_PAUSE = "com.mdmachine.bounce.PAUSE"
        const val ACTION_RESUME = "com.mdmachine.bounce.RESUME"
        const val EXTRA_INPUTS = "inputs"
        const val EXTRA_PRESET = "preset"

        /** Null until the service has created and probed the engine. */
        @Volatile
        var engineInfo: String? = null
            private set

        /** Live queue while the service exists; MainActivity reads snapshot/status through it. */
        @Volatile
        var host: QueueHost? = null
            private set

        private val eventListeners = CopyOnWriteArrayList<(Map<String, Any?>) -> Unit>()

        fun addEventListener(listener: (Map<String, Any?>) -> Unit) {
            eventListeners += listener
        }

        fun removeEventListener(listener: (Map<String, Any?>) -> Unit) {
            eventListeners -= listener
        }

        fun journalFile(ctx: Context) = File(ctx.filesDir, "queue/queue.journal")

        fun intent(ctx: Context, action: String) = Intent(ctx, BounceService::class.java).setAction(action)
    }

    private lateinit var worker: ExecutorService
    private var inForeground = false
    private val main = Handler(Looper.getMainLooper())

    /** Executes real native conversion/analysis jobs through libbounce_core_ffi.so via JNI. */
    private class NativeEngine : Engine {
        override fun convert(job: Job, shouldStop: () -> Boolean): JobResult {
            if (shouldStop()) return JobResult.Stopped
            return BounceNative.convert(job.input, job.preset)
        }
    }

    override fun onCreate() {
        super.onCreate()
        val info = BounceNative.describe()
        engineInfo = info
        Log.i(TAG, "engine $info")
        getSystemService(NotificationManager::class.java).createNotificationChannel(
            NotificationChannel(CHANNEL, "BOUNCE queue", NotificationManager.IMPORTANCE_LOW)
        )
        worker = Executors.newSingleThreadExecutor()
        host = QueueHost(
            BatchQueue(FileJournal(journalFile(this))),
            NativeEngine(),
            launch = { worker.execute(it) },
            onStatus = { s ->
                post(s)
                emitEvent(s)
            },
            onIdle = { main.post { leave(null) } },
        )
    }

    private fun emitEvent(s: Status) {
        val h = host ?: return
        val payload = mapOf(
            "status" to mapOf(
                "text" to s.text,
                "resumable" to s.resumable,
                "running" to h.running,
                "paused" to h.pauseReason?.name,
            ),
            "jobs" to h.snapshot(),
        )
        main.post {
            for (listener in eventListeners) {
                listener(payload)
            }
        }
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        val h = host ?: return START_NOT_STICKY
        // startForegroundService() demands startForeground() within seconds on every start.
        goForeground(h.status())
        when (intent?.action) {
            ACTION_ENQUEUE -> {
                val inputs = intent.getStringArrayListExtra(EXTRA_INPUTS).orEmpty()
                val preset = intent.getStringExtra(EXTRA_PRESET)
                if (inputs.isNotEmpty() && preset != null) h.enqueue(inputs, preset) else h.start()
            }
            ACTION_PAUSE -> { h.start(); h.pause() }
            ACTION_RESUME -> h.resume()
            else -> h.start()
        }
        if (!h.running) leave(startId)
        return START_NOT_STICKY
    }

    /** API 34 (one-arg) and API 35 (two-arg) FGS time limit: soft-stop, keep the tap-to-resume note, leave. */
    override fun onTimeout(startId: Int) = timedOut()

    override fun onTimeout(startId: Int, fgsType: Int) = timedOut()

    private fun timedOut() {
        val h = host ?: return
        h.onTimeout()
        Log.w(TAG, "FGS time limit; queue soft-stopped, ${h.status().text}")
        leave(null)
    }

    /** Drop out of the foreground. Jobs left -> keep a detached tap-to-resume note; else remove it. */
    private fun leave(startId: Int?) {
        if (host?.running == true) return // a newer start already has the worker going
        val s = host?.status()
        if (s?.resumable == true) {
            stopForeground(STOP_FOREGROUND_DETACH)
            inForeground = false
            post(s)
        } else {
            stopForeground(STOP_FOREGROUND_REMOVE)
            inForeground = false
        }
        if (startId != null) stopSelf(startId) else stopSelf()
    }

    override fun onDestroy() {
        host?.let { h ->
            if (h.running) h.onTimeout() // process may live on; stop the loop so it does not outlive the service
        }
        host = null
        worker.shutdown()
        super.onDestroy()
    }

    private fun goForeground(s: Status) {
        val note = build(s)
        when {
            Build.VERSION.SDK_INT >= 29 -> startForeground(NOTE_ID, note, ServiceType.forSdk(Build.VERSION.SDK_INT).flag)
            else -> startForeground(NOTE_ID, note)
        }
        inForeground = true
    }

    private fun post(s: Status) {
        getSystemService(NotificationManager::class.java).notify(NOTE_ID, build(s))
    }

    private fun build(s: Status): Notification {
        val b = Notification.Builder(this, CHANNEL)
            .setContentTitle("BOUNCE")
            .setContentText(s.text)
            .setSmallIcon(R.mipmap.ic_launcher)
            .setOngoing(inForeground && !s.resumable)
        if (s.resumable) {
            b.setContentIntent(
                PendingIntent.getForegroundService(
                    this, 1, intent(this, ACTION_RESUME),
                    PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
                )
            )
        }
        return b.build()
    }

    override fun onBind(intent: Intent?): IBinder? = null
}
