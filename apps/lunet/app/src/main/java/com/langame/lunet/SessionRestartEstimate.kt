package com.langame.lunet

/**
 * Estimate whether the device may have rebooted between a Linux session start and
 * the moment its logs were archived. Pure: wall clock plus uptime, never a persisted
 * boot id, never a definite restart verdict. A clock change can fake the result.
 */
internal object SessionRestartEstimate {
    /**
     * Clock-correction window taken from the signed #2752 public contract
     * (compare estimated boot time with the session start, 60s slack). This is
     * not a restart threshold and not a copied implementation constant.
     */
    const val CLOCK_SLACK_MS = 60_000L

    /** Archived name; matches existing [DiagnosticPackage] `SESSION_FILE` (`[a-z-]{1,32}.log`). */
    const val FILE = "restart-estimate.log"

    enum class Kind { ProbablyRestarted, DoesNotAppearToHaveRestarted, FallbackNoStartTime }

    data class Note(
        val kind: Kind,
        val estimatedBootAtMs: Long,
        val text: String,
    )

    /**
     * [nowWallMs] is `System.currentTimeMillis()` at estimate time;
     * [uptimeMs] is `SystemClock.elapsedRealtime()` at the same moment;
     * [startedAtMs] is the session's recorded wall-clock start when known.
     */
    fun note(nowWallMs: Long, uptimeMs: Long, startedAtMs: Long?): Note {
        val estimatedBootAtMs = nowWallMs - uptimeMs
        val kind = when {
            startedAtMs == null || startedAtMs <= 0L -> Kind.FallbackNoStartTime
            startedAtMs + CLOCK_SLACK_MS < estimatedBootAtMs -> Kind.ProbablyRestarted
            else -> Kind.DoesNotAppearToHaveRestarted
        }
        return Note(kind, estimatedBootAtMs, wording(kind, estimatedBootAtMs))
    }

    fun wording(kind: Kind, estimatedBootAtMs: Long): String = when (kind) {
        Kind.ProbablyRestarted ->
            "The device probably restarted after this session started.\n" +
                "Estimated boot time: $estimatedBootAtMs ms wall clock (current clock minus uptime).\n" +
                "This estimate comes from the clock and uptime, so a clock change can fake it. It is not a definite restart verdict.\n"
        Kind.DoesNotAppearToHaveRestarted ->
            "The device does not appear to have restarted after this session started.\n" +
                "Estimated boot time: $estimatedBootAtMs ms wall clock (current clock minus uptime).\n" +
                "This estimate comes from the clock and uptime, so a clock change can fake it. It is not a definite restart verdict.\n"
        Kind.FallbackNoStartTime ->
            "No session start time is available, so this restart estimate is a fallback only and is not a verdict.\n" +
                "Estimated boot time: $estimatedBootAtMs ms wall clock (current clock minus uptime).\n" +
                "This estimate comes from the clock and uptime, so a clock change can fake it.\n"
    }
}
