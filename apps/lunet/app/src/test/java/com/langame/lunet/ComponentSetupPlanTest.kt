package com.langame.lunet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.IOException
import java.net.UnknownHostException

class ComponentSetupPlanTest {
    private val rootfs = SetupItem("rootfsSteam", "steam-rootfs", "1", 3L * 1048576)
    private val driver = SetupItem("vulkanDriver", "turnip", "2", 512L * 1024)

    @Test fun spaceUsesPublishedTreeSizesAndEstimatesOnlyUnknownArchives() {
        val tool = SetupItem("steamProton", "mobile", "11", 160, downloaded = 40, unpackedSize = 1154)
        val driver = SetupItem("vulkanDriver", "driver", "1", 4)
        val space = SetupSpace.of(listOf(tool, driver), 1000)
        assertEquals(124L, space.downloadBytes)
        assertEquals(280L, space.installBytes)
        assertEquals(1290L, space.requiredBytes)
        assertEquals(290L, space.shortfall)
    }

    @Test
    fun readyAndUnsupportedWinOverEverythingElse() {
        assertEquals(SetupPlan.Ready, SetupPlan.decide("ready", false, listOf(rootfs), emptyList()))
        assertEquals(SetupPlan.Unsupported, SetupPlan.decide("unsupported", true, listOf(rootfs), emptyList()))
    }

    @Test
    fun missingCatalogIsReportedNotDownloaded() {
        assertEquals(SetupPlan.NoCatalog, SetupPlan.decide("needsComponents", false, emptyList(), emptyList()))
    }

    @Test
    fun anUnfillableSlotBlocksTheWholeInstall() {
        val block = SetupBlock("vulkanDriver", "noSource")
        assertEquals(SetupPlan.Blocked(listOf(block)),
            SetupPlan.decide("needsComponents", true, listOf(rootfs), listOf(block)))
        assertEquals(SetupPlan.Blocked(emptyList()), SetupPlan.decide("needsComponents", true, emptyList(), emptyList()))
    }

    @Test
    fun installCarriesRequiredAndOptionalItems() {
        val dxvk = SetupItem("dxvk", "dxvk", "2.4", 40L * 1048576)
        assertEquals(SetupPlan.Install(listOf(rootfs, driver), listOf(dxvk)),
            SetupPlan.decide("needsComponents", true, listOf(rootfs, driver), emptyList(), listOf(dxvk)))
    }

    @Test
    fun spaceSubtractsPartialDownloadsAndCountsInstallCopyAndUnpack() {
        val mb = 1048576L
        val a = SetupItem("rootfsSteam", "steam-rootfs", "1", 100 * mb, downloaded = 40 * mb)
        val b = SetupItem("vulkanDriver", "turnip", "2", 10 * mb)
        val space = SetupSpace.of(listOf(a, b), freeBytes = 200 * mb)
        assertEquals(70 * mb, space.downloadBytes)
        // a: 60 fetched + a 100 private copy; b: 70 fetched + a 10 copy.
        assertEquals(160 * mb, space.installBytes)
        // 70 still to fetch + 3 x 110 unpacked (estimate).
        assertEquals(400 * mb, space.requiredBytes)
        assertEquals(0L, space.installShortfall)
        assertEquals(200 * mb, space.shortfall)
        assertEquals(SetupSpace(0, 0, 0, 5), SetupSpace.of(emptyList(), 5))
    }

    @Test
    fun missingInstallSpaceIsExplainedWithTheShortfall() {
        val space = SetupSpace.of(listOf(rootfs), freeBytes = rootfs.size)
        assertEquals(rootfs.size, space.installShortfall)
        assertTrue(ComponentSetupText.installShortfall(space).startsWith("空间不够，还差 3.0 MB，这次不会开始下载。"))
        assertEquals("存储空间不足，还差 3.0 MB。请释放空间后重试。", ComponentSetupText.reason(NotEnoughSpace(space)))
        assertEquals(ComponentSetupText.noSpace, ComponentSetupText.reason(IOException("No space left on device (os error 28)")))
    }

    @Test
    fun confirmationShowsSizesBeforeStarting() {
        val partial = rootfs.copy(downloaded = 1048576)
        val items = listOf(partial, driver)
        val space = SetupSpace.of(items, freeBytes = 1L shl 30)
        assertEquals("开始前请确认：共 2 个组件，需要下载 2.5 MB（之前已下载的 1.0 MB 不会重复下载）。下载完成后会自动校验并解包。",
            ComponentSetupText.overview(items, space))
        assertEquals("Steam 运行系统 1 · 3.0 MB（已下载 1.0 MB）", ComponentSetupText.itemLine(partial))
        assertEquals("图形驱动 2 · 512.0 KB", ComponentSetupText.itemLine(driver))
        assertTrue(ComponentSetupText.space(space).startsWith("所需空闲空间：约 13.0 MB\n当前可用：1.00 GB\n"))
        assertEquals("512.0 KB，这次不会下载，点按加入", ComponentSetupText.optionalDesc(driver, false))
        assertEquals("512.0 KB，已加入这次下载，点按移出", ComponentSetupText.optionalDesc(driver, true))
    }

    @Test
    fun progressCopyShowsSizesAndPercent() {
        assertEquals("需要下载 2 个组件，共 3.5 MB。下载完成后会自动校验并解包。",
            ComponentSetupText.summary(2, rootfs.size + driver.size))
        assertEquals("第 1/2 项：Steam 运行系统（1，3.0 MB）", ComponentSetupText.step(1, 2, rootfs))
        assertEquals("已下载 1.5 MB / 3.0 MB（50%）", ComponentSetupText.downloading(rootfs.size / 2, rootfs.size))
        assertEquals(100, ComponentSetupText.percent(0, 0))
        assertEquals("2.00 GB", ComponentSetupText.size(2L shl 30))
    }

    @Test
    fun failuresExplainThemselves() {
        assertEquals("组件清单里没有适合这台设备 GPU 的图形驱动。\nSteam 运行系统没有可用的下载地址。",
            ComponentSetupText.blocked(listOf(SetupBlock("vulkanDriver", "noCandidate"), SetupBlock("rootfsSteam", "noSource"))))
        assertEquals(ComponentSetupText.inconsistent, ComponentSetupText.blocked(emptyList()))
        assertEquals("网络连接失败，请检查网络或代理设置后重试。", ComponentSetupText.reason(UnknownHostException("cdn")))
        assertEquals("SHA-256 不匹配", ComponentSetupText.reason(IOException("SHA-256 不匹配")))
        assertEquals(HomeUiText.opSessionActiveBody, ComponentSetupText.reason(SessionActiveException("busy")))
        for (raw in listOf("无法打开 /data/user/0/example", "java.io.IOException", "读取失败 (os error 2)")) {
            val reason = ComponentSetupText.reason(IOException(raw))
            assertTrue(reason.contains("重试"))
            assertFalse(reason.contains(raw))
        }
        assertTrue(ComponentSetupText.installFailed(IllegalStateException("已取消")).endsWith("重试时从断点继续。"))
    }

    @Test
    fun failedVerificationDoesNotPromiseToKeepDiscardedBytes() {
        val failure = "SHA-256 校验失败，已丢弃下载"
        val copy = ComponentSetupText.installFailed(IllegalStateException(failure))
        assertTrue(copy, failure in copy)
        assertTrue(copy, "已下载的部分会保留" !in copy)
        assertTrue("不会重复下载" !in ComponentSetupText.retryDesc)
    }

    @Test
    fun missingSpaceOffersStorageReturnAndExplicitRecheckWithoutDownloading() {
        val copy = ComponentSetupText.installShortfall(SetupSpace.of(listOf(rootfs), 0))
        assertTrue(copy, "管理存储空间" in copy)
        assertTrue(copy, "返回后会重新检查" in copy)
        assertTrue(copy, ComponentSetupText.recheck in copy)
        assertTrue(copy, "这次不会开始下载" in copy)
    }

    @Test
    fun noUserFacingCopyPointsToDeveloperOptions() {
        val copy = listOf(
            ComponentSetupText.noCatalog,
            ComponentSetupText.unsupported, ComponentSetupText.background, ComponentSetupText.stillIncomplete,
            ComponentSetupText.installShortfall(SetupSpace.of(listOf(rootfs), 0)),
            ComponentSetupText.unpackShortfall(SetupSpace.of(listOf(rootfs), rootfs.size * 2)),
            ComponentSetupText.startAnywayDesc, ComponentSetupText.cleanupDesc,
        )
        copy.forEach { assertTrue(it, !it.contains("开发者选项")) }
    }
}
