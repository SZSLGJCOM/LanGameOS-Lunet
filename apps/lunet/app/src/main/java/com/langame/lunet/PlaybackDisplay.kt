package com.langame.lunet

import android.view.Choreographer
import android.view.Display
import android.view.Window
import kotlin.math.abs
import kotlin.math.roundToInt

internal data class PlaybackDisplayMode(val id: Int, val width: Int, val height: Int, val hz: Float)

/** MediaCodec can release two pictures into one display interval when
 * the presentation timestamp straddles a latch boundary. Place timestamps
 * inside the preceding scan interval. Never feed this correction back
 * into the A/V clock or the decoder's media PTS. */
internal data class PlaybackVsync(val phase: Long, val period: Long) {
    fun timestamp(target: Long, now: Long, sourcePeriod: Long): Long {
        if (period <= 0L || now - phase !in 0L..150_000_000L ||
            target < now || sourcePeriod + sourcePeriod / 50 < period) return target
        // Leave the compositor most of a scan for latching the buffer.
        val offset = Math.floorMod(target - phase - period / 5 + period / 2, period)
        return maxOf(now, target + period / 2 - offset)
    }
}

/** Give a slightly late video buffer another scanout slot before the next
 * source frame. Keep the physical resolution and the real video cadence. */
internal fun playbackDisplayMode(
    current: PlaybackDisplayMode, supported: List<PlaybackDisplayMode>, fps: Double,
): PlaybackDisplayMode? {
    if (!fps.isFinite() || fps <= 0.0) return null
    val candidates = supported.filter { mode ->
        val ratio = mode.hz / fps
        // 59.94 and 60 Hz sources may share a 120 Hz panel mode.
        mode.width == current.width && mode.height == current.height &&
            ratio.roundToInt() >= 2 && abs(ratio - ratio.roundToInt()) <= ratio * 0.002
    }
    return candidates.firstOrNull { it.id == current.id } ?: candidates.minByOrNull { it.hz }
}

/** Main thread only. The window owns the refresh preference for this stream.
 * Do not change system settings or override a later request by another owner. */
internal class PlaybackDisplay {
    private data class Preference(val id: Int, val rate: Float)
    private var original: Preference? = null
    private var requested: Preference? = null
    private var lastFps = 0.0
    private var displayId = -1
    private var width = 0
    private var height = 0
    private var sampling: Display? = null
    @Volatile private var vsync: PlaybackVsync? = null
    private val sample = object : Choreographer.FrameCallback {
        override fun doFrame(frameTimeNanos: Long) {
            val display = sampling ?: return
            val hz = display.refreshRate
            vsync = if (display.isValid && hz.isFinite() && hz > 0f) {
                PlaybackVsync(frameTimeNanos, (1_000_000_000.0 / hz).toLong())
            } else null
            Choreographer.getInstance().postFrameCallbackDelayed(this, 64)
        }
    }

    /** Only the immutable timing sample crosses to the video worker. */
    fun timestamp(target: Long, now: Long, sourcePeriod: Long): Long =
        vsync?.timestamp(target, now, sourcePeriod) ?: target

    // Release to MediaCodec ahead of time, without delaying the intended
    // presentation or keeping a second decoded output on the video worker.
    fun releaseLead(now: Long, normal: Long): Long {
        val sample = vsync ?: return normal
        if (now - sample.phase !in 0L..150_000_000L) return normal
        return maxOf(normal, minOf(sample.period * 2, normal * 2, 33_333_334L))
    }

    fun update(window: Window, display: Display?, fps: Double) {
        if (display == null) return
        val active = display.mode
        if (lastFps == fps && displayId == display.displayId &&
            width == active.physicalWidth && height == active.physicalHeight) return
        val mode = playbackDisplayMode(active.info(), display.supportedModes.map { it.info() }, fps)
        if (mode == null) {
            restore(window)
        } else {
            val attrs = window.attributes
            val before = Preference(attrs.preferredDisplayModeId, attrs.preferredRefreshRate)
            if (original == null) original = before
            val next = Preference(mode.id, mode.hz)
            if (next != before) {
                attrs.preferredDisplayModeId = next.id
                attrs.preferredRefreshRate = next.rate
                window.attributes = attrs
            }
            requested = next
        }
        displayId = display.displayId
        width = active.physicalWidth
        height = active.physicalHeight
        lastFps = fps
        if (sampling !== display) {
            val choreographer = Choreographer.getInstance()
            choreographer.removeFrameCallback(sample)
            sampling = display
            vsync = null
            choreographer.postFrameCallback(sample)
        }
    }

    fun restore(window: Window) {
        lastFps = 0.0
        if (sampling != null) Choreographer.getInstance().removeFrameCallback(sample)
        sampling = null
        vsync = null
        val saved = original ?: return
        val attrs = window.attributes
        if (requested != saved && requested == Preference(attrs.preferredDisplayModeId, attrs.preferredRefreshRate)) {
            attrs.preferredDisplayModeId = saved.id
            attrs.preferredRefreshRate = saved.rate
            window.attributes = attrs
        }
        requested = null
        original = null
    }

    private fun Display.Mode.info() = PlaybackDisplayMode(modeId, physicalWidth, physicalHeight, refreshRate)
}
