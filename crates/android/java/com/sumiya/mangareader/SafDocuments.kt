package com.sumiya.mangareader

import android.content.Context
import android.content.Intent
import android.database.Cursor
import android.net.Uri
import android.provider.DocumentsContract
import android.provider.DocumentsContract.Document
import android.provider.OpenableColumns
import java.io.File
import java.io.FileNotFoundException

/**
 * Documents by the address of the grant they come under, and the number their program gave them.
 * The grant is a folder with everything in it, or one document, which needs no number.
 */
internal object SafDocuments {
    /** The program that keeps the files of the device itself. Its numbers are paths. */
    private const val DEVICE = "com.android.externalstorage.documents"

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
        val name = context.contentResolver.query(document, columns, null, null, null)?.use {
            if (it.moveToFirst()) it.getString(0) else null
        }
        return name ?: uri.lastPathSegment?.substringAfterLast('/') ?: ""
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
            return if (at < 0 || row.isNull(at)) "" else row.getString(at)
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
        val found = context.contentResolver.query(uri, COLUMNS, null, null, null)?.use {
            if (it.moveToFirst()) describe(it) else null
        }
        return found ?: throw FileNotFoundException(address)
    }

    fun children(context: Context, address: String, number: String): List<String> {
        val uri = DocumentsContract.buildChildDocumentsUriUsingTree(Uri.parse(address), number)
        val rows = context.contentResolver.query(uri, COLUMNS, null, null, null)
            ?: throw FileNotFoundException(address)
        return rows.use {
            val all = ArrayList<String>(it.count * COLUMNS.size)
            while (it.moveToNext()) all += describe(it)
            all
        }
    }

    /** The number a document must have, where numbers are paths. */
    fun guess(address: String, path: String): String? {
        val uri = Uri.parse(address)
        if (uri.authority != DEVICE || !isTree(uri)) return null
        val above = DocumentsContract.getTreeDocumentId(uri)
        return if (above.endsWith(":") || above.endsWith("/")) above + path else "$above/$path"
    }

    /** The descriptor is no longer ours: whoever gets it closes it. */
    fun open(context: Context, address: String, number: String): Long {
        val file = context.contentResolver.openFileDescriptor(document(address, number), "r")
            ?: throw FileNotFoundException(address)
        return file.detachFd().toLong()
    }

    /** Keep a permission after a restart. False when it was lent only for this time. */
    fun keep(context: Context, uri: Uri): Boolean = try {
        context.contentResolver
            .takePersistableUriPermission(uri, Intent.FLAG_GRANT_READ_URI_PERMISSION)
        true
    } catch (_: SecurityException) {
        false
    }

    fun release(context: Context, address: String) {
        val uri = Uri.parse(address)
        if (context.contentResolver.persistedUriPermissions.any { it.uri == uri }) {
            context.contentResolver
                .releasePersistableUriPermission(uri, Intent.FLAG_GRANT_READ_URI_PERMISSION)
        }
    }

    /** Documents that were only lent, copied so that the history can open them again. */
    private const val LENT = "lent"
    private const val LENT_KEPT = 20

    fun borrow(context: Context, uri: Uri): File {
        val folder = File(context.filesDir, LENT)
        val old = folder.listFiles().orEmpty().sortedByDescending { it.lastModified() }
        for (one in old.drop(LENT_KEPT - 1)) one.deleteRecursively()
        val name = name(context, uri).replace('/', '_').ifEmpty { "document" }
        // The same document again takes the place of the first copy.
        val room = File(folder, uri.toString().hashCode().toUInt().toString(16))
        room.mkdirs()
        val copy = File(room, name)
        val part = File(room, "$name.part")
        val input = context.contentResolver.openInputStream(uri)
            ?: throw FileNotFoundException(uri.toString())
        input.use { from -> part.outputStream().use { from.copyTo(it) } }
        if (!part.renameTo(copy)) throw java.io.IOException("no room for $name")
        room.setLastModified(System.currentTimeMillis())
        return copy
    }

    /** Write a file into a document that was just made for it. */
    fun fill(context: Context, document: Uri, from: File) {
        val out = context.contentResolver.openOutputStream(document, "wt")
            ?: throw FileNotFoundException(document.toString())
        out.use { to -> from.inputStream().use { it.copyTo(to) } }
    }

    /** Write the files of a folder of ours into one a person chose. */
    fun fillTree(context: Context, tree: Uri, from: File) = fillFolder(context, root(tree), from)

    private fun fillFolder(context: Context, folder: Uri, from: File) {
        val resolver = context.contentResolver
        for (file in from.listFiles().orEmpty().sortedBy { it.name }) {
            val kind = if (file.isDirectory) Document.MIME_TYPE_DIR else kind(file.name)
            val made = DocumentsContract.createDocument(resolver, folder, kind, file.name)
                ?: throw FileNotFoundException(file.name)
            if (file.isDirectory) fillFolder(context, made, file) else fill(context, made, file)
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
