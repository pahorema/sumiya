package com.sumiya.mangareader

import android.app.Service
import android.content.Intent
import android.os.Binder
import android.os.IBinder
import android.os.Parcel
import android.os.ParcelFileDescriptor
import android.os.Process
import android.os.SharedMemory
import android.util.Log
import dalvik.system.InMemoryDexClassLoader
import java.io.ByteArrayInputStream
import java.io.InputStream
import java.io.OutputStream
import java.lang.reflect.InvocationTargetException
import java.net.URL
import java.net.URLConnection
import java.net.URLStreamHandler
import java.nio.ByteBuffer
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.TimeUnit
import java.util.function.Function
import java.util.zip.ZipInputStream

/**
 * One extension, in a process that has no permissions, no network and no files. Whatever it
 * needs goes through the two pipes of the protocol and through [Away], which asks [Workers].
 *
 * The classes that serve it are those of `crates/jvm-bridge/java`, in `res/raw/bridge.jar`, with
 * a loader of their own: nothing of the application is in there.
 */
class ExtensionService : Service() {
    private val door = object : Binder() {
        override fun onTransact(code: Int, data: Parcel, reply: Parcel?, flags: Int): Boolean {
            when (code) {
                Workers.START -> start(data)
                Workers.END -> leave()
                else -> return super.onTransact(code, data, reply, flags)
            }
            return true
        }
    }

    override fun onBind(intent: Intent): IBinder = door

    override fun onDestroy() = leave()

    private fun leave() = Process.killProcess(Process.myPid())

    private fun start(data: Parcel) {
        val file = ParcelFileDescriptor.CREATOR
        val input = ParcelFileDescriptor.AutoCloseInputStream(file.createFromParcel(data))
        val output = ParcelFileDescriptor.AutoCloseOutputStream(file.createFromParcel(data))
        val code = if (data.readInt() == 1) file.createFromParcel(data) else null
        val away = Away(data.readStrongBinder())
        Thread(null, {
            try {
                val bytes = code?.let { ParcelFileDescriptor.AutoCloseInputStream(it).use(InputStream::readBytes) }
                library().loadClass("sumiya.Entry").getMethod(
                    "serve",
                    android.app.Application::class.java,
                    InputStream::class.java,
                    OutputStream::class.java,
                    ByteArray::class.java,
                    String::class.java,
                    Function::class.java,
                ).invoke(null, application, input, output, bytes, applicationInfo.nativeLibraryDir, away)
            } catch (e: InvocationTargetException) {
                Log.e(TAG, "the extension host stopped", e.targetException)
            } catch (e: Exception) {
                Log.e(TAG, "the extension host did not start", e)
            }
            leave()
        }, "host", STACK).start()
    }

    private fun library(): ClassLoader {
        val code = ArrayList<ByteBuffer>()
        val files = HashMap<String, ByteArray>()
        ZipInputStream(resources.openRawResource(R.raw.bridge).buffered()).use { zip ->
            generateSequence { zip.nextEntry }.forEach { entry ->
                val bytes = zip.readBytes()
                if (entry.name.endsWith(".dex")) code += ByteBuffer.wrap(bytes) else files[entry.name] = bytes
            }
        }
        val system = Any::class.java.classLoader
        return InMemoryDexClassLoader(
            code.toTypedArray(),
            applicationInfo.nativeLibraryDir,
            object : ClassLoader(system) {
                override fun findResource(name: String): URL? = files[name]?.let { address(name, it) }
            },
        )
    }

    private fun address(name: String, bytes: ByteArray) =
        URL("package", null, -1, "/$name", object : URLStreamHandler() {
            override fun openConnection(url: URL) = object : URLConnection(url) {
                override fun connect() = Unit

                override fun getInputStream() = ByteArrayInputStream(bytes)
            }
        })

    private companion object {
        const val TAG = "Sumiya"

        /** Parsers of long pages go deep. */
        const val STACK = 4L shl 20
    }
}

/**
 * What the other side calls for what it cannot do. An answer that is a text is a refusal. No
 * types but those of the system: the two sides have different loaders.
 */
private class Away(private val broker: IBinder) : Function<Array<Any?>, Any?> {
    override fun apply(what: Array<Any?>): Any? = try {
        when (what[0]) {
            "resolve" -> later(Workers.RESOLVE, PATIENCE, { writeString(what[1] as String) }) {
                Array(readInt()) { createByteArray()!! }
            }
            "connect" -> {
                val requested = what[3] as Int
                val limit = if (requested == 0) PATIENCE else requested.coerceIn(1_000, PATIENCE)
                later(Workers.CONNECT, limit + SLACK, {
                    writeByteArray(what[1] as ByteArray)
                    writeInt(what[2] as Int)
                    writeInt(limit)
                }) {
                    val made = ParcelFileDescriptor.CREATOR.createFromParcel(this)
                    arrayOf(made, made.fileDescriptor)
                }
            }
            "agent" -> now(Workers.AGENT, {}) { createByteArray()!! }
            "run" -> later(Workers.RUN, PATIENCE, {
                writeLong(what[1] as Long)
                Workers.send(this, what[2] as ByteArray)
            }) { SharedMemory.CREATOR.createFromParcel(this).use(Workers::receive) }
            "leave" -> {
                now(Workers.LEAVE, { writeLong(what[1] as Long) }) {}
                null
            }
            "read" -> now(Workers.READ, { writeString(what[1] as String) }) {
                if (readInt() == 0) ByteArray(0) else opened().use(InputStream::readBytes)
            }
            "write" -> {
                val name = what[1] as String
                now(Workers.WRITE, { writeString(name) }) {
                    ParcelFileDescriptor.AutoCloseOutputStream(ParcelFileDescriptor.CREATOR.createFromParcel(this))
                        .use { it.write(what[2] as ByteArray) }
                }
                now(Workers.KEEP, { writeString(name) }) {}
                null
            }
            else -> "unknown request"
        }
    } catch (e: InterruptedException) {
        Thread.currentThread().interrupt()
        "interrupted"
    } catch (e: Exception) {
        e.message ?: e.toString()
    }

    private fun Parcel.opened() =
        ParcelFileDescriptor.AutoCloseInputStream(ParcelFileDescriptor.CREATOR.createFromParcel(this))

    private fun <T> now(code: Int, ask: Parcel.() -> Unit, read: Parcel.() -> T): T {
        val data = Parcel.obtain()
        val reply = Parcel.obtain()
        try {
            data.ask()
            broker.transact(code, data, reply, 0)
            reply.readException()
            return reply.read()
        } finally {
            data.recycle()
            reply.recycle()
        }
    }

    /** Asks and waits here, so that slow servers do not hold the threads of the application. */
    private fun later(code: Int, limit: Int, ask: Parcel.() -> Unit, read: Parcel.() -> Any): Any {
        val answers = LinkedBlockingQueue<Any>(1)
        var gone = false
        val back = object : Binder() {
            override fun onTransact(code: Int, data: Parcel, reply: Parcel?, flags: Int): Boolean {
                val refusal = data.readString()
                val answer = refusal ?: data.read()
                synchronized(answers) {
                    if (!gone) answers.offer(answer) else ((answer as? Array<*>)?.get(0) as? AutoCloseable)?.close()
                }
                return true
            }
        }
        val data = Parcel.obtain()
        try {
            data.writeStrongBinder(back)
            data.ask()
            broker.transact(code, data, null, IBinder.FLAG_ONEWAY)
        } finally {
            data.recycle()
        }
        try {
            return answers.poll(limit.toLong(), TimeUnit.MILLISECONDS) ?: "timeout"
        } finally {
            synchronized(answers) {
                gone = true
            }
        }
    }

    private companion object {
        const val PATIENCE = 60_000
        const val SLACK = 2_000
    }
}
