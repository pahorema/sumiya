package com.sumiya.mangareader

import android.annotation.SuppressLint
import android.content.Context
import android.os.Handler
import android.os.Looper
import android.webkit.RenderProcessGoneDetail
import android.webkit.WebView
import android.webkit.WebViewClient
import java.net.SocketTimeoutException
import java.util.concurrent.ArrayBlockingQueue
import java.util.concurrent.TimeUnit

/**
 * JavaScript for one extension, which cannot have the browser of the system in its own process:
 * pages with nothing in them, no network and no files. The browser runs them in a confined
 * process too.
 */
class Scripts(private val context: Context) {
    private val main = Handler(Looper.getMainLooper())

    /** Only touched on the main thread. */
    private val pages = HashMap<Long, WebView>()
    private var closed = false

    /** The value of the script as JSON, `null` if it has none. */
    fun run(number: Long, script: String): String {
        val said = ArrayBlockingQueue<String>(1)
        main.post {
            if (!closed) pages.getOrPut(number, ::open).evaluateJavascript(script) { said.offer(it) }
        }
        val value = said.poll(LIMIT, TimeUnit.SECONDS)
        if (value == null) {
            main.post {
                // Nothing else ends a script that goes on forever.
                pages[number]?.webViewRenderProcess?.terminate()
                drop(number)
            }
            throw SocketTimeoutException()
        }
        return value
    }

    fun leave(number: Long) {
        main.post { drop(number) }
    }

    fun close() {
        main.post {
            closed = true
            pages.keys.toList().forEach(::drop)
        }
    }

    private fun drop(number: Long) {
        pages.remove(number)?.destroy()
    }

    @SuppressLint("SetJavaScriptEnabled")
    private fun open() = WebView(context).apply {
        settings.javaScriptEnabled = true
        settings.blockNetworkLoads = true
        settings.allowFileAccess = false
        settings.allowContentAccess = false
        webViewClient = object : WebViewClient() {
            /** Without an answer the application would end with the process of the page. */
            override fun onRenderProcessGone(view: WebView, detail: RenderProcessGoneDetail): Boolean {
                pages.entries.find { it.value === view }?.let { drop(it.key) }
                return true
            }
        }
    }

    private companion object {
        const val LIMIT = 30L
    }
}
