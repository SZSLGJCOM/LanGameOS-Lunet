package com.langame.lunet

import org.json.JSONObject

internal enum class GameDisplayMode(val key: String, private val labelRes: Int, private val descriptionRes: Int) {
    Smart("smart", R.string.games_smart_fit, R.string.games_smart_fit_hint),
    Fit("fit", R.string.games_fit, R.string.games_fit_hint),
    Crop("crop", R.string.games_fill, R.string.games_fill_hint),
    Stretch("stretch", R.string.games_stretch, R.string.games_stretch_hint);

    val label: String get() = uiText(labelRes)
    val description: String get() = uiText(descriptionRes)
}

/** Keep the stored size intact when switching modes. Smart uses its height at launch. */
internal data class GameDisplay(val mode: GameDisplayMode, val resolution: String?) {
    companion object {
        private val sizes = listOf("1280x720", "1600x900", "1920x1080")

        fun resolve(savedMode: String?, resolution: String?): GameDisplay {
            // Records written before display modes existed may pin a specific desktop size.
            val mode = GameDisplayMode.entries.firstOrNull { it.key == savedMode }
                ?: if (resolution == null) GameDisplayMode.Smart else GameDisplayMode.Fit
            return GameDisplay(mode, resolution)
        }

        fun read(config: JSONObject) = resolve(config.opt("displayMode") as? String, config.opt("resolution") as? String)
    }

    val selectedSize: String? get() = resolution ?: sizes.first().takeIf { mode == GameDisplayMode.Smart }

    fun sizeOptions(): Map<String?, String> = buildMap {
        val smart = mode == GameDisplayMode.Smart
        if (!smart) put(null, uiText(R.string.games_session_default))
        for (size in sizes) {
            put(size, when {
                !smart -> size.replace('x', '×')
                size == sizes.first() -> uiText(R.string.games_default_size)
                else -> size.substringAfter('x') + "p"
            })
        }
        if (resolution != null && resolution !in sizes) {
            val fixed = resolution.replace('x', '×')
            put(resolution, if (smart) uiText(R.string.games_custom_render_size, resolution.substringAfter('x'), fixed) else uiText(R.string.games_custom_size, fixed))
        }
    }

    fun writeTo(config: JSONObject) {
        config.put("displayMode", mode.key)
        if (resolution == null) config.remove("resolution") else config.put("resolution", resolution)
    }
}

internal fun LunetSheet.gameDisplaySettings(config: JSONObject, save: ((JSONObject) -> Unit) -> Unit) {
    val current = GameDisplay.read(config)
    section(uiText(R.string.games_display_mode))
    text(uiText(R.string.games_display_save_hint))
    for (mode in GameDisplayMode.entries) {
        action(mode.label, selected = mode == current.mode, description = mode.description) {
            save { it.put("displayMode", mode.key) }
        }
    }
    section(if (current.mode == GameDisplayMode.Smart) uiText(R.string.games_adaptive_resolution) else uiText(R.string.games_resolution))
    for ((size, label) in current.sizeOptions()) {
        action(label, selected = size == current.selectedSize) {
            save { GameDisplay.read(it).copy(resolution = size).writeTo(it) }
        }
    }
    val cap = if (config.isNull("fpsLimit")) null else config.optInt("fpsLimit")
    choice(uiText(R.string.games_fps_limit), cap, frameRateOptions, fallback = "$cap FPS") { value ->
        save { if (value == null) it.remove("fpsLimit") else it.put("fpsLimit", value) }
    }
}

/** Both settings pages edit a per-game pin. A removed version can always be unpinned. */
internal fun LunetSheet.componentChoice(
    label: String,
    slotName: String,
    status: JSONObject,
    config: JSONObject,
    save: ((JSONObject) -> Unit) -> Unit,
) {
    val slots = status.getJSONArray("slots")
    val slot = (0 until slots.length()).asSequence().map(slots::getJSONObject)
        .firstOrNull { it.getString("slot") == slotName }
    val active = slot?.opt("active") as? String
    val pinned = config.optJSONObject("components")?.opt(slotName) as? String
    val candidates = slot?.getJSONArray("candidates")
    val versions = candidates?.let(ComponentSetupText::versions).orEmpty()
    val options = buildList<Pair<String?, String>> {
        val current = active?.let(versions::get)
        add(null to (current?.let { uiText(R.string.games_follow_library_version, it) } ?: uiText(R.string.games_follow_library)))
        if (candidates == null) return@buildList
        for (index in 0 until candidates.length()) {
            val item = candidates.getJSONObject(index)
            if (item.getBoolean("installed")) {
                val id = item.getString("id")
                add(id to versions.getValue(id))
            }
        }
    }
    if (options.size == 1 && pinned == null) {
        text(uiText(R.string.games_no_installed_version, label))
        return
    }
    choice(label, pinned, options, uiText(R.string.games_unavailable_version)) { id -> save { it.pinComponent(slotName, id) } }
}

private fun JSONObject.pinComponent(slot: String, id: String?) {
    if (id == null) {
        val pins = optJSONObject("components") ?: return
        pins.remove(slot)
        if (pins.length() == 0) remove("components")
    } else {
        val pins = optJSONObject("components") ?: JSONObject().also { put("components", it) }
        pins.put(slot, id)
    }
}

private val frameRateOptions get() = listOf(null, 30, 40, 45, 60, 90, 120).map {
    it to if (it == null) uiText(R.string.games_follow_performance) else "$it FPS"
}

/** The live renderer accepts explicit modes. Automatic sharpening depends on launch-time scaling. */
internal enum class Upscale(val key: String, private val labelRes: Int, val nativeMode: Int, val sharpness: Int) {
    Fsr("fsr1", R.string.games_fsr, 2, 45),
    Cas("cas", R.string.games_cas, 1, 55),
    Off("off", R.string.games_disabled, 0, 0);

    val label: String get() = uiText(labelRes)
}

internal enum class FrameGeneration(val key: String, private val labelRes: Int, val nativeMode: Int) {
    Off("off", R.string.games_disabled, 0),
    Double("2x", R.string.games_frame_double, 2),
    Adaptive("auto", R.string.games_frame_adaptive, 3);

    val label: String get() = uiText(labelRes)

    // Adaptive can insert up to three frames. Its JNI value identifies a mode.
    fun outputFps(baseFps: Int, panelMax: Int): Int {
        val slots = when (this) {
            Off -> 1
            Double -> 2
            Adaptive -> 4
        }
        return (baseFps * slots).coerceAtMost(panelMax)
    }

    companion object {
        // Saved games and launch intents also use the older "3x" spelling for adaptive mode.
        fun read(value: String?): FrameGeneration = when (value?.trim()?.lowercase()) {
            "auto", "adaptive", "panel", "3x", "x3", "3" -> Adaptive
            "2x", "x2", "2", "on", "true", "yes" -> Double
            else -> Off
        }
    }
}

/** Both the library and the in-game menu edit the same record. Without a game, only apply live. */
internal fun LunetSheet.gameEffects(
    config: JSONObject?,
    onLiveUpscale: ((Int, Int) -> Unit)? = null,
    onLiveFrameGen: ((FrameGeneration) -> Unit)? = null,
    save: ((JSONObject) -> Unit) -> Unit,
) {
    if (config != null || onLiveUpscale != null) {
        val options = buildList {
            if (onLiveUpscale == null) add("auto" to uiText(R.string.games_auto))
            for (mode in Upscale.entries) add(mode.key to mode.label)
        }
        val current = config?.optString("upscaleMode", "auto")
        val summary = if (config == null) uiText(R.string.games_session_only) else uiText(R.string.games_auto)
        choice(uiText(R.string.games_upscaling), current, options, summary) { key ->
            if (onLiveUpscale != null) {
                val mode = Upscale.entries.first { it.key == key }
                onLiveUpscale(mode.nativeMode, mode.sharpness)
            }
            if (config != null) save { if (key == "auto") it.remove("upscaleMode") else it.put("upscaleMode", key) }
        }
    }
    if (config != null || onLiveFrameGen != null) {
        val current = config?.let { FrameGeneration.read(it.optString("frameGen")) }
        choice(uiText(R.string.games_frame_generation), current, FrameGeneration.entries.map { it to it.label }, uiText(R.string.games_session_only)) { mode ->
            onLiveFrameGen?.invoke(mode)
            if (config != null) save {
                if (mode == FrameGeneration.Off) it.remove("frameGen") else it.put("frameGen", mode.key)
            }
        }
    }
}
