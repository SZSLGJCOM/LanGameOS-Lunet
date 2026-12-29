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

    @Test fun mobileIsIndependentAndOnlyFollowsAnExplicitSelection() {
        val mobile = SteamProtonTool.Mobile
        val overlay = SteamProtonTool.Overlay
        assertNull(SteamProtonPlan.selected(SteamProtonMode.Auto, null))
        assertNull(SteamProtonPlan.selected(SteamProtonMode.Auto, "wine"))
        assertEquals(overlay, SteamProtonPlan.selected(SteamProtonMode.Enabled, null))
        assertEquals(overlay, SteamProtonPlan.selected(SteamProtonMode.Auto, overlay.id))
        assertEquals(mobile, SteamProtonPlan.selected(SteamProtonMode.Mobile, overlay.id))
        assertEquals(mobile, SteamProtonPlan.selected(SteamProtonMode.Auto, mobile.id))
        assertEquals(overlay, SteamProtonPlan.selected(SteamProtonMode.Enabled, mobile.id))
        assertNull(SteamProtonPlan.selected(SteamProtonMode.Original, mobile.id))
        assertNull(SteamProtonPlan.selected(SteamProtonMode.Auto, mobile.id + "-other"))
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
