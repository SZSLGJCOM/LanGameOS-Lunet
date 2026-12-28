package com.langame.lunet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test

class StreamFailureTextTest {
    /** `crates/lunet-host/src/host_status.rs` HostErrorCode, kebab-case. */
    private val hostErrorCodes = listOf("port-in-use", "port-unavailable", "state-locked", "state-directory-unavailable",
        "identity-unreadable", "trust-state-unreadable", "capture-unavailable", "input-log-unavailable",
        "encoder-fallback", "gamepad-driver-missing", "startup-failed", "gamepad-unavailable")

    /** `crates/lunet-core/src/stream_failure.rs` StreamFailure::code. */
    private val rustClientCodes = listOf("timeout", "not-paired", "trust-revoked", "host-identity-changed",
        "protocol-mismatch", "session-expired", "subscription-rejected", "host-stopped", "replaced", "host-error",
        "network-lost", "input-failed", "unknown")

    @Test fun everyHostErrorCodeHasACardAndIsMarkedPcOnly() {
        assertEquals(hostErrorCodes.toSet(), StreamFailureText.host.map { it.code }.toSet())
        StreamFailureText.host.forEach { copy ->
            assertFalse(copy.code, copy.phoneVisible)
            copy.phoneSees?.let { assertTrue("${copy.code} -> $it", StreamFailureText.client.any { c -> c.code == it }) }
        }
        listOf("encoder-fallback", "gamepad-driver-missing", "gamepad-unavailable").forEach {
            assertTrue(it, requireNotNull(StreamFailureText.forCode(it)).warning)
        }
        assertEquals(StreamFailureText.TIMEOUT, StreamFailureText.forCode("port-in-use")?.phoneSees)
        assertEquals(StreamFailureText.GAMEPAD_INPUT_OFF, StreamFailureText.forCode("gamepad-unavailable")?.phoneSees)
    }

    @Test fun everyNativeClientCodeHasACard() {
        rustClientCodes.forEach { assertNotNull(it, StreamFailureText.client.firstOrNull { c -> c.code == it }) }
        assertTrue(StreamFailureText.client.all { it.phoneVisible })
    }

    @Test fun requiredClientFailuresAreCovered() {
        listOf("timeout", "not-paired", "protocol-mismatch", "trust-revoked").forEach {
            assertEquals(it, StreamFailureText.forClient(it).code)
        }
    }

    @Test fun unknownCodesFallBack() {
        assertEquals("unknown", StreamFailureText.forClient(null).code)
        assertEquals("unknown", StreamFailureText.forClient("").code)
        assertEquals("unknown", StreamFailureText.forClient("nope").code)
        assertEquals(null, StreamFailureText.forCode("nope"))
    }

    /** A failed host's status reply makes the native failure code a host code. */
    @Test fun nativeHostCodesResolveToTheirHostCard() {
        hostErrorCodes.forEach { assertEquals(it, StreamFailureText.forClient(it).code) }
    }

    @Test fun cardsAreCompleteAndUnique() {
        val all = StreamFailureText.client + StreamFailureText.host
        assertEquals(all.size, all.map { it.code }.toSet().size)
        all.forEach { copy ->
            assertTrue(copy.code, copy.title.isNotBlank() && copy.body.isNotBlank() && copy.nextSteps.isNotEmpty())
            assertTrue(copy.code, copy.nextSteps.all { it.isNotBlank() })
            assertFalse(copy.code, (copy.title + copy.body).contains("Exception"))
        }
    }

    @Test fun timeoutsPointToTheHostBeforeNetworkTroubleshooting() {
        val failure = StreamFailureText.forClient(StreamFailureText.TIMEOUT)
        assertEquals("连不上主机", failure.title)
        assertEquals("确认电脑已开机、没有休眠，Lunet Host 正在运行", failure.nextSteps.first())
    }

    @Test fun cardTextNumbersTheSteps() {
        val text = StreamFailureText.cardText(StreamFailureText.forClient("not-paired"))
        assertTrue(text, text.startsWith("主机还不信任这台手机\n"))
        assertTrue(text, text.contains("\n1. ") && text.contains("\n2. "))
    }
}
