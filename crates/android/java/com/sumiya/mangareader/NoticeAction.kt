package com.sumiya.mangareader

import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Handler
import android.os.Looper

/** A button on a notice of new chapters, not a request for a window. */
class NoticeAction : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        val link = intent.dataString ?: return
        val tag = intent.getStringExtra(TAG) ?: return
        if (intent.data?.host == "save") {
            // A button press allows a foreground start. The exemption is short-lived:
            // ask now, not after opening the database.
            try {
                checkNotNull(context.startForegroundService(
                    Intent(intent).setClass(context, DownloadService::class.java)
                        .setAction(DownloadService.SAVE),
                ))
            } catch (_: RuntimeException) {
                Host.refusedDownload(tag)
            }
            return
        }
        val pending = goAsync()
        val main = Handler(Looper.getMainLooper())
        var finished = false
        val finish = Runnable {
            if (!finished) {
                finished = true
                pending.finish()
            }
        }
        // A database upgrade must not hold a broadcast beyond Android's deadline.
        main.postDelayed(finish, 8_000)
        Host.button(link, tag) {
            main.removeCallbacks(finish)
            main.post(finish)
        }
    }

    companion object {
        const val TAG = "com.sumiya.mangareader.tag"

        // Include the profile in the PendingIntent identity, not only in its extras.
        fun address(link: String): Uri =
            Uri.parse(link).buildUpon().appendQueryParameter("profile", Host.profile).build()

        fun pending(context: Context, link: String, tag: String): PendingIntent =
            PendingIntent.getBroadcast(
                context,
                tag.hashCode(),
                Intent(Intent.ACTION_VIEW, address(link), context, NoticeAction::class.java)
                    .putExtra(TAG, tag),
                PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
            )
    }
}
