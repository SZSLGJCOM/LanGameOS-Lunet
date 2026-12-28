package com.langame.lunet

import android.media.MediaCodecInfo
import android.media.MediaFormat
import kotlin.math.abs

/** The host uses wire IDs. Android selects decoders by MIME type. */
internal enum class StreamCodec(
    val wire: String,
    val mime: String,
    val label: String,
    val settingLabel: String = label,
) {
    H264("h264", MediaFormat.MIMETYPE_VIDEO_AVC, "H.264"),
    H265("h265", MediaFormat.MIMETYPE_VIDEO_HEVC, "H.265", "HEVC"),
    AV1("av1", MediaFormat.MIMETYPE_VIDEO_AV1, "AV1");

    val supportsHdr10Profile get() = this == H265 || this == AV1

    companion object {
        fun fromWire(value: String) = entries.firstOrNull { it.wire == value }
        fun fromMime(value: String) = entries.firstOrNull { it.mime == value }
        fun hostMime(codec: String) = fromWire(codec)?.mime ?: error(uiText(R.string.video_host_codec_invalid))
    }
}

data class VideoTarget(val mime: String, val width: Int, val height: Int,
    val numerator: Int, val denominator: Int, val mediaProfile: String = SDR_PROFILE) {
    internal val codec get() = StreamCodec.fromMime(mime)
    val hdr: Boolean get() = mediaProfile == HDR_PROFILE || mediaProfile == HDR444_PROFILE
    val yuv444: Boolean get() = mediaProfile == HDR444_PROFILE || mediaProfile == "sdr8_bt709_limited_444"
    val fps: Double get() = numerator.toDouble() / denominator
    val label: String get() = "$width × $height · ${"%.3f".format(fps)} fps · ${codec?.label ?: mime} · ${if (hdr) "HDR10" else "SDR"}${if (yuv444) " · 4:4:4" else ""}"

    companion object {
        fun from(format: MediaFormat): VideoTarget {
            val mime = requireNotNull(format.getString(MediaFormat.KEY_MIME))
            require(StreamCodec.fromMime(mime) != null) { uiText(R.string.video_codec_unsupported) }
            val width = format.getInteger(MediaFormat.KEY_WIDTH)
            val height = format.getInteger(MediaFormat.KEY_HEIGHT)
            require(width in 1..3840 && height in 1..2160) { uiText(R.string.video_exceeds_4k) }
            val fps = format.getNumber(MediaFormat.KEY_FRAME_RATE)?.toDouble()
                ?: error(uiText(R.string.video_fps_missing))
            require(fps.isFinite() && fps in 1.0..360.0) { uiText(R.string.video_fps_unsupported) }
            val fractional = listOf(24_000, 30_000, 60_000, 120_000, 240_000)
                .firstOrNull { abs(it / 1001.0 - fps) < 0.002 }
            return if (fractional != null) VideoTarget(mime, width, height, fractional, 1001)
                else VideoTarget(mime, width, height, (fps * 1000).toInt(), 1000)
        }
    }
}

/** A target-only grant keeps its exact cadence through first-frame and decoder recovery.
 * Integer mode changes require the separately negotiated receiver inventory. */
internal fun VideoTarget.forStreamConfiguration(frame: CompressedFrame, negotiatedModes: Boolean): VideoTarget {
    require(frame.durationUs > 0) { uiText(R.string.video_frame_duration_invalid) }
    if (!negotiatedModes) {
        require(numerator > 0 && denominator > 0)
        val periodUs = 1_000_000L * denominator / numerator
        check(frame.mime == mime && frame.width == width && frame.height == height &&
            frame.mediaProfile == mediaProfile && abs(frame.durationUs - periodUs) <= 1) {
            uiText(R.string.video_exact_target_mismatch)
        }
        return this
    }
    return VideoTarget(frame.mime, frame.width, frame.height,
        ((1_000_000 + frame.durationUs / 2) / frame.durationUs).toInt(), 1, frame.mediaProfile)
}

internal fun supportsSdrProbe(format: MediaFormat): Boolean {
    val transfer = format.getInteger(MediaFormat.KEY_COLOR_TRANSFER, MediaFormat.COLOR_TRANSFER_SDR_VIDEO)
    if (transfer != MediaFormat.COLOR_TRANSFER_SDR_VIDEO) return false
    val profile = format.getInteger(MediaFormat.KEY_PROFILE, -1)
    return when (format.getString(MediaFormat.KEY_MIME)) {
        "video/avc" -> profile in setOf(MediaCodecInfo.CodecProfileLevel.AVCProfileBaseline,
            MediaCodecInfo.CodecProfileLevel.AVCProfileConstrainedBaseline,
            MediaCodecInfo.CodecProfileLevel.AVCProfileMain, MediaCodecInfo.CodecProfileLevel.AVCProfileHigh,
            MediaCodecInfo.CodecProfileLevel.AVCProfileConstrainedHigh)
        "video/hevc" -> profile == MediaCodecInfo.CodecProfileLevel.HEVCProfileMain
        "video/av01" -> profile == MediaCodecInfo.CodecProfileLevel.AV1ProfileMain8
        else -> false
    }
}
