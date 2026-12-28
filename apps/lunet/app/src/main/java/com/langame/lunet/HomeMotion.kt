package com.langame.lunet

/** CSS cubic-bezier timing, shared by the view interpolators and motion tests. */
internal class CubicBezier(private val x1: Float, private val y1: Float, private val x2: Float, private val y2: Float) {
    fun ease(t: Float): Float {
        if (t <= 0f) return 0f
        if (t >= 1f) return 1f
        // Solve x(u) = t for u (Newton, then bisection as a fallback), return y(u).
        var u = t
        repeat(8) {
            val dx = curve(u, x1, x2) - t
            val d = slope(u, x1, x2)
            if (kotlin.math.abs(dx) < 1e-5f) return curve(u, y1, y2)
            if (kotlin.math.abs(d) < 1e-6f) return@repeat
            u = (u - dx / d).coerceIn(0f, 1f)
        }
        var lo = 0f
        var hi = 1f
        u = t
        repeat(30) {
            val x = curve(u, x1, x2)
            if (kotlin.math.abs(x - t) < 1e-5f) return curve(u, y1, y2)
            if (x < t) lo = u else hi = u
            u = (lo + hi) / 2f
        }
        return curve(u, y1, y2)
    }

    private fun curve(u: Float, a: Float, b: Float): Float {
        val v = 1f - u
        return 3f * v * v * u * a + 3f * v * u * u * b + u * u * u
    }

    private fun slope(u: Float, a: Float, b: Float): Float {
        val v = 1f - u
        return 3f * v * v * a + 6f * v * u * (b - a) + 3f * u * u * (1f - b)
    }
}

/** Motion and spacing for the hero, game cards and focus ring. */
internal object HomeMotion {
    val EASE = CubicBezier(0.16f, 1f, 0.3f, 1f)
    val GLIDE = CubicBezier(0.2f, 0.8f, 0.2f, 1f)

    const val HERO_CROSSFADE_MS = 460L
    const val TITLE_ENTER_MS = 460L
    const val TITLE_ENTER_SHIFT_DP = 18
    /** Video layer scale while hidden; the still scales to it while the video shows. */
    const val MEDIA_SCALE = 1.025f

    const val CARD_RESIZE_MS = 210L
    /** Selected card lift: y −2 (spring 520 / 38 / 0.72 is critically damped, settles in about 0.16 s). */
    const val CARD_LIFT_DP = 2
    const val CARD_LIFT_MS = 160L
    /** Dim unselected cards by 14%. */
    const val CARD_DIM_ALPHA = 36
    const val CARD_DIM_MS = 220L
    const val CARD_ART_FADE_MS = 200L
    /** Subtle highlight on the first landscape reveal only. */
    const val CARD_SWEEP_MS = 360L
    const val CARD_SWEEP_PEAK = 0.24f
    const val CARD_SWEEP_TRAVEL = 0.45f
    const val CARD_SWEEP_ALPHA = 20
    /** Rail edge inset when a card is scrolled into view. */
    const val RAIL_EDGE_DP = 3

    const val FAST_MS = 140L
    const val BASE_MS = 220L
    const val SLOW_MS = 320L
    /** Touch and gamepad presses share feedback. */
    const val PRESS_SCALE = 0.98f
    const val BUTTON_PRESS_SCALE = 0.96f
    /** Travel time between the previous and newly focused card. */
    const val RING_GLIDE_MS = 280L
    /** A tab page enters this far from the side it was asked for (L1 / ←: from the left). */
    const val PAGE_SHIFT_DP = 28
    /** A page opened inside a tab (「全部游戏」) rises this far instead. */
    const val PAGE_RISE_DP = 14
    /** Loading placeholders breathe between full and this opacity. */
    const val SKELETON_LOW_ALPHA = 0.45f
    const val SKELETON_PULSE_MS = 900L

    /**
     * Side a new tab page comes from: the L1 / R1 step when there is one (so R1 from the last tab
     * wrapping to the first still moves right), otherwise the order of the two tabs; 0 = same tab.
     */
    fun pageDirection(fromOrdinal: Int, toOrdinal: Int, step: Int? = null): Int = when {
        fromOrdinal == toOrdinal -> 0
        step != null && step != 0 -> if (step > 0) 1 else -1
        else -> if (toOrdinal > fromOrdinal) 1 else -1
    }

    fun lerp(from: Float, to: Float, t: Float): Float = from + (to - from) * t

    /**
     * Sweep at linear time [t]: x offset as a share of the card width and opacity 0..1. CSS keyframes
     * apply the timing function per segment: transform 0 % → 100 %, opacity 0 % → 24 % → 100 %.
     */
    fun sweep(t: Float): Pair<Float, Float> {
        val tt = t.coerceIn(0f, 1f)
        val x = -CARD_SWEEP_TRAVEL + 2 * CARD_SWEEP_TRAVEL * GLIDE.ease(tt)
        val alpha = if (tt < CARD_SWEEP_PEAK) GLIDE.ease(tt / CARD_SWEEP_PEAK)
        else 1f - GLIDE.ease((tt - CARD_SWEEP_PEAK) / (1f - CARD_SWEEP_PEAK))
        return x to alpha
    }

    /**
     * `scrollIntoView({ inline: "nearest" })`: the smallest scroll that shows [childLeft, childRight]
     * with [edge] px to spare; no scroll when it is already in view; clamped to 0..[maxScroll].
     */
    fun nearestScroll(scrollX: Int, viewport: Int, childLeft: Int, childRight: Int, edge: Int, maxScroll: Int): Int {
        val target = when {
            childRight - childLeft + 2 * edge >= viewport -> childLeft - edge
            childLeft - edge < scrollX -> childLeft - edge
            childRight + edge > scrollX + viewport -> childRight + edge - viewport
            else -> scrollX
        }
        return target.coerceIn(0, maxOf(0, maxScroll))
    }
}
