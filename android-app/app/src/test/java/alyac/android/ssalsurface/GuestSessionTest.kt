package alyac.android.ssalsurface

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class GuestSessionTest {
    @Test
    fun connectUsesTheCurrentSessionAndItsLatestBootState() {
        val booting = GuestSession.after(null, GuestSessionEvent.START, "first")!!
        val ready = GuestSession.after(booting, GuestSessionEvent.READY, "first")!!
        assertFalse(booting.ready)
        assertTrue(ready.ready)
        assertTrue(ready.canConnect("first"))
        assertEquals(ready, GuestSession.after(ready, GuestSessionEvent.START, "first"))
        assertNull(GuestSession.after(ready, GuestSessionEvent.STOP, "first"))
        assertNull(GuestSession.after(null, GuestSessionEvent.READY, "first"))
    }

    @Test
    fun replacedSessionsCannotConnectOrStopTheCurrentSession() {
        val current = GuestSession.after(GuestSession("old", ready = true), GuestSessionEvent.START, "new")!!
        assertFalse(current.canConnect("old"))
        assertFalse(current.ready)
        assertEquals(current, GuestSession.after(current, GuestSessionEvent.READY, "old"))
        assertEquals(current, GuestSession.after(current, GuestSessionEvent.FAILED, "old"))
    }
}
