package com.langame.lunet

import android.media.MediaCodecList
import android.os.Build

/** Evidence from the decoder reported by the running player, never a requested codec. */
internal data class PlaybackAdmissionEvidence(val nativeValue: Long, val description: String) {
    fun verifyActive(snapshot: LongArray) {
        check(snapshot.size >= 3 && snapshot[0] == 1L && snapshot[1] > 0) {
            "Expected one active session with actual Surface callbacks"
        }
        check(snapshot[2] == nativeValue) {
            "Playback admission changed: expected $nativeValue, observed ${snapshot[2]}"
        }
    }
}

internal fun presentedDetailsFrames(details: String): Long? =
    Regex("播放画面进度 ([0-9]+) 帧").find(details)?.groupValues?.get(1)?.toLongOrNull()

internal fun verifyPlaybackAdmission(
    snapshot: LongArray,
    details: String,
    expectedMime: String?,
    expectedAdmission: String?,
): PlaybackAdmissionEvidence {
    val evidence = observeDecoderAdmission(details, expectedMime, expectedAdmission)
    evidence.verifyActive(snapshot)
    return evidence
}

internal fun verifySurfaceProbeAdmission(
    status: String,
    target: VideoTarget,
    expectedAdmission: String?,
): PlaybackAdmissionEvidence {
    val callbacks = Regex("画面验证完成 · ([0-9]+) 次呈现回调").find(status)
        ?.groupValues?.get(1)?.toLongOrNull() ?: error("Surface probe did not report completed rendering")
    check(callbacks > 0) { "Surface probe completed without rendered frames" }
    check(status.lineSequence().any { it == target.label }) {
        "Surface probe did not preserve the requested video target: ${target.label}"
    }
    val evidence = observeDecoderAdmission(status, target.mime, expectedAdmission)
    val label = when (evidence.nativeValue) {
        1L -> "硬件解码"
        2L -> "软件解码"
        else -> HomeUiText.decoderVirtual
    }
    check(status.lineSequence().any { it.startsWith("$label · ") }) {
        "Surface probe label disagrees with actual decoder identity"
    }
    return evidence
}

private fun observeDecoderAdmission(
    details: String,
    expectedMime: String?,
    expectedAdmission: String?,
): PlaybackAdmissionEvidence {
    val lines = details.lineSequence().map { it.trim() }.toSet()
    val decoder = MediaCodecList(MediaCodecList.ALL_CODECS).codecInfos
        .filter { !it.isEncoder && it.name in lines }.distinctBy { it.name }.singleOrNull()
        ?: error("Playback details did not identify exactly one actual video decoder")
    val observedMime = mapOf("H.264" to "video/avc", "H.265" to "video/hevc", "AV1" to "video/av01")
        .entries.singleOrNull { (label, _) -> lines.any { it.contains(" fps · $label") } }?.value
        ?: error("Playback details did not identify the video codec")
    check(observedMime in decoder.supportedTypes) {
        "Reported decoder ${decoder.name} does not support the playing MIME $observedMime"
    }
    if (expectedMime != null) check(observedMime == expectedMime) {
        "Expected $expectedMime, but the actual player reported $observedMime"
    }

    // Goldfish may advertise hardware acceleration. Virtual device output must
    // remain virtual evidence even when MediaCodecInfo reports that flag.
    val virtualDevice = Build.HARDWARE in setOf("ranchu", "goldfish") ||
        Build.MODEL.startsWith("sdk_gphone") || Build.PRODUCT.startsWith("sdk_gphone")
    val virtualDecoder = decoder.name.startsWith("c2.goldfish.") || decoder.name.startsWith("OMX.goldfish.")
    val (kind, nativeValue) = when {
        virtualDevice || virtualDecoder -> "emulator" to 3L
        decoder.isHardwareAccelerated && !decoder.isSoftwareOnly -> "hardware" to 1L
        decoder.isSoftwareOnly && !decoder.isHardwareAccelerated -> "software" to 2L
        else -> error("Decoder ${decoder.name} has ambiguous hardware/software identity")
    }
    if (expectedAdmission != null) check(kind == expectedAdmission) {
        "Required $expectedAdmission playback, but actual decoder ${decoder.name} is $kind"
    }
    return PlaybackAdmissionEvidence(nativeValue,
        "Decoder admission: $kind; mime=$observedMime; codec=${decoder.name}; " +
            "hardwareAccelerated=${decoder.isHardwareAccelerated}; softwareOnly=${decoder.isSoftwareOnly}; " +
            "device=${Build.MANUFACTURER}/${Build.MODEL}; hardware=${Build.HARDWARE}")
}
