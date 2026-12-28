package com.langame.lunet

/** The resolution index is persisted. Keep the original six positions, including 360p and 540p. */
internal data class StreamQuality(val resolutionIndex: Int, val fps: Int, val mbps: Int) {
    val size get() = resolutions[resolutionIndex]
    val preferQuality get() = size.second >= 1440 && fps <= 60
    val label get() = "${size.first} × ${size.second} · $fps FPS · $mbps Mbps"

    fun limits(trial: StreamCheck.Limits?): StreamCheck.Limits = StreamCheck.Limits(
        minOf(size.first, trial?.width ?: Int.MAX_VALUE),
        minOf(size.second, trial?.height ?: Int.MAX_VALUE),
        minOf(fps, trial?.fps ?: Int.MAX_VALUE),
        minOf(mbps * 1_000_000L, trial?.bitrateBps ?: Long.MAX_VALUE),
    )

    companion object {
        val resolutions = listOf(1280 to 720, 1920 to 1080, 2560 to 1440, 3840 to 2160, 640 to 360, 960 to 540)
        val rates = listOf(30, 60, 90, 120, 144, 240, 360)
        val bitrates = listOf(10, 12, 20, 24, 40, 80, 150, 300, 500, 1000)
        val default = StreamQuality(2, 60, 40)
        val presets get() = listOf(
            uiText(R.string.stream_preset_smooth) to StreamQuality(0, 60, 12),
            uiText(R.string.stream_preset_balanced) to StreamQuality(1, 60, 24),
            uiText(R.string.stream_preset_sharp) to default,
            uiText(R.string.stream_preset_fast) to StreamQuality(1, 120, 40),
            uiText(R.string.stream_preset_ultra) to StreamQuality(3, 60, 80),
        )

        fun saved(resolution: Int, fps: Int, mbps: Int) = StreamQuality(
            resolution.takeIf { it in resolutions.indices } ?: default.resolutionIndex,
            fps.takeIf { it in rates } ?: default.fps,
            mbps.takeIf { it in bitrates } ?: default.mbps,
        )
    }
}
