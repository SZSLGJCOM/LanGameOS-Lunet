package com.langame.lunet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.time.ZoneId
import java.time.ZonedDateTime

class HomeUiCopyTest {
    @Test
    fun playerCopyAvoidsPrivateProductNames() {
        val banned = Regex("SOFA|(?<![A-Za-z])LINK(?![A-Za-z])|Orbit|模拟器|账号|微信")
        val type = HomeUiText::class.java
        val fields = type.fields.filter { it.type == String::class.java }
        val getters = type.methods.filter { it.name.startsWith("get") && it.parameterCount == 0 && it.returnType == String::class.java }
        assertTrue(getters.any { it.name == "getLinuxAbout" })
        for (language in AppLanguage.entries) withUiStrings(XmlUiStrings(language)) {
            val labels = fields.associate { it.name to it.get(null) as String } +
                getters.associate { it.name to it.invoke(HomeUiText) as String }
            for ((name, value) in labels) {
                // The Linux desktop can run emulators that the player installs.
                val copy = if (name == "getLinuxAbout") value.replace("模拟器", "") else value
                assertFalse("$language $name", banned.containsMatchIn(copy))
            }
        }
    }

    @Test
    fun desktopStatusUsesPlainLanguage() {
        assertEquals(HomeUiText.desktopChecking, HomeUiFormat.status(HomeUiFormat.DesktopKind.Checking))
        assertEquals(HomeUiText.desktopReady, HomeUiFormat.status(HomeUiFormat.DesktopKind.Ready))
        assertEquals(HomeUiText.desktopNeedComponents, HomeUiFormat.status(HomeUiFormat.DesktopKind.NeedComponents))
        assertEquals(HomeUiText.desktopUnsupported, HomeUiFormat.status(HomeUiFormat.DesktopKind.Unsupported))
    }

    @Test
    fun lastLaunchFormatsRelativeDays() {
        val zone = ZoneId.of("Asia/Shanghai")
        val now = ZonedDateTime.of(2026, 11, 11, 15, 0, 0, 0, zone).toInstant().toEpochMilli()
        val today = ZonedDateTime.of(2026, 11, 11, 14, 32, 0, 0, zone).toInstant().toEpochMilli()
        val yesterday = ZonedDateTime.of(2026, 11, 10, 9, 5, 0, 0, zone).toInstant().toEpochMilli()
        val earlier = ZonedDateTime.of(2026, 10, 3, 8, 0, 0, 0, zone).toInstant().toEpochMilli()
        val lastYear = ZonedDateTime.of(2025, 10, 3, 8, 0, 0, 0, zone).toInstant().toEpochMilli()
        assertEquals("上次启动：今天 14:32", HomeUiFormat.lastLaunch(today, now, zone))
        assertEquals("上次启动：昨天 09:05", HomeUiFormat.lastLaunch(yesterday, now, zone))
        assertEquals("上次启动：10月3日 08:00", HomeUiFormat.lastLaunch(earlier, now, zone))
        assertEquals("上次启动：2025年10月3日 08:00", HomeUiFormat.lastLaunch(lastYear, now, zone))
        assertNull(HomeUiFormat.lastLaunch(0, now, zone))
    }

    @Test
    fun playedAgoIsShortAndHasNoClockTime() {
        val zone = ZoneId.of("Asia/Shanghai")
        val now = ZonedDateTime.of(2026, 11, 11, 15, 0, 0, 0, zone).toInstant().toEpochMilli()
        fun at(month: Int, day: Int, hour: Int) = ZonedDateTime.of(2026, month, day, hour, 0, 0, 0, zone).toInstant().toEpochMilli()
        assertEquals("今天玩过", HomeUiFormat.playedAgo(at(11, 11, 1), now, zone))
        assertEquals("昨天玩过", HomeUiFormat.playedAgo(at(11, 10, 23), now, zone))
        assertEquals("3 天前玩过", HomeUiFormat.playedAgo(at(11, 8, 12), now, zone))
        assertEquals("6 天前玩过", HomeUiFormat.playedAgo(at(11, 5, 12), now, zone))
        assertEquals("10月3日玩过", HomeUiFormat.playedAgo(at(10, 3, 8), now, zone))
        assertNull(HomeUiFormat.playedAgo(0, now, zone))
    }

    @Test
    fun previousFolderCount() {
        assertEquals("已找到 2 个可执行文件", HomeUiFormat.localFound(2))
    }

    @Test
    fun classifyDesktopKind() {
        for (support in listOf(1, 2)) {
            val local = GpuProbeResult(GpuCapabilityProbe.ROUTE_LOCAL, routeFailed = false, supportCode = support)
            assertEquals(HomeUiFormat.DesktopKind.Ready, HomeUiFormat.classify(local, steamReady = true))
            assertEquals(HomeUiFormat.DesktopKind.NeedComponents, HomeUiFormat.classify(local, steamReady = false))
            val needs = local.copy(route = GpuCapabilityProbe.ROUTE_NEEDS_COMPONENTS)
            assertEquals(HomeUiFormat.DesktopKind.NeedComponents, HomeUiFormat.classify(needs, steamReady = false))
            val blocked = local.copy(route = GpuCapabilityProbe.ROUTE_NONE)
            assertEquals(HomeUiFormat.DesktopKind.Unsupported, HomeUiFormat.classify(blocked, steamReady = false))
            assertEquals(HomeUiFormat.DesktopKind.Unsupported, HomeUiFormat.classify(blocked, steamReady = true))
        }
    }
}
