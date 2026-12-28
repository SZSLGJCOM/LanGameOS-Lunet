package com.langame.lunet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class HomeRailMotionTest {
    private val motion = HomeRailMotion()
    private val highlights = mutableListOf<String>()
    private val reveals = mutableListOf<String>()

    private fun move(game: String, atMs: Long) {
        motion.select(atMs, onBrowse = {
            assertTrue(motion.browsing)
            highlights += game
        }, onSettled = {
            assertFalse(motion.browsing)
            reveals += game
        })
    }

    @Test
    fun deliberateStepsRevealImmediately() {
        move("first", 0)
        assertEquals(listOf("first"), reveals)
        move("second", 500)
        assertEquals(listOf("first", "second"), reveals)
        assertTrue(highlights.isEmpty())
    }

    @Test
    fun keyRepeatTracksEveryMoveAndRevealsOnlyTheFinalTargetOnce() {
        move("first", 100)
        move("second", 180)
        move("third", 240)
        move("second", 310)
        assertEquals(listOf("second", "third", "second"), highlights)
        assertEquals(listOf("first"), reveals)
        motion.settle()
        motion.settle()
        assertEquals(listOf("first", "second"), reveals)
    }

    @Test
    fun leavingRailDropsDelayedWorkAndResetsCadence() {
        move("first", 10)
        move("second", 60)
        motion.cancel()
        assertFalse(motion.browsing)
        motion.settle()
        move("returned", 90)
        assertEquals(listOf("first", "returned"), reveals)
    }

    @Test
    fun slowMoveWhileMainThreadIsLateDiscardsOldReveal() {
        move("first", 0)
        move("second", 60)
        move("third", 510)
        motion.settle()
        assertEquals(listOf("first", "third"), reveals)
    }
}
