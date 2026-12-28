package com.langame.lunet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class SelfRepairPlanTest {
    private fun launch(code: String) = DiagnosticTriage.launchError(code)
    private val game = RepairContext(game = "570", profile = "steam")

    @Test
    fun wineMissingInstallsTheLayerAfterTheLightRecovery() {
        assertEquals(listOf(RepairStep.RecoverComponents, RepairStep.InstallWineLayer), SelfRepairPlan.ladder(launch("wine_missing"), RepairContext()))
        assertEquals(listOf(RepairStep.RecoverComponents, RepairStep.InstallWineLayer, RepairStep.ResetGameSettings),
            SelfRepairPlan.ladder(launch("wine_missing"), game))
        // An installed Wine without 32-bit parts is not fixed by installing the layer again.
        assertFalse(RepairStep.InstallWineLayer in SelfRepairPlan.ladder(launch("wine_arch_missing"), game))
        assertEquals(listOf(RepairStep.RecoverComponents), SelfRepairPlan.ladder(launch("components_invalid"), RepairContext()))
    }

    @Test
    fun gameFilesDesktopAndCrashLadders() {
        assertEquals(listOf(RepairStep.RecoverImports), SelfRepairPlan.ladder(launch("install_dir_missing"), game))
        assertEquals(listOf(RepairStep.RestartDesktopDownload),
            SelfRepairPlan.ladder(DiagnosticTriage.desktopInstall(DesktopInstallFailure.VerifyFailed, false), RepairContext()))
        assertEquals(emptyList<RepairStep>(),
            SelfRepairPlan.ladder(DiagnosticTriage.desktopInstall(DesktopInstallFailure.Network, true), RepairContext()))
        val crash = DiagnosticTriage.sessionEnd("guest_exited")!!
        assertEquals(listOf(RepairStep.RecoverComponents), SelfRepairPlan.ladder(crash, RepairContext()))
        assertEquals(listOf(RepairStep.RecoverComponents, RepairStep.ResetGameSettings, RepairStep.ResetPrefix),
            SelfRepairPlan.ladder(crash, game))
    }

    @Test
    fun steamRefetchRequiresTwoBlackSessionsAndAnAvailableRepairScreen() {
        val black = launch(GuestLaunchStatus.STEAM_PRESENT_UNAVAILABLE)
        assertEquals(emptyList<RepairStep>(), SelfRepairPlan.ladder(black, RepairContext(steamNoPicture = 5)))
        assertEquals(emptyList<RepairStep>(), SelfRepairPlan.ladder(black, RepairContext(steamNoPicture = 1, canRefetchSteam = true)))
        assertEquals(listOf(RepairStep.RefetchSteamClient), SelfRepairPlan.ladder(black, RepairContext(steamNoPicture = 2, canRefetchSteam = true)))
        assertEquals(listOf(RepairStep.ResetGameSettings, RepairStep.RefetchSteamClient),
            SelfRepairPlan.ladder(black, game.copy(steamNoPicture = 2, canRefetchSteam = true)))
    }

    @Test
    fun nothingToRepairForReclaimSpaceNetworkOrUnsupported() {
        val none = listOf(
            DiagnosticTriage.processExit(DiagnosticTriage.EXIT_LOW_MEMORY, 0)!!,
            launch("space_insufficient"), launch("anti_cheat"), launch("not_a_code"),
            DiagnosticTriage.desktopInstall(DesktopInstallFailure.Network, false),
        )
        none.forEach { assertEquals(it.code, emptyList<RepairStep>(), SelfRepairPlan.ladder(it, game)) }
        none.forEach { assertTrue(it.code, SelfRepairPlan.ladder(it, RepairContext()).isEmpty()) }
    }

    @Test
    fun heavyStepsComeLastAndEveryStepStatesItsEffect() {
        val all = DiagnosticTriage.LAUNCH.values + listOf(DiagnosticTriage.sessionEnd("guest_exited")!!)
        for (triage in all) {
            val ladder = SelfRepairPlan.ladder(triage, game.copy(steamNoPicture = 3, canRefetchSteam = true))
            val firstHeavy = ladder.indexOfFirst { it.heavy }
            if (firstHeavy >= 0) assertTrue(triage.code, ladder.drop(firstHeavy).all { it.heavy })
        }
        RepairStep.entries.forEach {
            val lines = it.effect.lines()
            assertTrue(lines.contains("会删除：") && lines.contains("会保留：") && lines.contains("能否恢复："))
        }
        assertTrue(RepairStep.ResetPrefix.effect.recoverable.startsWith("不能恢复"))
        assertTrue(RepairStep.ResetGameSettings.effect.recoverable.contains("撤销"))
        assertTrue(RepairStep.RefetchSteamClient.effect.keeps.contains("登录信息"))
    }

    @Test
    fun steamRefetchPolicyCountsOnlySteamSessionsWithoutPicture() {
        fun log(at: Long, reason: String, kind: String? = null) = SessionLog(at.toString().padStart(13, '0'), at, reason, 1, emptyList(), kind)
        val logs = listOf(
            log(3, GuestLaunchStatus.STEAM_PRESENT_UNAVAILABLE),
            log(2, "no_first_frame", "steam"),
            log(1, "no_first_frame", null),
            log(0, GuestLaunchStatus.STEAM_PRESENT_UNAVAILABLE),
        )
        assertEquals(2, SteamRefetchPolicy.consecutive(logs.shuffled()))
        assertEquals(0, SteamRefetchPolicy.consecutive(listOf(log(5, "session_end", "steam")) + logs))
        assertFalse(SteamRefetchPolicy.steamWithoutPicture(log(1, "no_first_frame", "vkcube")))
        assertNull(SteamRefetchPolicy.message(1))
        assertEquals("Steam 已经连续 2 次没有出现画面。", SteamRefetchPolicy.message(2))
    }

    @Test
    fun sessionKindBelongsToTheSessionThatEndedAfterIt() {
        assertEquals("steam", SessionKinds.pick("steam", 100, 200))
        assertEquals("steam", SessionKinds.pick("steam", 200, 200))
        assertNull(SessionKinds.pick("steam", 300, 200))
        assertNull(SessionKinds.pick("steam", 0, 200))
        assertNull(SessionKinds.pick(null, 100, 200))
    }
}
