package com.langame.lunet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Assume.assumeTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import java.io.File
import java.nio.file.Files

class DiagnosticSessionLogsTest {
    @get:Rule val temp = TemporaryFolder()

    private fun setup(): Triple<File, File, DiagnosticSessionLogs> {
        val runtime = temp.newFolder("run")
        val root = File(temp.root, "session-logs")
        return Triple(runtime, root, DiagnosticSessionLogs(runtime, root))
    }

    @Test
    fun archivesOncePerSessionEndWithWriteTimeRedaction() {
        val (runtime, _, logs) = setup()
        File(runtime, "stderr_tail").writeText("reason=steam_present_unavailable\n---\ntoken=abc peer 192.168.0.9\n")
        File(runtime, "guest-stage.log").writeText("lunet-guest-stage stage=spawn\n")
        File(runtime, "unrelated.sock").writeText("x")
        File(runtime, "stderr_tail").setLastModified(1_762_861_800_000)
        val archived = logs.archiveLatest()!!
        assertEquals("1762861800000", archived.id)
        assertEquals("steam_present_unavailable", archived.reason)
        assertEquals(listOf("stderr.log", "stage.log", "restart-estimate.log"), archived.files)
        assertNull("same session end is archived once", logs.archiveLatest())
        val files = logs.read(archived.id).toMap()
        assertTrue(files.getValue("stderr.log").contains("token=[REDACTED]"))
        assertTrue(files.getValue("stderr.log").contains("[IP]"))
        assertFalse(files.containsKey("unrelated.sock"))
        assertFalse(files.containsKey("meta.txt"))
        val estimate = files.getValue("restart-estimate.log")
        assertTrue(estimate.contains("fallback"))
        assertTrue(estimate.contains("not a verdict"))
        assertTrue(estimate.contains("clock and uptime"))
        assertFalse(estimate.contains("boot id", ignoreCase = true))
        assertEquals(listOf(archived.id), logs.list().map { it.id })
    }

    @Test
    fun recordsTheSessionKindWhenKnown() {
        val (runtime, root, logs) = setup()
        File(runtime, "stderr_tail").writeText("reason=no_first_frame\n")
        File(runtime, "stderr_tail").setLastModified(1_762_861_800_000)
        var asked = 0L
        val archived = logs.archiveLatest { asked = it; "steam" }!!
        assertEquals(1_762_861_800_000, asked)
        assertEquals("steam", archived.kind)
        assertEquals("steam", logs.list().single().kind)
        // A kind that is not a plain code is not written.
        File(runtime, "stderr_tail").setLastModified(1_762_861_900_000)
        assertNull(logs.archiveLatest { "steam\nreason=x" }!!.kind)
        assertNull(DiagnosticSessionLogs(runtime, root).list().first().kind)
    }

    @Test
    fun nothingToArchiveWithoutAStderrTail() {
        val (_, _, logs) = setup()
        assertNull(logs.archiveLatest())
        assertEquals(emptyList<SessionLog>(), logs.list())
    }

    @Test
    fun symbolicLinksAreNeverFollowed() {
        val (runtime, _, logs) = setup()
        val secret = temp.newFile("secret.txt").apply { writeText("do not copy") }
        val linked = runCatching { Files.createSymbolicLink(File(runtime, "guest-stage.log").toPath(), secret.toPath()) }
        assumeTrue("symbolic links unavailable on this host", linked.isSuccess)
        File(runtime, "stderr_tail").writeText("reason=guest_exited\n")
        val archived = logs.archiveLatest()!!
        assertEquals(listOf("stderr.log", "restart-estimate.log"), archived.files)
    }

    @Test
    fun deleteOnlyTouchesOwnArchiveDirectories() {
        val (runtime, root, logs) = setup()
        File(runtime, "stderr_tail").writeText("reason=host-stop\n")
        val archived = logs.archiveLatest()!!
        val outside = temp.newFolder("1762861800001")
        assertFalse(logs.delete("../${outside.name}"))
        assertFalse(logs.delete("not-an-id"))
        assertTrue(outside.isDirectory)
        assertTrue(logs.delete(archived.id))
        assertFalse(File(root, archived.id).exists())
        assertEquals(0, logs.clear())
    }

    @Test
    fun retentionKeepsTheNewestAndDropsOldOnes() {
        val items = listOf("a" to 1_000L, "b" to 3_000L, "c" to 2_000L, "d" to 4_000L)
        assertEquals(listOf("a", "c"), LocalRetention.excess(items, keep = 2, nowMs = 4_000, maxAgeMs = null))
        assertEquals(listOf("a"), LocalRetention.excess(items, keep = 10, nowMs = 4_000, maxAgeMs = 2_500))
        assertEquals(emptyList<String>(), LocalRetention.excess(items, keep = 4, nowMs = 4_000, maxAgeMs = null))
        val (runtime, _, logs) = setup()
        for (i in 0 until 3) {
            File(runtime, "stderr_tail").apply { writeText("reason=session_end\n"); setLastModified(1_762_861_800_000 + i * 1000L) }
            logs.archiveLatest()
        }
        assertEquals(1, logs.retain(keep = 2, nowMs = 1_762_861_803_000))
        assertEquals(listOf("1762861802000", "1762861801000"), logs.list().map { it.id })
    }

    @Test
    fun reasonParsingIsStrict() {
        assertEquals("no_first_frame", DiagnosticSessionLogs.reasonOf("reason=no_first_frame\n---\n"))
        assertEquals("unknown", DiagnosticSessionLogs.reasonOf("reason=../../etc\n"))
        assertEquals("unknown", DiagnosticSessionLogs.reasonOf("garbage"))
    }

    @Test
    fun writesRestartEstimateIntoTheAuthoritativeDirectory() {
        val (runtime, root, logs) = setup()
        File(runtime, "stderr_tail").writeText("reason=guest_exited\n")
        File(runtime, "stderr_tail").setLastModified(1_762_861_800_000)
        val archived = logs.archiveLatest(
            startedAtOf = { 1_762_861_000_000L },
            nowWallMs = 1_762_861_800_000L,
            uptimeMs = 60_000L,
        )!!
        val dir = File(root, archived.id)
        val estimateFile = File(dir, "restart-estimate.log")
        val meta = File(dir, "meta.txt").readText()
        assertTrue(estimateFile.isFile)
        assertTrue(Regex("[a-z-]{1,32}\\.log").matches(estimateFile.name))
        assertTrue(estimateFile.readText().contains("probably restarted"))
        assertTrue(estimateFile.readText().contains("Estimated boot time: 1762861740000"))
        assertTrue(estimateFile.readText().contains("clock change can fake it"))
        assertTrue(estimateFile.readText().contains("not a definite restart verdict"))
        assertEquals("guest_exited", archived.reason)
        assertTrue(meta.contains("reason=guest_exited"))
        assertTrue(meta.contains("endedAtMs=1762861800000"))
        assertFalse(meta.contains("probably restarted"))
        assertFalse(meta.contains("boot id", ignoreCase = true))
        assertFalse(meta.contains("BOOT_COUNT"))
        assertEquals(estimateFile.readText(), logs.read(archived.id).toMap().getValue("restart-estimate.log"))
    }

    @Test
    fun restartEstimateDoesNotAppearWhenBootIsEarlierThanSessionStart() {
        val (runtime, _, logs) = setup()
        File(runtime, "stderr_tail").writeText("reason=guest_exited\n")
        File(runtime, "stderr_tail").setLastModified(1_762_861_800_000)
        val archived = logs.archiveLatest(
            startedAtOf = { 1_762_861_000_000L },
            nowWallMs = 1_762_861_800_000L,
            uptimeMs = 1_000_000L,
        )!!
        val text = logs.read(archived.id).toMap().getValue("restart-estimate.log")
        assertTrue(text.contains("does not appear to have restarted"))
        assertTrue(text.contains("Estimated boot time: 1762860800000"))
        assertFalse(text.contains("probably restarted"))
    }

    @Test
    fun clockCorrectionWithinSlackIsNotWrittenAsARestart() {
        val (runtime, _, logs) = setup()
        File(runtime, "stderr_tail").writeText("reason=guest_exited\n")
        File(runtime, "stderr_tail").setLastModified(1_762_861_800_000)
        val archived = logs.archiveLatest(
            startedAtOf = { 1_762_861_000_000L },
            nowWallMs = 1_762_861_800_000L,
            uptimeMs = 770_000L,
        )!!
        val text = logs.read(archived.id).toMap().getValue("restart-estimate.log")
        assertTrue(text.contains("does not appear to have restarted"))
        assertTrue(text.contains("Estimated boot time: 1762861030000"))
        assertFalse(text.contains("probably restarted"))
    }
}
