package com.langame.lunet

import kotlin.math.ceil

/** One opt-in sample of one decoder generation. Match only real output and render receipts by PTS.
 * No wall clock, callback arrival time, estimated network transit or cloud data is used. */
internal class StreamCheck(
    val target: VideoTarget,
    private val initial: StreamHudReading,
    private val startNs: Long,
    val decoder: String? = null,
) {
    data class Limits(val width: Int, val height: Int, val fps: Int, val bitrateBps: Long)
    data class Sample(val count: Int, val p50Ms: Double, val p95Ms: Double)
    data class Report(
        val seconds: Double,
        val received: Long?, val lost: Long?, val late: Long?, val queuedDrops: Long?, val hostDrops: Long?,
        val payloadMbps: Double?, val decode: Sample?, val surface: Sample?, val interval: Sample?,
        val observation: String, val trial: Limits?,
    )

    private data class Frame(val submittedNs: Long, var output: Boolean = false)
    private val pending = linkedMapOf<Long, Frame>()
    private val decodeNs = ArrayList<Long>()
    private val surfaceNs = ArrayList<Long>()
    private val intervals = ArrayList<Long>()
    private var previousRenderNs: Long? = null
    @Volatile var report: Report? = null
        private set

    @Synchronized fun submitted(pts: Long, nowNs: Long) {
        if (report != null || decodeNs.size >= MAX_FRAMES) return
        if (pending.size >= 128) pending.remove(pending.keys.first())
        // A repeated, still outstanding PTS is ambiguous. Do not attribute either receipt.
        pending[pts] = if (pts in pending) Frame(-1L) else Frame(nowNs)
    }

    @Synchronized fun decoded(pts: Long, nowNs: Long) {
        val frame = pending[pts] ?: return
        if (frame.output || frame.submittedNs < 0 || nowNs < frame.submittedNs || decodeNs.size >= MAX_FRAMES) return
        frame.output = true
        decodeNs.add(nowNs - frame.submittedNs)
    }

    @Synchronized fun discarded(pts: Long) { pending.remove(pts) }

    @Synchronized fun rendered(pts: Long, renderNs: Long) {
        val frame = pending.remove(pts) ?: return
        if (!frame.output || renderNs < frame.submittedNs) return
        val previous = previousRenderNs
        if (previous != null) {
            if (renderNs <= previous) return
            intervals.add(renderNs - previous)
        }
        previousRenderNs = renderNs
        surfaceNs.add(renderNs - frame.submittedNs)
    }

    private fun summarize(samples: List<Long>): Sample? {
        if (samples.size < 30) return null
        val sorted = samples.sorted()
        fun percentile(q: Double) = sorted[ceil(q * sorted.size).toInt() - 1] / 1_000_000.0
        return Sample(sorted.size, percentile(0.5), percentile(0.95))
    }

    @Synchronized fun finish(end: StreamHudReading, nowNs: Long, maxBitrate: Long): Report {
        report?.let { return it }
        pending.clear()
        val seconds = (nowNs - startNs) / 1e9
        fun delta(before: Long?, after: Long?): Long? =
            if (before == null || after == null || after < before) null else after - before
        val received = delta(initial.receivedFrames, end.receivedFrames)
        val lost = delta(initial.unrecoverableFrames, end.unrecoverableFrames)
        val late = delta(initial.lateFrames, end.lateFrames)
        val queued = delta(initial.receiveQueueDroppedFrames, end.receiveQueueDroppedFrames)
        val hostDrops = delta(initial.hostDroppedFrames, end.hostDroppedFrames)
        val mbps = delta(initial.receivedBytes, end.receivedBytes)?.takeIf { seconds > 0 }?.let { it * 8e-6 / seconds }
        val decode = summarize(decodeNs)
        val surface = summarize(surfaceNs)
        val interval = summarize(intervals)
        val budget = 1000.0 / target.fps
        val fps = target.fps.toInt()
        val lowerFps = listOf(240, 144, 120, 90, 60, 30, 15).firstOrNull { it < fps }
        var trial: Limits? = null
        val observation = when {
            seconds !in 14.0..18.0 || received == null || received < 60 || lost == null || late == null ->
                uiText(R.string.stream_sample_insufficient)
            lost + late >= maxOf(3.0, received * 0.01) -> {
                val cap = minOf(maxBitrate, mbps?.times(1e6)?.toLong() ?: maxBitrate)
                if (cap > 500_000 && fps >= 15)
                    trial = Limits(target.width, target.height, fps, (cap * 0.8).toLong().coerceAtLeast(500_000))
                uiText(R.string.stream_sample_network)
            }
            hostDrops != null && hostDrops >= maxOf(3.0, received * 0.01) ->
                uiText(R.string.stream_sample_host)
            decode == null || surface == null || interval == null ->
                uiText(R.string.stream_sample_pacing_unknown)
            interval.p95Ms > budget * 1.5 && (decode.p95Ms > budget || (queued ?: 0) >= 3) -> {
                if (lowerFps != null && maxBitrate >= 500_000)
                    trial = Limits(target.width, target.height, lowerFps, maxBitrate)
                uiText(R.string.stream_sample_decoder)
            }
            interval.p95Ms > budget * 1.5 ->
                uiText(R.string.stream_sample_surface)
            else -> uiText(R.string.stream_sample_stable)
        }
        return Report(seconds, received, lost, late, queued, hostDrops, mbps, decode, surface, interval, observation, trial)
            .also { report = it }
    }

    companion object {
        const val DURATION_MS = 15_000L
        private const val MAX_FRAMES = 7200
    }
}
