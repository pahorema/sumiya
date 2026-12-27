package com.sumiya.mangareader

import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.pm.PackageInstaller
import android.os.Build
import android.util.Log
import java.io.File

/** Puts a newer version in the place of this one, one at a time. */
object Installer {
    private const val NONE = -1

    /** The session the system is asked about, and who waits for it. */
    private var session = NONE
    private var request = 0L
    private var question: Intent? = null

    /** Write the package where the system wants it. From then on it asks the person. */
    fun start(context: Context, asked: Long, file: File) {
        val installer = context.packageManager.packageInstaller
        settle(null)
        var id = NONE
        try {
            // Left by a question nobody answered.
            installer.mySessions.forEach { installer.abandonSession(it.sessionId) }
            val about =
                PackageInstaller.SessionParams(PackageInstaller.SessionParams.MODE_FULL_INSTALL)
            about.setAppPackageName(context.packageName)
            about.setSize(file.length())
            id = installer.createSession(about)
            synchronized(this) {
                session = id
                request = asked
            }
            installer.openSession(id).use { open ->
                open.openWrite("package", 0, file.length()).use { out ->
                    file.inputStream().use { it.copyTo(out, 1 shl 18) }
                    open.fsync(out)
                }
                open.commit(outcome(context, id).intentSender)
            }
        } catch (e: Exception) {
            if (id == NONE) {
                Host.answered(asked, listOf(e.toString()))
            } else {
                settle(listOf(e.toString()))
                try {
                    installer.abandonSession(id)
                } catch (failure: RuntimeException) {
                    Log.w("Sumiya", "abandoning installation", failure)
                }
            }
        }
    }

    private fun outcome(context: Context, id: Int): PendingIntent {
        // The system writes the outcome into it.
        val mutable = if (Build.VERSION.SDK_INT >= 31) PendingIntent.FLAG_MUTABLE else 0
        return PendingIntent.getBroadcast(
            context,
            id,
            Intent(context, Installed::class.java),
            PendingIntent.FLAG_UPDATE_CURRENT or mutable,
        )
    }

    /** What the system says about it: that somebody has to agree, or how it ended. */
    @Synchronized
    fun heard(said: Intent) {
        if (said.getIntExtra(PackageInstaller.EXTRA_SESSION_ID, NONE) != session) return
        when (said.getIntExtra(PackageInstaller.EXTRA_STATUS, PackageInstaller.STATUS_FAILURE)) {
            PackageInstaller.STATUS_PENDING_USER_ACTION -> {
                question = if (Build.VERSION.SDK_INT >= 33) {
                    said.getParcelableExtra(Intent.EXTRA_INTENT, Intent::class.java)
                } else {
                    @Suppress("DEPRECATION")
                    said.getParcelableExtra(Intent.EXTRA_INTENT)
                }
                if (question == null) settle(null) else Host.askToInstall()
            }
            PackageInstaller.STATUS_SUCCESS, PackageInstaller.STATUS_FAILURE_ABORTED ->
                settle(null)
            else -> settle(
                listOf(said.getStringExtra(PackageInstaller.EXTRA_STATUS_MESSAGE) ?: "refused"),
            )
        }
    }

    /** Android refuses to show a question while the window is away. Keep it until resume. */
    @Synchronized
    fun ask(activity: MainActivity) {
        val intent = question ?: return
        question = null
        try {
            activity.startActivity(intent)
        } catch (e: RuntimeException) {
            settle(listOf(e.toString()))
        }
    }

    /** Answer whoever waits, once. */
    private fun settle(refused: List<String>?) {
        val waiting = synchronized(this) {
            if (session == NONE) return
            session = NONE
            question = null
            request
        }
        Host.answered(waiting, refused)
    }
}

/** Only the system reaches it, through what [Installer] gives it. */
class Installed : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) = Installer.heard(intent)
}
