package alyac.android.ssalguest

import android.companion.AssociationInfo
import android.companion.AssociationRequest
import android.companion.CompanionDeviceManager
import android.content.ContentProvider
import android.content.ContentValues
import android.content.Context
import android.database.Cursor
import android.hardware.display.VirtualDisplay
import android.hardware.display.VirtualDisplayConfig
import android.net.Uri
import android.os.Binder
import android.os.Build
import android.os.Bundle
import android.os.IBinder
import android.util.Log
import android.view.Surface
import java.lang.reflect.InvocationTargetException
import java.util.concurrent.Executor

internal fun Context.streamingAssociation(): AssociationInfo? =
    getSystemService(CompanionDeviceManager::class.java)?.myAssociations?.firstOrNull {
        it.deviceProfile == AssociationRequest.DEVICE_PROFILE_APP_STREAMING
    }

class DisplayProvider : ContentProvider() {
    private data class Window(val display: VirtualDisplay, val token: IBinder,
                              val death: IBinder.DeathRecipient)
    private val windows = mutableMapOf<String, Window>()
    private var virtualDevice: Any? = null
    private var associationId = -1
    private var deviceAlwaysUnlocked = false
    override fun onCreate() = true

    override fun call(method: String, arg: String?, extras: Bundle?): Bundle {
        check(Binder.getCallingUid() == 1000) { "SSAL display calls require the Guest system UID" }
        val id = requireNotNull(arg)
        val identity = Binder.clearCallingIdentity()
        try {
            synchronized(windows) {
                return when (method) {
                    "create" -> create(id, requireNotNull(extras))
                    "resize" -> {
                        val display = checkNotNull(windows[id]).display
                        val request = requireNotNull(extras)
                        display.resize(request.getInt("width"), request.getInt("height"), request.getInt("dpi"))
                        display.surface = requireNotNull(request.getParcelable("surface", Surface::class.java))
                        Bundle.EMPTY
                    }
                    "release" -> { release(id); Bundle.EMPTY }
                    else -> throw IllegalArgumentException("Unknown display operation")
                }
            }
        } finally {
            Binder.restoreCallingIdentity(identity)
        }
    }

    private fun create(id: String, request: Bundle): Bundle {
        if (Build.VERSION.SDK_INT < 34) return Bundle.EMPTY
        val app = checkNotNull(context)
        val association = app.streamingAssociation()
        if (association == null) return Bundle().apply { putBoolean("needsApproval", true) }

        try {
            val alwaysUnlocked = request.getBoolean("alwaysUnlocked")
            if (virtualDevice == null || associationId != association.id || deviceAlwaysUnlocked != alwaysUnlocked) {
                check(windows.isEmpty()) { "Close existing displays before changing device policy" }
                virtualDevice?.let { it.javaClass.getMethod("close").invoke(it) }
                virtualDevice = null
                val builderClass = Class.forName("android.companion.virtual.VirtualDeviceParams\$Builder")
                val builder = builderClass.getConstructor().newInstance()
                builderClass.getMethod("setName", String::class.java).invoke(builder, "SSAL Guest")
                if (alwaysUnlocked) {
                    builderClass.getMethod("setLockState", Int::class.javaPrimitiveType).invoke(builder, 1)
                }
                val manager = checkNotNull(app.getSystemService("virtualdevice"))
                val paramsClass = Class.forName("android.companion.virtual.VirtualDeviceParams")
                virtualDevice = manager.javaClass
                    .getMethod("createVirtualDevice", Int::class.javaPrimitiveType, paramsClass)
                    .invoke(manager, association.id, builderClass.getMethod("build").invoke(builder))
                associationId = association.id
                deviceAlwaysUnlocked = alwaysUnlocked
            }
            check(!windows.containsKey(id)) { "Display already exists" }
            val device = checkNotNull(virtualDevice)
            val config = VirtualDisplayConfig.Builder(
                "ssal-app-$id", request.getInt("width"), request.getInt("height"), request.getInt("dpi")
            ).setSurface(requireNotNull(request.getParcelable("surface", Surface::class.java)))
                .setFlags(request.getInt("flags")).build()
            val display = device.javaClass.getMethod(
                "createVirtualDisplay", VirtualDisplayConfig::class.java, Executor::class.java,
                VirtualDisplay.Callback::class.java
            ).invoke(device, config, null, null) as? VirtualDisplay ?: return Bundle.EMPTY
            val token = requireNotNull(request.getBinder("agent"))
            val death = IBinder.DeathRecipient { synchronized(windows) { release(id) } }
            try {
                token.linkToDeath(death, 0)
                windows[id] = Window(display, token, death)
            } catch (error: Exception) {
                display.release()
                throw error
            }
            return Bundle().apply { putInt("displayId", display.display.displayId) }
        } catch (error: Exception) {
            Log.e("SsalGuest", "VDM display creation failed",
                (error as? InvocationTargetException)?.cause ?: error)
            return Bundle.EMPTY
        }
    }

    private fun release(id: String) {
        val window = windows.remove(id) ?: return
        window.token.unlinkToDeath(window.death, 0)
        window.display.release()
    }

    override fun getType(uri: Uri): String? = null
    override fun query(uri: Uri, projection: Array<out String>?, selection: String?,
                       selectionArgs: Array<out String>?, sortOrder: String?): Cursor? = null
    override fun insert(uri: Uri, values: ContentValues?): Uri? = null
    override fun delete(uri: Uri, selection: String?, selectionArgs: Array<out String>?) = 0
    override fun update(uri: Uri, values: ContentValues?, selection: String?,
                        selectionArgs: Array<out String>?) = 0
}
