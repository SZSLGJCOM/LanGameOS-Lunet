package com.langame.lunet

import java.io.IOException
import java.io.InputStream
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

class GuestRootfsInstallerTest {
    @get:Rule val directory = TemporaryFolder()
    private val abcSha256 = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"

    @Test
    fun correctImageReplacesThePreviousOneOnlyWhenCompleteEvenWithoutSizeMetadata() {
        val image = directory.newFile("runtime").apply { writeText("previous") }
        val installer = GuestRootfsInstaller(image, abcSha256)
        val done = installer.install("abc".byteInputStream(), -1L) { copied, total ->
            assertEquals(3L, copied)
            assertEquals(-1L, total)
            assertEquals("previous", image.readText())
        }
        assertTrue(done)
        assertEquals("abc", image.readText())
        assertEquals(listOf(image), directory.root.listFiles()!!.toList())
    }

    @Test
    fun wrongImageOrInterruptedReadLeavesThePreviousImageIntact() {
        val image = directory.newFile("runtime").apply { writeText("previous") }
        assertThrows(GuestRootfsInstaller.ImageMismatch::class.java) {
            GuestRootfsInstaller(image, abcSha256).install("wrong".byteInputStream(), 5L) { _, _ -> }
        }
        val failedRead = object : InputStream() {
            override fun read(): Int = throw IOException("read failed")
        }
        assertThrows(IOException::class.java) {
            GuestRootfsInstaller(image, abcSha256).install(failedRead, -1L) { _, _ -> }
        }
        assertEquals("previous", image.readText())
        assertEquals(listOf(image), directory.root.listFiles()!!.toList())
    }

    @Test
    fun cancellationBeforeCopyOrAfterTheLastWritePreventsPublication() {
        val image = directory.newFile("runtime").apply { writeText("previous") }
        val before = GuestRootfsInstaller(image, abcSha256)
        before.cancel()
        assertFalse(before.install("abc".byteInputStream(), 3L) { _, _ -> error("cancelled before start") })
        val during = GuestRootfsInstaller(image, abcSha256)
        assertFalse(during.install("abc".byteInputStream(), 3L) { _, _ -> during.cancel() })
        assertEquals("previous", image.readText())
        assertEquals(listOf(image), directory.root.listFiles()!!.toList())
    }
}
