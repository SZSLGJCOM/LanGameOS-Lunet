package com.langame.lunet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import java.io.File

class SteamScanLocationsTest {
    @get:Rule val tmp = TemporaryFolder()

    @Test
    fun candidatesIncludeInternalEvenWithoutRuntimeMarker() {
        val root = tmp.newFolder("root")
        val internal = File(root, "steam")
        val ext = File(root, "ext").apply { mkdirs() }
        val external = File(ext, "steam")
        internal.mkdirs()
        external.mkdirs()
        val existing = TitleLibraryLocations.existing(TitleLibraryLocations.steam(root, ext))
        assertEquals(2, existing.size)
        assertTrue(existing.any { it == internal })
        assertTrue(existing.any { it == external })
    }

    @Test
    fun missingDirectoriesAreOmittedFromExisting() {
        val root = tmp.newFolder("missing")
        val internal = File(root, "steam")
        val ext = File(root, "ext").apply { mkdirs() }
        internal.mkdirs()
        val existing = TitleLibraryLocations.existing(TitleLibraryLocations.steam(root, ext))
        assertEquals(listOf(internal), existing)
    }

    @Test
    fun otherVolumesSitBetweenFilesDirAndThePrimaryExternalDir() {
        val storage = tmp.newFolder("storage")
        listOf("emulated", "self", "1A2B-3C4D", "ABCD-0001", ".hidden").forEach { File(storage, it).mkdirs() }
        val files = tmp.newFolder("files")
        val primary = File(storage, "emulated/0/Android/data/com.langame.lunet/files").apply { mkdirs() }
        val cardSteam = File(storage, "1A2B-3C4D/Android/data/com.langame.lunet/files/steam")
        val otherSteam = File(storage, "ABCD-0001/Android/data/com.langame.lunet/files/steam")
        cardSteam.mkdirs()
        // ABCD-0001 is mounted enough to appear under /storage, but its steam dir is absent
        // (unreadable / not yet created): it stays in candidates, and existing() skips it.
        val candidates = TitleLibraryLocations.steam(files, primary, storage)
        assertEquals(
            listOf(
                File(files, "steam"),
                cardSteam,
                otherSteam,
                File(primary, "steam"),
            ),
            candidates,
        )
        File(files, "steam").mkdirs()
        File(primary, "steam").mkdirs()
        assertEquals(
            listOf(File(files, "steam"), cardSteam, File(primary, "steam")),
            TitleLibraryLocations.existing(candidates),
        )
    }

    @Test
    fun anUnreadableStorageRootDoesNotFailTheScan() {
        val files = tmp.newFolder("files")
        val external = tmp.newFolder("external")
        val missing = File(tmp.root, "no-such-storage")
        assertEquals(
            listOf(File(files, "steam"), File(external, "steam")),
            TitleLibraryLocations.steam(files, external, missing),
        )
        // A file cannot be listed; sibling discovery returns empty, no exception.
        val notADir = tmp.newFile("not-a-dir")
        assertEquals(
            listOf(File(files, "steam"), File(external, "steam")),
            TitleLibraryLocations.steam(files, external, notADir),
        )
    }

    @Test
    fun aRepeatedAppIdKeepsTheFirstDirectory() {
        val internal = SteamGame("100", "Two", steamDir = "filesDir")
        val card = SteamGame("200", "One", steamDir = "card")
        val merged = HomeTitles.mergeSteam(listOf(internal, card, internal.copy(steamDir = "external")))
        assertEquals(listOf(card, internal), merged)
    }
}
