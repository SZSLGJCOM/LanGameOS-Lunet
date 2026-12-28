package com.langame.lunet

/** Compositor posts (including synthetic frames), never panel refreshes or game logic ticks. */
internal data class GameplayWindow(
    val count: Int,
    val totalUs: Long,
    val p95Us: Long,
    val over50Ms: Int,
) {
    val fps get() = count * 1_000_000.0 / totalUs
    fun summary() = uiText(R.string.session_review_summary,
        fps, p95Us / 1_000.0, totalUs / 1_000_000.0, count, over50Ms)

    companion object {
        // Same nearest-rank convention as the offline gameplay matrix. Surface replacement
        // clears the ring, so require a fresh sample before allowing another review.
        fun summarize(intervalsUs: LongArray): GameplayWindow {
            require(intervalsUs.size in 30..240 && intervalsUs.all { it in 1..0xffff_ffffL })
            val n = intervalsUs.size
            return GameplayWindow(n, intervalsUs.sum(), intervalsUs.sortedArray()[(95 * n - 1) / 100],
                intervalsUs.count { it > 50_000 })
        }
    }
}
