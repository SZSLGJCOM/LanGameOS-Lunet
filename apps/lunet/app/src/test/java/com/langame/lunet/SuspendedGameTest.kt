package com.langame.lunet

import java.io.File
import java.nio.file.Files
import org.junit.After
import org.junit.Assert.*
import org.junit.Test

class SuspendedGameTest {
    private val directory = Files.createTempDirectory("lunet-suspend-").toFile()
    private val library = File(directory, "Station A")
    private val other = File(directory, "Station B")

    @After fun cleanup() { directory.deleteRecursively() }

    @Test fun restartUsesOnlyTheMatchingSteamLibraryAndPreservesLaunchMode() {
        assertNull(SuspendedGame.steam(null, library, false))
        assertNull(SuspendedGame.steam("0", library, true))
        val game = SteamGame("570", "Game", steamDir = library.path)
        val second = game.copy(steamDir = other.path)
        for (direct in listOf(false, true)) {
            SuspendedGame.steam(game.appId, library, direct)!!.save(directory)
            val hint = SuspendedGame.read(directory)!!
            assertEquals(direct, hint.direct)
            assertEquals(game, hint.findSteam(listOf(second, game), other))
            assertNull(hint.findSteam(listOf(second, game.copy(installed = false)), other))
            assertNull(hint.findSteam(listOf(game, game), other))
            assertNull(hint.findSteam(listOf(game.copy(steamDir = null)), other))
            assertNotNull(hint.findSteam(listOf(game.copy(steamDir = null)), library))
        }
    }

    @Test fun newLibraryScanSuppliesTheNameAndExecutable() {
        val row = TitleRow(TitleSource.Local, library, "私有游戏", "old", launchable = true)
        val first = SuspendedGame.title(row.directTitle())
        first.save(directory)
        val data = directory.listFiles()!!.single().readText()
        assertFalse(data.contains("私有游戏") || data.contains("Station A"))
        val saved = SuspendedGame.read(directory)!!
        val updated = row.copy(title = "renamed", exe = "new.exe")
        assertEquals(updated, saved.findTitle(listOf(updated)))
        assertNull(saved.findTitle(listOf(row.copy(source = TitleSource.Epic), row.copy(libraryDir = other),
            row.copy(launchable = false), row.copy(error = "install_incomplete"))))
        val next = SuspendedGame.title(row.copy(source = TitleSource.Gog).directTitle())
        next.save(directory)
        first.forget(directory)
        assertEquals(next, SuspendedGame.read(directory))
        next.forget(directory)
        assertNull(SuspendedGame.read(directory))
    }

    @Test fun truncatedOrInjectedMarkerCannotSupplyAPath() {
        SuspendedGame.steam("570", library, true)!!.save(directory)
        val file = directory.listFiles()!!.single()
        val data = file.readText()
        for (bad in listOf(data.dropLast(1), "$data\tother.exe", "steam\t../../bin/evil\ttrue")) {
            file.writeText(bad)
            assertNull(SuspendedGame.read(directory))
        }
    }
}
