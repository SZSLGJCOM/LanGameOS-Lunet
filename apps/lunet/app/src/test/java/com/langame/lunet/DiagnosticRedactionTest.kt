package com.langame.lunet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class DiagnosticRedactionTest {
    private fun r(text: String) = DiagnosticRedaction.redact(text)

    @Test
    fun secretsInHeadersAssignmentsAndJsonAreReplaced() {
        assertEquals("Authorization: [REDACTED]", r("Authorization: Basic dXNlcjpwYXNz"))
        assertEquals("Bearer [REDACTED] ok", r("Bearer abc.def-123 ok"))
        assertEquals("steam_login_token=[REDACTED] next=1", r("steam_login_token=AbC123xyz next=1"))
        assertEquals("{\"password\":\"[REDACTED]\",\"mode\":\"fast\"}", r("{\"password\":\"hunter 2\",\"mode\":\"fast\"}"))
        assertEquals("api_key='[REDACTED]'", r("api_key='k-123'"))
        assertEquals("[REDACTED]", r("eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.dozjgNryP4J3jVmNHl0w5N_XgL0n3I9PlFUP0THsR8U"))
        assertEquals("https://[REDACTED]@mirror.example/x", r("https://user:pa55@mirror.example/x"))
    }

    @Test
    fun identifiersAndPersonalPathsAreReplaced() {
        assertEquals("mail [EMAIL] now", r("mail someone@example.com now"))
        assertEquals("mac [MAC]", r("mac 0A:1b:2C:3d:4E:5f"))
        assertEquals("peer [IP]:47984 local 127.0.0.1", r("peer 192.168.1.23:47984 local 127.0.0.1"))
        assertEquals("v6 [IP]", r("v6 fe80:0:0:0:1c2b:3a4d:5e6f:7081"))
        assertEquals("id [REDACTED] old [REDACTED]", r("id 76561198012345678 old STEAM_0:1:12345"))
        assertEquals("open [PATH] failed", r("open /storage/emulated/0/Download/save.dat failed"))
        assertEquals("dir [PATH]", r("dir /data/user/0/com.langame.lunet/files/guest/run"))
        assertEquals("win [PATH]", r("win C:\\Users\\alice\\Documents"))
    }

    @Test
    fun diagnosticFactsStayAndTheRulesAreIdempotent() {
        val kept = "launch_error=steam_present_unavailable first_present=1 sha256=" + "ab".repeat(32) +
            " session 0f8fad5b-d9cb-469f-a165-70867728950e /usr/lib/wine/x86_64-windows"
        assertEquals(kept, r(kept))
        val once = r("token=abc Authorization: x peer 10.0.0.2 a@b.cn /sdcard/x")
        assertEquals(once, r(once))
        assertFalse(once.contains("abc"))
        assertTrue(once.contains(DiagnosticRedaction.REDACTED))
    }
}
