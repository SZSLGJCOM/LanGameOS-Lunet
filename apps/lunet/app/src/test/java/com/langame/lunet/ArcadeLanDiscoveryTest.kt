package com.langame.lunet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class ArcadeLanDiscoveryTest {
    private val game = ArcadeGame("ab".repeat(32), "/private/one.zip", "双人街机", "Cabinet", 4, 2)
    private val ip = "192.168.42.1"
    private val id = ArcadeLanRecord.newId()
    private val data = requireNotNull(ArcadeLanRecord.fields(game, ip)).mapValues { it.value.encodeToByteArray() }

    @Test fun onlyThePublicGameAndEndpointAreAdvertised() {
        assertEquals(setOf("game", "title", "ip", "board"), data.keys)
        assertEquals(ArcadeLanRoom(id, game.id, game.title, ip, game.board),
            ArcadeLanRecord.read(id, 37623, data, listOf("fe80::1", ip)))
        assertEquals(ArcadeLanRoom(id, game.id, game.title, ip),
            ArcadeLanRecord.read(id, 37623, data - "board", listOf(ip)))
        assertNull(ArcadeLanRecord.fields(game.copy(players = 1), ip))
        assertNull(ArcadeLanRecord.fields(game, "127.0.0.1"))
    }

    @Test fun threeAndFourSeatCabinetsAdvertiseTheSameTwoPeerRoom() {
        val fields = requireNotNull(ArcadeLanRecord.fields(game, ip))
        for (count in 3..4) {
            val cabinet = game.copy(players = count)
            assertTrue(cabinet.supportsLan)
            assertEquals(fields, ArcadeLanRecord.fields(cabinet, ip))
        }
        assertNull(ArcadeLanRecord.fields(game.copy(players = 5), ip))
    }

    @Test fun untrustedRecordsCannotSupplyAnotherAddressOrPort() {
        assertNull(ArcadeLanRecord.read(id, 37623, data, listOf("192.168.42.2")))
        assertNull(ArcadeLanRecord.read(id, 37624, data, listOf(ip)))
        assertNull(ArcadeLanRecord.read("Other", 37623, data, listOf(ip)))
        for (host in listOf("8.8.8.8", "::1", "server.local")) {
            val record = data + ("ip" to host.encodeToByteArray())
            assertNull(ArcadeLanRecord.read(id, 37623, record, listOf(host)))
        }
    }

    @Test fun ignoresMissingFieldsInvalidHashesAndMisleadingTitles() {
        fun read(record: Map<String, ByteArray>) = ArcadeLanRecord.read(id, 37623, record, listOf(ip))
        for (key in listOf("game", "title", "ip")) assertNull(read(data - key))
        for (hash in listOf("0".repeat(63), "g".repeat(64))) {
            assertNull(read(data + ("game" to hash.encodeToByteArray())))
        }
        assertNull(read(data + ("title" to byteArrayOf(0xff.toByte()))))
        assertNull(read(data + ("board" to byteArrayOf(0xff.toByte()))))
        for (title in listOf(" ", "a\nb", "abc\u202edef", "a".repeat(49))) {
            assertNull(read(data + ("title" to title.encodeToByteArray())))
            assertNull(read(data + ("board" to title.encodeToByteArray())))
            assertNull(ArcadeLanRecord.fields(game.copy(board = title), ip))
        }
    }

    @Test fun occupiedCabinetsHaveNoLegacySeatAndKeepTheirIdentityAcrossTransitions() {
        val legacy = Regex("Lunet-1-[0-9a-f]{16}")
        val open = requireNotNull(ArcadeLanRecord.read(id, 37623, data, listOf(ip)))
        assertTrue(legacy.matches(ArcadeLanRecord.serviceName(id, ArcadeOccupancy.OPEN)))
        val occupied = listOf(ArcadeOccupancy.PREPARING, ArcadeOccupancy.PLAYING).map { phase ->
            val service = ArcadeLanRecord.serviceName(id, phase)
            assertFalse(legacy.matches(service))
            assertTrue(ArcadeLanRecord.validId(service))
            assertNull(ArcadeLanRecord.read(service, 37623, data - "board", listOf(ip)))
            val room = requireNotNull(ArcadeLanRecord.read(service, 37623, data, listOf(ip)))
            assertEquals(open.copy(occupancy = phase), room)
            assertFalse(room.open)
            room
        }
        val (ready, playing) = occupied
        val other = open.copy(id = ArcadeLanRecord.newId(), address = "192.168.42.4")
        assertEquals(listOf(ready, other), ArcadeLanRecord.cabinets(listOf(open, other, ready)))
        assertEquals(listOf(playing), ArcadeLanRecord.cabinets(listOf(playing, ready, open)))
        assertEquals(listOf(open), ArcadeLanRecord.cabinets(listOf(open)))
        val bad = id.replace("Lunet-1-", "Lunet-2-pending-")
        assertFalse(ArcadeLanRecord.validId(bad))
        assertNull(ArcadeLanRecord.read(bad, 37623, data, listOf(ip)))
    }

    @Test fun longTitlesStayWithinOneTxtFieldWithoutSplittingSurrogatePairs() {
        val title = "🎮".repeat(60)
        val fields = requireNotNull(ArcadeLanRecord.fields(game.copy(title = title), ip))
        val clipped = requireNotNull(fields["title"])
        assertTrue("title=$clipped".encodeToByteArray().size <= 255)
        assertEquals("🎮".repeat(48), clipped)
    }
}
