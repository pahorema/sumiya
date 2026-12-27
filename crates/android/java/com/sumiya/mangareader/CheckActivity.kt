package com.sumiya.mangareader

import android.annotation.SuppressLint
import android.app.Activity
import android.app.AlertDialog
import android.content.Intent
import android.graphics.Bitmap
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.view.ViewGroup
import android.webkit.CookieManager
import android.webkit.RenderProcessGoneDetail
import android.webkit.WebResourceRequest
import android.webkit.WebStorage
import android.webkit.WebView
import android.webkit.WebViewClient
import android.widget.Button
import android.widget.LinearLayout
import android.widget.TextView
import android.window.OnBackInvokedDispatcher

/**
 * A site that asks for a person, in a browser only they operate. When they are done they are
 * asked whether the extension may have the cookies of that site, and only a yes sends them.
 */
class CheckActivity : Activity() {
    private lateinit var view: WebView
    private lateinit var site: Uri
    private var request = 0L
    private var answered = false
    private var question: AlertDialog? = null

    @SuppressLint("SetJavaScriptEnabled")
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        request = intent.getLongExtra(REQUEST, 0)
        if (request !in checks) {
            answered = true
            finish()
            return
        }
        checks[request] = this
        site = intent.data!!
        view = WebView(this)
        clearSite()
        view.settings.javaScriptEnabled = true
        view.settings.domStorageEnabled = true
        view.settings.userAgentString = intent.getStringExtra(AGENT)
        view.webViewClient = object : WebViewClient() {
            // Frames of the service that checks come from elsewhere; the page does not.
            override fun shouldOverrideUrlLoading(view: WebView, request: WebResourceRequest) =
                request.isForMainFrame && !isHere(request.url)

            override fun onPageStarted(view: WebView, url: String, favicon: Bitmap?) {
                if (!isHere(Uri.parse(url))) view.stopLoading()
            }

            override fun onRenderProcessGone(view: WebView, detail: RenderProcessGoneDetail): Boolean {
                answer(null)
                return true
            }
        }
        val gap = (16 * resources.displayMetrics.density).toInt()
        val bar = LinearLayout(this).apply {
            gravity = android.view.Gravity.CENTER_VERTICAL
            setPadding(gap, gap / 2, gap, gap / 2)
            addView(
                TextView(context).apply {
                    text = intent.getStringExtra(TITLE)
                    textSize = 15f
                },
                LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f),
            )
            addView(
                Button(context).apply {
                    setText(android.R.string.ok)
                    setOnClickListener { ask() }
                },
            )
        }
        setContentView(
            LinearLayout(this).apply {
                orientation = LinearLayout.VERTICAL
                fitsSystemWindows = true
                addView(bar)
                addView(view, LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, 0, 1f))
            },
        )
        if (Build.VERSION.SDK_INT >= 33) {
            onBackInvokedDispatcher.registerOnBackInvokedCallback(
                OnBackInvokedDispatcher.PRIORITY_DEFAULT,
                ::goBack,
            )
        }
        view.loadUrl(site.toString())
    }

    private fun isHere(url: Uri) = url.scheme == site.scheme && url.authority == site.authority

    private fun goBack() {
        if (view.canGoBack()) view.goBack() else ask()
    }

    @Deprecated("Only called before Android 13")
    override fun onBackPressed() = goBack()

    private fun ask() {
        question = AlertDialog.Builder(this)
            .setMessage(intent.getStringExtra(QUESTION))
            .setPositiveButton(android.R.string.ok) { _, _ ->
                val found = CookieManager.getInstance().getCookie(site.toString()).orEmpty()
                answer(found.split(';').map(String::trim).filter { '=' in it })
            }
            .setNegativeButton(android.R.string.cancel) { _, _ -> answer(null) }
            .show()
    }

    private fun answer(cookies: List<String>?) {
        if (!answered && checks[request] === this) {
            answered = true
            checks.remove(request)
            Host.answered(request, cookies)
        }
        finish()
    }

    private fun clearSite() {
        CookieManager.getInstance().removeAllCookies(null)
        WebStorage.getInstance().deleteAllData()
        view.clearCache(true)
    }

    override fun onDestroy() {
        question?.dismiss()
        if (::view.isInitialized) {
            // The profile is shared. A new check can start before this activity leaves.
            if (checks.values.none { it != null && it !== this }) clearSite()
            view.destroy()
        }
        if (!answered && checks[request] === this) {
            if (isFinishing) answer(null) else checks[request] = null
        }
        super.onDestroy()
    }

    companion object {
        private const val REQUEST = "request"
        private const val AGENT = "agent"
        private const val TITLE = "title"
        private const val QUESTION = "question"

        // On the main thread. Null while Android is making or recreating the activity.
        private val checks = mutableMapOf<Long, CheckActivity?>()

        fun open(window: Activity, request: Long, url: String, agent: String, title: String, question: String) {
            checks[request] = null
            window.startActivity(
                Intent(window, CheckActivity::class.java)
                    .setData(Uri.parse(url))
                    .putExtra(REQUEST, request)
                    .putExtra(AGENT, agent)
                    .putExtra(TITLE, title)
                    .putExtra(QUESTION, question),
            )
        }

        fun close(request: Long) {
            val activity = checks[request]
            if (activity != null) {
                activity.answer(null)
            } else if (request in checks) {
                checks.remove(request)
                Host.answered(request, null)
            }
        }
    }
}
