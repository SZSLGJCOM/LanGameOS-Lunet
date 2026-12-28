package com.langame.lunet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class HomeMotionTest {
    @Test
    fun cubicBezierMatchesCssCurves() {
        val linear = CubicBezier(0f, 0f, 1f, 1f)
        for (t in listOf(0f, 0.25f, 0.5f, 0.9f, 1f)) assertEquals(t, linear.ease(t), 1e-3f)
        // ease-out curves: ahead of linear, monotonic, end at 1.
        var last = 0f
        for (i in 1..20) {
            val t = i / 20f
            val e = HomeMotion.EASE.ease(t)
            assertTrue(e >= last - 1e-4f)
            if (t < 1f) assertTrue(e > t)
            last = e
        }
        assertEquals(1f, HomeMotion.EASE.ease(1f), 0f)
        // cubic-bezier(0.16, 1, 0.3, 1) at x = 0.5 is about 0.97.
        assertEquals(0.97f, HomeMotion.EASE.ease(0.5f), 0.01f)
        assertEquals(0.5f, CubicBezier(0.42f, 0f, 0.58f, 1f).ease(0.5f), 1e-3f)
    }

    @Test
    fun sweepFollowsTheKeyframes() {
        assertEquals(-HomeMotion.CARD_SWEEP_TRAVEL to 0f, HomeMotion.sweep(0f))
        val (xPeak, aPeak) = HomeMotion.sweep(HomeMotion.CARD_SWEEP_PEAK)
        assertEquals(1f, aPeak, 1e-3f)
        assertTrue(xPeak > -HomeMotion.CARD_SWEEP_TRAVEL)
        val (xEnd, aEnd) = HomeMotion.sweep(1f)
        assertEquals(HomeMotion.CARD_SWEEP_TRAVEL, xEnd, 1e-4f)
        assertEquals(0f, aEnd, 1e-4f)
    }

    @Test
    fun nearestScrollMovesOnlyWhenNeeded() {
        // In view: stay.
        assertEquals(100, HomeMotion.nearestScroll(100, 800, 300, 500, 3, 2000))
        // Off to the right: right edge lands at the viewport edge (minus the inset).
        assertEquals(1000 + 3 - 800, HomeMotion.nearestScroll(0, 800, 780, 1000, 3, 2000))
        // Off to the left: left edge lands at the inset.
        assertEquals(397, HomeMotion.nearestScroll(600, 800, 400, 620, 3, 2000))
        // Clamped at both ends.
        assertEquals(0, HomeMotion.nearestScroll(50, 800, 1, 70, 3, 2000))
        assertEquals(300, HomeMotion.nearestScroll(0, 800, 1050, 1100, 3, 300))
        // Wider than the viewport: show its start.
        assertEquals(97, HomeMotion.nearestScroll(0, 800, 100, 1000, 3, 2000))
    }

    @Test
    fun pageEntersFromTheSideThatWasAskedFor() {
        // Same tab (a page inside it, e.g. 「全部游戏」): no side.
        assertEquals(0, HomeMotion.pageDirection(0, 0))
        assertEquals(0, HomeMotion.pageDirection(2, 2, step = 1))
        // Picked by touch: the order of the tabs decides.
        assertEquals(1, HomeMotion.pageDirection(0, 3))
        assertEquals(-1, HomeMotion.pageDirection(3, 1))
        // R1 on the last tab wraps to the first and still moves right; L1 on the first moves left.
        assertEquals(1, HomeMotion.pageDirection(4, 0, step = 1))
        assertEquals(-1, HomeMotion.pageDirection(0, 4, step = -1))
    }

    @Test
    fun hintBarSplitsButtonsFromLabels() {
        assertEquals(listOf("A" to "确认", "L1/R1" to "切换", "≡" to "设置"), HintBar.segments(HomeUiText.hintBar))
        assertEquals(listOf("A" to "确认", "L1/R1" to "切换", "B" to "返回"), HintBar.segments(HomeUiText.entryHint))
        assertEquals(listOf("A" to "启动", "←→" to "选游戏"), HintBar.segments("A 启动 / ←→ 选游戏"))
        assertEquals(listOf(null to "说明"), HintBar.segments("说明"))
        assertEquals(emptyList<Pair<String?, String>>(), HintBar.segments(""))
    }
}
