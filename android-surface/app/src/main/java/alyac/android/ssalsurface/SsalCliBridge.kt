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
import java.io.IOException
import java.io.InputStreamReader
import java.io.OutputStreamWriter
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
)

internal data class SsalStatus(
    val runningProfile: String? = null,
    val images: List<SsalImageInfo> = emptyList(),
    val profiles: List<String> = emptyList(),
)

internal data class ProfileConfig(
    val microg: Boolean = false,
    val adguardCa: Boolean = false,
    val adguardProxy: Boolean = false,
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

    fun execute(vararg args: String, timeoutMs: Long = 35_000L): CliResult {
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
        return conn.execute(args.toList(), timeoutMs)
    }

    fun queryStatus(): Result<SsalStatus> {
        val result = execute("status", timeoutMs = 10_000L)
        if (!result.ok) {
            return Result.failure(IllegalStateException(result.summary))
        }
        return Result.success(parseStatus(result.stdout))
    }

    fun createProfile(imageName: String, profileName: String?): CliResult {
        val trimmedProfile = profileName?.trim().orEmpty()
        return if (trimmedProfile.isNotEmpty()) {
            execute("create", imageName, trimmedProfile, timeoutMs = 20_000L)
        } else {
            execute("create", imageName, timeoutMs = 20_000L)
        }
    }

    fun prepareProfile(profileName: String): CliResult =
        execute("prepare", profileName, timeoutMs = 120_000L)

    fun removeProfile(profileName: String): CliResult =
        execute("remove", profileName, timeoutMs = 30_000L)

    fun queryProfileConfig(profileName: String): Result<ProfileConfig> {
        val microg = readConfigBool(profileName, "microg").getOrElse { return Result.failure(it) }
        val adguardCa = readConfigBool(profileName, "adguard_ca").getOrElse { return Result.failure(it) }
        val adguardProxy = readConfigBool(profileName, "adguard_proxy").getOrElse { return Result.failure(it) }
        return Result.success(ProfileConfig(microg = microg, adguardCa = adguardCa, adguardProxy = adguardProxy))
    }

    private fun readConfigBool(profileName: String, key: String): Result<Boolean> {
        val result = execute("config", profileName, key, timeoutMs = 10_000L)
        if (!result.ok) {
            return Result.failure(IllegalStateException(result.summary))
        }
        val text = result.stdout.trim()
        val value = text.substringAfter('=', text).trim()
        return Result.success(value == "true")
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

    fun parseStatus(output: String): SsalStatus {
        var runningProfile: String? = null
        val images = mutableListOf<SsalImageInfo>()
        val profiles = mutableListOf<String>()
        var section: String? = null

        for (rawLine in output.lineSequence()) {
            val line = rawLine.trim()
            if (line.isEmpty()) continue
            when {
                line.startsWith("GUEST_RUNNING ") -> {
                    val token = line.split(' ').firstOrNull { it.startsWith("profile=") }
                    runningProfile = token?.removePrefix("profile=")?.takeIf { it.isNotEmpty() }
                }
                line == "images:" -> section = "images"
                line == "profiles:" -> section = "profiles"
                line.startsWith("last job:") -> section = null
                section == "images" -> {
                    if (line != "none") {
                        val idx = line.indexOf(':')
                        if (idx > 0) {
                            images.add(
                                SsalImageInfo(
                                    name = line.substring(0, idx).trim(),
                                    path = line.substring(idx + 1).trim(),
                                ),
                            )
                        }
                    }
                }
                section == "profiles" -> {
                    if (line != "none") {
                        profiles.add(line)
                    }
                }
            }
        }
        return SsalStatus(
            runningProfile = runningProfile,
            images = images,
            profiles = profiles,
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
        private val writer = OutputStreamWriter(socket.outputStream, StandardCharsets.UTF_8)
        @Volatile
        private var closed = false

        fun execute(args: List<String>, timeoutMs: Long): CliResult {
            if (closed) {
                return CliResult(ok = false, code = -1, stdout = "", stderr = "ssal-relayd disconnected")
            }
            val id = UUID.randomUUID().toString()
            val call = PendingCall()
            pending[id] = call

            val payload = JSONObject().apply {
                put("id", id)
                put("args", JSONArray(args))
            }.toString() + "\n"

            try {
                synchronized(writeLock) {
                    if (closed) throw IOException("connection closed")
                    writer.write(payload)
                    writer.flush()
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
