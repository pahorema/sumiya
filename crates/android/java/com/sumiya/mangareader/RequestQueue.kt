package com.sumiya.mangareader

import java.util.concurrent.Executor
import java.util.concurrent.ScheduledFuture
import java.util.concurrent.ScheduledThreadPoolExecutor
import java.util.concurrent.TimeUnit

/** Wait for a place without tying up a Binder or application thread. */
internal class RequestQueue private constructor(
    private val threads: Executor,
    private val parallel: Int,
    private val perExtension: Int,
    private val waitingPerExtension: Int,
    private val engines: Int,
) {
    private val waiting = ArrayList<Request>()
    private var running = 0

    /** One worker cannot occupy the whole queue. Evaluations of one engine take turns. */
    inner class Share {
        private var taken = 0
        private val open = HashSet<Long>()
        private val busy = HashSet<Long>()

        fun offer(limit: Int, page: Long = 0, run: (Int) -> Unit) =
            submit(this, page, limit, run)

        fun available(number: Long) = taken < perExtension &&
            (engines == 0 || number !in busy && (number in open || open.size < engines))

        fun reserve(number: Long): Boolean {
            taken++
            if (engines == 0) return false
            busy.add(number)
            return open.add(number)
        }

        fun done(number: Long, unused: Boolean) {
            taken--
            if (engines == 0) return
            busy.remove(number)
            if (unused) open.remove(number)
        }

        fun leave(number: Long) = synchronized(this@RequestQueue) {
            open.remove(number)
            dispatch()
        }
    }

    private class Request(val share: Share, val page: Long, limit: Int, val run: (Int) -> Unit) {
        val end = System.nanoTime() + TimeUnit.MILLISECONDS.toNanos(limit.toLong())
        var timer: ScheduledFuture<*>? = null
        fun left() = TimeUnit.NANOSECONDS.toMillis((end - System.nanoTime()).coerceAtLeast(0)).toInt()
    }

    /** False only when even the waiting line is full. Zero time left means a timeout. */
    @Synchronized
    private fun submit(share: Share, page: Long, limit: Int, run: (Int) -> Unit): Boolean {
        if (waiting.size >= WAITING ||
            waiting.size >= waitingPerExtension && waiting.count { it.share === share } >= waitingPerExtension
        ) return false
        val request = Request(share, page, limit, run)
        waiting.add(request)
        dispatch()
        if (request in waiting) {
            request.timer = clock.schedule({
                if (synchronized(this) { waiting.remove(request) }) run(0)
            }, request.left().toLong(), TimeUnit.MILLISECONDS)
        }
        return true
    }

    private fun dispatch() {
        while (running < parallel) {
            val next = waiting.firstOrNull { it.share.available(it.page) } ?: return
            waiting.remove(next)
            next.timer?.cancel(false)
            val opening = next.share.reserve(next.page)
            running++
            threads.execute {
                val left = next.left()
                try {
                    next.run(left)
                } finally {
                    synchronized(this) {
                        next.share.done(next.page, opening && left == 0)
                        running--
                        dispatch()
                    }
                }
            }
        }
    }

    companion object {
        // Leave room for slow IPv6 attempts while the next addresses are tried.
        fun network(threads: Executor) = RequestQueue(threads, 64, 48, 32, 0)
        fun scripts(threads: Executor) = RequestQueue(threads, 4, 2, 16, 16)

        private const val WAITING = 64
        private val clock = ScheduledThreadPoolExecutor(1) { work ->
            Thread(work, "extension-deadlines").apply { isDaemon = true }
        }.apply { removeOnCancelPolicy = true }
    }
}
