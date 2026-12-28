package com.sumiya.mangareader

import android.Manifest
import android.app.AlertDialog
import android.content.ActivityNotFoundException
import android.content.ContentResolver
import android.content.Intent
import android.content.pm.PackageManager
import android.database.ContentObserver
import android.hardware.input.InputManager
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.os.Message
import android.os.Messenger
import android.os.Parcelable
import android.os.RemoteException
import android.provider.Settings
import android.util.Log
import android.view.Gravity
import android.view.InputDevice
import android.view.KeyEvent
import android.view.MotionEvent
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
    private var handover: String? = null

    override fun createSplashView(): View? =
        handover?.let { opening(it) } ?: super.createSplashView()

    override fun onCreate(savedInstanceState: Bundle?) {
        if (savedInstanceState == null && !isOld(intent) &&
            intent.component?.className == "com.sumiya.mangareader.ProfileWindow"
        ) {
            Host.requestedProfile = intent.getStringExtra(SwitchActivity.TARGET)
            handover = intent.getStringExtra(SwitchActivity.OPENING)
            intent.removeExtra(SwitchActivity.TARGET)
        }
        savedInstanceState?.getStringArray(ASKED)?.forEach { line ->
            val (code, request, file) = line.split('\n', limit = 3)
            asked[code.toInt()] = Asked(request.toLong(), file.ifEmpty { null })
        }
        val closing = Host.handover
        if (closing != null) handover = closing
        Host.made(this, lastNonConfigurationInstance != null)
        super.onCreate(savedInstanceState)
        if (closing != null) {
            // Return to the handover window underneath, not a second Rune host.
            finish()
            return
        }
        if (Host.waiting) {
            restoring = savedInstanceState?.getByteArray(KEY_SAVED_STATE)
            runeView.postDelayed({
                if (Host.waiting && handover == null && !isDestroyed) {
                    loading = opening(getString(R.string.opening_library)).also {
                        addContentView(it, ViewGroup.LayoutParams(-1, -1))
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
        controllers.listen()
    }

    override fun onPause() {
        Host.resumed(false)
        controllers.stop()
        super.onPause()
    }

    override fun onStart() {
        // Rune can ask for pages again from its visibility callback in super.onStart.
        Host.shown()
        super.onStart()
        if (Build.VERSION.SDK_INT >= 31) {
            contentResolver.registerContentObserver(
                Settings.Secure.getUriFor("navigation_mode"), false, navigation,
            )
            navigation.onChange(false)
        }
    }

    override fun onStop() {
        if (Build.VERSION.SDK_INT >= 31) contentResolver.unregisterContentObserver(navigation)
        super.onStop()
        // Rune has no visibility callback before its first frame. A picker or check
        // covering the window counts as hidden too; a replacement window does not.
        if (!isChangingConfigurations) Host.hidden(this)
    }

    override fun onWindowFocusChanged(hasFocus: Boolean) {
        super.onWindowFocusChanged(hasFocus)
        // Dialogs and choosers bring the bars back.
        if (hasFocus) dress() else controllers.release()
    }

    private val controllers by lazy { Controllers(getSystemService(InputManager::class.java)) }

    override fun dispatchKeyEvent(event: KeyEvent): Boolean {
        if (event.action == KeyEvent.ACTION_DOWN) hideRevealedBars()
        if (controllers.key(event)) {
            Host.touch()
            return true
        }
        return super.dispatchKeyEvent(event)
    }

    override fun dispatchGenericMotionEvent(event: MotionEvent): Boolean {
        if (controllers.move(event)) {
            hideRevealedBars()
            Host.touch()
            return true
        }
        return super.dispatchGenericMotionEvent(event)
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

    private var gestureNavigation = false
    private val navigation = object : ContentObserver(Handler(Looper.getMainLooper())) {
        override fun onChange(selfChange: Boolean) {
            val gestures = Settings.Secure.getInt(contentResolver, "navigation_mode", 0) == 2
            if (gestures != gestureNavigation) {
                gestureNavigation = gestures
                dress()
            }
        }
    }

    override fun dispatchTouchEvent(event: MotionEvent): Boolean {
        if (event.actionMasked == MotionEvent.ACTION_DOWN) hideRevealedBars()
        return super.dispatchTouchEvent(event)
    }

    private fun hideRevealedBars() {
        // With normal system gestures a swipe from the top leaves the bars on screen.
        if (Build.VERSION.SDK_INT >= 31 && gestureNavigation && Host.bare) {
            val shown = window.decorView.rootWindowInsets
            if (shown != null && (shown.isVisible(WindowInsets.Type.statusBars()) ||
                    shown.isVisible(WindowInsets.Type.navigationBars()))
            ) {
                window.insetsController?.hide(WindowInsets.Type.systemBars())
            }
        }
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
            // Sticky immersion gives the book the first swipe meant for Back.
            bars.systemBarsBehavior = if (Build.VERSION.SDK_INT >= 31 && gestureNavigation) {
                WindowInsetsController.BEHAVIOR_DEFAULT
            } else {
                WindowInsetsController.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
            }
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
            Intent(Intent.ACTION_OPEN_DOCUMENT_TREE).apply {
                if (kinds.singleOrNull() == "write") addFlags(Intent.FLAG_GRANT_WRITE_URI_PERMISSION)
            }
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
    private fun off(request: Long, exporting: Boolean = false, act: () -> List<String>) {
        val task = {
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
        when {
            exporting -> Host.export(task)
            request == NOBODY -> Host.arrivals.execute(task)
            else -> Host.work.execute(task)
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

    private fun put(request: Long, uri: Uri, from: File) = off(request, exporting = true) {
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
        if (intent?.action == Intent.ACTION_VIEW && Host.refuseDuringSwitch()) return true
        val uri = intent?.data
        if (intent?.action != Intent.ACTION_VIEW || uri?.scheme != ContentResolver.SCHEME_CONTENT) {
            return super.dispatchViewIntent(intent)
        }
        if (!isOld(intent)) take(NOBODY, uri, intent.flags)
        return true
    }

    override fun dispatchShareIntent(intent: Intent?): Boolean {
        if (intent?.action != Intent.ACTION_SEND || isOld(intent)) return false
        if (Host.refuseDuringSwitch()) return true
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

private class Controllers(private val manager: InputManager) : InputManager.InputDeviceListener {
    // A replacement activity resumes the same native process. Keep the ids so a
    // pad unplugged between the two activities cannot leave a permanent slot.
    private companion object {
        val pads = android.util.SparseArray<InputDevice>()
    }
    private val held = android.util.SparseIntArray()

    fun listen() {
        manager.registerInputDeviceListener(this, null)
        manager.inputDeviceIds.forEach(::onInputDeviceAdded)
        for (i in pads.size() - 1 downTo 0) {
            val id = pads.keyAt(i)
            if (manager.getInputDevice(id) == null) onInputDeviceRemoved(id)
        }
    }

    fun stop() {
        manager.unregisterInputDeviceListener(this)
        release()
    }

    fun release() {
        held.clear()
        Host.controllersReleased()
    }

    override fun onInputDeviceAdded(id: Int) {
        val device = manager.getInputDevice(id) ?: return
        if (!device.supportsSource(InputDevice.SOURCE_GAMEPAD) &&
            !device.supportsSource(InputDevice.SOURCE_JOYSTICK)
        ) {
            onInputDeviceRemoved(id)
            return
        }
        if (pads[id] == null) Host.controllerConnected(id, true)
        pads.put(id, device)
    }

    override fun onInputDeviceChanged(id: Int) = onInputDeviceAdded(id)

    override fun onInputDeviceRemoved(id: Int) {
        if (pads[id] != null) {
            pads.remove(id)
            held.delete(id)
            Host.controllerConnected(id, false)
        }
    }

    fun key(event: KeyEvent): Boolean {
        if (event.action != KeyEvent.ACTION_DOWN && event.action != KeyEvent.ACTION_UP) return false
        val id = event.deviceId
        val gamepad = event.isFromSource(InputDevice.SOURCE_GAMEPAD) ||
            event.isFromSource(InputDevice.SOURCE_JOYSTICK)
        if (!gamepad && !(event.isFromSource(InputDevice.SOURCE_DPAD) && pads[id] != null)) return false
        val code = if (gamepad && event.keyCode == KeyEvent.KEYCODE_BACK) {
            KeyEvent.KEYCODE_BUTTON_B
        } else event.keyCode
        val bit = when (code) {
            in KeyEvent.KEYCODE_DPAD_UP..KeyEvent.KEYCODE_DPAD_RIGHT -> 1 shl (code - KeyEvent.KEYCODE_DPAD_UP)
            in KeyEvent.KEYCODE_BUTTON_A..KeyEvent.KEYCODE_BUTTON_SELECT -> 16 shl (code - KeyEvent.KEYCODE_BUTTON_A)
            else -> return false
        }
        val down = event.action == KeyEvent.ACTION_DOWN
        val pressed = held[id]
        if (down && event.repeatCount != 0) return pressed and bit != 0
        if (!down) {
            // B may have closed the reader before its release. Rune must not
            // receive half a press and navigate back a second time.
            if (pressed and bit == 0) return false
            held.put(id, pressed and bit.inv())
            Host.controllerKey(id, code, false)
            return true
        }
        if (code == KeyEvent.KEYCODE_BUTTON_L2 || code == KeyEvent.KEYCODE_BUTTON_R2) {
            // Some drivers synthesize a digital key halfway down the analog axis.
            val left = code == KeyEvent.KEYCODE_BUTTON_L2
            val device = pads[id]
            if (device?.getMotionRange(if (left) MotionEvent.AXIS_LTRIGGER else MotionEvent.AXIS_RTRIGGER) != null ||
                device?.getMotionRange(if (left) MotionEvent.AXIS_BRAKE else MotionEvent.AXIS_GAS) != null
            ) {
                held.put(id, pressed or bit)
                return true
            }
        }
        if (!Host.controllerKey(id, code, true)) return false
        held.put(id, pressed or bit)
        return true
    }

    fun move(event: MotionEvent): Boolean {
        if (event.action != MotionEvent.ACTION_MOVE || !event.isFromSource(InputDevice.SOURCE_JOYSTICK)) {
            return false
        }
        val device = pads[event.deviceId] ?: event.device ?: return false
        fun range(axis: Int) = device.getMotionRange(axis, InputDevice.SOURCE_JOYSTICK)
        fun flat(axis: Int) = range(axis)?.flat ?: 0f
        val z = range(MotionEvent.AXIS_Z) != null && range(MotionEvent.AXIS_RZ) != null
        val rx = if (z) MotionEvent.AXIS_Z else MotionEvent.AXIS_RX
        val ry = if (z) MotionEvent.AXIS_RZ else MotionEvent.AXIS_RY
        val left = if (range(MotionEvent.AXIS_LTRIGGER) != null) MotionEvent.AXIS_LTRIGGER else MotionEvent.AXIS_BRAKE
        val right = if (range(MotionEvent.AXIS_RTRIGGER) != null) MotionEvent.AXIS_RTRIGGER else MotionEvent.AXIS_GAS
        val x = MotionEvent.AXIS_X
        val y = MotionEvent.AXIS_Y
        val hx = MotionEvent.AXIS_HAT_X
        val hy = MotionEvent.AXIS_HAT_Y
        // A whole hat press can be batched into one dispatch.
        for (sample in 0..event.historySize) {
            fun value(axis: Int) = if (sample == event.historySize) event.getAxisValue(axis)
                else event.getHistoricalAxisValue(axis, sample)
            if (!Host.controllerMoved(
                    event.deviceId, value(x), flat(x), value(y), flat(y),
                    value(rx), flat(rx), value(ry), flat(ry), value(left), flat(left),
                    value(right), flat(right), value(hx), flat(hx), value(hy), flat(hy),
                )
            ) return false
        }
        return true
    }
}

private fun android.app.Activity.opening(message: String) = TextView(this).apply {
    gravity = Gravity.CENTER
    text = message
    setBackgroundResource(R.color.ground)
    setTextColor(getColor(R.color.accent))
}

/** A window in its own process. Hand the request on only after clean shutdown AND
 * binder death; the old profile stays selected on disk until the new one opens. */
class SwitchActivity : android.app.Activity() {
    private val main = Handler(Looper.getMainLooper())
    private var clean = false
    private var visible = false
    private var closed: Messenger? = null
    private var ended = false

    @Deprecated("For Android 12 and earlier")
    override fun onBackPressed() {
        moveTaskToBack(true)
    }

    override fun onResume() {
        super.onResume()
        visible = true
        proceed()
    }

    override fun onPause() {
        visible = false
        super.onPause()
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        setContentView(opening(intent.getStringExtra(OPENING) ?: getString(R.string.opening_library)))
        if (Build.VERSION.SDK_INT >= 33) {
            onBackInvokedDispatcher.registerOnBackInvokedCallback(
                android.window.OnBackInvokedDispatcher.PRIORITY_DEFAULT,
            ) { moveTaskToBack(true) }
        }
        @Suppress("DEPRECATION")
        val door = intent.getParcelableExtra<Messenger>(DOOR)
        if (door == null) {
            ended = true
            return
        }
        val reply = Messenger(Handler(main.looper) { message ->
            if (message.what == CLOSED) {
                clean = message.arg1 == 1
                closed = door
                proceed()
            }
            true
        })
        try {
            door.binder.linkToDeath({ main.post { ended = true; proceed() } }, 0)
            door.send(Message.obtain(null, CLOSE).apply { replyTo = reply })
        } catch (_: RemoteException) {
            ended = true
        }
    }

    // Keep the handover on the task while it is in the background. Android
    // must not be asked to bring the new profile to the front uninvited.
    private fun proceed() {
        if (!visible || isDestroyed || isFinishing) return
        if (!ended) {
            val door = closed ?: return
            closed = null
            try {
                door.send(Message.obtain(null, END))
                return
            } catch (_: RemoteException) {
                ended = true
            }
        }
        val next = Intent(Intent.ACTION_MAIN)
            .setClassName(this, "com.sumiya.mangareader.ProfileWindow")
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TASK)
        next.putExtra(TARGET, if (clean) intent.getStringExtra(TARGET) else FAILED)
        if (clean) next.putExtra(OPENING, intent.getStringExtra(OPENING))
        startActivity(next)
        finish()
    }

    companion object {
        const val DOOR = "door"
        const val TARGET = "profile"
        const val OPENING = "opening"
        const val FAILED = "!"
        const val CLOSE = 1
        const val CLOSED = 2
        const val END = 3
    }
}
