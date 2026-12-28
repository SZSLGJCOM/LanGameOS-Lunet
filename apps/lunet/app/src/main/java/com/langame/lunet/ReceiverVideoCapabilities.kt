package com.langame.lunet

import android.content.Context
import android.hardware.display.DisplayManager
import android.media.MediaCodecInfo
import android.media.MediaCodecList
import android.os.Build
import android.view.Display
import org.json.JSONArray
import org.json.JSONObject

internal const val SDR_PROFILE = "sdr8_bt709_limited_420"
internal const val HDR444_PROFILE = "hdr10_main44410_bt2020_pq_full_444"
internal const val HDR_PROFILE = "hdr10_main10_bt2020_pq_full_420"

internal data class ReceiverMode(val width: Int, val height: Int, val fps: Int, val codec: String,
    val profile: String, val hardware: Boolean) {
    fun wire() = JSONObject().put("width", width).put("height", height).put("fps", fps)
        .put("codec", codec).put("mediaProfile", JSONObject().put("version", 1).put("kind", profile))
}

internal class ReceiverVideoProbe(val modes: List<ReceiverMode>, private val hdrDisplay: Boolean) {
    fun capabilities(current: VideoTarget?, codec: String, color: String): JSONObject {
        val selected = selectPlaybackFormats(modes, codec, color)
        check(selected.isNotEmpty()) { uiText(R.string.stream_unsupported_color_codec) }
        return json(boundedReceiverVideoModes(selected.map { it.wire() }, current))
    }

    // Admission intersects this local re-probe with an already bounded grant. Truncating a
    // second time can discard a valid requested mode behind unrelated high-rate combinations.
    fun actual() = json(modes.map { it.wire() })

    private fun json(modes: List<JSONObject>) = JSONObject().put("modes", JSONArray(modes)).put("hdrDisplay", hdrDisplay)
}

/** Probe complete combinations: a 4K maximum and a 120 FPS maximum do not prove 4K120. */
internal fun probeReceiverVideo(context: Context, candidates: List<Triple<Int, Int, Int>>): ReceiverVideoProbe {
    val hdr = receiverDisplaySupportsHdr(context)
    val infos = MediaCodecList(MediaCodecList.REGULAR_CODECS).codecInfos.filter { !it.isEncoder }
    val modes = mutableListOf<ReceiverMode>()
    for (format in StreamCodec.entries) {
        val mime = format.mime
        val codec = format.wire
        val decoders = infos.filter { mime in it.supportedTypes }.mapNotNull { info ->
            try { info.getCapabilitiesForType(mime) to info.isHardwareAccelerated }
            catch (_: IllegalArgumentException) { null }
        }
        for ((w, h, rate) in candidates) {
            // Decode cadence can exceed panel refresh to reduce sample age.
            // The decoder's exact size/rate admission remains authoritative.
            val matching = decoders.filter { (caps, _) -> caps.videoCapabilities?.areSizeAndRateSupported(w, h, rate.toDouble()) == true }
            if (matching.isEmpty()) continue
            modes.add(ReceiverMode(w, h, rate, codec, SDR_PROFILE, matching.any { it.second }))
            if (hdr && format.supportsHdr10Profile) {
                val tenBit = matching.filter { receiverSupportsHdr10(mime, it.first) }
                if (tenBit.isNotEmpty()) modes.add(ReceiverMode(w, h, rate, codec, HDR_PROFILE, tenBit.any { it.second }))
            }
        }
    }
    check(modes.isNotEmpty()) { uiText(R.string.stream_no_supported_modes) }
    return ReceiverVideoProbe(modes, hdr)
}

/** The authority's exact mode is a probe candidate, never proof of decoder support. */
internal fun receiverVideoCandidates(width: Int, height: Int, fps: Int,
    current: VideoTarget?): List<Triple<Int, Int, Int>> {
    val candidates = linkedSetOf<Triple<Int, Int, Int>>()
    val source = current?.takeIf { it.width in 2..3840 && it.height in 2..2160 && it.width % 2 == 0 &&
        it.height % 2 == 0 && it.denominator > 0 && it.numerator % it.denominator == 0 }
    val sourceRate = source?.let { it.numerator / it.denominator }
    val rates = listOfNotNull(sourceRate, 15, 30, 60, 90, 120, 144, 240, 360)
    if (source != null) {
        for (rate in rates) candidates.add(Triple(source.width, source.height, rate))
    }
    // The host preserves its desktop aspect. A 16:10 or ultrawide source still needs
    // lower, even-sized combinations when the phone cannot accept its native dimensions.
    for ((maxW, maxH) in StreamQuality.resolutions) {
        val w = if (source == null) maxW else minOf(maxW, maxH * source.width / source.height) and -2
        val h = if (source == null) maxH else minOf(maxH, maxW * source.height / source.width) and -2
        for (rate in rates) candidates.add(Triple(w, h, rate))
    }
    return candidates.filter { (w, h, rate) ->
        w in 2..minOf(width, source?.width ?: 3840) && h in 2..minOf(height, source?.height ?: 2160) &&
            rate in 15..minOf(fps, sourceRate ?: 360, 360)
    }
}

internal fun boundedReceiverVideoModes(modes: List<JSONObject>, current: VideoTarget?): List<JSONObject> {
    val ranked = modes.sortedByDescending { it.getLong("width") * it.getLong("height") * it.getInt("fps") }
    if (ranked.size <= 128) return ranked
    val codec = current?.codec?.wire
    val exact = ranked.filter { mode -> current != null && mode.getInt("width") == current.width &&
        mode.getInt("height") == current.height && mode.getInt("fps").toDouble() == current.fps &&
        mode.getString("codec") == codec && mode.getJSONObject("mediaProfile").getString("kind") == current.mediaProfile }
    // Preserve the proven current mode and low-workload recovery combinations.
    // This only selects from admitted modes; it never inserts a failed probe.
    val others = ranked.filterNot(exact::contains)
    return exact + others.take(96 - exact.size) + others.takeLast(32)
}

internal fun currentHostVideoTarget(mode: JSONObject): VideoTarget {
    val mime = StreamCodec.hostMime(mode.getString("codec"))
    val width = mode.getInt("width"); val height = mode.getInt("height"); val fps = mode.getInt("fps")
    require(width in 2..3840 && height in 2..2160 && width % 2 == 0 && height % 2 == 0 && fps in 15..360) {
        uiText(R.string.stream_invalid_host_mode)
    }
    val profile = mode.getJSONObject("mediaProfile")
    require(profile.getInt("version") == 1) { uiText(R.string.stream_invalid_color_version) }
    return VideoTarget(mime, width, height, fps, 1, profile.getString("kind"))
}

/** Preserve the source's negotiated user policy when a fresh hardware probe adds formats. */
internal fun intersectReceiverVideoCapabilities(allowed: JSONObject, actual: JSONObject,
    target: VideoTarget): JSONObject {
    fun key(mode: JSONObject) = listOf(mode.getString("codec"), mode.getInt("width"), mode.getInt("height"),
        mode.getInt("fps"), mode.getJSONObject("mediaProfile").getInt("version"),
        mode.getJSONObject("mediaProfile").getString("kind"))
    val requested = allowed.getJSONArray("modes")
    val permitted = (0 until requested.length()).map { key(requested.getJSONObject(it)) }.toSet()
    val current = actual.getJSONArray("modes")
    val modes = (0 until current.length()).map { current.getJSONObject(it) }.filter { key(it) in permitted }
    val codec = target.codec?.wire ?: error(uiText(R.string.stream_invalid_codec))
    check(target.denominator > 0 && target.numerator % target.denominator == 0 && modes.any {
        key(it) == listOf(codec, target.width, target.height, target.numerator / target.denominator, 1, target.mediaProfile)
    }) { uiText(R.string.stream_unsupported_negotiated_mode) }
    return JSONObject(actual.toString()).put("modes", JSONArray(modes))
        .put("hdrDisplay", actual.getBoolean("hdrDisplay") && allowed.getBoolean("hdrDisplay"))
}

private fun receiverDisplaySupportsHdr(context: Context): Boolean {
    val display = context.getSystemService(DisplayManager::class.java).getDisplay(Display.DEFAULT_DISPLAY) ?: return false
    val types = if (Build.VERSION.SDK_INT >= 34) {
        display.mode.supportedHdrTypes
    } else {
        @Suppress("DEPRECATION")
        display.hdrCapabilities?.supportedHdrTypes ?: return false
    }
    return Display.HdrCapabilities.HDR_TYPE_HDR10 in types
}

internal fun receiverSupportsHdr10(mime: String, capabilities: MediaCodecInfo.CodecCapabilities): Boolean =
    capabilities.profileLevels.any {
        when (mime) {
            "video/hevc" -> it.profile == MediaCodecInfo.CodecProfileLevel.HEVCProfileMain10 ||
                it.profile == MediaCodecInfo.CodecProfileLevel.HEVCProfileMain10HDR10
            "video/av01" -> it.profile == MediaCodecInfo.CodecProfileLevel.AV1ProfileMain10 ||
                it.profile == MediaCodecInfo.CodecProfileLevel.AV1ProfileMain10HDR10
            else -> false
        }
    }

/** Query the selected decoder at the exact rational cadence; never round it into a wire mode. */
internal fun receiverSupportsExactTarget(context: Context, target: VideoTarget, decoder: MediaCodecInfo): Boolean {
    if (decoder.isEncoder || target.mime !in decoder.supportedTypes || target.width !in 1..3840 ||
        target.height !in 1..2160 || target.denominator <= 0 || !target.fps.isFinite() || target.fps <= 0.0 || target.fps > 360.0) return false
    val capabilities = try { decoder.getCapabilitiesForType(target.mime) } catch (_: IllegalArgumentException) { return false }
    if (capabilities.videoCapabilities?.areSizeAndRateSupported(target.width, target.height, target.fps) != true) return false
    return when (target.mediaProfile) {
        SDR_PROFILE -> target.codec != null
        HDR_PROFILE -> target.codec?.supportsHdr10Profile == true &&
            receiverDisplaySupportsHdr(context) && receiverSupportsHdr10(target.mime, capabilities)
        else -> false
    }
}
