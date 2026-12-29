package com.langame.lunet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assume.assumeTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import java.io.File
import java.nio.file.Files

class SteamDownloadRecordTest {
    @get:Rule val temp = TemporaryFolder()

    private val sources = "Got 3 download sources and 0 caching proxies via ContentServerDirectoryService::BYieldingGetServersForSteamPipe (CellID 1 / Launcher 0)"
    private val failure = "HTTP (CDN,1) - node.example (192.0.2.1): OpenConnection - ERROR: timeout waiting for HTTP request"
    private fun log() = File(temp.newFolder("logs"), "content_log.txt")

    @Test
    fun latestSelectionDoesNotInheritPreviousTransfers() {
        val file = log()
        file.writeText("""
            [2026-11-08 09:32:01] Current download rate: 100.000 Mbps
            [2026-11-08 09:32:02] $failure
            [2026-11-08 09:32:03] $sources
            [2026-11-08 09:32:04] HTTP (CDN,1) - node.example: Closing connection
            [2026-11-08 09:32:05] Current download rate: 12,500 Mbps
            [2026-11-08 09:32:06] $failure
            [2026-11-08 09:32:07] Current download rate: 16.000 Mbps
            [2026-11-08 09:32:08] Current download rate: 20.500 Mbps https://host.example/private
        """.trimIndent())
        assertEquals(SteamDownloadRecord("2026-11-08 09:32:07", 3, 2_000_000L, 1), SteamDownloadRecord.read(temp.root))
        file.appendText("\n[2026-11-08 10:00:00] Client version: 1\n")
        assertNull(SteamDownloadRecord.read(temp.root))
        file.appendText("[2026-11-08 10:00:05] Current download rate: 8,512 Mbps\n")
        assertEquals(SteamDownloadRecord("2026-11-08 10:00:05", null, 1_064_000L, 0), SteamDownloadRecord.read(temp.root))
        file.appendText("[2026-11-08 10:01:05] Current download rate: 0.000 Mbps\n")
        assertEquals(0L, SteamDownloadRecord.read(temp.root)?.bytesPerSecond)
    }

    @Test
    fun onlyRecentCompleteRecordsAreShown() {
        assertNull(SteamDownloadRecord.read(temp.root))
        val file = log()
        file.writeText("[2026-11-08 09:32:03] $sources\n" + "a".repeat(65536) + "\n")
        assertNull(SteamDownloadRecord.read(temp.root))
        file.appendText("[2026-11-08 09:32:05] $failure\n")
        assertEquals(SteamDownloadRecord("2026-11-08 09:32:05", null, null, 1), SteamDownloadRecord.read(temp.root))
        file.writeText("[2026-11-08 09:32:07] Current download rate: NaN Mbps\n")
        assertNull(SteamDownloadRecord.read(temp.root))
    }

    @Test
    fun ignoresLinkedContentLog() {
        val target = temp.newFile("outside.txt").apply { writeText("[2026-11-08 10:00:05] $sources\n") }
        val path = log().toPath()
        assumeTrue(runCatching { Files.createSymbolicLink(path, target.toPath()) }.isSuccess)
        assertNull(SteamDownloadRecord.read(temp.root))
    }
}
