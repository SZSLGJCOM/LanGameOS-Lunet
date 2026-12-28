package com.langame.lunet

import android.content.Context
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.locks.LockSupport

/** Only the audio thread calls these operations, including preparation and shutdown. */
internal interface PlaybackAudioOutput : AutoCloseable {
    fun prepare()
    fun pump(handle: Long, active: () -> Boolean)
    fun suspendForTransport()
    fun resumeAfterTransport()
}

internal data class PlaybackAudioCounters(
    val submitted: Long = 0, val decoded: Long = 0, val played: Long = 0, val nonSilent: Long = 0,
    val gaps: Int = 0, val recoveries: Int = 0,
)

internal class PlaybackAudioState {
    private val timeline = AudioPresentationClock()
    val routeChanged = AtomicBoolean()
    @Volatile var counters = PlaybackAudioCounters()
    var underruns = 0 // Protected by ledger.

    // No JNI, codec, AudioTrack or blocking calls while accessing the PCM timeline.
    inline fun <T> ledger(action: AudioPresentationClock.() -> T): T =
        synchronized(timeline) { timeline.action() }
}

/** A single session, a single output owner and one replaceable transport state.
 * The video loop never waits for a pump, a device timestamp or a transport restart. */
internal class PlaybackAudioWorker(
    private val create: (PlaybackAudioState) -> PlaybackAudioOutput,
    private val currentSession: (Long) -> Boolean,
) : AutoCloseable {
    constructor(context: Context, currentSession: (Long) -> Boolean) :
        this({ state -> NearbyAudioRenderer(context, state) }, currentSession)

    private val state = PlaybackAudioState()
    private val prepared = CountDownLatch(1)
    private val thread = Thread(::run, "lunet-audio")
    @Volatile private var handle = 0L
    @Volatile private var closed = false
    @Volatile private var failure: Exception? = null
    @Volatile private var releaseFailure: Exception? = null

    // Identity retains a restart even if suspend and resume both arrive during one pump.
    private class Transport(val suspended: Boolean)
    @Volatile private var requested = Transport(false)
    @Volatile private var applied = requested

    fun prepare() {
        thread.start()
        val deadline = System.nanoTime() + TimeUnit.SECONDS.toNanos(5)
        while (!prepared.await(25, TimeUnit.MILLISECONDS)) {
            // Before connect, handle zero still belongs to the uncancelled player.
            check(currentSession(0)) { uiText(R.string.video_audio_cancelled) }
            check(System.nanoTime() < deadline) { uiText(R.string.video_audio_timeout) }
        }
        checkFailure()
    }

    fun start(id: Long) {
        require(id != 0L && handle == 0L)
        handle = id
        LockSupport.unpark(thread)
    }

    fun suspendForTransport() = setSuspended(true)
    fun resumeAfterTransport() = setSuspended(false)

    private fun setSuspended(suspended: Boolean) {
        if (requested.suspended == suspended) return
        requested = Transport(suspended)
        LockSupport.unpark(thread)
    }

    private fun active(): Boolean {
        val mode = requested
        return !closed && !mode.suspended && mode === applied && handle != 0L && currentSession(handle)
    }

    private fun run() {
        var output: PlaybackAudioOutput? = null
        try {
            output = create(state)
            output.prepare()
            prepared.countDown()
            val canPump = ::active
            while (!closed) {
                val id = handle
                if (id == 0L) { LockSupport.park(); continue }
                if (!currentSession(id)) break
                val mode = requested
                if (mode !== applied) {
                    if (!applied.suspended) {
                        output.suspendForTransport()
                        // Re-read the request after device teardown, which may itself block.
                        applied = Transport(true)
                        continue
                    }
                    if (!mode.suspended) output.resumeAfterTransport()
                    applied = mode
                    continue
                }
                if (mode.suspended) { LockSupport.park(); continue }
                output.pump(id, canPump)
                // Each bounded turn can drain multiple packets, even at 2.5 ms per packet.
                LockSupport.parkNanos(2_000_000L)
            }
        } catch (problem: Exception) {
            failure = problem
        } finally {
            closed = true
            prepared.countDown()
            try { output?.close() } catch (problem: Exception) { releaseFailure = problem }
        }
    }

    fun checkFailure() { failure?.let { throw it } }

    fun presentationTimeNanos(nowNanos: Long): Long? = state.ledger {
        if (active() && !state.routeChanged.get()) mediaTimeNanos(nowNanos) else null
    }

    fun clockSnapshot(nowNanos: Long): AudioClockSnapshot = state.ledger {
        val mapped = active() && !state.routeChanged.get() && mediaTimeNanos(nowNanos) != null
        AudioClockSnapshot(mapped, writtenFrames, state.underruns, acceptedTimestamps, rejectedTimestamps, generation)
    }

    fun clockDetails(nowNanos: Long) = clockSnapshot(nowNanos).run {
        val clock = uiText(if (mapped) R.string.video_available else R.string.video_unavailable)
        uiText(R.string.video_audio_clock, clock, writtenFrames, underruns, acceptedTimestamps, rejectedTimestamps)
    }

    fun playbackCounters() = state.counters.run { longArrayOf(decoded, played, nonSilent) }
    fun playedFrames() = state.counters.played
    fun details() = state.counters.run {
        uiText(R.string.video_audio_details, submitted, decoded, played, gaps, recoveries, nonSilent)
    }

    override fun close() {
        closed = true
        LockSupport.unpark(thread)
        thread.join(500)
        check(!thread.isAlive) { uiText(R.string.video_audio_shutdown_timeout) }
        releaseFailure?.let { throw it }
    }
}
