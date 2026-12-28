package com.langame.lunet

import kotlin.math.pow
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class HomePaletteTest {
    @Test fun gradientsDoNotIntroduceAHue() {
        with(HomePalette) {
            for (gradient in listOf(backdrop, rim, side, edges, launch, title)) {
                for (color in gradient) {
                    assertEquals(color and 255, color ushr 8 and 255)
                    assertEquals(color and 255, color ushr 16 and 255)
                }
            }
        }
    }

    @Test fun theSubjectIsVisibleThroughTheCentreAndRightOfTheScrim() {
        assertEquals(0, HomePalette.side.last() ushr 24)
        assertEquals(0, HomePalette.edges[HomePalette.edges.size / 2] ushr 24)
        assertEquals(0, HomePalette.launch.last() ushr 24)
    }

    @Test fun secondaryTextRemainsReadableOverWhiteArtwork() {
        fun luminance(gray: Double): Double {
            val channel = gray / 255
            return if (channel <= 0.04045) channel / 12.92 else ((channel + 0.055) / 1.055).pow(2.4)
        }
        val text = luminance((LunetStyle.secondary and 255).toDouble())
        // Check the title area, top navigation and startup copy at their lightest stops.
        for (color in listOf(HomePalette.side[1], HomePalette.edges[1], HomePalette.launch[3])) {
            val opacity = (color ushr 24) / 255.0
            val surface = luminance((color and 255) * opacity + 255 * (1 - opacity))
            assertTrue((text + 0.05) / (surface + 0.05) >= 4.5)
        }
    }
}
