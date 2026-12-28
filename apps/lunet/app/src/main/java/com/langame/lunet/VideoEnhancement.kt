package com.langame.lunet

/** Spatial filtering never changes the stream's dimensions, input coordinates or guest cadence. */
internal enum class VideoEnhancement(private val labelRes: Int, val strength: Float, val fsr1: Boolean = false) {
    OFF(R.string.controls_off, 0f),
    SHARPEN(R.string.video_sharpen_mode, 0.35f),
    FSR1(R.string.video_fsr1_mode, 0.45f, fsr1 = true);

    val label: String get() = uiText(labelRes)

    fun enabledFor(target: VideoTarget): Boolean = this != OFF && !target.hdr
}

/** A display post-process fault is not a decoder fault or evidence against its capabilities. */
internal class VideoEnhancementFailure(cause: Exception) : IllegalStateException(
    uiText(R.string.video_sharpen_failed, cause.message ?: cause.javaClass.simpleName), cause)
