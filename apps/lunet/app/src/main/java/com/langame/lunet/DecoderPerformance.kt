package com.langame.lunet

import java.util.concurrent.CancellationException

/** Ordering hints for this target on this device, never decoder admission or measured playback. */
internal enum class DecoderPerformanceLevel {
    PERFORMANCE_POINT, ESTIMATED_REALTIME, UNKNOWN, NO_TARGET_COVERAGE,
}

internal data class DecoderPerformanceProbeFailure(val stage: String, val cause: Exception)

internal data class DecoderPerformanceEvidence(
    val level: DecoderPerformanceLevel = DecoderPerformanceLevel.UNKNOWN,
    val achievableFrameRates: ClosedFloatingPointRange<Double>? = null,
    val probeFailures: List<DecoderPerformanceProbeFailure> = emptyList(),
)

/**
 * The caller has already checked the exact size/rate/profile declaration.
 * Missing or empty performance points provide no guarantee; achievable rates can still help.
 * A point that does not cover the target is also not proof that decoding will fail.
 */
internal fun inspectDecoderPerformance(
    targetFps: Double,
    performancePoints: () -> List<Boolean>?,
    achievableFrameRates: () -> ClosedFloatingPointRange<Double>?,
): DecoderPerformanceEvidence {
    require(targetFps.isFinite() && targetFps > 0.0)
    val failures = mutableListOf<DecoderPerformanceProbeFailure>()
    fun <T> probe(stage: String, read: () -> T?): T? = try {
        read()
    } catch (failure: Exception) {
        if (failure is CancellationException) throw failure
        failures += DecoderPerformanceProbeFailure(stage, failure)
        null
    }
    val points = probe("performancePoints", performancePoints)
    if (points?.any { it } == true) {
        return DecoderPerformanceEvidence(DecoderPerformanceLevel.PERFORMANCE_POINT)
    }
    val rates = probe("achievableFrameRates") {
        achievableFrameRates()?.also { range ->
            require(range.start.isFinite() && range.endInclusive.isFinite() &&
                range.start > 0.0 && range.endInclusive >= range.start) {
                "Decoder published an invalid achievable frame-rate range"
            }
        }
    }
    val level = when {
        rates != null && rates.endInclusive >= targetFps -> DecoderPerformanceLevel.ESTIMATED_REALTIME
        rates != null || !points.isNullOrEmpty() -> DecoderPerformanceLevel.NO_TARGET_COVERAGE
        else -> DecoderPerformanceLevel.UNKNOWN
    }
    return DecoderPerformanceEvidence(level, rates, failures.toList())
}
