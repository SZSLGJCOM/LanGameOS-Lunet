package com.langame.lunet

import java.util.ArrayDeque
import kotlin.math.abs

/** Maps only PCM accepted by AudioTrack, including partial writes and source gaps.
 * This ledger stores timing metadata, never an additional audio queue. */
internal class AudioPresentationClock {
    private data class Span(val firstFrame: Long, var endFrame: Long, val mediaNanos: Long)
    private data class Timestamp(val frame: Long, val nanos: Long)
    private val spans = ArrayDeque<Span>()
    private var timestamp: Timestamp? = null
    private var advancing = false
    var writtenFrames = 0L; private set
    var acceptedTimestamps = 0L; private set
    var rejectedTimestamps = 0L; private set
    var generation = 0L; private set

    fun resetTrack() {
        spans.clear(); writtenFrames = 0; generation++
        invalidateTimestamp()
    }

    fun invalidateTimestamp() { timestamp = null; advancing = false }

    fun recordWrite(presentationTimeUs: Long, offsetFrames: Long, frames: Int) {
        require(presentationTimeUs >= 0 && offsetFrames >= 0 && frames >= 0)
        if (frames == 0) return
        val mediaNanos = Math.addExact(Math.multiplyExact(presentationTimeUs, 1_000L), framesToNanos(offsetFrames))
        val end = Math.addExact(writtenFrames, frames.toLong())
        val previous = spans.peekLast()
        // MediaCodec PTS has microsecond precision. Coalesce only contiguous PCM,
        // preserving actual forward gaps rather than stretching adjacent samples.
        if (previous != null && abs(mediaNanos - (previous.mediaNanos + framesToNanos(writtenFrames - previous.firstFrame))) <= 1_000) {
            previous.endFrame = end
        } else {
            if (spans.size == MAX_SPANS) spans.removeFirst()
            spans.addLast(Span(writtenFrames, end, mediaNanos))
        }
        writtenFrames = end
    }

    /** AudioTimestamp exposes a wrapping 32-bit frame position. Lift it into this
     * track's accepted-write range; retired tracks never share an anchor. */
    fun observeTimestamp(rawFrame: Long, nanoTime: Long, nowNanos: Long): Boolean {
        val wrap = 1L shl 32
        var frame = (writtenFrames and -wrap) + (rawFrame and (wrap - 1))
        if (frame > writtenFrames) frame -= wrap
        if (frame < 0 || nanoTime <= 0 || abs(nowNanos - nanoTime) > MAX_SAMPLE_DISTANCE_NS) {
            rejectedTimestamps++; invalidateTimestamp(); return false
        }
        val previous = timestamp
        if (previous != null && frame == previous.frame && nanoTime == previous.nanos) return advancing
        if (previous != null && (frame <= previous.frame || nanoTime <= previous.nanos)) {
            rejectedTimestamps++; invalidateTimestamp(); return false
        }
        advancing = previous != null
        timestamp = Timestamp(frame, nanoTime)
        acceptedTimestamps++
        return advancing
    }

    fun isAdvancing(nowNanos: Long): Boolean = advancing && timestamp?.let {
        nowNanos - it.nanos in -MAX_SAMPLE_DISTANCE_NS..MAX_ANCHOR_AGE_NS
    } == true

    /** An interpolated media position from the device timestamp. Unwritten PCM,
     * unknown routes and expired anchors have no clock evidence. */
    fun mediaTimeNanos(nowNanos: Long): Long? {
        if (!isAdvancing(nowNanos)) return null
        val anchor = requireNotNull(timestamp)
        val frame = anchor.frame + (nowNanos - anchor.nanos) * SAMPLE_RATE / 1_000_000_000L
        if (frame < 0 || frame >= writtenFrames) return null
        val span = spans.firstOrNull { frame >= it.firstFrame && frame < it.endFrame } ?: return null
        return span.mediaNanos + framesToNanos(frame - span.firstFrame)
    }

    companion object {
        const val SAMPLE_RATE = 48_000L
        private const val MAX_SPANS = 64
        private const val MAX_SAMPLE_DISTANCE_NS = 1_000_000_000L
        private const val MAX_ANCHOR_AGE_NS = 12_000_000_000L
        fun framesToNanos(frames: Long): Long = Math.addExact(
            Math.multiplyExact(frames / SAMPLE_RATE, 1_000_000_000L), frames % SAMPLE_RATE * 1_000_000_000L / SAMPLE_RATE)
    }
}
