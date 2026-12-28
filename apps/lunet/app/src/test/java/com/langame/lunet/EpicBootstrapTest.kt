package com.langame.lunet

import java.io.IOException
import java.net.HttpURLConnection
import java.net.URL
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

class EpicBootstrapTest {
    @get:Rule val temp = TemporaryFolder()
    @Test fun monoPackagesAreBoundToTheirOfficialFileAndArchitecture() {
        val arm = EpicBootstrap.Package.MonoArm64
        val x86 = EpicBootstrap.Package.MonoX86
        assertTrue(arm.allows(URL("https://dl.winehq.org/wine/wine-mono/11.3.0/wine-mono-11.3.0-arm64.msi")))
        assertFalse(arm.allows(URL(x86.source)))
        assertFalse(arm.allows(URL(arm.source.replace("https:", "http:"))))
        assertFalse(x86.allows(URL(x86.source.replace("winehq.org", "winehq.org.example.com"))))
        assertFalse(EpicBootstrap.Package.Launcher.allows(URL(arm.source)))
        assertNotEquals(arm.sha256, x86.sha256)
    }

    private val hash = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad" // SHA-256("abc")

    private class Reply(
        val body: String, val status: Int = 200, val range: String? = null, val length: Long = body.length.toLong(),
    ) : HttpURLConnection(URL("https://example.invalid")) {
        var closed = false
        override fun connect() = Unit
        override fun usingProxy() = false
        override fun disconnect() { closed = true }
        override fun getResponseCode() = status
        override fun getContentLengthLong() = length
        override fun getHeaderField(name: String?) = if (name == "Content-Range") range else null
        override fun getInputStream() = body.byteInputStream()
    }

    @Test fun resumeAfterInterruptionAndReuseOnlyValidatedCompleteBytes() {
        val file = temp.newFile()
        val truncated = Reply("ab", length = 3)
        assertThrows(IOException::class.java) {
            EpicBootstrap.transfer(file, 3, hash, { true }, { _, _ -> }) { truncated }
        }
        assertTrue(truncated.closed)
        assertEquals("ab", file.readText())
        val tail = Reply("c", 206, "bytes 2-2/3")
        val events = mutableListOf<Long>()
        EpicBootstrap.transfer(file, 3, hash, { true }, { position, _ -> events += position }) { start ->
            assertEquals(2L, start)
            tail
        }
        assertEquals(listOf(2L, 3L), events)
        assertTrue(tail.closed)
        assertEquals("abc", file.readText())
        EpicBootstrap.transfer(file, 3, hash, { true }, { _, _ -> }) { error("already complete") }
        file.writeText("bad")
        assertThrows(IllegalStateException::class.java) {
            EpicBootstrap.transfer(file, 3, hash, { true }, { _, _ -> }) { error("already complete") }
        }
        assertEquals(0L, file.length())
    }

    @Test fun invalidRangeNeverAppendsAndFullResponseRestarts() {
        val file = temp.newFile().apply { writeText("a") }
        for (reply in listOf(Reply("bc", 206, "bytes 0-1/3"), Reply("bx", 206, "bytes 1-2/3", 400),
                Reply("new build"), Reply("error", 403))) {
            assertThrows(IllegalStateException::class.java) {
                EpicBootstrap.transfer(file, 3, hash, { true }, { _, _ -> }) { reply }
            }
            assertTrue(reply.closed)
            assertEquals("a", file.readText())
        }
        EpicBootstrap.transfer(file, 3, hash, { true }, { _, _ -> }) { Reply("abc") }
        assertEquals("abc", file.readText())
    }

    @Test fun cancellationPreservesPartialDataAndClosesConnection() {
        val file = temp.newFile().apply { writeText("a") }
        val reply = Reply("abc")
        var active = true
        assertThrows(DownloadCancelled::class.java) {
            EpicBootstrap.transfer(file, 3, hash, { active }, { _, _ -> }) { active = false; reply }
        }
        assertTrue(reply.closed)
        assertEquals("a", file.readText())
    }

    @Test fun restrictInstallerRedirectsToReviewedOrigins() {
        val host = "epicgames-download1.akamaized.net"
        assertTrue(EpicBootstrap.accepts(URL("https://launcher-public-service-prod06.ol.epicgames.com/")))
        assertFalse(EpicBootstrap.accepts(URL("https://content-download-egs.distro.on.epicgames.com/")))
        assertTrue(EpicBootstrap.accepts(URL("https://$host/path?query=valid")))
        for (url in listOf("https://$host.other.invalid/", "http://$host", "https://user@$host",
                "https://$host:8080", "https://$host/#other", "https://$host@other.invalid/")) {
            assertFalse(EpicBootstrap.accepts(URL(url)))
        }
    }

    @Test fun manualPeIsSeparateFromThePinnedAutomaticInstaller() {
        val pe = ByteArray(128).apply {
            set(0, 77); set(1, 90); set(60, 64); set(64, 80); set(65, 69)
        }
        val file = EpicClientFiles.stage(temp.root, pe.inputStream(), exe = true) { true }
        assertTrue(file.name.endsWith(".exe"))
        assertThrows(IllegalStateException::class.java) {
            EpicClientFiles.stage(temp.root, pe.inputStream(), exe = true, official = EpicBootstrap.Package.Launcher) { true }
        }
        assertThrows(IllegalArgumentException::class.java) {
            EpicClientFiles.stage(temp.root, "fake".byteInputStream(), exe = true) { true }
        }
        assertEquals(listOf(file), file.parentFile!!.listFiles()!!.toList())
    }
}
