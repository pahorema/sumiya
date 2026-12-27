package com.sumiya.mangareader

/** Main-thread rendezvous. Rune may ask before the services are ready, or the activity may
 * be between windows when they become ready. A retained window keeps its pending request. */
internal class WindowStart {
    private var opening = false
    private var ready = false
    var waiting = false
        private set

    fun made(retained: Boolean, open: () -> Unit) {
        if (!retained) waiting = false
        if (!opening && !ready) {
            opening = true
            open()
        }
    }

    fun requested() {
        waiting = true
    }

    fun prepared(success: Boolean) {
        opening = false
        ready = success
    }

    fun <T : Any> enter(window: T?, show: (T) -> Unit) {
        if (window != null && ready && waiting) {
            waiting = false
            show(window)
        }
    }
}
