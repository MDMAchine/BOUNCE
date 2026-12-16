package audio.mdmachine.bounce.queue

import java.io.File

/**
 * Batch queue owned by [audio.mdmachine.bounce.BounceService]. Pure Kotlin (no Android
 * imports) so the queue, journal and soft-stop rules are unit-tested on the JVM.
 *
 * Journal rule (SPEC.md 5.8): state is written to disk at every job boundary, *before*
 * the engine starts a job and after it ends, so process death or the Android 15 FGS
 * timeout always leaves a resumable journal. A job found RUNNING on restore was cut off
 * mid-conversion and goes back to QUEUED.
 */
enum class JobState { QUEUED, RUNNING, DONE, FAILED }

data class Job(
    val id: Int,
    val batch: Int,
    val input: String,
    val preset: String,
    val state: JobState = JobState.QUEUED,
    val error: String? = null,
)

sealed class JobResult {
    object Done : JobResult()
    /** The engine honoured [BatchQueue.softStop]; the job is re-queued, not failed. */
    object Stopped : JobResult()
    data class Failed(val message: String) : JobResult()
}

/** The conversion engine (Rust core over JNI on device; fakes in tests). */
interface Engine {
    /** Convert one job. Poll [shouldStop] between chunks and return [JobResult.Stopped] when it is true. */
    fun convert(job: Job, shouldStop: () -> Boolean): JobResult
}

/** Foreground-service type: mediaProcessing exists from API 35; dataSync before that. */
enum class ServiceType(val flag: Int) {
    DATA_SYNC(0x1), // ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC
    MEDIA_PROCESSING(0x2000); // ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PROCESSING (API 35)

    companion object {
        fun forSdk(sdk: Int): ServiceType = if (sdk >= 35) MEDIA_PROCESSING else DATA_SYNC
    }
}

/** Line-based journal, written atomically (tmp file + rename). Fields are escaped so URIs with tabs or newlines round-trip. */
class FileJournal(val file: File) {
    fun write(nextBatch: Int, jobs: List<Job>) {
        file.parentFile?.mkdirs()
        val tmp = File(file.path + ".tmp")
        tmp.bufferedWriter().use { w ->
            w.write("BOUNCEQ1\t$nextBatch\n")
            for (j in jobs) {
                w.write(listOf(j.id.toString(), j.batch.toString(), j.state.name, esc(j.input), esc(j.preset), esc(j.error ?: "")).joinToString("\t"))
                w.write("\n")
            }
        }
        if (!tmp.renameTo(file)) {
            file.delete()
            check(tmp.renameTo(file)) { "journal rename failed: $file" }
        }
    }

    /** Returns (nextBatch, jobs), or null when there is no journal yet. */
    fun read(): Pair<Int, List<Job>>? {
        if (!file.exists()) return null
        val lines = file.readLines()
        val head = lines.firstOrNull()?.split("\t") ?: return null
        require(head.size == 2 && head[0] == "BOUNCEQ1") { "unknown journal header in $file" }
        val jobs = lines.drop(1).filter { it.isNotEmpty() }.map { line ->
            val f = line.split("\t")
            require(f.size == 6) { "corrupt journal line in $file" }
            Job(f[0].toInt(), f[1].toInt(), unesc(f[3]), unesc(f[4]), JobState.valueOf(f[2]), unesc(f[5]).ifEmpty { null })
        }
        return head[1].toInt() to jobs
    }

    private fun esc(s: String) = buildString {
        for (c in s) when (c) {
            '\\' -> append("\\\\"); '\t' -> append("\\t"); '\n' -> append("\\n"); '\r' -> append("\\r"); else -> append(c)
        }
    }

    private fun unesc(s: String) = buildString {
        var i = 0
        while (i < s.length) {
            val c = s[i]
            if (c == '\\' && i + 1 < s.length) {
                append(when (s[i + 1]) { 't' -> '\t'; 'n' -> '\n'; 'r' -> '\r'; else -> s[i + 1] }); i += 2
            } else { append(c); i++ }
        }
    }
}

class BatchQueue(private val journal: FileJournal) {
    private val lock = Any()
    private val jobs = mutableListOf<Job>()
    private var nextBatch = 1
    @Volatile private var stopRequested = false

    /** One share or picker selection = one batch. Duplicate inputs inside it are dropped. Returns the batch id. */
    fun enqueue(inputs: List<String>, preset: String): Int = synchronized(lock) {
        val batch = nextBatch++
        var id = (jobs.maxOfOrNull { it.id } ?: 0) + 1
        for (input in inputs.distinct()) jobs += Job(id++, batch, input, preset)
        persist()
        batch
    }

    fun snapshot(): List<Job> = synchronized(lock) { jobs.toList() }

    fun pendingCount(): Int = synchronized(lock) { jobs.count { it.state == JobState.QUEUED || it.state == JobState.RUNNING } }

    /** Ask the running job to stop at its next chunk and stop the loop (FGS onTimeout, user pause). */
    fun softStop() { stopRequested = true }

    /** Clear a previous soft stop (user tapped resume). Kept out of [runAll] so a stop that lands before the loop starts is not lost. */
    fun resume() { stopRequested = false }

    val isStopRequested: Boolean get() = stopRequested

    /** Load the journal. Jobs cut off mid-run come back as QUEUED unless [markRunningAsQueued] is false (inspection only). */
    fun restore(markRunningAsQueued: Boolean = true) = synchronized(lock) {
        val (nb, loaded) = journal.read() ?: return@synchronized
        jobs.clear()
        jobs += if (markRunningAsQueued) loaded.map { if (it.state == JobState.RUNNING) it.copy(state = JobState.QUEUED) else it } else loaded
        nextBatch = nb
    }

    /** Run queued jobs in order until none are left or [softStop] is called. Returns jobs that reached DONE or FAILED. */
    fun runAll(engine: Engine, onProgress: (Job) -> Unit = {}): Int {
        var finished = 0
        while (!stopRequested) {
            val job = synchronized(lock) {
                val i = jobs.indexOfFirst { it.state == JobState.QUEUED }
                if (i < 0) null else jobs[i].copy(state = JobState.RUNNING).also { jobs[i] = it; persist() }
            } ?: break
            onProgress(job)
            val result = engine.convert(job) { stopRequested }
            val ended = when (result) {
                JobResult.Done -> job.copy(state = JobState.DONE, error = null)
                JobResult.Stopped -> job.copy(state = JobState.QUEUED)
                is JobResult.Failed -> job.copy(state = JobState.FAILED, error = result.message)
            }
            synchronized(lock) {
                jobs[jobs.indexOfFirst { it.id == job.id }] = ended
                persist()
            }
            if (ended.state != JobState.QUEUED) finished++
            onProgress(ended)
        }
        return finished
    }

    private fun persist() = journal.write(nextBatch, jobs)
}
