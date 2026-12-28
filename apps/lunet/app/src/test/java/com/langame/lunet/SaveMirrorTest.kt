package com.langame.lunet

import java.io.File
import java.io.InputStream
import java.io.OutputStream
import java.nio.file.Files
import org.junit.After
import org.junit.Assert.*
import org.junit.Test

class SaveMirrorTest {
    private val tmp = Files.createTempDirectory("lunet-mirror-").toFile().canonicalFile
    private val folder = "drive_c/users/steamuser/Saved Games/Test"
    private val game = TransferTitle("steam", "570")
    private val library = File(tmp, "shared").apply { mkdir() }
    private var corrupt = false
    private val directory = object : SaveDirectory {
        override fun names() = library.list()!!.filter { it.endsWith(".zip") }
        override fun open(name: String) = File(library, name).inputStream()
        override fun publish(name: String, write: (OutputStream) -> Unit, verify: (InputStream) -> Unit) {
            val part = File(library, "upload.tmp")
            part.outputStream().use(write)
            if (corrupt) part.writeBytes(byteArrayOf(1, 2))
            part.inputStream().use(verify)
            Files.move(part.toPath(), File(library, name).toPath())
        }
    }

    private inner class Machine(id: String) {
        val prefix = File(tmp, id).apply { mkdir() }
        val backup = File(tmp, "backups-$id")
        val saves = File(prefix, folder).apply { mkdirs() }
        val file = File(saves, "slot 1.sav")
        val agent = SaveMirror(game, folder, prefix, backup, tmp, directory)
        var base: SaveMirror.Base? = null
        fun sync(choice: SaveMirror.Choice? = null) {
            val result = agent.sync(base, choice)
            assertTrue(result.toString(), result is SaveMirror.Outcome.Done)
            base = (result as SaveMirror.Outcome.Done).base
        }
        fun conflict() = (agent.sync(base) as SaveMirror.Outcome.Conflict).state
    }

    private val a = Machine("a")
    private val b = Machine("b")
    private fun firstSync() {
        a.file.writeText("level 1")
        a.sync()
        b.sync()
        assertEquals("level 1", b.file.readText())
        assertEquals(a.base, b.base)
    }
    @After fun clean() { tmp.deleteRecursively() }

    @Test fun twoWaySavesRoundTripWithBackupsAndNoReuploadWhenUnchanged() {
        firstSync()
        b.file.writeText("level 2")
        b.sync()
        a.sync()
        assertEquals("level 2", a.file.readText())
        val original = a.backup.listFiles()!!.single()
        val info = SaveManifest.decode(File(original, SaveManifest.FILE).readText())!!
        assertEquals(game.id, info.gameId)
        assertEquals("level 1", File(original, "prefix/$folder/slot 1.sav").readText())
        a.sync()
        b.sync()
        assertEquals(2, directory.names().size)
        assertFalse(tmp.listFiles()!!.any { it.name.startsWith("sync-") })
    }

    @Test fun divergentOfflineEditsNeedAChoiceBoundToBothSnapshots() {
        firstSync()
        a.file.writeText("device A")
        a.sync()
        b.file.writeText("device B")
        val shown = b.conflict()
        val choose = SaveMirror.Choice(shown, shown.heads.single())
        b.file.writeText("late edit")
        assertTrue(b.agent.sync(b.base, choose) is SaveMirror.Outcome.Conflict)
        assertEquals("late edit", b.file.readText())
        val current = b.conflict()
        a.file.writeText("newer remote")
        a.sync()
        assertTrue(b.agent.sync(b.base, SaveMirror.Choice(current, current.heads.single())) is SaveMirror.Outcome.Conflict)
        assertEquals("late edit", b.file.readText())
        b.sync(SaveMirror.Choice(b.conflict(), null))
        a.sync()
        assertEquals("late edit", a.file.readText())
    }

    @Test fun simultaneousWritersCreateAForkWhichCanBeReconciled() {
        firstSync()
        a.file.writeText("A")
        val initial = directory.names()
        a.sync()
        val forkName = (directory.names() - initial.toSet()).single()
        val fork = File(library, forkName)
        val saved = fork.readBytes()
        assertTrue(fork.delete()) // disconnected cloud replica
        b.file.writeText("B")
        b.sync()
        fork.writeBytes(saved)
        val preview = b.agent.sync(b.base) as SaveMirror.Outcome.Conflict
        val conflict = preview.state
        assertEquals(2, conflict.heads.size)
        assertEquals(conflict.heads.toSet(), preview.versions.keys)
        assertTrue(preview.versions.values.all { it.timeMs!! > 0 && it.count == 1 && it.bytes == 1L })
        b.sync(SaveMirror.Choice(conflict, a.base!!.revision))
        assertEquals("A", b.file.readText())
        a.sync()
        assertEquals(a.base, b.base)
        assertEquals(4, directory.names().size)
    }

    @Test fun unrepresentableLocalFilePreventsPublishingAPartialRevision() {
        firstSync()
        val before = directory.names()
        a.file.writeText("new level")
        File(a.saves, "y".repeat(201)).writeText("second slot")
        assertThrows(IllegalArgumentException::class.java) { a.sync() }
        assertEquals(before, directory.names())
        assertEquals("new level", a.file.readText())
        b.sync()
        assertEquals("level 1", b.file.readText())
    }

    @Test fun aFreshDeviceMayStillDownloadIntoAMissingSaveFolder() {
        assertTrue(b.saves.delete())
        firstSync()
    }

    @Test fun incompleteUploadCannotReplaceLastGoodVersion() {
        firstSync()
        a.file.writeText("next")
        corrupt = true
        assertThrows(IllegalArgumentException::class.java) { a.sync() }
        assertEquals(1, directory.names().size)
        b.sync()
        assertEquals("level 1", b.file.readText())
    }

    @Test fun missingHistoryAndChangedCloudBytesAreRejected() {
        firstSync()
        val initial = directory.names().single()
        b.file.writeText("update")
        b.sync()
        val latest = File(library, (directory.names() - initial).single())
        File(library, initial).copyTo(latest, overwrite = true)
        assertThrows(IllegalArgumentException::class.java) { a.sync() }
        assertTrue(File(library, initial).delete())
        assertThrows(IllegalArgumentException::class.java) { a.sync() }
        assertEquals("level 1", a.file.readText())
    }

    @Test fun noAutomaticRemovalOrPostExitDownload() {
        firstSync()
        a.file.writeText("update")
        a.sync()
        assertTrue(b.agent.sync(b.base, uploadOnly = true) is SaveMirror.Outcome.Conflict)
        assertEquals("level 1", b.file.readText())
        b.sync()
        assertTrue(b.file.delete())
        b.conflict()
        assertEquals(2, directory.names().size)
    }

    @Test fun missingLocalFilesRequireConsentAndLocalOnlyFilesSurviveAMerge() {
        File(a.saves, "slot 2.sav").writeText("keep")
        firstSync()
        assertTrue(File(a.saves, "slot 2.sav").delete())
        a.file.writeText("new")
        a.sync()
        val preview = b.agent.sync(b.base) as SaveMirror.Outcome.Conflict
        assertEquals(2, preview.local.count)
        assertEquals(1, preview.versions.values.single().count)
        assertEquals("level 1", b.file.readText())
        b.sync(SaveMirror.Choice(preview.state, preview.state.heads.single()))
        assertEquals("new", b.file.readText())
        assertEquals("keep", File(b.saves, "slot 2.sav").readText())
        a.sync()
        assertEquals("keep", File(a.saves, "slot 2.sav").readText())
    }

    @Test fun fullHistoryCannotOverwriteLocalFilesBeforeRefusingAMerge() {
        firstSync()
        repeat(SaveMirror.MAX_VERSIONS - 1) { index ->
            a.file.writeText("revision $index")
            a.sync()
        }
        File(b.saves, "extra.sav").writeText("only here")
        val state = b.conflict()
        assertThrows(IllegalStateException::class.java) { b.sync(SaveMirror.Choice(state, state.heads.single())) }
        assertEquals("level 1", b.file.readText())
        assertFalse(b.backup.exists())
        assertEquals(SaveMirror.MAX_VERSIONS, directory.names().size)
    }

    @Test fun cancellationBeforePublicationLeavesNoNewVersion() {
        firstSync()
        a.file.writeText("not ready")
        val cancellable = SaveMirror(game, folder, a.prefix, a.backup, tmp, directory) {
            !File(library, "upload.tmp").exists()
        }
        assertThrows(IllegalStateException::class.java) { cancellable.sync(a.base) }
        assertEquals(1, directory.names().size)
        b.sync()
        assertEquals("level 1", b.file.readText())
    }

    @Test fun cancellationDuringMultiFileRestoreRollsBackAndAllowsAFreshRetry() {
        firstSync()
        a.file.writeText("level 2")
        File(a.saves, "slot 2.sav").writeText("new slot")
        a.sync()
        val cancellable = SaveMirror(game, folder, b.prefix, b.backup, tmp, directory) {
            b.file.readText() == "level 1"
        }
        assertThrows(IllegalStateException::class.java) { cancellable.sync(b.base) }
        assertEquals("level 1", b.file.readText())
        assertFalse(File(b.saves, "slot 2.sav").exists())
        b.sync()
        assertEquals("level 2", b.file.readText())
        assertEquals("new slot", File(b.saves, "slot 2.sav").readText())
        assertEquals(2, directory.names().size)
    }

    @Test fun differentTitleFolderAndExecutableAreNeverImported() {
        firstSync()
        val c = Machine("c")
        for ((id, dir) in listOf(TransferTitle("steam", "571") to folder, game to (folder + "2"))) {
            val other = SaveMirror(id, dir, c.prefix, c.backup, tmp, directory)
            assertNull((other.sync(null) as SaveMirror.Outcome.Done).base)
            assertFalse(c.file.exists())
        }
        File(a.saves, "hidden.EXE").writeText("unwanted")
        assertThrows(IllegalArgumentException::class.java) { a.sync() }
        assertEquals(1, directory.names().size)
    }
}
