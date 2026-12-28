package com.langame.lunet

import kotlin.math.abs

internal enum class PresentationClockSource { VIDEO, AUDIO, AUDIO_OUT_OF_RANGE }
internal data class VideoPresentationPlan(val renderNanos: Long, val drop: Boolean,
    val source: PresentationClockSource, val audioSkewMicros: Long?, val latePresentation: Boolean = false)

/** One output buffer's deadline, with no decoded-frame queue or UI-thread timer.
 * Source PTS is never passed directly as Android's monotonic surface timestamp. */
internal class VideoPresentationClock(numerator: Int, denominator: Int) {
    init { require(numerator > 0 && denominator > 0) }
    val framePeriodNanos = 1_000_000_000L * denominator / numerator
    val releaseLeadNanos = minOf(framePeriodNanos, 16_666_667L)
    private var originMediaUs: Long? = null
    private var originNanos = 0L
    private var previousMediaUs: Long? = null
    private var releasedMediaUs: Long? = null
    private var releasedNanos = 0L
    private var releasedSource = PresentationClockSource.VIDEO
    var resets = 0L; private set
    var scheduled = 0L; private set
    var dropped = 0L; private set
    var latePresented = 0L; private set
    var audioScheduled = 0L; private set
    var audioOutOfRange = 0L; private set
    var lastAudioSkewMicros: Long? = null; private set
    var maximumWaitMicros = 0L; private set
    private var source = PresentationClockSource.VIDEO

    init { require(framePeriodNanos > 0) }

    fun plan(mediaUs: Long, dequeuedNanos: Long, audioMediaNanos: Long?, nowNanos: Long): VideoPresentationPlan {
        require(mediaUs >= 0)
        if (originMediaUs == null || previousMediaUs?.let { mediaUs < it } == true) reanchor(mediaUs, nowNanos)
        previousMediaUs = mediaUs
        var target = originNanos + Math.multiplyExact(mediaUs - requireNotNull(originMediaUs), 1_000L)
        val audioSkew = audioMediaNanos?.let { Math.multiplyExact(mediaUs, 1_000L) - it }
        source = when {
            audioSkew == null -> PresentationClockSource.VIDEO
            abs(audioSkew) <= MAX_ALIGNMENT_NS -> PresentationClockSource.AUDIO
            else -> PresentationClockSource.AUDIO_OUT_OF_RANGE
        }
        if (source == PresentationClockSource.AUDIO) {
            target = nowNanos + requireNotNull(audioSkew)
            // Retain the latest valid audio alignment if a route temporarily
            // loses timestamps. No stale timestamp is relabelled as audio evidence.
            originMediaUs = mediaUs; originNanos = target
        } else if (abs(target - nowNanos) > MAX_ALIGNMENT_NS) {
            reanchor(mediaUs, nowNanos); target = nowNanos
        }
        // Repeated polls of a pending output must use the same committed
        // predecessor. Only smooth small phase errors of consecutive frames.
        // Late frames, source discontinuities and audio route changes keep
        // their actual deadline so that recovery and A/V sync remain bounded.
        val dropped = target < nowNanos - framePeriodNanos
        val last = releasedMediaUs
        if (!dropped && last != null && source == releasedSource &&
            source != PresentationClockSource.AUDIO_OUT_OF_RANGE &&
            mediaUs - last in (framePeriodNanos / 2_000L)..(framePeriodNanos * 3 / 2_000L)) {
            val predicted = releasedNanos + framePeriodNanos
            val error = target - predicted
            if (abs(error) < framePeriodNanos / 2 && predicted >= nowNanos) {
                // Track slow clock drift without turning sub-frame jitter
                // into alternating short and long intervals at the display.
                val step = framePeriodNanos / 128
                target = predicted + (error / 12).coerceIn(-step, step)
            }
        }
        // Do not hold a codec output indefinitely waiting for an audio route.
        // Beyond this budget the real frame is shown and loss of alignment is explicit.
        if (target - nowNanos > releaseLeadNanos && nowNanos - dequeuedNanos >= MAX_HOLD_NS) {
            source = PresentationClockSource.AUDIO_OUT_OF_RANGE
            reanchor(mediaUs, nowNanos); target = nowNanos
        }
        lastAudioSkewMicros = audioSkew?.div(1_000)
        return VideoPresentationPlan(target, target < nowNanos - framePeriodNanos,
            source, lastAudioSkewMicros)
    }

    fun record(plan: VideoPresentationPlan, dequeuedNanos: Long, nowNanos: Long) {
        releasedMediaUs = if (plan.drop || plan.latePresentation) null else previousMediaUs
        releasedNanos = plan.renderNanos
        releasedSource = plan.source
        if (plan.drop) dropped++ else scheduled++
        if (plan.latePresentation) latePresented++
        if (!plan.drop && plan.source == PresentationClockSource.AUDIO) audioScheduled++
        if (plan.source == PresentationClockSource.AUDIO_OUT_OF_RANGE) audioOutOfRange++
        maximumWaitMicros = maxOf(maximumWaitMicros, (nowNanos - dequeuedNanos).coerceAtLeast(0) / 1_000)
    }

    /** A persistently slower video path must still make visible progress. A late
     * frame is disposable only when an actual newer decoded output replaces it. */
    fun resolveLate(plan: VideoPresentationPlan, newerOutputReady: Boolean, nowNanos: Long): VideoPresentationPlan =
        if (plan.drop && !newerOutputReady) plan.copy(renderNanos = nowNanos, drop = false, latePresentation = true) else plan

    fun details(): String = uiText(R.string.video_presentation, source.name, scheduled, dropped, latePresented) +
        uiText(R.string.video_audio_scheduling, audioScheduled, audioOutOfRange, resets) +
        uiText(R.string.video_clock_skew, lastAudioSkewMicros?.let { "$it μs" } ?: uiText(R.string.video_unavailable),
            maximumWaitMicros)

    private fun reanchor(mediaUs: Long, nowNanos: Long) {
        releasedMediaUs = null
        if (originMediaUs != null) resets++
        originMediaUs = mediaUs; originNanos = nowNanos
    }

    companion object {
        private const val MAX_ALIGNMENT_NS = 100_000_000L
        private const val MAX_HOLD_NS = 50_000_000L
    }
}
