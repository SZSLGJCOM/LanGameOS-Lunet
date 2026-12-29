package com.langame.lunet

import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import java.io.ByteArrayInputStream
import java.net.HttpURLConnection
import java.net.URL

class UpdateTransferTest {
    @get:Rule val root = TemporaryFolder()
    private val first = "https://a.example.org/client.apk"
    private val second = "https://b.example.org/client.apk"
    private val sources = listOf(first, second)
    private val payload = "original".toByteArray()
    private val spec = UpdateFile(payload.size.toLong(), UpdateProtocol.sha(payload), sources)
    private class Response(
        target: URL,
        val status: Int = 200,
        val data: ByteArray,
        val range: String? = null,
        val redirect: String? = null,
    ) : HttpURLConnection(target) {
        var closed = false
        override fun connect() = Unit
        override fun disconnect() { closed = true }
        override fun usingProxy() = false
        override fun getResponseCode() = status
        override fun getInputStream() = ByteArrayInputStream(data)
        override fun getHeaderField(name: String?) = when (name) {
            "Content-Range" -> range
            "Location" -> redirect
            else -> null
        }
    }

    @Test fun bundledCatalogAvoidsAFalseUpdateButNeverMasksAnImportedCatalog() {
        val active = root.root.resolve("setup.json")
        val seed = """{"catalog":"初始配置"}"""
        val bytes = seed.toByteArray()
        val setup = UpdateFile(bytes.size.toLong(), UpdateProtocol.sha(bytes), emptyList())
        assertTrue(setup.matchesSetup(active) { seed })
        assertFalse(setup.matchesSetup(active) { null })
        assertFalse(setup.matchesSetup(active) { seed + "\n" })
        active.writeText(seed.replace("初始", "其他"))
        assertFalse(setup.matchesSetup(active) { error("Must use installed bytes") })
        active.writeBytes(bytes)
        assertTrue(setup.matchesSetup(active) { error("Must use installed bytes") })
    }

    @Test fun anUnavailableFeedOnlyAllowsAnIntactNewerDownload() {
        val release = UpdateRelease("stable", 5, "signed", "", AppRelease("0.0.5", 15, spec), null)
        val job = UpdateTransfer({ false }, { false }) { error("Must not use the network") }
        val file = root.newFile(spec.sha256 + ".apk")
        file.writeBytes(payload.copyOf(3))
        assertFalse(job.hasDownloadedApp(root.root, release, 13))
        assertEquals(3L, file.length())
        file.writeBytes(ByteArray(payload.size))
        assertFalse(job.hasDownloadedApp(root.root, release, 13))
        file.writeBytes(payload)
        assertTrue(job.hasDownloadedApp(root.root, release, 13))
        assertFalse(job.hasDownloadedApp(root.root, release, 15))
        assertFalse(job.hasDownloadedApp(root.root, release.copy(app = null), 13))
    }

    @Test fun installerRetryReusesOnlyAnIntactCachedApk() {
        val file = root.newFile(spec.sha256 + ".apk")
        file.writeBytes(payload)
        var requests = 0
        val job = UpdateTransfer({ it in sources }, { false }) {
            requests++
            Response(it, data = payload)
        }
        assertNull(job.obtain(spec, file, sources, {}))
        assertEquals(0, requests)

        file.writeBytes(ByteArray(payload.size))
        assertEquals(first, job.obtain(spec, file, sources, {}))
        assertEquals(1, requests)
        assertArrayEquals(payload, file.readBytes())
    }

    @Test fun interruptedPrimaryResumesOnSecondSourceWithValidatedOffset() {
        val requests = mutableListOf<Response>()
        val job = UpdateTransfer({ it in sources }, { false }) {
            if (it.toString() == first) Response(it, data = payload.copyOf(3)).also(requests::add)
            else Response(it, 206, payload.drop(3).toByteArray(), "bytes 3-7/8").also(requests::add)
        }
        val file = root.newFile()
        assertEquals(second, job.obtain(spec, file, sources, {}))
        assertArrayEquals(payload, file.readBytes())
        assertEquals("bytes=3-", requests.last().getRequestProperty("Range"))
        assertTrue(requests.all { it.closed })
    }

    @Test fun slowResumedApkUsesItsSignedBackupAndCanReturnIfItIsMissing() {
        val data = ByteArray(2 * 1024 * 1024) { it.toByte() }
        val release = UpdateFile(data.size.toLong(), UpdateProtocol.sha(data), sources)
        for (missing in listOf(false, true)) {
            val prefix = data.size / 2
            val file = root.newFile().apply { writeBytes(data.copyOf(prefix)) }
            val requests = mutableListOf<Response>()
            var now = 0L
            var resume = 0
            val job = UpdateTransfer({ it in sources }, { false }, autoSwitch = true, clock = { now }) { url ->
                val offset = file.length().toInt()
                if (url.toString() == second) resume = offset
                val reply = if (missing && url.toString() == second) Response(url, 404, byteArrayOf())
                    else Response(url, 206, data.copyOfRange(offset, data.size), "bytes $offset-${data.lastIndex}/${data.size}")
                reply.also(requests::add)
            }
            val route = job.obtain(release, file, sources, { now += 8_000_000_000L })
            assertEquals(if (missing) first else second, route)
            assertEquals(if (missing) listOf(first, second, first) else sources, requests.map { it.url.toString() })
            assertTrue(resume in (prefix + 1) until data.size)
            assertEquals("bytes=$resume-", requests[1].getRequestProperty("Range"))
            assertTrue(requests.all { it.closed })
            assertArrayEquals(data, file.readBytes())
        }
    }

    @Test fun manualAndSingleSourceDownloadsNeverYieldToTheSpeedWindow() {
        val data = ByteArray(1024 * 1024)
        val release = UpdateFile(data.size.toLong(), UpdateProtocol.sha(data), sources)
        for (manual in listOf(true, false)) {
            val file = root.newFile()
            var requests = 0
            val job = UpdateTransfer({ it in sources }, { false }, autoSwitch = !manual,
                clock = { error("No alternate route") }) { url ->
                requests++
                Response(url, data = data)
            }
            job.obtain(release, file, if (manual) sources else listOf(first), {})
            assertEquals(1, requests)
            assertArrayEquals(data, file.readBytes())
        }
    }

    @Test fun corruptPrefixFromPrimaryCanBeRepairedBySameBackupWithoutRange() {
        val requests = mutableListOf<Response>()
        val job = UpdateTransfer({ it in sources }, { false }) { url ->
            when (requests.size) {
                0 -> Response(url, data = ByteArray(3))
                1 -> Response(url, 206, payload.drop(3).toByteArray(), "bytes 3-7/8")
                2 -> Response(url, data = payload)
                else -> throw AssertionError("Unexpected retry")
            }.also(requests::add)
        }
        val file = root.newFile()
        job.obtain(spec, file, sources, {})
        assertEquals(listOf(first, second, second), requests.map { it.url.toString() })
        assertEquals(listOf(null, "bytes=3-", null), requests.map { it.getRequestProperty("Range") })
        assertTrue(requests.all { it.closed })
        assertArrayEquals(payload, file.readBytes())
    }

    @Test fun corruptResumedResponseGetsOnlyOneFullRetryAndStillRequiresDigest() {
        val file = root.newFile().apply { writeBytes(ByteArray(3)) }
        var calls = 0
        val job = UpdateTransfer({ true }, { false }) { url ->
            when (++calls) {
                1 -> Response(url, 206, ByteArray(5), "bytes 3-7/8")
                2 -> Response(url, data = ByteArray(8))
                else -> throw AssertionError("Unexpected retry")
            }
        }
        assertThrows(IllegalStateException::class.java) { job.obtain(spec, file, listOf(first), {}) }
        assertEquals(2, calls)
        assertFalse(file.exists())
    }

    @Test fun offlineResumeSkipsExistingBytesAndRepairsCorruptPrefixWithoutNetwork() {
        val file = root.newFile().apply { writeBytes(payload.copyOf(3)) }
        val job = UpdateTransfer({ true }, { false }) { throw AssertionError("Network in offline mode") }
        val skipped = mutableListOf<Long>()
        var opens = 0
        fun open() = object : ByteArrayInputStream(payload) {
            override fun skip(n: Long): Long = super.skip(n).also(skipped::add)
        }.also { opens++ }
        assertNull(job.obtain(spec, file, sources, {}, ::open))
        assertEquals(1, opens)
        assertEquals(listOf(3L), skipped)
        assertArrayEquals(payload, file.readBytes())
        file.writeBytes(ByteArray(3))
        job.obtain(spec, file, sources, {}, ::open)
        assertEquals(3, opens)
        assertArrayEquals(payload, file.readBytes())
    }

    @Test fun truncatedOfflineInputCannotOverwriteLongerCheckpoint() {
        val file = root.newFile().apply { writeBytes(payload.copyOf(3)) }
        val job = UpdateTransfer({ true }, { false }) { throw AssertionError("Network in offline mode") }
        assertThrows(java.io.IOException::class.java) {
            job.obtain(spec, file, sources, {}) { ByteArrayInputStream(ByteArray(2)) }
        }
        assertArrayEquals(payload.copyOf(3), file.readBytes())
    }

    @Test fun offlineVolumeResumeSkipsOnlyLocalPrefixEvenWhenStreamCannotSeek() {
        val file = root.newFile().apply { writeBytes(payload.copyOf(5)) }
        val secondVolume = object : ByteArrayInputStream(payload.copyOfRange(4, 8)) {
            override fun skip(n: Long) = 0L
        }
        val progress = mutableListOf<Long>()
        UpdateTransfer({ false }, { false }).copy(secondVolume, file, 5, 8, skip = 1) { progress.add(it) }
        assertEquals(listOf(8L), progress)
        assertArrayEquals(payload, file.readBytes())
    }

    @Test fun cancellingWhileSkippingOfflineDataPreservesCheckpoint() {
        val file = root.newFile().apply { writeBytes(payload.copyOf(3)) }
        var cancelled = false
        val input = object : ByteArrayInputStream(payload) {
            override fun skip(n: Long) = super.skip(n).also { cancelled = true }
        }
        val job = UpdateTransfer({ false }, { cancelled })
        assertThrows(DownloadCancelled::class.java) { job.obtain(spec, file, sources, {}) { input } }
        assertArrayEquals(payload.copyOf(3), file.readBytes())
    }

    @Test fun wrongRangeNeverAppendedAndIgnoredRangeRestartsFromZero() {
        val file = root.newFile().apply { writeBytes(payload.take(2).toByteArray()) }
        val job = UpdateTransfer({ true }, { false }) {
            if (it.toString() == first) Response(it, 206, payload, "bytes 0-7/8")
            else {
                assertEquals(2L, file.length())
                Response(it, data = payload)
            }
        }
        job.obtain(spec, file, sources, {})
        assertArrayEquals(payload, file.readBytes())
    }

    @Test fun corruptFullPartAndCorruptFirstSourceCannotPoisonSecond() {
        val file = root.newFile().apply { writeBytes(ByteArray(payload.size)) }
        var calls = 0
        val job = UpdateTransfer({ true }, { false }) { url ->
            calls++
            Response(url, data = if (url.toString() == first) ByteArray(payload.size) else payload)
        }
        job.obtain(spec, file, sources, {})
        assertEquals(2, calls)
        assertArrayEquals(payload, file.readBytes())
        job.obtain(spec, file, sources, {})
        assertEquals(2, calls)
    }

    @Test fun rejectUntrustedRedirectBeforeOpeningItAndBoundUnspecifiedLength() {
        var calls = 0
        val job = UpdateTransfer({ it in sources }, { false }) {
            calls++
            Response(it, 302, payload, redirect = "https://untrusted.example.org/manifest.json")
        }
        assertThrows(IllegalStateException::class.java) { job.document(first) }
        assertEquals(1, calls)
        assertThrows(IllegalArgumentException::class.java) {
            UpdateTransfer.readDocument(ByteArrayInputStream(ByteArray(65537)))
        }
    }

    @Test fun cancellationAndOfflineFailureNeverFallThroughToNetwork() {
        val file = root.newFile()
        val job = UpdateTransfer({ true }, { false }) { throw AssertionError("Network in offline mode") }
        assertThrows(IllegalStateException::class.java) {
            job.obtain(spec, file, sources, {}) { ByteArrayInputStream(ByteArray(payload.size)) }
        }
        assertFalse(file.exists())
        val cancelled = UpdateTransfer({ true }, { true }) { throw AssertionError("Cancelled") }
        assertThrows(DownloadCancelled::class.java) { cancelled.obtain(spec, file, sources, {}) }
    }
}
