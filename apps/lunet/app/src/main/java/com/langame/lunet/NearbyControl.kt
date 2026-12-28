package com.langame.lunet

import android.os.Build
import org.json.JSONObject

internal data class DiscoveredHost(val name: String, val endpoint: String, val fingerprint: String)

/** LAN discovery, QR and pasted addresses all use certificate pinning and host approval. */
internal object NearbyControl {
    val clientName: String get() = "Lunet · ${Build.MODEL}".filterNot(Char::isISOControl).take(64)
    private fun transportFingerprint(host: DiscoveredHost) = "sha256:${host.fingerprint.removePrefix("sha256:").lowercase()}"

    fun call(request: JSONObject): JSONObject = JSONObject(exchange(request))

    private fun exchange(request: JSONObject): String {
        val bytes = request.toString().toByteArray(Charsets.UTF_8)
        val response = try {
            NativeBridge.nearbyControl(bytes)
        } catch (failure: IllegalStateException) {
            // The JNI control channel reports the same timeout during pairing and reconnect.
            if (failure.message != "transport timed out") throw failure
            throw IllegalStateException(uiText(R.string.stream_connection_timeout), failure)
        } finally { bytes.fill(0) }
        return try { response.toString(Charsets.UTF_8) } finally { response.fill(0) }
    }

    fun request(operation: String, host: DiscoveredHost, identity: JSONObject): JSONObject =
        JSONObject().put("operation", operation).put("endpoint", host.endpoint)
            .put("fingerprint", host.fingerprint).put("identity", identity).put("clientName", clientName)

    fun pairedIdentity(host: DiscoveredHost, identity: JSONObject): ByteArray =
        JSONObject().put("serverEndpoint", host.endpoint).put("hostCertificateFingerprint", transportFingerprint(host))
            .put("subscriberId", identity.getString("clientDeviceId"))
            .put("clientCertificateDer", identity.getString("clientCertificateDer"))
            .put("clientPrivateKeyPkcs8Der", identity.getString("clientPrivateKeyPkcs8Der"))
            .put("interactivePairing", true).toString().toByteArray(Charsets.UTF_8)

    fun activeGrant(host: DiscoveredHost, identity: JSONObject, profile: JSONObject): ByteArray {
        val accepted = call(request("active", host, identity).put("profile", profile))
        val mime = StreamCodec.hostMime(accepted.getString("codec"))
        return JSONObject().put("serverEndpoint", host.endpoint).put("hostCertificateFingerprint", transportFingerprint(host))
            .put("subscriberId", identity.getString("clientDeviceId"))
            .put("clientCertificateDer", identity.getString("clientCertificateDer"))
            .put("clientPrivateKeyPkcs8Der", identity.getString("clientPrivateKeyPkcs8Der"))
            .put("videoSessionId", accepted.getString("videoSessionId"))
            .put("width", accepted.getInt("width")).put("height", accepted.getInt("height"))
            .put("fpsNumerator", accepted.getInt("fps")).put("fpsDenominator", 1).put("mime", mime)
            .put("mediaProfile", accepted.getJSONObject("mediaProfile"))
            .put("videoCapabilities", profile.getJSONObject("videoCapabilities"))
            .put("downloadLimitBps", profile.getLong("maxBitrateBps"))
            .put("interactivePairing", true).put("bitrateBps", accepted.getLong("bitrateBps"))
            .put("adjustmentReason", playbackAdjustment(profile, accepted))
            .put("inputCapabilities", JSONObject().put("version", 1)
                .put("allowGamepadInput", accepted.getBoolean("allowGamepadInput"))
                .put("allowKeyboardMouseInput", accepted.getBoolean("allowKeyboardMouseInput")))
            .apply { if (accepted.getBoolean("audioEnabled")) put("audioSessionId", accepted.getString("audioSessionId")) }
            .toString().toByteArray(Charsets.UTF_8)
    }

    fun currentVideoMode(host: DiscoveredHost, identity: JSONObject): JSONObject =
        call(request("currentVideoMode", host, identity))
}

/** Older hosts reply without a reason when their startup limit wins. Compare the
 * actual offer with the submitted request (including any session-only trial). */
internal fun playbackAdjustment(request: JSONObject, accepted: JSONObject): String {
    val limited = accepted.getInt("width") < request.getInt("maxWidth") ||
        accepted.getInt("height") < request.getInt("maxHeight") ||
        accepted.getInt("fps") < request.getInt("maxFps") ||
        accepted.getLong("bitrateBps") < request.getLong("maxBitrateBps")
    if (!limited) return ""
    return (accepted.opt("adjustmentReason") as? String)?.trim()?.takeIf { it.isNotEmpty() && it != "null" }
        ?: uiText(R.string.stream_quality_reduced)
}
