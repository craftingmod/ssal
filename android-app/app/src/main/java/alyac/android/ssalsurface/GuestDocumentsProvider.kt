package alyac.android.ssalsurface

import android.content.Context
import android.database.Cursor
import android.database.MatrixCursor
import android.os.CancellationSignal
import android.os.Handler
import android.os.HandlerThread
import android.os.ParcelFileDescriptor
import android.os.ProxyFileDescriptorCallback
import android.os.storage.StorageManager
import android.provider.DocumentsContract
import android.provider.DocumentsContract.Document
import android.provider.DocumentsContract.Root
import android.provider.DocumentsProvider
import android.system.ErrnoException
import android.system.OsConstants
import android.webkit.MimeTypeMap
import java.io.FileNotFoundException
import java.util.concurrent.atomic.AtomicBoolean

class GuestDocumentsProvider : DocumentsProvider() {
    private lateinit var proxyThread: HandlerThread
    private lateinit var proxyHandler: Handler

    override fun onCreate(): Boolean {
        val ctx = context ?: return false
        SsalStorageBridge.ensureStarted(ctx)
        proxyThread = HandlerThread("SsalDocProxy").apply { start() }
        proxyHandler = Handler(proxyThread.looper)
        return true
    }

    override fun shutdown() {
        if (::proxyThread.isInitialized) {
            proxyThread.quitSafely()
        }
        super.shutdown()
    }

    override fun queryRoots(projection: Array<out String>?): Cursor {
        val result = MatrixCursor(projection ?: DEFAULT_ROOT_PROJECTION)
        val ctx = context ?: return result
        SsalStorageBridge.ensureStarted(ctx)
        val status = runCatching { SsalStorageBridge.status() }.getOrNull()
        if (status == null || !status.running) {
            return result
        }
        val title = ctx.getString(R.string.documents_root_title, status.profile.ifEmpty { "default" })
        result.newRow().apply {
            add(Root.COLUMN_ROOT_ID, ROOT_ID)
            add(Root.COLUMN_DOCUMENT_ID, ROOT_DOCUMENT_ID)
            add(Root.COLUMN_TITLE, title)
            add(Root.COLUMN_SUMMARY, "/data/media/0")
            add(
                Root.COLUMN_FLAGS,
                Root.FLAG_LOCAL_ONLY or Root.FLAG_SUPPORTS_CREATE or Root.FLAG_SUPPORTS_IS_CHILD,
            )
            add(Root.COLUMN_MIME_TYPES, "*/*")
            add(Root.COLUMN_ICON, R.mipmap.ic_launcher)
        }
        return result
    }

    override fun queryDocument(documentId: String, projection: Array<out String>?): Cursor {
        val result = MatrixCursor(projection ?: DEFAULT_DOCUMENT_PROJECTION)
        val relPath = toRelativePath(documentId)
        val stat = try {
            SsalStorageBridge.stat(relPath)
        } catch (e: ErrnoException) {
            throw FileNotFoundException("Cannot stat $documentId: ${e.message}")
        }
        val displayName = if (relPath.isEmpty()) {
            context?.getString(R.string.documents_root_name) ?: "sdcard"
        } else {
            relPath.substringAfterLast('/')
        }
        addDocumentRow(result, normalizeDocId(relPath), displayName, stat.isDir, stat.size, stat.mtimeMs)
        return result
    }

    override fun queryChildDocuments(
        parentDocumentId: String,
        projection: Array<out String>?,
        sortOrder: String?,
    ): Cursor {
        val result = MatrixCursor(projection ?: DEFAULT_DOCUMENT_PROJECTION)
        val relParent = toRelativePath(parentDocumentId)
        val entries = try {
            SsalStorageBridge.readdir(relParent)
        } catch (e: ErrnoException) {
            throw FileNotFoundException("Cannot list $parentDocumentId: ${e.message}")
        }
        for (entry in entries) {
            val childRel = if (relParent.isEmpty()) entry.name else "$relParent/${entry.name}"
            addDocumentRow(
                result,
                normalizeDocId(childRel),
                entry.name,
                entry.isDir,
                entry.size,
                entry.mtimeMs,
            )
        }
        return result
    }

    override fun isChildDocument(parentDocumentId: String, documentId: String): Boolean {
        val parent = toRelativePath(parentDocumentId)
        val child = toRelativePath(documentId)
        if (parent == child) return false
        return if (parent.isEmpty()) {
            child.isNotEmpty()
        } else {
            child.startsWith("$parent/")
        }
    }

    override fun getDocumentType(documentId: String): String {
        val relPath = toRelativePath(documentId)
        val stat = try {
            SsalStorageBridge.stat(relPath)
        } catch (e: ErrnoException) {
            throw FileNotFoundException("Cannot stat $documentId: ${e.message}")
        }
        return if (stat.isDir) Document.MIME_TYPE_DIR else mimeTypeForName(relPath)
    }

    override fun openDocument(
        documentId: String,
        mode: String,
        signal: CancellationSignal?,
    ): ParcelFileDescriptor {
        val ctx = context ?: throw FileNotFoundException("Provider context missing")
        val storageManager = ctx.getSystemService(StorageManager::class.java)
            ?: throw FileNotFoundException("StorageManager unavailable")
        val relPath = toRelativePath(documentId)
        if (relPath.isEmpty()) {
            throw FileNotFoundException("Cannot open root directory as a file")
        }

        val pfdMode = ParcelFileDescriptor.parseMode(mode)
        val openFlags = toOpenFlags(pfdMode)
        val opened = try {
            SsalStorageBridge.open(relPath, openFlags)
        } catch (e: ErrnoException) {
            throw FileNotFoundException("Cannot open $documentId ($mode): ${e.message}")
        }

        val handle = opened.handle
        val closed = AtomicBoolean(false)
        val callback = object : ProxyFileDescriptorCallback() {
            override fun onGetSize(): Long {
                if (closed.get()) throw ErrnoException("onGetSize", OsConstants.EBADF)
                return SsalStorageBridge.getSize(handle)
            }

            override fun onRead(offset: Long, size: Int, data: ByteArray): Int {
                if (closed.get()) throw ErrnoException("onRead", OsConstants.EBADF)
                var total = 0
                while (total < size) {
                    val toRead = minOf(size - total, SsalStorageBridge.MAX_IO_CHUNK)
                    val chunk = SsalStorageBridge.read(handle, offset + total, toRead)
                    if (chunk.isEmpty()) break
                    System.arraycopy(chunk, 0, data, total, chunk.size)
                    total += chunk.size
                    if (chunk.size < toRead) break
                }
                return total
            }

            override fun onWrite(offset: Long, size: Int, data: ByteArray): Int {
                if (closed.get()) throw ErrnoException("onWrite", OsConstants.EBADF)
                var total = 0
                while (total < size) {
                    val toWrite = minOf(size - total, SsalStorageBridge.MAX_IO_CHUNK)
                    val written = SsalStorageBridge.write(handle, offset + total, data, total, toWrite)
                    if (written <= 0) break
                    total += written
                }
                return total
            }

            override fun onFsync() {
                if (closed.get()) throw ErrnoException("onFsync", OsConstants.EBADF)
                SsalStorageBridge.fsync(handle)
            }

            override fun onRelease() {
                if (closed.compareAndSet(false, true)) {
                    SsalStorageBridge.close(handle)
                }
            }
        }

        return try {
            storageManager.openProxyFileDescriptor(pfdMode, callback, proxyHandler)
        } catch (e: Exception) {
            if (closed.compareAndSet(false, true)) {
                SsalStorageBridge.close(handle)
            }
            throw FileNotFoundException("openProxyFileDescriptor failed: ${e.message}")
        }
    }

    override fun createDocument(
        parentDocumentId: String,
        mimeType: String,
        displayName: String,
    ): String {
        val cleanName = sanitizeName(displayName)
        val parentRel = toRelativePath(parentDocumentId)
        val targetRel = if (parentRel.isEmpty()) cleanName else "$parentRel/$cleanName"
        try {
            if (mimeType == Document.MIME_TYPE_DIR) {
                SsalStorageBridge.mkdir(targetRel)
            } else {
                val opened = SsalStorageBridge.open(
                    targetRel,
                    SsalStorageBridge.FLAG_RDWR or SsalStorageBridge.FLAG_CREAT or SsalStorageBridge.FLAG_EXCL,
                )
                SsalStorageBridge.close(opened.handle)
            }
        } catch (e: ErrnoException) {
            throw FileNotFoundException("Cannot create $targetRel: ${e.message}")
        }
        return normalizeDocId(targetRel)
    }

    override fun deleteDocument(documentId: String) {
        val relPath = toRelativePath(documentId)
        if (relPath.isEmpty()) {
            throw FileNotFoundException("Cannot delete root")
        }
        try {
            SsalStorageBridge.delete(relPath)
        } catch (e: ErrnoException) {
            throw FileNotFoundException("Cannot delete $documentId: ${e.message}")
        }
    }

    override fun removeDocument(documentId: String, parentDocumentId: String) {
        deleteDocument(documentId)
    }

    override fun renameDocument(documentId: String, displayName: String): String {
        val relPath = toRelativePath(documentId)
        if (relPath.isEmpty()) {
            throw FileNotFoundException("Cannot rename root")
        }
        val cleanName = sanitizeName(displayName)
        val parentRel = relPath.substringBeforeLast('/', "")
        val newRel = if (parentRel.isEmpty()) cleanName else "$parentRel/$cleanName"
        try {
            SsalStorageBridge.rename(relPath, newRel)
        } catch (e: ErrnoException) {
            throw FileNotFoundException("Cannot rename $documentId: ${e.message}")
        }
        return normalizeDocId(newRel)
    }

    private fun addDocumentRow(
        cursor: MatrixCursor,
        docId: String,
        displayName: String,
        isDir: Boolean,
        size: Long,
        mtimeMs: Long,
    ) {
        val mimeType = if (isDir) Document.MIME_TYPE_DIR else mimeTypeForName(displayName)
        var flags = Document.FLAG_SUPPORTS_DELETE or Document.FLAG_SUPPORTS_RENAME
        if (isDir) {
            flags = flags or Document.FLAG_DIR_SUPPORTS_CREATE
        } else {
            flags = flags or Document.FLAG_SUPPORTS_WRITE
        }
        cursor.newRow().apply {
            add(Document.COLUMN_DOCUMENT_ID, docId)
            add(Document.COLUMN_DISPLAY_NAME, displayName)
            add(Document.COLUMN_MIME_TYPE, mimeType)
            add(Document.COLUMN_SIZE, size)
            add(Document.COLUMN_LAST_MODIFIED, mtimeMs)
            add(Document.COLUMN_FLAGS, flags)
        }
    }

    private fun toOpenFlags(pfdMode: Int): Int {
        val hasRead = (pfdMode and ParcelFileDescriptor.MODE_READ_ONLY) != 0 ||
            (pfdMode and ParcelFileDescriptor.MODE_READ_WRITE) != 0
        val hasWrite = (pfdMode and ParcelFileDescriptor.MODE_WRITE_ONLY) != 0 ||
            (pfdMode and ParcelFileDescriptor.MODE_READ_WRITE) != 0 ||
            (pfdMode and ParcelFileDescriptor.MODE_APPEND) != 0
        var flags = when {
            hasRead && hasWrite -> SsalStorageBridge.FLAG_RDWR
            hasWrite -> SsalStorageBridge.FLAG_WRONLY
            else -> SsalStorageBridge.FLAG_RDONLY
        }
        if ((pfdMode and ParcelFileDescriptor.MODE_CREATE) != 0) {
            flags = flags or SsalStorageBridge.FLAG_CREAT
        }
        if ((pfdMode and ParcelFileDescriptor.MODE_TRUNCATE) != 0) {
            flags = flags or SsalStorageBridge.FLAG_TRUNC
        }
        return flags
    }

    private fun toRelativePath(documentId: String): String {
        val trimmed = documentId.trim('/')
        if (trimmed.isEmpty()) return ""
        val parts = trimmed.split('/')
        for (part in parts) {
            if (part.isEmpty() || part == "." || part == "..") {
                throw FileNotFoundException("Invalid documentId: $documentId")
            }
        }
        return parts.joinToString("/")
    }

    private fun normalizeDocId(relPath: String): String =
        if (relPath.isEmpty()) ROOT_DOCUMENT_ID else "/$relPath"

    private fun sanitizeName(displayName: String): String {
        val name = displayName.trim()
        if (name.isEmpty() || name == "." || name == ".." || name.contains('/')) {
            throw IllegalArgumentException("Invalid document name: $displayName")
        }
        return name
    }

    private fun mimeTypeForName(name: String): String {
        val ext = name.substringAfterLast('.', "").lowercase()
        if (ext.isEmpty()) return "application/octet-stream"
        return MimeTypeMap.getSingleton().getMimeTypeFromExtension(ext) ?: "application/octet-stream"
    }

    companion object {
        private const val ROOT_ID = "guest_sdcard"
        private const val ROOT_DOCUMENT_ID = "/"

        private val DEFAULT_ROOT_PROJECTION = arrayOf(
            Root.COLUMN_ROOT_ID,
            Root.COLUMN_MIME_TYPES,
            Root.COLUMN_FLAGS,
            Root.COLUMN_ICON,
            Root.COLUMN_TITLE,
            Root.COLUMN_SUMMARY,
            Root.COLUMN_DOCUMENT_ID,
        )

        private val DEFAULT_DOCUMENT_PROJECTION = arrayOf(
            Document.COLUMN_DOCUMENT_ID,
            Document.COLUMN_MIME_TYPE,
            Document.COLUMN_DISPLAY_NAME,
            Document.COLUMN_LAST_MODIFIED,
            Document.COLUMN_FLAGS,
            Document.COLUMN_SIZE,
        )

        fun authority(context: Context): String = "${context.packageName}.documents"

        fun notifyRootsChanged(context: Context) {
            runCatching {
                context.contentResolver.notifyChange(
                    DocumentsContract.buildRootsUri(authority(context)),
                    null,
                )
            }
        }
    }
}
