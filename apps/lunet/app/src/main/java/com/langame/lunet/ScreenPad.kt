package com.langame.lunet

import android.app.Activity
import android.content.Context
import android.view.Gravity
import android.widget.Button
import android.widget.LinearLayout
import kotlin.math.abs

/** What one on-screen control does: a pad button, a stick, or Lunet's own 「菜单」 key (E3). */
internal enum class PadKind {
    Button, Stick, Menu;

    companion object {
        /** `kind` of a Rust `inputProfile` control; null for kinds this build does not draw. */
        fun of(kind: String?): PadKind? = when (kind) {
            "button" -> Button
            "stick" -> Stick
            "menu" -> Menu
            else -> null
        }
    }
}

/**
 * One on-screen control: centre [x] / [y] as fractions of the view, [size] as a fraction of its
 * shorter side (diameter). [keyCode] for buttons, [axisX] / [axisY] for sticks, -1 otherwise.
 * [group]: controls that move together in edit mode (Rust `group`, `"dpad"` for the four D-pad
 * keys `DPAD_UP/DOWN/LEFT/RIGHT`, keyCodes 19–22).
 */
internal data class PadControl(
    val id: String,
    val label: String,
    val kind: PadKind,
    val x: Float,
    val y: Float,
    val size: Float,
    val keyCode: Int = -1,
    val axisX: Int = -1,
    val axisY: Int = -1,
    val group: String? = null,
)

/** A player's own position / size of one control (edit mode, E4). */
internal data class PadPlacement(val x: Float, val y: Float, val size: Float)

/**
 * Pure layout rules of the on-screen pad ([VirtualPadView]): the 「菜单」 key placeholder, the
 * player's placements on top of the profile, edit clamps, opacity steps and the local encoding.
 */
internal object ScreenPadLayout {
    const val MENU_ID = "lunet_menu"

    /**
     * E3 placeholder until Rust sends a `kind="menu"` control (interface requirement): top centre,
     * small, the same for every profile. A profile that has its own menu control keeps it.
     */
    /**
     * Top centre, below the top band (K): the guest's status / error bar (Steam's runs from mid-width to the
     * right edge, ~56dp tall on a 393dp screen) and the detailed overlay's strip (top-left, 32dp) stay clear.
     */
    val DEFAULT_MENU get() = PadControl(MENU_ID, HomeUiText.padMenuKey, PadKind.Menu, x = 0.5f, y = 0.22f, size = 0.12f)

    /** Centre stays this far from every edge (fraction of the view). */
    const val EDGE = 0.04f
    const val MIN_SIZE = 0.08f
    const val MAX_SIZE = 0.45f
    /** Rust `setInputLayout` range of `size` (a profile may ship controls below [MIN_SIZE]). */
    const val PROFILE_MIN_SIZE = 0.04f
    const val DPAD_GROUP = "dpad"

    /** Same steps as the input profile sheet's 「不透明度」 ([InputProfileSheet]). */
    val OPACITIES = listOf(0.3, 0.5, 0.8)
    const val DEFAULT_OPACITY = 0.5

    fun withMenuKey(controls: List<PadControl>): List<PadControl> =
        if (controls.any { it.kind == PadKind.Menu }) controls else controls + DEFAULT_MENU

    fun applyPlacements(controls: List<PadControl>, placements: Map<String, PadPlacement>): List<PadControl> =
        controls.map { c -> placements[c.id]?.let { c.copy(x = it.x, y = it.y, size = it.size) } ?: c }

    fun moved(c: PadControl, dx: Float, dy: Float): PadPlacement =
        PadPlacement((c.x + dx).coerceIn(EDGE, 1f - EDGE), (c.y + dy).coerceIn(EDGE, 1f - EDGE), c.size)

    /** A control the profile made smaller than [MIN_SIZE] can grow but is never forced bigger. */
    fun scaled(c: PadControl, factor: Float): PadPlacement =
        PadPlacement(c.x, c.y, (c.size * factor).coerceIn(minOf(MIN_SIZE, c.size), MAX_SIZE))

    /** [c] and the controls of its [PadControl.group] (the D-pad moves and resizes as one). */
    fun members(controls: List<PadControl>, c: PadControl): List<PadControl> =
        if (c.group == null) listOf(c) else controls.filter { it.group == c.group }

    /** [members] shifted together; the shift stops where the first of them reaches an edge. */
    fun movedGroup(members: List<PadControl>, dx: Float, dy: Float): Map<String, PadPlacement> {
        if (members.isEmpty()) return emptyMap()
        val sx = clampShift(dx, members.minOf { it.x }, members.maxOf { it.x })
        val sy = clampShift(dy, members.minOf { it.y }, members.maxOf { it.y })
        return members.associate { it.id to PadPlacement(it.x + sx, it.y + sy, it.size) }
    }

    /** [members] resized around their common centre, gaps scaled with the keys. */
    fun scaledGroup(members: List<PadControl>, factor: Float): Map<String, PadPlacement> {
        if (members.size <= 1) return members.associate { it.id to scaled(it, factor) }
        val lo = members.maxOf { minOf(MIN_SIZE, it.size) / it.size }
        val hi = members.minOf { MAX_SIZE / it.size }
        val f = factor.coerceIn(lo, maxOf(lo, hi))
        val cx = members.map { it.x }.average().toFloat()
        val cy = members.map { it.y }.average().toFloat()
        return members.associate {
            it.id to PadPlacement((cx + (it.x - cx) * f).coerceIn(EDGE, 1f - EDGE), (cy + (it.y - cy) * f).coerceIn(EDGE, 1f - EDGE), it.size * f)
        }
    }

    private fun clampShift(d: Float, min: Float, max: Float): Float {
        val lo = EDGE - min
        val hi = 1f - EDGE - max
        return if (lo > hi) 0f else d.coerceIn(lo, hi)
    }

    /**
     * What `setInputLayout` gets: every control (Rust takes all placements or none), centre in
     * 0..1, size in [PROFILE_MIN_SIZE]..[MAX_SIZE]. Empty when the player moved nothing (then
     * only the opacity is written).
     */
    fun writeBack(local: Map<String, PadPlacement>, controls: List<PadControl>): Map<String, PadPlacement> =
        if (local.isEmpty()) emptyMap()
        else controls.associate {
            it.id to PadPlacement(it.x.coerceIn(0f, 1f), it.y.coerceIn(0f, 1f), it.size.coerceIn(PROFILE_MIN_SIZE, MAX_SIZE))
        }

    /**
     * Note after a failed write-back ([reset] = 「恢复默认」); null when nothing needs saying: an
     * older component service without the op (the local layout simply stays in use).
     */
    fun writeBackNote(error: String?, reset: Boolean): String? = when {
        error == null || error.contains(UNKNOWN_OP) -> null
        reset -> HomeUiText.padLayoutResetFailed
        else -> HomeUiText.padLayoutSaveFailed
    }

    private const val UNKNOWN_OP = "未知操作"

    /** Next step after [current] (the nearest step, then the one after it; wraps). */
    fun nextOpacity(current: Double): Double {
        val nearest = OPACITIES.indices.minByOrNull { abs(OPACITIES[it] - current) } ?: 0
        return OPACITIES[(nearest + 1) % OPACITIES.size]
    }

    fun percent(opacity: Double): Int = Math.round(opacity * 100).toInt()

    /** `id:x,y,size;…` (ids from Rust are `[a-z0-9_]`); unreadable entries are skipped. */
    fun encode(placements: Map<String, PadPlacement>): String =
        placements.entries.joinToString(";") { (id, p) -> "$id:${p.x},${p.y},${p.size}" }

    fun decode(text: String?): Map<String, PadPlacement> {
        if (text.isNullOrBlank()) return emptyMap()
        val out = LinkedHashMap<String, PadPlacement>()
        for (entry in text.split(';')) {
            val colon = entry.indexOf(':')
            if (colon <= 0) continue
            val v = entry.substring(colon + 1).split(',').mapNotNull { it.toFloatOrNull() }
            if (v.size != 3 || v.any { it.isNaN() }) continue
            out[entry.substring(0, colon)] = PadPlacement(
                v[0].coerceIn(EDGE, 1f - EDGE), v[1].coerceIn(EDGE, 1f - EDGE), v[2].coerceIn(MIN_SIZE, MAX_SIZE))
        }
        return out
    }

    /** Local key of a game's layout: Steam app id, else the direct title id, else the default. */
    fun key(game: String?, titleId: String?): String = when {
        !game.isNullOrBlank() -> "game:$game"
        !titleId.isNullOrBlank() -> "title:$titleId"
        else -> "default"
    }
}

/**
 * The on-screen pad steps aside while a physical gamepad is used and comes back on a touch.
 * Debounced both ways: a gamepad press right after a touch does not hide it (a held phone's
 * stray input), a touch right after gamepad input does not bring it back (a palm on the screen).
 * Times are `SystemClock.uptimeMillis()`.
 */
internal class PadAutoHide(private val debounceMs: Long = DEBOUNCE_MS) {
    var hidden = false
        private set
    private var lastTouch = Long.MIN_VALUE / 2
    private var lastGamepad = Long.MIN_VALUE / 2

    /** True when this input hides the pad now. */
    fun onGamepadInput(now: Long): Boolean {
        lastGamepad = now
        if (hidden || now - lastTouch < debounceMs) return false
        hidden = true
        return true
    }

    /** True when this touch brings the pad back now. */
    fun onTouch(now: Long): Boolean {
        lastTouch = now
        if (!hidden || now - lastGamepad < debounceMs) return false
        hidden = false
        return true
    }

    /** The player chose explicitly (show / hide toggle, edit mode): their choice stands. */
    fun reset() {
        hidden = false
    }

    companion object {
        const val DEBOUNCE_MS = 1_000L
        /** Stick / hat deflection that counts as use (resting sticks drift below this). */
        const val AXIS_THRESHOLD = 0.35f

        fun significant(x: Float, y: Float): Boolean = abs(x) >= AXIS_THRESHOLD || abs(y) >= AXIS_THRESHOLD
    }
}

/** Placements and opacity of the player's own layout, per game, in app preferences (E4). */
internal class ScreenPadStore(context: Context) {
    private val prefs = context.getSharedPreferences(PREFS, 0)

    fun placements(key: String): Map<String, PadPlacement> {
        val local = ScreenPadLayout.decode(prefs.getString("$key/layout", null))
        val chord = ScreenPadLayout.decode(prefs.getString("$key/chord", null))[ACTION_CHORD_ID]
        return if (chord == null) local else local + (ACTION_CHORD_ID to chord)
    }

    /** Null: the profile's own opacity. */
    fun opacity(key: String): Double? =
        prefs.getString("$key/opacity", null)?.toDoubleOrNull()?.coerceIn(0.1, 1.0)

    fun save(key: String, placements: Map<String, PadPlacement>, opacity: Double?) {
        val chord = placements[ACTION_CHORD_ID]
        val local = placements - ACTION_CHORD_ID
        prefs.edit().apply {
            if (chord == null) remove("$key/chord")
            else putString("$key/chord", ScreenPadLayout.encode(mapOf(ACTION_CHORD_ID to chord)))
            if (local.isEmpty() && chord != null) remove("$key/layout")
            else putString("$key/layout", ScreenPadLayout.encode(local))
            if (opacity == null) remove("$key/opacity") else putString("$key/opacity", opacity.toString())
        }.apply()
    }

    fun clear(key: String, keepChord: Boolean = false) {
        prefs.edit().remove("$key/layout").remove("$key/opacity")
            .apply { if (!keepChord) remove("$key/chord") }.apply()
    }

    private companion object {
        const val PREFS = "lunet_screen_pad"
    }
}

/**
 * Edit-mode bar over the pad: the hint and 「完成 · 恢复默认 · 不透明度 N%」. Gamepad-focusable
 * (focus starts on 「完成」); B / back also finish (handled by the Activity).
 */
internal class PadEditBar(
    activity: Activity,
    onDone: () -> Unit,
    onReset: () -> Unit,
    onOpacity: () -> Unit,
) : LinearLayout(activity) {
    val done: Button = LunetStyle.compactButton(LunetStyle.button(activity, HomeUiText.padEditDone, onDone), primary = true)
    private val opacity: Button = LunetStyle.compactButton(
        LunetStyle.button(activity, HomeUiText.padEditOpacity(ScreenPadLayout.DEFAULT_OPACITY), onOpacity))

    init {
        orientation = VERTICAL
        gravity = Gravity.CENTER_HORIZONTAL
        background = LunetStyle.toolbar(activity)
        setPadding(dp(12), dp(10), dp(12), dp(4))
        isClickable = true
        addView(LunetStyle.text(activity, HomeUiText.padEditHint, 14f).apply {
            accessibilityLiveRegion = ACCESSIBILITY_LIVE_REGION_POLITE
        })
        val row = LinearLayout(activity).apply { gravity = Gravity.CENTER }
        row.addView(done)
        row.addView(LunetStyle.compactButton(LunetStyle.button(activity, HomeUiText.padEditReset, onReset)),
            LayoutParams(-2, -2).apply { leftMargin = dp(8) })
        row.addView(opacity, LayoutParams(-2, -2).apply { leftMargin = dp(8) })
        addView(row, LayoutParams(-2, -2).apply { topMargin = dp(4) })
        visibility = GONE
    }

    fun showOpacity(value: Double) {
        opacity.text = HomeUiText.padEditOpacity(value)
    }
}

/**
 * Listeners of one shared poll ([PerfSampler]). Pure bookkeeping: the poll runs while
 * anyone listens and stops with the last one; a reading goes to the listeners of that moment.
 */
internal class SharedPoll<T> {
    private val listeners = LinkedHashSet<(T) -> Unit>()
    val active: Boolean get() = listeners.isNotEmpty()

    /** True when this listener starts the poll. */
    fun add(listener: (T) -> Unit): Boolean = listeners.add(listener) && listeners.size == 1

    /** True when this was the last listener (the poll stops). */
    fun remove(listener: (T) -> Unit): Boolean = listeners.remove(listener) && listeners.isEmpty()

    fun deliver(value: T) {
        listeners.toList().forEach { it(value) }
    }
}
