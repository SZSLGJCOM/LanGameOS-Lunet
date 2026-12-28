package com.langame.lunet

import java.util.concurrent.CancellationException

/** Metadata fixtures test selection policy, not device throughput or presentation. */
internal fun verifyDecoderPerformance(): Int {
    val covered = inspectDecoderPerformance(60.0, { listOf(false, true) }, {
        error("Covered performance point should not need a weaker estimate")
    })
    check(covered.level == DecoderPerformanceLevel.PERFORMANCE_POINT)
    for (points in listOf(null, emptyList(), listOf(false))) {
        val estimated = inspectDecoderPerformance(60_000.0 / 1001, { points }, { 30.0..59.95 })
        check(estimated.level == DecoderPerformanceLevel.ESTIMATED_REALTIME)
        check(estimated.achievableFrameRates == 30.0..59.95)
        val below = inspectDecoderPerformance(60.0, { points }, { 20.0..30.0 })
        check(below.level == DecoderPerformanceLevel.NO_TARGET_COVERAGE)
        val noEstimate = inspectDecoderPerformance(60.0, { points }, { null })
        check(noEstimate.level == if (points.isNullOrEmpty()) DecoderPerformanceLevel.UNKNOWN
            else DecoderPerformanceLevel.NO_TARGET_COVERAGE)
    }
    val pointFailure = IllegalStateException("vendor point probe failed")
    val estimatedAfterFailure = inspectDecoderPerformance(60.0, { throw pointFailure }, { 30.0..90.0 })
    check(estimatedAfterFailure.level == DecoderPerformanceLevel.ESTIMATED_REALTIME)
    check(estimatedAfterFailure.probeFailures.single().cause === pointFailure)
    val rateFailure = IllegalArgumentException("vendor rate probe failed")
    val unknown = inspectDecoderPerformance(60.0, { throw pointFailure }, { throw rateFailure })
    check(unknown.level == DecoderPerformanceLevel.UNKNOWN)
    check(unknown.probeFailures.map { it.stage } == listOf("performancePoints", "achievableFrameRates"))
    check(unknown.probeFailures.last().cause === rateFailure)
    for (range in listOf(Double.NaN..60.0, 30.0..Double.POSITIVE_INFINITY, 90.0..30.0, 0.0..60.0)) {
        val invalid = inspectDecoderPerformance(60.0, { null }, { range })
        check(invalid.level == DecoderPerformanceLevel.UNKNOWN && invalid.achievableFrameRates == null)
        check(invalid.probeFailures.single().stage == "achievableFrameRates")
    }
    for (stage in listOf("points", "rates")) {
        val cancelled = CancellationException("cancelled-$stage")
        val failure = runCatching {
            inspectDecoderPerformance(60.0,
                { if (stage == "points") throw cancelled else null }, { throw cancelled })
        }.exceptionOrNull()
        check(failure === cancelled) { "Cancellation was converted into unknown performance" }
    }
    verifyPerformanceCandidateOrder()
    verifyPerformanceFallbackKeepsAdmittedCandidates()
    return 21
}

private fun performanceCandidate(name: String, level: DecoderPerformanceLevel,
    kind: SurfaceDecoderKind = SurfaceDecoderKind.HARDWARE, lowLatency: Boolean = false,
    canonicalName: String = name) = DecoderCandidate(name, canonicalName, kind, lowLatency,
        DecoderPerformanceEvidence(level))

private fun verifyPerformanceCandidateOrder() {
    val created = mutableListOf<String>()
    val result = prepareDecoderCandidates(listOf(
        performanceCandidate("software", DecoderPerformanceLevel.PERFORMANCE_POINT, SurfaceDecoderKind.SOFTWARE),
        performanceCandidate("uncovered-low-latency", DecoderPerformanceLevel.NO_TARGET_COVERAGE, lowLatency = true),
        performanceCandidate("unknown", DecoderPerformanceLevel.UNKNOWN),
        performanceCandidate("estimated", DecoderPerformanceLevel.ESTIMATED_REALTIME, lowLatency = true),
        performanceCandidate("ordinary-alias", DecoderPerformanceLevel.UNKNOWN, canonicalName = "driver"),
        performanceCandidate("covered-alias", DecoderPerformanceLevel.PERFORMANCE_POINT, canonicalName = "driver"),
        performanceCandidate("covered-low-latency", DecoderPerformanceLevel.PERFORMANCE_POINT, lowLatency = true),
        performanceCandidate("covered-low-latency-later", DecoderPerformanceLevel.PERFORMANCE_POINT, lowLatency = true),
    ), cancelled = { false }, create = { created += it.name; it.name }, configure = { _, _, _ -> },
        start = { if (it != "software") error("fixture driver failed") }, release = {})
    check(created == listOf("covered-low-latency", "covered-low-latency-later", "covered-alias",
        "estimated", "unknown", "uncovered-low-latency", "software")) {
        "Performance, hardware, low-latency, alias or manufacturer order changed: $created"
    }
    check(result.candidate.kind == SurfaceDecoderKind.SOFTWARE)
}

private fun verifyPerformanceFallbackKeepsAdmittedCandidates() {
    for (fallback in listOf(DecoderPerformanceLevel.UNKNOWN, DecoderPerformanceLevel.NO_TARGET_COVERAGE)) {
        val events = mutableListOf<String>()
        val result = prepareDecoderCandidates(listOf(
            performanceCandidate("fallback", fallback),
            performanceCandidate("preferred", DecoderPerformanceLevel.PERFORMANCE_POINT),
        ), cancelled = { false }, create = { events += "create:${it.name}"; it.name },
            configure = { _, candidate, _ -> if (candidate.name == "preferred") error("fixture unavailable") },
            start = { events += "start:$it" }, release = { events += "release:$it" })
        check(result.candidate.name == "fallback") { "Metadata denied a declared supported decoder" }
        check(events == listOf("create:preferred", "release:preferred", "create:fallback", "start:fallback"))
    }
}
