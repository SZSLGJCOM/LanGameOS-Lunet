package com.langame.lunet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test

class StreamImeDeliveryTest {
    private val ime = GuestImeSequence()
    private val sent = mutableListOf<Any>()
    private val output = StreamImeDelivery({ sent.add(it) }, { sent.add(it) })
    private fun send(op: GuestImeOp) = output.deliver(op)

    private fun finishInBatch(value: String) {
        send(ime.beginBatchEdit())
        send(ime.setComposingText(value))
        send(ime.finishComposingText())
    }

    @Test
    fun sendsOnlyAcceptedTextAndKeepsIndependentRepeats() {
        send(ime.setComposingText("ni"))
        send(ime.setComposingText("n"))
        send(ime.setComposingText(""))
        send(ime.finishComposingText())
        assertTrue(sent.isEmpty())
        send(ime.setComposingText("你"))
        send(ime.finishComposingText())
        send(ime.finishComposingText())
        send(ime.commitText("你"))
        send(ime.commitText("你"))
        assertEquals(listOf("你", "你", "你"), sent)
    }

    @Test
    fun nestedBatchWaitsForOutermostEndOrReplacement() {
        send(ime.beginBatchEdit())
        finishInBatch("你")
        send(ime.endBatchEdit())
        assertTrue(sent.isEmpty())
        send(ime.endBatchEdit())
        finishInBatch("hao")
        send(ime.commitText("好"))
        send(ime.endBatchEdit())
        finishInBatch("cancel")
        send(ime.commitText(""))
        send(ime.endBatchEdit())
        send(ime.performEditorAction())
        assertEquals(listOf("你", "好", RemoteKey(0x1c)), sent)
    }

    @Test
    fun editingAfterBatchedFinishKeepsReliableStreamOrder() {
        finishInBatch("a")
        send(ime.finishComposingText())
        send(ime.delete(2, 1))
        send(ime.endBatchEdit())
        finishInBatch("b")
        send(ime.moveCursor(-2))
        send(ime.moveCursor(1))
        send(ime.endBatchEdit())
        finishInBatch("c")
        send(ime.performEditorAction())
        send(ime.endBatchEdit())
        finishInBatch("d")
        send(ime.setComposingText("e"))
        send(ime.commitText("é"))
        send(ime.endBatchEdit())
        assertEquals(listOf(
            "a", RemoteKey(0x0e), RemoteKey(0x0e), RemoteKey(0x53, true),
            "b", RemoteKey(0x4b, true), RemoteKey(0x4b, true), RemoteKey(0x4d, true),
            "c", RemoteKey(0x1c), "d", "é",
        ), sent)
    }

    @Test
    fun mapsOnlyTabsAndLineBreaksToPhysicalKeys() {
        send(ime.commitText("词\t🙂\r\n\n!\r"))
        assertEquals(listOf(
            "词", RemoteKey(0x0f), "🙂", RemoteKey(0x1c), RemoteKey(0x1c), "!", RemoteKey(0x1c),
        ), sent)
    }

    @Test
    fun rejectsInvalidCommitsAndExcessiveKeyBurstsBeforeSendingPrefixes() {
        val limit = "中".repeat(256)
        for (text in listOf(limit + "a", "a\nb\u0000", "a\t\u0085", "a\uD800", "\n".repeat(768))) {
            assertThrows(IllegalStateException::class.java) { send(ime.commitText(text)) }
        }
        assertThrows(IllegalStateException::class.java) { send(ime.delete(Int.MAX_VALUE, 1)) }
        assertThrows(IllegalStateException::class.java) { send(ime.delete(120, 120)) }
        assertThrows(IllegalStateException::class.java) { send(ime.moveCursor(Int.MIN_VALUE)) }
        assertTrue(sent.isEmpty())
        send(ime.commitText(limit))
        assertEquals(listOf(limit), sent)
    }

    @Test
    fun failedCommitDoesNotSendFollowingEditOrRetryOnNextBatch() {
        var attempts = 0
        val rejecting = StreamImeDelivery({ attempts++; error("closed") }, { sent.add(it) })
        rejecting.deliver(ime.beginBatchEdit())
        rejecting.deliver(ime.setComposingText("a"))
        rejecting.deliver(ime.finishComposingText())
        assertThrows(IllegalStateException::class.java) { rejecting.deliver(ime.delete(1, 0)) }
        rejecting.deliver(ime.endBatchEdit())
        rejecting.deliver(ime.performEditorAction())
        assertEquals(1, attempts)
        assertEquals(listOf(RemoteKey(0x1c)), sent)
    }
}
