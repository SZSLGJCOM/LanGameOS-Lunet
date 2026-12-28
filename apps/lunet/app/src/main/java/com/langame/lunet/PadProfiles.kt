package com.langame.lunet

import android.app.Activity
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.graphics.Canvas
import android.util.Log
import android.view.View
import android.widget.Toast

/** Keep the per-game mappings in the same reset/undo domain as the screen-pad editor. */
internal object PadProfiles {
    private fun prefs(context: Context) = context.getSharedPreferences("lunet_screen_pad", Context.MODE_PRIVATE)

    fun gameDefault(context: Context, key: String, source: String): PadProfile? {
        val settings = prefs(context)
        // An explicitly cleared mapping is still a player choice.
        val customized = settings.contains("$key/profile") || settings.contains("$key/layout") ||
            settings.contains("$key/opacity")
        return PadProfile.gameDefault(key, source, customized)
    }

    fun load(context: Context, key: String): PadProfile {
        val saved = prefs(context).getString("$key/profile", null) ?: return PadProfile()
        return try {
            PadProfileCodec.readSettings(saved)
        } catch (_: IllegalArgumentException) {
            Log.w("PadProfiles", "Unsupported controller settings. Using gamepad defaults.")
            PadProfile()
        }
    }

    fun clear(context: Context, key: String) {
        prefs(context).edit().remove("$key/profile").apply()
    }

    /** [pad] already includes the user's edits. Null placements leave them alone, an empty
     * map asks the owner to reset to the built-in layout, and a full map replaces the positions. */
    fun show(
        activity: Activity,
        key: String,
        profile: PadProfile,
        pad: VirtualPadView,
        onApply: (PadProfile, Map<String, PadPlacement>?, Double?) -> Unit,
    ) {
        val scope = if (key == "default") uiText(R.string.controls_default) else uiText(R.string.controls_this_game)
        PadProfileSheet(activity, scope, key, pad, profile) { next, placements, alpha ->
            if (next != profile) {
                prefs(activity).edit().putString("$key/profile", PadProfileCodec.settings(next)).apply()
            }
            onApply(next, placements, alpha)
        }.show()
    }
}

private class PadProfileSheet(
    private val activity: Activity,
    private val scope: String,
    private val key: String,
    pad: VirtualPadView,
    private val profile: PadProfile,
    private val onApply: (PadProfile, Map<String, PadPlacement>?, Double?) -> Unit,
) {
    private val controls = pad.profileControls
    private val opacity = pad.opacity
    private val choices = pad.actionChoices
    private val chord = pad.chord
    private val home = LunetSheet(activity, uiText(R.string.controls_screen_pad, scope), compact = true)
    private val aspect = activity.resources.displayMetrics.run { widthPixels.toFloat() / heightPixels.coerceAtLeast(1) }
    private val clipboard = activity.getSystemService(ClipboardManager::class.java)

    private fun apply(next: PadProfile, layout: Map<String, PadPlacement>? = null, alpha: Double? = null) {
        if (activity.isFinishing || activity.isDestroyed || !home.dialog.isShowing) return
        home.dialog.dismiss()
        onApply(next, layout, alpha)
    }

    fun show() {
        val ready = controls.any { it.kind != PadKind.Menu }
        home.action(uiText(R.string.controls_button_layout), enabled = ready, icon = R.drawable.ic_input_pad, dismissBeforeAction = false,
            description = if (ready) uiText(R.string.controls_layout_names) else uiText(R.string.controls_layout_loading)) {
            layouts()
        }
        val rolling = if (chord.rolling) uiText(R.string.controls_chord_enabled) else uiText(R.string.controls_chord_disabled)
        var chordEditor: android.app.Dialog? = null
        home.alsoOnClosing { chordEditor?.dismiss() }
        home.action(uiText(R.string.controls_chord_title), enabled = ready, icon = R.drawable.ic_touch, dismissBeforeAction = false,
            description = uiText(R.string.controls_chord_summary, rolling, chord.label(choices))) {
            chordEditor = showActionChordSheet(activity, choices, chord) { next ->
                if (next != chord) next.save(activity, key)
                apply(profile)
            }
        }
        home.action(uiText(R.string.controls_skin), icon = R.drawable.ic_display, description = profile.skin.label,
            dismissBeforeAction = false) {
            skins()
        }
        home.action(uiText(R.string.controls_keyboard_mapping), icon = R.drawable.ic_keyboard, dismissBeforeAction = false,
            description = if (profile.hasMapping) mappingSummary(profile) else uiText(R.string.controls_native_input)) {
            PadProfileMappingSheet(activity, profile) { apply(it) }.show()
        }
        home.action(uiText(R.string.controls_touch_mouse_enabled), icon = R.drawable.ic_input_mouse, selected = profile.allowPointer,
            description = if (profile.allowPointer) uiText(R.string.controls_touch_mouse_enabled_hint) else uiText(R.string.controls_touch_mouse_disabled_hint),
            dismissBeforeAction = false) {
            apply(profile.copy(allowPointer = !profile.allowPointer))
        }
        home.section(uiText(R.string.controls_community))
        home.action(uiText(R.string.controls_copy_code), enabled = ready, dismissBeforeAction = false,
            description = uiText(R.string.controls_copy_code_hint)) { copy() }
        home.action(uiText(R.string.controls_import_code), enabled = ready, dismissBeforeAction = false,
            description = uiText(R.string.controls_import_code_hint)) { pasteCode() }
        home.show()
    }

    private fun layouts() {
        val choices = LunetSheet(activity, uiText(R.string.controls_button_layout), compact = true)
        for (preset in PadProfilePreset.entries) {
            val positions = preset.placements(controls, aspect)
            choices.action(preset.label, description = preset.description, dismissBeforeAction = false) {
                val confirm = LunetSheet(activity, preset.label, compact = true)
                if (positions.isNotEmpty()) {
                    confirm.view(preview(profile, ScreenPadLayout.applyPlacements(controls, positions), opacity))
                }
                confirm.text(uiText(R.string.controls_apply_layout_hint, scope))
                confirm.action(uiText(R.string.controls_apply_layout)) {
                    choices.dialog.dismiss()
                    apply(profile, positions)
                }
                confirm.action(uiText(R.string.controls_choose_again)) {}
                confirm.show()
            }
        }
        choices.show()
    }

    private fun skins() {
        val sheet = LunetSheet(activity, uiText(R.string.controls_skin), compact = true)
        for (skin in PadSkin.entries) {
            val next = profile.copy(skin = skin)
            sheet.action(skin.label, selected = profile.skin == skin) { apply(next) }
            if (controls.isNotEmpty()) sheet.view(preview(next, controls, opacity))
        }
        sheet.show()
    }

    private fun preview(next: PadProfile, positions: List<PadControl>, alpha: Double) = object : View(activity) {
        private val painter = PadPainter()
        private val labels = next.bindings.mapValues { it.value.label }

        init {
            background = LunetStyle.shape(activity, LunetStyle.background, 12)
            importantForAccessibility = IMPORTANT_FOR_ACCESSIBILITY_NO
        }

        override fun onMeasure(widthMeasureSpec: Int, heightMeasureSpec: Int) {
            val width = MeasureSpec.getSize(widthMeasureSpec)
            setMeasuredDimension(width, (width / aspect.coerceAtLeast(1f)).toInt())
        }

        override fun onDraw(canvas: Canvas) {
            painter.preview(canvas, positions, width, height, next.skin, alpha.toFloat(), labels)
        }
    }

    private fun copy() {
        val code = try {
            PadProfileCodec.share(profile, controls, opacity)
        } catch (_: IllegalArgumentException) {
            return notice(uiText(R.string.controls_share_failed))
        }
        try {
            clipboard.setPrimaryClip(ClipData.newPlainText(uiText(R.string.controls_clipboard_title), code))
            notice(uiText(R.string.controls_code_copied))
        } catch (_: SecurityException) {
            notice(uiText(R.string.controls_clipboard_write_failed))
        }
    }

    private fun pasteCode() {
        val text = try {
            clipboard.primaryClip?.takeIf { it.itemCount == 1 }?.getItemAt(0)?.text
        } catch (_: SecurityException) {
            return notice(uiText(R.string.controls_clipboard_read_failed))
        }
        if (text.isNullOrBlank()) return notice(uiText(R.string.controls_code_required))
        if (text.length > PadProfileCodec.MAX_LENGTH) return notice(uiText(R.string.controls_code_too_long))
        val incoming = try {
            PadProfileCodec.readShare(text.toString().trim(), controls)
        } catch (_: IllegalArgumentException) {
            return notice(uiText(R.string.controls_code_invalid))
        }
        val next = incoming.profile
        val positions = ScreenPadLayout.applyPlacements(controls, incoming.placements)
        val pointer = if (next.allowPointer) uiText(R.string.controls_touch_mouse_enabled) else uiText(R.string.controls_touch_mouse_disabled)
        val confirm = LunetSheet(activity, uiText(R.string.controls_preview), compact = true)
        confirm.view(preview(next, positions, incoming.opacity))
        confirm.text(uiText(R.string.controls_preview_summary, next.skin.label, ScreenPadLayout.percent(incoming.opacity), pointer))
        confirm.section(uiText(R.string.controls_keyboard_mapping))
        if (next.hasMapping) {
            confirm.text(mappingSummary(next))
            if (next.bindings.isNotEmpty()) {
                confirm.text(next.bindings.entries.joinToString("    ") { (code, target) ->
                    "${PadProfile.sources.getValue(code)} → ${target.label}"
                })
            }
        } else {
            confirm.text(uiText(R.string.controls_native_input))
        }
        confirm.action(uiText(R.string.controls_apply_scope, scope), description = uiText(R.string.controls_replace_hint)) {
            apply(next, incoming.placements, incoming.opacity)
        }
        confirm.action(uiText(R.string.controls_cancel_import)) {}
        confirm.show()
    }

    private fun mappingSummary(next: PadProfile) = buildList {
        if (next.leftWasd) add(uiText(R.string.controls_wasd))
        if (next.rightMouse) add(uiText(R.string.controls_stick_mouse))
        if (next.bindings.isNotEmpty()) add(uiQuantity(R.plurals.controls_button_count, next.bindings.size, next.bindings.size))
    }.joinToString(" · ")

    private fun notice(text: String) = Toast.makeText(activity, text, Toast.LENGTH_SHORT).show()
}
