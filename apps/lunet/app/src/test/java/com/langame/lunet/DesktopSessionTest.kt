package com.langame.lunet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class DesktopSessionTest {
    private class CountingInstall(private val s: DesktopInstallState) : DesktopInstall {
        var cancels = 0
        var pauses = 0
        var discards = 0
        override fun state() = s
        override fun start() = Unit
        override fun cancel() { cancels++ }
        override fun pause() { pauses++ }
        override fun discard() { discards++ }
        override fun observe(listener: (DesktopInstallState) -> Unit) = AutoCloseable { }
    }

    @Test
    fun installingSaysLeavingPausesAndLeavingDoesPause() {
        for (step in DesktopInstallStep.entries) {
            val state = DesktopInstallState.Installing(step, 42)
            val entry = SystemTabEntries.linux(state)
            assertEquals(HomeUiText.linuxInstallLeavePauses, entry.note)
            assertTrue(entry.note!!.contains("离开会暂停"))
            assertEquals(EntryAction.CancelInstall, entry.primary.action)
            val install = CountingInstall(state)
            install.pauseOnLeave()
            assertEquals(1, install.pauses)
            assertEquals(0, install.cancels)
            assertEquals(0, install.discards)
        }
    }

    @Test
    fun leavingAnIdleDesktopDoesNotChangeItsInstallation() {
        for (state in listOf(
            DesktopInstallState.NotInstalled(downloadedBytes = 10),
            DesktopInstallState.Ready(),
            DesktopInstallState.NeedsSetup("未配置"),
            DesktopInstallState.Failed(DesktopInstallFailure.Network, resumable = true),
            DesktopInstallState.Unsupported,
        )) {
            val entry = SystemTabEntries.linux(state)
            assertFalse(entry.note.orEmpty().contains(HomeUiText.linuxInstallLeavePauses))
            val install = CountingInstall(state)
            install.pauseOnLeave()
            assertEquals(0, install.pauses + install.cancels + install.discards)
        }
    }

    @Test
    fun desktopTakeoverIsPlainWithItsOwnCopy() {
        assertEquals(HomeUiText.linuxKicker, DesktopTakeover.kicker)
        assertEquals(HomeUiText.linuxTitle, DesktopTakeover.title)
        assertEquals(TakeoverArtMode.Plain, TakeoverArt.mode(0, 0, DesktopTakeover.title))
        assertNull(TakeoverArt.monogram(DesktopTakeover.title))
        assertEquals(0.42f, TakeoverArt.backdropAlpha(TakeoverArtMode.Plain), 0f)
        val policy = DesktopTakeover.policy()
        val launching = policy.observe("id=7 route=Local state=Running fallback=None first_present=0 starting compositor")
        assertEquals(TakeoverStep.Launching, launching.step)
        assertEquals(HomeUiText.takeoverLinuxDesktop, launching.label)
        assertFalse(launching.handOver)
        // Same first-frame handover as every session.
        assertTrue(policy.observe("id=7 route=Local state=Running fallback=None first_present=1 first_present_ms=4120 starting compositor").handOver)
        // Game titles keep their initial block.
        assertEquals(TakeoverArtMode.Monogram, TakeoverArt.mode(0, 0, "示例游戏"))
    }
}
