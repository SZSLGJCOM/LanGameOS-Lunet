package com.langame.lunet

import org.junit.Assert.*
import org.junit.Test

class GameDisplayTest {
    @Test fun frameGenerationUsesTheRendererModesForSavedAndLaunchValues() {
        for (value in listOf("auto", "adaptive", "panel", "3x", "x3", "3")) {
            assertEquals(value, FrameGeneration.Adaptive, FrameGeneration.read(value))
        }
        for (value in listOf("2x", "x2", "2", "on", "true", "yes", " 2X ")) {
            assertEquals(value, FrameGeneration.Double, FrameGeneration.read(value))
        }
        for (value in listOf(null, "", "off", "unknown")) {
            assertEquals(FrameGeneration.Off, FrameGeneration.read(value))
        }
        assertEquals(0, FrameGeneration.Off.nativeMode)
        assertEquals(2, FrameGeneration.Double.nativeMode)
        assertEquals(3, FrameGeneration.Adaptive.nativeMode)
        FrameGeneration.entries.forEach { assertEquals(it, FrameGeneration.read(it.key)) }
    }

    @Test fun adaptiveGenerationUsesAvailableDisplaySlotsAndHonorsPanelLimit() {
        assertEquals(40, FrameGeneration.Off.outputFps(40, 144))
        assertEquals(80, FrameGeneration.Double.outputFps(40, 144))
        assertEquals(144, FrameGeneration.Adaptive.outputFps(40, 144))
        assertEquals(120, FrameGeneration.Adaptive.outputFps(30, 165))
        assertEquals(60, FrameGeneration.Double.outputFps(45, 60))
    }

    @Test fun newGamesUseOneDefault720pChoiceAndOnlyShowHeights() {
        val display = GameDisplay.resolve(null, null)
        assertEquals(GameDisplayMode.Smart, display.mode)
        assertNull(display.resolution)
        assertEquals("1280x720", display.selectedSize)
        assertEquals(listOf("720p（默认）", "900p", "1080p"), display.sizeOptions().values.toList())
        val explicit = GameDisplay.resolve("smart", "1600x900")
        assertEquals("900p", explicit.sizeOptions()[explicit.selectedSize])
    }

    @Test fun legacyDesktopAndCustomSizesStayVisibleWhenChangingMode() {
        for (size in listOf("1280x720", "1366x768")) {
            val display = GameDisplay.resolve(null, size)
            assertEquals(GameDisplayMode.Fit, display.mode)
            assertTrue(display.sizeOptions().getValue(display.selectedSize).contains(size.replace('x', '×')))
        }
        val smart = GameDisplay.resolve("smart", "1366x768")
        assertTrue(smart.sizeOptions().getValue(smart.selectedSize).contains("768p"))
        assertEquals("1366x768", smart.resolution)
    }

    @Test fun fixedModesOfferSessionDefaultAndExactSizes() {
        for ((mode, key) in listOf(GameDisplayMode.Fit to "fit", GameDisplayMode.Crop to "crop",
            GameDisplayMode.Stretch to "stretch")) {
            val display = GameDisplay.resolve(key, null)
            assertEquals(mode, display.mode)
            assertNull(display.selectedSize)
            assertEquals("会话默认", display.sizeOptions()[null])
            assertEquals("1920×1080", display.sizeOptions()["1920x1080"])
        }
    }
}
