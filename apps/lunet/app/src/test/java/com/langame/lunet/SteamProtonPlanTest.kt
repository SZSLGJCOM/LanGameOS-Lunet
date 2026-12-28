package com.langame.lunet

import org.junit.Assert.*
import org.junit.Test
import java.io.File
import java.nio.file.Files

class SteamProtonPlanTest {
    @Test fun valveSetupNeverSendsTheRuntimeInstallUriOrExpandsTheApprovedDownload() {
        val dependencies = listOf("4628740", "4185400")
        val plan = SteamProtonPlan(true, true, "missing", dependencies, needsValveSetup = true)
        assertEquals("setup", plan.operation(manual = false))
        assertEquals("enable", plan.operation(manual = true))
        assertNull(plan.approvedTools(dependencies, setup = true))
        assertNull(plan.approvedTools(listOf("4185400"), setup = true))
        assertEquals(emptyList<String>(), plan.approvedTools(emptyList(), setup = false))
        val direct = plan.copy(missing = listOf("4628740"), needsValveSetup = false)
        assertEquals("auto", direct.operation(manual = false))
        assertEquals(listOf("4628740"), direct.approvedTools(listOf("4628740"), setup = false))
        assertThrows(IllegalStateException::class.java) { direct.approvedTools(dependencies, setup = true) }
        assertThrows(IllegalStateException::class.java) { direct.approvedTools(direct.missing, setup = true) }
    }

    @Test fun automaticModeRecognizesOnlyKnownToolIds() {
        val tool = SteamProtonTool.Mobile.id
        assertTrue(SteamProtonPlan.recommended(SteamProtonMode.Auto, tool))
        assertFalse(SteamProtonPlan.recommended(SteamProtonMode.Auto, null))
        assertFalse(SteamProtonPlan.recommended(SteamProtonMode.Auto, "wine"))
        assertFalse(SteamProtonPlan.recommended(SteamProtonMode.Original, tool))
        assertTrue(SteamProtonPlan.recommended(SteamProtonMode.Enabled, null))
    }

    @Test fun mobileIsIndependentAndOnlyFollowsAnExplicitSelection() {
        val mobile = SteamProtonTool.Mobile
        val overlay = SteamProtonTool.Overlay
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
            plan.approvedTools(listOf(SteamProtonPlan.PROTON), setup = false)
        }
    }

    @Test fun queueWaitsForBothToolsAndForAnEmptyMailboxAndLaunchesOnlyOnce() {
        val tools = listOf("4628740", "4185400")
        val queue = SteamProtonQueue(tools)
        val sent = mutableListOf<String>()
        var accepting = false
        fun step(missing: List<String>) = queue.advance(missing,
            { if (accepting) sent.add(it) else false }, { if (accepting) sent.add("go") else false })
        assertFalse(step(tools))
        assertFalse(step(tools.drop(1)))
        assertEquals(emptyList<String>(), sent)
        accepting = true
        assertFalse(step(tools.drop(1)))
        assertFalse(step(tools.drop(1)))
        assertEquals(listOf("4185400"), sent)
        accepting = false
        assertFalse(step(emptyList()))
        accepting = true
        assertTrue(step(emptyList()))
        assertTrue(step(emptyList()))
        assertEquals(listOf("4185400", "go"), sent)
    }

    @Test fun steamCanInstallBothAtOnceAndOnlyApprovedIdsAreAccepted() {
        val queue = SteamProtonQueue(listOf("4628740", "4185400"))
        assertTrue(queue.advance(emptyList(), { error("duplicate install") }, { true }))
        assertThrows(IllegalStateException::class.java) { SteamProtonQueue(listOf("570")) }
        val one = SteamProtonQueue(listOf("4185400"))
        assertThrows(IllegalStateException::class.java) {
            one.advance(listOf("4628740"), { false }, { false })
        }
    }

    @Test fun linkedSessionCannotClobberAClientCommandOrInjectArgs() {
        val root = Files.createTempDirectory("proton-queue").toFile()
        try {
            val dir = File(root, "run").apply { mkdir() }
            assertFalse(SteamClientChannel.launchInstalled(dir, "1384160"))
            File(dir, "steam-open.ready").writeText("ready")
            assertFalse(SteamClientChannel.launchInstalled(dir, "1384160\n-dev"))
            val uri = File(dir, "steam-open.uri")
            uri.writeText("pending")
            assertFalse(SteamClientChannel.launchInstalled(dir, "1384160"))
            assertEquals("pending", uri.readText())
            assertTrue(uri.delete())
            assertTrue(SteamClientChannel.launchInstalled(dir, "1384160"))
            assertEquals("steam://rungameid/1384160\n", uri.readText())
        } finally {
            root.deleteRecursively()
        }
    }
}
