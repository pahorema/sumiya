package com.sumiya.mangareader

import android.app.Application
import android.os.Process

/** Loads the library before anything can ask it something: a window, or an answer of the system. */
class SumiyaApp : Application() {
    override fun onCreate() {
        super.onCreate()
        // An extension has nothing to do with the library, see ExtensionService.
        if (Process.isIsolated()) return
        if (Application.getProcessName() == "$packageName:switch") return
        System.loadLibrary("sumiya_android")
        Host.open(this)
    }
}
