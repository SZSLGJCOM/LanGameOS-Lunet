package com.langame.lunet

import android.app.Instrumentation
import android.os.Bundle
import android.os.Debug
import android.os.PowerManager
import org.json.JSONObject

/** Surface callbacks prove continuing presentation, not delivered or displayed frame rate. */
internal fun observePlaybackSoak(
    instrumentation: Instrumentation,
    admission: PlaybackAdmissionEvidence,
    seconds: Int,
    audioRequired: Boolean,
    timingSnapshot: () -> PlaybackTimingSnapshot?,
    checkUi: () -> Unit,
) {
    require(seconds in 0..1_800)
    if (seconds == 0) return
    val power = requireNotNull(instrumentation.targetContext.getSystemService(PowerManager::class.java))
    val memory = Debug.MemoryInfo()
    val started = System.nanoTime()
    val deadline = started + seconds * 1_000_000_000L
    var previous = NativeBridge.nearbySnapshot()
    check(previous.size == 6) { "Unexpected Nearby telemetry shape: ${previous.size}" }
    admission.verifyActive(previous)
    var lastVideoProgress = started
    var lastAudioProgress = started
    var nextSample = started
    while (true) {
        val now = System.nanoTime()
        if (now < nextSample) {
            Thread.sleep(minOf((nextSample - now) / 1_000_000 + 1, 250))
            continue
        }
        checkUi()
        val snapshot = NativeBridge.nearbySnapshot()
        check(snapshot.size == 6) { "Unexpected Nearby telemetry shape: ${snapshot.size}" }
        admission.verifyActive(snapshot)
        for (index in listOf(1, 3, 4, 5)) check(snapshot[index] >= previous[index]) {
            "Playback counters reset during continuous observation: index=$index"
        }
        if (snapshot[1] > previous[1]) lastVideoProgress = now
        if (snapshot[4] > previous[4]) lastAudioProgress = now
        val noVideoProgressMs = (now - lastVideoProgress) / 1_000_000
        val noAudioProgressMs = (now - lastAudioProgress) / 1_000_000
        Debug.getMemoryInfo(memory)
        val sample = JSONObject().apply {
            put("event", "lunetPlaybackSample")
            put("wallTimeMillis", System.currentTimeMillis())
            put("elapsedMillis", (now - started) / 1_000_000)
            put("activeSessions", snapshot[0]); put("renderedCallbacks", snapshot[1]); put("admission", snapshot[2])
            put("decodedAudioFrames", snapshot[3]); put("playedAudioFrames", snapshot[4]); put("nonzeroAudioSamples", snapshot[5])
            put("noVideoProgressMillis", noVideoProgressMs); put("noAudioProgressMillis", noAudioProgressMs)
            put("appPssKiB", memory.totalPss); put("thermalStatus", power.currentThermalStatus)
            timingSnapshot()?.let { timing ->
                put("timingSampleAgeMillis", (now - timing.sampledNanos).coerceAtLeast(0) / 1_000_000)
                put("scheduledFrames", timing.scheduledFrames); put("expiredFrames", timing.expiredFrames)
                put("latePresentedFrames", timing.latePresentedFrames)
                put("audioScheduledFrames", timing.audioScheduledFrames)
                put("alignmentOutOfRangeFrames", timing.alignmentOutOfRangeFrames)
                put("timelineResets", timing.timelineResets); put("maximumHeldMicros", timing.maximumHeldMicros)
                put("sourceSkewMicros", timing.sourceSkewMicros ?: JSONObject.NULL)
                timing.audio?.let { audio ->
                    put("audioClockMapped", audio.mapped); put("audioWrittenFrames", audio.writtenFrames)
                    put("audioUnderruns", audio.underruns); put("audioTrackGeneration", audio.trackGeneration)
                    put("audioTimestampSamples", audio.acceptedTimestamps); put("audioTimestampRejected", audio.rejectedTimestamps)
                }
            }
        }
        instrumentation.sendStatus(1, Bundle().apply { putString("stream", "$sample\n") })
        check(noVideoProgressMs <= 15_000) { "No Surface callback progress for ${noVideoProgressMs}ms; display continuity is unmeasured" }
        if (audioRequired) check(noAudioProgressMs <= 15_000) { "No AudioTrack progress for ${noAudioProgressMs}ms" }
        previous = snapshot
        if (now >= deadline) break
        nextSample = minOf(nextSample + 1_000_000_000L, deadline)
        if (nextSample < System.nanoTime()) nextSample = minOf(System.nanoTime() + 1_000_000_000L, deadline)
    }
}
