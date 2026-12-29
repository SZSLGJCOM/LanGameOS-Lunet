package com.langame.lunet

import org.junit.Assert.*
import org.junit.Test

class SteamProtonPlanTest {
    @Test fun valveSetupNeverSendsTheRuntimeInstallUriOrExpandsTheApprovedDownload() {
        val dependencies = listOf("4628740", "4185400")
        val plan = SteamProtonPlan(true, true, "missing", dependencies, needsValveSetup = true)
        assertEquals("setup", plan.operation(manual = false))
        assertEquals("enable", plan.operation(manual = true))
        plan.checkSelection(dependencies, setup = true)
        plan.checkSelection(listOf("4185400"), setup = true)
        plan.checkSelection(emptyList(), setup = false)
        val mobile = plan.copy(missing = listOf("4628740"))
        assertEquals("mobile-setup", SteamProtonTool.Mobile.operation(mobile.operation(manual = false)))
        mobile.checkSelection(mobile.missing, setup = true)
        assertThrows(IllegalStateException::class.java) { mobile.checkSelection(dependencies, setup = true) }
        assertThrows(IllegalStateException::class.java) { mobile.checkSelection(mobile.missing, setup = false) }
        val direct = mobile.copy(needsValveSetup = false)
        assertThrows(IllegalStateException::class.java) { direct.checkSelection(direct.missing, setup = true) }
    }

    @Test fun autoResumesOnlyAnInterruptedPerGameSetupAndPreservesExplicitModes() {
        assertNull(SteamProtonTool.forLaunch(SteamProtonMode.Auto, pendingSetup = false))
        assertEquals(SteamProtonTool.Mobile, SteamProtonTool.forLaunch(SteamProtonMode.Auto, pendingSetup = true))
        for (pending in listOf(false, true)) {
            assertNull(SteamProtonTool.forLaunch(SteamProtonMode.Original, pending))
            assertEquals(SteamProtonTool.Overlay, SteamProtonTool.forLaunch(SteamProtonMode.Enabled, pending))
            assertEquals(SteamProtonTool.Mobile, SteamProtonTool.forLaunch(SteamProtonMode.Mobile, pending))
        }
        val waiting = SteamProtonPlan(true, true, "setup", listOf(SteamProtonPlan.PROTON), needsValveSetup = true)
        assertEquals("setup", waiting.operation(manual = false))
        val downloaded = waiting.copy(missing = emptyList(), needsValveSetup = false)
        assertEquals("auto", downloaded.operation(manual = false))
    }

    @Test fun mobileHasSeparateCommandsAndRejectsUnexpectedDownloads() {
        val mobile = SteamProtonTool.Mobile
        val overlay = SteamProtonTool.Overlay
        val plan = SteamProtonPlan(true, true, "managed", emptyList(), false)
        assertTrue(plan.ready)
        assertEquals("mobile-auto", mobile.operation(plan.operation(manual = false)))
        assertEquals("mobile-enable", mobile.operation(plan.operation(manual = true)))
        assertEquals("install", overlay.operation("install"))
        assertThrows(IllegalStateException::class.java) {
            plan.checkSelection(listOf(SteamProtonPlan.PROTON), setup = false)
        }
    }
}
