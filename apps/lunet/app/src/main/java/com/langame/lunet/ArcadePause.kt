package com.langame.lunet

import android.app.Activity
import android.app.Dialog
import android.graphics.Color
import android.graphics.Typeface
import android.text.format.DateFormat
import android.text.format.DateUtils
import android.util.TypedValue
import android.view.Gravity
import android.view.InputDevice
import android.view.KeyEvent
import android.view.MotionEvent
import android.view.View
import android.widget.Button
import android.widget.FrameLayout
import android.widget.LinearLayout
import android.widget.LinearLayout.LayoutParams as Row

/** Single-slot cabinet controls. Only the time retrieved by the session worker is shown. */
internal fun arcadePauseSheet(
    activity: Activity,
    title: String,
    savedAt: Long?,
    onState: ((save: Boolean) -> Unit)?,
    onExit: () -> Unit,
    pad: ArcadePad,
    autoHide: PadAutoHide,
): LunetSheet {
    val sheet = LunetSheet(activity, title, compact = true)
    val usingGamepad = autoHide.hidden
    val compact = activity.resources.configuration.screenHeightDp < 390
    val hints = HintBar(activity).apply {
        tag = "arcade-pad-hints"
        hint = activity.getString(R.string.arcade_player_help)
        visibility = if (usingGamepad) View.VISIBLE else View.GONE
    }
    val content = object : LinearLayout(activity) {
        init {
            orientation = VERTICAL
            setPadding(dp(2), 0, dp(2), if (compact) 0 else dp(4))
        }
        override fun dispatchTouchEvent(event: MotionEvent): Boolean {
            if (event.actionMasked == MotionEvent.ACTION_DOWN) {
                // A deliberate tap in the menu also applies to a reopened save sheet and resume.
                autoHide.reset()
                hints.visibility = GONE
            }
            return super.dispatchTouchEvent(event)
        }
    }
    fun row(height: Int, top: Int) = Row(-1, activity.dp(height)).apply {
        topMargin = activity.dp(if (compact) minOf(top, 4) else top)
    }
    val status = LinearLayout(activity).apply { gravity = Gravity.CENTER_VERTICAL }
    val paused = LunetStyle.text(activity, activity.getString(R.string.arcade_player_paused), 13f, LunetStyle.accent).apply {
        typeface = Typeface.create(Typeface.DEFAULT, 650, false)
        val icon = context.getDrawable(R.drawable.ic_arcade_pause)!!.mutate().apply {
            setTint(LunetStyle.accent)
            setBounds(0, 0, dp(14), dp(14))
        }
        setCompoundDrawablesRelative(icon, null, null, null)
        compoundDrawablePadding = dp(5)
    }
    status.addView(paused)
    val stamp = when {
        onState == null -> activity.getString(R.string.arcade_lan_no_state)
        savedAt == null -> activity.getString(R.string.arcade_player_no_state)
        savedAt == 0L -> activity.getString(R.string.arcade_player_saved)
        else -> {
            val stamp = if (DateUtils.isToday(savedAt)) {
                uiText(R.string.arcade_ui_today, DateFormat.format("HH:mm", savedAt))
            } else DateFormat.format(uiText(R.string.arcade_ui_full_time), savedAt)
            activity.getString(R.string.arcade_player_last_save, stamp)
        }
    }
    status.addView(LunetStyle.text(activity, stamp, 12f, LunetStyle.secondary).apply {
        gravity = Gravity.END
        accessibilityLiveRegion = View.ACCESSIBILITY_LIVE_REGION_POLITE
    }, Row(0, -2, 1f).apply { marginStart = activity.dp(8) })
    content.addView(status, Row(-1, -2).apply { setMargins(activity.dp(4), activity.dp(4), activity.dp(4), 0) })

    fun action(label: String, icon: Int, tag: String, primary: Boolean = false, click: () -> Unit) =
        LunetStyle.pageAction(LunetStyle.button(activity, label, click), icon, primary).apply {
            this.tag = tag
            contentDescription = label
            isFocusableInTouchMode = false
            minWidth = dp(124)
            setHorizontallyScrolling(false)
            compoundDrawablePadding = dp(4)
            setPadding(dp(10), 0, dp(10), 0)
            setAutoSizeTextTypeUniformWithConfiguration(11, 14, 1, TypedValue.COMPLEX_UNIT_SP)
        }
    fun actionRow(first: Button, second: Button, top: Int) {
        val actions = LinearLayout(activity)
        // Bound each label to half the sheet without stretching the pills on wide screens.
        fun cell(button: Button, alignment: Int) = FrameLayout(activity).apply {
            addView(button, FrameLayout.LayoutParams(-2, -1, alignment))
        }
        actions.addView(cell(first, Gravity.END), Row(0, -1, 1f))
        actions.addView(cell(second, Gravity.START), Row(0, -1, 1f).apply { marginStart = activity.dp(10) })
        content.addView(actions, row(LunetStyle.TOOL_DP, top))
    }

    val resume = action(HomeUiText.resumeSession, R.drawable.ic_play, "arcade-resume", primary = true) {
        sheet.dialog.dismiss()
    }.apply { isFocusedByDefault = true }
    var editor: Dialog? = null
    sheet.alsoOnClosing { editor?.dismiss() }
    val layout = action(activity.getString(R.string.arcade_player_layout), R.drawable.ic_library_tune, "arcade-layout") {
        if (editor == null) {
            editor = showArcadePadLayout(activity, pad).apply { setOnDismissListener { editor = null } }
        }
    }
    actionRow(resume, layout, 8)
    if (usingGamepad) resume.post { if (resume.isShown) resume.requestFocus() }

    if (onState != null) {
        val saveLabel = if (savedAt == null) R.string.arcade_player_save else R.string.arcade_player_replace
        val save = action(activity.getString(saveLabel), R.drawable.ic_save_archive, "arcade-save") { onState(true) }
        val load = action(activity.getString(R.string.arcade_player_load), R.drawable.ic_arcade_load, "arcade-load") {
            onState(false)
        }
        if (savedAt == null) {
            load.isEnabled = false
            load.isFocusable = false
            load.alpha = LunetStyle.disabledAlpha
            load.contentDescription = activity.getString(R.string.arcade_player_load_unavailable)
        }
        actionRow(save, load, 0)
    }

    val exitLabel = activity.getString(R.string.arcade_player_exit)
    val note = activity.getString(if (onState == null) R.string.arcade_lan_exit_note else R.string.arcade_player_exit_note)
    val exit = LinearLayout(activity).apply {
        tag = "arcade-exit"
        gravity = Gravity.CENTER_VERTICAL
        minimumHeight = dp(LunetStyle.TOOL_DP)
        isFocusable = true
        contentDescription = uiText(R.string.label_and_description, exitLabel, note)
        background = LunetStyle.interactive(activity, Color.TRANSPARENT, 12, borderColor = Color.TRANSPARENT)
        setPadding(dp(12), 0, dp(12), 0)
        setOnClickListener { onExit() }
        LunetStyle.pressFeedback(this)
    }
    exit.addView(LunetStyle.text(activity, exitLabel, 14f, LunetStyle.danger).apply {
        val icon = context.getDrawable(R.drawable.ic_arcade_exit)!!.mutate().apply {
            setTint(LunetStyle.danger)
            setBounds(0, 0, dp(19), dp(19))
        }
        setCompoundDrawablesRelative(icon, null, null, null)
        compoundDrawablePadding = dp(8)
        importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO
    })
    exit.addView(LunetStyle.text(activity, note, 12f, LunetStyle.secondary).apply {
        gravity = Gravity.END
        importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO
    }, Row(0, -2, 1f).apply { marginStart = activity.dp(6) })
    content.addView(exit, Row(-1, -2).apply { topMargin = activity.dp(2) })
    content.addView(hints, row(24, if (compact) 0 else 2))

    sheet.dialog.setOnKeyListener { _, _, event ->
        if (event.action == KeyEvent.ACTION_DOWN && (event.isFromSource(InputDevice.SOURCE_GAMEPAD) ||
                event.isFromSource(InputDevice.SOURCE_DPAD) || KeyEvent.isGamepadButton(event.keyCode))) {
            autoHide.onGamepadInput(android.os.SystemClock.uptimeMillis())
            hints.visibility = View.VISIBLE
            if (sheet.dialog.currentFocus == null) resume.requestFocus()
        }
        when {
            GamepadUi.isBack(event) -> { sheet.dialog.dismiss(); true }
            else -> GamepadUi.dispatchConfirm(sheet.dialog.window!!.decorView, event)
        }
    }
    return sheet.view(content)
}
