package com.langame.lunet

import kotlin.math.ceil

/** Match A edges to the five tiles of scripts/lunet-perf/response_target.py.
 * All timestamps use System.nanoTime on this client. The end is a copy callback,
 * not a scanout timestamp. Only the main thread feeds this matcher. */
internal class StreamResponse {
    enum class Marker { DARK, BRIGHT, UNKNOWN }
    data class Report(val presses: Int, val pairs: Int, val p50Ms: Double?, val p95Ms: Double?)

    private var down = false
    private var darkFrames = 0
    private var darkAt = 0L
    private var pending: Long? = null
    private var presses = 0
    private val delays = mutableListOf<Long>()
    var result: Report? = null
        private set

    fun ready(now: Long) = !down && pending == null && darkFrames >= 2 && now - darkAt in 0..FRESH_NS

    fun button(pressed: Boolean, now: Long) {
        if (pressed == down) return
        if (pressed) {
            presses++
            // A second press with a response still outstanding makes both ambiguous.
            pending = if (ready(now)) now else null
        }
        down = pressed
        darkFrames = 0
    }

    fun observe(marker: Marker, requestNs: Long, now: Long) {
        val start = pending
        if (now < requestNs || marker == Marker.UNKNOWN) {
            pending = null
            darkFrames = 0
            return
        }
        if (start != null) {
            if (now - start !in 1..TIMEOUT_NS) {
                pending = null
            } else if (marker == Marker.BRIGHT) {
                // A copy already in flight at the press can contain an older response.
                if (requestNs >= start) delays.add(now - start)
                pending = null
            }
        }
        if (marker == Marker.DARK && !down && pending == null) {
            darkFrames = if (requestNs - darkAt in 0..FRESH_NS) darkFrames + 1 else 1
            darkAt = now
        } else darkFrames = 0
    }

    fun finish(): Report {
        result?.let { return it }
        val sorted = delays.sorted()
        fun percentile(q: Double, count: Int): Double? =
            if (sorted.size == presses && presses >= count)
                sorted[ceil(q * sorted.size).toInt() - 1] / 1_000_000.0 else null
        return Report(presses, sorted.size, percentile(0.5, 5), percentile(0.95, 20)).also { result = it }
    }

    companion object {
        private const val FRESH_NS = 150_000_000L
        private const val TIMEOUT_NS = 500_000_000L

        fun classify(tiles: IntArray): Marker {
            fun channel(i: Int, shift: Int) = tiles[i] ushr shift and 255
            fun tile(i: Int, red: Boolean, green: Boolean, blue: Boolean): Boolean {
                fun matches(shift: Int, high: Boolean) = if (high) channel(i, shift) >= 180 else channel(i, shift) <= 72
                return matches(16, red) && matches(8, green) && matches(0, blue)
            }
            if (tiles.size != 5 || !tile(0, false, true, true) || !tile(1, true, true, true) ||
                !tile(3, false, false, false) || !tile(4, true, false, true)) return Marker.UNKNOWN
            return when {
                tile(2, false, false, false) -> Marker.DARK
                tile(2, true, true, true) -> Marker.BRIGHT
                else -> Marker.UNKNOWN
            }
        }
    }
}
