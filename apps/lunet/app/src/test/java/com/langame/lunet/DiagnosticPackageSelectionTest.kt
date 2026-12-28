package com.langame.lunet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import java.time.ZoneId

class DiagnosticPackageSelectionTest {
    private val zone = ZoneId.of("Asia/Shanghai")
    private val session = "0f8fad5b-d9cb-469f-a165-70867728950e"
    private fun line(message: String) = "{\"sessionId\":\"$session\",\"data\":{\"message\":\"$message\"}}"
    private val logs = listOf(
        "application" to listOf(line("app")),
        "startup" to listOf(line("device_report")),
        "crash" to listOf(line("boom")),
    )
    private val linux = listOf("1762861800000" to listOf("stderr.log" to "reason=guest_exited\n", "stage.log" to "stage\n"))

    @Test
    fun allCategoriesByDefaultIncludingLinuxSessions() {
        val names = DiagnosticPackage.entries("{}", logs, 1_762_861_800_000, zone, linuxSessions = linux).map { it.first }
        assertEquals(listOf("README.txt", "report.json", "sessions/$session/application.log", "sessions/$session/startup.log",
            "sessions/$session/crash.log", "linux-sessions/1762861800000/stderr.log", "linux-sessions/1762861800000/stage.log"), names)
    }

    @Test
    fun unselectedCategoriesAreLeftOutAndNamedInTheGuide() {
        val entries = DiagnosticPackage.entries("{}", logs, 1_762_861_800_000, zone,
            include = setOf("application"), linuxSessions = linux)
        assertEquals(listOf("README.txt", "report.json", "sessions/$session/application.log"), entries.map { it.first })
        val guide = entries.first().second
        assertTrue(guide.contains("本包没有包含：启动记录、崩溃记录、Linux 会话日志"))
        val withLinux = DiagnosticPackage.entries("{}", logs, 1_762_861_800_000, zone,
            include = setOf(DiagnosticPackage.LINUX_SESSIONS), linuxSessions = linux)
        assertEquals(listOf("README.txt", "report.json", "linux-sessions/1762861800000/stderr.log",
            "linux-sessions/1762861800000/stage.log"), withLinux.map { it.first })
    }

    @Test
    fun hostileSessionIdsAndFileNamesAreDropped() {
        val entries = DiagnosticPackage.entries("{}", emptyList(), 1, zone,
            linuxSessions = listOf("../x" to listOf("stderr.log" to "a"), "1762861800000" to listOf("../../evil.log" to "b")))
        assertEquals(listOf("README.txt", "report.json"), entries.map { it.first })
    }

    @Test
    fun singleSessionPackageAndSecondRedactionLayer() {
        val entries = DiagnosticPackage.sessionEntries("1762861800000", listOf("stderr.log" to "password=hunter2 a@b.cn"),
            "guest_exited", 1_762_861_900_000, zone)
        assertEquals(listOf("README.txt", "linux-sessions/1762861800000/stderr.log"), entries.map { it.first })
        assertTrue(entries.first().second.contains("guest_exited"))
        val redacted = DiagnosticPackage.redacted(entries + ("report.json" to "{\"token\":\"t-1\"}"))
        assertEquals(entries.first(), redacted.first())
        assertEquals("password=[REDACTED] [EMAIL]", redacted[1].second)
        assertEquals("{\"token\":\"[REDACTED]\"}", redacted[2].second)
        assertFalse(redacted.any { it.second.contains("hunter2") })
    }

    @Test
    fun preparedPackagesExpireAfterTheirTtl() {
        val now = 10_000_000L
        val files = listOf("old.zip" to now - DiagnosticPackage.SHARE_TTL_MS, "new.zip" to now - 1_000)
        assertEquals(listOf("old.zip"), DiagnosticPackage.stale(files, now))
    }

    @Test
    fun reportTextForSessionsAndPrivacy() {
        assertEquals("正常结束", DiagnosticReportText.sessionTitle("session_end"))
        assertTrue(DiagnosticReportText.sessionTitle("no_first_frame").startsWith("没有画面"))
        assertTrue(DiagnosticReportText.PRIVACY.contains("没有遥测"))
        assertTrue(DiagnosticReportText.PRIVACY.contains("再脱敏一次"))
        val log = SessionLog("1762861800000", 1_762_861_800_000, "guest_exited", 2048, listOf("stderr.log"))
        assertEquals("11月11日 19:50 结束 · 2.0 KB", DiagnosticReportText.sessionDescription(log, zone))
        assertTrue(DiagnosticReportText.keepLine(20, 10, 30).contains("会话日志最多 10 份"))
    }
}
