package audio.mdmachine.bounce.queue

import java.io.File
import java.nio.file.Files
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

/** Pure-JVM tests for the queue the Android foreground service owns. No device needed. */
class BatchQueueTest {
    private fun tmpJournal(): FileJournal =
        FileJournal(File(Files.createTempDirectory("bounce-journal").toFile(), "queue.journal"))

    /** Engine that converts instantly, or fails on names containing "bad". */
    private class FakeEngine : Engine {
        val converted = mutableListOf<String>()
        override fun convert(job: Job, shouldStop: () -> Boolean): JobResult {
            if (job.input.contains("bad")) return JobResult.Failed("decode error")
            converted += job.input
            return JobResult.Done
        }
    }

    @Test fun shareOf50FilesMakesOneBatchQueue() {
        val q = BatchQueue(tmpJournal())
        val batchId = q.enqueue((1..50).map { "content://media/$it" }, preset = "flac")
        val snap = q.snapshot()
        println("share50: jobs=${snap.size} batches=${snap.map { it.batch }.toSet().size}")
        assertEquals(50, snap.size)
        assertEquals(setOf(batchId), snap.map { it.batch }.toSet())
    }

    @Test fun duplicateUrisInOneShareAreQueuedOnce() {
        val q = BatchQueue(tmpJournal())
        q.enqueue(listOf("a", "b", "a", "c", "b"), preset = "mp3")
        println("dedupe: jobs=${q.snapshot().size}")
        assertEquals(3, q.snapshot().size)
    }

    @Test fun runAllConvertsEveryJobAndIsolatesFailures() {
        val q = BatchQueue(tmpJournal())
        q.enqueue(listOf("one", "bad-two", "three"), preset = "opus")
        val engine = FakeEngine()
        val done = q.runAll(engine)
        val states = q.snapshot().map { it.state }
        println("runAll: processed=$done states=$states converted=${engine.converted}")
        assertEquals(3, done)
        assertEquals(listOf(JobState.DONE, JobState.FAILED, JobState.DONE), states)
        assertEquals("decode error", q.snapshot()[1].error)
    }

    @Test fun softStopMidJobLeavesResumableJournal() {
        val journal = tmpJournal()
        val q = BatchQueue(journal)
        q.enqueue(listOf("j1", "j2", "j3"), preset = "flac")
        // Engine honours the stop flag: j1 finishes, then the timeout fires during j2.
        val engine = object : Engine {
            override fun convert(job: Job, shouldStop: () -> Boolean): JobResult {
                if (job.input == "j2") { q.softStop(); if (shouldStop()) return JobResult.Stopped }
                return JobResult.Done
            }
        }
        q.runAll(engine)
        val reloaded = BatchQueue(journal).also { it.restore() }
        val states = reloaded.snapshot().map { it.state }
        println("softStop: live=${q.snapshot().map { it.state }} reloaded=$states")
        assertEquals(listOf(JobState.DONE, JobState.QUEUED, JobState.QUEUED), states)
        assertEquals(2, reloaded.pendingCount())
    }

    @Test fun processDeathWhileRunningRestoresJobAsQueued() {
        val journal = tmpJournal()
        val q = BatchQueue(journal)
        q.enqueue(listOf("x", "y"), preset = "wav")
        // Simulate death inside convert(): the journal must already say RUNNING for x.
        val engine = object : Engine {
            override fun convert(job: Job, shouldStop: () -> Boolean): JobResult {
                val onDisk = BatchQueue(journal).also { it.restore(markRunningAsQueued = false) }
                println("journal during convert: ${onDisk.snapshot().map { it.state }}")
                assertEquals(JobState.RUNNING, onDisk.snapshot()[0].state)
                throw IllegalStateException("process killed")
            }
        }
        try { q.runAll(engine) } catch (_: IllegalStateException) {}
        val reloaded = BatchQueue(journal).also { it.restore() }
        println("death: reloaded=${reloaded.snapshot().map { it.state }}")
        assertEquals(listOf(JobState.QUEUED, JobState.QUEUED), reloaded.snapshot().map { it.state })
    }

    @Test fun journalSurvivesOddCharactersInUris() {
        val journal = tmpJournal()
        val uri = "content://com.android.externalstorage/doc/primary%3AMusic%2FA\tB|C\nD.flac"
        BatchQueue(journal).enqueue(listOf(uri), preset = "mp3 320")
        val back = BatchQueue(journal).also { it.restore() }.snapshot().single()
        println("escape: ok=${back.input == uri && back.preset == "mp3 320"}")
        assertEquals(uri, back.input)
        assertEquals("mp3 320", back.preset)
        assertTrue(journal.file.exists())
    }

    @Test fun serviceTypeIsMediaProcessingOn35AndDataSyncBelow() {
        val got = listOf(33, 34, 35, 36).map { ServiceType.forSdk(it) }
        println("fgsType: $got")
        assertEquals(
            listOf(ServiceType.DATA_SYNC, ServiceType.DATA_SYNC, ServiceType.MEDIA_PROCESSING, ServiceType.MEDIA_PROCESSING),
            got,
        )
        assertEquals(0x2000, ServiceType.MEDIA_PROCESSING.flag)
        assertEquals(0x1, ServiceType.DATA_SYNC.flag)
    }
}
