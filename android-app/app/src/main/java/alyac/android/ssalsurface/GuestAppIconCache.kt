package alyac.android.ssalsurface

import android.content.Context
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Matrix
import android.graphics.Paint
import android.graphics.Path
import android.graphics.PorterDuff
import android.graphics.PorterDuffXfermode
import android.graphics.Rect
import android.graphics.RectF
import android.graphics.drawable.AdaptiveIconDrawable
import android.graphics.drawable.ColorDrawable
import android.util.LruCache
import java.io.File
import java.security.MessageDigest

internal object GuestAppIconCache {
    private const val DIR_NAME = "guest-icons"
    private const val RENDER_SIZE_PX = 192
    private const val FALLBACK_CORNER_RATIO = 0.22f

    private val memoryCache = object : LruCache<String, Bitmap>(16 * 1024 * 1024) {
        override fun sizeOf(key: String, value: Bitmap): Int = value.allocationByteCount
    }

    private fun iconDir(context: Context): File =
        File(context.applicationContext.cacheDir, DIR_NAME).apply { mkdirs() }

    private fun baseKey(packageName: String, className: String, userId: Int, versionCode: Long): String {
        val safePkg = packageName.replace(Regex("[^A-Za-z0-9._-]"), "_")
        val digest = MessageDigest.getInstance("SHA-256")
            .digest("$userId:$packageName/$className".toByteArray(Charsets.UTF_8))
        val hash = digest.take(6).joinToString("") { "%02x".format(it) }
        return "${safePkg}_${hash}_$versionCode"
    }

    private fun adaptiveFile(dir: File, key: String): File = File(dir, "${key}_a.webp")
    private fun legacyFile(dir: File, key: String): File = File(dir, "${key}_l.webp")

    fun hasIcon(context: Context, app: GuestAppInfo): Boolean {
        val dir = iconDir(context)
        val key = baseKey(app.packageName, app.className, app.userId, app.versionCode)
        val a = adaptiveFile(dir, key)
        if (a.isFile && a.length() > 0L) return true
        val l = legacyFile(dir, key)
        return l.isFile && l.length() > 0L
    }

    fun saveIcon(
        context: Context,
        packageName: String,
        className: String,
        userId: Int,
        versionCode: Long,
        adaptive: Boolean,
        webpBytes: ByteArray,
    ) {
        if (webpBytes.isEmpty()) return
        val dir = iconDir(context)
        val key = baseKey(packageName, className, userId, versionCode)
        val target = if (adaptive) adaptiveFile(dir, key) else legacyFile(dir, key)
        val stale = if (adaptive) legacyFile(dir, key) else adaptiveFile(dir, key)
        val tmp = File(dir, "${target.name}.tmp")
        runCatching {
            tmp.writeBytes(webpBytes)
            if (!tmp.renameTo(target)) {
                target.writeBytes(webpBytes)
                tmp.delete()
            }
            if (stale.exists()) stale.delete()
        }.onFailure {
            tmp.delete()
        }
        memoryCache.remove(key)
    }

    fun getBitmap(context: Context, app: GuestAppInfo): Bitmap? =
        getBitmap(context, app.packageName, app.className, app.userId, app.versionCode)

    fun getBitmap(
        context: Context,
        packageName: String,
        className: String,
        userId: Int,
        versionCode: Long,
    ): Bitmap? {
        if (packageName.isEmpty() || className.isEmpty()) return null
        val key = baseKey(packageName, className, userId, versionCode)
        memoryCache.get(key)?.takeIf { !it.isRecycled }?.let { return it }

        val dir = iconDir(context)
        val adaptive = adaptiveFile(dir, key)
        val legacy = legacyFile(dir, key)
        val (file, isAdaptive) = when {
            adaptive.isFile && adaptive.length() > 0L -> adaptive to true
            legacy.isFile && legacy.length() > 0L -> legacy to false
            else -> return null
        }

        val raw = BitmapFactory.decodeFile(file.absolutePath) ?: return null
        val result = if (isAdaptive) {
            maskAdaptiveBitmap(raw, RENDER_SIZE_PX).also {
                if (it !== raw) raw.recycle()
            }
        } else {
            raw
        }
        memoryCache.put(key, result)
        return result
    }

    private fun maskAdaptiveBitmap(raw: Bitmap, size: Int): Bitmap {
        val mask = createHostMaskPath(size)
        val out = Bitmap.createBitmap(size, size, Bitmap.Config.ARGB_8888)
        val canvas = Canvas(out)
        val paint = Paint(Paint.ANTI_ALIAS_FLAG or Paint.FILTER_BITMAP_FLAG)
        canvas.drawPath(mask, paint)
        paint.xfermode = PorterDuffXfermode(PorterDuff.Mode.SRC_IN)
        canvas.drawBitmap(raw, null, Rect(0, 0, size, size), paint)
        return out
    }

    private fun createHostMaskPath(size: Int): Path {
        val dummy = AdaptiveIconDrawable(ColorDrawable(Color.BLACK), null)
        dummy.setBounds(0, 0, size, size)
        val mask = Path(dummy.iconMask)
        val bounds = RectF()
        mask.computeBounds(bounds, true)
        if (!bounds.isEmpty && (bounds.width() < size * 0.5f || bounds.height() < size * 0.5f)) {
            val matrix = Matrix()
            matrix.setScale(size / 100f, size / 100f)
            mask.transform(matrix)
            mask.computeBounds(bounds, true)
        }
        if (bounds.isEmpty) {
            val radius = size * FALLBACK_CORNER_RATIO
            mask.addRoundRect(
                0f,
                0f,
                size.toFloat(),
                size.toFloat(),
                radius,
                radius,
                Path.Direction.CW,
            )
        }
        return mask
    }
}
