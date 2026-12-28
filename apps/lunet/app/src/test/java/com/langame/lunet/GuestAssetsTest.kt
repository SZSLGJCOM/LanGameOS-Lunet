package com.langame.lunet

import java.io.ByteArrayInputStream
import java.io.FileNotFoundException
import java.security.MessageDigest
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

class GuestAssetsTest {
    @get:Rule val files = TemporaryFolder()
    private val name = "proton-lunet-arm64.tar.zst"
    private val payload = ByteArray(128 * 1024 + 1) { it.toByte() }
    private val sha = MessageDigest.getInstance("SHA-256").digest(payload).joinToString("") { "%02x".format(it) }
    private val manifest = "$sha  $name\n".toByteArray()
    private var opened = 0

    private fun store(bytes: ByteArray = payload) = GuestAssets(files.root) { path ->
        when (path) {
            "guest/MANIFEST.sha256" -> manifest.inputStream()
            "guest/$name" -> {
                opened++
                object : ByteArrayInputStream(bytes) {
                    override fun read(b: ByteArray, off: Int, len: Int): Int {
                        check(len <= 64 * 1024)
                        return super.read(b, off, minOf(len, 3011))
                    }
                }
            }
            else -> throw FileNotFoundException(path)
        }
    }

    @Test
    fun installReadsTheArchiveOnceAndSubsequentLaunchesReuseIt() {
        val first = store()
        assertFalse(first.install("not-bundled.exe"))
        assertTrue(first.install(name))
        val file = files.root.resolve(name)
        assertArrayEquals(payload, file.readBytes())
        assertEquals(sha, files.root.resolve(".proton-lunet-arm64.sha256").readText())
        assertTrue(first.install(name))
        assertTrue(store().install(name))
        assertEquals(1, opened)
        assertTrue(file.delete())
        assertTrue(first.install(name))
        assertEquals(2, opened)
    }

    @Test
    fun oldMarkerCannotHideSameLengthDamage() {
        val damaged = payload.clone().apply { this[lastIndex]++ }
        files.newFile(name).writeBytes(damaged)
        files.newFile(".proton-lunet-arm64.sha256").writeText(sha)
        assertTrue(store().install(name))
        assertArrayEquals(payload, files.root.resolve(name).readBytes())
    }

    @Test
    fun failedUpdatePreservesBothInstalledFilesAndOtherTemporaryFiles() {
        val archive = files.newFile(name).apply { writeText("installed") }
        val marker = files.newFile(".proton-lunet-arm64.sha256").apply { writeText("previous") }
        val other = files.newFile("$name.tmp").apply { writeText("other") }
        assertThrows(IllegalStateException::class.java) { store(payload.copyOf(101)).install(name) }
        assertEquals("installed", archive.readText())
        assertEquals("previous", marker.readText())
        assertEquals("other", other.readText())
        assertEquals(setOf(archive, marker, other), files.root.listFiles()!!.toSet())
    }

    @Test
    fun missingBundleDoesNotCreateOrReplaceFiles() {
        val archive = files.newFile(name).apply { writeText("installed") }
        val empty = GuestAssets(files.root) { throw FileNotFoundException(it) }
        assertFalse(empty.install(name))
        assertEquals("installed", archive.readText())
        assertEquals(listOf(archive), files.root.listFiles()!!.toList())
    }

    @Test
    fun keymapUpdateChecksTheNewLayoutBeforeReplacingTheWorkingOne() {
        val root = files.newFolder("xkb")
        var manifest = "$sha  symbols/us\n".toByteArray()
        var reads = 0
        val keyboard = XkbData.Source { path ->
            when (path) {
                "xkb/MANIFEST.sha256" -> manifest
                "xkb/symbols/us" -> payload.also { reads++ }
                else -> throw FileNotFoundException(path)
            }
        }
        assertTrue(XkbData.install(keyboard, root))
        val previous = root.resolve(XkbData.MARKER).readText()
        assertFalse(XkbData.install(keyboard, root))
        assertEquals(1, reads)
        manifest = "${"0".repeat(64)}  symbols/us\n".toByteArray()
        assertThrows(IllegalStateException::class.java) { XkbData.install(keyboard, root) }
        assertEquals(previous, root.resolve(XkbData.MARKER).readText())
        assertArrayEquals(payload, root.resolve("symbols/us").readBytes())
    }

    @Test
    fun manifestRequiresUniqueRelativeNamesAndCompleteDigests() {
        assertEquals(mapOf("symbols/us" to sha), assetDigests("$sha  symbols/us\n".toByteArray()))
        for (line in listOf("$sha  ../other", "$sha  /other", "$sha  foo\n$sha  foo", "a  file")) {
            assertThrows(IllegalArgumentException::class.java) { assetDigests(line.toByteArray()) }
        }
    }
}
