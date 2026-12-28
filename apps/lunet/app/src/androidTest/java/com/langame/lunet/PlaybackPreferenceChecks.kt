package com.langame.lunet

import org.json.JSONArray
import org.json.JSONObject

internal fun verifyHostPlaybackPreferences(test: android.app.Instrumentation, activity: android.app.Activity) {
    val name = "instrumentation.playback." + java.util.UUID.randomUUID()
    val context = object : android.content.ContextWrapper(activity) {
        override fun getSharedPreferences(key: String, mode: Int) =
            super.getSharedPreferences(if (key == "playback") name else key, mode)
    }
    try {
        val old = context.getSharedPreferences("playback", 0)
        old.edit().putInt("resolution", 3).putInt("fps", 144).putInt("bitrate", 80).apply()
        val first = PlaybackPreferences(context, "a")
        val second = PlaybackPreferences(context, "b")
        val inherited = StreamQuality(3, 144, 80)
        check(first.quality == inherited && second.quality == inherited)
        test.onMainChecked("Choose a per-host resolution") { first.show(activity) {} }
        clickLunetDialog(test, "分辨率")
        clickLunetDialog(test, "1280 × 720")
        check(second.quality == inherited && PlaybackPreferences(context).quality == inherited)
        old.edit().putInt("fps", 30).apply()
        val saved = PlaybackPreferences(context, "a").quality
        check(saved.size == (1280 to 720) && saved.fps == 144 && saved.mbps == 80)
        check(old.getString("host.a.codec", null) == "auto" && old.getString("host.a.color", null) == "auto")
        first.forgetHost()
        check(first.quality == second.quality && second.quality.fps == 30)
    } finally { activity.deleteSharedPreferences(name) }

    val request = JSONObject("""{"maxWidth":2560,"maxHeight":1440,"maxFps":60,"maxBitrateBps":40000000}""")
    val offer = JSONObject("""{"width":1920,"height":1080,"fps":60,"bitrateBps":40000000,"adjustmentReason":null}""")
    check(playbackAdjustment(request, offer).contains("未达到"))
    offer.put("adjustmentReason", "主机分辨率上限 1920×1080")
    check(playbackAdjustment(request, offer) == "主机分辨率上限 1920×1080")
    offer.put("width", 2560).put("height", 1440)
    check(playbackAdjustment(request, offer).isEmpty())
}

/** Product format selections use reported combinations, independent of the device's codecs. */
internal fun verifyPlaybackPreferences() {
    fun mode(codec: String, profile: String, fps: Int) = ReceiverMode(1920, 1080, fps, codec, profile, true)
    val modes = listOf(mode("h264", SDR_PROFILE, 120), mode("h265", SDR_PROFILE, 60), mode("h265", HDR_PROFILE, 30))
    check(selectPlaybackFormats(modes, "auto", "auto").size == 3)
    check(selectPlaybackFormats(modes, "auto", "sdr").size == 2)
    val hdr = selectPlaybackFormats(modes, "h265", "hdr")
    check(hdr.single().fps == 30)
    check(selectPlaybackFormats(modes, "h264", "hdr").isEmpty())
    check(selectPlaybackFormats(modes, "av1", "auto").isEmpty())
    check(modes.size == 3) { "A preference removed actual device capabilities" }

    val current = VideoTarget("video/avc", 3812, 2160, 57, 1, SDR_PROFILE)
    val exact = Triple(3812, 2160, 57)
    check(receiverVideoCandidates(3840, 2160, 60, current).first() == exact)
    check(receiverVideoCandidates(3840, 2160, 60, current).count { it == exact } == 1)
    check(exact !in receiverVideoCandidates(1920, 1080, 60, current))
    check(exact !in receiverVideoCandidates(3840, 2160, 30, current))
    check(Triple(3811, 2160, 57) !in receiverVideoCandidates(3840, 2160, 60, current.copy(width = 3811)))
    val host = JSONObject().put("width", 3812).put("height", 2160).put("fps", 57).put("codec", "h264")
        .put("mediaProfile", JSONObject().put("version", 1).put("kind", SDR_PROFILE))
    check(currentHostVideoTarget(host) == current)
    check(runCatching { currentHostVideoTarget(JSONObject(host.toString()).put("width", 4096)) }.isFailure)
    check(runCatching { currentHostVideoTarget(JSONObject(host.toString()).put("fps", 361)) }.isFailure)
    // The exact proven mode must survive the finite list's high/low selection,
    // including when its workload is neither one of the highest nor lowest.
    val admitted = (15..174).map { mode("h264", SDR_PROFILE, it).wire().put("width", 3840).put("height", 2160) }
    val bounded = boundedReceiverVideoModes(admitted + host, current)
    check(bounded.size == 128 && host in bounded)
    check(host !in boundedReceiverVideoModes(admitted, current)) { "A failed decoder probe was invented by selection" }
    val probed = ReceiverVideoProbe(bounded.map { mode("h264", SDR_PROFILE, it.getInt("fps")) }, false)
    check(runCatching { probed.capabilities(current, "h265", "auto") }.isFailure) { "Query overrode the chosen codec" }
    check(runCatching { probed.capabilities(current, "auto", "hdr") }.isFailure) { "Query overrode the chosen color profile" }
}

/** Exact codec capability queries, not decoded-frame or network evidence. */
internal fun verifyReceiverCurrentModeProbes(context: android.content.Context): String {
    val evidence = StringBuilder()
    val decoders = android.media.MediaCodecList(android.media.MediaCodecList.REGULAR_CODECS).codecInfos.filter { !it.isEncoder }
    for (rate in listOf(57, 360)) {
        val current = VideoTarget("video/avc", 3812, 2160, rate, 1, SDR_PROFILE)
        val expected = decoders.filter { "video/avc" in it.supportedTypes }.any {
            it.getCapabilitiesForType("video/avc").videoCapabilities?.areSizeAndRateSupported(3812, 2160, rate.toDouble()) == true
        }
        fun probe(maxFps: Int) = probeReceiverVideo(context, receiverVideoCandidates(3840, 2160, maxFps, current))
            .capabilities(current, "h264", "sdr").getJSONArray("modes")
        val actual = probe(360)
        fun matches(mode: JSONObject) = mode.getString("codec") == "h264" && mode.getInt("width") == 3812 &&
            mode.getInt("height") == 2160 && mode.getInt("fps") == rate && mode.getJSONObject("mediaProfile").getString("kind") == SDR_PROFILE
        check((0 until actual.length()).any { matches(actual.getJSONObject(it)) } == expected) {
            "Current host mode did not follow the real MediaCodec exact size/rate admission"
        }
        val limited = probe(30)
        check((0 until limited.length()).none { matches(limited.getJSONObject(it)) })
        evidence.append("MediaCodec exact 3812x2160@$rate: supported=$expected; admittedModes=${actual.length()}; userMaxFps30 rejected=true\n")
    }
    for ((numerator, denominator) in listOf(60_000 to 1001, 10 to 1, 1 to 2)) {
        val exact = VideoTarget("video/avc", 1920, 1080, numerator, denominator, SDR_PROFILE)
        val expected = decoders.filter { "video/avc" in it.supportedTypes }.filter {
            it.getCapabilitiesForType("video/avc").videoCapabilities?.areSizeAndRateSupported(1920, 1080, numerator.toDouble() / denominator) == true
        }.map { it.name }.toSet()
        val admitted = decoders.filter { receiverSupportsExactTarget(context, exact, it) }.map { it.name }.toSet()
        check(admitted == expected) { "Static target did not use its exact rational cadence in MediaCodec admission" }
        check(decoders.none { receiverSupportsExactTarget(context, exact.copy(numerator = 361, denominator = 1), it) })
        check(decoders.none { receiverSupportsExactTarget(context, exact.copy(mediaProfile = HDR_PROFILE), it) }) {
            "H.264 exact-target admission accepted an incompatible HDR10 profile"
        }
        evidence.append("MediaCodec static exact 1920x1080@$numerator/$denominator: decoders=${admitted.sorted()}; invalidRate/H264HDR rejected=true\n")
    }
    return evidence.toString()
}

/** Exercise the recovery selector; replace only the Activity's network submission. */
internal fun verifyRecoveryPreservesUserCapabilities() {
    fun mode(codec: String, profile: String, width: Int, height: Int, fps: Int) = JSONObject()
        .put("width", width).put("height", height).put("fps", fps).put("codec", codec)
        .put("mediaProfile", JSONObject().put("version", 1).put("kind", profile))
    fun caps(vararg modes: JSONObject) = JSONObject().put("hdrDisplay", true).put("modes", JSONArray(modes.toList()))
    val targetMode = mode("h264", SDR_PROFILE, 1920, 1080, 30)
    val lower = mode("h264", SDR_PROFILE, 1280, 720, 30)
    val allowed = caps(targetMode, lower).put("hdrDisplay", false)
    val actual = caps(targetMode, lower, mode("h265", SDR_PROFILE, 1280, 720, 30),
        mode("h265", HDR_PROFILE, 1280, 720, 30), mode("h264", SDR_PROFILE, 2560, 1440, 30),
        mode("h264", SDR_PROFILE, 1280, 720, 60))
    val configured = JSONObject().put("serverEndpoint", "127.0.0.1:4443").put("hostCertificateFingerprint", "fixture")
        .put("subscriberId", "fixture").put("clientCertificateDer", "AA==").put("clientPrivateKeyPkcs8Der", "AA==")
        .put("videoSessionId", "1").put("width", 1920).put("height", 1080).put("fpsNumerator", 30)
        .put("fpsDenominator", 1).put("mime", "video/avc").put("downloadLimitBps", 20_000_000L)
        .put("bitrateBps", 10_000_000L).put("videoCapabilities", allowed)
    NearbyGrant.parse(configured.toString().toByteArray()).use { grant ->
        val source = NearbyPlaybackSource(grant)
        val sent = java.util.concurrent.ArrayBlockingQueue<JSONObject>(1)
        val admitted = checkNotNull(source.admittedVideoCapabilities(true) { actual })
        check(admitted.getJSONArray("modes").length() == 2 && !admitted.getBoolean("hdrDisplay"))
        VideoModeRecovery(admitted, source.bitrateBps) { check(sent.offer(it)) }.let { recovery ->
            val target = requireNotNull(source.target)
            check(!recovery.request(target.copy(mime = "video/unknown"), true, 1L)) { "Unknown codec entered format recovery" }
            check(!recovery.request(target, true, 1L)) { "H.264/SDR preference was bypassed to recover into HEVC/HDR" }
            check(sent.isEmpty()) { "Rejected format change reached the control transport" }
            check(recovery.request(target, false, 2L))
            val request = checkNotNull(sent.poll(5, java.util.concurrent.TimeUnit.SECONDS)) { "Recovery was not submitted" }
            check(request.getInt("maxWidth") == 1920 && request.getInt("maxHeight") == 1080 && request.getInt("maxFps") == 30)
            check(request.getLong("maxBitrateBps") == 10_000_000L) { "Recovery increased the admitted bitrate" }
            val selected = request.getJSONObject("videoCapabilities").getJSONArray("modes")
            check(selected.length() == 1 && selected.getJSONObject(0).getInt("width") == 1280)
            check(selected.getJSONObject(0).getInt("height") == 720 && selected.getJSONObject(0).getInt("fps") == 30)
            check(selected.getJSONObject(0).getString("codec") == "h264" &&
                selected.getJSONObject(0).getJSONObject("mediaProfile").getString("kind") == SDR_PROFILE)
            check(request.getJSONArray("codecs").length() == 1 && request.getJSONArray("codecs").getString(0) == "h264")
        }
        check(runCatching { source.admittedVideoCapabilities(true) { caps(lower) } }.isFailure) { "Missing current decoder support was invented" }
        val wrongVersion = JSONObject(targetMode.toString()).put("mediaProfile", JSONObject().put("version", 2).put("kind", SDR_PROFILE))
        check(runCatching { source.admittedVideoCapabilities(true) { caps(wrongVersion, lower) } }.isFailure)
    }
    val missing = JSONObject(configured.toString()).apply { remove("videoCapabilities") }
    for ((numerator, denominator) in listOf(30 to 1, 60_000 to 1001, 10 to 1, 1 to 2)) {
        val grantBytes = JSONObject(missing.toString()).put("fpsNumerator", numerator).put("fpsDenominator", denominator)
            .toString().toByteArray()
        NearbyGrant.parse(grantBytes).use { grant ->
            val source = NearbyPlaybackSource(grant)
            val admitted = source.admittedVideoCapabilities(true) { error("Exact static target was converted to an integer inventory") }
            check(admitted == null) { "Static grant permitted automatic video mode recovery" }
            val target = requireNotNull(source.target)
            check(target.numerator == numerator && target.denominator == denominator)
            val frame = CompressedFrame(byteArrayOf(1), byteArrayOf(1), 91_000, true, 1,
                target.mime, target.width, target.height, 1_000_000L * denominator / numerator, target.mediaProfile)
            for (generation in listOf(1L, 2L)) {
                check(target.forStreamConfiguration(frame.copy(configurationGeneration = generation), false) === target)
                check(target.forStreamConfiguration(frame.copy(durationUs = frame.durationUs + 1), false) === target)
            }
            for (wrong in listOf(frame.copy(durationUs = frame.durationUs + 2), frame.copy(width = 1280),
                frame.copy(mime = "video/hevc"), frame.copy(mediaProfile = HDR_PROFILE))) {
                check(runCatching { target.forStreamConfiguration(wrong, false) }.isFailure)
            }
            val negotiated = frame.copy(width = 1280, height = 720, durationUs = 33_333)
            check(target.forStreamConfiguration(negotiated, true) == VideoTarget("video/avc", 1280, 720, 30, 1))
            check(runCatching { source.admittedVideoCapabilities(false) { actual } }.isFailure) {
                "Exact static target with failed decoder/display probe was accepted"
            }
        }
    }
    val hdrStatic = JSONObject(missing.toString()).put("mime", "video/hevc").put("fpsNumerator", 60_000)
        .put("fpsDenominator", 1001).put("mediaProfile", JSONObject().put("version", 1).put("kind", HDR_PROFILE))
    NearbyGrant.parse(hdrStatic.toString().toByteArray()).use { grant ->
        check(grant.admittedVideoCapabilities(true) { error("Static HDR should not synthesize integer modes") } == null)
        val target = requireNotNull(grant.target)
        check(target.hdr && target.numerator == 60_000 && target.denominator == 1001)
        val frame = CompressedFrame(byteArrayOf(1), byteArrayOf(1), 91_000, true, 1,
            target.mime, target.width, target.height, 16_683, target.mediaProfile)
        check(target.forStreamConfiguration(frame, false) === target)
        check(runCatching { target.forStreamConfiguration(frame.copy(mediaProfile = SDR_PROFILE), false) }.isFailure)
        check(runCatching { grant.admittedVideoCapabilities(false) { actual } }.isFailure)
    }
    NearbyGrant.parse(JSONObject(missing.toString()).put("interactivePairing", true).toString().toByteArray()).use { grant ->
        check(runCatching { grant.admittedVideoCapabilities(true) { actual } }.isFailure) { "Unnegotiated interactive grant acquired capabilities" }
    }
    val host = VideoTarget("video/avc", 3812, 2160, 57, 1, SDR_PROFILE)
    val exact = mode("h264", SDR_PROFILE, 3812, 2160, 57)
    check(intersectReceiverVideoCapabilities(caps(exact), caps(exact), host).getJSONArray("modes").length() == 1)
    check(runCatching { intersectReceiverVideoCapabilities(allowed, caps(exact), host) }.isFailure) {
        "Current host mode overrode the user's maximum dimensions/FPS"
    }
}
