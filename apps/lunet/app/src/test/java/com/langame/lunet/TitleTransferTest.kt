package com.langame.lunet

import java.io.ByteArrayInputStream
import java.io.ByteArrayOutputStream
import java.io.File
import java.util.concurrent.TimeUnit
import kotlin.system.exitProcess
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

class TitleTransferTest {
    @get:Rule val tmp = TemporaryFolder()

    @Test fun storeAndGameSurviveDevicePathChanges() {
        val a = DirectTitle(TitleSource.Gog, tmp.newFolder(), "游戏一")
        val b = a.copy(libraryDir = tmp.newFolder())
        assertNotEquals(a.settingsKey(), b.settingsKey())
        assertEquals(TransferTitle.of(a.settingsKey(), a), TransferTitle.of(b.settingsKey(), b))
        assertNull(TransferTitle.of(a.settingsKey(), b))
        assertNull(TransferTitle.of("001", null))
        assertNull(TransferTitle.of("4294967296", null))
        assertEquals(TransferTitle("steam", "570"), TransferTitle.of("570", null))
    }

    @Test fun typedCommunitySettingsExcludeExecutableConfiguration() {
        assertTrue("displayMode" in PortableSettings.fields)
        for (mode in listOf("smart", "fit", "crop", "stretch")) assertTrue(PortableSettings.valid("displayMode", mode))
        assertFalse(PortableSettings.valid("displayMode", "fill"))
        assertFalse(PortableSettings.valid("displayMode", 1))
        assertTrue(PortableSettings.valid("fpsLimit", 30))
        assertTrue(PortableSettings.valid("frameGen", "auto"))
        assertTrue(PortableSettings.valid("panvkNoafbc", false))
        assertFalse(PortableSettings.valid("fpsLimit", "30"))
        assertFalse(PortableSettings.valid("renderScale", 20))
        assertFalse(PortableSettings.valid("cpuAffinity", "../game"))
        assertFalse(PortableSettings.valid("env", "LD_PRELOAD"))
        assertFalse(PortableSettings.valid("components", "wine"))
        assertFalse(PortableSettings.valid("separatePrefix", true))
    }

    @Test fun onlySingleGameDirectoriesAreTransferable() {
        val entry = SaveEntry(SaveRoot.Prefix, "drive_c/users/u/Saved Games/Title/save1.dat", 1, "a".repeat(64))
        val good = SaveManifest("steam", "570", "Game", 0, listOf(entry))
        val id = TransferTitle("steam", "570")
        SaveTransfer.validate(good, id)
        assertFalse(SaveTransfer.allowed(entry.copy(root = SaveRoot.Game)))
        for (bad in listOf("drive_c/users/u/Saved Games/save1.dat", "drive_c/users/Public/Saved Games/g/1.dat",
            "drive_c/users/u/AppData/Roaming/Microsoft/Windows/1.dat", "drive_c/windows/system32/1.dll",
            "drive_c/users/u/Saved Games/Title/x.EXE", "drive_c/users/u/Saved Games/Title/../b",
            "drive_c/users/u/AppData/Local/Game/credentials.txt")) {
            assertFalse(bad, SaveTransfer.allowed(entry.copy(path = bad)))
        }
        val two = good.copy(entries = listOf(entry, entry.copy(path = "drive_c/users/u/Saved Games/Other/save1.dat")))
        assertThrows(IllegalArgumentException::class.java) { SaveTransfer.validate(two, id) }
        assertThrows(IllegalArgumentException::class.java) { SaveTransfer.validate(good, id.copy(id = "571")) }
    }

    @Test fun steamRoundTripChecksStageAndRollsBackPartialReplacement() {
        val prefix = tmp.newFolder()
        val save = "drive_c/users/u/Saved Games/Title"
        val source = File(prefix, save).apply { mkdirs() }
        File(source, "1.dat").writeText("new")
        File(source, "sub").mkdir()
        File(source, "sub/2.dat").writeText("second")
        val roots = mapOf(SaveRoot.Prefix to prefix)
        val zip = ByteArrayOutputStream()
        val files = SaveCollect.collect(roots, listOf(SaveRoot.Prefix to save))
        val manifest = SaveArchive.export(zip, "steam", "570", "Test", files, 100)
        val staging = tmp.newFolder()
        val (verified, error) = SaveArchive.verify(ByteArrayInputStream(zip.toByteArray()), staging)
        assertNull(error)
        assertEquals(manifest, verified)
        val target = tmp.newFolder()
        val dest = File(target, save).apply { mkdirs() }
        File(dest, "1.dat").writeText("old")
        val targetRoots = mapOf(SaveRoot.Prefix to target)
        fun apply() = SaveArchive.apply(manifest, staging, targetRoots, "steam", "570", false, tmp.newFolder())
        File(dest, "sub").writeText("not a directory")
        assertThrows(java.io.IOException::class.java) { apply() }
        assertEquals("old", File(dest, "1.dat").readText())
        File(dest, "sub").delete()
        val conflicts = SaveArchive.conflicts(target, manifest)
        val applied = apply() as SaveImportResult.Done
        assertEquals(1, applied.backedUp)
        assertEquals("new", File(dest, "1.dat").readText())
        val backup = requireNotNull(applied.backupDir)
        val previous = requireNotNull(SaveManifest.decode(File(backup, SaveManifest.FILE).readText()))
        assertEquals(conflicts, previous.entries)
        assertNotEquals(conflicts, SaveArchive.conflicts(target, previous))
        File(staging, "prefix/$save/1.dat").writeText("tampered")
        assertTrue(apply() is SaveImportResult.Refused)
        assertEquals("new", File(dest, "1.dat").readText())
        assertTrue(SaveArchive.apply(previous, backup, targetRoots, "steam", "570", false, tmp.newFolder()) is SaveImportResult.Done)
        assertEquals("old", File(dest, "1.dat").readText())
        assertEquals("second", File(dest, "sub/2.dat").readText())
    }

    @Test fun verificationDoesNotRemoveExistingData() {
        val dir = tmp.newFolder()
        File(dir, "existing").writeText("original")
        assertThrows(IllegalStateException::class.java) {
            SaveArchive.verify(ByteArrayInputStream(byteArrayOf()), dir)
        }
        assertEquals("original", File(dir, "existing").readText())
    }

    @Test fun localContentionMustNotReleaseTheLockSeenByAnotherProcess() {
        val previous = RuntimeDataLease.acquire(tmp.root)
        previous.close()
        RuntimeDataLease.acquire(tmp.root).use {
            previous.close()
            assertThrows(RuntimeDataLease.Busy::class.java) { RuntimeDataLease.acquire(File(tmp.root, ".")) }
            RuntimeDataLease.acquire(tmp.newFolder()).close()
            assertLeaseInOtherProcess(LeaseProbe.BUSY)
        }
        assertLeaseInOtherProcess(0)
    }

    // A second thread would only see the JVM's lock table, even after losing the kernel lock.
    private fun assertLeaseInOtherProcess(expected: Int) {
        val classes = listOf(LeaseProbe::class.java, RuntimeDataLease::class.java, Unit::class.java)
        val classpath = classes.joinToString(File.pathSeparator) {
            val location = checkNotNull(it.protectionDomain?.codeSource?.location) { "Missing classpath for ${it.name}" }
            File(location.toURI()).path
        }
        val java = File(System.getProperty("java.home"), "bin/java")
        val child = ProcessBuilder(java.path, "-cp", classpath, LeaseProbe::class.java.name, tmp.root.path)
            .redirectErrorStream(true).start()
        try {
            assertTrue("Timed out checking the data lock", child.waitFor(30, TimeUnit.SECONDS))
            assertEquals(child.inputStream.bufferedReader().use { it.readText() }, expected, child.exitValue())
        } finally {
            if (child.isAlive) child.destroyForcibly()
        }
    }

    private object LeaseProbe {
        const val BUSY = 23

        @JvmStatic fun main(args: Array<String>) {
            try {
                RuntimeDataLease.acquire(File(args.single())).close()
            } catch (_: RuntimeDataLease.Busy) {
                exitProcess(BUSY)
            }
        }
    }
}
