package alyac.android.ssalsurface

import android.content.Context
import android.net.LocalServerSocket
import android.net.LocalSocket
import android.net.LocalSocketAddress
import android.system.ErrnoException
import android.system.Os
import android.system.OsConstants
import android.util.Log
import java.io.BufferedInputStream
import java.io.DataInputStream
import java.io.EOFException
import java.io.File
import java.io.IOException
import java.io.OutputStream
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.nio.charset.StandardCharsets
import java.util.concurrent.CompletableFuture
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicLong

internal data class GuestStorageStatus(
    val running: Boolean,
    val profile: String,
)

internal data class GuestStat(
    val isDir: Boolean,
    val size: Long,
    val mtimeMs: Long,
    val mode: Int,
)

internal data class GuestDirEntry(
    val name: String,
    val isDir: Boolean,
    val size: Long,
    val mtimeMs: Long,
)

internal data class GuestOpenResult(
    val handle: Long,
    val size: Long,
)

internal object SsalStorageBridge {
    private const val TAG = "SsalStorageBridge"
    private const val SOCKET_NAME = "ssal-storage.sock"
    private const val MAX_FRAME_LEN = 4 * 1024 * 1024
    const val MAX_IO_CHUNK = 512 * 1024

    private const val OP_STATUS: Byte = 1
    private const val OP_STAT: Byte = 2
    private const val OP_READDIR: Byte = 3
    private const val OP_OPEN: Byte = 4
    private const val OP_READ: Byte = 5
    private const val OP_WRITE: Byte = 6
    private const val OP_GET_SIZE: Byte = 7
    private const val OP_FSYNC: Byte = 8
    private const val OP_CLOSE: Byte = 9
    private const val OP_MKDIR: Byte = 10
    private const val OP_DELETE: Byte = 11
    private const val OP_RENAME: Byte = 12

    const val FLAG_RDONLY = 0
    const val FLAG_WRONLY = 1
    const val FLAG_RDWR = 2
    const val FLAG_CREAT = 0x40
    const val FLAG_EXCL = 0x80
    const val FLAG_TRUNC = 0x200

    private val lock = Any()
    private var serverSocket: LocalSocket? = null
    @Volatile
    private var activeConnection: Connection? = null
    private val nextReqId = AtomicLong(1L)

    fun ensureStarted(context: Context) {
        synchronized(lock) {
            if (serverSocket != null) return
            val path = File(context.applicationContext.cacheDir, SOCKET_NAME)
            val socket = LocalSocket()
            val listener = try {
                path.delete()
                socket.bind(LocalSocketAddress(path.absolutePath, LocalSocketAddress.Namespace.FILESYSTEM))
                Os.chmod(path.absolutePath, 0x180)
                LocalServerSocket(socket.fileDescriptor)
            } catch (e: Exception) {
                Log.w(TAG, "Failed to bind $SOCKET_NAME", e)
                runCatching { socket.close() }
                path.delete()
                return
            }
            serverSocket = socket
            Thread({ acceptLoop(socket, listener) }, "SsalStorageBridgeAccept").start()
        }
    }

    fun waitForConnection(timeoutMs: Long = 2_500L): Boolean {
        if (activeConnection != null) return true
        val deadline = System.nanoTime() + TimeUnit.MILLISECONDS.toNanos(timeoutMs)
        while (System.nanoTime() < deadline) {
            if (activeConnection != null) return true
            try {
                Thread.sleep(50)
            } catch (_: InterruptedException) {
                Thread.currentThread().interrupt()
                return activeConnection != null
            }
        }
        return activeConnection != null
    }

    @Throws(ErrnoException::class)
    fun status(): GuestStorageStatus {
        val payload = request("status", OP_STATUS, ByteArray(0), timeoutMs = 3_000L)
        val buf = ByteBuffer.wrap(payload).order(ByteOrder.LITTLE_ENDIAN)
        val running = buf.get().toInt() != 0
        val len = buf.short.toInt() and 0xFFFF
        val nameBytes = ByteArray(len)
        buf.get(nameBytes)
        return GuestStorageStatus(running, String(nameBytes, StandardCharsets.UTF_8))
    }

    @Throws(ErrnoException::class)
    fun stat(path: String): GuestStat {
        val payload = request("stat", OP_STAT, encodeStr(path))
        val buf = ByteBuffer.wrap(payload).order(ByteOrder.LITTLE_ENDIAN)
        val isDir = buf.get().toInt() != 0
        val size = buf.long
        val mtimeMs = buf.long
        val mode = buf.int
        return GuestStat(isDir, size, mtimeMs, mode)
    }

    @Throws(ErrnoException::class)
    fun readdir(path: String): List<GuestDirEntry> {
        val payload = request("readdir", OP_READDIR, encodeStr(path))
        val buf = ByteBuffer.wrap(payload).order(ByteOrder.LITTLE_ENDIAN)
        val count = buf.int
        val entries = ArrayList<GuestDirEntry>(count.coerceAtLeast(0))
        for (i in 0 until count) {
            val nameLen = buf.short.toInt() and 0xFFFF
            val nameBytes = ByteArray(nameLen)
            buf.get(nameBytes)
            val isDir = buf.get().toInt() != 0
            val size = buf.long
            val mtimeMs = buf.long
            entries.add(
                GuestDirEntry(
                    name = String(nameBytes, StandardCharsets.UTF_8),
                    isDir = isDir,
                    size = size,
                    mtimeMs = mtimeMs,
                ),
            )
        }
        return entries
    }

    @Throws(ErrnoException::class)
    fun open(path: String, flags: Int): GuestOpenResult {
        val pathBytes = encodeStr(path)
        val body = ByteBuffer.allocate(4 + pathBytes.size).order(ByteOrder.LITTLE_ENDIAN)
            .putInt(flags)
            .put(pathBytes)
            .array()
        val payload = request("open", OP_OPEN, body)
        val buf = ByteBuffer.wrap(payload).order(ByteOrder.LITTLE_ENDIAN)
        return GuestOpenResult(handle = buf.long, size = buf.long)
    }

    @Throws(ErrnoException::class)
    fun read(handle: Long, offset: Long, length: Int): ByteArray {
        val body = ByteBuffer.allocate(20).order(ByteOrder.LITTLE_ENDIAN)
            .putLong(handle)
            .putLong(offset)
            .putInt(length)
            .array()
        return request("read", OP_READ, body)
    }

    @Throws(ErrnoException::class)
    fun write(handle: Long, offset: Long, data: ByteArray, dataOffset: Int, length: Int): Int {
        val body = ByteBuffer.allocate(16 + length).order(ByteOrder.LITTLE_ENDIAN)
            .putLong(handle)
            .putLong(offset)
            .put(data, dataOffset, length)
            .array()
        val payload = request("write", OP_WRITE, body)
        return ByteBuffer.wrap(payload).order(ByteOrder.LITTLE_ENDIAN).int
    }

    @Throws(ErrnoException::class)
    fun getSize(handle: Long): Long {
        val body = ByteBuffer.allocate(8).order(ByteOrder.LITTLE_ENDIAN).putLong(handle).array()
        val payload = request("getSize", OP_GET_SIZE, body)
        return ByteBuffer.wrap(payload).order(ByteOrder.LITTLE_ENDIAN).long
    }

    @Throws(ErrnoException::class)
    fun fsync(handle: Long) {
        val body = ByteBuffer.allocate(8).order(ByteOrder.LITTLE_ENDIAN).putLong(handle).array()
        request("fsync", OP_FSYNC, body)
    }

    fun close(handle: Long) {
        val body = ByteBuffer.allocate(8).order(ByteOrder.LITTLE_ENDIAN).putLong(handle).array()
        runCatching { request("close", OP_CLOSE, body, timeoutMs = 5_000L) }
    }

    @Throws(ErrnoException::class)
    fun mkdir(path: String) {
        request("mkdir", OP_MKDIR, encodeStr(path))
    }

    @Throws(ErrnoException::class)
    fun delete(path: String) {
        request("delete", OP_DELETE, encodeStr(path))
    }

    @Throws(ErrnoException::class)
    fun rename(oldPath: String, newPath: String) {
        val oldBytes = encodeStr(oldPath)
        val newBytes = encodeStr(newPath)
        val body = ByteBuffer.allocate(oldBytes.size + newBytes.size)
            .put(oldBytes)
            .put(newBytes)
            .array()
        request("rename", OP_RENAME, body)
    }

    @Throws(ErrnoException::class)
    private fun request(
        opName: String,
        op: Byte,
        body: ByteArray,
        timeoutMs: Long = 15_000L,
    ): ByteArray {
        val conn = activeConnection ?: run {
            waitForConnection(2_000L)
            activeConnection
        } ?: throw ErrnoException(opName, OsConstants.ENODEV)

        val reqId = nextReqId.getAndIncrement()
        val future = CompletableFuture<ResponseFrame>()
        conn.pending[reqId] = future

        val frameLen = 9 + body.size
        val frame = ByteBuffer.allocate(4 + frameLen).order(ByteOrder.LITTLE_ENDIAN)
            .putInt(frameLen)
            .putLong(reqId)
            .put(op)
            .put(body)
            .array()

        try {
            conn.writeFrame(frame)
        } catch (e: IOException) {
            conn.pending.remove(reqId)
            conn.close()
            throw ErrnoException(opName, OsConstants.EIO, e)
        }

        val resp = try {
            future.get(timeoutMs, TimeUnit.MILLISECONDS)
        } catch (e: Exception) {
            conn.pending.remove(reqId)
            if (e is InterruptedException) {
                Thread.currentThread().interrupt()
            }
            throw ErrnoException(opName, OsConstants.EIO, e)
        }

        if (resp.errno != 0) {
            throw ErrnoException(opName, resp.errno)
        }
        return resp.payload
    }

    private fun encodeStr(s: String): ByteArray {
        val bytes = s.toByteArray(StandardCharsets.UTF_8)
        return ByteBuffer.allocate(2 + bytes.size).order(ByteOrder.LITTLE_ENDIAN)
            .putShort(bytes.size.toShort())
            .put(bytes)
            .array()
    }

    private fun acceptLoop(server: LocalSocket, listener: LocalServerSocket) {
        while (!Thread.currentThread().isInterrupted) {
            val client = try {
                listener.accept()
            } catch (e: IOException) {
                Log.w(TAG, "acceptLoop ended", e)
                break
            }
            val conn = Connection(client)
            synchronized(lock) {
                activeConnection?.close()
                activeConnection = conn
            }
            conn.startReader()
        }
        runCatching { server.close() }
    }

    private data class ResponseFrame(val errno: Int, val payload: ByteArray)

    private class Connection(private val socket: LocalSocket) {
        val pending = ConcurrentHashMap<Long, CompletableFuture<ResponseFrame>>()
        private val writeLock = Any()
        private val closed = AtomicBoolean(false)
        private val out: OutputStream = socket.outputStream
        private val input = DataInputStream(BufferedInputStream(socket.inputStream))

        fun writeFrame(frame: ByteArray) {
            synchronized(writeLock) {
                if (closed.get()) throw IOException("connection closed")
                out.write(frame)
                out.flush()
            }
        }

        fun startReader() {
            Thread({
                val lenBytes = ByteArray(4)
                try {
                    while (!closed.get()) {
                        input.readFully(lenBytes)
                        val len = ByteBuffer.wrap(lenBytes).order(ByteOrder.LITTLE_ENDIAN).int
                        if (len < 12 || len > MAX_FRAME_LEN) {
                            throw IOException("invalid response length: $len")
                        }
                        val frame = ByteArray(len)
                        input.readFully(frame)
                        val buf = ByteBuffer.wrap(frame).order(ByteOrder.LITTLE_ENDIAN)
                        val reqId = buf.long
                        val errno = buf.int
                        val payload = ByteArray(len - 12)
                        buf.get(payload)
                        pending.remove(reqId)?.complete(ResponseFrame(errno, payload))
                    }
                } catch (_: EOFException) {
                    // Peer disconnected.
                } catch (e: Exception) {
                    if (!closed.get()) {
                        Log.w(TAG, "readerLoop ended", e)
                    }
                } finally {
                    close()
                }
            }, "SsalStorageBridgeRead").start()
        }

        fun close() {
            if (!closed.compareAndSet(false, true)) return
            synchronized(lock) {
                if (activeConnection === this) {
                    activeConnection = null
                }
            }
            runCatching { socket.close() }
            val err = IOException("storage bridge disconnected")
            pending.entries.forEach { (id, future) ->
                if (pending.remove(id, future)) {
                    future.completeExceptionally(err)
                }
            }
        }
    }
}
