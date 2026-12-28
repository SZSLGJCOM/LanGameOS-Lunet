package com.langame.lunet

import android.media.MediaFormat
import java.util.Locale

/**
 * One bounded low-latency request per configure/start attempt. A rung only changes
 * the requested MediaFormat options; it never admits or excludes a decoder. Vendor
 * keys are option attempts remembered by local experience, not a bundled device list.
 */
internal enum class LowLatencyRung(private val labelRes: Int) {
    STANDARD(R.string.video_latency_standard),
    VENDOR(R.string.video_latency_vendor),
    OPERATING_RATE(R.string.video_latency_max_rate),
    NONE(R.string.video_latency_off);

    val label: String get() = uiText(labelRes)
}

private const val MEDIATEK_LOW_LATENCY_KEY = "vdec-lowlatency"
private const val QUALCOMM_LOW_LATENCY_KEY = "vendor.qti-ext-dec-low-latency.enable"

/** Every ladder flag a reused source format may still carry from an earlier rung. */
private val lowLatencyFlagKeys = listOf(MediaFormat.KEY_LOW_LATENCY, MEDIATEK_LOW_LATENCY_KEY, QUALCOMM_LOW_LATENCY_KEY)

internal fun vendorLowLatencyKey(canonicalName: String): String? = when {
    listOf("c2.mtk.", "OMX.MTK.").any { canonicalName.startsWith(it, ignoreCase = true) } -> MEDIATEK_LOW_LATENCY_KEY
    listOf("c2.qti.", "OMX.qcom.").any { canonicalName.startsWith(it, ignoreCase = true) } -> QUALCOMM_LOW_LATENCY_KEY
    else -> null
}

/** Only hardware decoders take the maximum operating rate: a software decoder asked for
 * 32767 fps can spin CPU without ever rejecting the configure, so no rung would learn. */
internal fun DecoderCandidate.lowLatencyRungs(): List<LowLatencyRung> = buildList {
    if (lowLatency) add(LowLatencyRung.STANDARD)
    if (vendorLowLatencyKey(canonicalName) != null) add(LowLatencyRung.VENDOR)
    if (kind == SurfaceDecoderKind.HARDWARE) add(LowLatencyRung.OPERATING_RATE)
    add(LowLatencyRung.NONE)
}

internal fun DecoderCandidate.nextLowLatencyRung(rung: LowLatencyRung): LowLatencyRung? =
    lowLatencyRungs().dropWhile { it != rung }.drop(1).firstOrNull()

/** The plain request is always available; a remembered rejection only moves the start. */
internal fun DecoderCandidate.startingLowLatencyRung(rejected: (LowLatencyRung) -> Boolean): LowLatencyRung =
    lowLatencyRungs().first { it == LowLatencyRung.NONE || !rejected(it) }

/** Format keys one rung requests beyond the constant realtime priority. */
internal fun lowLatencyRequest(candidate: DecoderCandidate, target: VideoTarget, rung: LowLatencyRung): Map<String, Number> {
    val flag = when (rung) {
        LowLatencyRung.STANDARD -> MediaFormat.KEY_LOW_LATENCY
        LowLatencyRung.VENDOR -> requireNotNull(vendorLowLatencyKey(candidate.canonicalName)) {
            "${candidate.canonicalName} has no vendor low-latency key"
        }
        LowLatencyRung.OPERATING_RATE, LowLatencyRung.NONE -> null
    }
    val operatingRate = if (rung == LowLatencyRung.OPERATING_RATE) Short.MAX_VALUE.toFloat() else target.fps.toFloat()
    return buildMap {
        if (flag != null) put(flag, 1)
        put(MediaFormat.KEY_OPERATING_RATE, operatingRate)
    }
}

internal fun configureDecoderFormat(format: MediaFormat, target: VideoTarget,
    candidate: DecoderCandidate, rung: LowLatencyRung): MediaFormat = format.apply {
    setInteger(MediaFormat.KEY_PRIORITY, 0)
    lowLatencyFlagKeys.forEach(::removeKey)
    for ((key, value) in lowLatencyRequest(candidate, target, rung)) {
        if (value is Float) setFloat(key, value) else setInteger(key, value.toInt())
    }
}

/** Submitted public parameters only; measured latency needs a separate device run. */
internal fun lowLatencyRequestDetails(candidate: DecoderCandidate, target: VideoTarget, rung: LowLatencyRung): String =
    uiText(R.string.video_latency_details, rung.ordinal, rung.label) +
        lowLatencyRequest(candidate, target, rung).entries.joinToString(" · ") { (key, value) ->
            "$key=${if (value is Float) "%.3f".format(Locale.ROOT, value).trimEnd('0').trimEnd('.') else value}"
        }
