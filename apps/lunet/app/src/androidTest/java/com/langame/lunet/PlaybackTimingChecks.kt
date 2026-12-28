package com.langame.lunet

/** Pure JVM checks also run in the ordinary Android instrumentation entry. */
internal fun verifyPlaybackTiming(): Int {
    var passed = 0
    fun scenario(checks: () -> Unit) { checks(); passed++ }
    val second = 1_000_000_000L
    fun audio(): AudioPresentationClock = AudioPresentationClock().apply {
        recordWrite(1_000_000, 0, 48_000)
        check(!observeTimestamp(0, second, second))
        check(observeTimestamp(480, second + 10_000_000, second + 10_000_000))
    }
    scenario {
        val clock = audio()
        check(clock.mediaTimeNanos(second + 20_000_000) == second + 20_000_000)
        check(clock.mediaTimeNanos(2 * second) == null) // No unwritten audio is invented.
    }
    scenario {
        val clock = AudioPresentationClock()
        clock.recordWrite(2_000_000, 0, 120)
        clock.recordWrite(2_000_000, 120, 360)
        check(clock.writtenFrames == 480L)
        clock.observeTimestamp(0, second, second)
        clock.observeTimestamp(120, second + 2_500_000, second + 2_500_000)
        check(clock.mediaTimeNanos(second + 5_000_000) == 2 * second + 5_000_000)
    }
    scenario {
        val clock = AudioPresentationClock()
        clock.recordWrite(1_000_000, 0, 480)
        clock.recordWrite(1_030_000, 0, 480)
        clock.observeTimestamp(0, second, second)
        clock.observeTimestamp(480, second + 10_000_000, second + 10_000_000)
        check(clock.mediaTimeNanos(second + 15_000_000) == second + 35_000_000)
    }
    scenario {
        val clock = audio()
        check(clock.observeTimestamp(480, second + 10_000_000, second + 100_000_000))
        check(!clock.isAdvancing(14 * second)) // Repeated device samples do not renew freshness.
        clock.invalidateTimestamp()
        check(clock.mediaTimeNanos(second + 30_000_000) == null)
    }
    scenario {
        val clock = audio()
        check(!clock.observeTimestamp(470, second + 20_000_000, second + 20_000_000))
        check(clock.mediaTimeNanos(second + 30_000_000) == null)
        clock.resetTrack()
        check(clock.writtenFrames == 0L && clock.generation == 1L)
    }
    scenario {
        val clock = AudioPresentationClock()
        check(!clock.observeTimestamp(1, second, second))
        clock.recordWrite(0, 0, 480)
        check(!clock.observeTimestamp(0, second, 3 * second))
    }
    scenario {
        val clock = AudioPresentationClock()
        // Long sessions cross AudioTimestamp's unsigned position wrap.
        repeat(3) { clock.recordWrite(it.toLong() * 40_000_000_000, 0, 1_920_000_000) }
        check(!clock.observeTimestamp(4_294_967_200L, second, second))
        check(clock.observeTimestamp(384, second + 10_000_000, second + 10_000_000))
        check(clock.mediaTimeNanos(second + 10_000_000) != null)
    }
    scenario {
        val clock = VideoPresentationClock(60_000, 1001)
        check(clock.framePeriodNanos == 16_683_333L)
        check(clock.plan(9_000_000, second, null, second).renderNanos == second)
        check(clock.plan(9_016_683, second, null, second).renderNanos == second + 16_683_000)
    }
    scenario {
        val clock = VideoPresentationClock(60, 1)
        val plan = clock.plan(1_000_000, second, second - 20_000_000, second)
        check(plan.source == PresentationClockSource.AUDIO && plan.renderNanos == second + 20_000_000)
        check(!plan.drop && plan.audioSkewMicros == 20_000L)
    }
    scenario {
        val clock = VideoPresentationClock(60, 1)
        val late = clock.plan(1_000_000, second, second + 30_000_000, second)
        check(late.drop)
        clock.record(late, second, second)
        check(clock.dropped == 1L && clock.scheduled == 0L)
        check(clock.audioScheduled == 0L)
    }
    scenario {
        val clock = VideoPresentationClock(60, 1)
        val outlier = clock.plan(1_000_000, second, 9 * second, second)
        check(outlier.source == PresentationClockSource.AUDIO_OUT_OF_RANGE && !outlier.drop)
        check(outlier.renderNanos == second)
    }
    scenario {
        val clock = VideoPresentationClock(60, 1)
        val held = clock.plan(1_000_000, second, second - 90_000_000, second + 50_000_000)
        check(held.source == PresentationClockSource.AUDIO_OUT_OF_RANGE && held.renderNanos == second + 50_000_000)
    }
    scenario {
        val clock = VideoPresentationClock(60, 1)
        clock.plan(10_000_000, second, null, second)
        val reset = clock.plan(0, second + 10_000_000, null, second + 10_000_000)
        check(reset.renderNanos == second + 10_000_000 && clock.resets == 1L)
    }
    scenario {
        val clock = VideoPresentationClock(60, 1)
        repeat(120) { index ->
            val now = second + index * 16_666_667L
            val mediaUs = now / 1_000
            val late = clock.plan(mediaUs, now, mediaUs * 1_000 + 30_000_000, now)
            val resolved = clock.resolveLate(late, false, now)
            check(!resolved.drop && resolved.renderNanos == now && resolved.latePresentation)
            clock.record(resolved, now, now)
        }
        check(clock.scheduled == 120L && clock.dropped == 0L && clock.latePresented == 120L)
    }
    scenario {
        val clock = VideoPresentationClock(60, 1)
        val late = clock.plan(1_000_000, second, second + 30_000_000, second)
        check(clock.resolveLate(late, true, second).drop)
        // An older/reordered output cannot justify discarding the current content.
        check(!clock.resolveLate(late, false, second).drop)
    }
    return passed
}

fun main() { println("Lunet playback timing: ${verifyPlaybackTiming()} scenarios passed") }
