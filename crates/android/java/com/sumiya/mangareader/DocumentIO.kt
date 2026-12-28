package com.sumiya.mangareader

import java.io.Closeable
import java.io.File
import java.io.IOException
import java.io.InputStream
import java.io.InterruptedIOException
import java.io.OutputStream
import java.nio.file.FileAlreadyExistsException
import java.util.concurrent.CompletableFuture
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.CountDownLatch
import java.util.concurrent.ExecutionException
import java.util.concurrent.RejectedExecutionException
import java.util.concurrent.SynchronousQueue
import java.util.concurrent.ThreadPoolExecutor
import java.util.concurrent.TimeUnit
import java.util.concurrent.TimeoutException
import java.util.concurrent.atomic.AtomicLong

/** A provider may stop answering even the request to cancel. Neither holds a disk thread. */
internal object DocumentIO {
    private fun pool(max: Int) = ThreadPoolExecutor(
        0, max, 30, TimeUnit.SECONDS, SynchronousQueue(),
        { work -> Thread(work, "Documents").apply { isDaemon = true } },
    )

    private class Workers(max: Int, private val perProvider: Int) {
        private val threads = pool(max)
        private val busy = HashMap<String, Int>()

        private fun release(authority: String) = synchronized(busy) {
            val left = busy.getValue(authority) - 1
            if (left == 0) busy.remove(authority) else busy[authority] = left
        }

        fun <T> submit(authority: String, work: () -> T): CompletableFuture<T> {
            synchronized(busy) {
                val count = busy[authority] ?: 0
                if (count == perProvider) throw RejectedExecutionException()
                busy[authority] = count + 1
            }
            return try {
                CompletableFuture.supplyAsync({
                    try {
                        work()
                    } finally {
                        release(authority)
                    }
                }, threads)
            } catch (e: RejectedExecutionException) {
                release(authority)
                throw e
            }
        }
    }

    private val providers = Workers(32, 8)
    private val cancellations = Workers(8, 2)
    const val PERIOD = 200

    /** Only the caller has the request's cancellation token. The provider reports progress
     * from its own thread, restarting the silence budget on each chunk. */
    class Silence(seconds: Long) {
        private val limit = TimeUnit.SECONDS.toNanos(seconds)
        private val left = AtomicLong(limit)
        fun progress() { left.set(limit) }
        fun remaining() = left.get()

        // Android may have frozen both threads during this wait.
        fun waited(elapsed: Long) {
            left.addAndGet(-minOf(elapsed, TimeUnit.MILLISECONDS.toNanos(PERIOD.toLong())))
        }
    }

    fun <T> ask(
        authority: String,
        seconds: Long,
        cancel: () -> Unit,
        cancelled: () -> Boolean,
        finished: (() -> Unit)? = null,
        work: (Silence) -> T,
    ): T {
        if (cancelled()) {
            finished?.invoke()
            throw InterruptedIOException("document request cancelled")
        }
        val silence = Silence(seconds)
        val answer = try {
            providers.submit(authority) {
                try {
                    work(silence)
                } finally {
                    finished?.invoke()
                }
            }
        } catch (_: RejectedExecutionException) {
            finished?.invoke()
            throw TimeoutException("document provider is busy")
        }
        while (!cancelled()) {
            if (silence.remaining() <= 0) break
            val started = System.nanoTime()
            try {
                return answer.get(PERIOD.toLong(), TimeUnit.MILLISECONDS)
            } catch (e: ExecutionException) {
                throw e.cause ?: e
            } catch (_: TimeoutException) {
                silence.waited(System.nanoTime() - started)
            }
        }
        // An open that finishes late must not leak its descriptor.
        answer.thenAccept { (it as? Closeable)?.close() }
        try {
            cancellations.submit(authority, cancel)
        } catch (_: RejectedExecutionException) {
            // Android is not taking cancellation requests either.
        }
        if (cancelled()) throw InterruptedIOException("document request cancelled")
        throw TimeoutException("document provider stopped answering")
    }

    /** A rename can outlive its caller. Do not start a rollback until it has answered. */
    class Unconfirmed(cause: Exception) : TimeoutException("document change unconfirmed") {
        init { initCause(cause) }
    }
    private val changing = ConcurrentHashMap.newKeySet<Pair<String, String>>()

    fun pending(address: String, old: String) = (address to old) in changing

    fun publish(
        authority: String,
        address: String,
        old: String,
        seconds: Long,
        cancel: () -> Unit,
        stopping: () -> Boolean = { false },
        work: () -> Unit,
    ) {
        val key = address to old
        if (!changing.add(key)) throw Unconfirmed(TimeoutException("rename still pending"))
        try {
            // A reader cannot interrupt publication. A process handing over to
            // another profile leaves the receipt for the next start instead.
            ask(authority, seconds, cancel, stopping, { changing.remove(key) }) { work() }
        } catch (e: InterruptedIOException) {
            throw Unconfirmed(e)
        } catch (e: TimeoutException) {
            throw Unconfirmed(e)
        }
    }

    /** Another download may already be filling the directory we asked for. */
    fun discardCreated(
        directory: Boolean,
        requested: String,
        failure: Exception,
        actual: () -> String?,
        empty: () -> Boolean,
    ): Boolean = !directory || failure is FileAlreadyExistsException &&
        actual() == "$requested (1)" && empty()

    /** Rows from a pending query are only a preview, not evidence that a book is gone. */
    inline fun <T> complete(error: String?, loading: Boolean, wait: () -> Unit, read: () -> T): T? {
        if (error != null) throw IOException(error)
        if (!loading) return read()
        wait()
        return null
    }

    fun inside(parent: String, child: String): Boolean {
        val prefix = if (parent.endsWith(':') || parent.endsWith('/')) parent else "$parent/"
        return child.length > prefix.length && child.startsWith(prefix)
    }

    /** Single files may give way to a new grant. A followed tree must never do so. */
    fun <T> oldestFile(grants: List<T>, tree: (T) -> Boolean, time: (T) -> Long): T? =
        grants.asSequence().filterNot(tree).minByOrNull(time)

    /** A picker may offer to replace an existing document. Never remove it on open failure. */
    fun export(from: File, empty: () -> Boolean, open: () -> OutputStream, remove: () -> Unit) {
        from.inputStream().use { input ->
            val disposable = empty()
            val output = open()
            try {
                output.use { input.copyTo(it) }
            } catch (e: Exception) {
                if (disposable) {
                    try {
                        remove()
                    } catch (failure: Exception) {
                        e.addSuppressed(failure)
                    }
                }
                throw e
            }
        }
    }

    private const val MAX_BYTES = 4L shl 30
    private const val RESERVE = 128L shl 20

    /** Read to EOF even at the declared length: the provider may report failure there. */
    fun copy(
        input: InputStream,
        output: OutputStream,
        expected: Long,
        available: () -> Long,
        ready: () -> Unit,
    ) {
        if (expected > MAX_BYTES) throw IOException("document too large")
        val buffer = ByteArray(128 * 1024)
        var total = 0L
        var left = 0L
        while (true) {
            ready()
            val count = input.read(buffer)
            if (count < 0) break
            total += count
            if (total > MAX_BYTES || (expected > 0 && total > expected)) {
                throw IOException("document too large")
            }
            // Ask again at least every MiB, even on a volume with ample free space.
            if (left < count) left = minOf(1L shl 20, available() - RESERVE)
            if (left < count) throw IOException("not enough space for document")
            output.write(buffer, 0, count)
            left -= count
        }
        if (expected > 0 && total != expected) throw IOException("incomplete document")
    }
}

/** A few complete pipes, never a partial one. Each reader opens its own cursor. */
internal class PipeCache(private val folder: File) {
    data class Key(val address: String, val number: String, val size: Long, val modified: Long)
    private val saved = LinkedHashMap<Key, File>(4, 0.75f, true)
    private val opening = ConcurrentHashMap<Key, CountDownLatch>()

    init {
        folder.listFiles()?.forEach { it.delete() }
    }

    /** Serialize simultaneous opens of the same book, not unrelated provider calls. */
    fun <T> open(
        key: Key,
        read: (File) -> T,
        cancelled: () -> Boolean,
        source: (() -> File) -> T,
    ): T {
        val finished = CountDownLatch(1)
        while (true) {
            val pending = opening.putIfAbsent(key, finished) ?: break
            if (cancelled()) throw InterruptedIOException("document request cancelled")
            pending.await(200, TimeUnit.MILLISECONDS)
        }
        var temp: File? = null
        try {
            synchronized(saved) {
                saved[key]?.takeIf { it.isFile }?.let { return read(it) }
            }
            val result = source {
                folder.mkdirs()
                File.createTempFile("book", null, folder).also { temp = it }
            }
            val complete = temp
            // As in the reader, no size and no date means there is no stamp to compare.
            if (complete != null && (key.modified > 0 || key.size > 0)) {
                synchronized(saved) {
                    saved[key] = complete
                    temp = null
                    while (saved.size > 4 || saved.values.sumOf { it.length() } > (4L shl 30)) {
                        saved.remove(saved.keys.first())?.delete()
                    }
                }
            }
            return result
        } finally {
            // SAF pipes cannot seek, resume at an offset or verify a version on reopen.
            temp?.delete()
            opening.remove(key)
            finished.countDown()
        }
    }
}
