package com.langame.lunet

import android.os.Build
import android.view.Gravity
import android.view.ViewTreeObserver
import android.view.WindowInsets
import android.widget.FrameLayout
import android.widget.Toast

internal interface StreamTextTarget : StreamInputTarget {
    fun commitText(text: String)
}

/** One editor per opening. An old InputConnection cannot inject text into the next player. */
internal class StreamPhoneKeyboard(
    private val area: FrameLayout,
    private val viewport: StreamViewport,
    private val target: StreamTextTarget,
    private val authorized: () -> Boolean,
    private val resized: () -> Unit,
    private val dismissed: () -> Unit,
) : ImeOutput {
    private var open = false
    private val editor = GuestImeAnchor(area.context, this)
    var height = 0
        private set
    val visible get() = editor.keyboardVisible
    private val delivery = StreamImeDelivery(target::commitText) { button ->
        key(button, true, 0)
        key(button, false, 0)
    }

    override fun ready() = open && authorized()

    override fun send(op: GuestImeOp) {
        check(editor.hasWindowFocus() && editor.hasFocus()) { uiText(R.string.stream_focus_changed) }
        delivery.deliver(op)
    }

    override fun key(key: RemoteKey, down: Boolean, modifiers: Int) {
        check(ready() && (!down || editor.hasWindowFocus())) { uiText(R.string.stream_keyboard_closed) }
        target.keyboardKey(key, down, modifiers)
    }

    fun show() {
        open = true
        editor.onEdit = viewport.typing::edited
        viewport.onFieldClick = editor::onGuestClick
        editor.observeKeyboard { shown, inset ->
            if (!open) return@observeKeyboard
            if (!shown && visible) {
                editor.post { if (open) dismissed() }
            } else if (shown && (!visible || height != inset)) {
                editor.keyboardVisibilityChanged(true)
                height = inset
                resized()
            }
        }
        area.addView(editor, FrameLayout.LayoutParams(1, 1, Gravity.TOP or Gravity.START))
        editor.viewTreeObserver.addOnWindowFocusChangeListener(focus)
        editor.requestFocus()
        // A menu may still own the window until its dismiss animation completes.
        editor.post { if (open && editor.hasWindowFocus()) requestIme() }
        editor.postDelayed({
            if (open && !visible) {
                dismissed()
                Toast.makeText(area.context, uiText(R.string.stream_keyboard_unavailable), Toast.LENGTH_SHORT).show()
            }
        }, 3000L)
    }

    private val focus = ViewTreeObserver.OnWindowFocusChangeListener { focused ->
        if (focused && open && !visible) requestIme()
        if (!focused && visible) dismissed()
    }

    private fun requestIme() {
        if (!ready()) return dismissed()
        if (!editor.showKeyboard() && Build.VERSION.SDK_INT >= 30) {
            editor.windowInsetsController?.show(WindowInsets.Type.ime())
        }
        editor.requestApplyInsets()
    }

    fun close() {
        if (!open) return
        editor.releaseHeldKeys()
        open = false
        viewport.onFieldClick = null
        if (editor.viewTreeObserver.isAlive) editor.viewTreeObserver.removeOnWindowFocusChangeListener(focus)
        editor.keyboardVisibilityChanged(false)
        editor.hideKeyboard()
        area.removeView(editor)
        area.requestApplyInsets()
    }
}
