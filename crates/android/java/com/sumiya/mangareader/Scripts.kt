package com.sumiya.mangareader

import android.annotation.SuppressLint
import android.content.Context
import android.net.Uri
import android.os.Handler
import android.os.Looper
import android.util.Base64
import android.webkit.RenderProcessGoneDetail
import android.webkit.WebMessage
import android.webkit.WebMessagePort
import android.webkit.WebView
import android.webkit.WebViewClient
import java.net.SocketTimeoutException
import java.util.concurrent.ArrayBlockingQueue
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.TimeUnit

/** Each QuickJs has its own worker, with neither a document nor a network. */
internal class Scripts(private val context: Context, val engines: RequestQueue.Share) {
    private val main = Handler(Looper.getMainLooper())
    private val active = ConcurrentHashMap.newKeySet<Long>()

    /** Only touched on the main thread. */
    private val pages = HashMap<Long, Page>()
    private var closed = false

    /** Even a busy script must leave the page free to stop it, without ending a shared renderer. */
    fun run(number: Long, script: String, limit: Int): String {
        val answer = ArrayBlockingQueue<String>(1)
        main.post {
            if (closed) {
                answer.offer(REFUSED)
            } else {
                pages.getOrPut(number) {
                    active.add(number)
                    Page(number)
                }.run(script, answer)
            }
        }
        val result = answer.poll(limit.toLong(), TimeUnit.MILLISECONDS)
        if (result == null) {
            main.post {
                if (pages[number]?.waiting === answer) drop(number)
            }
            throw SocketTimeoutException()
        }
        return result
    }

    fun leave(number: Long) {
        if (active.remove(number)) main.post { drop(number) }
    }

    fun close() {
        main.post {
            closed = true
            pages.keys.toList().forEach(::drop)
        }
    }

    private fun drop(number: Long) {
        active.remove(number)
        pages.remove(number)?.close()
        engines.leave(number)
    }

    @SuppressLint("SetJavaScriptEnabled")
    private inner class Page(val number: Long) : WebViewClient() {
        var waiting: ArrayBlockingQueue<String>? = null
        private var port: WebMessagePort? = null
        private var first: String? = null
        private val view = WebView(context).apply {
            settings.javaScriptEnabled = true
            settings.blockNetworkLoads = true
            settings.allowFileAccess = false
            settings.allowContentAccess = false
            webViewClient = this@Page
            loadData(PAGE, "text/html", "base64")
        }

        fun run(script: String, answer: ArrayBlockingQueue<String>) {
            waiting = answer
            val ready = port
            if (ready == null) first = script else ready.postMessage(WebMessage(script))
        }

        override fun onPageFinished(view: WebView, url: String) {
            if (port != null || pages[number] !== this) return
            val (here, there) = view.createWebMessageChannel()
            port = here
            here.setWebMessageCallback(object : WebMessagePort.WebMessageCallback() {
                override fun onMessage(port: WebMessagePort, message: WebMessage) {
                    waiting?.offer(message.data ?: REFUSED)
                    waiting = null
                }
            })
            // Only our data page has this port. The script runs in a separate JS context.
            view.postWebMessage(WebMessage("", arrayOf(there)), Uri.EMPTY)
            first?.let { here.postMessage(WebMessage(it)) }
            first = null
        }

        override fun onRenderProcessGone(view: WebView, detail: RenderProcessGoneDetail): Boolean {
            if (pages[number] === this) drop(number)
            return true
        }

        fun close() {
            waiting?.offer(REFUSED)
            port?.close()
            view.destroy()
        }
    }

    private companion object {
        const val REFUSED = """{"error":"script unavailable"}"""

        // A blob worker inherits the page's network policy. Unlike a document it cannot
        // navigate or make WebRTC connections. Only a bounded answer crosses into the app.
        val PAGE = Base64.encodeToString(
            """
            <meta http-equiv="Content-Security-Policy" content="default-src 'none'; script-src 'unsafe-inline' 'unsafe-eval'; worker-src blob:">
            <script>
            function engine() {
                onmessage = event => {
                    try {
                        const value = (0,eval)(event.data);
                        // A script can initialise a library and finish on a cyclic object or BigInt.
                        try {
                            postMessage(JSON.stringify({ok: value}));
                        } catch (_) {
                            postMessage('{"ok":null}');
                        }
                    } catch (e) {
                        postMessage(JSON.stringify({error: String(e)}));
                    }
                };
            }
            onmessage = event => {
                const port = event.ports[0];
                const url = URL.createObjectURL(new Blob(['(' + engine + ')()'], {type: 'text/javascript'}));
                const worker = new Worker(url);
                URL.revokeObjectURL(url);
                let waiting = false;
                port.onmessage = event => {
                    waiting = true;
                    worker.postMessage(event.data);
                };
                worker.onmessage = ({data}) => {
                    if (!waiting) return;
                    waiting = false;
                    port.postMessage(typeof data === 'string' && data.length <= 1048576
                        ? data : '{"error":"script answer too large"}');
                };
                worker.onerror = () => {
                    if (waiting) port.postMessage('{"error":"script failed"}');
                    waiting = false;
                };
            };
            </script>
            """.toByteArray(),
            Base64.NO_WRAP,
        )
    }
}
