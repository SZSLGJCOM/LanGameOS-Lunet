package com.langame.lunet

import android.media.MediaCodecInfo
import android.os.Build

internal enum class SurfaceDecoderKind(val nativeValue: Int) {
    HARDWARE(1), SOFTWARE(2), EMULATOR(3);

    val label: String get() = when (this) {
        HARDWARE -> uiText(R.string.video_hardware)
        SOFTWARE -> uiText(R.string.video_software)
        EMULATOR -> HomeUiText.decoderVirtual
    }
}

internal fun surfaceDecoderKind(decoder: MediaCodecInfo): SurfaceDecoderKind = when {
    Build.HARDWARE in setOf("ranchu", "goldfish") || decoder.name.startsWith("c2.goldfish.") -> SurfaceDecoderKind.EMULATOR
    decoder.isHardwareAccelerated -> SurfaceDecoderKind.HARDWARE
    else -> SurfaceDecoderKind.SOFTWARE
}
