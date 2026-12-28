package com.langame.lunet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class HomeFocusPolicyTest {
    private data class FocusCandidate(val id: String, val visible: Boolean, val enabled: Boolean)

    private fun pickDefaultFocus(carousel: FocusCandidate?, startAction: FocusCandidate?, emptyAction: FocusCandidate?) =
        HomeFocusPolicy.pickDefaultFocus(carousel, startAction, emptyAction) { it.visible && it.enabled }?.id

    @Test
    fun emptyStateUsesPrimaryEmptyAction() {
        val empty = FocusCandidate("steam-entry", visible = true, enabled = true)
        assertEquals(
            "steam-entry",
            pickDefaultFocus(carousel = null, startAction = null, emptyAction = empty),
        )
    }

    @Test
    fun carouselWinsWhenPresent() {
        val carousel = FocusCandidate("carousel-item-0", visible = true, enabled = true)
        val start = FocusCandidate("start-steam", visible = true, enabled = true)
        val empty = FocusCandidate("steam-entry", visible = true, enabled = true)
        assertEquals("carousel-item-0", pickDefaultFocus(carousel, start, empty))
    }

    @Test
    fun startActionWinsWhenCarouselMissing() {
        val start = FocusCandidate("start-steam", visible = true, enabled = true)
        val empty = FocusCandidate("steam-entry", visible = true, enabled = true)
        assertEquals("start-steam", pickDefaultFocus(null, start, empty))
    }

    @Test
    fun hiddenOrDisabledCandidatesAreSkipped() {
        val hiddenCarousel = FocusCandidate("carousel-item-0", visible = false, enabled = true)
        val disabledStart = FocusCandidate("start-steam", visible = true, enabled = false)
        val empty = FocusCandidate("add-folder", visible = true, enabled = true)
        assertEquals("add-folder", pickDefaultFocus(hiddenCarousel, disabledStart, empty))
    }

    @Test
    fun neverFallsBackToATabId() {
        assertNull(pickDefaultFocus(null, null, null))
    }
}
