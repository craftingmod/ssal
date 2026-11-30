package alyac.android.ssalsurface

import android.content.Context
import android.net.LocalServerSocket
import android.net.LocalSocket
import android.net.LocalSocketAddress
import android.system.Os
import android.util.Log
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import org.json.JSONArray
import org.json.JSONObject
import java.io.BufferedReader
import java.io.File
import java.io.FileDescriptor
import java.io.IOException
import java.io.InputStreamReader
import java.nio.charset.StandardCharsets
import java.util.UUID
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit

internal data class CliResult(
    val ok: Boolean,
    val code: Int,
    val stdout: String,
    val stderr: String,
) {
    val summary: String
        get() = listOf(stderr.trim(), stdout.trim()).firstOrNull { it.isNotEmpty() } ?: "exit=$code"
}

internal data class SsalImageInfo(
    val name: String,
    val path: String,
    val androidVersion: String? = null,
    val sha256: String? = null,
)

internal data class SsalLastJob(
    val id: String,
    val operation: String,
    val imageName: String?,
    val status: String,
    val message: String?,
)

internal data class SsalStatus(
    val runningProfile: String? = null,
    val images: List<SsalImageInfo> = emptyList(),
    val profiles: List<String> = emptyList(),
    val lastJob: SsalLastJob? = null,
)

internal data class ProfileConfig(
    val microg: Boolean = false,
    val adguardCa: Boolean = false,
    val adguardProxy: Boolean = false,
    val camera: Boolean = true,
    val mic: Boolean = true,
)

internal object SsalCliBridge {
    private const val TAG = "SsalCliBridge"
    private const val SOCKET_NAME = "ssal-cli.sock"

    private val lock = Any()
    private var serverSocket: LocalSocket? = null
    private var activeConnection: Connection? = null

    private val _connected = MutableStateFlow(false)
    val connected: StateFlow<Boolean> = _connected.asStateFlow()

    fun ensureStarted(context: Context) {
        synchronized(lock) {
            if (serverSocket != null) return
            val path = File(context.cacheDir, SOCKET_NAME)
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
            Thread({ acceptLoop(socket, listener) }, "SsalCliBridgeAccept").start()
        }
    }

    fun waitForConnection(timeoutMs: Long = 3_000L): Boolean {
        if (_connected.value) return true
        val deadline = System.nanoTime() + TimeUnit.MILLISECONDS.toNanos(timeoutMs)
        while (System.nanoTime() < deadline) {
            if (_connected.value) return true
            try {
                Thread.sleep(100)
            } catch (_: InterruptedException) {
                Thread.currentThread().interrupt()
                return _connected.value
            }
        }
        return _connected.value
    }

    fun execute(vararg args: String, timeoutMs: Long = 35_000L): CliResult =
        executeInternal(args.toList(), fd = null, timeoutMs = timeoutMs)

    fun executeWithFd(vararg args: String, fd: FileDescriptor, timeoutMs: Long = 35_000L): CliResult =
        executeInternal(args.toList(), fd = fd, timeoutMs = timeoutMs)

    private fun executeInternal(
        args: List<String>,
        fd: FileDescriptor?,
        timeoutMs: Long,
    ): CliResult {
        if (args.isEmpty()) {
            return CliResult(ok = false, code = 2, stdout = "", stderr = "no CLI arguments")
        }
        val conn = synchronized(lock) { activeConnection }
            ?: return CliResult(
                ok = false,
                code = -1,
                stdout = "",
                stderr = "ssal-relayd not connected",
            )
        return conn.execute(args, fd, timeoutMs)
    }

    fun queryStatus(): Result<SsalStatus> {
        val result = execute("status", timeoutMs = 10_000L)
        if (!result.ok) {
            return Result.failure(IllegalStateException(result.summary))
        }
        return Result.success(parseStatus(result.stdout))
    }

    fun queryVersion(): String? {
        val result = execute("--version", timeoutMs = 5_000L)
        if (!result.ok) return null
        return result.stdout.trim().takeIf { it.isNotEmpty() }
    }

    fun addImageFd(imageName: String, fd: FileDescriptor): CliResult =
        executeWithFd("image", "add-fd", imageName, fd = fd, timeoutMs = 20_000L)

    fun removeImage(imageName: String): CliResult =
        execute("image", "remove", imageName, timeoutMs = 30_000L)

    fun createProfile(imageName: String, profileName: String?): CliResult {
        val trimmedProfile = profileName?.trim().orEmpty()
        return if (trimmedProfile.isNotEmpty()) {
            execute("profile", "create", imageName, trimmedProfile, timeoutMs = 20_000L)
        } else {
            execute("profile", "create", imageName, timeoutMs = 20_000L)
        }
    }

    fun prepareProfile(profileName: String): CliResult =
        execute("prepare", profileName, timeoutMs = 120_000L)

    fun removeProfile(profileName: String): CliResult =
        execute("profile", "remove", profileName, timeoutMs = 30_000L)

    fun queryProfileConfig(profileName: String): Result<ProfileConfig> {
        val result = execute("config", profileName, timeoutMs = 10_000L)
        if (!result.ok) {
            return Result.failure(IllegalStateException(result.summary))
        }
        return runCatching {
            val json = JSONObject(result.stdout.trim())
            ProfileConfig(
                microg = json.optBoolean("microg", false),
                adguardCa = json.optBoolean("adguard_ca", false),
                adguardProxy = json.optBoolean("adguard_proxy", false),
                camera = json.optBoolean("camera", true),
                mic = json.optBoolean("mic", true),
            )
        }
    }

    fun setProfileConfig(profileName: String, key: String, value: Boolean): CliResult =
        execute("config", profileName, key, if (value) "true" else "false", timeoutMs = 10_000L)

    fun doctor(profileName: String? = null): CliResult =
        if (profileName.isNullOrBlank()) {
            execute("doctor", timeoutMs = 15_000L)
        } else {
            execute("doctor", profileName, timeoutMs = 15_000L)
        }

    fun logs(): CliResult = execute("logs", timeoutMs = 15_000L)

    fun logcatDump(): CliResult = execute("logcat", "-d", timeoutMs = 15_000L)

    private fun JSONObject.optNonBlankString(key: String): String? =
        if (isNull(key)) null else optString(key, "").takeIf { it.isNotBlank() }

    fun parseStatus(output: String): SsalStatus {
        val json = runCatching { JSONObject(output.trim()) }.getOrNull() ?: return SsalStatus()
        val runningProfile = json.optJSONObject("guest")?.optNonBlankString("profile")

        val images = mutableListOf<SsalImageInfo>()
        val imagesArray = json.optJSONArray("images")
        if (imagesArray != null) {
            for (i in 0 until imagesArray.length()) {
                val item = imagesArray.optJSONObject(i) ?: continue
                val name = item.optNonBlankString("name") ?: continue
                val id = item.optNonBlankString("id") ?: continue
                images.add(
                    SsalImageInfo(
                        name = name,
                        path = id,
                        androidVersion = item.optNonBlankString("android_version"),
                        sha256 = item.optNonBlankString("sha256"),
                    ),
                )
            }
        }

        val profiles = mutableListOf<String>()
        val profilesArray = json.optJSONArray("profiles")
        if (profilesArray != null) {
            for (i in 0 until profilesArray.length()) {
                val profile = profilesArray.optString(i, "").trim()
                if (profile.isNotEmpty() && !profilesArray.isNull(i)) {
                    profiles.add(profile)
                }
            }
        }

        val lastJob = json.optJSONObject("last_job")?.let { jobJson ->
            SsalLastJob(
                id = jobJson.optString("id", ""),
                operation = jobJson.optString("operation", ""),
                imageName = jobJson.optNonBlankString("image_name"),
                status = jobJson.optString("status", ""),
                message = jobJson.optNonBlankString("message"),
            )
        }

        return SsalStatus(
            runningProfile = runningProfile,
            images = images,
            profiles = profiles,
            lastJob = lastJob,
        )
    }

    private fun acceptLoop(socket: LocalSocket, listener: LocalServerSocket) {
        while (synchronized(lock) { serverSocket === socket }) {
            val peer = try {
                listener.accept()
            } catch (_: IOException) {
                break
            }
            val validPeer = try {
                val creds = peer.peerCredentials
                creds.uid == 0 && creds.pid > 0
            } catch (_: IOException) {
                false
            }
            if (!validPeer) {
                runCatching { peer.close() }
                continue
            }
            val conn = Connection(peer)
            val previous = synchronized(lock) {
                if (serverSocket !== socket) {
                    null
                } else {
                    val prev = activeConnection
                    activeConnection = conn
                    _connected.value = true
                    prev
                }
            }
            if (synchronized(lock) { serverSocket !== socket }) {
                conn.close()
                break
            }
            previous?.close()
            Thread({ readLoop(conn) }, "SsalCliBridgeReader").start()
        }
    }

    private fun readLoop(conn: Connection) {
        try {
            conn.readUntilClosed()
        } finally {
            conn.close()
            synchronized(lock) {
                if (activeConnection === conn) {
                    activeConnection = null
                    _connected.value = false
                }
            }
        }
    }

    private class Connection(private val socket: LocalSocket) {
        private val writeLock = Any()
        private val pending = ConcurrentHashMap<String, PendingCall>()
        @Volatile
        private var closed = false

        fun execute(args: List<String>, fd: FileDescriptor?, timeoutMs: Long): CliResult {
            if (closed) {
                return CliResult(ok = false, code = -1, stdout = "", stderr = "ssal-relayd disconnected")
            }
            val id = UUID.randomUUID().toString()
            val call = PendingCall()
            pending[id] = call

            val payloadBytes = (JSONObject().apply {
                put("id", id)
                put("args", JSONArray(args))
            }.toString() + "\n").toByteArray(StandardCharsets.UTF_8)

            try {
                synchronized(writeLock) {
                    if (closed) throw IOException("connection closed")
                    if (fd != null) {
                        socket.setFileDescriptorsForSend(arrayOf(fd))
                    }
                    socket.outputStream.write(payloadBytes)
                    socket.outputStream.flush()
                    if (fd != null) {
                        socket.setFileDescriptorsForSend(null)
                    }
                }
            } catch (e: IOException) {
                pending.remove(id)
                close()
                return CliResult(
                    ok = false,
                    code = -1,
                    stdout = "",
                    stderr = "failed to write CLI request: ${e.message}",
                )
            }

            return if (call.latch.await(timeoutMs, TimeUnit.MILLISECONDS)) {
                call.result ?: CliResult(ok = false, code = -1, stdout = "", stderr = "connection closed")
            } else {
                pending.remove(id)
                CliResult(ok = false, code = -1, stdout = "", stderr = "CLI request timed out")
            }
        }

        fun readUntilClosed() {
            val reader = BufferedReader(InputStreamReader(socket.inputStream, StandardCharsets.UTF_8))
            while (!closed) {
                val line = try {
                    reader.readLine()
                } catch (_: IOException) {
                    break
                } ?: break
                val trimmed = line.trim()
                if (trimmed.isEmpty()) continue
                val json = try {
                    JSONObject(trimmed)
                } catch (e: Exception) {
                    Log.w(TAG, "Invalid JSON response from ssal-relayd", e)
                    continue
                }
                val id = json.optString("id", "")
                if (id.isEmpty()) continue
                val call = pending.remove(id) ?: continue
                call.result = CliResult(
                    ok = json.optBoolean("ok", false),
                    code = json.optInt("code", 1),
                    stdout = json.optString("stdout", ""),
                    stderr = json.optString("stderr", ""),
                )
                call.latch.countDown()
            }
        }

        fun close() {
            if (closed) return
            closed = true
            runCatching { socket.shutdownInput() }
            runCatching { socket.shutdownOutput() }
            runCatching { socket.close() }
            val iterator = pending.entries.iterator()
            while (iterator.hasNext()) {
                val entry = iterator.next()
                iterator.remove()
                entry.value.result = CliResult(
                    ok = false,
                    code = -1,
                    stdout = "",
                    stderr = "ssal-relayd disconnected",
                )
                entry.value.latch.countDown()
            }
        }
    }

    private class PendingCall {
        val latch = CountDownLatch(1)
        @Volatile
        var result: CliResult? = null
    }
}
