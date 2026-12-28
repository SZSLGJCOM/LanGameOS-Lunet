package com.langame.lunet

import java.io.File
import java.nio.file.Files
import org.junit.After
import org.junit.Assert.*
import org.junit.Test

class GameCheckpointTest {
    private val tmp = Files.createTempDirectory("lunet-checkpoint-").toFile().canonicalFile
    private val components = File(tmp, "components")
    private val root = File(components, "prefixes/steam")
    private val folder = "drive_c/users/steamuser/Saved Games/Game"
    private val saves = File(root, folder).apply { mkdirs() }
    private val slot = File(saves, "slot 1.sav").apply { writeText("level 1") }
    private val game = GameCheckpoint.Binding("570", TransferTitle("steam", "570"), "steam", folder)
    private val store = GameCheckpoint(tmp)

    @After fun clean() { tmp.deleteRecursively() }

    private fun <T> access(binding: GameCheckpoint.Binding = game, target: GameCheckpoint = store,
                           live: Boolean = false, separate: Boolean = false,
                           action: GameCheckpoint.Access.() -> T) =
        target.access(tmp, binding, { live }, { separate }, components, tmp, action)

    // A process disappearing cannot execute the ordinary Exception rollback.
    private class PowerCut : Error()

    private fun interruptedImport(cut: Int, binding: GameCheckpoint.Binding = game): File {
        val staging = Files.createTempDirectory(tmp.toPath(), "incoming-").toFile()
        val entries = listOf(slot.name, "added.sav", "slot 2.sav").mapIndexed { i, name ->
            val path = "$folder/$name"
            val file = File(staging, "prefix/$path").apply { parentFile?.mkdirs(); writeText("incoming $i") }
            SaveFile(SaveRoot.Prefix, path, file)
        }
        val targetRoot = File(components, "prefixes/${binding.prefix}")
        val title = binding.title
        val incoming = SaveArchive.snapshot(title.source, title.id, "incoming", entries, 10)
        val backup = File(tmp, "save-backups/${binding.profile}-${binding.key}/${binding.prefix}/import-$cut")
        var count = 0
        RuntimeDataLease.acquire(tmp).use {
            assertThrows(PowerCut::class.java) {
                SaveArchive.apply(incoming, staging, mapOf(SaveRoot.Prefix to targetRoot), title.source, title.id, false, backup) {
                    if (++count == cut) throw PowerCut()
                }
            }
        }
        assertEquals(cut, count)
        assertEquals("incoming 0", File(targetRoot, "$folder/${slot.name}").readText())
        staging.deleteRecursively() // A restart cannot rely on the cache surviving.
        return backup
    }

    @Test fun interruptionAfterAnyMoveRestoresTheOriginalSetOnReopen() {
        val second = File(saves, "slot 2.sav").apply { writeText("level 2") }
        val untouched = File(saves, "other.sav").apply { writeText("untouched") }
        access { bind(); create() }
        for (cut in 1..3) {
            val backup = interruptedImport(cut)
            assertThrows(IllegalStateException::class.java) { access(live = true) { preview() } }
            assertEquals("incoming 0", slot.readText())
            val reopened = GameCheckpoint(tmp)
            val preview = access(target = reopened) { preview() }
            assertEquals(3, preview.existing.size)
            assertEquals("level 1", slot.readText())
            assertEquals("level 2", second.readText())
            assertEquals("untouched", untouched.readText())
            assertFalse(File(saves, "added.sav").exists())
            assertEquals("level 1", File(backup, "prefix/$folder/${slot.name}").readText())
            assertEquals(preview, access(target = GameCheckpoint(tmp)) { preview() })
        }
    }

    @Test fun offlineEditOrDamagedBackupStopsTheWholeRecovery() {
        val second = File(saves, "slot 2.sav").apply { writeText("level 2") }
        access { bind(); create() }
        val backup = interruptedImport(3)
        second.writeText("new player save")
        assertThrows(IllegalStateException::class.java) { access(target = GameCheckpoint(tmp)) { preview() } }
        assertEquals("new player save", second.readText())
        assertEquals("incoming 0", slot.readText())
        assertEquals("incoming 1", File(saves, "added.sav").readText())
        second.writeText("incoming 2")
        File(backup, "prefix/$folder/${second.name}").writeText("damaged")
        assertThrows(IllegalStateException::class.java) { access(target = GameCheckpoint(tmp)) { preview() } }
        assertEquals("incoming 0", slot.readText())
        assertEquals("incoming 2", second.readText())
    }

    @Test fun interruptedFirstImportKeepsTheNewFilesOutsideTheLiveSaves() {
        access { bind(); create() }
        assertTrue(slot.delete())
        val backup = interruptedImport(2)
        val empty = access(target = GameCheckpoint(tmp)) { preview() }
        assertTrue(empty.existing.isEmpty())
        assertFalse(slot.exists())
        assertFalse(File(saves, "added.sav").exists())
        assertEquals(setOf("incoming 0", "incoming 1"), backup.listFiles()!!.map { it.readText() }.toSet())
    }

    @Test fun normalLaunchRecoversUnboundSavesOnlyWhileHoldingTheLease() {
        val launch = requireNotNull(LaunchSaveRecovery.forGame(game.key, null))
        launch.prepare(tmp, components, { error("No pending work") }) { error("No config needed") }
        interruptedImport(2)
        assertThrows(IllegalStateException::class.java) { launch.requireReady(tmp) }
        RuntimeDataLease.acquire(tmp).use {
            assertThrows(RuntimeDataLease.Busy::class.java) { launch.prepare(tmp, components, { false }) { false } }
        }
        assertThrows(IllegalStateException::class.java) { launch.prepare(tmp, components, { true }) { false } }
        assertThrows(IllegalStateException::class.java) { launch.prepare(tmp, components, { false }) { true } }
        assertEquals("incoming 0", slot.readText())
        launch.prepare(tmp, components, { false }) {
            assertThrows(RuntimeDataLease.Busy::class.java) { RuntimeDataLease.acquire(tmp) }
            false
        }
        launch.requireReady(tmp)
        assertEquals("level 1", slot.readText())
        assertFalse(File(saves, "added.sav").exists())
        assertNull(store.binding(game.key))
    }

    @Test fun changedLocalSaveBlocksBothLaunchChecksAndPreservesTheWholeSet() {
        interruptedImport(2)
        File(saves, "added.sav").writeText("player change")
        val launch = requireNotNull(LaunchSaveRecovery.forGame(game.key, null))
        assertThrows(IllegalStateException::class.java) { launch.prepare(tmp, components, { false }) { false } }
        assertThrows(IllegalStateException::class.java) { launch.requireReady(tmp) }
        assertEquals("incoming 0", slot.readText())
        assertEquals("player change", File(saves, "added.sav").readText())
        requireNotNull(LaunchSaveRecovery.forGame("571", null)).requireReady(tmp)
    }

    @Test fun localOnlyEpicLaunchChecksTheExactInstallationAndSeparatePrefix() {
        val direct = DirectTitle(TitleSource.Epic, File(tmp, "games"), "Title")
        val target = requireNotNull(LaunchSaveRecovery.forGame(null, direct))
        val binding = GameCheckpoint.Binding(target.key, TransferTitle.of(target.key, direct)!!,
            "vkcube.games/${target.key}", folder)
        val isolated = File(components, "prefixes/${binding.prefix}/$folder").apply { mkdirs() }
        val saved = File(isolated, slot.name).apply { writeText("isolated") }
        interruptedImport(2, binding)
        val other = direct.copy(libraryDir = File(tmp, "other"))
        requireNotNull(LaunchSaveRecovery.forGame(null, other)).requireReady(tmp)
        assertNull(LaunchSaveRecovery.forGame(null, direct.copy(epicTicket = "install-example")))
        val cloud = direct.copy(epicTicket = EpicClientAction.CLOUD_TICKET + "example")
        assertFalse(cloud.useSaveMirror)
        assertTrue(requireNotNull(LaunchSaveRecovery.forGame(null, cloud)).pending(tmp))
        assertThrows(IllegalStateException::class.java) { target.requireReady(tmp) }
        target.prepare(tmp, components, { false }) { true }
        target.requireReady(tmp)
        assertEquals("isolated", saved.readText())
        assertEquals("level 1", slot.readText())
        assertFalse(File(isolated, "added.sav").exists())
    }

    @Test fun exitPointSurvivesRestartAndRestoreBacksUpOriginalBytes() {
        access { bind() }
        val ticket = store.requestExit(game)
        val saved = access { create(ticket) }
        slot.writeText("level 2")
        val other = File(saves, "other.sav").apply { writeText("untouched") }
        val reopened = GameCheckpoint(tmp)
        assertEquals(game, reopened.binding("570"))
        val prompt = access(target = reopened) { preview() }
        assertEquals(saved, prompt.point)
        assertEquals(1, prompt.existing.size)
        assertEquals("level 2", slot.readText())
        val applied = access(target = reopened) { restore(prompt) }
        assertEquals("level 1", slot.readText())
        assertEquals("untouched", other.readText())
        assertEquals(1, applied.backedUp)
        val backup = requireNotNull(applied.backupDir)
        assertEquals(File(tmp, "save-backups/steam-570/steam"), backup.parentFile)
        assertEquals("level 2", File(backup, "prefix/$folder/slot 1.sav").readText())
        val originals = SaveManifest.decode(File(backup, SaveManifest.FILE).readText())!!
        SaveTransfer.validate(originals, game.title)
        assertEquals(prompt.existing, originals.entries)
        assertFalse(tmp.list()!!.any { it.startsWith("checkpoint-") })
    }

    @Test fun liveOrStoppingGuestCannotBeReadOrRestored() {
        access { bind() }
        val ticket = store.requestExit(game)
        assertThrows(IllegalStateException::class.java) { access(live = true) { create(ticket) } }
        RuntimeDataLease.acquire(tmp).use {
            assertThrows(RuntimeDataLease.Busy::class.java) { access { create(ticket) } }
        }
        assertFalse(store.exists(game))
        access { create(ticket) }
        val prompt = access { preview() }
        assertThrows(IllegalStateException::class.java) { access(live = true) { preview() } }
        slot.writeText("changed")
        RuntimeDataLease.acquire(tmp).use {
            assertThrows(RuntimeDataLease.Busy::class.java) { access { restore(prompt) } }
        }
        assertEquals("changed", slot.readText())
    }

    @Test fun noCaptureOnNewSessionReplayOrSwitchedBinding() {
        access { bind() }
        val expired = store.requestExit(game)
        store.invalidateExit()
        assertThrows(IllegalStateException::class.java) { access { create(expired) } }
        val oneUse = store.requestExit(game)
        access { create(oneUse) }
        assertThrows(IllegalStateException::class.java) { access { create(oneUse) } }
        val previousFolder = store.requestExit(game)
        store.unbind(game)
        val other = game.copy(folder = folder + "2")
        File(root, other.folder).mkdirs()
        access(other) { bind() }
        assertThrows(IllegalStateException::class.java) { access(other) { create(previousFolder) } }
        assertThrows(IllegalStateException::class.java) { access { preview() } }
        assertFalse(store.exists(other))
        store.unbind(other)
        access { bind() }
        assertEquals(1, access { preview() }.point.entries.size)
    }

    @Test fun sameSizeLocalEditAndChangedPointBothInvalidateConfirmation() {
        access { bind(); create() }
        slot.writeText("level 2")
        val prompt = access { preview() }
        slot.writeText("level 3")
        assertThrows(IllegalArgumentException::class.java) { access { restore(prompt) } }
        assertEquals("level 3", slot.readText())
        access { create() }
        slot.writeText("level 2")
        assertThrows(IllegalArgumentException::class.java) { access { restore(prompt) } }
        assertEquals("level 2", slot.readText())
        assertFalse(File(tmp, "save-backups").exists())
    }

    @Test fun refusesWrongInstallPrefixAndFolder() {
        assertThrows(IllegalArgumentException::class.java) { game.copy(key = "571") }
        assertThrows(IllegalArgumentException::class.java) { game.copy(prefix = "steam.games/571") }
        assertThrows(IllegalArgumentException::class.java) { game.copy(folder = "../other") }
        assertThrows(IllegalArgumentException::class.java) { game.copy(folder = "drive_c/users") }
        assertThrows(IllegalArgumentException::class.java) { game.copy(folder = "drive_c/users/steamuser/Saved Games") }
        assertThrows(IllegalArgumentException::class.java) { game.copy(folder = "$folder\tother") }
        assertThrows(IllegalArgumentException::class.java) { store.binding("../570") }
        assertThrows(IllegalArgumentException::class.java) { access(separate = true) { bind() } }
        access { bind() }
        val point = access { create() }
        assertThrows(IllegalArgumentException::class.java) { game.checkManifest(point.copy(gameId = "571")) }
        assertThrows(IllegalArgumentException::class.java) { game.checkManifest(point.copy(title = "other prefix")) }
        val renamed = point.entries.single().copy(path = folder + "2/slot.sav")
        assertThrows(IllegalArgumentException::class.java) { game.checkManifest(point.copy(entries = listOf(renamed))) }
    }

    @Test fun directLaunchIsBoundToInstallAsWellAsVendorId() {
        val direct = DirectTitle(TitleSource.Local, File(tmp, "games"), "Game")
        val key = direct.settingsKey()
        val title = TransferTitle.of(key, direct)!!
        val binding = GameCheckpoint.Binding(key, title, "vkcube.games/$key", folder)
        val path = File(components, "prefixes/vkcube.games/$key/$folder").apply { mkdirs() }
        File(path, "slot.sav").writeText("level 5")
        access(binding, separate = true) { bind(); create() }
        val second = direct.copy(libraryDir = File(tmp, "another"))
        assertEquals(title, TransferTitle.of(second.settingsKey(), second))
        assertNull(store.binding(second.settingsKey()))
        assertTrue(store.exists(binding))
        assertNull(store.binding(game.key))
    }

    @Test fun emptyDirectoryOrExecutableCannotReplaceLastGoodPoint() {
        access { bind(); create() }
        assertTrue(slot.delete())
        assertThrows(IllegalArgumentException::class.java) { access { create() } }
        File(saves, "bad.exe").writeText("blocked")
        assertThrows(IllegalArgumentException::class.java) { access { create() } }
        val checked = access { preview() }
        assertEquals(0, checked.existing.size)
        val result = access { restore(checked) }
        assertEquals(0, result.backedUp)
        assertEquals("level 1", slot.readText())
    }

    @Test fun anUnrepresentableSaveCannotReplaceThePreviousCompleteCheckpoint() {
        val previous = access { bind(); create() }
        slot.writeText("level 2")
        val longName = File(saves, "x".repeat(201)).apply { writeText("another slot") }
        assertThrows(IllegalArgumentException::class.java) { access { create() } }
        val preview = access { preview() }
        assertEquals(previous, preview.point)
        access { restore(preview) }
        assertEquals("level 1", slot.readText())
        assertEquals("another slot", longName.readText())
    }

    @Test fun parentFileBlocksRestoreBeforeAnySlotIsOverwritten() {
        val subdir = File(saves, "sub").apply { mkdir() }
        val nested = File(subdir, "profile.sav").apply { writeText("profile") }
        access { bind(); create() }
        slot.writeText("level 2")
        val confirmed = access { preview() }
        assertTrue(nested.delete())
        assertTrue(subdir.delete())
        subdir.writeText("local file")
        assertThrows(IllegalArgumentException::class.java) { access { preview() } }
        assertThrows(IllegalArgumentException::class.java) { access { restore(confirmed) } }
        assertEquals("level 2", slot.readText())
        assertEquals("local file", subdir.readText())
        assertFalse(File(tmp, "save-backups").exists())
    }

    @Test fun damagedArchiveAfterPreviewDoesNotOverwriteSave() {
        access { bind(); create() }
        slot.writeText("level 2")
        val checked = access { preview() }
        tmp.walkTopDown().single { it.extension == "zip" }.writeBytes(byteArrayOf(1, 2))
        assertThrows(IllegalArgumentException::class.java) { access { restore(checked) } }
        assertEquals("level 2", slot.readText())
        assertFalse(tmp.list()!!.any { it.startsWith("checkpoint-") })
    }
}
