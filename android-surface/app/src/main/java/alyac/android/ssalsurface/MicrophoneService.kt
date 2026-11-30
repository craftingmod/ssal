package alyac.android.ssalsurface

import android.Manifest
import android.annotation.SuppressLint
import android.app.NotificationManager
import android.app.Service
import android.content.Intent
import android.content.pm.PackageManager
import android.content.pm.ServiceInfo
import android.net.LocalServerSocket
import android.net.LocalSocket
import android.net.LocalSocketAddress
import android.os.Build
import android.os.Handler
import android.os.IBinder
import android.system.Os
import android.system.OsConstants
import android.util.Log
import java.io.DataInputStream
import java.io.File
import java.io.IOException

class MicrophoneService : Service() {
    private val lock = Any()
    private var session: LocalSocket? = null
    private var client: LocalSocket? = null
    private val path by lazy { File(cacheDir, "ssal-mic.sock") }
    private val main by lazy { Handler(mainLooper) }
    private val notifications by lazy { getSystemService(NotificationManager::class.java) }
    private var guestSession: GuestSession? = null
    private var microphoneActive = false
    private var cameraBridge: CameraHostBridge? = null

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        val id = intent?.getStringExtra(GuestSession.EXTRA_ID)
        val current = GuestSession.current(this)
        if (current == null || !current.canConnect(id)) {
            if (guestSession == null) {
                // A tap already delivered by Android still requires a foreground promotion.
                startForeground(
                    GuestSessionNotifications.STALE_ID,
                    GuestSessionNotifications.build(this, R.string.guest_ended),
                    lifecycleType(),
                )
                stopForeground(STOP_FOREGROUND_REMOVE)
                stopSelf(startId)
            }
        } else if (guestSession?.id != current.id) {
            startGuestSession(current)
        }
        return START_NOT_STICKY
    }

    private fun lifecycleType() = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
        ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE
    } else {
        0
    }

    private fun startGuestSession(current: GuestSession) {
        stopSharing()
        guestSession = current
        microphoneActive = false
        val microphoneType = if (canRecord()) ServiceInfo.FOREGROUND_SERVICE_TYPE_MICROPHONE else 0
        val cameraType = if (canUseCamera()) ServiceInfo.FOREGROUND_SERVICE_TYPE_CAMERA else 0
        val initial = GuestSessionNotifications.build(this, current.title, proxy = current)
        var microphoneEnabled = microphoneType != 0
        var cameraEnabled = cameraType != 0
        try {
            startForeground(
                GuestSessionNotifications.ID,
                initial,
                lifecycleType() or microphoneType or cameraType,
            )
        } catch (e: SecurityException) {
            Log.w(TAG, "Cannot start full foreground service types", e)
            cameraEnabled = false
            microphoneEnabled = try {
                if (microphoneType == 0) throw e
                startForeground(GuestSessionNotifications.ID, initial, lifecycleType() or microphoneType)
                true
            } catch (_: SecurityException) {
                startForeground(GuestSessionNotifications.ID, initial, lifecycleType())
                false
            }
        }
        connected = this
        if (microphoneEnabled) startSharing()
        if (cameraEnabled) startCameraBridge()
    }

    private fun finishGuestSession() {
        connected = null
        guestSession = null
        stopSharing()
        stopForeground(STOP_FOREGROUND_REMOVE)
        stopSelf()
    }

    private fun publishNotification() {
        val current = guestSession ?: return
        notifications.notify(GuestSessionNotifications.ID,
            GuestSessionNotifications.build(this, current.title, microphoneActive, proxy = current))
    }

    private fun setMicrophoneActive(socket: LocalSocket, active: Boolean) {
        main.post {
            if (session === socket && microphoneActive != active) {
                microphoneActive = active
                publishNotification()
            }
        }
    }

    private fun startSharing() {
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

    private fun serve(socket: LocalSocket, listener: LocalServerSocket) {
        var relayPid: Int? = null
        while (synchronized(lock) { session === socket }) {
            val peer = try { listener.accept() } catch (_: IOException) { return }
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

    private fun canRecord() =
        checkSelfPermission(Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED

    private fun canUseCamera() =
        checkSelfPermission(Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED

    private fun startCameraBridge() {
        System.loadLibrary("ssal_presenter")
        val bridge = CameraHostBridge(this)
        bridge.start()
        synchronized(lock) { cameraBridge = bridge }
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
                    stream = openCapture(packageName)
                    if (stream != 0L) setMicrophoneActive(socket, true)
                }
                if (stream == 0L || !readCapture(stream, pcm, bytes) || !canRecord()) break
                output.write(pcm, 0, bytes)
            }
        } finally {
            if (stream != 0L) {
                closeCapture(stream)
                setMicrophoneActive(socket, false)
            }
        }
    }

    override fun onDestroy() {
        if (connected === this) connected = null
        stopSharing()
        super.onDestroy()
    }

    private fun stopSharing() = synchronized(lock) {
        cameraBridge?.stop()
        cameraBridge = null
        client?.let { runCatching { it.shutdownInput(); it.shutdownOutput() } }
        session?.let {
            runCatching { Os.shutdown(it.fileDescriptor, OsConstants.SHUT_RDWR) }
            runCatching { it.close() }
            path.delete()
        }
        session = null
    }

    private external fun openCapture(packageName: String): Long
    private external fun readCapture(stream: Long, pcm: ByteArray, bytes: Int): Boolean
    private external fun closeCapture(stream: Long)

    companion object {
        private const val TAG = "SsalMicrophone"
        private var connected: MicrophoneService? = null

        internal fun disconnect(id: String) {
            connected?.takeIf { it.guestSession?.id == id }?.finishGuestSession()
        }

        internal fun updateSession(session: GuestSession): Boolean {
            val service = connected?.takeIf { it.guestSession?.id == session.id } ?: return false
            service.guestSession = session
            service.publishNotification()
            return true
        }
    }
}
