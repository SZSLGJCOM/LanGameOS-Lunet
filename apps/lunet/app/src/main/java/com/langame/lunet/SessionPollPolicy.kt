package com.langame.lunet

/**
 * Session-time main-thread policy: when the 500 ms progress poll may republish the
 * guest seat, when a stopped home may rebuild, and how InputDeviceListener bursts
 * are coalesced. Pure logic so the unit test does not need the framework.
 */
internal object SessionPollPolicy {
    const val PROGRESS_POLL_MS = 500L
    const val INPUT_DEVICE_COALESCE_MS = 100L

    // The first pointer enter can be lost between Xwayland's toplevel and its input binding.
    // Wait for the desktop's ready signal and presentation before assigning pointer focus.
    fun canPlaceDefaultSeat(desktop: Boolean, handedOver: Boolean) = !desktop || handedOver

    /**
     * After the guest seat is live, republishing it every poll calls [SeatCursorView.placeOnScreen]
     * and keeps the Activity window at ~2 fps (K50 BufferQueueProducer, 2026-11-12).
     */
    fun shouldRequestDefaultSeat(hasStartError: Boolean, hasLiveSeat: Boolean): Boolean =
        !hasStartError && !hasLiveSeat

    /** Home [refreshUi] must not rebuild the wall while [MainActivity] is stopped (session in front). */
    fun shouldRefreshHomeUi(visible: Boolean): Boolean = visible
}

/**
 * Coalesces a burst of events into one trailing action: the first event schedules work,
 * later events in the same window reuse that pass.
 */
internal class TrailingCoalesce {
    private var pending = false

    /** True when the caller should post the delayed action. */
    fun schedule(): Boolean {
        if (pending) return false
        pending = true
        return true
    }

    fun fired() {
        pending = false
    }
}