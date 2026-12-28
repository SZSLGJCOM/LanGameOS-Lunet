package com.langame.lunet

import android.hardware.DataSpace
import android.os.Build

/** OES has already converted YUV to RGB, but preserves its transfer function. The shader
 * converts to sRGB once; a verified GL_LINEAR attachment preserves those encoded bytes and
 * the native window tags every queued buffer as sRGB. No gamut or HDR conversion occurs. */
internal enum class VideoEnhancementTransfer(val shaderValue: Int) { SRGB(0), SMPTE_170M(1), LINEAR(2) }

internal fun requireEnhancementColorApi(api: Int) {
    require(api >= 33) { uiText(R.string.video_android_requirement) }
}

internal fun enhancementTransfer(dataSpace: Int): VideoEnhancementTransfer {
    if (Build.VERSION.SDK_INT < 33) error(uiText(R.string.video_color_unavailable))
    // HAL graphics/common/1.1 requires these exact legacy dataspaces to be interpreted
    // as their modern counterparts for colorimetric mapping, without re-saturation.
    // Actual MediaCodec frames can still carry 0x104 on current Android versions.
    val normalized = when (dataSpace) {
        0x104 -> DataSpace.DATASPACE_BT709
        0x201 -> DataSpace.DATASPACE_SRGB
        0x200 -> DataSpace.DATASPACE_SRGB_LINEAR
        else -> dataSpace
    }
    require(DataSpace.getStandard(normalized) == DataSpace.STANDARD_BT709) {
        uiText(R.string.video_gamut_unsupported, dataSpace)
    }
    return when (DataSpace.getTransfer(normalized)) {
        DataSpace.TRANSFER_SRGB -> VideoEnhancementTransfer.SRGB
        DataSpace.TRANSFER_SMPTE_170M -> VideoEnhancementTransfer.SMPTE_170M
        DataSpace.TRANSFER_LINEAR -> VideoEnhancementTransfer.LINEAR
        else -> error(uiText(R.string.video_transfer_unsupported, dataSpace))
    }
}

// GLSL scalar branches avoid evaluating the fractional power of negative values below
// the linear segment. These are inverse transfer functions, not HDR tone mapping.
internal const val ENHANCEMENT_SRGB_GLSL = """
    uniform int sourceTransfer;
    float enhancementLinearChannel(float c) {
        if (sourceTransfer == 2) return c;
        if (sourceTransfer == 1) {
            return c < 0.081 ? c / 4.5 : pow((c + 0.099) / 1.099, 1.0 / 0.45);
        }
        return c <= 0.04045 ? c / 12.92 : pow((c + 0.055) / 1.055, 2.4);
    }
    float enhancementSrgbChannel(float c) {
        float linear = enhancementLinearChannel(c);
        return linear <= 0.0031308 ? linear * 12.92 : 1.055 * pow(linear, 1.0 / 2.4) - 0.055;
    }
    vec3 enhancementSrgb(vec3 c) {
        return vec3(enhancementSrgbChannel(c.r), enhancementSrgbChannel(c.g), enhancementSrgbChannel(c.b));
    }
"""
