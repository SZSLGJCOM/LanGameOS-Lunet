package com.langame.lunet

import android.app.Activity
import android.app.Dialog
import android.content.res.ColorStateList
import android.view.View
import android.widget.Button
import android.widget.LinearLayout
import android.widget.Switch

/** Edits a draft. Back, close and cancel leave both the gesture and the extra button unchanged. */
internal fun showActionChordSheet(
    activity: Activity,
    choices: Map<Int, String>,
    initial: ActionChord,
    onApply: (ActionChord) -> Unit,
): Dialog {
    val sheet = LunetSheet(activity, uiText(R.string.controls_chord_title), compact = true)
    val rolling = Switch(activity).apply {
        tag = "action-chord-rolling"
        text = uiText(R.string.controls_chord_slide)
        textSize = 16f
        setTextColor(LunetStyle.foreground)
        val states = arrayOf(intArrayOf(android.R.attr.state_checked), intArrayOf())
        thumbTintList = ColorStateList(states, intArrayOf(LunetStyle.accentStrong, LunetStyle.muted))
        trackTintList = ColorStateList(states, intArrayOf(0xff737373.toInt(), LunetStyle.border))
        minHeight = dp(LunetStyle.TOOL_DP)
        setPadding(dp(12), 0, dp(12), 0)
        isChecked = initial.rolling
        isFocusedByDefault = true
    }
    sheet.view(rolling)
    sheet.text(uiText(R.string.controls_chord_slide_hint))

    var draft = initial
    val buttons = mutableMapOf<Int, Button>()
    val summary = LunetStyle.text(activity, "", 15f).apply {
        tag = "action-chord-summary"
        accessibilityLiveRegion = View.ACCESSIBILITY_LIVE_REGION_POLITE
        setPadding(dp(12), dp(8), dp(12), dp(8))
    }
    sheet.view(summary)

    fun button(id: String, label: String, click: () -> Unit) = LunetStyle.button(activity, label, click).apply {
        tag = "action-chord-$id"
        setPadding(dp(4), dp(6), dp(4), dp(6))
    }
    fun row(items: List<Button>) {
        sheet.view(LinearLayout(activity).apply {
            isBaselineAligned = false
            for (item in items) {
                addView(item, LinearLayout.LayoutParams(0, -2, 1f).apply {
                    setMargins(dp(3), dp(2), dp(3), dp(2))
                })
            }
        })
    }

    val save = LunetStyle.primary(button("save", uiText(R.string.action_save)) {
        if (draft.keys.size != 1 && sheet.dialog.isShowing && !activity.isFinishing && !activity.isDestroyed) {
            sheet.dialog.dismiss()
            onApply(draft.copy(rolling = rolling.isChecked))
        }
    })
    // Keep a saved chord from another layout intact until the player explicitly replaces or clears it.
    fun visibleKeys() = draft.keys.takeIf { choices.keys.containsAll(it) }.orEmpty()
    fun update(keys: Set<Int>) {
        draft = draft.copy(keys = keys)
        val visible = visibleKeys()
        for ((code, item) in buttons) item.isSelected = code in visible
        save.isEnabled = keys.size != 1
        save.alpha = if (save.isEnabled) 1f else LunetStyle.disabledAlpha
        summary.setTextColor(if (save.isEnabled) LunetStyle.foreground else LunetStyle.warning)
        summary.text = when {
            keys.isNotEmpty() && visible.isEmpty() -> uiText(R.string.controls_chord_inactive)
            choices.size < 2 -> uiText(R.string.controls_chord_not_enough)
            keys.isEmpty() -> uiText(R.string.controls_chord_empty)
            keys.size == 1 -> uiText(R.string.controls_chord_select_more, choices.getValue(keys.single()))
            else -> uiText(R.string.controls_chord_preview, draft.label(choices))
        }
    }
    if (choices.size >= 2) {
        for ((code, label) in choices) {
            buttons[code] = button("key-$code", label) {
                val keys = visibleKeys()
                update(if (code in keys) keys - code else keys + code)
            }.apply {
                background = LunetStyle.controlSurface(activity, radius = 12)
                contentDescription = uiText(R.string.controls_action_button, label)
            }
        }
        buttons.values.chunked(if (choices.size in 5..6) 3 else 4).forEach(::row)
    }
    val clear = button("clear", uiText(R.string.controls_clear)) { update(emptySet()) }
    val cancel = button("cancel", uiText(R.string.action_cancel)) { sheet.dialog.dismiss() }
    row(listOf(clear, cancel, save))
    update(initial.keys)
    return sheet.show()
}
