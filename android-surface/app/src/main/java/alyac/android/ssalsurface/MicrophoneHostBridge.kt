package alyac.android.ssalsurface

import android.Manifest
import android.annotation.SuppressLint
import android.content.Context
import android.content.pm.PackageManager
import android.net.LocalServerSocket
import android.net.LocalSocket
import android.net.LocalSocketAddress
import android.system.Os
import android.system.OsConstants
import android.util.Log
import java.io.DataInputStream
import java.io.File
import java.io.IOException

internal class MicrophoneHostBridge(
    private val context: Context,
    private val onActiveChanged: (Boolean) -> Unit,
) {
    private val lock = Any()
    private val path by lazy { File(context.cacheDir, "ssal-mic.sock") }
    private var session: LocalSocket? = null
    private var client: LocalSocket? = null

    fun start() {
        System.loadLibrary("ssal_presenter")
        val socket = LocalSocket()
        val listener = try {
            path.delete()
            socket.bind(LocalSocketAddress(path.absolutePath, LocalSocketAddress.Namespace.FILESYSTEM))
            Os.chmod(path.absolutePath, 0x180)
            LocalServerSocket(socket.fileDescriptor)
        } catch (e: Exception) {
            Log.w(TAG, "Cannot open microphone sharing socket", e)
            runCatching { socket.close() }
            path.delete()
            return
        }
        synchronized(lock) { session = socket }
        Thread({ serve(socket, listener) }, "SsalMicCapture").start()
    }

    fun stop() = synchronized(lock) {
        client?.let { runCatching { it.shutdownInput(); it.shutdownOutput() } }
        client = null
        session?.let {
            runCatching { Os.shutdown(it.fileDescriptor, OsConstants.SHUT_RDWR) }
            runCatching { it.close() }
            path.delete()
        }
        session = null
    }

    private fun canRecord() =
        context.checkSelfPermission(Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED

    private fun serve(socket: LocalSocket, listener: LocalServerSocket) {
        var relayPid: Int? = null
        while (synchronized(lock) { session === socket }) {
            val peer = try {
                listener.accept()
            } catch (_: IOException) {
                return
            }
            peer.use {
                try {
                    val credentials = peer.peerCredentials
                    if (credentials.uid != 0 || credentials.pid <= 0) return@use
                    if (relayPid != null && relayPid != credentials.pid) return@use
                    relayPid = credentials.pid
                    synchronized(lock) {
                        if (session !== socket) return@use
                        client = peer
                    }
                    capture(socket, peer)
                } catch (_: IOException) {
                    // Closing either end ends the recording session.
                } finally {
                    synchronized(lock) { if (client === peer) client = null }
                }
            }
        }
    }

    @SuppressLint("MissingPermission")
    private fun capture(socket: LocalSocket, peer: LocalSocket) {
        peer.soTimeout = 750
        val input = DataInputStream(peer.inputStream)
        val output = peer.outputStream
        val pcm = ByteArray(16384)
        var stream = 0L
        try {
            while (canRecord() && synchronized(lock) { session === socket }) {
                val bytes = Integer.reverseBytes(input.readInt())
                if (bytes !in 2..pcm.size || bytes % 2 != 0) break
                if (stream == 0L) {
                    stream = openCapture(context.packageName)
                    if (stream != 0L) onActiveChanged(true)
                }
                if (stream == 0L || !readCapture(stream, pcm, bytes) || !canRecord()) break
                output.write(pcm, 0, bytes)
            }
        } finally {
            if (stream != 0L) {
                closeCapture(stream)
                onActiveChanged(false)
            }
        }
    }

    private external fun openCapture(packageName: String): Long
    private external fun readCapture(stream: Long, pcm: ByteArray, bytes: Int): Boolean
    private external fun closeCapture(stream: Long)

    companion object {
        private const val TAG = "SsalMicrophone"
    }
}
