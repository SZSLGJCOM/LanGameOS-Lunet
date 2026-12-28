package com.langame.lunet

import android.app.Activity
import android.content.Context
import org.json.JSONArray
import org.json.JSONObject

internal class PlaybackPreferences(private val context: Context, hostId: String? = null) {
    private val values = context.getSharedPreferences("playback", Context.MODE_PRIVATE)
    // Same pinned host across IP changes. Unconfigured hosts inherit the previous
    // device-wide choices until the first edit saves a complete, independent profile.
    private val prefix = hostId?.let { "host.$it." }.orEmpty()
    private fun number(key: String) = values.getInt(prefix + key, values.getInt(key, -1))
    private fun format(key: String) = values.getString(prefix + key, values.getString(key, "auto"))
    val quality get() = StreamQuality.saved(number("resolution"), number("fps"), number("bitrate"))
    private val codecLabels get() = linkedMapOf("auto" to uiText(R.string.stream_auto_codec)).apply {
        for (format in StreamCodec.entries) put(format.wire, format.settingLabel)
    }
    private val colorLabels get() = linkedMapOf("auto" to uiText(R.string.stream_auto_color), "sdr" to "SDR", "hdr" to "HDR10")
    private val codec get() = format("codec").takeIf { code -> StreamCodec.entries.any { it.wire == code } } ?: "auto"
    private val color get() = format("color").takeIf { it == "sdr" || it == "hdr" } ?: "auto"
    val enhancement: VideoEnhancement get() = VideoEnhancement.entries
        .firstOrNull { it.name == values.getString("enhancement", VideoEnhancement.OFF.name) } ?: VideoEnhancement.OFF
    @Volatile private var availableModes: List<Pair<String, String>>? = null

    private fun save(selected: StreamQuality = quality, encoding: String = codec, palette: String = color) {
        if (selected.size != quality.size || selected.fps != quality.fps) availableModes = null
        values.edit().putInt(prefix + "resolution", selected.resolutionIndex)
            .putInt(prefix + "fps", selected.fps).putInt(prefix + "bitrate", selected.mbps)
            .putString(prefix + "codec", encoding).putString(prefix + "color", palette).apply()
    }

    fun forgetHost() {
        if (prefix.isEmpty()) return
        val edit = values.edit()
        values.all.keys.filter { it.startsWith(prefix) }.forEach { edit.remove(it) }
        edit.apply()
    }

    fun request(currentMode: JSONObject? = null, trial: StreamCheck.Limits? = null): JSONObject {
        val selected = quality
        val (width, height, rate, bits) = selected.limits(trial)
        val current = currentMode?.let(::currentHostVideoTarget)
        val probe = probeReceiverVideo(context, receiverVideoCandidates(width, height, rate, current))
        if (trial == null) availableModes = probe.modes.map { it.codec to it.profile }.distinct()
        val capabilities = probe.capabilities(current, codec, color)
        val modes = capabilities.getJSONArray("modes")
        val codecs = JSONArray((0 until modes.length()).map { modes.getJSONObject(it).getString("codec") }.distinct())
        return JSONObject().put("maxWidth", width).put("maxHeight", height)
            .put("maxFps", rate).put("maxBitrateBps", bits).put("codecs", codecs)
            .put("videoCapabilities", capabilities).put("preferQuality", selected.preferQuality)
    }

    fun show(activity: Activity, changed: () -> Unit) {
        val selected = quality
        val preset = selectedPreset(selected)?.first
        LunetSheet(activity, uiText(R.string.stream_quality), compact = true, inlineDescriptions = true)
            .text(if (prefix.isEmpty()) uiText(R.string.stream_defaults_hint)
                else uiText(R.string.stream_saved_per_host))
            .action(uiText(R.string.stream_presets), description = preset ?: uiText(R.string.action_custom)) { choosePreset(activity, changed) }
            .action(uiText(R.string.stream_resolution), description = "${selected.size.first} × ${selected.size.second}") { chooseResolution(activity, changed) }
            .action(uiText(R.string.stream_frame_rate), description = "${selected.fps} FPS") { chooseRate(activity, changed) }
            .action(uiText(R.string.stream_bitrate_limit), description = "${selected.mbps} Mbps") { chooseBitrate(activity, changed) }
            .action(uiText(R.string.stream_codec), description = codecLabels.getValue(codec)) { chooseCodec(activity, changed) }
            .action(uiText(R.string.stream_color), description = colorLabels.getValue(color)) { chooseColor(activity, changed) }
            .action(uiText(R.string.video_sharpen), description = enhancement.label) { chooseEnhancement(activity) }
            .show()
    }

    private fun chooseEnhancement(activity: Activity) {
        val sheet = LunetSheet(activity, uiText(R.string.video_sharpen), compact = true)
            .text(uiText(R.string.video_sharpen_hint))
        VideoEnhancement.entries.forEach { mode ->
            sheet.action(mode.label, selected = mode == enhancement) {
                values.edit().putString("enhancement", mode.name).apply()
            }
        }
        sheet.show()
    }

    private fun selectedPreset(selected: StreamQuality) =
        if (codec == "auto" && color == "auto") StreamQuality.presets.firstOrNull { it.second == selected }
        else null

    private fun choosePreset(activity: Activity, changed: () -> Unit) {
        val sheet = LunetSheet(activity, uiText(R.string.stream_presets), compact = true, inlineDescriptions = true)
            .text(uiText(R.string.stream_presets_hint))
        val selected = selectedPreset(quality)?.second
        for ((name, preset) in StreamQuality.presets) {
            sheet.action(name, selected = preset == selected, description = preset.label) {
                save(preset, "auto", "auto")
                changed()
            }
        }
        sheet.show()
    }

    private fun chooseResolution(activity: Activity, changed: () -> Unit) {
        val sheet = LunetSheet(activity, uiText(R.string.stream_resolution_limit), compact = true)
        val selected = quality
        for ((index, size) in StreamQuality.resolutions.withIndex().sortedBy { it.value.first }) {
            sheet.action("${size.first} × ${size.second}", selected = size == selected.size) {
                save(quality.copy(resolutionIndex = index))
                changed()
            }
        }
        sheet.show()
    }

    private fun chooseRate(activity: Activity, changed: () -> Unit) {
        val sheet = LunetSheet(activity, uiText(R.string.stream_fps_limit), compact = true)
            .text(uiText(R.string.stream_fps_hint))
        val selected = quality.fps
        for (rate in StreamQuality.rates) {
            sheet.action("$rate FPS", selected = rate == selected) {
                save(quality.copy(fps = rate))
                changed()
            }
        }
        sheet.show()
    }

    private fun chooseBitrate(activity: Activity, changed: () -> Unit) {
        val sheet = LunetSheet(activity, uiText(R.string.stream_bitrate_limit), compact = true)
            .text(uiText(R.string.stream_bitrate_hint))
        val selected = quality.mbps
        for (rate in StreamQuality.bitrates) {
            sheet.action("$rate Mbps", selected = rate == selected) {
                save(quality.copy(mbps = rate))
                changed()
            }
        }
        sheet.show()
    }

    private fun available(codec: String, color: String): Boolean = availableModes?.any { (reportedCodec, profile) ->
        playbackFormatMatches(reportedCodec, profile, codec, color)
    } ?: (color != "hdr" || codec == "auto" || StreamCodec.fromWire(codec)?.supportsHdr10Profile == true)

    private fun chooseCodec(activity: Activity, changed: () -> Unit) {
        val sheet = LunetSheet(activity, uiText(R.string.stream_codec), compact = true)
            .text(uiText(R.string.stream_codec_hint))
        for ((value, label) in codecLabels) {
            sheet.action(label, selected = value == codec, enabled = available(value, color)) {
                save(encoding = value)
                changed()
            }
        }
        sheet.show()
    }

    private fun chooseColor(activity: Activity, changed: () -> Unit) {
        val sheet = LunetSheet(activity, uiText(R.string.stream_color), compact = true)
            .text(uiText(R.string.stream_color_hint))
        for ((value, label) in colorLabels) {
            sheet.action(label, selected = value == color, enabled = available(codec, value)) {
                save(palette = value)
                changed()
            }
        }
        sheet.show()
    }
}

internal fun playbackFormatMatches(reportedCodec: String, profile: String, codec: String, color: String): Boolean =
    (codec == "auto" || reportedCodec == codec) && when (color) {
        "auto" -> true
        "sdr" -> profile == SDR_PROFILE
        "hdr" -> profile == HDR_PROFILE
        else -> false
    }

/** Let the host choose across hardware codecs. A software-only device still gets its actual modes,
 * and an explicit codec selection keeps the user's choice. */
internal fun selectPlaybackFormats(modes: List<ReceiverMode>, codec: String, color: String): List<ReceiverMode> {
    val selected = modes.filter { playbackFormatMatches(it.codec, it.profile, codec, color) }
    return if (codec == "auto" && selected.any { it.hardware }) selected.filter { it.hardware } else selected
}
