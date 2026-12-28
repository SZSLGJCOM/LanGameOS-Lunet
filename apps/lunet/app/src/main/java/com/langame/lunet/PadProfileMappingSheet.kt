package com.langame.lunet

import android.app.Activity
import android.widget.Button
import android.widget.LinearLayout

/** Select as many bindings as needed, then save them together. Back discards the draft. */
internal class PadProfileMappingSheet(
    private val activity: Activity,
    initial: PadProfile,
    private val save: (PadProfile) -> Unit,
) {
    private var draft = initial
    private val sheet = LunetSheet(activity, uiText(R.string.controls_keyboard_mapping), compact = true)
    private val sources = mutableMapOf<Int, Button>()
    private val left = tile(uiText(R.string.controls_left_stick)) { update(draft.copy(leftWasd = !draft.leftWasd)) }
    private val right = tile(uiText(R.string.controls_right_stick)) { update(draft.copy(rightMouse = !draft.rightMouse)) }

    fun show() {
        val done = LunetStyle.primary(tile(uiText(R.string.controls_save_mapping)) {
            sheet.dialog.dismiss()
            save(draft)
        })
        row(sheet, listOf(done, tile(uiText(R.string.controls_example_mapping)) { update(draft.keyboardExample()) },
            tile(uiText(R.string.controls_clear_mapping)) { update(draft.clearMapping()) }))
        sheet.section(uiText(R.string.controls_stick))
        row(sheet, listOf(left, right))
        sheet.section(uiText(R.string.controls_gamepad_buttons))
        for ((code, label) in PadProfile.sources) {
            sources[code] = tile(label) { selectTarget(code, label) }
        }
        sources.values.chunked(4).forEach { row(sheet, it) }
        sheet.text(uiText(R.string.controls_choose_output))
        update(draft)
        sheet.show()
    }

    private fun update(next: PadProfile) {
        draft = next
        mark(left, uiText(R.string.controls_left_stick), if (next.leftWasd) "WASD" else null)
        mark(right, uiText(R.string.controls_right_stick), if (next.rightMouse) uiText(R.string.controls_mouse) else null)
        for ((code, button) in sources) {
            mark(button, PadProfile.sources.getValue(code), next.bindings[code]?.label)
        }
    }

    private fun mark(button: Button, source: String, target: String?) {
        val output = target ?: uiText(R.string.controls_gamepad)
        button.text = "$source\n$output"
        button.contentDescription = uiText(R.string.controls_current_output, source, output)
        button.isSelected = target != null
    }

    private fun selectTarget(code: Int, label: String) {
        val picker = LunetSheet(activity, uiText(R.string.controls_assign, label), compact = true)
        val current = draft.bindings[code]
        picker.action(uiText(R.string.controls_keep_gamepad), selected = current == null) {
            update(draft.copy(bindings = draft.bindings - code))
        }
        fun choice(target: PadBinding) = tile(target.label) {
            picker.dialog.dismiss()
            update(draft.copy(bindings = draft.bindings + (code to target)))
        }.apply {
            isSelected = target == current
        }
        picker.section(uiText(R.string.controls_common_keys))
        PadBinding.common.chunked(4).forEach { row(picker, it.map(::choice)) }
        picker.section(uiText(R.string.controls_letters_digits))
        PadBinding.characters.chunked(6).forEach { row(picker, it.map(::choice)) }
        picker.show()
    }

    private fun tile(label: String, click: () -> Unit) = LunetStyle.button(activity, label, click).apply {
        background = LunetStyle.controlSurface(activity, radius = 12)
        setPadding(dp(2), dp(7), dp(2), dp(7))
    }

    private fun row(owner: LunetSheet, buttons: List<Button>) {
        owner.view(LinearLayout(activity).apply {
            for (button in buttons) {
                addView(button, LinearLayout.LayoutParams(0, -2, 1f).apply { setMargins(dp(2), dp(2), dp(2), dp(2)) })
            }
        })
    }
}
