package com.langame.lunet

import org.json.JSONObject

/** android_session.rs reports these legacy status lines. Check the raw native result before translating it. */
internal fun streamStatus(raw: String): String {
    check(!raw.contains("失败") && !raw.contains("已停止")) { raw }
    return when (raw) {
        "正在连接已授权的 Nearby 主机" -> uiText(R.string.stream_nearby_connecting)
        "视频已连接" -> uiText(R.string.stream_video_connected)
        else -> raw
    }
}

/** A prepared source owns authorization; Surface playback only consumes its media session. */
internal interface PlaybackSource {
    val target: VideoTarget?
    val audioEnabled: Boolean
    val bitrateBps: Long
    val recoveryHint: String
    fun admittedVideoCapabilities(exactTargetSupported: Boolean, actual: (List<Triple<Int, Int, Int>>) -> JSONObject): JSONObject?
    fun connectConfiguredDecoder(kind: SurfaceDecoderKind, receiverCapabilities: String): Long
    fun status(handle: Long): String
    fun isRecovering(handle: Long): Boolean
    fun stop(handle: Long)
}

internal class NearbyPlaybackSource(private val grant: NearbyGrant) : PlaybackSource {
    override val target get() = grant.target
    override val audioEnabled get() = grant.audioSessionId != 0L
    override val bitrateBps get() = grant.bitrateBps
    override val recoveryHint get() = uiText(R.string.stream_recovery_hint)
    override fun admittedVideoCapabilities(exactTargetSupported: Boolean, actual: (List<Triple<Int, Int, Int>>) -> JSONObject) =
        grant.admittedVideoCapabilities(exactTargetSupported, actual)
    override fun connectConfiguredDecoder(kind: SurfaceDecoderKind, receiverCapabilities: String) =
        grant.connectConfiguredDecoder(kind, receiverCapabilities)
    override fun status(handle: Long) = PlaySessionNative.status(handle)
    override fun isRecovering(handle: Long) = false
    override fun stop(handle: Long) = PlaySessionNative.stop(handle)
}
