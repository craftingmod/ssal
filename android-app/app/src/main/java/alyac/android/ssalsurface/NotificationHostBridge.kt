package alyac.android.ssalsurface

import android.Manifest
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.net.LocalServerSocket
import android.net.LocalSocket
import android.net.LocalSocketAddress
import android.os.Build
import android.system.Os
import android.system.OsConstants
import android.util.Base64
import android.util.Log
import android.util.LruCache
import androidx.core.app.NotificationCompat
import androidx.core.graphics.drawable.IconCompat
import org.json.JSONException
import org.json.JSONObject
import java.io.BufferedReader
import java.io.File
import java.io.IOException
import java.io.InputStreamReader
import java.nio.charset.StandardCharsets
import java.util.concurrent.ConcurrentHashMap

internal object GuestNotificationPreferences {
    private const val PREFS_NAME = "app_settings"
    private const val KEY_FORWARD_NOTIFICATIONS = "forward_guest_notifications"

    fun isEnabled(context: Context): Boolean =
        context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
            .getBoolean(KEY_FORWARD_NOTIFICATIONS, true)

    fun setEnabled(context: Context, enabled: Boolean) {
        context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
            .edit()
            .putBoolean(KEY_FORWARD_NOTIFICATIONS, enabled)
            .apply()
    }
}

internal sealed interface GuestNotificationEvent {
    data class Icon(
        val hash: String,
        val data: String,
    ) : GuestNotificationEvent

    data class Post(
        val key: String,
        val packageName: String,
        val appName: String,
        val title: String,
        val text: String,
        val subText: String,
        val postTime: Long,
        val smallIconHash: String = "",
        val largeIconHash: String = "",
    ) : GuestNotificationEvent

    data class Remove(
        val key: String,
    ) : GuestNotificationEvent
}

internal fun parseGuestNotificationEvent(line: String): GuestNotificationEvent? {
    if (line.isBlank()) return null
    val obj = try {
        JSONObject(line)
    } catch (_: JSONException) {
        return null
    }
    val type = obj.optString("type").trim()
    if (type == "icon") {
        val hash = obj.optString("hash").trim()
        val data = obj.optString("data").trim()
        if (hash.isEmpty() || data.isEmpty()) return null
        return GuestNotificationEvent.Icon(hash = hash, data = data)
    }
    val key = obj.optString("key").trim()
    if (key.isEmpty()) return null
    return when (type) {
        "post" -> {
            val title = obj.optString("title").trim()
            val text = obj.optString("text").trim()
            if (title.isEmpty() && text.isEmpty()) return null
            GuestNotificationEvent.Post(
                key = key,
                packageName = obj.optString("package").trim(),
                appName = obj.optString("appName").trim(),
                title = title,
                text = text,
                subText = obj.optString("subText").trim(),
                postTime = obj.optLong("postTime", 0L),
                smallIconHash = obj.optString("smallIconHash").trim(),
                largeIconHash = obj.optString("largeIconHash").trim(),
            )
        }
        "remove" -> GuestNotificationEvent.Remove(key = key)
        else -> null
    }
}

internal class NotificationHostBridge(private val context: Context) {
    private val lock = Any()
    private val path by lazy { File(context.cacheDir, "ssal-notification.sock") }
    private val notifications by lazy { context.getSystemService(NotificationManager::class.java) }
    private val activeTags = ConcurrentHashMap.newKeySet<String>()
    private val iconCache = LruCache<String, Bitmap>(MAX_ICON_CACHE)
    private var session: LocalSocket? = null
    private var client: LocalSocket? = null

    private fun postBootComplete() = postNotification(
        GuestNotificationEvent.Post(
            key = BOOT_COMPLETE_KEY,
            packageName = "",
            appName = "",
            title = context.getString(R.string.guest_boot_complete_title),
            text = context.getString(R.string.guest_boot_complete_text),
            subText = "",
            postTime = System.currentTimeMillis(),
        ),
    )

    fun start() {
        val socket = LocalSocket()
        val listener = try {
            path.delete()
            socket.bind(LocalSocketAddress(path.absolutePath, LocalSocketAddress.Namespace.FILESYSTEM))
            Os.chmod(path.absolutePath, 0x180)
            LocalServerSocket(socket.fileDescriptor)
        } catch (e: Exception) {
            Log.w(TAG, "Cannot open notification forwarding socket", e)
            runCatching { socket.close() }
            path.delete()
            return
        }
        synchronized(lock) { session = socket }
        Thread({ serve(socket, listener) }, "SsalNotifForward").start()
    }

    fun stop() {
        synchronized(lock) {
            client?.let { runCatching { it.shutdownInput(); it.shutdownOutput() } }
            client = null
            session?.let {
                runCatching { Os.shutdown(it.fileDescriptor, OsConstants.SHUT_RDWR) }
                runCatching { it.close() }
                path.delete()
            }
            session = null
        }
        clearActiveNotifications()
        synchronized(iconCache) {
            iconCache.evictAll()
        }
    }

    fun clearActiveNotifications() {
        val snapshot = activeTags.toList()
        activeTags.clear()
        for (tag in snapshot) {
            notifications.cancel(tag, FORWARDED_NOTIFICATION_ID)
        }
    }

    private fun canPostNotifications(): Boolean {
        if (!GuestNotificationPreferences.isEnabled(context)) return false
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU &&
            context.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED
        ) {
            return false
        }
        return notifications.areNotificationsEnabled()
    }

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
                    readEvents(socket, peer)
                } catch (_: IOException) {
                    // Closing either end ends the notification stream.
                } finally {
                    synchronized(lock) { if (client === peer) client = null }
                }
            }
        }
    }

    private fun readEvents(socket: LocalSocket, peer: LocalSocket) {
        val reader = BufferedReader(InputStreamReader(peer.inputStream, StandardCharsets.UTF_8))
        while (synchronized(lock) { session === socket }) {
            val line = reader.readLine() ?: break
            val event = parseGuestNotificationEvent(line) ?: continue
            Log.d(TAG, "Guest notification event received")
            when (event) {
                is GuestNotificationEvent.Icon -> cacheIcon(event)
                is GuestNotificationEvent.Post -> postNotification(event)
                is GuestNotificationEvent.Remove -> removeNotification(event.key)
            }
        }
    }

    private fun cacheIcon(event: GuestNotificationEvent.Icon) {
        val bytes = try {
            Base64.decode(event.data, Base64.DEFAULT)
        } catch (_: IllegalArgumentException) {
            return
        }
        if (bytes.isEmpty()) return
        val bitmap = BitmapFactory.decodeByteArray(bytes, 0, bytes.size) ?: return
        synchronized(iconCache) {
            iconCache.put(event.hash, bitmap)
        }
    }

    private fun ensureChannel(): String {
        notifications.createNotificationChannel(
            NotificationChannel(
                CHANNEL_ID,
                context.getString(R.string.guest_forwarded_channel),
                NotificationManager.IMPORTANCE_DEFAULT,
            ),
        )
        return CHANNEL_ID
    }

    private fun postNotification(event: GuestNotificationEvent.Post) {
        if (!canPostNotifications()) {
            Log.w(TAG, "Guest notification blocked by Host settings or permission")
            return
        }
        val openGuest = Intent(context, SurfaceActivity::class.java).apply {
            flags = Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_SINGLE_TOP
        }
        val contentTitle = event.title.ifBlank {
            event.appName.ifBlank { event.packageName }
        }
        val sourceLabel = event.appName.ifBlank { event.packageName }
        val subTextParts = buildList {
            if (sourceLabel.isNotBlank() && sourceLabel != contentTitle) add(sourceLabel)
            if (event.subText.isNotBlank()) add(event.subText)
        }
        val smallBitmap = event.smallIconHash.takeIf { it.isNotEmpty() }?.let { hash ->
            synchronized(iconCache) { iconCache.get(hash) }
        }
        val largeBitmap = event.largeIconHash.takeIf { it.isNotEmpty() }?.let { hash ->
            synchronized(iconCache) { iconCache.get(hash) }
        }
        val builder = NotificationCompat.Builder(context, ensureChannel())
            .setGroup(GROUP_KEY)
            .apply {
                if (smallBitmap != null) {
                    setSmallIcon(IconCompat.createWithBitmap(smallBitmap))
                } else {
                    setSmallIcon(R.drawable.ssal_mono)
                }
            }
            .setCategory(NotificationCompat.CATEGORY_STATUS)
            .setContentTitle(contentTitle)
            .setContentIntent(
                PendingIntent.getActivity(
                    context,
                    0,
                    openGuest,
                    PendingIntent.FLAG_IMMUTABLE,
                ),
            )
            .setAutoCancel(true)
            .setOnlyAlertOnce(true)
        if (largeBitmap != null) {
            builder.setLargeIcon(largeBitmap)
        }
        if (event.text.isNotBlank()) {
            builder.setContentText(event.text)
            builder.setStyle(NotificationCompat.BigTextStyle().bigText(event.text))
        }
        if (subTextParts.isNotEmpty()) {
            builder.setSubText(subTextParts.joinToString(" • "))
        }
        if (event.postTime > 0L) {
            builder.setWhen(event.postTime)
            builder.setShowWhen(true)
        }
        notifications.notify(event.key, FORWARDED_NOTIFICATION_ID, builder.build())
        activeTags.add(event.key)
    }

    private fun removeNotification(key: String) {
        activeTags.remove(key)
        notifications.cancel(key, FORWARDED_NOTIFICATION_ID)
    }

    companion object {
        private const val TAG = "SsalNotifBridge"
        private const val CHANNEL_ID = "ssal_guest_forwarded"
        private const val GROUP_KEY = "ssal_guest_forwarded"
        private const val FORWARDED_NOTIFICATION_ID = 2001
        private const val BOOT_COMPLETE_KEY = "ssal-guest-boot-complete"
        private const val MAX_ICON_CACHE = 64

        fun postBootComplete(context: Context) {
            NotificationHostBridge(context).postBootComplete()
        }
    }
}
