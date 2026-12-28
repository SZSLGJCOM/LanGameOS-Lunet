package com.langame.lunet

import org.json.JSONArray
import org.json.JSONObject

/** Decoder and user changes share the Activity's asynchronous negotiation and session handoff. */
internal class VideoModeRecovery(private val admitted: JSONObject, bitrateBps: Long,
    private val submit: (JSONObject) -> Unit) {
    private data class Policy(val capabilities: JSONObject, val bitrateBps: Long)
    @Volatile private var policy = Policy(admitted, bitrateBps)
    private var requestedAt = 0L

    /** A manual format change can narrow the original subscription, but never widen it. */
    fun update(grant: NearbyGrant) {
        policy = Policy(requireNotNull(grant.admittedVideoCapabilities(true) { admitted }), grant.bitrateBps)
    }

    fun request(target: VideoTarget, avoidFormat: Boolean, now: Long): Boolean {
        if (requestedAt != 0L && now - requestedAt < 5_000_000_000L) return false
        val (capabilities, bitrateBps) = policy
        val modes = capabilities.getJSONArray("modes")
        val selected = JSONArray()
        val currentRate = target.width.toLong() * target.height * target.fps
        val currentCodec = target.codec?.wire ?: return false
        for (index in 0 until modes.length()) {
            val mode = modes.getJSONObject(index)
            val pixelRate = mode.getLong("width") * mode.getLong("height") * mode.getInt("fps")
            val differentFormat = mode.getString("codec") != currentCodec || mode.getJSONObject("mediaProfile").getString("kind") != target.mediaProfile
            if (mode.getInt("width") <= target.width && mode.getInt("height") <= target.height &&
                mode.getInt("fps") <= target.fps && if (avoidFormat) differentFormat && pixelRate <= currentRate else pixelRate < currentRate) {
                selected.put(mode)
            }
        }
        if (selected.length() == 0) return false
        val codecs = JSONArray((0 until selected.length()).map { selected.getJSONObject(it).getString("codec") }.distinct())
        val request = JSONObject().put("maxWidth", target.width).put("maxHeight", target.height)
            .put("maxFps", target.fps.toInt()).put("maxBitrateBps", bitrateBps.coerceIn(500_000L, 1_000_000_000L))
            .put("codecs", codecs).put("videoCapabilities", JSONObject().put("modes", selected)
                .put("hdrDisplay", capabilities.getBoolean("hdrDisplay")))
        requestedAt = now
        submit(request)
        return true
    }
}
