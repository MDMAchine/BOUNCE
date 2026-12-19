// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

package com.mdmachine.bounce.queue

import java.io.File
import java.nio.file.Files
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** JVM tests for the service-side wiring of BatchQueue (channel, soft stop on timeout, resume from journal). */
class QueueHostTest {
    private fun tmpFile() = File(Files.createTempDirectory("bounce-host").toFile(), "queue.journal")

    /** Converts instantly; can fire a callback mid-job to simulate onTimeout / pause landing during a conversion. */
    private class ScriptEngine(val midJob: (Job) -> Unit = {}) : Engine {
        val converted = mutableListOf<String>()
        override fun convert(job: Job, shouldStop: () -> Boolean): JobResult {
            midJob(job)
            if (shouldStop()) return JobResult.Stopped
            converted += job.input
            return JobResult.Done
        }
    }

    /** Captures launched workers so a test can run them when it chooses. */
    private class ManualLauncher : (Runnable) -> Unit {
        val pending = ArrayDeque<Runnable>()
        override fun invoke(r: Runnable) { pending += r }
        fun drain() { while (pending.isNotEmpty()) pending.removeFirst().run() }
    }

    @Test fun channelEnqueueRunsBatchAndSnapshotReportsDone() {
        val engine = ScriptEngine()
        var idle = 0
        val host = QueueHost(BatchQueue(FileJournal(tmpFile())), engine, { it.run() }, onIdle = { idle++ })
        val batch = host.handle("enqueue", mapOf("inputs" to listOf("a.wav", "b.wav", "c.wav"), "preset" to "flac"))
        @Suppress("UNCHECKED_CAST")
        val snap = host.handle("snapshot", null) as List<Map<String, Any?>>
        println("channel: batch=$batch converted=${engine.converted.size} states=${snap.map { it["state"] }} idle=$idle")
        assertEquals(1, batch)
        assertEquals(listOf("a.wav", "b.wav", "c.wav"), engine.converted)
        assertEquals(listOf("DONE", "DONE", "DONE"), snap.map { it["state"] })
        assertEquals(1, idle)
        assertEquals(Status("Queue idle", false), host.status())
    }

    @Test fun timeoutSoftStopsRunningJobAndLeavesResumableJournal() {
        val file = tmpFile()
        lateinit var host: QueueHost
        val engine = ScriptEngine { job -> if (job.input == "2") host.onTimeout() }
        val statuses = mutableListOf<Status>()
        host = QueueHost(BatchQueue(FileJournal(file)), engine, { it.run() }, onStatus = { statuses += it })
        host.enqueue((1..5).map { it.toString() }, "mp3")
        val onDisk = FileJournal(file).read()!!.second
        println("timeout: converted=${engine.converted} disk=${onDisk.map { it.state }} last=${statuses.last()}")
        assertEquals(listOf("1"), engine.converted)
        assertEquals(1, onDisk.count { it.state == JobState.DONE })
        assertEquals(4, onDisk.count { it.state == JobState.QUEUED })
        assertEquals(PauseReason.TIMEOUT, host.pauseReason)
        assertTrue(statuses.last().resumable)
        assertTrue(statuses.last().text.contains("4 left"))
    }

    @Test fun tapToResumeAfterProcessDeathFinishesFromJournal() {
        val file = tmpFile()
        // First process: 2 of 4 done, then cut off while job 3 was RUNNING (journal written before convert).
        FileJournal(file).write(2, listOf(
            Job(1, 1, "a", "flac", JobState.DONE), Job(2, 1, "b", "flac", JobState.DONE),
            Job(3, 1, "c", "flac", JobState.RUNNING), Job(4, 1, "d", "flac", JobState.QUEUED),
        ))
        // Second process: service restarts (app open) -> jobs held, nothing auto-runs.
        val engine = ScriptEngine()
        val host = QueueHost(BatchQueue(FileJournal(file)), engine, { it.run() })
        host.start()
        val heldConverted = engine.converted.size
        val held = host.status()
        // Notification tap -> ACTION_RESUME.
        host.handle("resume", null)
        val disk = FileJournal(file).read()!!.second
        println("resume: heldConverted=$heldConverted held=$held converted=${engine.converted} disk=${disk.map { it.state }}")
        assertEquals(0, heldConverted)
        assertEquals(Status("Paused: 2 left. Tap to resume", true), held)
        assertEquals(listOf("c", "d"), engine.converted)
        assertEquals(4, disk.count { it.state == JobState.DONE })
        assertNull(host.pauseReason)
    }

    @Test fun userPauseHoldsNewBatchesUntilResume() {
        val launcher = ManualLauncher()
        val engine = ScriptEngine()
        val host = QueueHost(BatchQueue(FileJournal(tmpFile())), engine, launcher)
        host.handle("pause", null)
        host.handle("enqueue", mapOf("inputs" to listOf("x", "y"), "preset" to "opus"))
        val launchedWhilePaused = launcher.pending.size
        host.handle("resume", null)
        launcher.drain()
        println("pause: launchedWhilePaused=$launchedWhilePaused converted=${engine.converted}")
        assertEquals(0, launchedWhilePaused)
        assertEquals(listOf("x", "y"), engine.converted)
        assertFalse(host.running)
    }

    @Test fun enqueueWhileWorkerRunsDoesNotStartSecondWorker() {
        val launcher = ManualLauncher()
        val engine = ScriptEngine()
        val host = QueueHost(BatchQueue(FileJournal(tmpFile())), engine, launcher)
        host.enqueue(listOf("a"), "flac")
        host.enqueue(listOf("b"), "flac")
        val workers = launcher.pending.size
        launcher.drain()
        println("single-worker: workers=$workers converted=${engine.converted}")
        assertEquals(1, workers)
        assertEquals(listOf("a", "b"), engine.converted)
    }

    @Test fun serviceTypeFallsBackToDataSyncBelowApi35() {
        val picks = listOf(26, 29, 34, 35, 36).associateWith { ServiceType.forSdk(it) }
        println("fgs-type: $picks")
        assertEquals(ServiceType.DATA_SYNC, picks[34])
        assertEquals(ServiceType.DATA_SYNC, picks[26])
        assertEquals(ServiceType.MEDIA_PROCESSING, picks[35])
        assertEquals(0x1, ServiceType.DATA_SYNC.flag)
        assertEquals(0x2000, ServiceType.MEDIA_PROCESSING.flag)
    }
}
