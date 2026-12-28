package com.langame.lunet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import java.io.File

class StorageVolumesTest {
    @get:Rule val tmp = TemporaryFolder()

    private fun volume(id: String, free: Long = 10L shl 30, removable: Boolean = id != StorageVolumes.PRIMARY) =
        StorageVolumes.Volume(id, StorageLocationText.label(id, removable, null), File("/storage/$id/Android/data/p/files"), removable, free, 64L shl 30)

    @Test
    fun volumeIdsComeFromTheStoragePath() {
        assertEquals(StorageVolumes.PRIMARY, StorageVolumes.idOf(File("/storage/emulated/0/Android/data/com.langame.lunet/files")))
        assertEquals("1A2B-3C4D", StorageVolumes.idOf(File("/storage/1A2B-3C4D/Android/data/com.langame.lunet/files")))
        assertNull(StorageVolumes.idOf(File("/data/user/0/com.langame.lunet/files")))
        assertNull(StorageVolumes.idOf(File("/storage/1A2B-3C4D/Download")))
    }

    @Test
    fun aRemovedCardFallsBackToThePhoneStorageAndKeepsTheChoice() {
        val phone = volume(StorageVolumes.PRIMARY)
        val card = volume("1A2B-3C4D")
        assertEquals(phone, StorageVolumes.effective(null, listOf(phone, card)))
        assertEquals(card, StorageVolumes.effective("1A2B-3C4D", listOf(phone, card)))
        assertFalse(StorageVolumes.fellBack("1A2B-3C4D", listOf(phone, card)))
        // Card pulled: the import goes to the phone; the choice itself is not rewritten.
        assertEquals(phone, StorageVolumes.effective("1A2B-3C4D", listOf(phone)))
        assertTrue(StorageVolumes.fellBack("1A2B-3C4D", listOf(phone)))
        assertFalse(StorageVolumes.fellBack(null, listOf(phone)))
        assertFalse(StorageVolumes.fellBack(StorageVolumes.PRIMARY, listOf(phone)))
        assertEquals(card, StorageVolumes.effective(StorageVolumes.PRIMARY, listOf(card)))
        assertNull(StorageVolumes.effective(null, emptyList()))
    }

    @Test
    fun siblingVolumesAreDerivedFromThePrimaryPath() {
        val storage = tmp.newFolder("storage")
        listOf("emulated", "self", "1A2B-3C4D", "ABCD-0001", ".hidden").forEach { File(storage, it).mkdirs() }
        val primary = File(storage, "emulated/0/Android/data/com.langame.lunet/files")
        val siblings = StorageVolumes.siblingFilesDirs(primary, storage)
        assertEquals(listOf(
            File(storage, "1A2B-3C4D/Android/data/com.langame.lunet/files"),
            File(storage, "ABCD-0001/Android/data/com.langame.lunet/files"),
        ), siblings)
        assertEquals(siblings.map { File(it, "games") }, StorageVolumes.libraryRoots("games", primary, storage))
        assertEquals(emptyList<File>(), StorageVolumes.siblingFilesDirs(null, storage))
        assertEquals(emptyList<File>(), StorageVolumes.siblingFilesDirs(File("/data/user/0/p/files"), storage))
        assertEquals(emptyList<File>(), StorageVolumes.siblingFilesDirs(primary, File(storage, "missing")))
    }

    @Test
    fun theLibraryScanAddsOtherVolumesBeforeThePrimaryExternalDir() {
        // Off-device there is no /storage: the candidates stay filesDir then external, as before.
        val files = tmp.newFolder("files")
        val external = tmp.newFolder("external")
        assertEquals(listOf(File(files, "games"), File(external, "games")),
            TitleLibraryLocations.candidates(TitleSource.Local, files, external))
        assertEquals(listOf(File(files, "epic")), TitleLibraryLocations.candidates(TitleSource.Epic, files, null))
    }

    @Test
    fun lowSpaceIsJudgedOnTheChosenCard() {
        assertNull(StorageLocationText.lowSpace(volume(StorageVolumes.PRIMARY, free = 1L shl 20)))
        assertNull(StorageLocationText.lowSpace(volume("1A2B-3C4D", free = 10L shl 30)))
        val low = StorageLocationText.lowSpace(volume("1A2B-3C4D", free = 1L shl 30))
        assertNotNull(low)
        assertTrue(low!!.contains("SD 卡（1A2B-3C4D）") && low.contains(LowSpace.title(LowSpace.Level.Low)))
        val critical = StorageLocationText.lowSpace(volume("1A2B-3C4D", free = 100L shl 20))!!
        assertTrue(critical.contains(LowSpace.title(LowSpace.Level.Critical)))
    }

    @Test
    fun theWordingSaysWhatStaysWhere() {
        val about = StorageLocationText.ABOUT.joinToString("\n")
        listOf("已经导入的游戏留在原处", "不会搬迁", "存档和 Wine 前缀始终留在手机内部存储", "改回手机存储", "慢")
            .forEach { assertTrue(it, about.contains(it)) }
        assertEquals("手机存储", StorageLocationText.label(StorageVolumes.PRIMARY, false, "Internal shared storage"))
        assertEquals("SanDisk", StorageLocationText.label("1A2B-3C4D", true, "SanDisk"))
        assertEquals("SD 卡（1A2B-3C4D）", StorageLocationText.label("1A2B-3C4D", true, null))
        assertTrue(StorageLocationText.fellBack("1A2B-3C4D").contains("手机存储"))
    }

    @Test
    fun withTheDeveloperSwitchOffImportsAlwaysUseThePhoneStorage() {
        val phone = volume(StorageVolumes.PRIMARY)
        val card = volume("1A2B-3C4D")
        assertEquals(phone, StorageVolumes.effective("1A2B-3C4D", listOf(phone, card), enabled = false))
        assertEquals(card, StorageVolumes.effective("1A2B-3C4D", listOf(phone, card), enabled = true))
        assertEquals(phone, StorageVolumes.effective(null, listOf(phone, card), enabled = false))
        assertTrue(StorageLocationText.labDescription(false).contains("手机存储"))
        assertTrue(StorageLocationText.labDescription(true).contains("已导入的游戏不动"))
        assertEquals("开发者 / 实验", StorageLocationText.LAB_SECTION)
        assertTrue(StorageLocationText.LAB_SWITCH.contains("实验"))
    }

    @Test
    fun duplicatesAreLookedUpOnEveryVolumeButTheTarget() {
        val storage = tmp.newFolder("storage")
        val primary = File(storage, "emulated/0/Android/data/p/files")
        val card = File(storage, "1A2B-3C4D/Android/data/p/files")
        File(storage, "ABCD-0001").mkdirs() // a volume without our library dir
        File(primary, "games/Hades").mkdirs()
        File(card, "games/Celeste").mkdirs()
        File(card, "epic").mkdirs()
        // Import goes to the card: only the phone's library is "elsewhere".
        val toCard = StorageVolumes.otherLibraries("games", primary, File(card, "games"), storage)
        assertEquals(listOf(File(primary, "games")), toCard)
        assertEquals(File(primary, "games/Hades"), StorageVolumes.localCopy("Hades", toCard))
        assertNull(StorageVolumes.localCopy("Celeste", toCard))
        // Import goes to the phone: the card's library is checked.
        val toPhone = StorageVolumes.otherLibraries("games", primary, File(primary, "games"), storage)
        assertEquals(listOf(File(card, "games")), toPhone)
        assertEquals(File(card, "games/Celeste"), StorageVolumes.localCopy("Celeste", toPhone))
        assertEquals(listOf(File(card, "epic")), StorageVolumes.otherLibraries("epic", primary, null, storage))
        val cardEpic = File(card, "epic")
        val epic = StorageVolumes.epicCopies(listOf(File(primary, "epic"), cardEpic)) { dir ->
            if (dir == cardEpic) listOf(manifest("Fortnite"), manifest("Hades"), manifest("")) else throw IllegalStateException("unreadable")
        }
        assertEquals(mapOf(
            "Fortnite" to StorageVolumes.EpicCopy(cardEpic, cardEpic),
            "Hades" to StorageVolumes.EpicCopy(cardEpic, cardEpic),
        ), epic)
    }

    private fun manifest(app: String, location: String = "", folder: String = "") =
        EpicManifest(app, location, folder, incomplete = false, isTitle = true)

    @Test
    fun anEpicDuplicatePointsAtTheGameFolderWhenTheManifestAllowsIt() {
        val storage = tmp.newFolder("storage")
        val epic = File(storage, "1A2B-3C4D/Android/data/p/files/epic").apply { mkdirs() }
        val game = File(epic, "Fortnite").apply { mkdirs() }
        // Absolute InstallLocation on the same volume, existing: used as is.
        assertEquals(game, StorageVolumes.epicInstallDir(epic, manifest("F", game.absolutePath)))
        val other = File(storage, "1A2B-3C4D/Games/Fortnite").apply { mkdirs() }
        assertEquals(other, StorageVolumes.epicInstallDir(epic, manifest("F", other.absolutePath)))
        // Another volume, a missing folder, an escape with "..", or a relative path: not trusted.
        val elsewhere = File(storage, "ABCD-0001/Other").apply { mkdirs() }
        assertEquals(epic, StorageVolumes.epicInstallDir(epic, manifest("F", elsewhere.absolutePath)))
        assertEquals(epic, StorageVolumes.epicInstallDir(epic, manifest("F", File(epic, "Missing").absolutePath)))
        assertEquals(epic, StorageVolumes.epicInstallDir(epic, manifest("F", File(epic, "../../../../../../ABCD-0001/Other").path)))
        assertEquals(epic, StorageVolumes.epicInstallDir(epic, manifest("F", "Games/Other")))
        assertEquals(epic, StorageVolumes.epicInstallDir(epic, manifest("F", "")))
        // Untrusted, but its last part names the copied folder: the Rust resolution still finds it.
        assertEquals(game, StorageVolumes.epicInstallDir(epic, manifest("F", File(storage, "ABCD-0001/Fortnite").absolutePath)))
        // A PC manifest (C:\…\Fortnite) still finds the copied folder the way Rust resolves it.
        assertEquals(game, StorageVolumes.epicInstallDir(epic, manifest("F", "Q:\\Epic Games\\Fortnite")))
        assertEquals(game, StorageVolumes.epicInstallDir(epic, manifest("F", "Q:\\Epic Games\\Gone", folder = "Fortnite")))
    }

    @Test
    fun epicManifestsAreReadFromTheManifestsFolder() {
        val epic = tmp.newFolder("epic")
        val dir = File(epic, LocalGameImports.EPIC_MANIFESTS).apply { mkdirs() }
        File(dir, "a.item").writeText("\uFEFFok:Fortnite")
        File(dir, "b.ITEM").writeText("ok:Hades")
        File(dir, "c.item").writeText("broken")
        File(dir, "d.txt").writeText("ok:Ignored")
        val parse = { text: String -> require(text.startsWith("ok:")); manifest(text.removePrefix("ok:")) }
        assertEquals(setOf("Fortnite", "Hades"), StorageVolumes.epicManifests(epic, parse).map { it.appName }.toSet())
        assertEquals(emptyList<EpicManifest>(), StorageVolumes.epicManifests(File(epic, "none"), parse))
    }
}
