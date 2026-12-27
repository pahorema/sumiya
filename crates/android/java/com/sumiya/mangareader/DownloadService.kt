package com.sumiya.mangareader

import android.app.Notification
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.net.Uri
import android.os.PowerManager
import android.os.SystemClock
import android.util.Log

/** The queue belongs to the process, not the task. Leave onTaskRemoved to Service:
 * closing the last window doesn't stop us. Only the queue or Android does. */
class DownloadService : Service() {
    private val lock by lazy {
        getSystemService(PowerManager::class.java)
            .newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "Sumiya:downloads")
            .apply { setReferenceCounted(false) }
    }
    private var renew = 0L

    /** The queue reports even a stalled chapter every two seconds. If it stops reporting,
     * the lock must expire by itself. A network or battery hold releases it at once. */
    private fun awake(working: Boolean) {
        if (!working) {
            if (renew != 0L && lock.isHeld) lock.release()
            renew = 0
        } else {
            val now = SystemClock.elapsedRealtime()
            if (now >= renew || !lock.isHeld) {
                lock.acquire(120_000L)
                renew = now + 60_000L
            }
        }
    }

    override fun onBind(intent: Intent?) = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        synchronized(Companion) {
            if (intent?.action == Intent.ACTION_VIEW) {
                if (running === this) intent.dataString?.let(Host::downloadAction)
                else if (latest == null) stopSelf(startId)
                return START_NOT_STICKY
            }
            // A start already sent to Android must be promoted even if the last chapter
            // finished before it got here. A new process has no queue running at all.
            running = this
            try {
                val notice = latest ?: Host.bareDownloadNotice()
                startForeground(ID, notice, ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC)
                if (wanted) awake(working) else finish(false)
            } catch (e: RuntimeException) {
                Log.w("Sumiya", "cannot keep downloads in the foreground", e)
                finish(true)
            }
        }
        return START_NOT_STICKY
    }

    private fun finish(unexpected: Boolean) {
        awake(false)
        running = null
        latest = null
        wanted = false
        stopForeground(STOP_FOREGROUND_REMOVE)
        stopSelf()
        if (unexpected) Host.downloadsStopped()
    }

    override fun onTimeout(startId: Int, fgsType: Int) {
        synchronized(Companion) {
            if (running === this) finish(true)
        }
    }

    override fun onDestroy() {
        synchronized(Companion) {
            if (running === this) finish(true)
        }
        super.onDestroy()
    }

    companion object {
        const val ID = 1
        private var running: DownloadService? = null
        private var latest: Notification? = null
        private var wanted = false
        private var working = false

        /** Called on a disk thread. Only the first request needs permission to start;
         * Android may already have hidden the activity when the next one comes. */
        @Synchronized
        fun post(context: Context, notice: Notification, start: Boolean, busy: Boolean) {
            if (start) {
                if (latest == null) {
                    checkNotNull(context.startForegroundService(Intent(context, DownloadService::class.java)))
                }
                wanted = true
            } else if (!wanted) return
            latest = notice
            working = busy
            running?.let {
                it.awake(busy)
                val notices = context.getSystemService(NotificationManager::class.java)
                // Android 14 lets the person swipe away even an ongoing notification.
                if (start || android.os.Build.VERSION.SDK_INT < 34 ||
                    notices.activeNotifications.any { item -> item.id == ID && item.tag == null }
                ) {
                    notices.notify(ID, notice)
                }
            }
        }

        @Synchronized
        fun end() {
            wanted = false
            running?.finish(false)
        }

        /** The immutable signed link goes straight back to the open queue, not a window. */
        fun action(context: Context, link: String): PendingIntent = PendingIntent.getService(
            context,
            link.hashCode(),
            Intent(Intent.ACTION_VIEW, Uri.parse(link), context, DownloadService::class.java),
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )
    }
}
