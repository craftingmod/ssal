package alyac.android.ssalsurface

import java.net.InetAddress
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class GuestHttpsProxyTest {
    @Test
    fun acceptsOnlyHttpsConnect() {
        assertEquals("example.com", GuestHttpsProxy.connectHost("CONNECT example.com:443 HTTP/1.1\r\n\r\n"))
        assertNull(GuestHttpsProxy.connectHost("CONNECT example.com:22 HTTP/1.1\r\n\r\n"))
        assertNull(GuestHttpsProxy.connectHost("GET https://example.com/ HTTP/1.1\r\n\r\n"))
        assertNull(GuestHttpsProxy.connectHost("CONNECT user@example.com:443 HTTP/1.1\r\n\r\n"))
    }

    @Test
    fun refusesNonPublicDestinations() {
        for (address in listOf("127.0.0.1", "10.242.0.1", "100.64.0.1", "169.254.169.254",
            "172.16.0.1", "192.168.0.1", "198.18.0.1", "224.0.0.1", "::1")) {
            assertFalse(address, GuestHttpsProxy.isPublicIpv4(InetAddress.getByName(address)))
        }
        assertTrue(GuestHttpsProxy.isPublicIpv4(InetAddress.getByName("172.66.147.243")))
    }
}
