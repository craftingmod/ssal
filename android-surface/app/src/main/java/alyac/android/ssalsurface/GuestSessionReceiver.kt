package alyac.android.ssalsurface

import android.app.Activity
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import androidx.core.app.NotificationCompat

internal enum class GuestSessionEvent { START, READY, STOP, FAILED }

internal data class GuestSession(val id: String, val ready: Boolean = false) {
    val title get() = if (ready) R.string.guest_running else R.string.guest_booting

    fun canConnect(requestedId: String?) = id == requestedId

    companion object {
        const val EXTRA_ID = "session"
        private const val READY = "ready"

        private fun preferences(context: Context) =
            context.getSharedPreferences("guest_session", Context.MODE_PRIVATE)

        fun current(context: Context): GuestSession? {
            val prefs = preferences(context)
            return prefs.getString(EXTRA_ID, null)?.let { GuestSession(it, prefs.getBoolean(READY, false)) }
        }

        fun save(context: Context, session: GuestSession?) {
            preferences(context).edit()
                .putString(EXTRA_ID, session?.id)
                .putBoolean(READY, session?.ready == true)
                .apply()
        }

        fun after(current: GuestSession?, event: GuestSessionEvent, id: String): GuestSession? {
            if (event == GuestSessionEvent.START) return current?.takeIf { it.id == id } ?: GuestSession(id)
            if (current?.id != id) return current
            return if (event == GuestSessionEvent.READY) current.copy(ready = true) else null
        }
    }
}

internal object GuestSessionNotifications {
    const val ID = 1001
    const val FAILURE_ID = 1002
    const val STALE_ID = 1003
    private const val CHANNEL = "ssal_guest_session"

    fun channel(context: Context): String {
        context.getSystemService(NotificationManager::class.java).createNotificationChannel(NotificationChannel(
            CHANNEL, context.getString(R.string.guest_session_channel), NotificationManager.IMPORTANCE_LOW,
        ))
        return CHANNEL
    }

    private fun connectAction(context: Context, session: GuestSession, flags: Int): PendingIntent? {
        val connect = GuestSessionService.connectIntent(context, session.id)
        return PendingIntent.getForegroundService(context, 0, connect, PendingIntent.FLAG_IMMUTABLE or flags)
    }

    fun cancelConnect(context: Context, session: GuestSession) {
        connectAction(context, session, PendingIntent.FLAG_NO_CREATE)?.cancel()
    }

    fun build(
        context: Context,
        title: Int,
        microphoneActive: Boolean = false,
        connect: GuestSession? = null,
        ongoing: Boolean = connect == null,
        proxy: GuestSession? = connect,
        proxyRunning: Boolean = false,
        showStop: Boolean = false,
        contentText: String? = null,
    ): Notification {
        val open = Intent(context, SurfaceActivity::class.java).apply {
            flags = Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_SINGLE_TOP
        }
        val statusParts = buildList {
            if (!contentText.isNullOrBlank()) add(contentText)
            if (microphoneActive) add(context.getString(R.string.guest_microphone_active))
            if (proxyRunning) add(context.getString(R.string.guest_proxy_address, GuestHttpsProxy.ENDPOINT))
        }
        val notification = NotificationCompat.Builder(context, channel(context))
            .setSmallIcon(R.mipmap.ic_launcher)
            .setContentTitle(context.getString(title))
            .setContentText(statusParts.takeIf { it.isNotEmpty() }?.joinToString(" • "))
            .setContentIntent(PendingIntent.getActivity(context, 0, open, PendingIntent.FLAG_IMMUTABLE))
            .setOnlyAlertOnce(true)
            .setOngoing(ongoing)
            .setAutoCancel(!ongoing && connect == null)
        if (connect != null) {
            notification.addAction(0, context.getString(R.string.guest_connect), connectAction(context, connect, 0))
        }
        if (proxy?.ready == true) {
            val label = if (proxyRunning) R.string.guest_proxy_disable else R.string.guest_proxy_enable
            notification.addAction(0, context.getString(label),
                GuestSessionService.proxyAction(context, proxy.id, stop = proxyRunning))
        }
        if (showStop) {
            notification.addAction(0, context.getString(R.string.guest_stop), GuestSessionService.stopAction(context))
        }
        return notification.build()
    }
}

class GuestSessionReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        if (!isOrderedBroadcast) return
        val id = intent.getStringExtra(GuestSession.EXTRA_ID)?.takeIf { it.isNotEmpty() } ?: return
        val event = GuestSessionEvent.entries.firstOrNull {
            intent.action == "alyac.android.ssalsurface.GUEST_SESSION_${it.name}"
        } ?: return
        val current = GuestSession.current(context)
        val next = GuestSession.after(current, event, id)
        if (next != current) {
            GuestSession.save(context, next)
            val manager = context.getSystemService(NotificationManager::class.java)
            if (current != null && current.id != next?.id) {
                GuestSessionNotifications.cancelConnect(context, current)
                GuestSessionService.disconnect(current.id)
                manager.cancel(GuestSessionNotifications.ID)
            }
            if (next != null) {
                manager.cancel(GuestSessionNotifications.FAILURE_ID)
                if (!GuestSessionService.updateSession(next) && manager.areNotificationsEnabled()) {
                    manager.notify(GuestSessionNotifications.ID, GuestSessionNotifications.build(context, next.title, connect = next, showStop = true))
                }
            } else if (event == GuestSessionEvent.FAILED && manager.areNotificationsEnabled()) {
                GuestSessionService.disconnect(id)
                manager.notify(GuestSessionNotifications.FAILURE_ID, GuestSessionNotifications.build(context, R.string.guest_failed, ongoing = false))
            }
        }
        resultCode = Activity.RESULT_OK
    }
}
