package com.langame.lunet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class ArcadeAisleTest {
    private val a = ArcadeGame("a", "a.zip", "First", "Cabinet", 4, 2)
    private val b = a.copy(id = "b", path = "b.zip", title = "Second")
    private val first = ArcadeLanRoom("one", a.id, a.title, "192.168.1.10")
    private val second = first.copy(id = "two", address = "192.168.1.11")
    private val aisle = ArcadeAisle(listOf(a, b), b)
    private val keys get() = aisle.stations.map { it.key }

    @Test fun aSecondPlayerKeepsTheCabinetVisibleButInvalidatesAnOpenJoinSheet() {
        aisle.discover(listOf(first, second))
        assertTrue(aisle.select("room:one"))
        assertTrue(aisle.canJoin(first))
        val row = keys
        for (phase in listOf(ArcadeOccupancy.PREPARING, ArcadeOccupancy.PLAYING)) {
            val full = first.copy(occupancy = phase)
            aisle.discover(listOf(second, full))
            assertEquals(row, keys)
            assertEquals(full, aisle.current.room)
            assertFalse(aisle.current.canSit)
            assertFalse(aisle.canJoin(first))
            assertFalse(aisle.canJoin(full))
            assertTrue(aisle.canJoin(second))
        }
        aisle.discover(listOf(first, second))
        assertTrue(aisle.current.canSit)
        assertTrue(aisle.canJoin(first))
        aisle.discover(emptyList())
        assertFalse(aisle.canJoin(first))
        assertEquals(b, aisle.current.game)
    }

    @Test fun differentArchivesRankSameBoardAndTitleFirstWithoutGrantingAnAutomaticMatch() {
        val room = first.copy(gameId = "repacked", board = a.board, title = "FIRST")
        val otherBoard = a.copy(id = "c", board = "Different")
        val otherGame = b.copy(id = "d", board = "Different")
        val games = listOf(otherGame, otherBoard, b, a)
        assertEquals(listOf(a, b, otherBoard, otherGame), room.candidates(games))
        assertEquals(listOf(otherBoard, a, otherGame, b), room.copy(board = null).candidates(games))
        aisle.discover(listOf(room))
        assertTrue(aisle.select("room:one"))
        assertNull(aisle.current.game)
    }

    @Test fun distinctHostsAreAdjacentToTheLastLocalCabinetWithoutMovingTheCursor() {
        assertEquals(listOf("a", "b"), keys)
        aisle.discover(listOf(first, second))
        assertEquals(listOf("a", "b", "room:one", "room:two"), keys)
        assertEquals(1, aisle.index)
        assertEquals(ArcadeStation(b), aisle.current)
        assertTrue(aisle.select("room:two"))
        aisle.discover(listOf(second, first))
        assertEquals(listOf("a", "b", "room:one", "room:two"), keys)
        assertEquals(ArcadeStation(a, second), aisle.current)
        assertEquals(b, aisle.local)
    }

    @Test fun lostSeatFallsBackToTheLastLocalChoiceEvenWhenAnIdenticalTitleRemains() {
        aisle.discover(listOf(first, second))
        assertTrue(aisle.select("room:one"))
        aisle.discover(listOf(second))
        assertEquals(ArcadeStation(b), aisle.current)
        assertFalse(aisle.select("room:one"))
        assertEquals(ArcadeStation(b), aisle.current)
        aisle.discover(emptyList())
        assertTrue(aisle.select("a"))
        aisle.discover(listOf(first))
        assertEquals(listOf("a", "room:one", "b"), keys)
        assertEquals(a, aisle.local)
        assertEquals(ArcadeStation(a), aisle.current)
    }

    @Test fun changedEndpointOrGameNeedsANewSelectionAndUnknownMediaRemainsVisible() {
        aisle.discover(listOf(first))
        assertTrue(aisle.select("room:one"))
        val moved = first.copy(address = "192.168.1.23")
        aisle.discover(listOf(moved))
        assertEquals(ArcadeStation(b), aisle.current)
        assertTrue(aisle.select("room:one"))
        assertEquals(moved, aisle.current.room)
        val missing = moved.copy(gameId = "another-version")
        aisle.discover(listOf(missing))
        assertEquals(ArcadeStation(b), aisle.current)
        assertTrue(aisle.select("room:one"))
        assertEquals(missing, aisle.current.room)
        assertNull(aisle.current.game)
        assertEquals(b, aisle.local)
    }

    @Test fun laterArrivalsAndRemovalsKeepTheSelectedLocalGameAndOriginalLocalOrder() {
        assertTrue(aisle.select("a"))
        aisle.discover(listOf(first))
        assertTrue(aisle.select("b"))
        aisle.discover(listOf(second, first))
        assertEquals(listOf("a", "room:one", "b", "room:two"), keys)
        assertEquals(2, aisle.index)
        aisle.discover(listOf(second))
        assertEquals(1, aisle.index)
        assertEquals(ArcadeStation(b), aisle.current)
        assertEquals(listOf("a", "b", "room:two"), keys)
    }
}
