package com.langame.lunet

import android.media.MediaCodec
import android.media.MediaCodecInfo
import android.media.MediaCodecList
import android.media.MediaFormat
import android.os.Build
import android.os.Handler
import android.util.Log
import android.view.Surface
import java.util.concurrent.CancellationException
import kotlin.math.ceil

internal data class DecoderCandidate(
    val name: String,
    val canonicalName: String,
    val kind: SurfaceDecoderKind,
    val lowLatency: Boolean,
    val performance: DecoderPerformanceEvidence = DecoderPerformanceEvidence(),
)

internal data class DecoderRejection(
    val name: String,
    val stage: String,
    val reason: String,
    val cause: Exception? = null,
) {
    fun description() = uiText(R.string.video_rejection, name, stage, reason)
}

/** Owned by one playback session. Canonical names prevent alias re-selection. */
internal class SessionDecoderFailures {
    private val failures = linkedMapOf<String, String>()
    fun reject(candidate: DecoderCandidate, reason: String, scope: String = "") { failures[scope + "\u0000" + candidate.canonicalName] = reason }
    fun reason(candidate: DecoderCandidate, scope: String = ""): String? = failures[scope + "\u0000" + candidate.canonicalName]
}

internal data class PreparedDecoder<T>(
    val decoder: T,
    val candidate: DecoderCandidate,
    val rung: LowLatencyRung,
    val rejected: List<DecoderRejection>,
) {
    fun rejectionDetails(): String = if (rejected.isEmpty()) "" else
        uiText(R.string.video_skipped_candidates) + rejected.joinToString("\n") { it.description() }

    fun lowLatencyDetails(target: VideoTarget): String = lowLatencyRequestDetails(candidate, target, rung)
}

private fun requireDecoderPreparationActive(cancelled: () -> Boolean) {
    if (cancelled()) throw CancellationException(uiText(R.string.video_prepare_cancelled))
}

private fun decoderFailureReason(failure: Exception): String = when (failure) {
    is MediaCodec.CodecException -> "${failure.diagnosticInfo} · ${failure.message ?: failure.javaClass.simpleName}"
    else -> failure.message ?: failure.javaClass.simpleName
}

/** configure/start reject an unsupported format with IllegalArgumentException or a codec
 * error; state and ownership faults, resource contention and reclamation are not
 * evidence against the requested options and keep the existing candidate classification. */
private fun lowLatencyOptionRejected(failure: Exception): Boolean = when (failure) {
    is MediaCodec.CodecException -> !failure.isTransient && failure.errorCode != MediaCodec.CodecException.ERROR_RECLAIMED
    is IllegalArgumentException -> true
    else -> false
}

private fun preparationFailureClass(failure: Exception): DecoderFailureClass = when (failure) {
    is MediaCodec.CodecException -> classifyDecoderFailure(failure.isTransient, failure.isRecoverable,
        failure.errorCode == MediaCodec.CodecException.ERROR_RECLAIMED)
    else -> DecoderFailureClass.FATAL
}

/** Sequential ownership keeps a failed candidate from competing for the same Surface.
 * Each configure/start attempt applies exactly one low-latency rung; a rejected rung
 * re-creates the same candidate on the next rung and never excludes the candidate. */
internal fun <T : Any> prepareDecoderCandidates(
    candidates: List<DecoderCandidate>,
    rejectedBeforePreparation: List<DecoderRejection> = emptyList(),
    cancelled: () -> Boolean,
    create: (DecoderCandidate) -> T,
    configure: (T, DecoderCandidate, LowLatencyRung) -> Unit,
    start: (T) -> Unit,
    release: (T) -> Unit,
    failures: SessionDecoderFailures = SessionDecoderFailures(),
    failureScope: String = "",
    preferredCanonicalName: String? = null,
    experiencePenalty: (DecoderCandidate) -> Int = { 0 },
    observeFailure: (DecoderCandidate, Exception) -> Unit = { _, _ -> },
    startingRung: (DecoderCandidate) -> LowLatencyRung = { it.lowLatencyRungs().first() },
    observeRungFailure: (DecoderCandidate, LowLatencyRung, Exception) -> Unit = { _, _, _ -> },
): PreparedDecoder<T> {
    val rejected = rejectedBeforePreparation.toMutableList()
    // Performance metadata is a preference within the admitted hardware/software path.
    // Keep unknown and uncovered candidates available if the preferred driver fails.
    // Rank the complete set before aliases so one alias cannot hide a better candidate.
    val ordered = candidates.sortedWith(compareBy<DecoderCandidate> {
        it.kind != SurfaceDecoderKind.HARDWARE
    }.thenBy { it.canonicalName != preferredCanonicalName }.thenBy(experiencePenalty)
        .thenBy { it.performance.level.ordinal }.thenBy { !it.lowLatency })
        .distinctBy { it.canonicalName }
    for (candidate in ordered) {
        requireDecoderPreparationActive(cancelled)
        val previousFailure = failures.reason(candidate, failureScope)
        if (previousFailure != null) {
            rejected += DecoderRejection(candidate.name, uiText(R.string.video_candidate_excluded), previousFailure)
            continue
        }
        var rung = startingRung(candidate)
        while (true) {
            requireDecoderPreparationActive(cancelled)
            var decoder: T? = null
            var stage = uiText(R.string.video_stage_create)
            try {
                decoder = create(candidate)
                requireDecoderPreparationActive(cancelled)
                stage = uiText(R.string.video_stage_configure)
                configure(decoder, candidate, rung)
                requireDecoderPreparationActive(cancelled)
                stage = uiText(R.string.video_stage_start)
                start(decoder)
                requireDecoderPreparationActive(cancelled)
                return PreparedDecoder(decoder, candidate, rung, rejected.toList())
            } catch (failure: Exception) {
                if (decoder != null) {
                    try {
                        release(decoder)
                    } catch (releaseFailure: Exception) {
                        // A failed release leaves ownership uncertain. Do not open another codec.
                        val terminal = SurfaceOwnershipFailure(
                            uiText(R.string.video_release_failed, candidate.name, decoderFailureReason(releaseFailure)), failure,
                        )
                        terminal.addSuppressed(releaseFailure)
                        throw terminal
                    }
                }
                if (failure is CancellationException) throw failure
                requireDecoderPreparationActive(cancelled)
                val reason = decoderFailureReason(failure)
                // Creation never sees the format; only a configured or started attempt can reject a rung.
                val nextRung = if (decoder != null && lowLatencyOptionRejected(failure)) candidate.nextLowLatencyRung(rung) else null
                if (nextRung != null) {
                    observeRungFailure(candidate, rung, failure)
                    rejected += DecoderRejection(candidate.name, "$stage · ${rung.label}", reason, failure)
                    rung = nextRung
                    continue
                }
                observeFailure(candidate, failure)
                failures.reject(candidate, reason, failureScope)
                rejected += DecoderRejection(candidate.name, stage, reason, failure)
                break
            }
        }
    }
    requireDecoderPreparationActive(cancelled)
    val message = if (rejected.isEmpty()) uiText(R.string.video_unsupported_target) else
        uiText(R.string.video_prepare_failed) + rejected.joinToString("\n") { it.description() }
    val causes = rejected.mapNotNull { it.cause }
    throw IllegalStateException(message, causes.lastOrNull()).apply {
        causes.dropLast(1).forEach(::addSuppressed)
    }
}

internal fun prepareSurfaceDecoder(
    target: VideoTarget,
    surface: Surface,
    callbackHandler: Handler,
    cancelled: () -> Boolean,
    format: () -> MediaFormat,
    frameRendered: (DecoderCandidate, Long, Long) -> Unit,
    failures: SessionDecoderFailures = SessionDecoderFailures(),
    requiredKind: SurfaceDecoderKind? = null,
    experiences: DecoderExperienceStore? = null,
    preferredCanonicalName: String? = null,
): PreparedDecoder<MediaCodec> {
    requireDecoderPreparationActive(cancelled)
    val candidates = mutableListOf<DecoderCandidate>()
    val rejected = mutableListOf<DecoderRejection>()
    for ((index, info) in MediaCodecList(MediaCodecList.REGULAR_CODECS).codecInfos.withIndex()) {
        requireDecoderPreparationActive(cancelled)
        var name = uiText(R.string.video_decoder_number, index + 1)
        try {
            name = info.name
            if (info.isEncoder || target.mime !in info.supportedTypes) continue
            if (requiredKind != null && surfaceDecoderKind(info) != requiredKind) {
                rejected += DecoderRejection(name, uiText(R.string.video_session_path), uiText(R.string.video_unauthorized_path))
                continue
            }
            val capabilities = info.getCapabilitiesForType(target.mime)
            if (target.hdr && !receiverSupportsHdr10(target.mime, capabilities)) {
                rejected += DecoderRejection(name, uiText(R.string.video_color_support), uiText(R.string.video_no_hdr10))
                continue
            }
            val videoCapabilities = capabilities.videoCapabilities
            if (videoCapabilities == null || !videoCapabilities.areSizeAndRateSupported(
                    target.width, target.height, target.fps)) {
                rejected += DecoderRejection(name, uiText(R.string.video_target_support), uiText(R.string.video_mode_unsupported, target.label))
                continue
            }
            val performance = inspectDecoderPerformance(target.fps,
                performancePoints = {
                    // PerformancePoint accepts integer cadence; round fractional targets up.
                    val point = MediaCodecInfo.VideoCapabilities.PerformancePoint(
                        target.width, target.height, ceil(target.fps).toInt())
                    videoCapabilities.supportedPerformancePoints?.map { it.covers(point) }
                },
                achievableFrameRates = {
                    videoCapabilities.getAchievableFrameRatesFor(target.width, target.height)
                        ?.let { it.lower..it.upper }
                },
            )
            for (failure in performance.probeFailures) {
                Log.w("LunetDecoder", "$name ${failure.stage}: performance metadata unavailable", failure.cause)
            }
            candidates += DecoderCandidate(name, info.canonicalName, surfaceDecoderKind(info),
                Build.VERSION.SDK_INT >= 30 &&
                    capabilities.isFeatureSupported(MediaCodecInfo.CodecCapabilities.FEATURE_LowLatency), performance)
        } catch (failure: Exception) {
            if (failure is CancellationException) throw failure
            rejected += DecoderRejection(name, uiText(R.string.video_read_capabilities), decoderFailureReason(failure), failure)
        }
    }
    return prepareDecoderCandidates(candidates, rejected, cancelled,
        create = { MediaCodec.createByCodecName(it.name) },
        configure = { codec, candidate, rung ->
            check(surface.isValid) { uiText(R.string.video_surface_invalid) }
            val configured = configureDecoderFormat(format(), target, candidate, rung)
            codec.setOnFrameRenderedListener({ _, presentationTimeUs, nanoTime ->
                if (!cancelled()) frameRendered(candidate, presentationTimeUs, nanoTime)
            }, callbackHandler)
            codec.configure(configured, surface, null, 0)
        },
        start = { it.start() },
        release = { it.release() },
        failures = failures,
        failureScope = target.decoderIdentity(),
        preferredCanonicalName = preferredCanonicalName,
        experiencePenalty = { experiences?.penalty(it, target) ?: 0 },
        observeFailure = { candidate, failure ->
            if (failure is MediaCodec.CodecException) experiences?.failure(candidate, target,
                preparationFailureClass(failure), failure.diagnosticInfo)
        },
        startingRung = { candidate -> experiences?.lowLatencyRung(candidate, target) ?: candidate.lowLatencyRungs().first() },
        observeRungFailure = { candidate, rung, failure ->
            experiences?.lowLatencyRungFailed(candidate, target, rung, preparationFailureClass(failure), decoderFailureReason(failure))
        },
    )
}
