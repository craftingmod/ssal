package alyac.android.ssalsurface

import android.Manifest
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.content.pm.ServiceInfo
import android.net.Uri
import android.os.Build
import android.os.IBinder
import android.util.Log
import androidx.core.app.NotificationCompat
import java.io.IOException

class GuestHttpsProxyService : Service() {
    private var sessionId: String? = null
    private var proxy: GuestHttpsProxy? = null

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        val id = intent?.getStringExtra(GuestSession.EXTRA_ID)
        if (intent?.action == STOP) {
            if (id == sessionId) stopProxy()
            if (sessionId == null) stopSelf(startId)
            return START_NOT_STICKY
        }

        val current = GuestSession.current(this)
        if (current?.ready != true || !current.canConnect(id) || !hasLocalNetworkPermission(this)) {
            if (sessionId == null) {
                startProxyForeground(notification(R.string.guest_ended))
                stopProxy()
            }
            return START_NOT_STICKY
        }
        if (sessionId == current.id) return START_NOT_STICKY

        proxy?.close()
        val active = notification(R.string.guest_proxy_running)
            .setContentText(getString(R.string.guest_proxy_address, GuestHttpsProxy.ENDPOINT))
            .setOngoing(true)
            .addAction(0, getString(R.string.guest_proxy_disable), action(this, current.id, stop = true))
        startProxyForeground(active)
        try {
            proxy = GuestHttpsProxy()
            sessionId = current.id
            running = this
        } catch (e: IOException) {
            Log.w(TAG, "Cannot bind Guest HTTPS proxy", e)
            android.widget.Toast.makeText(this, R.string.guest_proxy_failed, android.widget.Toast.LENGTH_SHORT).show()
            stopProxy()
        }
        return START_NOT_STICKY
    }

    private fun notification(title: Int) =
        NotificationCompat.Builder(this, GuestSessionNotifications.channel(this))
            .setSmallIcon(R.mipmap.ic_launcher)
            .setContentTitle(getString(title))
            .setOnlyAlertOnce(true)

    private fun startProxyForeground(notification: NotificationCompat.Builder) {
        val type = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
            ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE
        } else {
            0
        }
        startForeground(NOTIFICATION_ID, notification.build(), type)
    }

    private fun stopProxy() {
        closeProxy()
        stopForeground(STOP_FOREGROUND_REMOVE)
        stopSelf()
    }

    private fun closeProxy() {
        if (running === this) running = null
        sessionId = null
        proxy?.close()
        proxy = null
    }

    override fun onDestroy() {
        closeProxy()
        super.onDestroy()
    }

    companion object {
        private const val TAG = "SsalHttpsProxy"
        private const val STOP = "stop"
        private const val NOTIFICATION_ID = 1004
        private var running: GuestHttpsProxyService? = null

        internal fun hasLocalNetworkPermission(context: Context) = Build.VERSION.SDK_INT < 37 ||
            context.checkSelfPermission(Manifest.permission.ACCESS_LOCAL_NETWORK) == PackageManager.PERMISSION_GRANTED

        internal fun action(context: Context, id: String, stop: Boolean = false): PendingIntent {
            if (!stop && !hasLocalNetworkPermission(context)) {
                val permission = Intent(context, GuestProxyPermissionActivity::class.java).apply {
                    data = Uri.fromParts("ssal-proxy", id, null)
                    addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                    putExtra(GuestSession.EXTRA_ID, id)
                }
                return PendingIntent.getActivity(context, 0, permission, PendingIntent.FLAG_IMMUTABLE)
            }
            val intent = startIntent(context, id).apply {
                if (stop) action = STOP
            }
            return if (stop) PendingIntent.getService(context, 0, intent, PendingIntent.FLAG_IMMUTABLE)
            else PendingIntent.getForegroundService(context, 0, intent, PendingIntent.FLAG_IMMUTABLE)
        }

        internal fun startIntent(context: Context, id: String) =
            Intent(context, GuestHttpsProxyService::class.java).apply {
                action = "start"
                data = Uri.fromParts("ssal-proxy", id, null)
                putExtra(GuestSession.EXTRA_ID, id)
            }

        internal fun disconnect(id: String) {
            running?.takeIf { it.sessionId == id }?.stopProxy()
        }
    }
}
