package com.sumiya.mangareader

import android.content.Context
import android.content.Intent
import android.database.ContentObserver
import android.database.Cursor
import android.net.Uri
import android.os.Build
import android.os.CancellationSignal
import android.os.ParcelFileDescriptor
import android.os.SystemClock
import android.os.storage.StorageManager
import android.provider.DocumentsContract
import android.provider.DocumentsContract.Document
import android.provider.OpenableColumns
import android.system.ErrnoException
import android.system.Os
import android.system.OsConstants
import android.system.StructPollfd
import java.io.File
import java.io.FileNotFoundException
import java.io.IOException
import java.io.InputStream
import java.io.OutputStream
import java.nio.file.FileAlreadyExistsException
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.TimeoutException

/**
 * Documents by the address of the grant they come under, and the number their program gave them.
 * The grant is a folder with everything in it, or one document, which needs no number.
 */
internal object SafDocuments {
    /** The program that keeps the files of the device itself. Its numbers are paths. */
    private const val DEVICE = "com.android.externalstorage.documents"

    private const val QUERY_SECONDS = 15L
    // A provider may download the entire book before returning a descriptor, without
    // reporting progress. Once it gives us a pipe, only a gap in the stream costs time.
    private const val OPEN_SECONDS = 600L

    private fun <T> ask(uri: Uri, seconds: Long = QUERY_SECONDS, block: (CancellationSignal) -> T): T {
        val signal = CancellationSignal()
        return DocumentIO.ask(uri.authority.orEmpty(), seconds, signal::cancel, Host::documentCancelled) {
            block(signal)
        }
    }

    private val COLUMNS = arrayOf(
        Document.COLUMN_DOCUMENT_ID,
        Document.COLUMN_DISPLAY_NAME,
        Document.COLUMN_MIME_TYPE,
        Document.COLUMN_SIZE,
        Document.COLUMN_LAST_MODIFIED,
    )

    /** Address, name and `1` for a folder. The name is only there to be read, and asking for it is slow. */
    fun grants(context: Context): List<String> = context.contentResolver.persistedUriPermissions
        .filter { it.isReadPermission }
        .flatMap { listOf(it.uri.toString(), "", if (isTree(it.uri)) "1" else "0") }

    fun isTree(uri: Uri) = DocumentsContract.isTreeUri(uri)

    fun name(context: Context, uri: Uri): String {
        val document = if (isTree(uri)) root(uri) else uri
        val columns = arrayOf(OpenableColumns.DISPLAY_NAME)
        val name = ask(document) { signal ->
            context.contentResolver.query(document, columns, null, null, null, signal)?.use {
                if (it.moveToFirst()) it.getString(0) else null
            }
        }
        return checked(name ?: uri.lastPathSegment?.substringAfterLast('/') ?: "")
    }

    private fun checked(value: String): String {
        if (value.length > 8192 || 0.toChar() in value) throw IOException("invalid document description")
        return value
    }

    private fun root(tree: Uri): Uri = DocumentsContract.buildDocumentUriUsingTree(
        tree,
        DocumentsContract.getTreeDocumentId(tree),
    )

    private fun document(address: String, number: String): Uri {
        val uri = Uri.parse(address)
        return when {
            !isTree(uri) -> uri
            number.isEmpty() -> root(uri)
            else -> DocumentsContract.buildDocumentUriUsingTree(uri, number)
        }
    }

    /** Number, name, `1` for a folder, bytes, milliseconds. */
    private fun describe(row: Cursor): List<String> {
        fun text(column: String): String {
            val at = row.getColumnIndex(column)
            return if (at < 0 || row.isNull(at)) "" else checked(row.getString(at))
        }
        val folder = text(Document.COLUMN_MIME_TYPE) == Document.MIME_TYPE_DIR
        return listOf(
            text(Document.COLUMN_DOCUMENT_ID),
            text(Document.COLUMN_DISPLAY_NAME),
            if (folder) "1" else "0",
            text(Document.COLUMN_SIZE),
            text(Document.COLUMN_LAST_MODIFIED),
        )
    }

    fun look(context: Context, address: String, number: String): List<String> {
        val uri = document(address, number)
        val found = ask(uri) { signal ->
            val rows = context.contentResolver.query(uri, COLUMNS, null, null, null, signal)
                ?: throw IOException("document provider unavailable")
            rows.use {
                val extras = it.extras
                if (extras.getBoolean(DocumentsContract.EXTRA_LOADING)) throw IOException("document still loading")
                extras.getString(DocumentsContract.EXTRA_ERROR)?.let { message -> throw IOException(message) }
                if (it.moveToFirst()) describe(it) else null
            }
        }
        return found ?: throw FileNotFoundException(address)
    }

    fun children(context: Context, address: String, number: String): List<String> {
        val uri = DocumentsContract.buildChildDocumentsUriUsingTree(Uri.parse(address), number)
        return ask(uri) { signal ->
            val until = SystemClock.elapsedRealtime() + QUERY_SECONDS * 1000
            while (SystemClock.elapsedRealtime() < until) {
                signal.throwIfCanceled()
                val rows = context.contentResolver.query(uri, COLUMNS, null, null, null, signal)
                    ?: throw IOException("document provider unavailable")
                rows.use {
                    val extras = it.extras
                    val listing = DocumentIO.complete(
                        extras.getString(DocumentsContract.EXTRA_ERROR),
                        extras.getBoolean(DocumentsContract.EXTRA_LOADING),
                        { waitForChange(it) },
                    ) {
                        if (it.count > 100_000) throw IOException("too many documents")
                        val all = ArrayList<String>(it.count * COLUMNS.size)
                        var left = 16 * 1024 * 1024
                        while (it.moveToNext()) {
                            val row = describe(it)
                            left -= row.sumOf { field -> field.length }
                            if (left < 0 || row[0].isEmpty()) throw IOException("invalid folder listing")
                            all += row
                        }
                        all
                    }
                    if (listing != null) return@ask listing
                }
            }
            throw TimeoutException("folder still loading")
        }
    }

    private fun waitForChange(rows: Cursor) {
        val changed = CountDownLatch(1)
        val observer = object : ContentObserver(null) {
            override fun onChange(selfChange: Boolean) = changed.countDown()
        }
        rows.registerContentObserver(observer)
        try {
            // The notification may already have arrived before registration.
            changed.await(1, TimeUnit.SECONDS)
        } finally {
            rows.unregisterContentObserver(observer)
        }
    }

    /** The number a document must have, where numbers are paths. */
    fun guess(address: String, path: String): String? {
        val uri = Uri.parse(address)
        if (uri.authority != DEVICE || !isTree(uri)) return null
        val above = DocumentsContract.getTreeDocumentId(uri)
        return if (above.endsWith(":") || above.endsWith("/")) above + path else "$above/$path"
    }

    fun containsTree(parent: String, child: String): Boolean {
        val above = Uri.parse(parent)
        val below = Uri.parse(child)
        return above.authority == DEVICE && below.authority == DEVICE && DocumentIO.inside(
            DocumentsContract.getTreeDocumentId(above),
            DocumentsContract.getTreeDocumentId(below),
        )
    }

    private var pipes: PipeCache? = null

    @Synchronized
    private fun pipes(context: Context) =
        pipes ?: PipeCache(File(context.cacheDir, "pipes")).also { pipes = it }

    private fun read(file: File) = ParcelFileDescriptor.open(file, ParcelFileDescriptor.MODE_READ_ONLY)

    /** Keep the error channel of a reliable pipe until EOF. Only seekable files go to Rust. */
    fun open(context: Context, address: String, number: String, size: Long, modified: Long): Long {
        val key = if (modified < 0) PipeCache.Key(address, number, 0, 0)
            else PipeCache.Key(address, number, size, modified)
        val opened = pipes(context).open(key, ::read, Host::documentCancelled) { temporary ->
            val uri = document(address, number)
            val file = ask(uri, OPEN_SECONDS) { signal ->
                context.contentResolver.openFileDescriptor(uri, "r", signal)
                    ?: throw FileNotFoundException(address)
            }
            try {
                Os.lseek(file.fileDescriptor, 0, OsConstants.SEEK_CUR)
                file
            } catch (e: ErrnoException) {
                file.use {
                    if (e.errno != OsConstants.ESPIPE) throw e
                    val whole = temporary()
                    ParcelFileDescriptor.AutoCloseInputStream(file).use { input ->
                        whole.outputStream().use { out ->
                            transfer(uri, file, input, out, whole, size)
                        }
                    }
                    read(whole)
                }
            }
        }
        return opened.detachFd().toLong()
    }

    private fun transfer(
        uri: Uri,
        file: ParcelFileDescriptor,
        input: InputStream,
        out: OutputStream,
        to: File,
        size: Long,
    ) {
        val poll = arrayOf(StructPollfd().apply {
            fd = file.fileDescriptor
            events = OsConstants.POLLIN.toShort()
        })
        DocumentIO.ask(uri.authority.orEmpty(), QUERY_SECONDS, file::close, Host::documentCancelled) { silence ->
            DocumentIO.copy(input, out, size, { to.usableSpace }) {
                silence.progress()
                // The caller owns the silence budget. A single poll can span a freeze.
                while (Os.poll(poll, DocumentIO.PERIOD) == 0) {
                    if (!poll[0].fd.valid()) throw IOException("document closed")
                }
            }
            if (file.canDetectErrors()) file.checkError()
        }
    }

    /** Keep a permission after a restart. False when it was lent only for this time. */
    @Synchronized
    fun keep(context: Context, uri: Uri): Boolean {
        val resolver = context.contentResolver
        val grants = resolver.persistedUriPermissions
        val limit = if (Build.VERSION.SDK_INT < 30) 128 else 512
        val read = Intent.FLAG_GRANT_READ_URI_PERMISSION
        if (grants.size >= limit && grants.none { it.uri == uri }) {
            val oldest = DocumentIO.oldestFile(grants, { isTree(it.uri) }, { it.persistedTime })
            if (oldest == null) {
                if (isTree(uri)) throw IOException("too many folders")
                return false
            }
            resolver.releasePersistableUriPermission(oldest.uri, read)
        }
        return try {
            resolver.takePersistableUriPermission(uri, read)
            true
        } catch (_: SecurityException) {
            false
        }
    }

    private const val ACCESS = Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_GRANT_WRITE_URI_PERMISSION

    @Synchronized
    fun retainWrite(context: Context, address: String) {
        val uri = Uri.parse(address)
        require(isTree(uri))
        context.contentResolver.takePersistableUriPermission(uri, ACCESS)
    }

    /** A tree on removable media can still have a permission while its card is away. */
    fun writable(context: Context, address: String): Long {
        val tree = Uri.parse(address)
        val resolver = context.contentResolver
        val uri = root(tree)
        return ask(uri) { signal ->
            if (resolver.persistedUriPermissions.none { it.uri == tree && it.isWritePermission && it.isReadPermission }) {
                throw SecurityException("folder permission expired")
            }
            val rows = resolver.query(uri, arrayOf(Document.COLUMN_FLAGS), null, null, null, signal)
                ?: throw IOException("document provider unavailable")
            rows.use {
                if (!it.moveToFirst()) throw FileNotFoundException(address)
                if (it.getInt(0) and Document.FLAG_DIR_SUPPORTS_CREATE == 0) {
                    throw SecurityException("read-only folder")
                }
            }
            if (tree.authority != DEVICE) return@ask -1L
            val volume = DocumentsContract.getTreeDocumentId(tree).substringBefore(':')
            val storage = context.getSystemService(StorageManager::class.java)
                ?: throw IOException("storage unavailable")
            val disk = storage.storageVolumes.firstOrNull {
                if (volume == "primary") it.isPrimary else volume.equals(it.uuid, ignoreCase = true)
            } ?: throw IOException("storage unavailable")
            val dir = if (Build.VERSION.SDK_INT >= 30) disk.directory else {
                context.getExternalFilesDirs(null).filterNotNull().firstOrNull {
                    storage.getStorageVolume(it) == disk
                }
            }
            dir?.usableSpace ?: -1L
        }
    }

    /** Always check the returned document, not a second lookup by the requested name. */
    private fun exact(context: Context, document: Uri, name: String, signal: CancellationSignal) {
        val rows = context.contentResolver.query(document, COLUMNS, null, null, null, signal)
            ?: throw IOException("document provider unavailable")
        rows.use {
            if (!it.moveToFirst()) throw IOException("new document unavailable")
            if (it.getString(it.getColumnIndexOrThrow(Document.COLUMN_DISPLAY_NAME)) != name) {
                throw FileAlreadyExistsException(name)
            }
        }
    }

    fun create(context: Context, address: String, parent: String, name: String, from: String) {
        val folder = document(address, parent)
        val resolver = context.contentResolver
        val signal = CancellationSignal()
        DocumentIO.ask(folder.authority.orEmpty(), QUERY_SECONDS, signal::cancel, Host::documentCancelled) { silence ->
            val type = if (from.isEmpty()) Document.MIME_TYPE_DIR else kind(name)
            val made = DocumentsContract.createDocument(resolver, folder, type, name)
                ?: throw IOException("could not create document")
            try {
                exact(context, made, name, signal)
                if (from.isNotEmpty()) {
                    val source = File(from)
                    source.inputStream().use { input ->
                        val file = resolver.openFileDescriptor(made, "wt", signal)
                            ?: throw IOException("could not write document")
                        ParcelFileDescriptor.AutoCloseOutputStream(file).use { output ->
                            DocumentIO.copy(input, output, source.length(), { Long.MAX_VALUE }) {
                                signal.throwIfCanceled()
                                silence.progress()
                            }
                            if (folder.authority == DEVICE) Os.fsync(file.fileDescriptor)
                        }
                    }
                }
                signal.throwIfCanceled()
            } catch (e: Exception) {
                try {
                    if (DocumentIO.discardCreated(
                        from.isEmpty(), name, e,
                        { nameOf(context, made, signal) },
                        { emptyDirectory(context, made, signal) },
                    )) {
                        DocumentsContract.deleteDocument(resolver, made)
                    }
                } catch (failure: Exception) {
                    e.addSuppressed(failure)
                }
                throw e
            }
        }
    }

    private fun nameOf(context: Context, document: Uri, signal: CancellationSignal): String? =
        context.contentResolver.query(document, arrayOf(Document.COLUMN_DISPLAY_NAME), null, null, null, signal)
            ?.use { if (it.moveToFirst()) it.getString(0) else null }

    private fun emptyDirectory(context: Context, made: Uri, signal: CancellationSignal): Boolean {
        val children = DocumentsContract.buildChildDocumentsUriUsingTree(made, DocumentsContract.getDocumentId(made))
        return context.contentResolver.query(children, arrayOf(Document.COLUMN_DOCUMENT_ID), null, null, null, signal)?.use {
            !it.extras.getBoolean(DocumentsContract.EXTRA_LOADING) &&
                it.extras.getString(DocumentsContract.EXTRA_ERROR) == null && !it.moveToFirst()
        } == true
    }

    fun rename(context: Context, address: String, number: String, old: String, name: String) {
        val uri = document(address, number)
        val resolver = context.contentResolver
        val signal = CancellationSignal()
        DocumentIO.publish(uri.authority.orEmpty(), address, old, QUERY_SECONDS, signal::cancel, Host::documentsClosing) {
            exact(context, uri, old, signal)
            signal.throwIfCanceled()
            val moved = DocumentsContract.renameDocument(resolver, uri, name)
                ?: throw UnsupportedOperationException("cannot rename document")
            try {
                exact(context, moved, name, signal)
            } catch (e: FileAlreadyExistsException) {
                // A race may have made the provider add a number to the name.
                try {
                    DocumentsContract.renameDocument(resolver, moved, old)
                } catch (failure: Exception) {
                    e.addSuppressed(failure)
                }
                throw e
            }
        }
    }

    fun remove(context: Context, address: String, number: String, name: String) {
        val uri = document(address, number)
        ask(uri) { signal ->
            exact(context, uri, name, signal)
            if (!DocumentsContract.deleteDocument(context.contentResolver, uri)) {
                throw IOException("could not remove document")
            }
        }
    }

    @Synchronized
    fun release(context: Context, address: String, keepRead: Boolean) {
        val uri = Uri.parse(address)
        val resolver = context.contentResolver
        ask(uri) { signal ->
            val grant = resolver.persistedUriPermissions.firstOrNull { it.uri == uri } ?: return@ask
            var flags = if (grant.isWritePermission) Intent.FLAG_GRANT_WRITE_URI_PERMISSION else 0
            if (!keepRead && grant.isReadPermission) flags = flags or Intent.FLAG_GRANT_READ_URI_PERMISSION
            signal.throwIfCanceled()
            if (flags != 0) resolver.releasePersistableUriPermission(uri, flags)
        }
    }

    /** Documents that were only lent, copied so that the history can open them again. */
    private const val LENT = "lent"
    private const val LENT_KEPT = 20

    fun borrow(context: Context, uri: Uri): File {
        val folder = File(context.filesDir, LENT)
        val name = name(context, uri).replace('/', '_')
            .takeUnless { it.isEmpty() || it == "." || it == ".." } ?: "document"
        // The same document again takes the place of the first copy.
        val room = File(folder, uri.toString().hashCode().toUInt().toString(16))
        room.mkdirs()
        val copy = File(room, name)
        val part = File.createTempFile("in-", ".part", room)
        try {
            val asset = ask(uri, OPEN_SECONDS) { signal ->
                context.contentResolver.openAssetFileDescriptor(uri, "r", signal)
                    ?: throw FileNotFoundException(uri.toString())
            }
            asset.use {
                val size = it.length
                it.createInputStream().use { input ->
                    part.outputStream().use { out ->
                        transfer(uri, asset.parcelFileDescriptor, input, out, part, size)
                    }
                }
            }
            if (!part.renameTo(copy)) throw IOException("no room for $name")
        } finally {
            part.delete()
        }
        room.setLastModified(System.currentTimeMillis())
        val old = folder.listFiles().orEmpty().filter { it != room }.sortedByDescending { it.lastModified() }
        for (one in old.drop(LENT_KEPT - 1)) one.deleteRecursively()
        return copy
    }

    /** The picker can also offer an existing file for replacement. */
    fun fill(context: Context, document: Uri, from: File, created: Boolean = false) {
        val resolver = context.contentResolver
        fun empty(): Boolean {
            if (created) return true
            val columns = arrayOf(OpenableColumns.SIZE)
            return try {
                ask(document) { signal ->
                    resolver.query(document, columns, null, null, null, signal)?.use {
                        it.moveToFirst() && !it.isNull(0) && it.getLong(0) == 0L
                    } == true
                }
            } catch (_: SecurityException) {
                // A write-only grant cannot tell us whether the document is new.
                false
            }
        }
        DocumentIO.export(from, ::empty, {
            resolver.openOutputStream(document, "wt") ?: throw FileNotFoundException(document.toString())
        }, { DocumentsContract.deleteDocument(resolver, document) })
    }

    /** Write the files of a folder of ours into one a person chose. */
    fun fillTree(context: Context, tree: Uri, from: File) = fillFolder(context, root(tree), from)

    private fun fillFolder(context: Context, folder: Uri, from: File) {
        val resolver = context.contentResolver
        val files = from.listFiles() ?: throw FileNotFoundException(from.name)
        for (file in files.sortedBy { it.name }) {
            val kind = if (file.isDirectory) Document.MIME_TYPE_DIR else kind(file.name)
            val made = DocumentsContract.createDocument(resolver, folder, kind, file.name)
                ?: throw FileNotFoundException(file.name)
            if (file.isDirectory) fillFolder(context, made, file) else fill(context, made, file, true)
        }
    }

    /** Only what Android names the same way: for others it would add an ending of its own. */
    fun kind(name: String): String = when (name.substringAfterLast('.', "").lowercase()) {
        "png" -> "image/png"
        "jpg", "jpeg" -> "image/jpeg"
        "webp" -> "image/webp"
        "txt" -> "text/plain"
        else -> "application/octet-stream"
    }
}
