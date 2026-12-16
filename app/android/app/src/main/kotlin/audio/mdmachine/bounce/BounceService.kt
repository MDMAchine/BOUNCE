package audio.mdmachine.bounce

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.IBinder
import audio.mdmachine.bounce.queue.BatchQueue
import audio.mdmachine.bounce.queue.FileJournal
import audio.mdmachine.bounce.queue.JobState
import audio.mdmachine.bounce.queue.ServiceType
import java.io.File

/**
 * Foreground service that owns the batch queue, so conversions keep running after the
 * Flutter UI leaves the screen (SPEC.md 5.8). mediaProcessing on API 35+, dataSync below.
 * onTimeout (Android 15 6 h limit) soft-stops at the next chunk, keeps a resumable
 * journal, stops itself and posts a tap-to-resume notification.
 */
class BounceService : Service() {
    companion object {
        const val ACTION_ENQUEUE = "audio.mdmachine.bounce.ENQUEUE"
        const val ACTION_RESUME = "audio.mdmachine.bounce.RESUME"
        const val EXTRA_INPUTS = "inputs"
        const val EXTRA_PRESET = "preset"
        private const val CHANNEL = "bounce_queue"
        private const val NOTE_PROGRESS = 1
        private const val NOTE_PAUSED = 2

        @Volatile private var shared: BatchQueue? = null

        /** The process-wide queue, restored from the journal on first use. */
        fun queue(ctx: Context): BatchQueue = shared ?: synchronized(this) {
            shared ?: BatchQueue(FileJournal(File(ctx.filesDir, "queue.journal"))).also { it.restore(); shared = it }
        }

        fun enqueue(ctx: Context, inputs: ArrayList<String>, preset: String) {
            val i = Intent(ctx, BounceService::class.java).setAction(ACTION_ENQUEUE)
                .putStringArrayListExtra(EXTRA_INPUTS, inputs).putExtra(EXTRA_PRESET, preset)
            ctx.startForegroundService(i)
        }
    }

    @Volatile private var worker: Thread? = null

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        ensureChannel()
        goForeground(progressNote("Starting", 0, 0))
        val q = queue(this)
        when (intent?.action) {
            ACTION_ENQUEUE -> {
                val inputs = intent.getStringArrayListExtra(EXTRA_INPUTS).orEmpty()
                if (inputs.isNotEmpty()) q.enqueue(inputs, intent.getStringExtra(EXTRA_PRESET) ?: "default")
                q.resume()
            }
            ACTION_RESUME -> {
                getSystemService(NotificationManager::class.java).cancel(NOTE_PAUSED)
                q.resume()
            }
        }
        startWorkerIfIdle(q)
        return START_NOT_STICKY
    }

    private fun startWorkerIfIdle(q: BatchQueue) = synchronized(this) {
        if (worker?.isAlive == true) return
        worker = Thread({
            val engine = NativeEngine()
            q.runAll(engine) { updateProgress(q) }
            if (!q.isStopRequested) {
                stopForeground(STOP_FOREGROUND_REMOVE)
                stopSelf()
            }
        }, "bounce-queue").also { it.start() }
    }

    /** Android 15+: the FGS time limit was hit. Stop at the next chunk and leave a resumable journal. */
    override fun onTimeout(startId: Int, fgsType: Int) {
        val q = queue(this)
        q.softStop()
        worker?.join(2_000) // engine polls the stop flag per chunk (<= 2 s)
        val resume = PendingIntent.getForegroundService(
            this, 0, Intent(this, BounceService::class.java).setAction(ACTION_RESUME),
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )
        val paused = Notification.Builder(this, CHANNEL)
            .setSmallIcon(android.R.drawable.ic_media_pause)
            .setContentTitle("BOUNCE paused (Android 6 h limit)")
            .setContentText("${q.pendingCount()} left. Tap to resume.")
            .setContentIntent(resume).setAutoCancel(true).build()
        stopForeground(STOP_FOREGROUND_REMOVE)
        getSystemService(NotificationManager::class.java).notify(NOTE_PAUSED, paused)
        stopSelf()
    }

    private fun updateProgress(q: BatchQueue) {
        val jobs = q.snapshot()
        val ended = jobs.count { it.state == JobState.DONE || it.state == JobState.FAILED }
        getSystemService(NotificationManager::class.java)
            .notify(NOTE_PROGRESS, progressNote("Converting $ended of ${jobs.size}", ended, jobs.size))
    }

    private fun goForeground(n: Notification) {
        val type = ServiceType.forSdk(Build.VERSION.SDK_INT)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            val flag = if (type == ServiceType.MEDIA_PROCESSING) ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PROCESSING
            else ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC
            startForeground(NOTE_PROGRESS, n, flag)
        } else {
            startForeground(NOTE_PROGRESS, n)
        }
    }

    private fun progressNote(text: String, done: Int, total: Int): Notification =
        Notification.Builder(this, CHANNEL)
            .setSmallIcon(android.R.drawable.stat_sys_download)
            .setContentTitle("BOUNCE")
            .setContentText(text)
            .setOngoing(true)
            .setProgress(total, done, total == 0)
            .setContentIntent(PendingIntent.getActivity(this, 0, Intent(this, MainActivity::class.java), PendingIntent.FLAG_IMMUTABLE))
            .build()

    private fun ensureChannel() {
        getSystemService(NotificationManager::class.java)
            .createNotificationChannel(NotificationChannel(CHANNEL, "Conversion queue", NotificationManager.IMPORTANCE_LOW))
    }
}
