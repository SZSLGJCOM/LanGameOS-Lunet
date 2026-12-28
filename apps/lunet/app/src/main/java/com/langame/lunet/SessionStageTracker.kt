package com.langame.lunet

import java.io.File

/**
 * Bounded, pure-JVM timeline recorder for Linux/Wine/Steam session milestones, memory pressure,
 * and thermal transitions.
 *
 * Writes compact JSONL lines (`session-events.jsonl`) so post-mortem crash reports and automated
 * diagnostics pinpoint the exact stage, elapsed launch duration, and available RAM before failure.
 */
internal data class StageEvent(
    val elapsedMs: Long,
    val stage: String,
    val detail: String = "",
    val memAvailMb: Long? = null,
    val thermalTier: String? = null,
    val fps: Int? = null,
)

internal class SessionStageTracker(
    private val maxEvents: Int = DEFAULT_MAX_EVENTS,
    private val startMs: Long = 0L,
) {
    private val events = ArrayList<StageEvent>(32)

    @Synchronized
    fun record(
        stage: String,
        nowMs: Long,
        detail: String = "",
        memAvailMb: Long? = null,
        thermalTier: String? = null,
        fps: Int? = null,
    ): StageEvent {
        val elapsed = (nowMs - startMs).coerceAtLeast(0L)
        val ev = StageEvent(
            elapsedMs = elapsed,
            stage = stage.trim().ifEmpty { "unknown" },
            detail = detail.trim().take(MAX_DETAIL_LEN),
            memAvailMb = memAvailMb,
            thermalTier = thermalTier?.trim()?.takeIf { it.isNotEmpty() },
            fps = fps,
        )
        if (events.size >= maxEvents) {
            if (events.size > 1) events.removeAt(1) else events.removeAt(0)
        }
        events.add(ev)
        return ev
    }

    @Synchronized
    fun snapshot(): List<StageEvent> = events.toList()

    @Synchronized
    fun lowestMemAvailMb(): Long? = events.mapNotNull { it.memAvailMb }.minOrNull()

    @Synchronized
    fun lastStage(): String? = events.lastOrNull()?.stage

    @Synchronized
    fun toJsonl(): String = buildString {
        for (ev in events) {
            append('{')
            append("\"elapsed_ms\":").append(ev.elapsedMs)
            append(",\"stage\":\"").append(escapeJson(ev.stage)).append('"')
            if (ev.detail.isNotEmpty()) {
                append(",\"detail\":\"").append(escapeJson(ev.detail)).append('"')
            }
            if (ev.memAvailMb != null) {
                append(",\"mem_avail_mb\":").append(ev.memAvailMb)
            }
            if (ev.thermalTier != null) {
                append(",\"thermal_tier\":\"").append(escapeJson(ev.thermalTier)).append('"')
            }
            if (ev.fps != null) {
                append(",\"fps\":").append(ev.fps)
            }
            append("}\n")
        }
    }

    @Synchronized
    fun formatSummary(maxShown: Int = 8): String {
        if (events.isEmpty()) return uiText(R.string.session_empty_trace)
        val shown = if (events.size > maxShown) events.takeLast(maxShown) else events
        val minMem = lowestMemAvailMb()
        val totalMs = events.last().elapsedMs
        val trail = shown.joinToString(" -> ") { ev ->
            val memPart = ev.memAvailMb?.let { " ${it}MB" } ?: ""
            val fpsPart = ev.fps?.let { " ${it}fps" } ?: ""
            "${ev.stage}@${ev.elapsedMs}ms$memPart$fpsPart"
        }
        val memSummary = minMem?.let { uiText(R.string.session_memory, it) } ?: ""
        return uiText(R.string.session_trace, events.last().stage, totalMs, memSummary, trail)
    }

    fun writeToFile(file: File) = file.replaceAtomically { it.writeText(toJsonl()) }

    companion object {
        const val DEFAULT_MAX_EVENTS = 128
        private const val MAX_DETAIL_LEN = 160
        private val counters = setOf("MemAvailable", "Shmem", "Unevictable", "SwapFree")

        fun memoryCounters(lines: Sequence<String>): String =
            lines.filter { it.substringBefore(':') in counters }
                .joinToString(" | ") { it.substringBefore(':') + ": " + it.substringAfter(':').trim() }

        private fun escapeJson(s: String): String = buildString(s.length) {
            for (ch in s) {
                when (ch) {
                    '\\' -> append("\\\\")
                    '"' -> append("\\\"")
                    '\n' -> append("\\n")
                    '\r' -> append("\\r")
                    '\t' -> append("\\t")
                    else -> if (ch.code < 0x20) append(' ') else append(ch)
                }
            }
        }
    }
}
