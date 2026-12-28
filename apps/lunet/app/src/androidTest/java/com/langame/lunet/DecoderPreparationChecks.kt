package com.langame.lunet

import java.util.concurrent.CancellationException
import android.media.MediaFormat

/** Fake owners exercise preparation policy only; they provide no codec or hardware evidence. */
internal fun verifyDecoderPreparation(): Int {
    verifyCandidateRecovery()
    verifyHardwareOrderAndAliases()
    verifyLowLatencyHardwareOrder()
    verifyStateFaultSkipsLadder()
    verifyLowLatencyRungsByFamily()
    verifyLowLatencyRungProgression()
    verifyLowLatencyRungMemory()
    verifyLowLatencyRungExperienceRecord()
    verifyExhaustedLadderKeepsCandidateClassification()
    verifyDecoderFormatRequests()
    verifyReleaseFailureStopsPreparation()
    for (stage in listOf("before", "create", "configure", "start")) verifyPreparationCancellation(stage)
    verifyAllCandidateCauses()
    verifySessionFailureExcludesCanonicalAliases()
    verifyFailureScopeAndEvidencePreference()
    return 18
}

private fun verifyFailureScopeAndEvidencePreference() {
    val failures = SessionDecoderFailures()
    val first = fakeCandidate("first")
    failures.reject(first, "4K target failed", "4K")
    val created = mutableListOf<String>()
    val result = prepareDecoderCandidates(listOf(first, fakeCandidate("second")), cancelled = { false },
        create = { created += it.name; FakeDecoder(it.name) }, configure = { _, _, _ -> }, start = {}, release = {},
        failures = failures, failureScope = "1080p", experiencePenalty = { if (it.name == "first") 2 else 0 })
    check(result.candidate.name == "second" && created == listOf("second"))
    val retry = prepareDecoderCandidates(listOf(first, fakeCandidate("second")), cancelled = { false },
        create = { FakeDecoder(it.name) }, configure = { _, _, _ -> }, start = {}, release = {},
        failures = failures, failureScope = "1080p", preferredCanonicalName = "first",
        experiencePenalty = { if (it.name == "first") 2 else 0 })
    check(retry.candidate.name == "first") { "Recoverable same-candidate restart was silently replaced or inherited another target's failure" }
}

private fun verifySessionFailureExcludesCanonicalAliases() {
    val failures=SessionDecoderFailures()
    val rejected=fakeCandidate("hardware", canonicalName="driver")
    failures.reject(rejected,"runtime driver failure")
    val created=mutableListOf<String>()
    val result=prepareDecoderCandidates(listOf(fakeCandidate("alias",canonicalName="driver"),fakeCandidate("replacement")),
        cancelled={ false },create={ created += it.name; FakeDecoder(it.name) },configure={ _,_,_ -> },
        start={},release={},failures=failures)
    check(created==listOf("replacement"))
    check(result.rejected.single().reason=="runtime driver failure")
    check(SessionDecoderFailures().reason(rejected)==null) { "Failure exclusion leaked across sessions" }
}

private data class FakeDecoder(val name: String)

private fun fakeCandidate(name: String, kind: SurfaceDecoderKind = SurfaceDecoderKind.HARDWARE,
    canonicalName: String = name, lowLatency: Boolean = false) = DecoderCandidate(name, canonicalName, kind, lowLatency)

private fun verifyLowLatencyHardwareOrder() {
    val created = mutableListOf<String>()
    val result = prepareDecoderCandidates(listOf(
        fakeCandidate("ordinary"),
        fakeCandidate("software-low-latency", SurfaceDecoderKind.SOFTWARE, lowLatency = true),
        fakeCandidate("ordinary-alias", canonicalName = "same-codec"),
        fakeCandidate("hardware-low-latency", canonicalName = "same-codec", lowLatency = true),
    ), cancelled = { false },
        create = { created += it.name; FakeDecoder(it.name) }, configure = { _, _, _ -> },
        start = {}, release = {},
    )
    check(created == listOf("hardware-low-latency")) {
        "A lower-priority alias or software implementation hid the low-latency hardware decoder: $created"
    }
    check(result.candidate.lowLatency && result.candidate.kind == SurfaceDecoderKind.HARDWARE)
    check(result.rung == LowLatencyRung.STANDARD && result.rejected.isEmpty())
}

/** A codec state fault is not a rejected option: the candidate fails on its first rung
 * and the ordinary hardware decoder takes ownership without any ladder retry. */
private fun verifyStateFaultSkipsLadder() {
    val events = mutableListOf<String>()
    val result = prepareDecoderCandidates(listOf(
        fakeCandidate("ordinary"),
        fakeCandidate("low-latency-alias", canonicalName = "same-codec", lowLatency = true),
        fakeCandidate("low-latency", canonicalName = "same-codec", lowLatency = true),
        fakeCandidate("software", SurfaceDecoderKind.SOFTWARE, lowLatency = true),
    ), cancelled = { false },
        create = { events += "create:${it.name}"; FakeDecoder(it.name) },
        configure = { _, candidate, rung -> if (candidate.lowLatency) error("codec state fault at ${rung.name}") },
        start = { events += "start:${it.name}" },
        release = { events += "release:${it.name}" },
    )
    check(events == listOf("create:low-latency-alias", "release:low-latency-alias", "create:ordinary", "start:ordinary")) {
        "State fault bypassed release, walked the option ladder, retried an alias, or selected software before ordinary hardware: $events"
    }
    check(!result.candidate.lowLatency && result.rejected.single().reason == "codec state fault at STANDARD")
    check(result.rejected.single().stage == "配置" && result.rung == LowLatencyRung.OPERATING_RATE)
}

private fun verifyLowLatencyRungsByFamily() {
    val mediatek = fakeCandidate("OMX.MTK.VIDEO.DECODER.HEVC", canonicalName = "c2.mtk.hevc.decoder")
    check(mediatek.lowLatencyRungs() == listOf(LowLatencyRung.VENDOR, LowLatencyRung.OPERATING_RATE, LowLatencyRung.NONE)) {
        "A decoder without FEATURE_LowLatency must start at its vendor key: ${mediatek.lowLatencyRungs()}"
    }
    check(vendorLowLatencyKey("c2.mtk.hevc.decoder") == "vdec-lowlatency" && vendorLowLatencyKey("OMX.MTK.VIDEO.DECODER.AVC") == "vdec-lowlatency")
    check(vendorLowLatencyKey("c2.qti.hevc.decoder") == "vendor.qti-ext-dec-low-latency.enable")
    check(vendorLowLatencyKey("OMX.qcom.video.decoder.avc") == "vendor.qti-ext-dec-low-latency.enable")
    for (other in listOf("c2.exynos.hevc.decoder", "c2.android.hevc.decoder", "OMX.google.h264.decoder", "c2.goldfish.h264.decoder", "mtk.without.prefix")) {
        check(vendorLowLatencyKey(other) == null) { "Vendor key leaked to $other" }
    }
    val qualcomm = fakeCandidate("c2.qti.avc.decoder", lowLatency = true)
    check(qualcomm.lowLatencyRungs() == LowLatencyRung.entries)
    check(fakeCandidate("c2.exynos.hevc.decoder", lowLatency = true).lowLatencyRungs() ==
        listOf(LowLatencyRung.STANDARD, LowLatencyRung.OPERATING_RATE, LowLatencyRung.NONE))
    // Software and emulator decoders never take the maximum operating rate; they cannot reject it.
    check(fakeCandidate("c2.android.avc.decoder", SurfaceDecoderKind.SOFTWARE).lowLatencyRungs() == listOf(LowLatencyRung.NONE))
    check(fakeCandidate("c2.android.hevc.decoder", SurfaceDecoderKind.SOFTWARE, lowLatency = true).lowLatencyRungs() ==
        listOf(LowLatencyRung.STANDARD, LowLatencyRung.NONE))
    check(fakeCandidate("c2.goldfish.h264.decoder", SurfaceDecoderKind.EMULATOR, lowLatency = true).lowLatencyRungs() ==
        listOf(LowLatencyRung.STANDARD, LowLatencyRung.NONE))
    check(fakeCandidate("c2.mtk.avc.decoder", SurfaceDecoderKind.SOFTWARE).lowLatencyRungs() ==
        listOf(LowLatencyRung.VENDOR, LowLatencyRung.NONE))
    // The vendor family follows the canonical implementation, not the alias the list exposes.
    check(fakeCandidate("OMX.qcom.video.decoder.hevc", canonicalName = "c2.android.hevc.decoder").lowLatencyRungs() ==
        listOf(LowLatencyRung.OPERATING_RATE, LowLatencyRung.NONE))
    check(fakeCandidate("c2.android.avc.decoder", SurfaceDecoderKind.SOFTWARE).nextLowLatencyRung(LowLatencyRung.OPERATING_RATE) == null)
    check(mediatek.nextLowLatencyRung(LowLatencyRung.VENDOR) == LowLatencyRung.OPERATING_RATE)
    check(mediatek.nextLowLatencyRung(LowLatencyRung.OPERATING_RATE) == LowLatencyRung.NONE)
    check(mediatek.nextLowLatencyRung(LowLatencyRung.NONE) == null && mediatek.nextLowLatencyRung(LowLatencyRung.STANDARD) == null) {
        "The ladder must end at the plain request and never resume from an inapplicable rung"
    }
    val target = VideoTarget("video/hevc", 1920, 1080, 60, 1)
    check(lowLatencyRequest(mediatek, target, LowLatencyRung.VENDOR) == mapOf("vdec-lowlatency" to 1, "operating-rate" to 60f))
    check(lowLatencyRequest(qualcomm, target, LowLatencyRung.STANDARD) == mapOf("low-latency" to 1, "operating-rate" to 60f))
    check(lowLatencyRequest(qualcomm, target, LowLatencyRung.VENDOR) == mapOf("vendor.qti-ext-dec-low-latency.enable" to 1, "operating-rate" to 60f))
    check(lowLatencyRequest(mediatek, target, LowLatencyRung.OPERATING_RATE) == mapOf<String, Number>("operating-rate" to 32767f))
    check(lowLatencyRequest(mediatek, target, LowLatencyRung.NONE) == mapOf<String, Number>("operating-rate" to 60f))
    check(runCatching { lowLatencyRequest(fakeCandidate("c2.exynos.hevc.decoder"), target, LowLatencyRung.VENDOR) }
        .exceptionOrNull() is IllegalArgumentException) { "A vendor rung was built for a decoder without a vendor key" }
    check(lowLatencyRequestDetails(mediatek, target, LowLatencyRung.VENDOR) ==
        "低延迟模式：第 1 级（厂商参数）· 已提交参数 vdec-lowlatency=1 · operating-rate=60")
    check(lowLatencyRequestDetails(mediatek, VideoTarget("video/hevc", 1920, 1080, 60000, 1001), LowLatencyRung.OPERATING_RATE) ==
        "低延迟模式：第 2 级（最高运行速率）· 已提交参数 operating-rate=32767")
    check(lowLatencyRequestDetails(qualcomm, VideoTarget("video/avc", 1920, 1080, 60000, 1001), LowLatencyRung.STANDARD) ==
        "低延迟模式：第 0 级（标准 low-latency）· 已提交参数 low-latency=1 · operating-rate=59.94")
    check(lowLatencyRequestDetails(mediatek, target, LowLatencyRung.NONE) ==
        "低延迟模式：第 3 级（无低延迟参数）· 已提交参数 operating-rate=60")
}

/** Each rejected rung releases its codec, records only that rung, and re-creates the same
 * candidate; the candidate never enters session exclusion while rungs remain. */
private fun verifyLowLatencyRungProgression() {
    val events = mutableListOf<String>()
    val rungFailures = mutableListOf<Pair<String, LowLatencyRung>>()
    val candidateFailures = mutableListOf<String>()
    val failures = SessionDecoderFailures()
    val mediatek = fakeCandidate("c2.mtk.hevc.decoder", lowLatency = true)
    val result = prepareDecoderCandidates(listOf(fakeCandidate("fallback"), mediatek), cancelled = { false },
        create = { events += "create:${it.name}"; FakeDecoder(it.name) },
        configure = { _, candidate, rung ->
            events += "configure:${candidate.name}:${rung.name}"
            if (rung == LowLatencyRung.STANDARD || rung == LowLatencyRung.VENDOR) throw IllegalArgumentException("${rung.name} rejected")
        },
        start = { events += "start:${it.name}" }, release = { events += "release:${it.name}" },
        failures = failures, failureScope = "1080p",
        observeFailure = { candidate, _ -> candidateFailures += candidate.name },
        observeRungFailure = { candidate, rung, failure ->
            check(failure.message == "${rung.name} rejected"); rungFailures += candidate.name to rung
        })
    check(events == listOf(
        "create:c2.mtk.hevc.decoder", "configure:c2.mtk.hevc.decoder:STANDARD", "release:c2.mtk.hevc.decoder",
        "create:c2.mtk.hevc.decoder", "configure:c2.mtk.hevc.decoder:VENDOR", "release:c2.mtk.hevc.decoder",
        "create:c2.mtk.hevc.decoder", "configure:c2.mtk.hevc.decoder:OPERATING_RATE", "start:c2.mtk.hevc.decoder",
    )) { "A rejected rung did not release, re-create the same candidate and apply exactly the next rung: $events" }
    check(result.candidate === mediatek && result.rung == LowLatencyRung.OPERATING_RATE)
    check(rungFailures == listOf("c2.mtk.hevc.decoder" to LowLatencyRung.STANDARD, "c2.mtk.hevc.decoder" to LowLatencyRung.VENDOR))
    check(candidateFailures.isEmpty() && failures.reason(mediatek, "1080p") == null) { "A rejected rung excluded the candidate" }
    check(result.rejected.map { it.stage } == listOf("配置 · 标准 low-latency", "配置 · 厂商参数"))
    check(result.rejected.all { it.name == "c2.mtk.hevc.decoder" && it.cause is IllegalArgumentException })
    check(result.rejectionDetails().contains("c2.mtk.hevc.decoder · 配置 · 厂商参数：VENDOR rejected"))
    // A start rejection walks the ladder the same way; creation failures never do.
    val startEvents = mutableListOf<String>()
    val startResult = prepareDecoderCandidates(listOf(mediatek), cancelled = { false },
        create = { FakeDecoder(it.name) }, configure = { _, _, rung -> startEvents += "configure:${rung.name}" },
        start = { if (startEvents.size == 1) throw IllegalArgumentException("start rejected") }, release = {})
    check(startEvents == listOf("configure:STANDARD", "configure:VENDOR") && startResult.rung == LowLatencyRung.VENDOR)
    check(startResult.rejected.single().stage == "启动 · 标准 low-latency")
    val createFailure = expectedFailure {
        prepareDecoderCandidates(listOf(mediatek), cancelled = { false },
            create = { throw IllegalArgumentException("create rejected") }, configure = { _, _, _ -> },
            start = {}, release = {}, observeRungFailure = { _, _, _ -> error("Creation failure was attributed to a rung") })
    }
    check(createFailure.message?.contains("c2.mtk.hevc.decoder · 创建：create rejected") == true)
}

/** A remembered rejection moves the start of the ladder; the session and later sessions
 * share the same record, and nothing about the start changes candidate ordering. */
private fun verifyLowLatencyRungMemory() {
    val mediatek = fakeCandidate("c2.mtk.hevc.decoder", lowLatency = true)
    val configured = mutableListOf<LowLatencyRung>()
    val result = prepareDecoderCandidates(listOf(mediatek, fakeCandidate("other")), cancelled = { false },
        create = { FakeDecoder(it.name) }, configure = { _, _, rung -> configured += rung }, start = {}, release = {},
        startingRung = { if (it === mediatek) LowLatencyRung.OPERATING_RATE else error("Only the prepared candidate consults its rung memory") })
    check(configured == listOf(LowLatencyRung.OPERATING_RATE) && result.candidate === mediatek && result.rung == LowLatencyRung.OPERATING_RATE) {
        "Remembered rung rejections were ignored or re-attempted: $configured"
    }
    check(mediatek.startingLowLatencyRung { false } == LowLatencyRung.STANDARD)
    check(mediatek.startingLowLatencyRung { it == LowLatencyRung.STANDARD } == LowLatencyRung.VENDOR)
    check(mediatek.startingLowLatencyRung { it != LowLatencyRung.OPERATING_RATE } == LowLatencyRung.OPERATING_RATE)
    check(mediatek.startingLowLatencyRung { true } == LowLatencyRung.NONE) { "The plain request must stay available after every remembered rejection" }
    check(fakeCandidate("c2.exynos.avc.decoder").startingLowLatencyRung { it == LowLatencyRung.STANDARD } == LowLatencyRung.OPERATING_RATE)
    check(fakeCandidate("c2.android.avc.decoder", SurfaceDecoderKind.SOFTWARE, lowLatency = true)
        .startingLowLatencyRung { it == LowLatencyRung.STANDARD } == LowLatencyRung.NONE) { "A software decoder was offered the maximum operating rate" }
}

/** Rung outcomes live in the bounded experience record: defects reject the rung until they
 * expire, contention does not, confirmed output clears a stale rejection, and a reloaded
 * record continues the ladder in a later session. */
private fun verifyLowLatencyRungExperienceRecord() {
    val mediatek = fakeCandidate("c2.mtk.hevc.decoder")
    val history = DecoderExperienceHistory()
    fun key(rung: LowLatencyRung) = "runtime:c2.mtk.hevc.decoder:1080p60:low-latency:${rung.name}"
    fun starting(history: DecoderExperienceHistory, now: Long) = mediatek.startingLowLatencyRung { history.rejected(key(it), now) }
    check(starting(history, 100) == LowLatencyRung.VENDOR)
    history.observe(DecoderExperience(key(LowLatencyRung.VENDOR), 100, DecoderFailureClass.NO_OUTPUT, "no output after payload"))
    check(starting(history, 101) == LowLatencyRung.OPERATING_RATE) { "A recorded no-output rung was retried" }
    check(starting(history, 99) == LowLatencyRung.VENDOR) { "A record from the future influenced the ladder" }
    check(starting(history, 100 + DecoderExperienceHistory.MAX_AGE_MILLIS) == LowLatencyRung.OPERATING_RATE)
    check(starting(history, 101 + DecoderExperienceHistory.MAX_AGE_MILLIS) == LowLatencyRung.VENDOR) { "An expired rung rejection kept influencing later sessions" }
    val reloaded = DecoderExperienceHistory(history.snapshot())
    check(starting(reloaded, 102) == LowLatencyRung.OPERATING_RATE) { "A persisted rung rejection did not continue the ladder after reload" }
    reloaded.observe(DecoderExperience(key(LowLatencyRung.OPERATING_RATE), 102, DecoderFailureClass.FATAL, "configure rejected"))
    check(starting(reloaded, 103) == LowLatencyRung.NONE)
    check(starting(history, 103) == LowLatencyRung.OPERATING_RATE) { "Rung memory leaked between independent records" }
    history.observe(DecoderExperience(key(LowLatencyRung.OPERATING_RATE), 103, DecoderFailureClass.RECLAIMED, "codec reclaimed"))
    check(starting(history, 104) == LowLatencyRung.OPERATING_RATE) { "Resource reclamation rejected a rung" }
    history.observe(DecoderExperience(key(LowLatencyRung.VENDOR), 105, null, "decoded output at rung VENDOR"))
    check(starting(history, 106) == LowLatencyRung.VENDOR) { "Confirmed output did not clear a stale rung rejection" }
    check(history.snapshot().size == 2 && history.snapshot().first { it.key == key(LowLatencyRung.VENDOR) }.observations == 2)
    // Rung records are separate keys: the candidate's own penalty is untouched by any of them.
    check(history.penalty("runtime:c2.mtk.hevc.decoder:1080p60", 106) == 0)
}

/** When every rung is rejected, the plain request fails under the existing candidate
 * classification, and only then does the candidate leave this session's selection. */
private fun verifyExhaustedLadderKeepsCandidateClassification() {
    val failures = SessionDecoderFailures()
    val rungFailures = mutableListOf<LowLatencyRung>()
    val candidateFailures = mutableListOf<Exception>()
    val events = mutableListOf<String>()
    val mediatek = fakeCandidate("c2.mtk.hevc.decoder", lowLatency = true)
    val result = prepareDecoderCandidates(listOf(mediatek, fakeCandidate("software", SurfaceDecoderKind.SOFTWARE)), cancelled = { false },
        create = { events += "create:${it.name}"; FakeDecoder(it.name) },
        configure = { _, candidate, rung -> if (candidate === mediatek) throw IllegalArgumentException("rejected at ${rung.name}") },
        start = { events += "start:${it.name}" }, release = { events += "release:${it.name}" },
        failures = failures, failureScope = "1080p",
        observeFailure = { _, failure -> candidateFailures += failure },
        observeRungFailure = { _, rung, _ -> rungFailures += rung })
    check(events.count { it == "create:c2.mtk.hevc.decoder" } == 4 && events.count { it == "release:c2.mtk.hevc.decoder" } == 4) {
        "The ladder is bounded to one attempt per applicable rung: $events"
    }
    check(rungFailures == listOf(LowLatencyRung.STANDARD, LowLatencyRung.VENDOR, LowLatencyRung.OPERATING_RATE)) {
        "The plain request must be recorded as a candidate failure, never as a rung failure: $rungFailures"
    }
    check(candidateFailures.single().message == "rejected at NONE" && failures.reason(mediatek, "1080p") == "rejected at NONE")
    check(result.candidate.name == "software" && result.rung == LowLatencyRung.NONE && result.rejected.size == 4 && result.rejected.last().stage == "配置")
    // The excluded candidate is skipped by the existing session record, not by rung memory.
    val skipped = prepareDecoderCandidates(listOf(mediatek, fakeCandidate("software", SurfaceDecoderKind.SOFTWARE)), cancelled = { false },
        create = { FakeDecoder(it.name) }, configure = { _, _, _ -> }, start = {}, release = {},
        failures = failures, failureScope = "1080p",
        startingRung = { if (it === mediatek) error("An excluded candidate consulted its ladder") else it.lowLatencyRungs().first() })
    check(skipped.candidate.name == "software" && skipped.rejected.single().stage == "本次会话已排除")
    // Another target of the same session keeps the full ladder and the candidate.
    val otherTarget = prepareDecoderCandidates(listOf(mediatek), cancelled = { false },
        create = { FakeDecoder(it.name) }, configure = { _, _, _ -> }, start = {}, release = {},
        failures = failures, failureScope = "4K")
    check(otherTarget.candidate === mediatek && otherTarget.rung == LowLatencyRung.STANDARD)
}

private fun verifyDecoderFormatRequests() {
    val target = VideoTarget("video/avc", 1920, 1080, 60000, 1001)
    val format = MediaFormat.createVideoFormat(target.mime, target.width, target.height)
    val mediatek = fakeCandidate("c2.mtk.avc.decoder", lowLatency = true)
    check(configureDecoderFormat(format, target, mediatek, LowLatencyRung.STANDARD) === format)
    check(format.getInteger(MediaFormat.KEY_PRIORITY) == 0)
    check(format.getFloat(MediaFormat.KEY_OPERATING_RATE) == target.fps.toFloat())
    check(format.getInteger(MediaFormat.KEY_LOW_LATENCY) == 1 && !format.containsKey("vdec-lowlatency"))
    // A reused source format must not carry an earlier rung's request to the next attempt.
    configureDecoderFormat(format, target, mediatek, LowLatencyRung.VENDOR)
    check(!format.containsKey(MediaFormat.KEY_LOW_LATENCY) && format.getInteger("vdec-lowlatency") == 1)
    check(format.getFloat(MediaFormat.KEY_OPERATING_RATE) == target.fps.toFloat())
    configureDecoderFormat(format, target, mediatek, LowLatencyRung.OPERATING_RATE)
    check(!format.containsKey(MediaFormat.KEY_LOW_LATENCY) && !format.containsKey("vdec-lowlatency"))
    check(format.getFloat(MediaFormat.KEY_OPERATING_RATE) == Short.MAX_VALUE.toFloat())
    configureDecoderFormat(format, target, mediatek, LowLatencyRung.NONE)
    check(!format.containsKey(MediaFormat.KEY_LOW_LATENCY) && !format.containsKey("vdec-lowlatency"))
    check(format.getFloat(MediaFormat.KEY_OPERATING_RATE) == target.fps.toFloat() && format.getInteger(MediaFormat.KEY_PRIORITY) == 0)
    configureDecoderFormat(format, target, fakeCandidate("c2.qti.avc.decoder"), LowLatencyRung.VENDOR)
    check(format.getInteger("vendor.qti-ext-dec-low-latency.enable") == 1 && !format.containsKey("vdec-lowlatency"))
    check(format.getInteger(MediaFormat.KEY_WIDTH) == 1920 && format.getInteger(MediaFormat.KEY_HEIGHT) == 1080)
}

private fun verifyCandidateRecovery() {
    val events = mutableListOf<String>()
    val firstFailure = IllegalStateException("first-configure-rejected")
    val result = prepareDecoderCandidates(listOf(fakeCandidate("first"), fakeCandidate("second")),
        cancelled = { false },
        create = { events += "create:${it.name}"; FakeDecoder(it.name) },
        configure = { decoder, _, _ ->
            events += "configure:${decoder.name}"
            if (decoder.name == "first") throw firstFailure
        },
        start = { events += "start:${it.name}" },
        release = { events += "release:${it.name}" },
    )
    check(result.decoder.name == "second" && result.candidate.name == "second")
    check(events == listOf("create:first", "configure:first", "release:first",
        "create:second", "configure:second", "start:second")) {
        "A failed decoder was not released before the next candidate took ownership: $events"
    }
    check(result.rejected.single().name == "first" && result.rejected.single().cause === firstFailure)
}

private fun verifyHardwareOrderAndAliases() {
    val created = mutableListOf<String>()
    val released = mutableListOf<String>()
    val result = prepareDecoderCandidates(listOf(
        fakeCandidate("software", SurfaceDecoderKind.SOFTWARE),
        fakeCandidate("alias", SurfaceDecoderKind.SOFTWARE, "same-codec"),
        fakeCandidate("hardware-a", canonicalName = "same-codec"),
        fakeCandidate("hardware-b"),
    ), cancelled = { false },
        create = { created += it.name; FakeDecoder(it.name) },
        configure = { _, _, _ -> },
        start = { if (it.name.startsWith("hardware")) error("unavailable-${it.name}") },
        release = { released += it.name },
    )
    check(created == listOf("hardware-a", "hardware-b", "software")) {
        "Hardware order or canonical codec de-duplication failed: $created"
    }
    check(released == listOf("hardware-a", "hardware-b"))
    check(result.candidate.kind == SurfaceDecoderKind.SOFTWARE) { "Software fallback was promoted to hardware" }
}

private fun verifyReleaseFailureStopsPreparation() {
    val created = mutableListOf<String>()
    val configureFailure = IllegalStateException("configure-root-cause")
    val releaseFailure = IllegalStateException("release-root-cause")
    val failure = expectedFailure {
        prepareDecoderCandidates(listOf(fakeCandidate("first"), fakeCandidate("second")),
            cancelled = { false },
            create = { created += it.name; FakeDecoder(it.name) },
            configure = { _, _, _ -> throw configureFailure },
            start = { error("Failed configuration reached start") },
            release = { throw releaseFailure },
        )
    }
    check(created == listOf("first")) { "Another codec was opened after uncertain release" }
    check(failure.cause === configureFailure && failure.suppressed.any { it === releaseFailure }) {
        "Release failure discarded the preparation or cleanup cause"
    }
}

private fun verifyPreparationCancellation(stage: String) {
    var cancelled = stage == "before"
    val events = mutableListOf<String>()
    val failure = expectedFailure {
        prepareDecoderCandidates(listOf(fakeCandidate("first"), fakeCandidate("second")),
            cancelled = { cancelled },
            create = {
                events += "create:${it.name}"
                if (stage == "create") cancelled = true
                FakeDecoder(it.name)
            },
            configure = { _, _, _ -> events += "configure"; if (stage == "configure") cancelled = true },
            start = { events += "start"; if (stage == "start") cancelled = true },
            release = { events += "release:${it.name}" },
        )
    }
    check(failure is CancellationException) { "Cancellation was converted into candidate failure" }
    val expected = when (stage) {
        "before" -> emptyList()
        "create" -> listOf("create:first", "release:first")
        "configure" -> listOf("create:first", "configure", "release:first")
        else -> listOf("create:first", "configure", "start", "release:first")
    }
    check(events == expected) { "Cancellation continued preparation or leaked its owner: $stage $events" }
}

private fun verifyAllCandidateCauses() {
    val capabilityFailure = IllegalStateException("capability-root")
    val createFailure = IllegalStateException("create-root")
    val startFailure = IllegalStateException("start-root")
    val released = mutableListOf<String>()
    val failure = expectedFailure {
        prepareDecoderCandidates(listOf(fakeCandidate("first"), fakeCandidate("second")),
            rejectedBeforePreparation = listOf(DecoderRejection("unreadable", "capability", "capability-root", capabilityFailure)),
            cancelled = { false },
            create = { if (it.name == "first") throw createFailure else FakeDecoder(it.name) },
            configure = { _, _, _ -> },
            start = { throw startFailure },
            release = { released += it.name },
        )
    }
    check(released == listOf("second")) { "Creation failure released an unowned decoder" }
    check(failure.cause === startFailure)
    check(failure.suppressed.any { it === capabilityFailure } && failure.suppressed.any { it === createFailure }) {
        "All-candidate failure discarded earlier causes"
    }
    for (fact in listOf("unreadable", "first", "second", "capability-root", "create-root", "start-root")) {
        check(failure.message?.contains(fact) == true) { "Missing candidate diagnostic: $fact" }
    }
}

private inline fun expectedFailure(action: () -> Unit): Exception {
    try { action() } catch (failure: Exception) { return failure }
    error("Expected decoder preparation to fail")
}
