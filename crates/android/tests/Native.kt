package com.sumiya.mangareader

import java.io.ByteArrayOutputStream
import java.io.Closeable
import java.io.File
import java.io.IOException
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.TimeoutException
import kotlin.io.path.createTempDirectory

private fun `a slow upgrade hands the page to the replacement window once`() {
    val start = WindowStart()
    var openings = 0
    val shown = mutableListOf<String>()
    start.made(false) { openings++ }
    start.requested()
    start.enter("original", shown::add)
    start.prepared(true)
    start.enter(null, shown::add)
    start.made(true) { openings++ }
    start.enter("replacement", shown::add)
    start.enter("replacement", shown::add)
    check(openings == 1 && shown == listOf("replacement"))
}

private fun `a switch waits for every export including queued copies and failures`() {
    val start = WindowStart()
    val queue = ArrayDeque<Runnable>()
    val worker = java.util.concurrent.Executor(queue::addLast)
    val progress = WindowStart.Handover("opening", "try again")
    var written = 0
    check(start.export(worker) { written++ })
    check(start.export(worker) { throw IOException() })
    check(!start.switch(progress) { error("two copies pending") })
    queue.removeFirst().run()
    check(written == 1 && !start.switch(progress) { error("one copy pending") })
    check(runCatching { queue.removeFirst().run() }.exceptionOrNull() is IOException)
    check(start.switch(progress) {})
    check(!start.export(worker) { error("library already closed") })
}

private fun `a replacement window cannot enter closing services`() {
    val start = WindowStart()
    val progress = WindowStart.Handover("opening", "try again")
    start.made(false) { start.prepared(true) }
    start.requested()
    check(start.switch(progress) {})
    start.made(false) { error("opened twice") }
    start.requested()
    start.enter("replacement") { error("entered a closed library") }
    check(!start.waiting && start.handover == progress)
}

private fun `opening the library can be tried again after freeing space`() {
    val start = WindowStart()
    var attempts = 0
    var shown = false
    start.made(false) { attempts++ }
    start.requested()
    start.prepared(false)
    start.enter("initial") { shown = true }
    check(!shown)
    start.made(true) { attempts++ }
    start.prepared(true)
    start.enter("resumed") { shown = true }
    start.made(false) { attempts++ }
    check(shown && attempts == 2)
}

private fun `a healthy transfer can outlive the silence limit`() {
    val silence = DocumentIO.Silence(15)
    repeat(150) {
        repeat(5) { silence.waited(TimeUnit.MILLISECONDS.toNanos(200)) }
        check(silence.remaining() > 0)
        silence.progress()
    }
    repeat(75) { silence.waited(TimeUnit.MILLISECONDS.toNanos(200)) }
    check(silence.remaining() <= 0)
}

private fun `a frozen transfer still has time to resume after a clock jump`() {
    val silence = DocumentIO.Silence(15)
    silence.waited(TimeUnit.SECONDS.toNanos(30))
    check(silence.remaining() == TimeUnit.MILLISECONDS.toNanos(14_800))
    silence.progress()
    check(silence.remaining() == TimeUnit.SECONDS.toNanos(15))
}

private fun `leaving a book interrupts its pending provider open`() {
    val started = CountDownLatch(1)
    val stopped = CountDownLatch(1)
    val result = runCatching {
        DocumentIO.ask("cancel", 600, stopped::countDown, { started.count == 0L }) {
            started.countDown()
            stopped.await(5, TimeUnit.SECONDS)
        }
    }
    check(result.exceptionOrNull() is java.io.InterruptedIOException)
    check(stopped.await(5, TimeUnit.SECONDS))
}

private fun `a hung provider cannot take all the places of another`() {
    val release = CountDownLatch(1)
    try {
        repeat(8) {
            val result = runCatching {
                DocumentIO.ask("hung", 0, {}, { false }) { release.await() }
            }
            check(result.exceptionOrNull() is TimeoutException)
        }
        // A cancelled read never even asks for a place on the saturated provider.
        val cancelled = runCatching { DocumentIO.ask("hung", 5, {}, { true }) { "no" } }
        check(cancelled.exceptionOrNull() is java.io.InterruptedIOException)
        val busy = runCatching { DocumentIO.ask("hung", 5, {}, { false }) { "no" } }
        check(busy.exceptionOrNull() is TimeoutException)
        check(DocumentIO.ask("device", 5, {}, { false }) { "ok" } == "ok")
    } finally {
        release.countDown()
    }
}

private fun `directory cleanup cannot erase a second writers files`() {
    fun discard(failure: Exception, name: String?, empty: Boolean) =
        DocumentIO.discardCreated(true, "Series", failure, { name }, { empty })
    val changed = java.nio.file.FileAlreadyExistsException("Series")
    check(!discard(TimeoutException(), "Series", true))
    check(!discard(IOException(), null, true))
    check(!discard(changed, "Series", true))
    check(!discard(changed, "Series (1)", false))
    check(discard(changed, "Series (1)", true))
    check(!discard(changed, "Series (2)", true))
}

private fun `a late rename stays unconfirmed until the provider returns`() {
    val waiting = CountDownLatch(1)
    val returned = CountDownLatch(1)
    val result = runCatching {
        DocumentIO.publish("late", "tree", "old.cbz", 0, {}) {
            waiting.await(5, TimeUnit.SECONDS)
            returned.countDown()
        }
    }
    try {
        check(result.exceptionOrNull() is DocumentIO.Unconfirmed)
        check(DocumentIO.pending("tree", "old.cbz"))
        val second = runCatching { DocumentIO.publish("late", "tree", "old.cbz", 5, {}) {} }
        check(second.exceptionOrNull() is DocumentIO.Unconfirmed)
    } finally {
        waiting.countDown()
    }
    check(returned.await(5, TimeUnit.SECONDS))
}

private fun `a profile switch leaves a stalled rename to recovery`() {
    val started = CountDownLatch(1)
    val stopped = CountDownLatch(1)
    val finish = CountDownLatch(1)
    try {
        val result = runCatching {
            DocumentIO.publish("slow", "tree", "book", 60, stopped::countDown, { started.count == 0L }) {
                started.countDown()
                finish.await(3, TimeUnit.SECONDS)
            }
        }
        check(result.exceptionOrNull() is DocumentIO.Unconfirmed)
        check(DocumentIO.pending("tree", "book"))
        check(stopped.await(2, TimeUnit.SECONDS))
    } finally {
        finish.countDown()
    }
    val rejected = runCatching {
        DocumentIO.publish("slow", "tree", "another", 60, {}, { true }) { error("already closing") }
    }
    check(rejected.exceptionOrNull() is DocumentIO.Unconfirmed && !DocumentIO.pending("tree", "another"))
}

private fun `cancellation between renames does not interrupt publication`() {
    val stopped = CountDownLatch(1)
    val files = mutableMapOf("chapter" to "old", "part" to "new")
    DocumentIO.publish("drive", "folder", "chapter", 5, { error("unexpected timeout") }) {
        files["previous"] = files.remove("chapter")!!
        stopped.countDown()
    }
    check(runCatching {
        DocumentIO.ask("drive", 5, {}, { stopped.count == 0L }) { "read" }
    }.exceptionOrNull() is java.io.InterruptedIOException)
    DocumentIO.publish("drive", "folder", "part", 5, { error("unexpected timeout") }) {
        files["chapter"] = files.remove("part")!!
    }
    check(files == mapOf("chapter" to "new", "previous" to "old"))
}

private fun `a failed export never removes a previous backup`() {
    val folder = createTempDirectory().toFile()
    try {
        val from = File(folder, "from")
        val backup = File(folder, "backup").apply { writeText("old") }
        val remove = { backup.delete(); Unit }
        fun replace() = runCatching {
            DocumentIO.export(from, { false }, { backup.outputStream() }, remove)
        }
        check(replace().isFailure && backup.readText() == "old")
        from.writeText("new")
        check(runCatching { DocumentIO.export(from, { false }, { throw IOException() }, remove) }.isFailure)
        check(backup.readText() == "old")
        val failing = object : java.io.OutputStream() {
            override fun write(b: Int) = throw IOException()
        }
        check(runCatching { DocumentIO.export(from, { false }, { failing }, remove) }.isFailure)
        check(backup.readText() == "old")
        backup.writeText("")
        check(runCatching { DocumentIO.export(from, { true }, { failing }, remove) }.isFailure)
        check(!backup.exists())
    } finally {
        folder.deleteRecursively()
    }
}

private fun `a partial listing cannot hide a book and a failed listing is not empty`() {
    var waits = 0
    var read = 0
    fun listing(loading: Boolean, error: String? = null) =
        DocumentIO.complete(error, loading, { waits++ }) {
            read++
            listOf("book")
        }
    check(listing(true) == null)
    check(read == 0 && waits == 1)
    check(listing(false) == listOf("book"))
    check(runCatching { listing(false, "not available") }.exceptionOrNull() is IOException)
    check(read == 1)
}

private fun `two device trees overlap only across a path boundary`() {
    check(DocumentIO.inside("primary:", "primary:Books"))
    check(DocumentIO.inside("primary:Books", "primary:Books/A"))
    check(!DocumentIO.inside("primary:Books", "primary:Books"))
    check(!DocumentIO.inside("primary:Books", "primary:Bookshelf/A"))
    check(!DocumentIO.inside("primary:Books", "sd:Books/A"))
}

private fun `a full grant list never displaces a folder`() {
    data class Grant(val folder: Boolean, val time: Long)
    val tree = Grant(true, 1)
    val old = Grant(false, 2)
    val new = Grant(false, 3)
    check(DocumentIO.oldestFile(listOf(tree, new, old), Grant::folder, Grant::time) == old)
    check(DocumentIO.oldestFile(listOf(tree), Grant::folder, Grant::time) == null)
}

private fun `a provider answering after the deadline loses its descriptor`() {
    val cancelled = CountDownLatch(1)
    val closed = CountDownLatch(1)
    val result = runCatching {
        DocumentIO.ask("late", 0, cancelled::countDown, { false }) {
            cancelled.await()
            Closeable { closed.countDown() }
        }
    }
    check(result.exceptionOrNull() is TimeoutException)
    check(closed.await(5, TimeUnit.SECONDS))
}

private fun `a share stops before spending the space reserved for the library`() {
    val output = ByteArrayOutputStream()
    val result = runCatching {
        DocumentIO.copy(ByteArray(4096).inputStream(), output, 0, { (128L shl 20) + 1 }) {}
    }
    check(result.exceptionOrNull() is IOException && output.size() == 0)
    val large = runCatching {
        DocumentIO.copy(byteArrayOf(1).inputStream(), output, 5L shl 30, { Long.MAX_VALUE }) {}
    }
    check(large.exceptionOrNull() is IOException && output.size() == 0)
}

private fun `an incomplete pipe is discarded and a complete book is fetched once`() {
    val folder = createTempDirectory().toFile()
    try {
        val cache = PipeCache(folder)
        val key = PipeCache.Key("tree", "42", 3, 10)
        var fetched = 0
        fun open(book: PipeCache.Key, data: String) = cache.open(book, File::inputStream, { false }) { temporary ->
            fetched++
            val file = temporary()
            file.outputStream().use { out ->
                DocumentIO.copy(data.byteInputStream(), out, book.size, { Long.MAX_VALUE }) {}
            }
            file.inputStream()
        }
        check(runCatching { open(key, "ab").close() }.exceptionOrNull() is IOException)
        check(folder.listFiles()!!.isEmpty())
        open(key, "abc").use { first ->
            check(first.read() == 'a'.code)
            repeat(3) { check(open(key, "abc").use { it.readBytes().decodeToString() } == "abc") }
            check(first.read() == 'b'.code)
        }
        check(fetched == 2)
        check(open(key.copy(modified = 20), "def").use { it.readBytes().decodeToString() } == "def")
        check(fetched == 3)
        check(folder.deleteRecursively())
        check(open(key, "abc").use { it.readBytes().decodeToString() } == "abc")
        check(fetched == 4)
        val unknown = key.copy(size = 0, modified = 0)
        open(unknown, "abc").close()
        check(open(unknown, "new").use { it.readBytes().decodeToString() } == "new")
    } finally {
        folder.deleteRecursively()
    }
}

fun main() {
    `one extension cannot monopolise scripts or network requests`()
    `a busy extension waits without making threads and keeps its original deadline`()
    `a fifth script and a new engine wait instead of failing`()
    `a slow upgrade hands the page to the replacement window once`()
    `a switch waits for every export including queued copies and failures`()
    `a replacement window cannot enter closing services`()
    `opening the library can be tried again after freeing space`()
    `a healthy transfer can outlive the silence limit`()
    `a frozen transfer still has time to resume after a clock jump`()
    `leaving a book interrupts its pending provider open`()
    `a hung provider cannot take all the places of another`()
    `directory cleanup cannot erase a second writers files`()
    `a late rename stays unconfirmed until the provider returns`()
    `a profile switch leaves a stalled rename to recovery`()
    `cancellation between renames does not interrupt publication`()
    `a failed export never removes a previous backup`()
    `a partial listing cannot hide a book and a failed listing is not empty`()
    `two device trees overlap only across a path boundary`()
    `a full grant list never displaces a folder`()
    `a provider answering after the deadline loses its descriptor`()
    `a share stops before spending the space reserved for the library`()
    `an incomplete pipe is discarded and a complete book is fetched once`()
}

private fun `one extension cannot monopolise scripts or network requests`() {
    val threads = ArrayDeque<Runnable>()
    for (queue in listOf(RequestQueue.network(threads::addLast), RequestQueue.scripts(threads::addLast))) {
        val hostile = queue.Share()
        val quick = queue.Share()
        var accepted = 0
        var completed = 0
        repeat(200) { n ->
            if (hostile.offer(30_000, (n % 16).toLong()) { completed++ }) accepted++
        }
        check(accepted in 1..199)
        // Leave all the first worker's calls blocked. The next one must run immediately.
        var answers = 0
        repeat(20) {
            check(quick.offer(30_000, 1) { left ->
                check(left > 0)
                answers++
            })
            threads.removeLast().run()
            check(answers == it + 1 && completed == 0)
        }
        while (threads.isNotEmpty()) threads.removeFirst().run()
        check(completed == accepted)
    }
}

private fun `a busy extension waits without making threads and keeps its original deadline`() {
    val threads = ArrayDeque<Runnable>()
    val queue = RequestQueue.network(threads::addLast).Share()
    var served = 0
    repeat(65) {
        check(queue.offer(30_000) { left ->
            check(left in 1..30_000)
            served++
        })
    }
    check(threads.size in 1..63)
    val timedOut = CountDownLatch(1)
    check(queue.offer(1) { left -> if (left == 0) timedOut.countDown() })
    check(timedOut.await(5, TimeUnit.SECONDS))
    while (threads.isNotEmpty()) threads.removeFirst().run()
    check(served == 65)
}

private fun `a fifth script and a new engine wait instead of failing`() {
    val threads = ArrayDeque<Runnable>()
    val engines = RequestQueue.scripts(threads::addLast).Share()
    val done = mutableListOf<Long>()
    fun ask(n: Long) = check(engines.offer(30_000, n) { left ->
        check(left > 0)
        done.add(n)
    })
    for (n in 1L..17) ask(n)
    check(threads.size in 1..3)
    while (threads.isNotEmpty()) threads.removeFirst().run()
    check(done == (1L..16).toList())
    ask(1)
    ask(1)
    check(threads.size == 1)
    threads.removeFirst().run()
    threads.removeFirst().run()
    engines.leave(1)
    threads.removeFirst().run()
    check(done.takeLast(3) == listOf(1L, 1L, 17L))
}
