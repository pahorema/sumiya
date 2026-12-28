package com.sumiya.mangareader

/** Main-thread rendezvous. Rune may ask before the services are ready, or the activity may
 * be between windows when they become ready. A retained window keeps its pending request. */
internal class WindowStart {
    private var opening = false
    private var ready = false
    private val exports = java.util.concurrent.atomic.AtomicInteger()

    data class Handover(val opening: String, val refused: String)
    @Volatile
    var handover: Handover? = null
        private set

    // The window queues copies and requests switches on the same thread. Count
    // a queued export too: the previous one may still be waiting on its provider.
    fun export(worker: java.util.concurrent.Executor, copy: () -> Unit): Boolean {
        if (handover != null) return false
        exports.incrementAndGet()
        worker.execute {
            try {
                copy()
            } finally {
                exports.decrementAndGet()
            }
        }
        return true
    }

    fun switch(progress: Handover, launch: () -> Unit): Boolean {
        check(handover == null)
        if (exports.get() != 0) return false
        launch()
        handover = progress
        waiting = false
        return true
    }

    var waiting = false
        private set

    fun made(retained: Boolean, open: () -> Unit) {
        if (handover != null) return
        if (!retained) waiting = false
        if (!opening && !ready) {
            opening = true
            open()
        }
    }

    fun requested() {
        waiting = handover == null
    }

    fun prepared(success: Boolean) {
        opening = false
        ready = success
    }

    fun <T : Any> enter(window: T?, show: (T) -> Unit) {
        if (window != null && ready && waiting && handover == null) {
            waiting = false
            show(window)
        }
    }
}
