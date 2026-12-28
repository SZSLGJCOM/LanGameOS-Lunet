package com.langame.lunet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class DiagnosticTriageTest {
    /** Rust `LaunchError::code`, `crates/lunet-core/src/launch_status.rs` (`ALL`, 28 codes). */
    private val rustCodes = listOf(
        "app_not_installed", "install_incomplete", "manifest_invalid", "install_dir_missing", "exe_not_found",
        "anti_cheat", "exe_not_windows", "exe_arch_unsupported", "wine_missing", "wine_arch_missing",
        "steam_client_required", "exited_before_first_present", "no_first_present", "components_invalid",
        "spawn_failed", "presentation_lost", "steam_missing", "x86_launch_failed", "launcher_required",
        "desktop_not_installed", "desktop_exited", "space_insufficient", "steam_present_unavailable", "title_shadowed",
        "steamworks_bridge_missing", "steam_client_crashed", "library_dir_not_allowed", "game_volume_unavailable",
    )

    @Test
    fun everyLaunchCodeHasItsOwnSentenceAndASafeAction() {
        assertEquals(rustCodes.toSet(), DiagnosticTriage.LAUNCH.keys)
        rustCodes.forEach { code ->
            val triage = DiagnosticTriage.launchError(code)
            assertEquals(code, triage.code)
            assertNotEquals(TriageKind.Unknown, triage.kind)
            assertTrue(code, triage.reason.endsWith("。"))
        }
        assertEquals(TriageAction.OpenStorage, DiagnosticTriage.launchError("space_insufficient").action)
        assertEquals(TriageAction.OpenComponents, DiagnosticTriage.launchError("wine_missing").action)
        assertEquals(TriageAction.TrySteamClient,
            DiagnosticTriage.launchError(GuestLaunchStatus.STEAMWORKS_BRIDGE_MISSING).action)
        // It ran and exited without a picture; never worded as refused or unable to start.
        val bridge = DiagnosticTriage.launchError(GuestLaunchStatus.STEAMWORKS_BRIDGE_MISSING).reason
        assertTrue(bridge.contains("没出现画面就退出"))
        for (w in listOf("不支持", "拒绝", "无法启动", "启动前")) assertTrue(w, !bridge.contains(w))
        assertEquals(TriageKind.Display, DiagnosticTriage.launchError(GuestLaunchStatus.STEAM_PRESENT_UNAVAILABLE).kind)
        assertEquals(TriageAction.Retry, DiagnosticTriage.launchError(GuestLaunchStatus.STEAM_PRESENT_UNAVAILABLE).action)
        assertEquals(TriageAction.Retry, DiagnosticTriage.launchError(GuestLaunchStatus.STEAM_CLIENT_CRASHED).action)
        assertEquals(TriageAction.ShareLogs, DiagnosticTriage.launchError(GuestLaunchStatus.LIBRARY_DIR_NOT_ALLOWED).action)
        assertEquals(TriageAction.Retry, DiagnosticTriage.launchError(GuestLaunchStatus.GAME_VOLUME_UNAVAILABLE).action)
        // One sentence per code, shared with the failure page (HomeUiText).
        assertEquals(HomeUiText.takeoverSteamworksBridgeBody, bridge)
        assertEquals(HomeUiText.takeoverSteamCrashedBody, DiagnosticTriage.launchError(GuestLaunchStatus.STEAM_CLIENT_CRASHED).reason)
        assertEquals(HomeUiText.takeoverLibraryDirBody, DiagnosticTriage.launchError(GuestLaunchStatus.LIBRARY_DIR_NOT_ALLOWED).reason)
        assertEquals(HomeUiText.takeoverGameVolumeBody, DiagnosticTriage.launchError(GuestLaunchStatus.GAME_VOLUME_UNAVAILABLE).reason)
    }

    @Test
    fun steamClientSuggestionAndUnknownCodes() {
        assertEquals(TriageAction.TrySteamClient, DiagnosticTriage.launchError("no_first_present", suggestSteamClient = true).action)
        val unknown = DiagnosticTriage.launchError("something_new")
        assertEquals(TriageKind.Unknown, unknown.kind)
        assertEquals(TriageAction.ShareLogs, unknown.action)
        assertEquals(TriageAction.TrySteamClient, DiagnosticTriage.failure(GuestLaunchStatus.Failure("anti_cheat", true, "")).action)
    }

    @Test
    fun systemReclaimIsNeverReportedAsACrash() {
        val reclaims = listOf(
            DiagnosticTriage.processExit(DiagnosticTriage.EXIT_LOW_MEMORY, 0),
            DiagnosticTriage.processExit(DiagnosticTriage.EXIT_EXCESSIVE_RESOURCE_USAGE, 0),
            DiagnosticTriage.processExit(DiagnosticTriage.EXIT_FREEZER, 0),
            DiagnosticTriage.processExit(DiagnosticTriage.EXIT_SIGNALED, 9),
        )
        reclaims.forEach {
            assertEquals(TriageKind.SystemReclaimed, it!!.kind)
            assertTrue(it.reason.contains("不是程序崩溃"))
        }
        assertEquals(TriageKind.Crash, DiagnosticTriage.processExit(DiagnosticTriage.EXIT_CRASH, 0)!!.kind)
        assertEquals(TriageKind.Crash, DiagnosticTriage.processExit(DiagnosticTriage.EXIT_CRASH_NATIVE, 0)!!.kind)
        assertEquals(TriageKind.Crash, DiagnosticTriage.processExit(DiagnosticTriage.EXIT_SIGNALED, 11)!!.kind)
        assertEquals(TriageKind.Hang, DiagnosticTriage.processExit(DiagnosticTriage.EXIT_ANR, 0)!!.kind)
        assertNull(DiagnosticTriage.processExit(1, 0)) // EXIT_SELF
        assertNull(DiagnosticTriage.processExit(10, 0)) // USER_REQUESTED
        // The copied constants match the platform's.
        assertEquals(android.app.ApplicationExitInfo.REASON_LOW_MEMORY, DiagnosticTriage.EXIT_LOW_MEMORY)
        assertEquals(android.app.ApplicationExitInfo.REASON_CRASH_NATIVE, DiagnosticTriage.EXIT_CRASH_NATIVE)
        assertEquals(android.app.ApplicationExitInfo.REASON_FREEZER, DiagnosticTriage.EXIT_FREEZER)
    }

    @Test
    fun sessionEndsAndDesktopInstallFailures() {
        assertNull(DiagnosticTriage.sessionEnd("session_end"))
        assertNull(DiagnosticTriage.sessionEnd("host-stop"))
        assertEquals(TriageKind.Display, DiagnosticTriage.sessionEnd("steam_present_unavailable")!!.kind)
        assertEquals(TriageKind.Display, DiagnosticTriage.sessionEnd("no_first_frame")!!.kind)
        assertEquals(TriageKind.Crash, DiagnosticTriage.sessionEnd("guest_exited")!!.kind)
        assertEquals(TriageKind.Unknown, DiagnosticTriage.sessionEnd("weird")!!.kind)
        assertEquals(TriageAction.OpenStorage, DiagnosticTriage.desktopInstall(DesktopInstallFailure.SpaceInsufficient, true).action)
        assertEquals(TriageKind.Paused, DiagnosticTriage.desktopInstall(DesktopInstallFailure.Cancelled, true).kind)
        assertTrue(DiagnosticTriage.desktopInstall(DesktopInstallFailure.Network, true).reason.contains("已下载的部分还在"))
        assertNull(DiagnosticTriage.reportCategory("device_report"))
        assertEquals(TriageKind.Hang, DiagnosticTriage.reportCategory("hang")!!.kind)
        val persistedLowMemory = DiagnosticTriage.reportCategory("low_memory")!!
        assertEquals(TriageKind.SystemReclaimed, persistedLowMemory.kind)
        assertEquals("low_memory", persistedLowMemory.code)
        assertTrue(persistedLowMemory.reason.contains("不是程序崩溃"))
        assertEquals(
            DiagnosticTriage.processExit(DiagnosticTriage.EXIT_LOW_MEMORY, 0)!!.reason,
            persistedLowMemory.reason,
        )
        val noPicture = DiagnosticTriage.sessionEnd("no_first_frame")!!
        assertTrue(SelfRepairPlan.ladder(noPicture, RepairContext()).isEmpty())
        val repeated = RepairContext(profile = "steam", steamNoPicture = 2, canRefetchSteam = true)
        assertEquals(listOf(RepairStep.RefetchSteamClient), SelfRepairPlan.ladder(noPicture, repeated))
        assertTrue(SelfRepairPlan.ladder(persistedLowMemory, repeated).isEmpty())
    }

    @Test
    fun desktopInstallSummaries() {
        val paused = DiagnosticDesktopInstall.summarize(DesktopInstallState.NotInstalled(downloadedBytes = 2048))
        assertEquals("paused_resumable", paused.code)
        assertTrue(DiagnosticDesktopInstall.hasBreakpoint(DesktopInstallState.NotInstalled(downloadedBytes = 2048)))
        assertEquals("not_installed", DiagnosticDesktopInstall.summarize(DesktopInstallState.NotInstalled()).code)
        val installing = DiagnosticDesktopInstall.summarize(DesktopInstallState.Installing(DesktopInstallStep.Prepare, 40))
        assertEquals("installing_prepare", installing.code)
        assertTrue(installing.status.contains("40%"))
        assertTrue(DiagnosticDesktopInstall.busy(DesktopInstallState.Installing(DesktopInstallStep.Download)))
        val failed = DiagnosticDesktopInstall.summarize(DesktopInstallState.Failed(DesktopInstallFailure.Network, resumable = true))
        assertEquals("failed_network", failed.code)
        assertEquals(TriageKind.Network, failed.triage!!.kind)
        assertEquals("cancelled_resumable",
            DiagnosticDesktopInstall.summarize(DesktopInstallState.Failed(DesktopInstallFailure.Cancelled, resumable = true)).code)
        assertEquals("ready", DiagnosticDesktopInstall.summarize(DesktopInstallState.Ready("1.0")).code)
        assertEquals("unsupported", DiagnosticDesktopInstall.summarize(DesktopInstallState.Unsupported).code)
    }

    @Test
    fun previewKeysPageWithDpadAndShoulders() {
        assertEquals(1, DiagnosticPreviewKeys.step(android.view.KeyEvent.KEYCODE_DPAD_DOWN))
        assertEquals(1, DiagnosticPreviewKeys.step(android.view.KeyEvent.KEYCODE_BUTTON_R1))
        assertEquals(-1, DiagnosticPreviewKeys.step(android.view.KeyEvent.KEYCODE_BUTTON_L1))
        assertNull(DiagnosticPreviewKeys.step(android.view.KeyEvent.KEYCODE_BUTTON_A))
    }
}
