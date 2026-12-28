package com.sumiya.mangareader

import android.app.AlertDialog
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.PackageManager
import android.content.pm.ShortcutInfo
import android.content.pm.ShortcutManager
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.ColorSpace
import android.graphics.ImageDecoder
import android.graphics.drawable.Icon
import android.hardware.display.DisplayManager
import android.net.ConnectivityManager
import android.net.Network
import android.net.NetworkCapabilities
import android.net.Uri
import android.os.BatteryManager
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.os.PowerManager
import android.os.SystemClock
import android.provider.Settings
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.security.keystore.KeyPermanentlyInvalidatedException
import android.util.AtomicFile
import android.view.Display
import java.io.ByteArrayOutputStream
import java.io.File
import java.lang.ref.WeakReference
import java.nio.ByteBuffer
import java.security.KeyStore
import java.security.UnrecoverableKeyException
import java.util.UUID
import java.util.concurrent.ExecutorService
import java.util.concurrent.Executors
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

/**
 * What the Rust half (`crates/platform/src/android`) asks Android for.
 *
 * Calls from Rust can come from any thread. Most return a number or bytes at once. Some ask
 * another program and send its answer later. A zero separates texts in a byte array.
 * Exceptions reach the other side as file errors.
 */
object Host {
    private const val POWER = 0
    private const val NETWORK = 1
    private const val SHOWN = 2
    private const val DOWNLOADS_STOPPED = 3
    private const val DOWNLOAD_ACTION = 4
    private const val HIDDEN = 5

    private const val KEY = "sumiya.secrets"
    private const val SEAL = "AES/GCM/NoPadding"
    private const val NONCE = 12

    private lateinit var context: Context
    private val main = Handler(Looper.getMainLooper())
    private var window = WeakReference<MainActivity>(null)

    /** A slow sender must not hold up an export or a system question. */
    val work: ExecutorService = Executors.newSingleThreadExecutor()
    val arrivals: ExecutorService = Executors.newSingleThreadExecutor()
    private val services = Executors.newSingleThreadExecutor()
    private val start = WindowStart()
    private var visible = false
    private var resumed = false
    val waiting get() = start.waiting

    /** What the window was last told, for the next one. */
    var bare = false
        private set
    var awake = false
        private set

    @Volatile
    private var touched = SystemClock.uptimeMillis()

    @JvmStatic
    private external fun attach(context: Context)

    @JvmStatic
    private external fun signal(what: Int, link: ByteArray? = null)

    @JvmStatic
    private external fun answer(request: Long, chosen: ByteArray?)

    @JvmStatic
    private external fun prepare(): Boolean

    @JvmStatic
    external fun cancelled(): Boolean

    @JvmStatic
    private external fun enter()

    @JvmStatic
    private external fun act(link: ByteArray): Boolean

    @JvmStatic
    external fun controllerConnected(id: Int, on: Boolean)
    @JvmStatic
    external fun controllersReleased()
    @JvmStatic
    external fun controllerKey(id: Int, code: Int, down: Boolean): Boolean
    @JvmStatic
    external fun controllerMoved(
        id: Int,
        x: Float, xf: Float, y: Float, yf: Float,
        rx: Float, rxf: Float, ry: Float, ryf: Float,
        l: Float, lf: Float, r: Float, rf: Float,
        hx: Float, hxf: Float, hy: Float, hyf: Float,
    ): Boolean

    @JvmStatic
    fun controllerBattery(id: Long): Long {
        if (Build.VERSION.SDK_INT < 31) return -1
        val battery = android.view.InputDevice.getDevice(id.toInt())?.batteryState ?: return -1
        val charge = battery.capacity
        return if (battery.isPresent && charge in 0f..1f) (100 * charge).toLong() else -1
    }

    private val watchingHeat = java.util.concurrent.atomic.AtomicBoolean()
    @Volatile
    private var heat = PowerManager.THERMAL_STATUS_NONE

    @JvmStatic
    fun hot(): Long {
        if (watchingHeat.compareAndSet(false, true)) {
            val power = context.getSystemService(PowerManager::class.java)
            heat = power.currentThermalStatus
            power.addThermalStatusListener {
                heat = it
                signal(POWER)
            }
        }
        return if (heat >= PowerManager.THERMAL_STATUS_SEVERE) 1 else 0
    }

    @JvmStatic
    fun profileMismatch(text: String): Long {
        main.post { android.widget.Toast.makeText(context, text, android.widget.Toast.LENGTH_LONG).show() }
        return 0
    }

    @JvmStatic
    fun hasAvif(): Long =
        if (Build.VERSION.SDK_INT >= 31 || ImageDecoder.isMimeTypeSupported("image/avif")) 1 else 0

    // ── The handover to a fresh process ────────────────────────────────────────────
    private val closing get() = start.handover != null
    val handover get() = start.handover?.opening

    @JvmStatic
    fun switching(): Long = if (closing) 1 else 0

    fun refuseDuringSwitch(): Boolean {
        val message = start.handover?.refused ?: return false
        profileMismatch(message)
        return true
    }

    fun export(copy: () -> Unit) {
        if (!start.export(work, copy)) refuseDuringSwitch()
    }
    @Volatile
    var profile = ""
        private set
    @Volatile
    var requestedProfile: String? = null

    @JvmStatic
    fun nextProfile(): ByteArray {
        val wanted = requestedProfile ?: return ByteArray(0)
        requestedProfile = null
        // The empty id is the first profile, not the absence of a request.
        return ":$wanted".toByteArray()
    }

    @JvmStatic
    fun useProfile(id: String): Long {
        profile = id
        return 0
    }

    @JvmStatic
    private external fun closeForSwitch(): Boolean

    @JvmStatic
    fun switchProfile(id: String, opening: String, refused: String): Long {
        val activity = window.get()?.takeUnless { it.isFinishing || it.isDestroyed }
            ?: throw UnsupportedOperationException("no window")
        check(!closing && resumed)
        val door = android.os.Messenger(Handler(main.looper) { message ->
            when (message.what) {
                SwitchActivity.CLOSE -> {
                    val reply = message.replyTo
                    services.execute {
                        val ok = closeForSwitch()
                        try {
                            // If it dies before acknowledging shutdown, the next start
                            // must never reuse the services that have just closed.
                            reply.binder.linkToDeath({
                                android.os.Process.killProcess(android.os.Process.myPid())
                            }, 0)
                            reply.send(android.os.Message.obtain(null, SwitchActivity.CLOSED, if (ok) 1 else 0, 0))
                        } catch (_: android.os.RemoteException) {
                            // The other window was taken away. No profile has been changed.
                            android.os.Process.killProcess(android.os.Process.myPid())
                        }
                    }
                }
                SwitchActivity.END -> android.os.Process.killProcess(android.os.Process.myPid())
            }
            true
        })
        val launched = start.switch(WindowStart.Handover(opening, refused)) {
            activity.startActivity(
                Intent(activity, SwitchActivity::class.java)
                    .putExtra(SwitchActivity.DOOR, door)
                    .putExtra(SwitchActivity.TARGET, id)
                    .putExtra(SwitchActivity.OPENING, opening)
                    .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TASK),
            )
        }
        return if (launched) 0 else 1
    }

    // ── Towards Rust ─────────────────────────────────────────────────────────────────
    fun open(application: Context) {
        context = application
        attach(application)
        val power = object : BroadcastReceiver() {
            override fun onReceive(context: Context, intent: Intent) = signal(POWER)
        }
        val changes = IntentFilter(Intent.ACTION_BATTERY_CHANGED).apply {
            addAction(PowerManager.ACTION_POWER_SAVE_MODE_CHANGED)
        }
        if (Build.VERSION.SDK_INT >= 33) {
            context.registerReceiver(power, changes, Context.RECEIVER_NOT_EXPORTED)
        } else {
            context.registerReceiver(power, changes)
        }
        connectivity().registerDefaultNetworkCallback(Link, main)
        Link.sample()
    }

    fun made(activity: MainActivity, retained: Boolean) {
        window = WeakReference(activity)
        // Start while Rune is preparing its host, not after the first frame.
        start.made(retained, ::openServices)
        if (!retained) {
            bare = false
            awake = false
        }
    }

    private fun openServices() {
        services.execute {
            val success = prepare()
            main.post {
                start.prepared(success)
                if (waiting && success) {
                    enterWhenReady()
                    signal(if (visible) SHOWN else HIDDEN)
                }
            }
        }
    }

    /** Rune needs its window on this thread. Opening a database belongs on another. */
    @JvmStatic
    fun waitForServices(): Long {
        start.requested()
        return 0
    }

    private fun enterWhenReady() {
        start.enter(window.get()?.takeUnless { it.isDestroyed }) { activity ->
            activity.restorePlace()
            enter()
            activity.started()
        }
    }

    fun shown() {
        if (closing) return
        visible = true
        touch()
        Link.sample()
        // The user may have freed space and returned to the same activity.
        if (waiting) start.made(true, ::openServices)
        enterWhenReady()
        if (!waiting) signal(SHOWN)
    }

    fun hidden(activity: MainActivity) {
        if (window.get() === activity) {
            visible = false
            signal(HIDDEN)
        }
    }

    fun resumed(on: Boolean) {
        resumed = on
        if (on && !closing) askToInstall()
    }

    fun askToInstall() {
        if (resumed) window.get()?.let(Installer::ask)
    }

    fun downloadsStopped() = signal(DOWNLOADS_STOPPED)
    fun downloadAction(link: String) = signal(DOWNLOAD_ACTION, link.toByteArray())

    fun touch() {
        touched = SystemClock.uptimeMillis()
    }

    /** [chosen]: address, name and `1` for a folder, for each document. Null: nobody chose. */
    fun answered(request: Long, chosen: List<String>?) = answer(request, chosen?.let(::pack))

    // ── Texts and windows ────────────────────────────────────────────────────────────
    private fun pack(texts: List<String>): ByteArray {
        val out = ByteArrayOutputStream()
        texts.forEachIndexed { i, text ->
            if (i > 0) out.write(0)
            out.write(text.toByteArray())
        }
        return out.toByteArray()
    }

    private fun unpack(bytes: ByteArray): List<String> =
        if (bytes.isEmpty()) emptyList() else String(bytes).split('\u0000')

    private fun flag(on: Boolean) = if (on) "1" else "0"

    /** Do something with the window, on its thread. */
    fun onWindow(act: (MainActivity) -> Unit) {
        main.post { window.get()?.takeUnless { it.isDestroyed }?.let(act) }
    }

    private fun needWindow() {
        if (window.get() == null) throw UnsupportedOperationException("no window")
    }

    @JvmStatic
    fun immersive(on: Boolean): Long {
        bare = on
        onWindow { it.dress() }
        return 0
    }

    @JvmStatic
    fun keepAwake(on: Boolean): Long {
        awake = on
        onWindow { it.dress() }
        return 0
    }

    @JvmStatic
    fun askNotifications(): Long {
        onWindow { it.askNotifications() }
        return 0
    }

    /** The application cannot start, or something as bad: said in the window there is. */
    @JvmStatic
    fun alert(text: String): Long {
        onWindow { activity ->
            AlertDialog.Builder(activity)
                .setMessage(text)
                .setPositiveButton(android.R.string.ok, null)
                .show()
        }
        return 0
    }

    // ── Documents ────────────────────────────────────────────────────────────────────
    fun documentsClosing() = closing
    fun documentCancelled() = closing || cancelled()

    @JvmStatic
    fun pick(request: Long, folder: Boolean, kinds: ByteArray): Long {
        needWindow()
        val wanted = unpack(kinds)
        onWindow { it.choose(request, folder, wanted) }
        return 0
    }

    @JvmStatic
    fun deliver(request: Long, path: String): Long {
        needWindow()
        onWindow { it.deliver(request, File(path)) }
        return 0
    }

    @JvmStatic
    fun grants(): ByteArray = pack(SafDocuments.grants(context))

    @JvmStatic
    fun look(address: String, number: String): ByteArray =
        pack(SafDocuments.look(context, address, number))

    @JvmStatic
    fun children(address: String, number: String): ByteArray =
        pack(SafDocuments.children(context, address, number))

    @JvmStatic
    fun guess(address: String, path: String): ByteArray =
        pack(listOfNotNull(SafDocuments.guess(address, path)))

    @JvmStatic
    fun containsTree(parent: String, child: String): Long =
        if (SafDocuments.containsTree(parent, child)) 1 else 0

    @JvmStatic
    fun open(address: String, number: String, size: Long, modified: Long): Long =
        SafDocuments.open(context, address, number, size, modified)

    @JvmStatic
    fun retainRead(address: String): Long {
        if (!SafDocuments.keep(context, Uri.parse(address))) throw SecurityException("folder permission expired")
        return 0
    }

    @JvmStatic
    fun retainWrite(address: String): Long {
        SafDocuments.retainWrite(context, address)
        return 0
    }

    @JvmStatic
    fun writable(address: String): Long = SafDocuments.writable(context, address)

    @JvmStatic
    fun makeDocument(address: String, parent: String, name: String, from: String): Long {
        SafDocuments.create(context, address, parent, name, from)
        return 0
    }

    @JvmStatic
    fun pendingRename(address: String, name: String): Long =
        if (DocumentIO.pending(address, name)) 1 else 0

    @JvmStatic
    fun renameDocument(address: String, number: String, old: String, name: String): Long {
        SafDocuments.rename(context, address, number, old, name)
        return 0
    }

    @JvmStatic
    fun removeDocument(address: String, number: String, name: String): Long {
        SafDocuments.remove(context, address, number, name)
        return 0
    }

    @JvmStatic
    fun release(address: String, keepRead: Boolean): Long {
        SafDocuments.release(context, address, keepRead)
        return 0
    }

    // ── A newer version ──────────────────────────────────────────────────────────────
    /**
     * Give a package to the system, which asks the person and then puts it in the place of
     * this one. The answer is null if they said no, or the reason why the system did.
     */
    @JvmStatic
    fun install(request: Long, path: String): Long {
        needWindow()
        work.execute { Installer.start(context, request, File(path)) }
        return 0
    }

    // ── Extensions ───────────────────────────────────────────────────────────────────
    @JvmStatic
    fun startWorker(
        number: Long,
        input: Long,
        output: Long,
        code: String,
        home: String,
        contained: Boolean,
    ): Long {
        Workers.start(context, number, input.toInt(), output.toInt(), code, home, contained)
        return 0
    }

    @JvmStatic
    fun stopWorker(number: Long): Long {
        Workers.stop(number)
        return 0
    }

    @JvmStatic
    fun workerAlive(number: Long): Long = if (Workers.isAlive(number)) 1 else 0

    /**
     * What a package says about itself, once the system has checked its signature: name, version,
     * library, entry point, and the digest of the certificate it is signed with.
     */
    @JvmStatic
    fun inspect(path: String): ByteArray {
        val about = context.packageManager.getPackageArchiveInfo(
            path,
            PackageManager.GET_META_DATA or PackageManager.GET_SIGNING_CERTIFICATES,
        ) ?: throw SecurityException("not a valid package")
        val signers = about.signingInfo?.takeUnless { it.hasMultipleSigners() }?.apkContentsSigners
        val signer = signers?.singleOrNull() ?: throw SecurityException("the package needs one signature")
        val data = about.applicationInfo?.metaData
        @Suppress("DEPRECATION")
        val library = data?.get("tachiyomix.extensionLib")?.toString()
            ?: about.versionName?.substringBeforeLast('.').orEmpty()
        return pack(
            listOf(
                about.packageName,
                about.longVersionCode.toString(),
                library,
                data?.getString("tachiyomi.extension.class").orEmpty(),
                Workers.digest(signer.toByteArray()),
            ),
        )
    }

    /** Let the person pass the check of a site. The answer is its cookies, or null. */
    @JvmStatic
    fun browse(request: Long, url: String, agent: String, title: String, question: String): Long {
        needWindow()
        main.post {
            val activity = window.get()?.takeUnless { it.isDestroyed }
            if (activity == null) answered(request, null)
            else CheckActivity.open(activity, request, url, agent, title, question)
        }
        return 0
    }

    @JvmStatic
    fun closeBrowser(request: Long): Long {
        main.post { CheckActivity.close(request) }
        return 0
    }

    // ── The device ───────────────────────────────────────────────────────────────────
    @JvmStatic
    fun filesFolder(): ByteArray = context.filesDir.resolve("profile").path.toByteArray()

    @JvmStatic
    fun cacheFolder(): ByteArray = context.cacheDir.path.toByteArray()

    @JvmStatic
    fun languages(): ByteArray {
        val locales = context.resources.configuration.locales
        return pack(List(locales.size()) { locales[it].toLanguageTag() })
    }

    /** Made up at the first start. A restored backup must not bring that of another device. */
    @JvmStatic
    @Synchronized
    fun installation(): ByteArray {
        val file = AtomicFile(File(context.noBackupFilesDir, "installation"))
        if (file.baseFile.isFile) {
            val existing = file.readFully()
            if (existing.size == 32 && existing.all { it.toInt().toChar() in "0123456789abcdef" }) {
                return existing
            }
        }
        val id = UUID.randomUUID().toString().replace("-", "").toByteArray()
        val out = file.startWrite()
        try {
            out.write(id)
            file.finishWrite(out)
        } catch (e: Exception) {
            file.failWrite(out)
            throw e
        }
        return id
    }

    @JvmStatic
    fun processor(): ByteArray {
        val name = if (Build.VERSION.SDK_INT >= 31) {
            "${Build.SOC_MANUFACTURER} ${Build.SOC_MODEL}"
        } else {
            Build.HARDWARE
        }
        return name.toByteArray()
    }

    /** Name, width, height, refresh rate, pixels per point, whether it shows HDR, brightness. */
    @JvmStatic
    fun screen(): ByteArray {
        val display = context.getSystemService(DisplayManager::class.java)
            .getDisplay(Display.DEFAULT_DISPLAY) ?: return ByteArray(0)
        val mode = display.mode
        @Suppress("DEPRECATION")
        val nits = display.hdrCapabilities?.desiredMaxLuminance ?: 0f
        return pack(
            listOf(
                display.name,
                mode.physicalWidth.toString(),
                mode.physicalHeight.toString(),
                mode.refreshRate.toString(),
                context.resources.displayMetrics.density.toString(),
                flag(display.isHdr),
                nits.toString(),
            ),
        )
    }

    /** Percent, on battery, charging, saver, seconds left; -1 for what is not known. */
    @JvmStatic
    fun power(): ByteArray {
        val now = context.registerReceiver(null, IntentFilter(Intent.ACTION_BATTERY_CHANGED))
        val level = now?.getIntExtra(BatteryManager.EXTRA_LEVEL, -1) ?: -1
        val scale = now?.getIntExtra(BatteryManager.EXTRA_SCALE, -1) ?: -1
        val present = now?.getBooleanExtra(BatteryManager.EXTRA_PRESENT, false) ?: false
        val plugged = (now?.getIntExtra(BatteryManager.EXTRA_PLUGGED, 0) ?: 0) != 0
        val status = now?.getIntExtra(BatteryManager.EXTRA_STATUS, -1)
        val percent = if (present && level >= 0 && scale > 0) level * 100 / scale else -1
        return pack(
            listOf(
                percent.toString(),
                flag(present && !plugged),
                flag(status == BatteryManager.BATTERY_STATUS_CHARGING),
                flag(context.getSystemService(PowerManager::class.java).isPowerSaveMode),
                "-1",
            ),
        )
    }

    private fun connectivity() = context.getSystemService(ConnectivityManager::class.java)

    /** Callbacks and samples run on the main thread. Querying ConnectivityManager from
     * inside a callback can still give the old network, even after onLost. */
    private object Link : ConnectivityManager.NetworkCallback() {
        private var current: Network? = null
        private var capabilities: NetworkCapabilities? = null
        private var barred = false

        @Volatile
        var state = 0L
            private set

        private fun publish(now: NetworkCapabilities?) {
            state = if (now == null) 0L else {
                // A network may block Android's test page. Only a sign-in page must wait.
                val online = now.hasCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET) &&
                    !now.hasCapability(NetworkCapabilities.NET_CAPABILITY_CAPTIVE_PORTAL)
                val metered = !now.hasCapability(NetworkCapabilities.NET_CAPABILITY_NOT_METERED)
                (if (online) 1L else 0L) + (if (metered) 2L else 0L)
            }
            signal(NETWORK)
        }

        fun sample() {
            val there = connectivity()
            val active = there.activeNetwork
            val now = there.getNetworkCapabilities(active)
            // A blocked network is invisible. Keep what we know of it for the unblock
            // callback, which may be the only news when the window comes back.
            if (now != null) {
                current = active
                capabilities = now
                barred = false
            }
            publish(now)
        }

        override fun onCapabilitiesChanged(network: Network, now: NetworkCapabilities) {
            if (network != current) barred = false
            current = network
            capabilities = now
            publish(if (barred) null else now)
        }

        override fun onBlockedStatusChanged(network: Network, blocked: Boolean) {
            if (network != current) return
            barred = blocked
            publish(if (barred) null else capabilities)
        }

        override fun onLost(network: Network) {
            if (network != current) return
            current = null
            capabilities = null
            publish(null)
        }
    }

    /** 1 for a way to the Internet, 2 more when it is paid by the byte. */
    @JvmStatic
    fun network(): Long = Link.state

    /** Milliseconds since the last touch. */
    @JvmStatic
    fun idle(): Long = SystemClock.uptimeMillis() - touched

    // ── Secrets ──────────────────────────────────────────────────────────────────────
    private fun key(): SecretKey? = KeyStore.getInstance("AndroidKeyStore")
        .apply { load(null) }.getKey(KEY, null) as? SecretKey

    private fun newKey(): SecretKey {
        val purposes = KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT
        val spec = KeyGenParameterSpec.Builder(KEY, purposes)
            .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
            .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
            .setKeySize(256)
            .build()
        return KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore")
            .apply { init(spec) }
            .generateKey()
    }

    /** Reading old secrets must never replace a key. Only a new save can do so. */
    @Synchronized
    private fun writer(): Cipher {
        val cipher = Cipher.getInstance(SEAL)
        try {
            val existing = key()
            if (existing != null) {
                cipher.init(Cipher.ENCRYPT_MODE, existing)
                return cipher
            }
        } catch (e: UnrecoverableKeyException) {
            if (!context.getSystemService(android.os.UserManager::class.java).isUserUnlocked) throw e
            val cause = e.cause
            if (Build.VERSION.SDK_INT >= 33 && cause is android.security.KeyStoreException &&
                cause.isTransientFailure
            ) throw e
        } catch (_: KeyPermanentlyInvalidatedException) {
            // The system can still return a handle to an invalid key.
        }
        return Cipher.getInstance(SEAL).apply { init(Cipher.ENCRYPT_MODE, newKey()) }
    }

    @JvmStatic
    fun seal(data: ByteArray, about: ByteArray): ByteArray {
        val cipher = writer()
        cipher.updateAAD(about)
        return cipher.iv + cipher.doFinal(data)
    }

    @JvmStatic
    fun unseal(data: ByteArray, about: ByteArray): ByteArray {
        val cipher = Cipher.getInstance(SEAL)
        val existing = key() ?: throw UnrecoverableKeyException()
        cipher.init(Cipher.DECRYPT_MODE, existing, GCMParameterSpec(128, data, 0, NONCE))
        cipher.updateAAD(about)
        return cipher.doFinal(data, NONCE, data.size - NONCE)
    }

    // ── Pictures ─────────────────────────────────────────────────────────────────────
    /** Rust copies the pixels into a direct buffer, then recycles the bitmap. */
    @JvmStatic
    fun decode(bytes: ByteArray, most: Long): Bitmap {
        val source = ImageDecoder.createSource(ByteBuffer.wrap(bytes))
        val made = ImageDecoder.decodeBitmap(source) { decoder, info, _ ->
            val (width, height) = info.size.width to info.size.height
            require(width.toLong() * height <= most) { "$width by $height is too large" }
            decoder.allocator = ImageDecoder.ALLOCATOR_SOFTWARE
            decoder.isUnpremultipliedRequired = true
            decoder.setTargetColorSpace(ColorSpace.get(ColorSpace.Named.SRGB))
        }
        if (made.config == Bitmap.Config.ARGB_8888) return made
        return try {
            made.copy(Bitmap.Config.ARGB_8888, false) ?: throw OutOfMemoryError()
        } finally {
            made.recycle()
        }
    }

    // ── The launcher and the settings of the system ──────────────────────────────────
    private fun to(link: String) =
        Intent(Intent.ACTION_VIEW, NoticeAction.address(link), context, MainActivity::class.java)
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)

    /** What holding the icon offers: names and links by turns. */
    @JvmStatic
    fun shortcuts(said: ByteArray): Long {
        val launcher = context.getSystemService(ShortcutManager::class.java) ?: return 0
        if (said.isEmpty()) {
            launcher.removeAllDynamicShortcuts()
            return 0
        }
        val icon = Icon.createWithResource(context, R.mipmap.ic_launcher)
        val items = unpack(said).chunked(2)
            .filter { it.size == 2 && it[0].isNotBlank() }
            .take(launcher.maxShortcutCountPerActivity)
            .mapIndexed { i, (name, link) ->
                val intent = to(link)
                // Keep the IDs of main-library shortcuts pinned before profiles.
                val id = if (profile.isEmpty()) link else checkNotNull(intent.dataString)
                ShortcutInfo.Builder(context, id)
                    .setShortLabel(name)
                    .setIcon(icon)
                    .setIntent(intent)
                    .setRank(i)
                    .build()
            }
        if (items.isEmpty()) launcher.removeAllDynamicShortcuts()
        else if (!launcher.setDynamicShortcuts(items)) {
            android.util.Log.w("Sumiya", "shortcut update rate limited")
        }
        return 0
    }

    @JvmStatic
    fun disableShortcuts(id: String, message: String): Long {
        val launcher = context.getSystemService(ShortcutManager::class.java) ?: return 0
        val stale = launcher.pinnedShortcuts.mapNotNull { item ->
            item.id.takeIf { Uri.parse(it).getQueryParameter("profile") == id }
        }
        if (stale.isNotEmpty()) launcher.disableShortcuts(stale, message)
        return 0
    }

    @JvmStatic
    fun settings(notifications: Boolean): Long {
        val page = if (notifications) {
            Intent(Settings.ACTION_APP_NOTIFICATION_SETTINGS)
                .putExtra(Settings.EXTRA_APP_PACKAGE, context.packageName)
        } else {
            Intent(
                Settings.ACTION_APPLICATION_DETAILS_SETTINGS,
                Uri.fromParts("package", context.packageName, null),
            )
        }
        context.startActivity(page.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
        return 0
    }

    // ── Notifications ────────────────────────────────────────────────────────────────
    private fun notices() = context.getSystemService(NotificationManager::class.java)

    @JvmStatic
    fun noticesAllowed(): Long = if (notices().areNotificationsEnabled()) 1 else 0

    /**
     * Fields: group, tag, heading, title, body, line under it, picture, link, then name and link
     * of each button. [bar]: thousandths, -1 with no known end, -2 for none.
     */
    private fun build(
        fields: List<String>,
        bar: Long,
        sound: Boolean,
        expires: Long,
        service: Boolean,
    ): Notification {
        val (group, tag, heading, title, body) = fields
        val (under, picture, link) = fields.drop(5)
        val audible = sound && bar == -2L && !service
        // Android remembers the importance of an existing channel. Keep the person's choices.
        val id = if (audible || service || bar != -2L) group else {
            val prior = notices().getNotificationChannel(group)
            if (prior != null && (prior.hasUserSetImportance() ||
                    prior.importance < NotificationManager.IMPORTANCE_DEFAULT)
            ) group else "$group.silent"
        }
        val channel = NotificationChannel(
            id,
            heading.ifEmpty { context.getString(R.string.app_name) },
            if (audible) NotificationManager.IMPORTANCE_DEFAULT else NotificationManager.IMPORTANCE_LOW,
        )
        if (!audible) channel.setSound(null, null)
        notices().createNotificationChannel(channel)
        val notice = Notification.Builder(context, id)
            .setSmallIcon(R.drawable.ic_notice)
            .setColor(context.getColor(R.color.accent))
            .setContentTitle(title)
            .setContentText(body)
            .setStyle(Notification.BigTextStyle().bigText(body))
            .setGroup(group)
            .setAutoCancel(!service)
            .setOnlyAlertOnce(!sound)
        if (service) {
            notice.setOngoing(true)
                .setCategory(Notification.CATEGORY_PROGRESS)
                .setGroupAlertBehavior(Notification.GROUP_ALERT_SUMMARY)
            if (Build.VERSION.SDK_INT >= 31) {
                notice.setForegroundServiceBehavior(Notification.FOREGROUND_SERVICE_IMMEDIATE)
            }
        }
        if (under.isNotEmpty()) notice.setSubText(under)
        if (link.isNotEmpty()) notice.setContentIntent(pending(link))
        if (expires > 0) notice.setTimeoutAfter(expires)
        if (bar >= -1) notice.setProgress(1000, bar.coerceAtLeast(0).toInt(), bar < 0)
        if (picture.isNotEmpty()) {
            BitmapFactory.decodeFile(picture)?.let { notice.setLargeIcon(it) }
        }
        for (button in fields.drop(8).chunked(2)) {
            if (button.size < 2 || button[1].isEmpty()) continue
            val target = if (service) {
                DownloadService.action(context, button[1])
            } else when (Uri.parse(button[1]).host) {
                "save", "read" -> NoticeAction.pending(context, button[1], "$group/$tag")
                else -> pending(button[1])
            }
            notice.addAction(Notification.Action.Builder(null as Icon?, button[0], target).build())
        }
        return notice.build()
    }

    private fun queue(group: String, tag: String) = group == "downloads" && tag == "queue"

    @JvmStatic
    fun notice(said: ByteArray, bar: Long, sound: Boolean, expires: Long): Long {
        val fields = unpack(said)
        val (group, tag) = fields
        val notice = build(fields, bar, sound, expires, false)
        // startForeground needs a non-zero id with no tag. The final count keeps the
        // ordinary tag so that Android taking the service away cannot take it too.
        if (queue(group, tag) && bar >= -1) {
            notices().cancel("$group/$tag", 0)
            notices().notify(DownloadService.ID, notice)
        } else {
            if (queue(group, tag)) notices().cancel(DownloadService.ID)
            notices().notify("$group/$tag", 0, notice)
        }
        return 0
    }

    /** A start sent to the previous process must still satisfy Android. */
    fun bareDownloadNotice(): Notification {
        val name = context.getString(R.string.app_name)
        return build(listOf("downloads", "queue", name, name, "", "", "", ""), -2, false, 0, true)
    }

    @JvmStatic
    fun downloads(said: ByteArray, bar: Long, start: Boolean, working: Boolean): Long {
        val fields = unpack(said)
        val notice = build(fields, bar, false, 0, true)
        if (start) notices().cancel("${fields[0]}/${fields[1]}", 0)
        DownloadService.post(context, notice, start, working)
        return 0
    }

    @JvmStatic
    fun adoptDownloads(): Long {
        DownloadService.adopt()
        return 0
    }

    @JvmStatic
    fun endDownloads(): Long {
        DownloadService.end()
        return 0
    }

    /** Also works when Android has ended the process since the notice was posted. */
    fun button(link: String, tag: String, done: () -> Unit) {
        services.execute {
            try {
                if (refuseDuringSwitch()) return@execute
                if (prepare()) {
                    main.post { if (!visible) signal(HIDDEN) }
                    if (act(link.toByteArray())) {
                        notices().cancel(tag, 0)
                        return@execute
                    }
                }
                val uri = Uri.parse(link)
                if (uri.host == "save" && uri.getQueryParameter("profile").orEmpty() == profile) {
                    refusedDownload(tag)
                }
            } finally {
                done()
            }
        }
    }

    /** Keep the title and its buttons so the reader can try again. */
    fun refusedDownload(tag: String) {
        val existing = notices().activeNotifications.firstOrNull { it.tag == tag } ?: return
        val reason = context.getString(R.string.download_refused)
        val notice = Notification.Builder.recoverBuilder(context, existing.notification)
            .setContentText(reason)
            .setStyle(Notification.BigTextStyle().bigText(reason))
            .setOnlyAlertOnce(true)
            .build()
        notices().notify(tag, existing.id, notice)
    }

    private fun pending(link: String): PendingIntent = PendingIntent.getActivity(
        context,
        link.hashCode(),
        to(link),
        PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
    )

    @JvmStatic
    fun noticeThere(group: String, tag: String): Long {
        val there = notices().activeNotifications.any {
            it.tag == "$group/$tag" || (queue(group, tag) && it.id == DownloadService.ID)
        }
        return if (there) 1 else 0
    }

    /** Without a tag the whole group goes, without a group all of them. */
    @JvmStatic
    fun cancel(group: String, tag: String): Long {
        if (queue(group, tag) || (group == "downloads" && tag.isEmpty())) {
            notices().cancel(DownloadService.ID)
        }
        when {
            group.isEmpty() -> notices().cancelAll()
            tag.isNotEmpty() -> notices().cancel("$group/$tag", 0)
            else -> for (one in notices().activeNotifications) {
                if (one.tag?.startsWith("$group/") == true) notices().cancel(one.tag, one.id)
            }
        }
        return 0
    }

    @JvmStatic
    fun noticesShown(): Long = notices().activeNotifications.size.toLong()
}
