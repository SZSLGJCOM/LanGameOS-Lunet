package com.langame.lunet

import android.content.Context
import android.os.Bundle
import android.view.InputDevice
import java.util.Locale

/** Keep the stored ids for users who already selected a level. Both session types default to one row. */
internal enum class HudMode(val id: String, private val labelRes: Int) {
    Off("off", R.string.controls_off),
    Minimal("fps", R.string.hud_minimal),
    Standard("compact", R.string.controls_standard),
    Pro("detailed", R.string.hud_pro);

    val label: String get() = uiText(labelRes)

    fun toggled(lastVisible: String?): HudMode = when (this) {
        Off -> fromId(lastVisible).takeUnless { it == Off } ?: DEFAULT
        else -> Off
    }

    companion object {
        val DEFAULT = Standard
        fun fromId(id: String?): HudMode = entries.firstOrNull { it.id == id } ?: DEFAULT
    }
}

internal enum class HudMetric(val streaming: Boolean = false) {
    Graph, Low, Cpu, Gpu, Memory, Temperature, Battery, Rtt(true), Bitrate(true), Loss(true);

    val label: String get() = when (this) {
        Graph -> uiText(R.string.hud_graph)
        Low -> "1% Low"
        Cpu -> uiText(R.string.hud_cpu)
        Gpu -> "GPU"
        Memory -> uiText(R.string.hud_system_memory)
        Temperature -> uiText(R.string.hud_temperature)
        Battery -> uiText(R.string.hud_battery)
        Rtt -> uiText(R.string.hud_round_trip)
        Bitrate -> uiText(R.string.hud_incoming_bitrate)
        Loss -> uiText(R.string.hud_loss)
    }
}

internal data class HudSettings(
    val mode: HudMode = HudMode.DEFAULT,
    val bottom: Boolean = false,
    val opacity: Int = 80,
    val size: Int = 100,
    val hidden: Set<HudMetric> = emptySet(),
) {
    val showGraph: Boolean get() = (mode == HudMode.Standard || mode == HudMode.Pro) && HudMetric.Graph !in hidden
}

/** One HUD sample; null = not known (shown as 「—」, never guessed). */
internal data class HudReading(
    val fps: Double? = null,
    /** Display submit p50 ([PresentSubmit]); not input-to-picture latency. */
    val presentSubmitMs: Double? = null,
    val batteryPercent: Int? = null,
    val charging: Boolean = false,
    /** Rolling 1% low FPS from compositor percentiles (optional). */
    val low1Fps: Double? = null,
    val socTempC: Double? = null,
    val batteryTempC: Double? = null,
    val cpuPercent: Double? = null,
    val gpuPercent: Double? = null,
    val memUsedMib: Double? = null,
    val gpuClockMhz: Double? = null,
    val p95Ms: Double? = null,
    val p99Ms: Double? = null,
    val fpsCap: Int? = null,
    val frameGenMultiplier: Int? = null,
    val baseFps: Double? = null,
    val outputFps: Double? = null,
    val stream: StreamHudReading? = null,
    val gpuLoadRestricted: Boolean = false,
    val gpuClockRestricted: Boolean = false,
    val gpuActiveMcyPerSec: Double? = null,
    /** Relative to this session's observed active rate, for the standard strip only. */
    val gpuEstimatedPercent: Double? = null,
)

internal enum class HudTone { Good, Fair, Poor, Unknown }

/** Shared colour thresholds and the compact text summary for live diagnostics. */
internal object SessionHudFormat {
    /** Frame rate at or above this reads as smooth (green). */
    const val FPS_GOOD = 50.0
    /** Below this it reads as poor (red); in between amber. */
    const val FPS_FAIR = 28.0
    /** Battery at or below this, not charging: shown in the warning colour. */
    const val BATTERY_LOW = 15

    /** A deliberately capped 30 fps game can be running perfectly smoothly. */
    fun fpsTone(fps: Double?, target: Int? = null): HudTone = when {
        fps == null -> HudTone.Unknown
        target != null && target > 0 -> when {
            fps >= 0.95 * target -> HudTone.Good
            fps >= 0.75 * target -> HudTone.Fair
            else -> HudTone.Poor
        }
        fps >= FPS_GOOD -> HudTone.Good
        fps >= FPS_FAIR -> HudTone.Fair
        else -> HudTone.Poor
    }

    fun batteryLow(reading: HudReading): Boolean =
        !reading.charging && reading.batteryPercent != null && reading.batteryPercent <= BATTERY_LOW

    /** `60 帧 · 显示提交 4 ms · 电量 82%` (plus optional `1%低` & `℃` when reported); unknown parts read 「—」. */
    fun compact(reading: HudReading): String {
        val fps = reading.fps?.let { String.format(Locale.ROOT, "%.0f", it) } ?: HomeUiText.hudUnknown
        val low1 = reading.low1Fps?.let { uiText(R.string.hud_low_fps, String.format(Locale.ROOT, "%.0f", it)) } ?: ""
        val submit = reading.presentSubmitMs?.let { String.format(Locale.ROOT, "%.0f ms", it) } ?: HomeUiText.hudUnknown
        val temp = reading.socTempC?.let { " · ${String.format(Locale.ROOT, "%.0f℃", it)}" } ?: ""
        val battery = reading.batteryPercent?.let { "$it%" } ?: HomeUiText.hudUnknown
        val charging = if (reading.charging && reading.batteryPercent != null) " " + HomeUiText.hudCharging else ""
        return "$fps ${HomeUiText.hudFps}$low1 · ${HomeUiText.hudPresentSubmit} $submit$temp · ${HomeUiText.hudBattery} $battery$charging"
    }

    fun menuDescription(mode: HudMode): String = when (mode) {
        HudMode.Off -> HomeUiText.hudModeOff
        HudMode.Minimal -> HomeUiText.hudModeMinimal
        HudMode.Standard -> HomeUiText.hudModeCompact
        HudMode.Pro -> HomeUiText.hudModeDetailed
    }
}

/**
 * Native `present_latency_ms=<float>` on the session status line (after `usable_present`; left out
 * until there is a frame): the p50 time from the compositor handing over a frame to the Android
 * Surface submit returning. It is NOT input-to-picture latency, so the HUD calls it 「显示提交」,
 * never 「延迟」. Missing or malformed → null → 「—」.
 */
internal object PresentSubmit {
    private val PATTERN = Regex("""(?:^|\s)present_latency_ms=([0-9]+(?:\.[0-9]+)?)(?=\s|$)""")

    fun fromStatus(status: String?): Double? =
        status?.let { PATTERN.find(it)?.groupValues?.get(1)?.toDoubleOrNull() }
}

/** The one-time 「选择 + 开始」 hint after the picture appears. */
internal object SessionChordHint {
    /** Shown at most this many sessions in total. */
    const val MAX_SHOWS = 3
    const val SHOW_MS = 4_000L

    fun shouldShow(gamepadConnected: Boolean, shownBefore: Int, alreadyThisSession: Boolean): Boolean =
        gamepadConnected && !alreadyThisSession && shownBefore < MAX_SHOWS

    /** True when any attached input device is a gamepad or joystick. */
    fun gamepadConnected(): Boolean = InputDevice.getDeviceIds().any { id ->
        val sources = InputDevice.getDevice(id)?.sources ?: 0
        (sources and InputDevice.SOURCE_GAMEPAD) == InputDevice.SOURCE_GAMEPAD ||
            (sources and InputDevice.SOURCE_JOYSTICK) == InputDevice.SOURCE_JOYSTICK
    }
}

/** One preferences owner in the home process. Linux sessions run in :runtime. */
internal class SessionHudStore(private val context: Context) {
    private fun access(update: Bundle? = null) = requireNotNull(
        context.contentResolver.call(LocalRuntimeStateProvider.uri(context), METHOD, null, update)
    )

    private fun read(prefs: Bundle): HudSettings {
        val excluded = prefs.getStringArray("hidden").orEmpty()
        return HudSettings(
            mode = HudMode.fromId(prefs.getString(KEY_MODE)),
            bottom = prefs.getBoolean("bottom"),
            opacity = prefs.getInt("opacity"),
            size = prefs.getInt("size"),
            hidden = HudMetric.entries.filterTo(mutableSetOf()) { it.name in excluded },
        )
    }

    fun settingsAfterToggle(): HudSettings {
        val prefs = access()
        val current = read(prefs)
        return current.copy(mode = current.mode.toggled(prefs.getString(KEY_LAST_VISIBLE)))
    }

    var settings: HudSettings
        get() = read(access())
        set(value) {
            access(Bundle().apply {
                putString(KEY_MODE, value.mode.id)
                putBoolean("bottom", value.bottom)
                putInt("opacity", value.opacity)
                putInt("size", value.size)
                putStringArray("hidden", value.hidden.map { it.name }.toTypedArray())
            })
        }

    var chordHintShows: Int
        get() = access().getInt(KEY_HINTS)
        set(value) { access(Bundle().apply { putInt(KEY_HINTS, value) }) }

    companion object {
        const val METHOD = "sessionHud"
        private const val PREFS = "lunet_session_hud"
        private const val KEY_MODE = "mode"
        private const val KEY_LAST_VISIBLE = "last_visible_mode"
        private const val KEY_HINTS = "chord_hint_shows"

        fun preferences(context: Context, update: Bundle?): Bundle {
            val prefs = context.getSharedPreferences(PREFS, 0)
            if (update != null) {
                val edit = prefs.edit()
                if (update.containsKey(KEY_HINTS)) edit.putInt(KEY_HINTS, update.getInt(KEY_HINTS))
                if (update.containsKey(KEY_MODE)) {
                    val mode = update.getString(KEY_MODE)
                    if (mode == HudMode.Off.id) {
                        // Also retain the user's mode from installations predating the shortcut.
                        val previous = HudMode.fromId(prefs.getString(KEY_MODE, null))
                        if (previous != HudMode.Off) edit.putString(KEY_LAST_VISIBLE, previous.id)
                    }
                    edit.putString(KEY_MODE, mode)
                        .putBoolean("bottom", update.getBoolean("bottom"))
                        .putInt("opacity", update.getInt("opacity"))
                        .putInt("size", update.getInt("size"))
                        .putStringSet("hidden", update.getStringArray("hidden").orEmpty().toSet())
                }
                edit.apply()
                return Bundle.EMPTY
            }
            return Bundle().apply {
                putString(KEY_MODE, prefs.getString(KEY_MODE, null))
                putString(KEY_LAST_VISIBLE, prefs.getString(KEY_LAST_VISIBLE, null))
                putBoolean("bottom", prefs.getBoolean("bottom", false))
                putInt("opacity", prefs.getInt("opacity", 80))
                putInt("size", prefs.getInt("size", 100))
                putStringArray("hidden", prefs.getStringSet("hidden", emptySet()).orEmpty().toTypedArray())
                putInt(KEY_HINTS, prefs.getInt(KEY_HINTS, 0))
            }
        }
    }
}
