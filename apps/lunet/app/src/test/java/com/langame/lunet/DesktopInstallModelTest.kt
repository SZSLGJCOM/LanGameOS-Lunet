package com.langame.lunet

import org.junit.Assert.assertEquals
import org.junit.Test

class DesktopInstallModelTest {
    private val notInstalled = DesktopPlan(readiness = "needsComponents", installId = "plasma", downloadBytes = 356_501_109,
        downloadedBytes = 1_000, installBytes = 1_269_566_006, version = null)

    @Test
    fun autoInstallOnlyStartsForAnUntouchedLocalDesktop() {
        val fresh = notInstalled.copy(bundled = true, downloadedBytes = 0)
        fun starts(plan: DesktopPlan, prepare: DesktopPrepare? = null) =
            DesktopInstallModel.autoInstall(DesktopInstallModel.idle(plan, prepare))
        assertEquals(true, starts(fresh))
        assertEquals(false, starts(fresh.copy(bundled = false)))
        assertEquals(false, starts(fresh.copy(readiness = "unsupported")))
        assertEquals(false, starts(fresh.copy(blocked = "noCandidate")))
        assertEquals(false, starts(fresh.copy(discarded = true)))
        assertEquals(false, starts(fresh.copy(downloadedBytes = 1)))
        val local = DesktopPlan("ready", bundled = true)
        assertEquals(true, starts(local, DesktopPrepare("idle")))
        assertEquals(false, starts(local.copy(discarded = true), DesktopPrepare("idle")))
        assertEquals(false, starts(local, DesktopPrepare("cancelled", resumeBytes = 42)))
        for (step in listOf("running", "done", "failed")) assertEquals(false, starts(local, DesktopPrepare(step)))
        val progress = DesktopInstallState.Installing(DesktopInstallStep.Download, 23, bundled = true)
        assertEquals("读取内置桌面包  23%", SystemTabEntries.progressLine(progress))
        assertEquals(DesktopInstallState.Failed(DesktopInstallFailure.VerifyFailed, false),
            DesktopInstallModel.failure(DesktopInstallStep.Download, false, "invalid size", bundled = true))
    }

    @Test
    fun idleStateFollowsThePlanThenThePreUnpack() {
        assertEquals(DesktopInstallState.NotInstalled(356_501_109, 1_269_566_006, 1_000), DesktopInstallModel.idle(notInstalled, null))
        assertEquals(DesktopInstallState.Unsupported, DesktopInstallModel.idle(DesktopPlan(readiness = "unsupported"), null))
        for (blocked in listOf("noCandidate", "noSource")) {
            val state = DesktopInstallModel.idle(notInstalled.copy(installId = null, blocked = blocked), null)
            assertEquals(true, state is DesktopInstallState.NeedsSetup)
        }
        assertEquals(true, DesktopInstallModel.idle(DesktopPlan("needsComponents"), null) is DesktopInstallState.NeedsSetup)
        val installed = DesktopPlan(readiness = "ready", installBytes = 1_269_566_006, version = "2026.11.12")
        assertEquals(DesktopInstallState.Ready("2026.11.12"), DesktopInstallModel.idle(installed, DesktopPrepare("done")))
        assertEquals(DesktopInstallState.Installing(DesktopInstallStep.Prepare, 40),
            DesktopInstallModel.idle(installed, DesktopPrepare("running", 40)))
        assertEquals(DesktopInstallState.Failed(DesktopInstallFailure.VerifyFailed, true),
            DesktopInstallModel.idle(installed, DesktopPrepare("failed", code = "verify_failed")))
        // Installed but the unpack never finished: 「安装」 runs the unpack only.
        assertEquals(DesktopInstallState.NotInstalled(installBytes = 1_269_566_006), DesktopInstallModel.idle(installed, DesktopPrepare("idle")))
        assertEquals(DesktopInstallState.NotInstalled(installBytes = 1_269_566_006), DesktopInstallModel.idle(installed, DesktopPrepare("cancelled")))
    }

    @Test
    fun aPausedUnpackIsABreakpointNeverReady() {
        val installed = DesktopPlan(readiness = "ready", installBytes = 1_269_566_006, version = "2026.11.12")
        // Paused (idle in a new process, or cancelled): 「未安装」 with 「继续安装」 for the payload size.
        for (state in listOf("idle", "cancelled")) {
            assertEquals(DesktopInstallState.NotInstalled(installBytes = 1_269_566_006, downloadedBytes = 356_501_109),
                DesktopInstallModel.idle(installed, DesktopPrepare(state, resumeBytes = 356_501_109)))
        }
        // A half-unpacked tree is never Ready: only `done` (the stamped, renamed tree) is.
        assertEquals(DesktopInstallState.Installing(DesktopInstallStep.Prepare, 99),
            DesktopInstallModel.idle(installed, DesktopPrepare("running", 99, resumeBytes = 356_501_109)))
        assertEquals(DesktopInstallState.Failed(DesktopInstallFailure.UnpackFailed, true),
            DesktopInstallModel.idle(installed, DesktopPrepare("failed", code = "unpack_failed", resumeBytes = 356_501_109)))
        // Without `resumeBytes` (an older native build): plain 「安装」.
        assertEquals(DesktopInstallState.NotInstalled(installBytes = 1_269_566_006), DesktopInstallModel.idle(installed, DesktopPrepare("idle")))
    }

    @Test
    fun failuresMapToTheUiCodes() {
        val download = DesktopInstallStep.Download
        assertEquals(DesktopInstallState.Failed(DesktopInstallFailure.Cancelled, true), DesktopInstallModel.failure(download, true, null))
        assertEquals(DesktopInstallState.Failed(DesktopInstallFailure.SpaceInsufficient, true),
            DesktopInstallModel.failure(download, false, "space_insufficient 存储空间不足：需要 2048 MB，可用 100 MB"))
        assertEquals(DesktopInstallState.Failed(DesktopInstallFailure.Network, true), DesktopInstallModel.failure(download, false, "timeout"))
        assertEquals(DesktopInstallState.Failed(DesktopInstallFailure.VerifyFailed, false),
            DesktopInstallModel.failure(DesktopInstallStep.Verify, false, "sha256 mismatch"))
        // The paused staging tree survives an unpack failure; a bundle failing its digest does not resume.
        assertEquals(DesktopInstallState.Failed(DesktopInstallFailure.UnpackFailed, true),
            DesktopInstallModel.failure(DesktopInstallStep.Prepare, false, "x", prepareCode = "unpack_failed"))
        assertEquals(DesktopInstallState.Failed(DesktopInstallFailure.VerifyFailed, false),
            DesktopInstallModel.failure(DesktopInstallStep.Prepare, false, "x", prepareCode = "verify_failed"))
        assertEquals(DesktopInstallState.Failed(DesktopInstallFailure.Cancelled, true),
            DesktopInstallModel.failure(DesktopInstallStep.Prepare, true, null))
    }

    @Test
    fun percentAndThrottle() {
        assertEquals(50, DesktopInstallModel.percent(5, 10))
        assertEquals(null, DesktopInstallModel.percent(5, 0))
        val gate = OncePerInterval(1_000)
        assertEquals(0L, gate.delayAt(10_000))
        gate.delivered(10_000)
        assertEquals(700L, gate.delayAt(10_300))
        assertEquals(0L, gate.delayAt(11_000))
    }

    @Test
    fun discardedOnlyReadsOnAnIdleInstallWithoutBreakpoints() {
        val dropped = notInstalled.copy(downloadedBytes = 0, discarded = true)
        assertEquals(true, DesktopInstallModel.discarded(dropped, DesktopInstallModel.idle(dropped, null)))
        // Missing field (older native): never discarded, the idle state itself is unchanged.
        val never = dropped.copy(discarded = false)
        assertEquals(false, DesktopInstallModel.discarded(never, DesktopInstallModel.idle(never, null)))
        assertEquals(DesktopInstallState.NotInstalled(downloadBytes = never.downloadBytes, installBytes = never.installBytes),
            DesktopInstallModel.idle(never, null))
        assertEquals(true, (DesktopInstallModel.idle(dropped, null) as DesktopInstallState.NotInstalled).discarded)
        assertEquals("discarded", DiagnosticDesktopInstall.summarize(DesktopInstallModel.idle(dropped, null)).code)
        assertEquals("not_installed", DiagnosticDesktopInstall.summarize(DesktopInstallModel.idle(never, null)).code)
        // A breakpoint, a running install or a ready desktop is never shown as discarded.
        assertEquals(false, DesktopInstallModel.discarded(dropped.copy(downloadedBytes = 1_000),
            DesktopInstallModel.idle(dropped.copy(downloadedBytes = 1_000), null)))
        assertEquals(false, DesktopInstallModel.discarded(dropped, DesktopInstallState.Installing(DesktopInstallStep.Download)))
        assertEquals(false, DesktopInstallModel.discarded(dropped, DesktopInstallState.Ready("1")))
    }
}
