package com.langame.lunet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * Android InputConnection *method sequences* against [GuestImeSequence].
 * These tests do not cover BaseInputConnection's Editable, composing span,
 * cursor, or selection: this module has no Robolectric, and constructing
 * [android.view.inputmethod.BaseInputConnection] needs an Android runtime.
 */
class GuestImeSequenceTest {
    @Test
    fun setComposingThenCommitSubmitsOnce() {
        val ime = GuestImeSequence()
        assertEquals(GuestImeOp.Preedit("ni"), ime.setComposingText("ni"))
        val ni = "\u4F60"
        assertEquals(GuestImeOp.Preedit(ni), ime.setComposingText(ni))
        val commit = ime.commitText(ni)
        assertEquals(GuestImeOp.Commit(utf16 = 1, scalars = 1, text = ni, delivered = true), commit)
        assertEquals(GuestImeOp.Finish(""), ime.finishComposingText())
    }

    @Test
    fun setComposingThenFinishOnlySubmitsOnce() {
        val ime = GuestImeSequence()
        ime.setComposingText("ni")
        ime.setComposingText("\u4F60")
        assertEquals(GuestImeOp.Finish(accepted = "\u4F60"), ime.finishComposingText())
        assertEquals(GuestImeOp.Finish(accepted = ""), ime.finishComposingText())
    }

    @Test
    fun adjacentIdenticalCommitsAreEachSubmitted() {
        val ime = GuestImeSequence()
        val first = ime.commitText("\u4E2D") as GuestImeOp.Commit
        val second = ime.commitText("\u4E2D") as GuestImeOp.Commit
        assertTrue(first.delivered && second.delivered)
        assertEquals(first, second)
        assertEquals(GuestImeOp.Commit(1, 1, "\u4E2D"), first)
    }

    @Test
    fun flushedFinishThenIndependentSameWordCommitsAreNewSubmits() {
        val ime = GuestImeSequence()
        ime.setComposingText("\u4E2D")
        assertEquals(GuestImeOp.Finish(accepted = "\u4E2D"), ime.finishComposingText())
        val first = ime.commitText("\u4E2D") as GuestImeOp.Commit
        val second = ime.commitText("\u4E2D") as GuestImeOp.Commit
        assertTrue(first.delivered && second.delivered)
        assertEquals(first, second)
    }

    @Test
    fun emptyPreeditCancelDoesNotSend() {
        val ime = GuestImeSequence()
        ime.setComposingText("\u4E2D")
        assertEquals(GuestImeOp.Preedit(""), ime.setComposingText(""))
        assertEquals(GuestImeOp.Finish(accepted = ""), ime.finishComposingText())
        assertTrue(ime.unsyncedAccepted.isEmpty())
    }

    @Test
    fun emojiUtf16IsNotOneScalar() {
        val emoji = "\uD83D\uDE00"
        assertEquals(2, emoji.length)
        assertEquals(1, GuestImeSequence.scalarCount(emoji))
        val ime = GuestImeSequence()
        assertEquals(GuestImeOp.Commit(utf16 = 2, scalars = 1, text = emoji, delivered = true), ime.commitText(emoji))
        val text = "a${emoji}b"
        val one = GuestImeDeletion(1, 3, 1, 0)
        assertEquals(one, guestImeDeletion(text, 3, 3, 2, 0, codePoints = false))
        assertEquals(one, guestImeDeletion(text, 3, 3, 1, 0, codePoints = false))
        assertEquals(one, guestImeDeletion(text, 3, 3, 1, 0, codePoints = true))
        assertEquals(GuestImeDeletion(0, 3, 2, 0), guestImeDeletion(text, 3, 3, 2, 0, codePoints = true))
        assertEquals(GuestImeDeletion(1, 3, 0, 1), guestImeDeletion(text, 1, 1, 0, 2, codePoints = false))
        assertNull(guestImeDeletion(text, 2, 2, 1, 0, codePoints = true))
        assertNull(guestImeDeletion("\uD83D", 1, 1, 1, 0, codePoints = true))
    }

    @Test
    fun deleteSingleKeyWithoutHistoryAndLimitOversizedRequestsToKnownText() {
        assertEquals(GuestImeDeletion(0, 0, 1, 0), guestImeDeletion("", 0, 0, 1, 0, false))
        assertEquals(GuestImeDeletion(0, 0, 0, 1), guestImeDeletion("", 0, 0, 0, 1, true))
        assertEquals(GuestImeDeletion(0, 3, 1, 1),
            guestImeDeletion("abc", 1, 2, Int.MAX_VALUE, Int.MAX_VALUE, false))
        assertEquals(GuestImeDeletion(0, 0, 0, 0), guestImeDeletion("", 0, 0, Int.MAX_VALUE, 0, true))
        assertNull(guestImeDeletion("a", 1, 1, -1, 0, false))
    }

    @Test
    fun deleteUncommittedPinyinLocallyAndOnlySendCommittedPart() {
        assertEquals(GuestImeDeletion(2, 3, 0, 0), guestImeDeletion("ani", 3, 3, 1, 0, false, 1, 3))
        assertEquals(GuestImeDeletion(0, 3, 1, 0), guestImeDeletion("ani", 3, 3, 3, 0, true, 1, 3))
        val ime = GuestImeSequence()
        ime.beginBatchEdit()
        ime.setComposingText("你")
        ime.finishComposingText()
        assertEquals(GuestImeOp.Delete(1, 0), ime.delete(1, 0))
        assertTrue(ime.unsyncedAccepted.isEmpty())
        assertEquals(GuestImeOp.EndBatch(), ime.endBatchEdit())
    }

    @Test
    fun emptyCommitCancelsPreeditEvenInsideABatch() {
        val ime = GuestImeSequence()
        ime.beginBatchEdit()
        ime.setComposingText("ni")
        ime.finishComposingText()
        assertEquals(GuestImeOp.Commit(0, 0, "", false), ime.commitText(""))
        assertEquals(GuestImeOp.EndBatch(), ime.endBatchEdit())
        assertTrue(ime.unsyncedAccepted.isEmpty())
    }

    @Test
    fun batchFinishFlushesOnceAtEnd() {
        val ime = GuestImeSequence()
        assertEquals(GuestImeOp.BeginBatch, ime.beginBatchEdit())
        ime.setComposingText("\u4E2D")
        assertEquals(GuestImeOp.Finish(accepted = ""), ime.finishComposingText())
        assertEquals("\u4E2D", ime.unsyncedAccepted)
        assertEquals(GuestImeOp.EndBatch(accepted = "\u4E2D"), ime.endBatchEdit())
        assertTrue(ime.unsyncedAccepted.isEmpty())
    }

    @Test
    fun batchFinishIsReplacedByCommitInTheSameBatch() {
        val ime = GuestImeSequence()
        ime.beginBatchEdit()
        ime.setComposingText("\u4E2D")
        assertEquals(GuestImeOp.Finish(accepted = ""), ime.finishComposingText())
        val commit = ime.commitText("\u4F60") as GuestImeOp.Commit
        assertTrue(commit.delivered)
        assertEquals(GuestImeOp.EndBatch(accepted = ""), ime.endBatchEdit())
        assertEquals(GuestImeOp.Commit(1, 1, "\u4F60"), commit)
        assertTrue(ime.unsyncedAccepted.isEmpty())
    }

    @Test
    fun passwordMirrorKeepsOnlyEditingBoundaries() {
        val masked = maskedImeText("ab🙂z")
        assertEquals("••🔒•", masked)
        val edit = guestImeDeletion(masked, 4, 4, 1, 0, true, 1, 5)!!
        assertEquals(GuestImeDeletion(2, 4, 0, 0), edit)
        assertEquals("bz", edit.remainingPreedit("b🙂z", 1, 4, 4))
        val both = guestImeDeletion(masked, 2, 2, 3, 1, true, 1, 5)!!
        assertEquals(1, both.before)
        assertEquals("z", both.remainingPreedit("b🙂z", 1, 2, 2))
    }

    @Test
    fun cursorCountsFromTheInsertionAndNeverSplitsASupplementaryCharacter() {
        val text = "🙂ab🙂"
        assertEquals(2, guestImeCursor(text, 4, 2, 0))
        assertEquals(4, guestImeCursor(text, 4, 2, 1))
        assertEquals(0, guestImeCursor(text, 4, 2, -1))
        assertEquals(6, guestImeCursor(text, 4, 2, 2))
        assertEquals(0, guestImeCursor(text, 4, 2, Int.MIN_VALUE))
        assertEquals(6, guestImeCursor(text, 4, 2, Int.MAX_VALUE))
    }
}
