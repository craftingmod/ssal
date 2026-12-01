package alyac.android.ssalsurface

import android.app.ActivityManager
import android.content.Context
import android.content.Intent
import android.graphics.Bitmap
import android.graphics.Paint
import android.graphics.Rect
import android.net.LocalServerSocket
import android.net.LocalSocket
import android.net.LocalSocketAddress
import android.net.Uri
import android.system.Os
import android.util.Log
import android.view.MotionEvent
import android.view.SurfaceHolder
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import org.json.JSONArray
import org.json.JSONObject
import java.io.BufferedInputStream
import java.io.BufferedOutputStream
import java.io.DataInputStream
import java.io.DataOutputStream
import java.io.EOFException
import java.io.File
import java.io.IOException
import java.nio.ByteBuffer
import java.nio.charset.StandardCharsets
import java.util.UUID
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.Executors

internal data class GuestAppInfo(
    val packageName: String,
    val className: String,
    val label: String,
    val userId: Int = 0,
)

internal enum class AppWindowStatus {
    OPENING,
    OPEN,
    LOCKED,
    CDM_PENDING,
    ERROR,
    CLOSED,
}

internal data class AppWindowState(
    val windowId: String,
    val sessionId: String,
    val app: GuestAppInfo,
    val displayId: Int = -1,
    val width: Int = 0,
    val height: Int = 0,
    val taskId: Int = -1,
    val status: AppWindowStatus = AppWindowStatus.OPENING,
    val error: String? = null,
)

internal object AppTaskRegistry {
    private val _connected = MutableStateFlow(false)
    val connected: StateFlow<Boolean> = _connected.asStateFlow()

    private val _sessionId = MutableStateFlow<String?>(null)
    val sessionId: StateFlow<String?> = _sessionId.asStateFlow()

    private val _apps = MutableStateFlow<List<GuestAppInfo>>(emptyList())
    val apps: StateFlow<List<GuestAppInfo>> = _apps.asStateFlow()

    private val _appsLoading = MutableStateFlow(false)
    val appsLoading: StateFlow<Boolean> = _appsLoading.asStateFlow()

    private val _appsError = MutableStateFlow<String?>(null)
    val appsError: StateFlow<String?> = _appsError.asStateFlow()

    private val _openWindows = MutableStateFlow<Map<String, AppWindowState>>(emptyMap())
    val openWindows: StateFlow<Map<String, AppWindowState>> = _openWindows.asStateFlow()

    @Volatile
    private var activeBridge: AppTaskHostBridge? = null

    internal fun attachBridge(bridge: AppTaskHostBridge, sessionId: String?) {
        activeBridge = bridge
        if (sessionId != null && _sessionId.value != sessionId) {
            _openWindows.value = emptyMap()
            _apps.value = emptyList()
            _appsError.value = null
        }
        _sessionId.value = sessionId
    }

    internal fun updateSessionId(bridge: AppTaskHostBridge, sessionId: String?) {
        if (activeBridge !== bridge) return
        if (_sessionId.value != sessionId) {
            _openWindows.value = emptyMap()
            _apps.value = emptyList()
            _appsError.value = null
            _sessionId.value = sessionId
        }
    }

    internal fun detachBridge(bridge: AppTaskHostBridge) {
        if (activeBridge === bridge) {
            activeBridge = null
            _connected.value = false
            _sessionId.value = null
            _appsLoading.value = false
            _appsError.value = null
            _apps.value = emptyList()
            _openWindows.value = emptyMap()
        }
    }

    internal fun setConnected(bridge: AppTaskHostBridge, value: Boolean) {
        if (activeBridge !== bridge) return
        _connected.value = value
        if (!value) {
            _appsLoading.value = false
            _openWindows.value = emptyMap()
        }
    }

    internal fun setAppsLoading(loading: Boolean) {
        _appsLoading.value = loading
    }

    internal fun setAppsResult(list: List<GuestAppInfo>, error: String?) {
        _appsLoading.value = false
        _appsError.value = error
        if (error == null) {
            _apps.value = list
        }
    }

    internal fun putWindow(state: AppWindowState) {
        _openWindows.update { it + (state.windowId to state) }
    }

    internal fun updateWindow(windowId: String, transform: (AppWindowState) -> AppWindowState) {
        _openWindows.update { windows ->
            val current = windows[windowId] ?: return@update windows
            windows + (windowId to transform(current))
        }
    }

    internal fun removeWindow(windowId: String) {
        _openWindows.update { it - windowId }
    }

    fun refreshApps() {
        activeBridge?.requestAppsList()
    }

    fun launchOrFocusApp(context: Context, app: GuestAppInfo) {
        val currentSession = _sessionId.value ?: return
        val existing = _openWindows.value.values.firstOrNull { win ->
            win.sessionId == currentSession &&
                win.app.userId == app.userId &&
                win.app.packageName == app.packageName &&
                win.app.className == app.className &&
                win.status != AppWindowStatus.ERROR &&
                win.status != AppWindowStatus.CLOSED
        }
        val windowId = existing?.windowId ?: UUID.randomUUID().toString()
        if (existing == null) {
            putWindow(
                AppWindowState(
                    windowId = windowId,
                    sessionId = currentSession,
                    app = app,
                    status = AppWindowStatus.OPENING,
                ),
            )
        }
        val intent = Intent(context, AppTaskActivity::class.java).apply {
            action = Intent.ACTION_VIEW
            data = Uri.parse("ssal-app://$windowId")
            addFlags(Intent.FLAG_ACTIVITY_NEW_DOCUMENT or Intent.FLAG_ACTIVITY_NEW_TASK)
            putExtra(AppTaskActivity.EXTRA_WINDOW_ID, windowId)
            putExtra(AppTaskActivity.EXTRA_SESSION_ID, currentSession)
            putExtra(AppTaskActivity.EXTRA_PACKAGE_NAME, app.packageName)
            putExtra(AppTaskActivity.EXTRA_CLASS_NAME, app.className)
            putExtra(AppTaskActivity.EXTRA_APP_LABEL, app.label)
            putExtra(AppTaskActivity.EXTRA_USER_ID, app.userId)
        }
        context.startActivity(intent)
    }

    fun attachSurface(windowId: String, holder: SurfaceHolder, width: Int, height: Int, densityDpi: Int) {
        activeBridge?.attachSurface(windowId, holder, width, height, densityDpi)
    }

    fun retryOpenWindow(windowId: String, densityDpi: Int) {
        activeBridge?.retryOpenWindow(windowId, densityDpi)
    }

    fun detachSurface(windowId: String, holder: SurfaceHolder) {
        activeBridge?.detachSurface(windowId, holder)
    }

    fun sendTouch(windowId: String, event: MotionEvent, viewWidth: Int, viewHeight: Int) {
        activeBridge?.sendTouch(windowId, event, viewWidth, viewHeight)
    }

    fun cancelTouch(windowId: String) {
        activeBridge?.cancelTouch(windowId)
    }

    fun sendBackKey(windowId: String) {
        activeBridge?.sendBackKey(windowId)
    }

    fun closeWindow(windowId: String) {
        if (windowId !in _openWindows.value) return
        activeBridge?.closeWindow(windowId) ?: removeWindow(windowId)
    }
}

internal class AppTaskHostBridge(private val context: Context) {
    private class SurfaceTarget {
        val lock = Any()
        var holder: SurfaceHolder? = null
        var viewWidth: Int = 0
        var viewHeight: Int = 0
        var densityDpi: Int = 0
        var bitmap: Bitmap? = null
        var opened: Boolean = false
        val dstRect = Rect()
        val paint = Paint().apply { isFilterBitmap = false }
    }

    private val ioLock = Any()
    private val socketPath by lazy { File(context.cacheDir, "ssal-app.sock") }
    private val writerExecutor = Executors.newSingleThreadExecutor { r ->
        Thread(r, "SsalAppBridgeWriter")
    }
    private val targets = ConcurrentHashMap<String, SurfaceTarget>()

    private var serverSocket: LocalSocket? = null
    private var clientSocket: LocalSocket? = null
    private var clientOut: DataOutputStream? = null
    @Volatile
    private var stopped = false

    fun start(sessionId: String?) {
        synchronized(ioLock) {
            if (serverSocket != null) {
                AppTaskRegistry.updateSessionId(this, sessionId)
                return
            }
            stopped = false
            AppTaskRegistry.attachBridge(this, sessionId)
            val socket = LocalSocket()
            val listener = try {
                socketPath.delete()
                socket.bind(LocalSocketAddress(socketPath.absolutePath, LocalSocketAddress.Namespace.FILESYSTEM))
                Os.chmod(socketPath.absolutePath, 0x180)
                LocalServerSocket(socket.fileDescriptor)
            } catch (e: Exception) {
                Log.w(TAG, "Failed to bind ssal-app.sock", e)
                runCatching { socket.close() }
                socketPath.delete()
                return
            }
            serverSocket = socket
            Thread({ acceptLoop(socket, listener) }, "SsalAppBridgeAccept").start()
        }
    }

    fun updateSessionId(sessionId: String?) {
        AppTaskRegistry.updateSessionId(this, sessionId)
    }

    fun stop() {
        stopped = true
        synchronized(ioLock) {
            runCatching { clientOut?.close() }
            clientOut = null
            runCatching { clientSocket?.close() }
            clientSocket = null
            runCatching { serverSocket?.close() }
            serverSocket = null
            socketPath.delete()
        }
        targets.clear()
        AppTaskRegistry.detachBridge(this)
        writerExecutor.shutdownNow()
    }

    private fun acceptLoop(server: LocalSocket, listener: LocalServerSocket) {
        while (!stopped) {
            val client = try {
                listener.accept()
            } catch (_: IOException) {
                break
            }
            val peer = runCatching { client.peerCredentials }.getOrNull()
            if (peer == null || peer.uid != 0) {
                runCatching { client.close() }
                continue
            }
            handleClient(client)
        }
        synchronized(ioLock) {
            if (serverSocket === server) {
                runCatching { server.close() }
                serverSocket = null
            }
        }
    }

    private fun handleClient(client: LocalSocket) {
        val out = DataOutputStream(BufferedOutputStream(client.outputStream))
        val inp = DataInputStream(BufferedInputStream(client.inputStream))
        synchronized(ioLock) {
            runCatching { clientSocket?.close() }
            clientSocket = client
            clientOut = out
        }
        AppTaskRegistry.setConnected(this, true)
        requestAppsList()

        try {
            while (!stopped) {
                val type = inp.readByte()
                val len = inp.readInt()
                if (len < 0 || len > MAX_PAYLOAD_BYTES) {
                    throw IOException("Invalid payload size: $len")
                }
                val payload = ByteArray(len)
                inp.readFully(payload)
                when (type) {
                    TYPE_JSON -> handleJson(String(payload, StandardCharsets.UTF_8))
                    TYPE_FRAME -> handleFrame(payload)
                }
            }
        } catch (_: EOFException) {
            // Disconnected
        } catch (e: IOException) {
            if (!stopped) Log.w(TAG, "ssal-app.sock read ended", e)
        } finally {
            synchronized(ioLock) {
                if (clientSocket === client) {
                    clientSocket = null
                    clientOut = null
                }
            }
            runCatching { client.close() }
            AppTaskRegistry.setConnected(this, false)
        }
    }

    private fun sendJson(obj: JSONObject) {
        val bytes = obj.toString().toByteArray(StandardCharsets.UTF_8)
        writerExecutor.execute {
            val out = synchronized(ioLock) { clientOut } ?: return@execute
            try {
                synchronized(out) {
                    out.writeByte(TYPE_JSON.toInt())
                    out.writeInt(bytes.size)
                    out.write(bytes)
                    out.flush()
                }
            } catch (e: IOException) {
                Log.w(TAG, "Failed writing to ssal-app.sock", e)
            }
        }
    }

    fun requestAppsList() {
        if (!AppTaskRegistry.connected.value) {
            AppTaskRegistry.setAppsResult(emptyList(), "Guest app agent not connected")
            return
        }
        AppTaskRegistry.setAppsLoading(true)
        val req = JSONObject().apply {
            put("op", "list_apps")
            put("reqId", UUID.randomUUID().toString())
        }
        sendJson(req)
    }

    fun attachSurface(windowId: String, holder: SurfaceHolder, width: Int, height: Int, densityDpi: Int) {
        if (width <= 0 || height <= 0) return
        val target = targets.computeIfAbsent(windowId) { SurfaceTarget() }
        val shouldOpen: Boolean
        val needsFrame: Boolean
        synchronized(target.lock) {
            needsFrame = target.opened && target.holder == null
            target.holder = holder
            target.viewWidth = width
            target.viewHeight = height
            target.densityDpi = densityDpi
            shouldOpen = !target.opened
            target.opened = true
        }
        val state = AppTaskRegistry.openWindows.value[windowId] ?: return
        if (shouldOpen && state.displayId <= 0) {
            val req = JSONObject().apply {
                put("op", "open_window")
                put("reqId", UUID.randomUUID().toString())
                put("windowId", windowId)
                put("packageName", state.app.packageName)
                put("className", state.app.className)
                put("userId", state.app.userId)
                put("width", width)
                put("height", height)
                put("densityDpi", densityDpi)
            }
            sendJson(req)
        } else if (state.displayId > 0 && (needsFrame || state.width != width || state.height != height)) {
            resizeWindow(windowId, width, height, densityDpi, needsFrame)
        }
    }

    private fun resizeWindow(windowId: String, width: Int, height: Int, densityDpi: Int, refresh: Boolean) {
        sendJson(
            JSONObject().apply {
                put("op", "resize_window")
                put("windowId", windowId)
                put("width", width)
                put("height", height)
                put("densityDpi", densityDpi)
                put("refresh", refresh)
            },
        )
    }

    fun retryOpenWindow(windowId: String, densityDpi: Int) {
        val state = AppTaskRegistry.openWindows.value[windowId] ?: return
        if ((state.status != AppWindowStatus.LOCKED && state.status != AppWindowStatus.CDM_PENDING) || state.displayId > 0) return
        val target = targets[windowId] ?: return
        val width: Int
        val height: Int
        val hasValidHolder: Boolean
        synchronized(target.lock) {
            hasValidHolder = target.holder?.surface?.isValid == true
            width = target.viewWidth
            height = target.viewHeight
            if (hasValidHolder && width > 0 && height > 0) {
                target.opened = true
            }
        }
        if (!hasValidHolder || width <= 0 || height <= 0) return
        AppTaskRegistry.updateWindow(windowId) { cur ->
            cur.copy(status = AppWindowStatus.OPENING, error = null)
        }
        val req = JSONObject().apply {
            put("op", "open_window")
            put("reqId", UUID.randomUUID().toString())
            put("windowId", windowId)
            put("packageName", state.app.packageName)
            put("className", state.app.className)
            put("userId", state.app.userId)
            put("width", width)
            put("height", height)
            put("densityDpi", densityDpi)
        }
        sendJson(req)
    }

    fun detachSurface(windowId: String, holder: SurfaceHolder) {
        val target = targets[windowId] ?: return
        synchronized(target.lock) {
            if (target.holder === holder) {
                target.holder = null
            }
        }
        cancelTouch(windowId)
    }

    fun sendTouch(windowId: String, event: MotionEvent, viewWidth: Int, viewHeight: Int) {
        if (viewWidth <= 0 || viewHeight <= 0) return
        val win = AppTaskRegistry.openWindows.value[windowId] ?: return
        if (win.displayId <= 0 || win.width <= 0 || win.height <= 0) return

        val scaleX = win.width.toFloat() / viewWidth.toFloat()
        val scaleY = win.height.toFloat() / viewHeight.toFloat()
        val pointers = JSONArray()
        for (i in 0 until event.pointerCount) {
            pointers.put(
                JSONObject().apply {
                    put("id", event.getPointerId(i))
                    put("x", (event.getX(i) * scaleX).toDouble())
                    put("y", (event.getY(i) * scaleY).toDouble())
                    put("pressure", event.getPressure(i).toDouble())
                },
            )
        }
        sendJson(
            JSONObject().apply {
                put("op", "touch")
                put("windowId", windowId)
                put("action", event.action)
                put("downTime", event.downTime)
                put("eventTime", event.eventTime)
                put("pointers", pointers)
            },
        )
    }

    fun cancelTouch(windowId: String) {
        sendJson(
            JSONObject().apply {
                put("op", "cancel_touch")
                put("windowId", windowId)
            },
        )
    }

    fun sendBackKey(windowId: String) {
        sendJson(
            JSONObject().apply {
                put("op", "key")
                put("windowId", windowId)
                put("action", android.view.KeyEvent.ACTION_DOWN)
                put("keyCode", android.view.KeyEvent.KEYCODE_BACK)
            },
        )
        sendJson(
            JSONObject().apply {
                put("op", "key")
                put("windowId", windowId)
                put("action", android.view.KeyEvent.ACTION_UP)
                put("keyCode", android.view.KeyEvent.KEYCODE_BACK)
            },
        )
    }

    fun closeWindow(windowId: String) {
        clearWindow(windowId)
        sendJson(
            JSONObject().apply {
                put("op", "close_window")
                put("windowId", windowId)
            },
        )
    }

    private fun clearWindow(windowId: String) {
        targets.remove(windowId)?.let { target ->
            synchronized(target.lock) {
                target.holder = null
                target.bitmap?.recycle()
                target.bitmap = null
            }
        }
        AppTaskRegistry.removeWindow(windowId)
    }

    private fun handleJson(raw: String) {
        val obj = runCatching { JSONObject(raw) }.getOrNull() ?: return
        when (obj.optString("op")) {
            "apps_list" -> {
                val arr = obj.optJSONArray("apps") ?: JSONArray()
                val parsed = ArrayList<GuestAppInfo>(arr.length())
                for (i in 0 until arr.length()) {
                    val item = arr.optJSONObject(i) ?: continue
                    val pkg = item.optString("packageName").trim()
                    val cls = item.optString("className").trim()
                    if (pkg.isEmpty() || cls.isEmpty()) continue
                    val label = item.optString("label").trim().ifEmpty { pkg }
                    val userId = item.optInt("userId", 0)
                    parsed.add(GuestAppInfo(pkg, cls, label, userId))
                }
                AppTaskRegistry.setAppsResult(parsed, null)
            }
            "apps_error" -> {
                AppTaskRegistry.setAppsResult(emptyList(), obj.optString("error", "Failed to list apps"))
            }
            "window_opened" -> {
                val windowId = obj.optString("windowId")
                val width = obj.optInt("width")
                val height = obj.optInt("height")
                AppTaskRegistry.updateWindow(windowId) { cur ->
                    cur.copy(
                        displayId = obj.optInt("displayId", -1),
                        width = obj.optInt("width", cur.width),
                        height = obj.optInt("height", cur.height),
                        taskId = obj.optInt("taskId", -1),
                        status = AppWindowStatus.OPEN,
                        error = null,
                    )
                }
                targets[windowId]?.let { target ->
                    synchronized(target.lock) {
                        if (target.holder != null && (target.viewWidth != width || target.viewHeight != height)) {
                            resizeWindow(windowId, target.viewWidth, target.viewHeight, target.densityDpi, false)
                        }
                    }
                }
            }
            "window_resized" -> {
                val windowId = obj.optString("windowId")
                AppTaskRegistry.updateWindow(windowId) { cur ->
                    cur.copy(
                        width = obj.optInt("width", cur.width),
                        height = obj.optInt("height", cur.height),
                    )
                }
            }
            "window_error" -> {
                val windowId = obj.optString("windowId")
                AppTaskRegistry.updateWindow(windowId) { cur ->
                    cur.copy(
                        status = AppWindowStatus.ERROR,
                        error = obj.optString("error", "Failed to open app window"),
                    )
                }
            }
            "window_locked" -> {
                val windowId = obj.optString("windowId")
                targets[windowId]?.let { target ->
                    synchronized(target.lock) {
                        target.opened = false
                    }
                }
                AppTaskRegistry.updateWindow(windowId) { cur ->
                    cur.copy(
                        status = AppWindowStatus.LOCKED,
                        error = null,
                    )
                }
            }
            "window_cdm_pending" -> {
                val windowId = obj.optString("windowId")
                targets[windowId]?.let { target ->
                    synchronized(target.lock) {
                        target.opened = false
                    }
                }
                AppTaskRegistry.updateWindow(windowId) { cur ->
                    cur.copy(
                        status = AppWindowStatus.CDM_PENDING,
                        error = null,
                    )
                }
            }
            "guest_unlocked" -> {
                val densityDpi = context.resources.displayMetrics.densityDpi
                AppTaskRegistry.openWindows.value.values
                    .filter { it.status == AppWindowStatus.LOCKED }
                    .forEach { win ->
                        retryOpenWindow(win.windowId, densityDpi)
                    }
            }
            "cdm_approved" -> {
                val densityDpi = context.resources.displayMetrics.densityDpi
                AppTaskRegistry.openWindows.value.values
                    .filter { it.status == AppWindowStatus.CDM_PENDING }
                    .forEach { win ->
                        retryOpenWindow(win.windowId, densityDpi)
                    }
            }
            "cdm_failed" -> {
                AppTaskRegistry.openWindows.value.values
                    .filter { it.status == AppWindowStatus.CDM_PENDING }
                    .forEach { win ->
                        AppTaskRegistry.updateWindow(win.windowId) { cur ->
                            cur.copy(status = AppWindowStatus.ERROR)
                        }
                    }
            }
            "window_closed" -> {
                val windowId = obj.optString("windowId")
                clearWindow(windowId)
                context.mainExecutor.execute { finishHostTask(windowId) }
            }
        }
    }

    private fun finishHostTask(windowId: String) {
        val activityManager = context.getSystemService(ActivityManager::class.java)
        for (task in activityManager.appTasks) {
            try {
                val intent = task.taskInfo?.baseIntent
                if (intent?.component?.className == AppTaskActivity::class.java.name &&
                    intent.dataString == "ssal-app://$windowId"
                ) {
                    task.finishAndRemoveTask()
                    return
                }
            } catch (_: IllegalArgumentException) {
                // The task may already have been removed by the activity or Recents.
            }
        }
    }

    private fun handleFrame(payload: ByteArray) {
        if (payload.size < 18) return
        val bb = ByteBuffer.wrap(payload)
        val idLen = bb.short.toInt() and 0xFFFF
        if (idLen <= 0 || payload.size < 2 + idLen + 16) return
        val idBytes = ByteArray(idLen)
        bb.get(idBytes)
        val windowId = String(idBytes, StandardCharsets.UTF_8)
        val width = bb.int
        val height = bb.int
        bb.long // seq
        if (width <= 0 || height <= 0) return
        val pixels = width.toLong() * height
        if (pixels > bb.remaining() / 4 || bb.remaining().toLong() != pixels * 4) return

        val target = targets[windowId] ?: return
        synchronized(target.lock) {
            val holder = target.holder ?: return
            if (!holder.surface.isValid) return
            var bmp = target.bitmap
            if (bmp == null || bmp.width != width || bmp.height != height) {
                bmp?.recycle()
                bmp = Bitmap.createBitmap(width, height, Bitmap.Config.ARGB_8888)
                target.bitmap = bmp
            }
            bmp.copyPixelsFromBuffer(bb)
            val canvas = holder.lockCanvas() ?: return
            try {
                target.dstRect.set(0, 0, canvas.width, canvas.height)
                canvas.drawBitmap(bmp, null, target.dstRect, target.paint)
            } finally {
                holder.unlockCanvasAndPost(canvas)
            }
        }
    }

    companion object {
        private const val TAG = "AppTaskHostBridge"
        private const val TYPE_JSON: Byte = 1
        private const val TYPE_FRAME: Byte = 2
        private const val MAX_PAYLOAD_BYTES = 16 * 1024 * 1024
    }
}
