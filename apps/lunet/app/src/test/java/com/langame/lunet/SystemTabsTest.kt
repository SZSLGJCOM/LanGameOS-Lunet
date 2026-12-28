package com.langame.lunet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class SystemTabsTest {
    @Test
    fun l1r1CycleThroughAllTabs() {
        assertEquals(listOf("首页", "Steam", "Epic", "街机", "Linux", "串流"), SystemTab.entries.map { it.label })
        assertEquals(SystemTab.Steam, SystemTab.Home.step(1))
        assertEquals(SystemTab.Arcade, SystemTab.Epic.step(1))
        assertEquals(SystemTab.Arcade, SystemTab.Linux.step(-1))
        assertEquals(SystemTab.Stream, SystemTab.Home.step(-1))
        assertEquals(SystemTab.Home, SystemTab.Stream.step(1))
    }

    @Test
    fun storeTabsOpenTheirOwnLibraryIndependentlyOfDesktopSetup() {
        assertEquals(LibraryFilter.Steam, SystemTab.Steam.storeLibrary)
        assertEquals(LibraryFilter.Epic, SystemTab.Epic.storeLibrary)
        assertEquals(listOf(SystemTab.Steam, SystemTab.Epic), SystemTab.entries.filter { it.storeLibrary != null })
        assertEquals(DesktopInstallState.Ready(), DesktopInstallModel.idle(DesktopPlan("ready"), DesktopPrepare("done")))
        val missing = DesktopInstallModel.idle(DesktopPlan("needsComponents", blocked = "noCandidate"), null)
        val entry = SystemTabEntries.linux(missing)
        assertEquals("KDE Plasma", entry.title)
        assertEquals(EntryAction.ConfigureDesktop, entry.primary.action)
        assertEquals("选择安装配置", entry.primary.label)
    }

    @Test
    fun installStatesMapToButtonsAndNumbersOnlyWhenReported() {
        var install: DesktopInstallState = DesktopInstallState.NotInstalled()
        assertEquals(HomeUiText.linuxNotInstalled, SystemTabEntries.linux(install).status)
        assertEquals(listOf(HomeUiText.linuxAbout), SystemTabEntries.linux(install).body)
        install = DesktopInstallState.NotInstalled(2_900_000_000L, 6_400_000_000L)
        assertEquals("需要下载 2.9 GB，装好后约占 6.4 GB", SystemTabEntries.linux(install).body[1])
        assertEquals(EntryAction.InstallDesktop, SystemTabEntries.linux(install).primary.action)
        assertEquals(HomeUiText.linuxInstall, SystemTabEntries.linux(install).primary.label)

        install = DesktopInstallState.Installing(DesktopInstallStep.Download, 42, 1_200_000_000L, 2_900_000_000L)
        val busy = SystemTabEntries.linux(install)
        assertEquals(EntryAction.CancelInstall, busy.primary.action)
        assertEquals("下载  42%  1.2 / 2.9 GB", busy.body.single())
        assertEquals(DesktopInstallStep.Download, busy.installStep)
        assertEquals(42, busy.percent)
        // No foreground service: leaving resumes from the breakpoint next time.
        assertEquals(HomeUiText.linuxInstallLeavePauses, busy.note)
        install = DesktopInstallState.Installing(DesktopInstallStep.Prepare)
        assertEquals(HomeUiText.linuxStepUnpack, SystemTabEntries.linux(install).body.single())
        assertEquals(DesktopInstallStep.Prepare, SystemTabEntries.linux(install).installStep)
        assertNull(SystemTabEntries.linux(install).percent)

        install = DesktopInstallState.Failed(DesktopInstallFailure.SpaceInsufficient, resumable = true)
        val failed = SystemTabEntries.linux(install)
        assertEquals(EntryAction.RetryInstall, failed.primary.action)
        assertEquals(HomeUiText.linuxFailSpace, failed.body.single())
        assertEquals(HomeUiText.linuxRetryResumes, failed.note)
        install = DesktopInstallState.Failed(DesktopInstallFailure.VerifyFailed, resumable = false)
        assertNull(SystemTabEntries.linux(install).note)

        install = DesktopInstallState.Ready()
        val ready = SystemTabEntries.linux(install)
        assertEquals(EntryAction.EnterDesktop, ready.primary.action)
        assertEquals(EntryTone.Good, ready.tone)
    }

    @Test
    fun failureCodesHaveDistinctRecoveryInstructions() {
        assertEquals(listOf("network", "space_insufficient", "verify_failed", "cancelled", "unpack_failed"),
            DesktopInstallFailure.entries.map { it.code })
        DesktopInstallFailure.entries.forEach {
            assertEquals(it, DesktopInstallFailure.fromCode(it.code))
            assertTrue(SystemTabEntries.failureLine(it).isNotBlank())
        }
        assertEquals(DesktopInstallFailure.entries.size, DesktopInstallFailure.entries.map(SystemTabEntries::failureLine).toSet().size)
        assertNull(DesktopInstallFailure.fromCode("unsupported_tier"))
        assertNull(DesktopInstallFailure.fromCode(null))
    }

    @Test
    fun interruptedDownloadAndCancelOfferResume() {
        var install: DesktopInstallState = DesktopInstallState.NotInstalled(2_900_000_000L, null, downloadedBytes = 1_100_000_000L)
        val resume = SystemTabEntries.linux(install)
        assertEquals(HomeUiText.linuxResumeInstall, resume.primary.label)
        assertEquals(EntryAction.InstallDesktop, resume.primary.action)
        assertEquals("已下载 1.1 GB，继续安装会从断点接着下载。", resume.note)
        install = DesktopInstallState.Failed(DesktopInstallFailure.Cancelled, resumable = true)
        val cancelled = SystemTabEntries.linux(install)
        assertEquals(HomeUiText.linuxCancelled, cancelled.status)
        assertEquals(EntryTone.Normal, cancelled.tone)
        assertEquals(HomeUiText.linuxResumeInstall, cancelled.primary.label)
        assertEquals(HomeUiText.linuxFailCancelled, cancelled.body.single())
    }

    @Test
    fun unsupportedDeviceOffersStreamingWithoutReminder() {
        val e = SystemTabEntries.linux(DesktopInstallState.Unsupported, totalMemoryBytes = 4_000_000_000L)
        assertEquals(HomeUiText.linuxUnsupported, e.status)
        assertEquals(EntryAction.OpenStream, e.primary.action)
        assertNull(e.reminder)
    }

    @Test
    fun memoryReminderIsAHintOnlyBelowSevenGb() {
        assertNull(DesktopMemory.reminder(0L))
        assertNull(DesktopMemory.reminder(7_500_000_000L))
        assertNull(DesktopMemory.reminder(11_700_000_000L))
        // 6 GB phones report ~5.6 GB total.
        assertEquals("这台设备内存约 6 GB，运行完整桌面可能较卡，切到后台时也可能被系统关掉；仍然可以进入。",
            DesktopMemory.reminder(5_600_000_000L))
        val ready = SystemTabEntries.linux(DesktopInstallState.Ready(), totalMemoryBytes = 5_600_000_000L)
        assertEquals(EntryAction.EnterDesktop, ready.primary.action)
        assertTrue(ready.reminder!!.startsWith(HomeUiText.linuxMemoryPrefix))
        assertNull(SystemTabEntries.linux(DesktopInstallState.Ready(), totalMemoryBytes = 8_000_000_000L).reminder)
    }

    @Test
    fun userLogoutEndsQuietlyAndCrashDoesNot() {
        assertEquals(DesktopSessionEnd.UserLogout, DesktopSessionEnd.fromStatus("state=ended session_end=user_logout"))
        assertTrue(DesktopSessionEnd.endsQuietly("session_end=user_logout"))
        assertTrue(DesktopSessionEnd.endsQuietly("a=1\nsession_end=host_stop"))
        assertFalse(DesktopSessionEnd.endsQuietly("session_end=crash"))
        assertFalse(DesktopSessionEnd.endsQuietly("session_end=timeout"))
        assertFalse(DesktopSessionEnd.endsQuietly("session_end=user_logoutx"))
        assertFalse(DesktopSessionEnd.endsQuietly("running"))
        assertFalse(DesktopSessionEnd.endsQuietly(null))
    }

    @Test
    fun returnFocusIsConsumedOnce() {
        HomeReturnFocus.consume()
        HomeReturnFocus.request(SystemTab.Linux)
        assertEquals(SystemTab.Linux, HomeReturnFocus.consume())
        assertNull(HomeReturnFocus.consume())
    }

    @Test
    fun exitDesktopMenuOnlyWithAWorkingControl() {
        val control = object : DesktopSessionControl {
            override var available = false
            override fun requestEnd(timeoutMs: Long, done: (graceful: Boolean) -> Unit) = error("Menu must not log out")
        }
        assertFalse(DesktopSessionMenu.showsExit(desktopSession = true, control))
        control.available = true
        assertFalse(DesktopSessionMenu.showsExit(desktopSession = false, control))
        assertTrue(DesktopSessionMenu.showsExit(desktopSession = true, control))
    }

    @Test
    fun reattachCoversWithReconnectingUntilPictureIsBack() {
        val policy = SessionTakeoverPolicy("x", clock = { 0L })
        policy.resumeExisting()
        assertEquals(SessionTakeoverPolicy.RECONNECTING, policy.observe(null))
        assertEquals(HomeUiText.takeoverReconnecting, SessionTakeoverPolicy.RECONNECTING.label)
        assertFalse(SessionTakeoverPolicy.RECONNECTING.handOver)
    }
}
