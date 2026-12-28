package com.langame.lunet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** The Linux entry after 「放弃已下载部分」 (status `desktopDiscarded`). */
class DesktopDiscardedEntryTest {
    @Test
    fun discardedSaysReinstallFromTheStart() {
        val e = SystemTabEntries.linux(DesktopInstallState.NotInstalled(2_900_000_000L, 6_400_000_000L, discarded = true))
        assertEquals(HomeUiText.linuxDiscarded, e.status)
        assertEquals(EntryAction.InstallDesktop, e.primary.action)
        assertEquals(HomeUiText.linuxReinstall, e.primary.label)
        // With known sizes the size line says it (fits 393dp with the memory reminder); no extra note.
        assertEquals("需要从头下载 2.9 GB，装好后约占 6.4 GB", e.body[1])
        assertNull(e.note)
        // Size unknown: the note says it instead.
        assertEquals(HomeUiText.linuxDiscardedNote, SystemTabEntries.linux(DesktopInstallState.NotInstalled(discarded = true)).note)
        // Told apart from a resume: no 「继续」 anywhere, and it says the download starts over.
        assertFalse(e.primary.label.contains("继续"))
        assertTrue(HomeUiText.linuxDiscardedNote.contains("从头下载"))
    }

    @Test
    fun neverInstalledAndResumeAreUnchanged() {
        val never = SystemTabEntries.linux(DesktopInstallState.NotInstalled(2_900_000_000L, 6_400_000_000L))
        assertEquals(HomeUiText.linuxNotInstalled, never.status)
        assertEquals(HomeUiText.linuxInstall, never.primary.label)
        assertNull(never.note)
        // A breakpoint wins: something is left to resume, whatever the flag says.
        val resume = SystemTabEntries.linux(DesktopInstallState.NotInstalled(2_900_000_000L, 6_400_000_000L, 1_100_000_000L, discarded = true))
        assertEquals(HomeUiText.linuxNotInstalled, resume.status)
        assertEquals(HomeUiText.linuxResumeInstall, resume.primary.label)
    }

    @Test
    fun diagnosticsCodeFollowsTheFlag() {
        assertEquals("discarded", DiagnosticDesktopInstall.summarize(DesktopInstallState.NotInstalled(discarded = true)).code)
        assertEquals("not_installed", DiagnosticDesktopInstall.summarize(DesktopInstallState.NotInstalled()).code)
    }

    // Status `desktopDiscarded` → DesktopPlan.discarded → idle state → the Linux entry, end to end.
    @Test
    fun statusFlagReachesTheEntryOnlyWithoutABreakpoint() {
        val plan = DesktopPlan(readiness = "needsComponents", installId = "rootfs-desktop",
            downloadBytes = 2_900_000_000L, installBytes = 6_400_000_000L, discarded = true)
        val dropped = SystemTabEntries.linux(DesktopInstallModel.idle(plan, null))
        assertEquals(HomeUiText.linuxDiscarded, dropped.status)
        assertEquals(HomeUiText.linuxReinstall, dropped.primary.label)
        assertEquals("需要从头下载 2.9 GB，装好后约占 6.4 GB", dropped.body[1])
        // Older native without the field (false) and a breakpoint after a new start: never 「已放弃」.
        assertEquals(HomeUiText.linuxInstall, SystemTabEntries.linux(DesktopInstallModel.idle(plan.copy(discarded = false), null)).primary.label)
        assertEquals(HomeUiText.linuxResumeInstall,
            SystemTabEntries.linux(DesktopInstallModel.idle(plan.copy(downloadedBytes = 500_000_000L), null)).primary.label)
    }
}
