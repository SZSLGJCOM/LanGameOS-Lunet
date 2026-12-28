package com.langame.lunet

/** Immutable worker observations. Scheduling intent is not a display measurement. */
internal data class PlaybackTimingSnapshot(
    val sampledNanos: Long,
    val scheduledFrames: Long,
    val expiredFrames: Long,
    val latePresentedFrames: Long,
    val audioScheduledFrames: Long,
    val alignmentOutOfRangeFrames: Long,
    val timelineResets: Long,
    val sourceSkewMicros: Long?,
    val maximumHeldMicros: Long,
    val audio: AudioClockSnapshot?,
)

internal data class AudioClockSnapshot(
    val mapped: Boolean,
    val writtenFrames: Long,
    val underruns: Int,
    val acceptedTimestamps: Long,
    val rejectedTimestamps: Long,
    val trackGeneration: Long,
)
