package com.langame.lunet

import java.io.File
import java.io.IOException
import java.io.InputStream
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

class ArcadeLibraryTest {
    @get:Rule val files = TemporaryFolder()
    private val root get() = files.root
    private val games get() = ArcadeLibrary.gamesDirectory(root)
    private val info = """{"title":"测试游戏","board":"Test board","players":2,"buttons":6}"""

    private fun game(name: String, data: String, inspect: (String) -> String = { info }) =
        ArcadeLibrary.importFile(root, name, data.byteInputStream(), inspect) { error("Unexpected firmware") }

    @Test fun directionOnlyCabinetReopensWithoutActionKeys() {
        val game = checkNotNull(game("maze.zip", "maze") { info.replace(":6}", ":0}") }.game)
        assertEquals(0, game.buttons)
        assertEquals(game, ArcadeLibrary.find(root, game.id))
    }

    @Test fun importedCabinetsPreserveUpToFourSeatsAndRejectInvalidCounts() {
        fun withSeats(count: Long) = game("seats$count.zip", "cabinet$count") {
            info.replace("\"players\":2", "\"players\":$count")
        }
        for (count in 1L..4L) {
            val item = checkNotNull(withSeats(count).game)
            assertEquals(count.toInt(), ArcadeLibrary.find(root, item.id)?.players)
        }
        for (count in listOf(-1L, 0L, 5L, 4_294_967_297L)) {
            assertThrows(IllegalStateException::class.java) { withSeats(count) }
        }
        assertEquals(listOf(1, 2, 3, 4), ArcadeLibrary.list(root).map { it.players }.sorted())
    }

    @Test fun preservedSetNamesAndContentIdentitySurviveReopening() {
        val first = game("Sample.ZIP", "abc") { path ->
            assertEquals(File(root, "arcade/games/sample.zip").absolutePath, path)
            assertEquals("abc", File(path).readText())
            info
        }
        assertTrue(first.added)
        val item = checkNotNull(first.game)
        assertEquals("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad", item.id)
        assertEquals("测试游戏", item.title)
        assertEquals("Test board", item.board)
        assertEquals(6, item.buttons)
        assertEquals(2, item.players)
        assertEquals(item, ArcadeLibrary.find(root, item.id))
        val duplicate = game("different.zip", "abc") { error("Duplicate inspected twice") }
        assertFalse(duplicate.added)
        assertEquals(item, duplicate.game)
        assertEquals(listOf(item), ArcadeLibrary.list(root))
        assertEquals(listOf("sample.zip"), games.list()!!.toList())
        assertNull(ArcadeLibrary.find(root, "../games/sample.zip"))
    }

    @Test fun conflictsNeverOverwriteExistingMediaOrDiscardItsIndexEntry() {
        val first = game("sample.lgarc", "keep")
        assertThrows(IllegalArgumentException::class.java) { game("SAMPLE.LGARC", "replace") }
        assertEquals("keep", File(games, "sample.lgarc").readText())
        assertEquals(listOf(first.game), ArcadeLibrary.list(root))
    }

    @Test fun onlyValidatedFirmwareIsPublishedAndAvailableAtInspection() {
        for (name in listOf("qsound.zip", "dl-1425.bin", "aes.zip", "neogeo.zip", "pgm.zip")) {
            assertTrue(ArcadeLibrary.isFirmware(name.uppercase()))
            val result = ArcadeLibrary.importFile(root, name.uppercase(), name.byteInputStream(),
                { error("A companion is not a game") }) { path ->
                assertEquals(name, File(path).name)
                assertEquals(name, File(path).readText())
            }
            assertTrue(result.added)
            assertNull(result.game)
        }
        assertTrue(ArcadeLibrary.list(root).isEmpty())
        game("valid.zip", "archive") { path ->
            assertEquals("qsound.zip", File(File(path).parent, "qsound.zip").readText())
            assertEquals("pgm.zip", File(File(path).parent, "pgm.zip").readText())
            info
        }
        assertEquals(1, ArcadeLibrary.list(root).size)
        assertThrows(IllegalArgumentException::class.java) {
            ArcadeLibrary.importFile(root, "aes.zip", "new".byteInputStream(), { info }) {}
        }
        assertEquals("aes.zip", File(games, "aes.zip").readText())
    }

    @Test fun rejectedGameCannotRemoveOrReplacePgmFirmware() {
        fun firmware(data: String) = ArcadeLibrary.importFile(root, "PGM.ZIP", data.byteInputStream(),
            { error("A companion is not a game") }) { path -> check(File(path).readText() == "valid") }

        assertThrows(IllegalStateException::class.java) { firmware("invalid") }
        assertFalse(File(games, "pgm.zip").exists())
        assertTrue(firmware("valid").added)
        assertFalse(firmware("valid").added)
        assertThrows(IllegalStateException::class.java) {
            game("unsupported.zip", "game") { error("Unsupported cartridge") }
        }
        assertThrows(IllegalArgumentException::class.java) { firmware("replacement") }
        assertEquals(listOf("pgm.zip"), games.list()!!.toList())
        assertEquals("valid", File(games, "pgm.zip").readText())
        assertTrue(ArcadeLibrary.list(root).isEmpty())
    }

    @Test fun corruptFirmwareAndOversizedFilesCannotOccupyReservedNames() {
        assertThrows(IllegalStateException::class.java) {
            ArcadeLibrary.importFile(root, "qsound.zip", "bad".byteInputStream(), { info }) { error("Bad firmware") }
        }
        assertThrows(IllegalArgumentException::class.java) {
            ArcadeLibrary.importFile(root, "dl-1425.bin", ByteArray(0x6001).inputStream(), { info }) {}
        }
        assertThrows(IllegalArgumentException::class.java) {
            game("oversize.lgarc", "a".repeat(256 * 1024 + 65))
        }
        assertTrue(games.list()!!.isEmpty())
    }

    @Test fun malformedNamesAndInvalidMetadataCannotCreateAnEntry() {
        for (name in listOf("../bad.zip", "bad\\set.zip", ".hidden.zip", "x:bad.zip", "bad\n.zip",
            "bad\u0000name.zip", "", "random.bin", "random.exe", "x".repeat(252) + ".zip")) {
            assertThrows(IllegalArgumentException::class.java) { game(name, "data") }
        }
        for (bad in listOf("{}", "bad", info.replace(":6", ":7"), info.replace(":2", ":0"))) {
            assertThrows(IllegalStateException::class.java) { game("bad.zip", "data") { bad } }
        }
        assertThrows(IllegalStateException::class.java) { game("bad.zip", "bad") { error("No matching board") } }
        assertTrue(games.list()!!.isEmpty())
        assertTrue(ArcadeLibrary.list(root).isEmpty())
    }

    @Test fun interruptedCopyLeavesNoPartialImportAndExistingBytesSurviveInspectionFailure() {
        val broken = object : InputStream() {
            override fun read(): Int = throw IOException("offline")
        }
        assertThrows(IOException::class.java) {
            ArcadeLibrary.importFile(root, "broken.zip", broken, { info }) {}
        }
        assertTrue(games.list()!!.isEmpty())
        assertFalse(File(root, "arcade").list()!!.any { it.startsWith(".import-") })
        val existing = File(games, "kept.zip").apply { writeText("original") }
        assertThrows(IllegalStateException::class.java) { game(existing.name, "original") { error("Missing firmware") } }
        assertEquals("original", existing.readText())
        assertTrue(game(existing.name, "original").added)
        assertEquals(1, ArcadeLibrary.list(root).size)
    }
}
