package com.langame.lunet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.ByteArrayInputStream
import java.io.ByteArrayOutputStream
import java.io.File
import java.nio.file.Files
import java.util.zip.ZipEntry
import java.util.zip.ZipOutputStream

class SaveArchiveTest {
    private fun tmp(): File = Files.createTempDirectory("lunet-saves").toFile()

    private fun File.put(path: String, text: String) = File(this, path).apply { parentFile?.mkdirs(); writeText(text) }

    @Test
    fun pathsMustStayRelativeAndInside() {
        assertEquals("drive_c/users/a/Saved Games/x.sav", SavePaths.safe("drive_c/users/a/Saved Games/x.sav"))
        for (bad in listOf("", "/etc/passwd", "../x", "a/../../x", "a/./b", "a//b", "C:/x", "a\\b", "a/b ", "a\u0000b", "a/\nb", "x".repeat(401))) {
            assertNull(bad, SavePaths.safe(bad))
        }
        val root = tmp()
        assertNotNull(SavePaths.resolve(root, "a/b"))
        assertNull(SavePaths.resolve(root, "../a"))
    }

    @Test
    fun steamClientAndAccountDataAreAlwaysExcluded() {
        for (path in listOf("Program Files (x86)/Steam/steamapps/common/x", "steam/userdata/1/remote/x", "drive_c/x/config/loginusers.vdf",
            "a/loginusers.vdf", "a/ssfn12345", "a/libraryfolders.vdf", "a/userdata/x", "a/config", "a/refresh_token.txt", "a/Steam/x.sav")) {
            assertTrue(path, SaveExclusions.excluded(path))
        }
        assertFalse(SaveExclusions.excluded("drive_c/users/a/AppData/Roaming/Game/save1.dat"))
    }

    @Test
    fun exportThenImportRoundTripsWithBackup() {
        val prefix = tmp()
        prefix.put("drive_c/users/u/AppData/Roaming/Game/slot1.sav", "one")
        prefix.put("drive_c/users/u/AppData/Roaming/Game/sub/slot2.sav", "two")
        prefix.put("drive_c/users/u/AppData/Roaming/Game/config/settings.ini", "skip")
        prefix.put("drive_c/users/u/AppData/Roaming/Other/x.sav", "not picked")
        val roots = mapOf(SaveRoot.Prefix to prefix)
        val files = SaveCollect.collect(roots, listOf(SaveRoot.Prefix to "drive_c/users/u/AppData/Roaming/Game"))
        assertEquals(listOf("drive_c/users/u/AppData/Roaming/Game/slot1.sav", "drive_c/users/u/AppData/Roaming/Game/sub/slot2.sav"), files.map { it.path })
        val zip = ByteArrayOutputStream()
        val manifest = SaveArchive.export(zip, TitleSource.Local, "game1", "游戏 一", files, 1_000L)
        assertEquals(2, manifest.entries.size)
        assertEquals(manifest, SaveManifest.decode(manifest.encode()))

        val target = tmp()
        target.put("drive_c/users/u/AppData/Roaming/Game/slot1.sav", "old")
        val staging = tmp()
        val (verified, error) = SaveArchive.verify(ByteArrayInputStream(zip.toByteArray()), staging)
        assertNull(error)
        val backup = File(tmp(), "backup")
        val live = SaveArchive.apply(verified!!, staging, mapOf(SaveRoot.Prefix to target), TitleSource.Local, "game1", sessionLive = true, backupDir = backup)
        assertTrue(live is SaveImportResult.Refused)
        assertEquals("old", File(target, "drive_c/users/u/AppData/Roaming/Game/slot1.sav").readText())
        val other = SaveArchive.apply(verified, staging, mapOf(SaveRoot.Prefix to target), TitleSource.Epic, "game1", sessionLive = false, backupDir = backup)
        assertTrue(other is SaveImportResult.Refused)
        val done = SaveArchive.apply(verified, staging, mapOf(SaveRoot.Prefix to target), TitleSource.Local, "game1", sessionLive = false, backupDir = backup)
        assertEquals(SaveImportResult.Done(2, 1, backup), done)
        assertEquals("one", File(target, "drive_c/users/u/AppData/Roaming/Game/slot1.sav").readText())
        assertEquals("two", File(target, "drive_c/users/u/AppData/Roaming/Game/sub/slot2.sav").readText())
        assertEquals("old", File(backup, "prefix/drive_c/users/u/AppData/Roaming/Game/slot1.sav").readText())
    }

    private fun zipOf(vararg entries: Pair<String, ByteArray>): ByteArray = ByteArrayOutputStream().also { out ->
        ZipOutputStream(out).use { z -> for ((name, data) in entries) { z.putNextEntry(ZipEntry(name)); z.write(data); z.closeEntry() } }
    }.toByteArray()

    @Test
    fun tamperedOrForeignArchivesAreRejectedBeforeAnythingIsWritten() {
        val src = tmp().apply { put("Saves/a.sav", "data") }
        val good = ByteArrayOutputStream()
        val m = SaveArchive.export(good, TitleSource.Epic, "e1", "E", SaveCollect.collect(mapOf(SaveRoot.Game to src), listOf(SaveRoot.Game to "Saves")), 0L)
        val manifest = m.encode().toByteArray()
        val cases = mapOf(
            "no manifest first" to zipOf("files/game/Saves/a.sav" to "data".toByteArray(), "manifest.txt" to manifest),
            "changed content" to zipOf("manifest.txt" to manifest, "files/game/Saves/a.sav" to "DATA".toByteArray()),
            "longer content" to zipOf("manifest.txt" to manifest, "files/game/Saves/a.sav" to "data and more".toByteArray()),
            "missing file" to zipOf("manifest.txt" to manifest),
            "extra file" to zipOf("manifest.txt" to manifest, "files/game/Saves/a.sav" to "data".toByteArray(), "files/game/Saves/b.sav" to "x".toByteArray()),
            "zip slip" to zipOf("manifest.txt" to manifest, "files/game/../../evil" to "x".toByteArray()),
            "directory entry" to zipOf("manifest.txt" to manifest, "files/game/Saves/" to ByteArray(0), "files/game/Saves/a.sav" to "data".toByteArray()),
        )
        for ((label, bytes) in cases) {
            val staging = tmp()
            val (ok, error) = runCatching { SaveArchive.verify(ByteArrayInputStream(bytes), staging) }.getOrElse { null to it.toString() }
            assertNull(label, ok)
            assertNotNull(label, error)
            assertFalse(label, File(staging.parentFile, "evil").exists())
        }
        val (ok, error) = SaveArchive.verify(ByteArrayInputStream(good.toByteArray()), tmp())
        assertNull(error)
        assertEquals(m, ok)
    }

    @Test
    fun manifestRefusesUnsafeOrExcludedEntries() {
        val sha = "0".repeat(64)
        val head = "${SaveManifest.MAGIC}\nsource\tlocal\ngame\tg\ntitle\tZw==\ncreated\t0\n"
        assertNotNull(SaveManifest.decode(head + "entry\tprefix\t1\t$sha\ta/b.sav\n"))
        for (bad in listOf("entry\tprefix\t1\t$sha\t../b.sav\n", "entry\tprefix\t1\t$sha\t/abs\n", "entry\tprefix\t1\t$sha\tsteamapps/x\n",
            "entry\tother\t1\t$sha\ta\n", "entry\tprefix\t-1\t$sha\ta\n", "entry\tprefix\t1\tXYZ\ta\n",
            "entry\tprefix\t1\t$sha\ta\nentry\tprefix\t1\t$sha\tA\n", "unknown\tx\n")) {
            assertNull(bad, SaveManifest.decode(head + bad))
        }
        assertNull(SaveManifest.decode(head.replace("source\tlocal", "source\tsteam")))
        assertNull(SaveManifest.decode("lunet-saves 2\n"))
    }

    @Test
    fun candidatesComeFromKnownUserFoldersOnly() {
        val prefix = tmp()
        prefix.put("drive_c/users/u/AppData/Roaming/GameA/s.sav", "a")
        prefix.put("drive_c/users/u/AppData/Roaming/Microsoft/x", "skip")
        prefix.put("drive_c/users/u/Saved Games/GameB/s.sav", "b")
        prefix.put("drive_c/users/u/Documents/My Games/GameC/s.sav", "c")
        prefix.put("drive_c/users/Public/AppData/Roaming/Shared/s", "skip")
        prefix.put("drive_c/users/u/AppData/Roaming/Steam/loginusers.vdf", "skip")
        assertEquals(listOf(
            "drive_c/users/u/AppData/Roaming/GameA",
            "drive_c/users/u/Saved Games/GameB",
            "drive_c/users/u/Documents/My Games/GameC",
        ), SaveLocations.candidates(prefix))
    }
}
