package com.sumiya.mangareader

import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.ServiceConnection
import android.os.Binder
import android.os.IBinder
import android.os.Parcel
import android.os.ParcelFileDescriptor
import android.os.RemoteException
import android.os.SharedMemory
import android.system.OsConstants
import android.webkit.WebSettings
import java.io.File
import java.io.IOException
import java.net.InetAddress
import java.net.InetSocketAddress
import java.net.NetworkInterface
import java.net.Socket
import java.net.SocketTimeoutException
import java.security.MessageDigest
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.Executors

/** The processes of extensions, as the application sees them: see [ExtensionService]. */
object Workers {
    // To the process, and from it.
    const val START = IBinder.FIRST_CALL_TRANSACTION
    const val END = IBinder.FIRST_CALL_TRANSACTION + 1
    const val RESOLVE = IBinder.FIRST_CALL_TRANSACTION + 2
    const val CONNECT = IBinder.FIRST_CALL_TRANSACTION + 3
    const val AGENT = IBinder.FIRST_CALL_TRANSACTION + 4
    const val READ = IBinder.FIRST_CALL_TRANSACTION + 5
    const val WRITE = IBinder.FIRST_CALL_TRANSACTION + 6
    const val KEEP = IBinder.FIRST_CALL_TRANSACTION + 7
    const val RUN = IBinder.FIRST_CALL_TRANSACTION + 8
    const val LEAVE = IBinder.FIRST_CALL_TRANSACTION + 9

    private const val SCRIPT_LIMIT = 3 shl 20
    private val alive = ConcurrentHashMap<Long, Worker>()
    private val threads = Executors.newCachedThreadPool { work ->
        Thread(work, "extension").apply { isDaemon = true }
    }
    private val evaluations = RequestQueue.scripts(threads)
    private val connections = RequestQueue.network(threads)

    /**
     * Start a process. [input] and [output] are its ends of the pipes, [code] the package of the
     * extension, [home] the folder for what it wants to keep. One that is [contained] does not
     * reach servers on this device.
     */
    fun start(context: Context, number: Long, input: Int, output: Int, code: String, home: String, contained: Boolean) {
        val worker = Worker(
            context,
            number,
            listOf(ParcelFileDescriptor.fromFd(input), ParcelFileDescriptor.fromFd(output)),
            code.ifEmpty { null }?.let(::File),
            Broker(context, File(home), contained),
        )
        alive[number] = worker
        val bound = context.bindIsolatedService(
            Intent(context, ExtensionService::class.java),
            Context.BIND_AUTO_CREATE,
            "extension$number",
            threads,
            worker,
        )
        if (!bound) {
            worker.end()
            throw IllegalStateException("the system starts no process for the extension")
        }
    }

    /** Script transfers have a fixed size. Neither side waits for a pipe to drain. */
    fun send(call: Parcel, bytes: ByteArray) {
        require(bytes.size in 1..SCRIPT_LIMIT) { "invalid script size" }
        SharedMemory.create("script", bytes.size).use { memory ->
            val buffer = memory.mapReadWrite()
            try {
                buffer.put(bytes)
            } finally {
                SharedMemory.unmap(buffer)
            }
            memory.setProtect(OsConstants.PROT_READ)
            memory.writeToParcel(call, 0)
        }
    }

    fun receive(memory: SharedMemory): ByteArray {
        val size = memory.size
        require(size in 1..SCRIPT_LIMIT) { "script too large" }
        val buffer = memory.mapReadOnly()
        try {
            return ByteArray(size).also { buffer.get(it) }
        } finally {
            SharedMemory.unmap(buffer)
        }
    }

    fun stop(number: Long) {
        alive[number]?.end()
    }

    fun isAlive(number: Long) = alive.containsKey(number)

    private class Worker(
        private val context: Context,
        private val number: Long,
        private val pipes: List<ParcelFileDescriptor>,
        private val code: File?,
        private val broker: Broker,
    ) : ServiceConnection {
        @Volatile
        private var door: IBinder? = null

        override fun onServiceConnected(name: ComponentName, service: IBinder) {
            door = service
            val data = Parcel.obtain()
            try {
                pipes.forEach { it.writeToParcel(data, 0) }
                if (code == null) {
                    data.writeInt(0)
                    data.writeStrongBinder(broker)
                    service.transact(START, data, null, IBinder.FLAG_ONEWAY)
                } else {
                    ParcelFileDescriptor.open(code, ParcelFileDescriptor.MODE_READ_ONLY).use {
                        data.writeInt(1)
                        it.writeToParcel(data, 0)
                        data.writeStrongBinder(broker)
                        service.transact(START, data, null, IBinder.FLAG_ONEWAY)
                    }
                }
            } catch (e: Exception) {
                end()
            } finally {
                data.recycle()
                // Only the process keeps its ends, so that ours notice when it is gone.
                pipes.forEach { it.close() }
            }
        }

        override fun onServiceDisconnected(name: ComponentName) = end()

        override fun onBindingDied(name: ComponentName) = end()

        fun end() {
            if (alive.remove(number) == null) return
            try {
                door?.transact(END, Parcel.obtain(), null, IBinder.FLAG_ONEWAY)
            } catch (e: RemoteException) {
                // It went by itself.
            }
            pipes.forEach { it.close() }
            broker.scripts.close()
            context.unbindService(this)
        }
    }

    /** What one process may ask for. */
    private class Broker(
        private val context: Context,
        private val home: File,
        private val contained: Boolean,
    ) : Binder() {
        val scripts = Scripts(context, evaluations.Share())
        private val requests = connections.Share()

        override fun onTransact(code: Int, data: Parcel, reply: Parcel?, flags: Int): Boolean {
            when (code) {
                RUN -> {
                    val back = data.readStrongBinder()
                    val page = data.readLong()
                    val script = SharedMemory.CREATOR.createFromParcel(data)
                    answer(back, 30_000, script, page) { left ->
                        val text = receive(script).decodeToString()
                        val value = scripts.run(page, text, left).toByteArray()
                        ({ send(this, value) })
                    }
                }
                LEAVE -> {
                    scripts.leave(data.readLong())
                    reply!!.writeNoException()
                }
                RESOLVE -> {
                    val back = data.readStrongBinder()
                    val host = data.readString()!!
                    answer(back) {
                        val found = InetAddress.getAllByName(host)
                        ({
                            writeInt(found.size)
                            found.forEach { writeByteArray(it.address) }
                        })
                    }
                }
                CONNECT -> {
                    val back = data.readStrongBinder()
                    val address = InetAddress.getByAddress(data.createByteArray())
                    val port = data.readInt()
                    val limit = data.readInt().coerceIn(1_000, 60_000)
                    answer(back, limit) { left ->
                        val made = connect(InetSocketAddress(address, port), left)
                        ({
                            made.use { it.writeToParcel(this, 0) }
                        })
                    }
                }
                AGENT -> reply!!.run {
                    writeNoException()
                    writeByteArray(agent(context).toByteArray())
                }
                READ -> reply!!.run {
                    val file = file(data.readString()!!)
                    writeNoException()
                    if (file.isFile) {
                        writeInt(1)
                        open(file, ParcelFileDescriptor.MODE_READ_ONLY)
                    } else {
                        writeInt(0)
                    }
                }
                WRITE -> reply!!.run {
                    val file = file(data.readString()!!)
                    file.parentFile!!.mkdirs()
                    writeNoException()
                    open(
                        draft(file),
                        ParcelFileDescriptor.MODE_WRITE_ONLY or ParcelFileDescriptor.MODE_CREATE or
                            ParcelFileDescriptor.MODE_TRUNCATE,
                    )
                }
                KEEP -> {
                    val file = file(data.readString()!!)
                    draft(file).renameTo(file)
                    reply!!.writeNoException()
                }
                else -> return super.onTransact(code, data, reply, flags)
            }
            return true
        }

        private fun Parcel.open(file: File, mode: Int) =
            ParcelFileDescriptor.open(file, mode).use { it.writeToParcel(this, 0) }

        /** Names come from the extension: as files they are their digests. */
        private fun file(name: String) = File(home, "preferences/${digest(name.toByteArray())}.json")

        private fun draft(file: File) = File(file.path + ".draft")

        private fun answer(
            back: IBinder,
            limit: Int = 60_000,
            script: SharedMemory? = null,
            page: Long = 0,
            work: (Int) -> (Parcel.() -> Unit),
        ) {
            val queue = if (script == null) requests else scripts.engines
            val accepted = queue.offer(limit, page) { left ->
                try {
                    respond(back) {
                        if (left == 0) throw SocketTimeoutException()
                        work(left)
                    }
                } finally {
                    script?.close()
                }
            }
            if (!accepted) {
                script?.close()
                respond(back) { throw IOException("too many extension requests") }
            }
        }

        private fun respond(back: IBinder, work: () -> (Parcel.() -> Unit)) {
            val data = Parcel.obtain()
            try {
                try {
                    val write = work()
                    data.writeString(null)
                    data.write()
                } catch (e: Exception) {
                    val why = when (e) {
                        is Nearby -> "nearby"
                        is SocketTimeoutException -> "timeout"
                        else -> e.message ?: e.toString()
                    }
                    data.setDataSize(0)
                    data.setDataPosition(0)
                    data.writeString(why)
                }
                back.transact(START, data, null, IBinder.FLAG_ONEWAY)
            } catch (e: RemoteException) {
                // Nobody waits any more.
            } finally {
                data.recycle()
            }
        }

        private fun connect(to: InetSocketAddress, limit: Int): ParcelFileDescriptor {
            val address = to.address
            if (contained && (address.isAnyLocalAddress || address.isLoopbackAddress ||
                    NetworkInterface.getByInetAddress(address) != null)
            ) {
                throw Nearby()
            }
            Socket().use { socket ->
                socket.tcpNoDelay = true
                socket.connect(to, limit)
                return ParcelFileDescriptor.fromSocket(socket)
            }
        }
    }

    private class Nearby : Exception()

    fun digest(bytes: ByteArray): String =
        MessageDigest.getInstance("SHA-256").digest(bytes).joinToString("") { "%02x".format(it) }

    /** The browser of this device, with as little about the device as browsers say. */
    private fun agent(context: Context): String {
        val version = try {
            Regex("Chrome/(\\d+)").find(WebSettings.getDefaultUserAgent(context))?.groupValues?.get(1)
        } catch (e: Exception) {
            null
        }
        return "Mozilla/5.0 (Linux; Android 10; K) AppleWebKit/537.36 (KHTML, like Gecko) " +
            "Chrome/${version ?: "140"}.0.0.0 Mobile Safari/537.36"
    }
}
