package com.langame.lunet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File
import java.nio.file.Files

class LocalExePickTest {
    private fun pe(machine: Int = 0x8664, offset: Int = 0x40): ByteArray {
        val image = java.nio.ByteBuffer.allocate(offset + 6).order(java.nio.ByteOrder.LITTLE_ENDIAN)
        image.put('M'.code.toByte()).put('Z'.code.toByte())
        image.putInt(0x3c, offset)
        image.putInt(offset, 0x4550)
        image.putShort(offset + 4, machine.toShort())
        return image.array()
    }

    private fun mzOnly(): ByteArray = byteArrayOf('M'.code.toByte(), 'Z'.code.toByte(), 0x90.toByte(), 0)

    private fun <T> withLibrary(tag: String, body: (File) -> T): T {
        val dir = Files.createTempDirectory("lunet-local-exe-pick-$tag-").toFile()
        try {
            return body(dir)
        } finally {
            dir.deleteRecursively()
        }
    }

    private fun put(root: File, rel: String, bytes: ByteArray): File {
        val path = File(root, rel.replace('/', File.separatorChar))
        requireNotNull(path.parentFile).mkdirs()
        path.writeBytes(bytes)
        return path
    }

    @Test
    fun onlyMissingLocalExecutablesOfferAReplacementAtLaunch() {
        fun offer(source: TitleSource, error: String?) = LocalExePick.offersChoice(
            TitleRow(source, File("games"), "Hollow", "Hollow", error = error, launchable = error == null),
        )
        for (error in listOf("exe_not_found", "install_dir_missing")) {
            assertTrue(offer(TitleSource.Local, error))
            assertFalse(offer(TitleSource.Epic, error))
            assertFalse(offer(TitleSource.Gog, error))
        }
        for (error in listOf(null, "anti_cheat", "launcher_required", "manifest_invalid")) {
            assertFalse(offer(TitleSource.Local, error))
        }
    }

    @Test
    fun candidatesListNestedPeAndSkipNonPeUnsafeAndTraversalNames() {
        withLibrary("candidates") { games ->
            put(games, "Hollow/Hollow.exe", pe())
            put(games, "Hollow/Bin/Win64/Game.exe", pe(offset = 8192))
            put(games, "Hollow/oversized.exe", pe(offset = 65536))
            put(games, "Hollow/readme.exe", mzOnly())
            put(games, "Hollow/library.dll", pe())
            put(games, "Hollow/LinuxGame.exe", byteArrayOf(0x7f, 0x45, 0x4c, 0x46) + pe())
            put(games, "Hollow/note.txt", "not-an-exe".toByteArray())
            put(games, "Hollow/.hidden.exe", pe())
            File(games, "Hollow/..trick").mkdirs()
            put(games, "Other/Other.exe", pe())
            val found = LocalExePick.candidates(games, "Hollow")
            assertEquals(listOf("Bin/Win64/Game.exe", "Hollow.exe"), found)
            assertFalse(found.any { it.contains("..") })
            assertTrue(LocalExePick.candidates(games, "../Hollow").isEmpty())
            assertTrue(LocalExePick.candidates(games, "Missing").isEmpty())
        }
    }

    @Test
    fun pickerIncludesHelpersButRejectsTruncatedProgramsAndParentPaths() {
        withLibrary("programs") { games ->
            put(games, "Hollow/Hollow.exe", pe())
            put(games, "Hollow/UnityCrashHandler64.exe", pe())
            put(games, "Hollow/Launcher.EXE", pe(machine = 0x014c))
            put(games, "Hollow/partial.exe", pe().copyOf(0x45))
            assertEquals(listOf("Hollow.exe", "Launcher.EXE", "UnityCrashHandler64.exe"), LocalExePick.candidates(games, "Hollow"))
            assertFalse(ExecutableDetector.isWindowsProgram(games, "Hollow/../Hollow/Hollow.exe"))
            assertFalse(File(games, LocalGameImports.LAUNCH_DIR).exists())
        }
    }
}
