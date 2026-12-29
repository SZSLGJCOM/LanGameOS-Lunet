package com.langame.lunet

import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File
import java.io.IOException
import java.io.InputStream
import java.net.ProtocolException

class ComponentVolumeTest {
    private fun withPart(block: (File) -> Unit) {
        val part = File.createTempFile("lunet-volume-", ".part")
        try {
            part.writeText("abcdX")
            block(part)
        } finally {
            part.delete()
        }
    }

    @Test fun restartOnSecondVolumeOnlyRewindsCurrentVolume() = withPart { part ->
        val volume = ComponentVolume(4, 4, 5, 10)
        assertEquals("bytes=1-", volume.range)
        val progress = mutableListOf<Pair<Long, Long>>()
        volume.receive(part, "restart", 4, "efgh".byteInputStream(), { false }) { n, total -> progress.add(n to total) }
        assertEquals("abcdefgh", part.readText())
        val last = ComponentVolume(8, 2, 8, 10)
        assertNull(last.range)
        last.receive(part, "restart", -1, "ij".byteInputStream(), { false }) { n, total -> progress.add(n to total) }
        assertEquals("abcdefghij", part.readText())
        assertEquals(listOf(8L to 10L, 10L to 10L), progress)
    }

    @Test fun interruptionResumesWithinTheSameVolume() = withPart { part ->
        val volume = ComponentVolume(4, 4, 5, 10)
        assertThrows(DownloadInterrupted::class.java) {
            volume.receive(part, "append", -1, "f".byteInputStream(), { false }) { _, _ -> }
        }
        assertEquals("abcdXf", part.readText())
        val resumed = ComponentVolume(4, 4, part.length(), 10)
        assertEquals("bytes=2-", resumed.range)
        resumed.receive(part, "append", 2, "gh".byteInputStream(), { false }) { _, _ -> }
        assertEquals("abcdXfgh", part.readText())
    }

    @Test fun slowVolumeCountsOnlyTheNewConnectionAndPreservesTheResumePoint() = withPart { part ->
        val mb = 1_048_576L
        val volume = ComponentVolume(mb, 2 * mb, mb + 3, 3 * mb)
        java.io.RandomAccessFile(part, "rw").use { it.setLength(volume.offset) }
        var now = 0L
        val window = DownloadRateWindow { now }
        assertThrows(SlowDownload::class.java) {
            volume.receive(part, "append", -1, "next".byteInputStream(), { false }, window) { _, _ ->
                now = 8_000_000_000L
            }
        }
        assertEquals(mb + 7, part.length())
        assertEquals("bytes=7-", ComponentVolume(mb, 2 * mb, part.length(), 3 * mb).range)
    }

    @Test fun androidShortReadsRetryOnNextSourceFromSavedVolumeOffset() {
        for (cause in listOf(ProtocolException("unexpected end of stream"), IOException("short read"))) {
            withPart { part ->
                val input = object : InputStream() {
                    private var first = true
                    override fun read(): Int = error("expected buffered read")
                    override fun read(b: ByteArray, off: Int, len: Int): Int {
                        if (!first) throw cause
                        first = false
                        b[off] = 'f'.code.toByte()
                        return 1
                    }
                }
                val failure = assertThrows(DownloadInterrupted::class.java) {
                    ComponentVolume(4, 4, 5, 10).receive(part, "append", 3, input, { false }) { _, _ -> }
                }
                assertEquals(cause, failure.cause)
                assertEquals(true, DownloadRetry.retryable(failure))
                val resumed = ComponentVolume(4, 4, part.length(), 10)
                assertEquals("bytes=2-", resumed.range)
                resumed.receive(part, "append", 2, "gh".byteInputStream(), { false }) { _, _ -> }
                assertEquals("abcdXfgh", part.readText())
            }
        }
    }

    @Test fun localFileOpenFailureDoesNotTriggerMirrorRetry() = withPart { part ->
        val failure = assertThrows(IOException::class.java) {
            ComponentVolume(0, 2, 0, 2).receive(File(part, "impossible"), "restart", 2,
                "ab".byteInputStream(), { false }) { _, _ -> }
        }
        assertEquals(false, DownloadRetry.retryable(failure))
    }

    @Test fun aCancelledVolumeKeepsItsPrefixForAnIndependentResume() = withPart { part ->
        val prefix = part.readBytes()
        val data = ByteArray(160 * 1024) { (it * 31).toByte() }
        val total = prefix.size.toLong() + data.size
        val input = data.inputStream()
        var cancelled = false
        assertThrows(DownloadCancelled::class.java) {
            ComponentVolume(0, total, part.length(), total).receive(part, "append", data.size.toLong(),
                input, { cancelled }) { _, _ -> cancelled = true }
        }
        val offset = part.length()
        assertTrue(offset > prefix.size && offset < total)
        assertEquals(total - offset, input.available().toLong())
        ComponentVolume(0, total, offset, total).receive(part, "append", total - offset,
            input, { false }) { _, _ -> }
        assertArrayEquals(prefix + data, part.readBytes())
    }

    @Test fun cancellationAndInvalidResponsesCannotWritePastVolume() = withPart { part ->
        val volume = ComponentVolume(4, 4, 5, 10)
        assertThrows(DownloadCancelled::class.java) {
            volume.receive(part, "restart", 4, "efgh".byteInputStream(), { true }) { _, _ -> }
        }
        assertThrows(DownloadInterrupted::class.java) {
            volume.receive(part, "append", 4, "fghi".byteInputStream(), { false }) { _, _ -> }
        }
        assertThrows(IllegalStateException::class.java) {
            volume.receive(part, "append", -1, "fghi".byteInputStream(), { false }) { _, _ -> }
        }
        assertEquals("abcdX", part.readText())
    }
}
