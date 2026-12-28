package com.langame.lunet

import android.app.Activity
import android.app.AlertDialog
import android.text.InputType
import android.view.Gravity
import android.view.View
import android.view.ViewTreeObserver
import android.view.WindowManager
import android.view.inputmethod.EditorInfo
import android.widget.LinearLayout

/** Keep the draft local until the user sends the whole message. */
internal fun showRemoteTextComposer(
    activity: Activity,
    onOccludedHeight: (Int) -> Unit = {},
    send: (String) -> Boolean,
): AlertDialog {
    val editor = LunetStyle.input(activity, uiText(R.string.stream_text_hint)).apply {
        contentDescription = uiText(R.string.stream_outgoing_text)
        inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_FLAG_CAP_SENTENCES
        imeOptions = EditorInfo.IME_ACTION_SEND or EditorInfo.IME_FLAG_NO_FULLSCREEN or
            EditorInfo.IME_FLAG_NO_EXTRACT_UI or EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING
        isSaveEnabled = false
    }
    val feedback = LunetStyle.text(activity, "", 13f, LunetStyle.warning).apply {
        visibility = View.GONE
        accessibilityLiveRegion = View.ACCESSIBILITY_LIVE_REGION_POLITE
        setPadding(context.dp(12), context.dp(2), context.dp(12), context.dp(4))
    }
    editor.onTextEdited { feedback.visibility = View.GONE }
    val row = LinearLayout(activity).apply {
        gravity = Gravity.CENTER_VERTICAL
        isBaselineAligned = false
    }
    val content = LinearLayout(activity).apply {
        orientation = LinearLayout.VERTICAL
        setPadding(context.dp(8), context.dp(4), context.dp(8), context.dp(4))
        addView(feedback, LinearLayout.LayoutParams(-1, -2))
        addView(row, LinearLayout.LayoutParams(-1, -2))
    }
    val dialog = AlertDialog.Builder(activity).setView(content).create()
    val window = requireNotNull(dialog.window).apply {
        setGravity(Gravity.BOTTOM or Gravity.CENTER_HORIZONTAL)
        setBackgroundDrawable(LunetStyle.shape(activity, radius = 0))
        clearFlags(WindowManager.LayoutParams.FLAG_DIM_BEHIND)
        setSoftInputMode(WindowManager.LayoutParams.SOFT_INPUT_STATE_ALWAYS_VISIBLE or
            WindowManager.LayoutParams.SOFT_INPUT_ADJUST_RESIZE)
    }
    fun reject(message: String) { feedback.text = message; feedback.visibility = View.VISIBLE }
    fun submit() {
        if (!dialog.isShowing) return
        val text = editor.text.toString()
        if (text.isEmpty()) { reject(uiText(R.string.stream_text_required)); return }
        if (!text.fitsGuestTextLimit()) { reject(uiText(R.string.stream_send_too_long)); return }
        if (text.any { it.isISOControl() }) { reject(uiText(R.string.stream_send_unsupported)); return }
        if (send(text)) { editor.text.clear(); dialog.dismiss() }
        else reject(uiText(R.string.stream_send_failed))
    }
    row.addView(LunetStyle.compactButton(LunetStyle.button(activity, uiText(R.string.action_cancel)) { dialog.dismiss() }))
    row.addView(editor, LinearLayout.LayoutParams(0, -2, 1f).apply { setMargins(activity.dp(8), 0, activity.dp(8), 0) })
    row.addView(LunetStyle.compactButton(LunetStyle.button(activity, uiText(R.string.stream_send), ::submit), primary = true))
    editor.setOnEditorActionListener { _, action, _ ->
        if (action == EditorInfo.IME_ACTION_SEND) { submit(); true } else false
    }
    editor.requestFocus()

    // The dialog and video are separate windows. The IME can move the floating
    // window without changing the layout of the editor inside it.
    val host = activity.window.decorView
    val bar = window.decorView
    val position = IntArray(2)
    var lastHeight = 0
    val placement = ViewTreeObserver.OnPreDrawListener {
        host.getLocationOnScreen(position)
        val bottom = position[1] + host.height
        bar.getLocationOnScreen(position)
        val height = (bottom - position[1]).coerceIn(0, host.height)
        if (dialog.isShowing && height != lastHeight) {
            lastHeight = height
            onOccludedHeight(height)
        }
        true
    }
    bar.viewTreeObserver.addOnPreDrawListener(placement)
    dialog.setOnDismissListener {
        bar.viewTreeObserver.removeOnPreDrawListener(placement)
        editor.text.clear()
        onOccludedHeight(0)
    }
    dialog.show()
    window.setLayout(WindowManager.LayoutParams.MATCH_PARENT, WindowManager.LayoutParams.WRAP_CONTENT)
    return dialog
}
