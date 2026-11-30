package alyac.android.ssalsurface

import java.io.BufferedInputStream
import java.io.Closeable
import java.io.IOException
import java.net.Inet4Address
import java.net.InetAddress
import java.net.InetSocketAddress
import java.net.NetworkInterface
import java.net.Proxy
import java.net.ServerSocket
import java.net.Socket
import java.util.concurrent.RejectedExecutionException
import java.util.concurrent.SynchronousQueue
import java.util.concurrent.ThreadPoolExecutor
import java.util.concurrent.TimeUnit
import kotlin.concurrent.thread

internal class GuestHttpsProxy : Closeable {
    private val listener = ServerSocket().apply {
        try {
            reuseAddress = true
            bind(InetSocketAddress(HOST, PORT))
        } catch (e: IOException) {
            close()
            throw e
        }
    }
    private val sockets = mutableSetOf<Socket>()
    private val workers = ThreadPoolExecutor(0, 16, 30, TimeUnit.SECONDS, SynchronousQueue())

    init {
        thread(name = "ssal-proxy-listener", isDaemon = true) {
            try {
                while (!listener.isClosed) {
                    val client = listener.accept()
                    if (client.inetAddress.hostAddress != GUEST || !track(client)) {
                        client.close()
                        continue
                    }
                    try {
                        workers.execute { handle(client) }
                    } catch (_: RejectedExecutionException) {
                        release(client)
                    }
                }
            } catch (_: IOException) {
                close()
            }
        }
    }

    private fun track(socket: Socket) = synchronized(sockets) {
        !listener.isClosed && sockets.add(socket)
    }

    private fun release(socket: Socket) {
        synchronized(sockets) { sockets.remove(socket) }
        runCatching { socket.close() }
    }

    private fun handle(client: Socket) {
        val upstream = Socket(Proxy.NO_PROXY)
        try {
            if (!track(upstream)) return
            client.soTimeout = 5_000
            val input = client.getInputStream().buffered()
            val host = connectHost(readHeaders(input))
            if (host == null) {
                reply(client, "400 Bad Request")
                return
            }
            try {
                val address = InetAddress.getAllByName(host).firstOrNull {
                    isPublicIpv4(it) && NetworkInterface.getByInetAddress(it) == null
                }
                if (address == null) {
                    reply(client, "403 Forbidden")
                    return
                }
                upstream.connect(InetSocketAddress(address, 443), 7_000)
            } catch (_: IOException) {
                reply(client, "502 Bad Gateway")
                return
            }
            reply(client, "200 Connection Established")
            client.soTimeout = 0
            val upload = thread(name = "ssal-proxy-upload", isDaemon = true) {
                try {
                    input.copyTo(upstream.getOutputStream())
                    upstream.shutdownOutput()
                } catch (_: IOException) {
                    release(upstream)
                }
            }
            try {
                upstream.getInputStream().copyTo(client.getOutputStream())
                client.shutdownOutput()
                upload.join()
            } catch (_: InterruptedException) {
                Thread.currentThread().interrupt()
            }
        } catch (_: IOException) {
            // Disconnects and incomplete requests end only this tunnel.
        } finally {
            release(upstream)
            release(client)
        }
    }

    override fun close() {
        runCatching { listener.close() }
        synchronized(sockets) {
            sockets.forEach { runCatching { it.close() } }
            sockets.clear()
        }
        workers.shutdownNow()
    }

    companion object {
        private const val HOST = "10.242.0.1"
        private const val GUEST = "10.242.0.2"
        private const val PORT = 29397
        const val ENDPOINT = "$HOST:$PORT"
        private val connect = Regex("""CONNECT ([a-zA-Z0-9.-]{1,253}):443 HTTP/1\.[01]""")

        internal fun connectHost(headers: String?): String? =
            headers?.substringBefore("\r\n")?.let { connect.matchEntire(it)?.groupValues?.get(1) }

        private fun readHeaders(input: BufferedInputStream): String? {
            val end = "\r\n\r\n"
            var matched = 0
            val headers = StringBuilder()
            repeat(8192) {
                val byte = input.read()
                if (byte < 0) return null
                val char = byte.toChar()
                headers.append(char)
                matched = if (char == end[matched]) matched + 1 else if (char == '\r') 1 else 0
                if (matched == end.length) return headers.toString()
            }
            return null
        }

        private fun reply(client: Socket, status: String) {
            val headers = if (status.startsWith("200 ")) "" else "Connection: close\r\nContent-Length: 0\r\n"
            client.getOutputStream().write("HTTP/1.1 $status\r\n$headers\r\n".toByteArray(Charsets.US_ASCII))
        }

        // shortcut: IPv4 HTTPS only, extend when the Guest has an IPv6 route.
        internal fun isPublicIpv4(address: InetAddress): Boolean {
            if (address !is Inet4Address) return false
            val (first, second, third) = address.address.map { it.toInt() and 255 }
            return when (first) {
                0, 10, 127 -> false
                100 -> second !in 64..127
                169 -> second != 254
                172 -> second !in 16..31
                192 -> !(second == 168 || second == 0 && third in setOf(0, 2) || second == 88 && third == 99)
                198 -> !(second in 18..19 || second == 51 && third == 100)
                203 -> !(second == 0 && third == 113)
                else -> first < 224
            }
        }
    }
}
