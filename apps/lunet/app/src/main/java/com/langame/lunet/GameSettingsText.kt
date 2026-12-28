package com.langame.lunet

import org.json.JSONObject

/** The settings editor, recommendation preview and imported profile all use the same labels.
 * Keys and values in a saved game configuration always remain in their original wire format. */
internal object GameSettingsText {
    fun label(key: String): String = when (key) {
        "translator" -> uiText(R.string.games_translator)
        "preset" -> uiText(R.string.games_translator_preset)
        "perfProfile" -> uiText(R.string.games_performance_mode)
        "syncMode" -> uiText(R.string.games_wine_sync)
        "cpuAffinity" -> uiText(R.string.games_cpu_scheduling)
        "displayMode" -> uiText(R.string.games_display_mode)
        "upscaleMode" -> uiText(R.string.games_upscaling)
        "frameGen" -> uiText(R.string.games_frame_generation)
        "windowsVersion" -> uiText(R.string.games_windows_version)
        "gpuSpoof" -> uiText(R.string.games_gpu_spoof)
        "dxvkHud" -> uiText(R.string.games_dxvk_hud)
        "dxvk" -> uiText(R.string.games_dxvk)
        "vkd3d" -> uiText(R.string.games_vkd3d)
        "turnipSysmem" -> uiText(R.string.games_turnip_mode)
        "panvkNoafbc" -> uiText(R.string.games_disable_afbc)
        "dxvkAsync" -> uiText(R.string.games_dxvk_async)
        "shaderWarmup" -> uiText(R.string.games_warm_shaders)
        "fpsLimit" -> uiText(R.string.games_fps_limit)
        "renderScale" -> uiText(R.string.games_render_scale)
        "resolution" -> uiText(R.string.games_resolution)
        else -> key
    }

    fun options(key: String): List<Pair<String, String>> = when (key) {
        "translator" -> listOf("auto" to uiText(R.string.games_translator_auto), "box64" to "Box64", "fex" to "FEX")
        "preset" -> listOf(
            "default" to uiText(R.string.games_default), "performance" to uiText(R.string.games_performance),
            "compatibility" to uiText(R.string.games_compatibility), "stable" to uiText(R.string.games_stable),
        )
        "perfProfile" -> listOf(
            "balanced" to uiText(R.string.games_balanced), "performance" to uiText(R.string.games_prefer_performance),
            "battery" to uiText(R.string.games_battery),
        )
        "syncMode" -> listOf(
            "auto" to uiText(R.string.games_auto), "esync" to "Esync", "fsync" to "Fsync", "ntsync" to "NTSync",
            "disabled" to uiText(R.string.games_sync_disabled),
        )
        "cpuAffinity" -> listOf(
            "auto" to uiText(R.string.games_cpu_system), "performanceCores" to uiText(R.string.games_cpu_performance),
            "allCores" to uiText(R.string.games_cpu_all),
        )
        "gpuSpoof" -> listOf(
            "native" to uiText(R.string.games_gpu_native),
            "nvidiaRtx3060" to "NVIDIA GeForce RTX 3060",
            "nvidiaGtx1060" to "NVIDIA GeForce GTX 1060 6GB",
            "amdRx6600" to "AMD Radeon RX 6600",
        )
        "windowsVersion" -> listOf(
            "auto" to uiText(R.string.games_auto), "win10" to "Windows 10", "win11" to "Windows 11", "win7" to "Windows 7",
        )
        "dxvkHud" -> listOf(
            "auto" to uiText(R.string.games_default), "fps" to uiText(R.string.games_fps_only),
            "compact" to uiText(R.string.games_hud_compact), "full" to uiText(R.string.games_hud_all),
            "off" to uiText(R.string.games_disabled),
        )
        else -> emptyList()
    }

    fun value(key: String, raw: Any?): String {
        if (raw == null) return uiText(R.string.games_default)
        if (key == "turnipSysmem") return if (raw == true) "Sysmem" else "GMEM"
        if (raw is Boolean) return uiText(if (raw) R.string.games_enabled else R.string.games_disabled)
        val text = raw.toString()
        return when (key) {
            "resolution" -> text.replace('x', '×')
            "renderScale" -> "$text%"
            "fpsLimit" -> "$text FPS"
            "displayMode" -> GameDisplayMode.entries.firstOrNull { it.key == text }?.label
            "frameGen" -> FrameGeneration.read(text).label
            "upscaleMode" -> if (text == "auto") uiText(R.string.games_auto) else Upscale.entries.firstOrNull { it.key == text }?.label
            else -> options(key).firstOrNull { it.first == text }?.second
        } ?: text
    }

    // Native recommendations currently supply Chinese prose. Use the actual proposed values
    // for a localized summary instead of trying to infer the recommendation rules from the prose.
    fun recommendation(reply: JSONObject, keepDisplay: Boolean): String = buildString {
        val matched = reply.opt("matchedAppId") as? String
        append(if (matched == null) uiText(R.string.games_preset_hardware) else uiText(R.string.games_preset_match, matched))
        val config = reply.optJSONObject("config") ?: return@buildString
        for (key in PortableSettings.fields) {
            if (keepDisplay && (key == "resolution" || key == "displayMode")) continue
            val raw = config.opt(key) ?: continue
            append("\n• ").append(uiText(R.string.games_preset_value, label(key), value(key, raw)))
        }
    }
}
