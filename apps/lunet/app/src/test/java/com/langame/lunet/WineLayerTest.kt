package com.langame.lunet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class WineLayerTest {
    private val mib = 1024L * 1024
    private val wine = SetupItem("wine", "wine-a", "9.0", 300 * mib, 100 * mib)
    private val fex = SetupItem("x86Emulator", "fex-a", "2410", 40 * mib)
    private val rootfs = SetupItem("rootfs", "m1", "1", 900 * mib)

    @Test
    fun readyWhenEverySlotIsActive() {
        val state = WineLayer.decide("ready", true, mapOf("wine" to "wine-a", "dxvk" to "dxvk-a", "x86Emulator" to "fex-a"), emptyList(), emptyList())
        assertEquals(WineLayerState.Ready(mapOf("wine" to "wine-a", "dxvk" to "dxvk-a", "x86Emulator" to "fex-a")), state)
        assertEquals("已就绪：Wine、DXVK、x86 转译（FEX）", WineLayerText.status(state))
    }

    @Test
    fun installsOnlyTheMissingLayerPartsInOrder() {
        // The d3d11 plan also lists the vkcube rootfs; a Steam player must not download it for the layer.
        val state = WineLayer.decide("needsComponents", true, mapOf("dxvk" to "dxvk-a", "wine" to null),
            listOf(rootfs, fex, wine), emptyList())
        assertEquals(WineLayerState.Installable(listOf(wine, fex), mapOf("dxvk" to "dxvk-a")), state)
        assertEquals(240 * mib, (state as WineLayerState.Installable).downloadBytes)
        assertEquals("还缺 Wine、x86 转译（FEX），需要下载 240 MB。", WineLayerText.status(state))
    }

    @Test
    fun neverInstallsHalfALayer() {
        val noSource = WineLayer.decide("needsComponents", true, emptyMap(), listOf(wine, fex), listOf(SetupBlock("dxvk", "noSource"),
            SetupBlock("rootfs", "noSource")))
        assertEquals(WineLayerState.Blocked(listOf(SetupBlock("dxvk", "noSource"))), noSource)
        assertEquals("暂时无法安装。DXVK：暂时无法下载，请检查更新", WineLayerText.status(noSource))
        val uncovered = WineLayer.decide("needsComponents", true, emptyMap(), listOf(wine), emptyList())
        assertEquals(WineLayerState.Blocked(listOf(SetupBlock("dxvk", "noCandidate"), SetupBlock("x86Emulator", "noCandidate"))), uncovered)
    }

    @Test
    fun noCatalogAndUnsupportedDevices() {
        assertEquals(WineLayerState.NoCatalog, WineLayer.decide("needsComponents", false, emptyMap(), emptyList(), emptyList()))
        assertEquals(WineLayerState.Unsupported, WineLayer.decide("unsupported", true, emptyMap(), listOf(wine), emptyList()))
        assertTrue(WineLayerText.STEAM.contains("不会改动 Steam 自己的设置"))
    }
}
