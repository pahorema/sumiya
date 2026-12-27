package com.sumiya.mangareader

import android.Manifest
import android.app.AlertDialog
import android.content.ActivityNotFoundException
import android.content.ContentResolver
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.Parcelable
import android.util.Log
import android.view.Gravity
import android.view.View
import android.view.ViewGroup
import android.view.WindowInsets
import android.view.WindowInsetsController
import android.view.WindowManager
import android.widget.TextView
import dev.rune.RuneActivity
import java.io.File

/** The one window. Rune draws in it; here is only what a person does with the system around it. */
class MainActivity : RuneActivity() {
    /** What was asked, until the answer comes: maybe to the next activity, or the next process. */
    private class Asked(val request: Long, val file: String?)

    private val asked = HashMap<Int, Asked>()
    private var restoring: ByteArray? = null
    private var loading: TextView? = null

    override fun onCreate(savedInstanceState: Bundle?) {
        savedInstanceState?.getStringArray(ASKED)?.forEach { line ->
            val (code, request, file) = line.split('\n', limit = 3)
            asked[code.toInt()] = Asked(request.toLong(), file.ifEmpty { null })
        }
        Host.made(this, lastNonConfigurationInstance != null)
        super.onCreate(savedInstanceState)
        if (Host.waiting) {
            restoring = savedInstanceState?.getByteArray(KEY_SAVED_STATE)
            runeView.postDelayed({
                if (Host.waiting && !isDestroyed) {
                    loading = TextView(this).apply {
                        gravity = Gravity.CENTER
                        setText(R.string.opening_library)
                        setBackgroundResource(R.color.ground)
                        addContentView(this, ViewGroup.LayoutParams(-1, -1))
                    }
                }
            }, 250)
        }
        // Pages go under the camera too; what must be touched keeps clear of it by itself.
        window.attributes = window.attributes.apply {
            layoutInDisplayCutoutMode = if (Build.VERSION.SDK_INT >= 30) {
                WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_ALWAYS
            } else {
                WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES
            }
        }
        // The colour under the buttons of the system is ours.
        window.isNavigationBarContrastEnforced = false
        dress()
    }

    /** Rune has already consumed and cleared the bundle from onCreate. */
    fun restorePlace() {
        runeView.restoreSavedState(restoring)
        restoring = null
    }

    fun started() {
        loading?.let { (it.parent as ViewGroup).removeView(it) }
        loading = null
        runeView.postWake()
    }

    override fun onResume() {
        super.onResume()
        Host.resumed(true)
    }

    override fun onPause() {
        Host.resumed(false)
        super.onPause()
    }

    override fun onStart() {
        // Rune can ask for pages again from its visibility callback in super.onStart.
        Host.shown()
        super.onStart()
    }

    override fun onStop() {
        super.onStop()
        // Rune has no visibility callback before its first frame. A picker or check
        // covering the window counts as hidden too; a replacement window does not.
        if (!isChangingConfigurations) Host.hidden(this)
    }

    override fun onWindowFocusChanged(hasFocus: Boolean) {
        super.onWindowFocusChanged(hasFocus)
        // Dialogs and choosers bring the bars back.
        if (hasFocus) dress()
    }

    override fun onUserInteraction() {
        super.onUserInteraction()
        Host.touch()
    }

    override fun onSaveInstanceState(outState: Bundle) {
        super.onSaveInstanceState(outState)
        restoring?.let { outState.putByteArray(KEY_SAVED_STATE, it) }
        val lines = asked.map { (code, it) -> "$code\n${it.request}\n${it.file.orEmpty()}" }
        outState.putStringArray(ASKED, lines.toTypedArray())
    }

    /** Bars of the system and light of the screen, as the reader wants them now. */
    fun dress() {
        if (Host.awake) {
            window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        } else {
            window.clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        }
        if (Build.VERSION.SDK_INT >= 30) {
            val bars = window.insetsController ?: return
            bars.systemBarsBehavior =
                WindowInsetsController.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
            if (Host.bare) {
                bars.hide(WindowInsets.Type.systemBars())
            } else {
                bars.show(WindowInsets.Type.systemBars())
            }
        } else {
            @Suppress("DEPRECATION")
            window.decorView.apply {
                val hidden = View.SYSTEM_UI_FLAG_FULLSCREEN or
                    View.SYSTEM_UI_FLAG_HIDE_NAVIGATION or
                    View.SYSTEM_UI_FLAG_IMMERSIVE_STICKY
                systemUiVisibility = if (Host.bare) {
                    systemUiVisibility or hidden
                } else {
                    systemUiVisibility and hidden.inv()
                }
            }
        }
    }

    fun askNotifications() {
        if (Build.VERSION.SDK_INT >= 33 &&
            checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) !=
            PackageManager.PERMISSION_GRANTED
        ) {
            requestPermissions(
                arrayOf(Manifest.permission.POST_NOTIFICATIONS),
                REQUEST_CODE_POST_NOTIFICATIONS,
            )
        }
    }

    // ── Choosing documents ───────────────────────────────────────────────────────────
    private fun ask(intent: Intent, what: Asked) {
        val code = (FIRST until FIRST + MOST).firstOrNull { it !in asked }
        if (code == null) {
            Host.answered(what.request, null)
            return
        }
        asked[code] = what
        try {
            @Suppress("DEPRECATION")
            startActivityForResult(intent, code)
        } catch (e: ActivityNotFoundException) {
            Log.w(TAG, "nothing chooses documents here", e)
            asked.remove(code)
            Host.answered(what.request, null)
        }
    }

    /** [kinds]: of the files to show; none for all of them. */
    fun choose(request: Long, folder: Boolean, kinds: List<String>) {
        val intent = if (folder) {
            Intent(Intent.ACTION_OPEN_DOCUMENT_TREE)
        } else {
            Intent(Intent.ACTION_OPEN_DOCUMENT)
                .addCategory(Intent.CATEGORY_OPENABLE)
                .setType(kinds.singleOrNull() ?: "*/*")
                .putExtra(Intent.EXTRA_MIME_TYPES, kinds.ifEmpty { listOf("*/*") }.toTypedArray())
        }
        ask(
            intent.addFlags(
                Intent.FLAG_GRANT_READ_URI_PERMISSION or
                    Intent.FLAG_GRANT_PERSISTABLE_URI_PERMISSION,
            ),
            Asked(request, null),
        )
    }

    /** Ask where a file of ours goes, or the files of a folder, and take them there. */
    fun deliver(request: Long, file: File) {
        val intent = if (file.isDirectory) {
            Intent(Intent.ACTION_OPEN_DOCUMENT_TREE)
        } else {
            Intent(Intent.ACTION_CREATE_DOCUMENT)
                .addCategory(Intent.CATEGORY_OPENABLE)
                .setType(SafDocuments.kind(file.name))
                .putExtra(Intent.EXTRA_TITLE, file.name)
        }
        ask(intent, Asked(request, file.path))
    }

    @Suppress("DEPRECATION")
    @Deprecated("The replacement is in AndroidX, which Rune does without")
    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        val what = asked.remove(requestCode)
        if (what == null) {
            super.onActivityResult(requestCode, resultCode, data)
            return
        }
        val uri = data?.data
        when {
            uri == null || resultCode != RESULT_OK -> Host.answered(what.request, null)
            what.file == null -> take(what.request, uri, data.flags)
            else -> put(what.request, uri, File(what.file))
        }
    }

    private fun describe(uri: Uri) = listOf(
        uri.toString(),
        SafDocuments.name(applicationContext, uri),
        if (SafDocuments.isTree(uri)) "1" else "0",
    )

    /** Work with documents, off the thread of the window. What goes wrong is said, once. */
    private fun off(request: Long, act: () -> List<String>) {
        val executor = if (request == NOBODY) Host.arrivals else Host.work
        executor.execute {
            val made = try {
                act()
            } catch (e: Exception) {
                Log.w(TAG, "documents", e)
                runOnUiThread {
                    if (!isFinishing && !isDestroyed) {
                        AlertDialog.Builder(this)
                            .setMessage(e.localizedMessage ?: e.toString())
                            .setPositiveButton(android.R.string.ok, null)
                            .show()
                    }
                }
                null
            }
            Host.answered(request, made)
        }
    }

    private fun take(request: Long, uri: Uri, flags: Int) = off(request) {
        val persistable = request != NOBODY || flags and Intent.FLAG_GRANT_PERSISTABLE_URI_PERMISSION != 0
        if ((persistable && SafDocuments.keep(applicationContext, uri)) || SafDocuments.isTree(uri)) {
            describe(uri)
        } else {
            val copy = SafDocuments.borrow(applicationContext, uri)
            listOf(copy.path, copy.name, "0")
        }
    }

    private fun put(request: Long, uri: Uri, from: File) = off(request) {
        // A missing staged folder must never turn a chosen tree into a disposable file.
        if (from.isDirectory || (SafDocuments.isTree(uri) && uri.pathSegments.size == 2)) {
            SafDocuments.fillTree(applicationContext, uri, from)
        } else {
            SafDocuments.fill(applicationContext, uri, from)
        }
        describe(uri)
    }

    // ── What other programs send ─────────────────────────────────────────────────────
    private fun isOld(intent: Intent) =
        (intent.flags and Intent.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY) != 0

    /** A comic opened with Sumiya. Links of our own go on to Rune. */
    override fun dispatchViewIntent(intent: Intent?): Boolean {
        val uri = intent?.data
        if (intent?.action != Intent.ACTION_VIEW || uri?.scheme != ContentResolver.SCHEME_CONTENT) {
            return super.dispatchViewIntent(intent)
        }
        if (!isOld(intent)) take(NOBODY, uri, intent.flags)
        return true
    }

    override fun dispatchShareIntent(intent: Intent?): Boolean {
        if (intent?.action != Intent.ACTION_SEND || isOld(intent)) return false
        val uri = if (Build.VERSION.SDK_INT >= 33) {
            intent.getParcelableExtra(Intent.EXTRA_STREAM, Uri::class.java)
        } else {
            @Suppress("DEPRECATION")
            intent.getParcelableExtra<Parcelable>(Intent.EXTRA_STREAM) as? Uri
        }
        if (uri?.scheme != ContentResolver.SCHEME_CONTENT) return false
        take(NOBODY, uri, intent.flags)
        return true
    }

    private companion object {
        const val TAG = "Sumiya"
        const val ASKED = "com.sumiya.mangareader.asked"

        /** Codes of our requests, away from those of [RuneActivity]. */
        const val FIRST = 0x5300
        const val MOST = 16

        /** A request nobody made: the documents were sent. */
        const val NOBODY = 0L
    }
}
