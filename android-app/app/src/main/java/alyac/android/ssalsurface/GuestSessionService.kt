package alyac.android.ssalsurface

import android.Manifest
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.content.pm.ServiceInfo
import android.net.Uri
import android.os.Build
import android.os.Handler
import android.os.IBinder
import android.util.Log
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import java.io.IOException
import java.util.concurrent.Executors

internal enum class GuestLifecyclePhase {
    IDLE,
    STARTING,
    BOOTING,
    RUNNING,
    STOPPING,
}

internal data class GuestServiceState(
    val phase: GuestLifecyclePhase = GuestLifecyclePhase.IDLE,
    val profile: String? = null,
    val sessionId: String? = null,
    val microphoneActive: Boolean = false,
    val proxyRunning: Boolean = false,
    val lastError: String? = null,
) {
    val isBusy: Boolean
        get() = phase == GuestLifecyclePhase.STARTING || phase == GuestLifecyclePhase.STOPPING

    val isActive: Boolean
        get() = phase != GuestLifecyclePhase.IDLE
}

class GuestSessionService : Service() {
    private val lock = Any()
    private val main by lazy { Handler(mainLooper) }
    private val notifications by lazy { getSystemService(NotificationManager::class.java) }
    private val executor = Executors.newSingleThreadExecutor { runnable ->
        Thread(runnable, "SsalSessionControl")
    }

    private var guestSession: GuestSession? = null
    private var microphoneBridge: MicrophoneHostBridge? = null
    private var cameraBridge: CameraHostBridge? = null
    private var notificationBridge: NotificationHostBridge? = null
    private var appTaskBridge: AppTaskHostBridge? = null
    private var httpsProxy: GuestHttpsProxy? = null
    private var microphoneActive = false

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onCreate() {
        super.onCreate()
        SsalCliBridge.ensureStarted(this)
        SsalStorageBridge.ensureStarted(this)
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        SsalCliBridge.ensureStarted(this)
        SsalStorageBridge.ensureStarted(this)
        when (intent?.action) {
            ACTION_START_PROFILE -> {
                val profile = intent.getStringExtra(EXTRA_PROFILE)?.trim().orEmpty()
                val debug = intent.getBooleanExtra(EXTRA_DEBUG, false)
                if (profile.isEmpty()) {
                    stopStale(startId)
                } else {
                    handleStartProfile(profile, debug)
                }
            }
            ACTION_STOP_GUEST -> handleStopGuest()
            ACTION_ENABLE_PROXY -> handleEnableProxy(intent.getStringExtra(GuestSession.EXTRA_ID), startId)
            ACTION_DISABLE_PROXY -> handleDisableProxy(intent.getStringExtra(GuestSession.EXTRA_ID), startId)
            else -> {
                val id = intent?.getStringExtra(GuestSession.EXTRA_ID)
                val current = GuestSession.current(this)
                if (current == null || !current.canConnect(id)) {
                    stopStale(startId)
                } else if (guestSession?.id != current.id) {
                    attachToSession(current)
                }
            }
        }
        return START_NOT_STICKY
    }

    private fun stopStale(startId: Int) {
        if (running === this && _state.value.isActive) return
        // A foreground service start delivered by Android still requires startForeground().
        startForeground(
            GuestSessionNotifications.STALE_ID,
            GuestSessionNotifications.build(this, R.string.guest_ended, ongoing = false),
            lifecycleType(),
        )
        stopForeground(STOP_FOREGROUND_REMOVE)
        stopSelf(startId)
    }

    private fun handleStartProfile(profile: String, debug: Boolean) {
        if (_state.value.isActive && _state.value.phase != GuestLifecyclePhase.IDLE) {
            return
        }
        running = this
        guestSession = GuestSession.current(this)
        microphoneActive = false
        _state.value = GuestServiceState(
            phase = GuestLifecyclePhase.STARTING,
            profile = profile,
            sessionId = guestSession?.id,
        )
        startUnifiedForeground(R.string.guest_starting)
        startDeviceBridges()

        executor.execute {
            if (!SsalCliBridge.waitForConnection(3_000L)) {
                main.post {
                    failAndStop(getString(R.string.guest_relay_disconnected))
                }
                return@execute
            }
            val result = if (debug) {
                SsalCliBridge.execute("start", "--debug", profile)
            } else {
                SsalCliBridge.execute("start", profile)
            }
            main.post {
                if (running !== this || _state.value.phase == GuestLifecyclePhase.STOPPING) return@post
                if (!result.ok) {
                    failAndStop(result.summary)
                    return@post
                }
                val latest = GuestSession.current(this)
                if (latest != null) {
                    guestSession = latest
                    appTaskBridge?.updateSessionId(latest.id)
                }
                val nextPhase = when {
                    latest?.ready == true -> GuestLifecyclePhase.RUNNING
                    else -> GuestLifecyclePhase.BOOTING
                }
                _state.value = _state.value.copy(
                    phase = nextPhase,
                    sessionId = latest?.id ?: _state.value.sessionId,
                    lastError = null,
                )
                publishNotification()
                if (latest?.ready == true) {
                    GuestDocumentsProvider.notifyRootsChanged(this)
                    maybeAutoEnableHttpsProxy()
                }
            }
        }
    }

    private fun attachToSession(current: GuestSession) {
        stopAllBridges()
        running = this
        guestSession = current
        microphoneActive = false
        _state.value = GuestServiceState(
            phase = if (current.ready) GuestLifecyclePhase.RUNNING else GuestLifecyclePhase.BOOTING,
            profile = _state.value.profile,
            sessionId = current.id,
        )
        startUnifiedForeground(current.title)
        startDeviceBridges()
        if (current.ready) {
            GuestDocumentsProvider.notifyRootsChanged(this)
            maybeAutoEnableHttpsProxy()
        }
    }

    private fun maybeAutoEnableHttpsProxy() {
        val currentSession = guestSession ?: return
        if (!currentSession.ready || !hasLocalNetworkPermission(this)) return
        synchronized(lock) {
            if (httpsProxy != null) return
        }
        executor.execute {
            if (running !== this || guestSession?.id != currentSession.id) return@execute
            if (!SsalCliBridge.waitForConnection(2_000L)) return@execute
            val profile = _state.value.profile
                ?: SsalCliBridge.queryStatus().getOrNull()?.runningProfile
                ?: return@execute
            val cfg = SsalCliBridge.queryProfileConfig(profile).getOrNull() ?: return@execute
            if (!cfg.adguardProxy) return@execute

            var started = false
            synchronized(lock) {
                if (running === this && guestSession?.id == currentSession.id && httpsProxy == null) {
                    try {
                        httpsProxy = GuestHttpsProxy()
                        started = true
                    } catch (e: IOException) {
                        Log.w(TAG, "Cannot auto-start Guest HTTPS proxy", e)
                    }
                }
            }
            if (started) {
                main.post {
                    if (running === this && guestSession?.id == currentSession.id) {
                        _state.value = _state.value.copy(profile = profile, proxyRunning = true)
                        publishNotification()
                    }
                }
            }
        }
    }

    private fun handleEnableProxy(requestedId: String?, startId: Int) {
        val current = guestSession ?: GuestSession.current(this)
        if (current?.ready != true || !current.canConnect(requestedId) || !hasLocalNetworkPermission(this)) {
            if (running !== this) stopStale(startId)
            return
        }
        if (running !== this) {
            attachToSession(current)
        }
        synchronized(lock) {
            if (httpsProxy == null) {
                try {
                    httpsProxy = GuestHttpsProxy()
                } catch (e: IOException) {
                    Log.w(TAG, "Cannot bind Guest HTTPS proxy", e)
                    android.widget.Toast.makeText(
                        this,
                        R.string.guest_proxy_failed,
                        android.widget.Toast.LENGTH_SHORT,
                    ).show()
                    return
                }
            }
        }
        _state.value = _state.value.copy(proxyRunning = true)
        publishNotification()
    }

    private fun handleDisableProxy(requestedId: String?, startId: Int) {
        if (running !== this) {
            stopStale(startId)
            return
        }
        if (requestedId != null && guestSession?.id != requestedId) return
        synchronized(lock) {
            httpsProxy?.close()
            httpsProxy = null
        }
        _state.value = _state.value.copy(proxyRunning = false)
        publishNotification()
    }

    private fun handleStopGuest() {
        if (_state.value.phase == GuestLifecyclePhase.STOPPING) return
        if (running !== this) {
            running = this
            startUnifiedForeground(R.string.guest_stopping)
        }
        _state.value = _state.value.copy(phase = GuestLifecyclePhase.STOPPING, lastError = null)
        publishNotification()

        executor.execute {
            val result = if (SsalCliBridge.waitForConnection(1_000L)) {
                SsalCliBridge.execute("stop")
            } else {
                CliResult(ok = false, code = -1, stdout = "", stderr = getString(R.string.guest_relay_disconnected))
            }
            main.post {
                val error = if (!result.ok && !result.summary.contains("no Guest session", ignoreCase = true)) {
                    result.summary
                } else {
                    null
                }
                GuestSession.save(this, null)
                teardownService(error)
            }
        }
    }

    private fun failAndStop(error: String) {
        if (notifications.areNotificationsEnabled()) {
            notifications.notify(
                GuestSessionNotifications.FAILURE_ID,
                GuestSessionNotifications.build(
                    this,
                    R.string.guest_failed,
                    contentText = error,
                    ongoing = false,
                ),
            )
        }
        teardownService(error)
    }

    private fun teardownService(lastError: String? = null) {
        if (running === this) running = null
        guestSession = null
        microphoneActive = false
        stopAllBridges()
        _state.value = GuestServiceState(
            phase = GuestLifecyclePhase.IDLE,
            lastError = lastError,
        )
        GuestDocumentsProvider.notifyRootsChanged(this)
        stopForeground(STOP_FOREGROUND_REMOVE)
        stopSelf()
    }

    private fun startUnifiedForeground(titleRes: Int) {
        val micType = if (canRecord()) ServiceInfo.FOREGROUND_SERVICE_TYPE_MICROPHONE else 0
        val camType = if (canUseCamera()) ServiceInfo.FOREGROUND_SERVICE_TYPE_CAMERA else 0
        val initial = buildNotification(titleRes)
        try {
            startForeground(
                GuestSessionNotifications.ID,
                initial,
                lifecycleType() or micType or camType,
            )
        } catch (e: SecurityException) {
            Log.w(TAG, "Cannot start full foreground service types", e)
            try {
                if (micType == 0) throw e
                startForeground(GuestSessionNotifications.ID, initial, lifecycleType() or micType)
            } catch (_: SecurityException) {
                startForeground(GuestSessionNotifications.ID, initial, lifecycleType())
            }
        }
    }

    private fun startDeviceBridges() {
        synchronized(lock) {
            if (canRecord() && microphoneBridge == null) {
                microphoneBridge = MicrophoneHostBridge(this) { active ->
                    main.post {
                        if (running === this && microphoneActive != active) {
                            microphoneActive = active
                            _state.value = _state.value.copy(microphoneActive = active)
                            publishNotification()
                        }
                    }
                }.also { it.start() }
            }
            if (canUseCamera() && cameraBridge == null) {
                System.loadLibrary("ssal_presenter")
                cameraBridge = CameraHostBridge(this).also { it.start() }
            }
            if (notificationBridge == null) {
                notificationBridge = NotificationHostBridge(this).also { it.start() }
            }
            if (appTaskBridge == null) {
                appTaskBridge = AppTaskHostBridge(this).also { it.start(guestSession?.id) }
            } else {
                appTaskBridge?.updateSessionId(guestSession?.id)
            }
        }
    }

    private fun stopAllBridges() = synchronized(lock) {
        microphoneBridge?.stop()
        microphoneBridge = null
        cameraBridge?.stop()
        cameraBridge = null
        notificationBridge?.stop()
        notificationBridge = null
        appTaskBridge?.stop()
        appTaskBridge = null
        httpsProxy?.close()
        httpsProxy = null
    }

    private fun lifecycleType() = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
        ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE
    } else {
        0
    }

    private fun canRecord() =
        checkSelfPermission(Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED

    private fun canUseCamera() =
        checkSelfPermission(Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED

    private fun publishNotification() {
        val currentState = _state.value
        val titleRes = when (currentState.phase) {
            GuestLifecyclePhase.STARTING -> R.string.guest_starting
            GuestLifecyclePhase.STOPPING -> R.string.guest_stopping
            GuestLifecyclePhase.RUNNING -> R.string.guest_running
            GuestLifecyclePhase.BOOTING -> R.string.guest_booting
            GuestLifecyclePhase.IDLE -> guestSession?.title ?: R.string.guest_booting
        }
        notifications.notify(GuestSessionNotifications.ID, buildNotification(titleRes))
    }

    private fun buildNotification(titleRes: Int) = GuestSessionNotifications.build(
        context = this,
        title = titleRes,
        microphoneActive = microphoneActive,
        proxyRunning = _state.value.proxyRunning,
        showStop = _state.value.phase != GuestLifecyclePhase.STOPPING,
    )

    override fun onTaskRemoved(rootIntent: Intent) {
        if (rootIntent.component?.className == AppTaskActivity::class.java.name) {
            rootIntent.data?.host?.let(AppTaskRegistry::closeWindow)
        }
        super.onTaskRemoved(rootIntent)
    }

    override fun onDestroy() {
        if (running === this) {
            running = null
            _state.value = GuestServiceState(phase = GuestLifecyclePhase.IDLE, lastError = _state.value.lastError)
        }
        stopAllBridges()
        executor.shutdownNow()
        super.onDestroy()
    }

    companion object {
        private const val TAG = "SsalSessionService"
        private const val ACTION_START_PROFILE = "alyac.android.ssalsurface.action.START_PROFILE"
        private const val ACTION_STOP_GUEST = "alyac.android.ssalsurface.action.STOP_GUEST"
        private const val ACTION_CONNECT_SESSION = "alyac.android.ssalsurface.action.CONNECT_SESSION"
        private const val ACTION_ENABLE_PROXY = "alyac.android.ssalsurface.action.ENABLE_PROXY"
        private const val ACTION_DISABLE_PROXY = "alyac.android.ssalsurface.action.DISABLE_PROXY"
        private const val EXTRA_PROFILE = "profile"
        private const val EXTRA_DEBUG = "debug"

        private var running: GuestSessionService? = null
        private val _state = MutableStateFlow(GuestServiceState())
        internal val state: StateFlow<GuestServiceState> = _state.asStateFlow()

        internal fun hasLocalNetworkPermission(context: Context) = Build.VERSION.SDK_INT < 37 ||
            context.checkSelfPermission(Manifest.permission.ACCESS_LOCAL_NETWORK) == PackageManager.PERMISSION_GRANTED

        internal fun startProfile(context: Context, profile: String, debug: Boolean = false) {
            val intent = Intent(context, GuestSessionService::class.java).apply {
                action = ACTION_START_PROFILE
                putExtra(EXTRA_PROFILE, profile)
                putExtra(EXTRA_DEBUG, debug)
            }
            context.startForegroundService(intent)
        }

        internal fun stopGuest(context: Context) {
            val intent = Intent(context, GuestSessionService::class.java).apply {
                action = ACTION_STOP_GUEST
            }
            context.startForegroundService(intent)
        }

        internal fun connectIntent(context: Context, sessionId: String) =
            Intent(context, GuestSessionService::class.java).apply {
                action = ACTION_CONNECT_SESSION
                data = Uri.fromParts("ssal-session", sessionId, null)
                putExtra(GuestSession.EXTRA_ID, sessionId)
            }

        internal fun enableProxyIntent(context: Context, sessionId: String) =
            Intent(context, GuestSessionService::class.java).apply {
                action = ACTION_ENABLE_PROXY
                data = Uri.fromParts("ssal-proxy", sessionId, null)
                putExtra(GuestSession.EXTRA_ID, sessionId)
            }

        internal fun disableProxyIntent(context: Context, sessionId: String) =
            Intent(context, GuestSessionService::class.java).apply {
                action = ACTION_DISABLE_PROXY
                data = Uri.fromParts("ssal-proxy", sessionId, null)
                putExtra(GuestSession.EXTRA_ID, sessionId)
            }

        internal fun proxyAction(context: Context, id: String, stop: Boolean = false): PendingIntent {
            if (!stop && !hasLocalNetworkPermission(context)) {
                val permission = Intent(context, GuestProxyPermissionActivity::class.java).apply {
                    data = Uri.fromParts("ssal-proxy", id, null)
                    addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                    putExtra(GuestSession.EXTRA_ID, id)
                }
                return PendingIntent.getActivity(context, 0, permission, PendingIntent.FLAG_IMMUTABLE)
            }
            val intent = if (stop) disableProxyIntent(context, id) else enableProxyIntent(context, id)
            return PendingIntent.getForegroundService(context, 0, intent, PendingIntent.FLAG_IMMUTABLE)
        }

        internal fun stopAction(context: Context): PendingIntent {
            val intent = Intent(context, GuestSessionService::class.java).apply {
                action = ACTION_STOP_GUEST
            }
            return PendingIntent.getForegroundService(context, 1, intent, PendingIntent.FLAG_IMMUTABLE)
        }

        internal fun disconnect(id: String) {
            val service = running ?: return
            if (service.guestSession?.id == id && _state.value.phase != GuestLifecyclePhase.STOPPING) {
                service.teardownService()
            }
        }

        internal fun updateSession(session: GuestSession): Boolean {
            val service = running ?: return false
            val currentState = _state.value
            if (currentState.phase == GuestLifecyclePhase.STOPPING) return true
            val matches = service.guestSession?.id == session.id ||
                currentState.phase == GuestLifecyclePhase.STARTING ||
                currentState.phase == GuestLifecyclePhase.BOOTING
            if (!matches) return false
            service.guestSession = session
            _state.value = currentState.copy(
                phase = if (session.ready) GuestLifecyclePhase.RUNNING else GuestLifecyclePhase.BOOTING,
                sessionId = session.id,
                lastError = null,
            )
            service.publishNotification()
            if (session.ready) {
                service.maybeAutoEnableHttpsProxy()
            }
            return true
        }
    }
}
