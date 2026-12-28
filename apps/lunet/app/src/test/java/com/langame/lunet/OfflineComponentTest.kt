package com.langame.lunet

import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import java.io.ByteArrayInputStream
import java.io.FileNotFoundException

class OfflineComponentTest {
    @get:Rule val files = TemporaryFolder()
    private val digest = "da09".repeat(16)
    private val source = """{"sources":{"bundled":"apk://lunet-offline"}}"""

    @Test
    fun onlyAnExclusiveBundledSourceSelectsTheApkKey() {
        assertTrue(OfflineComponent.isBundled(source))
        assertFalse(OfflineComponent.isBundled(null))
        assertFalse(OfflineComponent.isBundled("""{"sources":{"bundled":"https://lunet-offline"}}"""))
        assertFalse(OfflineComponent.isBundled("""{"sources":{"main":"http://10.0.2.2:8080"}}"""))
        assertFalse(OfflineComponent.isBundled("""{"sources":{"main":"https://example.org/apk://lunet-offline"}}"""))
        listOf(
            source.replace("bundled", "other"),
            source.replace("}}", ""","other":"https://example.org"}}"""),
            source.dropLast(1) + ""","mirrors":{"bundled":["https://example.org"]}}""",
            source.dropLast(1) + ""","proxy":"http://proxy.invalid"}""",
        ).forEach { invalid ->
            assertThrows(IllegalStateException::class.java) { OfflineComponent.isBundled(invalid) }
        }
    }

    @Test
    fun onlyAnExactPredecessorCanRotateAndOnlyInDebug() {
        val pin = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        assertTrue(OfflineComponent.isPredecessor(true, "abc") { pin })
        assertFalse(OfflineComponent.isPredecessor(true, "abc\n") { pin })
        assertFalse(OfflineComponent.isPredecessor(false, "abc") { throw AssertionError() })
        assertFalse(OfflineComponent.isPredecessor(true, "abc") { throw java.io.FileNotFoundException() })
        assertThrows(IllegalStateException::class.java) {
            OfflineComponent.isPredecessor(true, "abc") { pin.take(63) }
        }
    }

    @Test
    fun earlierSignedKitsAreRecognizedOnlyByExactPinsWithADirectParent() {
        val original = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        fun matches(value: String, older: String, parent: Boolean = true) =
            OfflineComponent.isPredecessor(true, value) { path ->
                when (path) {
                    "lunet-offline/previous-setup.sha256" -> if (parent) digest else throw FileNotFoundException()
                    "lunet-offline/ancestor-setups.sha256" -> older
                    else -> error(path)
                }
            }
        assertTrue(matches("abc", "0".repeat(64) + "\n" + original))
        assertFalse(matches("abc\n", original))
        assertFalse(matches("abc", original, parent = false))
        for (invalid in listOf("$original\n", original.uppercase(), List(17) { original }.joinToString("\n"))) {
            assertThrows(IllegalStateException::class.java) { matches("abc", invalid) }
        }
    }

    @Test
    fun releaseUnsignedAndInvalidKeysFailBeforeAnOfflineRead() {
        for ((debug, signed) in listOf(false to true, true to false)) {
            assertThrows(IllegalStateException::class.java) {
                OfflineComponent.trustedKey(debug, signed) { throw AssertionError("Unexpected asset read") }
            }
        }
        assertThrows(IllegalStateException::class.java) {
            OfflineComponent.trustedKey(true, true) { throw FileNotFoundException() }
        }
        for (bad in listOf("", digest + "\n", digest.uppercase(), "g".repeat(64))) {
            assertThrows(IllegalStateException::class.java) { OfflineComponent.trustedKey(true, true) { bad } }
        }
        assertEquals(digest, OfflineComponent.trustedKey(true, true) {
            assertEquals("lunet-offline/public-key.hex", it)
            digest
        })
    }

    @Test
    fun cancelledCopyResumesThroughShortAndZeroSkips() {
        val part = files.newFile()
        val data = ByteArray(137_001) { (it * 37).toByte() }
        val size = data.size.toLong()
        var cancelled = false
        assertThrows(DownloadCancelled::class.java) {
            OfflineComponent.transfer(digest, part, 0L, size, open = {
                assertEquals("lunet-offline/$digest.bin", it)
                data.inputStream()
            }, cancelled = { cancelled }) { copied, total ->
                assertEquals(size, total)
                assertEquals(part.length(), copied)
                cancelled = true
            }
        }
        val offset = part.length()
        assertTrue(offset in 1 until size)
        assertArrayEquals(data.copyOf(offset.toInt()), part.readBytes())
        var last = offset
        OfflineComponent.transfer(digest, part, offset, size, open = {
            object : ByteArrayInputStream(data) {
                override fun skip(n: Long): Long = if (pos == 0) super.skip(3L) else 0L
            }
        }, cancelled = { false }) { copied, total ->
            assertEquals(size, total)
            assertTrue(copied > last)
            last = copied
        }
        assertEquals(size, last)
        assertArrayEquals(data, part.readBytes())
    }

    @Test
    fun invalidPathsOrStaleOffsetsNeverOpenAnAssetOrRewriteThePart() {
        val part = files.newFile().apply { writeText("ab") }
        fun attempt(hash: String, offset: Long) = OfflineComponent.transfer(
            hash, part, offset, 4L,
            open = { throw AssertionError("Unexpected asset read") },
            cancelled = { false }, progress = { _, _ -> throw AssertionError("Unexpected progress") },
        )
        for (hash in listOf("../$digest", digest.uppercase(), digest.drop(1), "z".repeat(64))) {
            assertThrows(IllegalStateException::class.java) { attempt(hash, 2L) }
        }
        for (offset in listOf(-1L, 0L, 1L, 4L, 5L)) {
            assertThrows(IllegalStateException::class.java) { attempt(digest, offset) }
        }
        assertEquals("ab", part.readText())
    }

    @Test
    fun exactSizeRequiredEvenWhenThePartIsAlreadyFull() {
        val part = files.newFile()
        var progress = 0L
        fun copy(data: String?) = OfflineComponent.transfer(digest, part, part.length(), 4L,
            open = { data?.byteInputStream() ?: throw FileNotFoundException() }, cancelled = { false },
        ) { copied, _ -> progress = copied }
        assertThrows(IllegalStateException::class.java) { copy("abc") }
        assertEquals("abc", part.readText())
        copy("abcd")
        assertEquals("abcd", part.readText())
        assertThrows(IllegalStateException::class.java) { copy(null) }
        assertThrows(IllegalStateException::class.java) { copy("abcde") }
        progress = 0L
        copy("abcd")
        assertEquals(4L, progress)
        assertEquals("abcd", part.readText())
    }
}
