package com.langame.lunet

import android.content.Context
import android.net.Uri
import android.util.Base64
import org.json.JSONObject

/** Plain credentials stay in this object; GrantStore owns authenticated encrypted persistence. */
class NearbyGrant private constructor(val endpoint: String, private val fingerprint: String,
    private val subscriber: String, private val certificate: ByteArray,
    private val key: ByteArray, val sessionId: Long, val target: VideoTarget?,
    private val downloadLimit: Long, val audioSessionId: Long,
    private val inputCapabilitiesJson: String, val allowsPointer: Boolean, val allowsGamepad: Boolean,
    internal val interactivePairing: Boolean, internal val bitrateBps: Long, internal val adjustmentReason: String,
    private val videoCapabilitiesJson: String = "") : AutoCloseable {
    internal val hostId: String get() = fingerprint.removePrefix("sha256:").lowercase()
    internal fun refresh(profile: (JSONObject) -> JSONObject): ByteArray {
        val identity = synchronized(this) { JSONObject().put("clientCertificateDer", Base64.encodeToString(certificate, Base64.NO_WRAP))
            .put("clientPrivateKeyPkcs8Der", Base64.encodeToString(key, Base64.NO_WRAP)).put("clientDeviceId", subscriber) }
        // No discovery: the saved, user-entered address is the only route.
        val host = DiscoveredHost(endpoint, endpoint, fingerprint)
        val currentMode = NearbyControl.currentVideoMode(host, identity)
        return NearbyControl.activeGrant(host, identity, profile(currentMode))
    }
    internal fun admittedVideoCapabilities(exactTargetSupported: Boolean,
        actual: (List<Triple<Int, Int, Int>>) -> JSONObject): JSONObject? {
        val selected = requireNotNull(target) { uiText(R.string.stream_quality_pending) }
        check(exactTargetSupported) { uiText(R.string.stream_mode_no_longer_supported) }
        if (videoCapabilitiesJson.isEmpty()) {
            check(!interactivePairing) { uiText(R.string.stream_pairing_capabilities_missing) }
            // Static grants already authorize one exact cadence, including fractional
            // and low frame rates that cannot be represented by the stream protocol.
            // Keep the original target-only native contract; no recovery inventory.
            return null
        }
        val allowed = JSONObject(videoCapabilitiesJson)
        val modes = allowed.getJSONArray("modes")
        require(modes.length() in 1..128) { uiText(R.string.stream_grant_mode_count) }
        val candidates = (0 until modes.length()).map { index ->
            val mode = currentHostVideoTarget(modes.getJSONObject(index))
            Triple(mode.width, mode.height, mode.numerator)
        }.distinct()
        return intersectReceiverVideoCapabilities(allowed, actual(candidates), selected)
    }
    @Synchronized internal fun connectConfiguredDecoder(kind: SurfaceDecoderKind, receiverCapabilities: String = videoCapabilitiesJson): Long {
        val target = requireNotNull(target) { uiText(R.string.stream_quality_pending) }
        val spec = JSONObject().put("kind", "pcStream").put("endpoint", endpoint)
            .put("hostFingerprint", fingerprint).put("subscriberId", subscriber)
            .put("mime", target.mime).put("mediaProfile", target.mediaProfile)
            .put("videoSessionId", sessionId.toULong().toString())
            .put("width", target.width).put("height", target.height)
            .put("fpsNumerator", target.numerator).put("fpsDenominator", target.denominator)
            .put("downloadLimitBps", downloadLimit).put("decoderKind", kind.nativeValue)
        if (audioSessionId != 0L) spec.put("audioSessionId", audioSessionId.toULong().toString())
        if (inputCapabilitiesJson.isNotEmpty()) spec.put("inputCapabilities", JSONObject(inputCapabilitiesJson))
        if (receiverCapabilities.isNotEmpty()) spec.put("receiverModes", JSONObject(receiverCapabilities))
        return PlaySessionNative.start(spec.toString(), arrayOf(certificate, key), null)
    }
    @Synchronized override fun close() { key.fill(0); certificate.fill(0) }

    companion object {
        fun read(context: Context, uri: Uri): NearbyGrant {
            val bytes = readBytes(context, uri)
            return try { parse(bytes) } finally { bytes.fill(0) }
        }

        internal fun readBytes(context: Context, uri: Uri): ByteArray {
            return requireNotNull(context.contentResolver.openInputStream(uri)).use { input ->
                val buffer = ByteArray(131_073)
                var count = 0
                while (count < buffer.size) {
                    val read = input.read(buffer, count, buffer.size - count)
                    if (read < 0) break
                    count += read
                }
                try {
                    require(count <= 131_072) { uiText(R.string.stream_grant_too_large) }
                    buffer.copyOf(count)
                } finally { buffer.fill(0) }
            }
        }

        internal fun parse(bytes: ByteArray): NearbyGrant {
            require(bytes.size <= 131_072) { uiText(R.string.stream_grant_too_large) }
            val json = JSONObject(bytes.toString(Charsets.UTF_8))
            val pairingFields = setOf("serverEndpoint", "hostCertificateFingerprint", "subscriberId",
                "clientCertificateDer", "clientPrivateKeyPkcs8Der", "interactivePairing")
            if (!json.has("videoSessionId")) {
                require(json.keys().asSequence().toSet() == pairingFields && json.get("interactivePairing") == true) { uiText(R.string.stream_saved_identity_invalid) }
                return NearbyGrant(json.getString("serverEndpoint"), json.getString("hostCertificateFingerprint"),
                    json.getString("subscriberId"), Base64.decode(json.getString("clientCertificateDer"), Base64.NO_WRAP),
                    Base64.decode(json.getString("clientPrivateKeyPkcs8Der"), Base64.NO_WRAP),
                    0, null, 0, 0, "", false, false, true, 0, "")
            }
            val fields = setOf("serverEndpoint", "hostCertificateFingerprint", "subscriberId",
                "clientCertificateDer", "clientPrivateKeyPkcs8Der",
                "videoSessionId", "width", "height", "fpsNumerator", "fpsDenominator", "mime", "downloadLimitBps")
            val actualFields = json.keys().asSequence().toSet()
            require(actualFields.containsAll(fields) && (actualFields - fields - setOf("audioSessionId", "inputCapabilities",
                "interactivePairing", "bitrateBps", "adjustmentReason", "mediaProfile", "videoCapabilities")).isEmpty()) {
                uiText(R.string.stream_grant_fields_invalid)
            }
            val input = if (json.has("inputCapabilities")) json.getJSONObject("inputCapabilities").also {
                require(it.keys().asSequence().toSet() == setOf("version", "allowGamepadInput", "allowKeyboardMouseInput") &&
                    it.get("version") == 1 && it.get("allowGamepadInput") is Boolean &&
                    it.get("allowKeyboardMouseInput") is Boolean) { uiText(R.string.stream_grant_permissions_unsupported) }
            } else null
            fun positive(name: String) = json.getLong(name).also { require(it > 0) { uiText(R.string.stream_positive_integer_required, name) } }
            val width = positive("width"); val height = positive("height")
            val n = positive("fpsNumerator"); val d = positive("fpsDenominator")
            require(width <= 3840 && height <= 2160 && n <= Int.MAX_VALUE && d <= Int.MAX_VALUE && n.toDouble() / d <= 360)
            val mime = json.getString("mime")
            require(StreamCodec.fromMime(mime) != null)
            return NearbyGrant(json.getString("serverEndpoint"), json.getString("hostCertificateFingerprint"),
                json.getString("subscriberId"),
                Base64.decode(json.getString("clientCertificateDer"), Base64.NO_WRAP),
                Base64.decode(json.getString("clientPrivateKeyPkcs8Der"), Base64.NO_WRAP),
                requireNotNull(json.getString("videoSessionId").toULongOrNull()) { uiText(R.string.stream_video_id_invalid) }
                    .also { require(it != 0uL) }.toLong(),
                VideoTarget(mime, width.toInt(), height.toInt(), n.toInt(), d.toInt(),
                    json.optJSONObject("mediaProfile")?.getString("kind") ?: SDR_PROFILE),
                json.getLong("downloadLimitBps").also { require(it >= 0) },
                if (json.has("audioSessionId")) requireNotNull(json.getString("audioSessionId").toULongOrNull())
                    .also { require(it != 0uL) }.toLong() else 0L,
                input?.toString() ?: "", input?.getBoolean("allowKeyboardMouseInput") == true,
                input?.getBoolean("allowGamepadInput") == true,
                json.optBoolean("interactivePairing", false), json.optLong("bitrateBps", 0),
                (json.opt("adjustmentReason") as? String)?.takeUnless { it == "null" }.orEmpty(),
                json.optJSONObject("videoCapabilities")?.toString() ?: "")
        }
    }
}
