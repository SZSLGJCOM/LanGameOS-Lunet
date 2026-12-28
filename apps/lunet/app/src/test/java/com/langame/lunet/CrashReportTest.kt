package com.langame.lunet

import android.app.ApplicationExitInfo
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class CrashReportTest {
    @Test
    fun crashLoopGuardBlocksImmediateReLaunchAndAllowsAfterCooldown() {
        assertTrue(CrashReportStore.shouldLaunchViewer(10_000L, 0L))
        assertFalse(CrashReportStore.shouldLaunchViewer(11_500L, 10_000L))
        assertFalse(CrashReportStore.shouldLaunchViewer(12_999L, 10_000L))
        assertTrue(CrashReportStore.shouldLaunchViewer(13_000L, 10_000L))
        // Clock rollback must not permanently lock out crash reporting.
        assertTrue(CrashReportStore.shouldLaunchViewer(9_000L, 10_000L))
    }

    @Test
    fun pickRecentCrashExitSelectsOnlyRecentUnacknowledgedRealCrashes() {
        val now = 1_000_000L
        val exits = listOf(
            // Normal force-stop must never trigger a bug screen.
            AndroidExitDiagnostics.RecordedExit(now - 5_000L, ApplicationExitInfo.REASON_USER_REQUESTED, 0, "force stop", 100),
            // Exit self must never trigger a bug screen.
            AndroidExitDiagnostics.RecordedExit(now - 4_000L, ApplicationExitInfo.REASON_EXIT_SELF, 0, "self", 100),
            // Stale crash older than 5-minute window is ignored.
            AndroidExitDiagnostics.RecordedExit(now - 400_000L, ApplicationExitInfo.REASON_CRASH_NATIVE, 11, "old segv", 100),
            // Valid recent native crash.
            AndroidExitDiagnostics.RecordedExit(now - 10_000L, ApplicationExitInfo.REASON_CRASH_NATIVE, 11, "signal 11 (SIGSEGV)", 100),
        )
        val picked = CrashReportStore.pickRecentCrashExit(exits, lastAckMs = 0L, nowMs = now)
        assertNotNull(picked)
        assertEquals(ApplicationExitInfo.REASON_CRASH_NATIVE, picked!!.reason)
        assertEquals(now - 10_000L, picked.timestamp)
        // Once acknowledged, the same crash is not shown again.
        assertNull(CrashReportStore.pickRecentCrashExit(exits, lastAckMs = now - 10_000L, nowMs = now))

        // LMKD low-memory kills and Phantom Process / excessive-resource kills must also surface
        // cleanly so the user immediately sees why the session closed instead of a silent flash-exit.
        val lmkExit = listOf(
            AndroidExitDiagnostics.RecordedExit(now - 3_000L, ApplicationExitInfo.REASON_LOW_MEMORY, 0, "lmkd kill", 100),
        )
        assertEquals(
            ApplicationExitInfo.REASON_LOW_MEMORY,
            CrashReportStore.pickRecentCrashExit(lmkExit, lastAckMs = 0L, nowMs = now)?.reason,
        )
        val phantomExit = listOf(
            AndroidExitDiagnostics.RecordedExit(now - 2_000L, ApplicationExitInfo.REASON_EXCESSIVE_RESOURCE_USAGE, 0, "phantom", 100),
        )
        assertEquals(
            ApplicationExitInfo.REASON_EXCESSIVE_RESOURCE_USAGE,
            CrashReportStore.pickRecentCrashExit(phantomExit, lastAckMs = 0L, nowMs = now)?.reason,
        )
    }

    @Test
    fun diagnosticsInitExcludesCrashProcessFromMainAndRuntimeSetup() {
        assertTrue(LunetDiagnosticsInit.isCrashProcess("com.langame.lunet:crash"))
        assertFalse(LunetDiagnosticsInit.isCrashProcess("com.langame.lunet"))
        assertFalse(LunetDiagnosticsInit.shouldInitializeDiagnostics("com.langame.lunet:crash"))
        assertFalse(LunetDiagnosticsInit.shouldInitializeDiagnostics("com.langame.lunet:runtime"))
        assertTrue(LunetDiagnosticsInit.shouldInitializeDiagnostics("com.langame.lunet"))
    }

    private fun fallback(kind: String, detail: String): TakeoverError {
        val status = "id=7 route=Local state=Failed fallback=Some($kind) first_present=0 fallback $kind: $detail"
        val raw = requireNotNull(GuestLaunchStatus.fallback(status))
        assertEquals(kind, raw.kind)
        assertTrue(raw.detail.contains(detail))
        val shown = TakeoverError.launch(null, RepairContext(), fallback = raw)
        assertFalse(shown.message.contains(detail))
        return shown
    }

    @Test
    fun missingFramesOfferTheSameRecoveryForEveryGpu() {
        for (kind in listOf("NoFrame", "PresentationLost")) {
            val error = fallback(kind, "present failed on frame 42")
            assertTrue(error.message.contains("图形驱动"))
            assertTrue(error.message.contains("串流"))
            assertFalse(error.message.contains("Mali"))
            assertEquals(SessionRecovery.Retry, error.recovery)
        }
    }

    @Test
    fun crashAndPanicKeepDetailsOutOfThePlayerMessage() {
        val crash = fallback("SpawnFailed", "game_crashed exit_code=139 signal=11 (SIGSEGV) presented=420")
        assertEquals("游戏意外退出", crash.title)
        assertFalse(crash.message.contains("SIGSEGV"))
        val panic = fallback("SpawnFailed", "internal_panic: index out of bounds at foo.rs:42")
        assertTrue(panic.title.contains("Lunet"))
        assertFalse(panic.message.contains("index out of bounds"))
        for (error in listOf(crash, panic)) {
            assertEquals(SessionRecovery.Retry, error.recovery)
            assertTrue(error.body.contains("报告问题"))
            assertFalse(error.message.contains("Steam"))
        }
    }

    @Test
    fun componentDiagnosisDoesNotMistakeACatalogErrorForAMissingSteamImage() {
        val catalog = fallback("ComponentsInvalid", "unknown variant 'video', expected one of rootfs, rootfsSteam")
        assertTrue(catalog.message.contains("组件列表"))
        val generic = fallback("ComponentsInvalid", "DigestMismatch for Wine")
        assertTrue(generic.message.contains("校验失败"))
        val image = fallback("ComponentsInvalid", "missing /tmp/guest/rootfs")
        assertTrue(image.message.contains("镜像"))
        for (error in listOf(catalog, generic, image)) assertFalse(error.message.contains("Steam"))
        val steam = fallback("ComponentsInvalid", "RootfsSteam DigestMismatch")
        assertTrue(steam.message.contains("Steam 系统镜像"))
        assertTrue(steam.message.contains("重新导入"))
    }

    @Test
    fun onlyTheNativeFallbackFieldCanEndASessionAndItsExcerptKeepsBothEnds() {
        assertNull(GuestLaunchStatus.fallback("id=7 fallback=None first_present=1 stderr fallback=Some(SpawnFailed)"))
        assertNull(GuestLaunchStatus.fallback("id=7 fallback=Some("))
        val raw = GuestLaunchStatus.fallback("id=7 fallback=Some(NoFrame) first_present=0 fallback head\none\ntwo\nthree\nfour\nfive")
        assertEquals("head\ntwo\nthree\nfour\nfive", raw?.detail)
    }

    @Test
    fun cleanGuestExitDetectionIgnoresFailuresAndMatchesCleanStop() {
        assertTrue(LinuxSessionActivity.isCleanGuestExitStatus("first_present=1 session_kind=wineapp guest exited"))
        assertFalse(LinuxSessionActivity.isCleanGuestExitStatus("first_present=1 launch_error=steamworks_bridge_missing guest exited"))
        assertFalse(LinuxSessionActivity.isCleanGuestExitStatus("first_present=1 fallback=Some(SpawnFailed) guest exited"))
        assertFalse(LinuxSessionActivity.isCleanGuestExitStatus("first_present=1 running frames=120"))
    }

    @Test
    fun clipboardFormattingIncludesSummaryStackAndStderr() {
        val data = CrashReportData(
            timestampMs = 12345L,
            process = "com.langame.lunet:runtime",
            thread = "main",
            kind = CrashReportStore.KIND_RUNTIME_EXCEPTION,
            title = "游戏运行进程发生程序异常",
            summary = "IllegalStateException: test",
            stackTrace = "at Foo.bar(Foo.kt:10)",
            guestStderrTail = "wine: err: something",
        )
        val formatted = data.formattedForClipboard()
        assertTrue(formatted.contains("IllegalStateException: test"))
        assertTrue(formatted.contains("at Foo.bar(Foo.kt:10)"))
        assertTrue(formatted.contains("wine: err: something"))
        val probe = data.copy(guestStderrTail = "wine: err: something\n\n--- Native VFS SIGSYS Fallback ---\nnr=435")
        assertNull(probe.diagnosis())
        assertTrue(probe.formattedForClipboard().contains("nr=435"))
        val crash = data.copy(guestStderrTail = "game_crashed signal=11 (SIGSEGV)")
        assertNotNull(crash.diagnosis())
        assertNull(crash.copy(kind = CrashReportStore.KIND_LOW_MEMORY).diagnosis())
    }

    @Test
    fun readRecentGuestDiagnosticsBundlesTimelineMemAndSigsysFallback() {
        val dir = kotlin.io.path.createTempDirectory("lunet-crash-diag").toFile()
        try {
            val runDir = java.io.File(dir, "guest/run").apply { mkdirs() }
            java.io.File(runDir, "stderr_tail").writeText("wine: err: sample\n", Charsets.UTF_8)
            java.io.File(runDir, "session-events.jsonl").writeText(
                "{\"elapsed_ms\":0,\"stage\":\"session_start\"}\n{\"elapsed_ms\":4200,\"stage\":\"first_frame\"}\n",
                Charsets.UTF_8,
            )
            java.io.File(runDir, "mem-pressure.log").writeText("availMiB=512 totalMiB=12288\n", Charsets.UTF_8)
            java.io.File(runDir, "native-sigsys-fallback.log").writeText("native_direct_sigsys_fallback nr=435\n", Charsets.UTF_8)

            val out = CrashReportStore.readRecentGuestDiagnostics(dir)
            assertTrue(out.contains("wine: err: sample"))
            assertTrue(out.contains("--- Session Stage Timeline ---"))
            assertTrue(out.contains("\"stage\":\"first_frame\""))
            assertTrue(out.contains("--- Memory Pressure Snapshot ---"))
            assertTrue(out.contains("availMiB=512"))
            assertTrue(out.contains("--- Native VFS SIGSYS Fallback ---"))
            assertTrue(out.contains("nr=435"))
        } finally {
            dir.deleteRecursively()
        }
    }
}
