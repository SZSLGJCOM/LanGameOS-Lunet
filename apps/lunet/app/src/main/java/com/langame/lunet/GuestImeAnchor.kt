package com.langame.lunet

import android.content.Context
import android.graphics.Rect
import android.text.Selection
import android.util.Log
import android.widget.Toast
import android.view.KeyEvent
import android.view.View
import android.view.inputmethod.BaseInputConnection
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputConnection
import android.view.inputmethod.InputMethodManager

internal interface ImeOutput {
    val commitPrintingKeys: Boolean get() = false
    fun ready(): Boolean
    fun send(op: GuestImeOp)
    fun key(key: RemoteKey, down: Boolean, modifiers: Int)
}

/** Composition stays on Android until the IME commits or finishes it. */
internal class GuestImeAnchor(
    context: Context,
    output: ImeOutput,
) : View(context) {
    constructor(
        context: Context,
        handle: () -> Long,
        deliver: (Long, GuestImeOp) -> Unit = ::deliverGuestIme,
    ) : this(context, object : ImeOutput {
        override val commitPrintingKeys = true
        override fun ready() = handle() != 0L
        override fun send(op: GuestImeOp) = deliver(handle(), op)
        override fun key(key: RemoteKey, down: Boolean, modifiers: Int) =
            NativeBridge.keyboardKey(handle(), key.scanCode, key.extended, down, modifiers)
    })

    var onEdit: (() -> Unit)? = null
    private val connection = GuestImeConnection(this, output)
    var keyboardVisible = false
        private set

    init {
        isFocusable = true
        isFocusableInTouchMode = true
        importantForAccessibility = IMPORTANT_FOR_ACCESSIBILITY_NO
    }

    override fun onCheckIsTextEditor(): Boolean = true

    override fun onCreateInputConnection(outAttrs: EditorInfo): InputConnection {
        outAttrs.imeOptions = EditorInfo.IME_FLAG_NO_FULLSCREEN or EditorInfo.IME_FLAG_NO_EXTRACT_UI or
            EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING or EditorInfo.IME_ACTION_NONE
        outAttrs.inputType = EditorInfo.TYPE_CLASS_TEXT or EditorInfo.TYPE_TEXT_FLAG_NO_SUGGESTIONS
        outAttrs.initialSelStart = Selection.getSelectionStart(connection.editable)
        outAttrs.initialSelEnd = Selection.getSelectionEnd(connection.editable)
        return connection
    }

    override fun getFocusedRect(rect: Rect) {
        // Local caret of this 1x1 editor. The view itself must sit at the visible
        // safe top: a bottom-anchored pixel plus adjustPan translates the whole
        // SurfaceView and hides the top of the guest pixmap.
        rect.set(0, 0, width.coerceAtLeast(1), height.coerceAtLeast(1))
    }

    override fun requestRectangleOnScreen(rectangle: Rect, immediate: Boolean): Boolean {
        rectangle.set(0, 0, width.coerceAtLeast(1), height.coerceAtLeast(1))
        return super.requestRectangleOnScreen(rectangle, immediate)
    }

    @Volatile var userHidKeyboard: Boolean = false

    fun showKeyboard(): Boolean {
        if (!requestFocus()) return false
        val imm = context.getSystemService(Context.INPUT_METHOD_SERVICE) as InputMethodManager
        return imm.showSoftInput(this, 0)
    }

    fun keyboardVisibilityChanged(visible: Boolean) {
        if (keyboardVisible == visible) return
        keyboardVisible = visible
        if (!visible) connection.reset()
    }

    /** A click may put the guest caret in a different field. Never reuse the previous field's text. */
    fun onGuestClick() {
        if (!keyboardVisible || connection.editable.isNullOrEmpty()) return
        connection.reset()
        context.getSystemService(InputMethodManager::class.java)?.restartInput(this)
    }

    fun hideKeyboard() {
        val imm = context.getSystemService(Context.INPUT_METHOD_SERVICE) as InputMethodManager
        imm.hideSoftInputFromWindow(windowToken, 0)
    }

    /** Some IMEs have no surrounding text to delete when the game supplied the name. */
    fun backspace() {
        if (keyboardVisible) connection.deleteSurroundingTextInCodePoints(1, 0)
    }

    override fun onKeyPreIme(keyCode: Int, event: KeyEvent): Boolean {
        if (keyboardVisible && keyCode == KeyEvent.KEYCODE_BACK && event.action == KeyEvent.ACTION_UP) {
            userHidKeyboard = true
            hideKeyboard()
            return true
        }
        return super.onKeyPreIme(keyCode, event)
    }

    fun releaseHeldKeys() {
        connection.releaseHeldKeys()
    }

    fun engineeringInputConnection(): InputConnection = connection
}

private class GuestImeConnection(
    private val view: GuestImeAnchor,
    private val output: ImeOutput,
) : BaseInputConnection(view, true) {
    private val held = LinkedHashSet<RemoteKey>()
    private var sequence = GuestImeSequence()
    private var pendingStart = -1

    override fun beginBatchEdit(): Boolean {
        apply(sequence.beginBatchEdit())
        return true
    }

    override fun endBatchEdit(): Boolean {
        if (sequence.batchDepth == 0) return false
        apply(sequence.endBatchEdit())
        updateSelection()
        return sequence.batchDepth > 0
    }

    private fun updateSelection() {
        if (sequence.batchDepth != 0) return
        val text = editable ?: return
        view.context.getSystemService(InputMethodManager::class.java)?.updateSelection(
            view, Selection.getSelectionStart(text), Selection.getSelectionEnd(text),
            getComposingSpanStart(text), getComposingSpanEnd(text),
        )
    }

    override fun setSelection(start: Int, end: Int): Boolean {
        val text = editable ?: return false
        val old = Selection.getSelectionStart(text)
        if (start == old && end == Selection.getSelectionEnd(text)) return true
        if (start !in 0..text.length || end !in 0..text.length) return false
        val composing = getComposingSpanStart(text)
        if (composing >= 0) {
            val span = composing..getComposingSpanEnd(text)
            if (start !in span || end !in span) return false
        } else {
            // The guest exposes relative keys, not arbitrary Android selection ranges.
            if (start != end || old < 0 || old != Selection.getSelectionEnd(text)) return false
            if (start in 1 until text.length && Character.isSurrogatePair(text[start - 1], text[start])) return false
            val steps = if (start < old) -Character.codePointCount(text, start, old)
                else Character.codePointCount(text, old, start)
            if (!apply(sequence.moveCursor(steps))) return false
        }
        val changed = super.setSelection(start, end)
        if (changed) updateSelection()
        return changed
    }

    override fun setComposingText(text: CharSequence?, newCursorPosition: Int): Boolean {
        val local = super.setComposingText(text, newCursorPosition)
        apply(sequence.setComposingText(text))
        return local
    }

    override fun finishComposingText(): Boolean {
        if (sequence.batchDepth > 0 && sequence.preedit.isNotEmpty()) {
            pendingStart = getComposingSpanStart(editable ?: return false)
        }
        val local = super.finishComposingText()
        return apply(sequence.finishComposingText()) && local
    }

    override fun sendKeyEvent(event: KeyEvent): Boolean {
        if (event.action != KeyEvent.ACTION_DOWN && event.action != KeyEvent.ACTION_UP) return false
        val down = event.action == KeyEvent.ACTION_DOWN
        val modifiers = remoteModifiers(event)
        // Use the text queue for soft edit keys. Raw key events are drained first by
        // the compositor and would overtake a just-committed character.
        val key = remoteKey(event.keyCode)
        if (modifiers == 0 && (key == null || key !in held)) {
            when (event.keyCode) {
                KeyEvent.KEYCODE_DEL -> return !down || deleteSurroundingTextInCodePoints(1, 0)
                KeyEvent.KEYCODE_FORWARD_DEL -> return !down || deleteSurroundingTextInCodePoints(0, 1)
                KeyEvent.KEYCODE_ENTER -> return !down || performEditorAction(EditorInfo.IME_ACTION_NONE)
                KeyEvent.KEYCODE_DPAD_LEFT -> return !down || arrow(-1)
                KeyEvent.KEYCODE_DPAD_RIGHT -> return !down || arrow(1)
            }
        }
        // Some phone keyboards use sendKeyEvent for letters or digits. Their
        // down/up pair must not jump ahead of a queued backspace in a local game.
        if (output.commitPrintingKeys && (modifiers == 0 || modifiers == 4) &&
            (key == null || key !in held) && held.none { it.modifier != 0 } &&
            sequence.preedit.isEmpty() && sequence.unsyncedAccepted.isEmpty()
        ) {
            val char = event.unicodeChar
            if (char in 0x20..0x7e) return !down || commitText(char.toChar().toString(), 1)
        }
        return emitMapped(event.keyCode, down, modifiers)
    }

    private fun arrow(step: Int): Boolean {
        val text = editable ?: return false
        val cursor = Selection.getSelectionStart(text)
        if (cursor < 0) return false
        if ((step < 0 && cursor == 0) || (step > 0 && cursor == text.length)) {
            if (sequence.preedit.isNotEmpty() || !apply(sequence.moveCursor(step))) return false
            text.clear()
            updateSelection()
            return true
        }
        val next = Character.offsetByCodePoints(text, cursor, step)
        return setSelection(next, next)
    }

    override fun deleteSurroundingText(beforeLength: Int, afterLength: Int) =
        delete(beforeLength, afterLength, codePoints = false)

    override fun deleteSurroundingTextInCodePoints(beforeLength: Int, afterLength: Int) =
        delete(beforeLength, afterLength, codePoints = true)

    private fun delete(before: Int, after: Int, codePoints: Boolean): Boolean {
        val text = editable ?: return false
        val a = Selection.getSelectionStart(text)
        val b = Selection.getSelectionEnd(text)
        val left = minOf(a, b)
        val right = maxOf(a, b)
        val composing = getComposingSpanStart(text)
        val edit = guestImeDeletion(text, left, right, before, after, codePoints,
            composing, getComposingSpanEnd(text)) ?: return false
        if (edit.before != 0 || edit.after != 0) {
            if (!apply(sequence.delete(edit.before, edit.after))) return false
        }
        if (edit.end > right) text.delete(right, edit.end)
        if (edit.start < left) text.delete(edit.start, left)
        if (composing >= 0) {
            val start = getComposingSpanStart(text)
            val end = getComposingSpanEnd(text)
            val remaining = if (start >= 0 && end > start) text.subSequence(start, end).toString() else ""
            if (remaining != sequence.preedit) apply(sequence.setComposingText(remaining))
        }
        updateSelection()
        return true
    }

    override fun commitText(text: CharSequence?, newCursorPosition: Int): Boolean {
        // Empty commits cancel preedit in both engines. A rejected submission must
        // not leave the IME believing it can delete text the guest never received.
        val replace = sequence.unsyncedAccepted
        if (!apply(sequence.commitText(text))) return false
        // A batched finish removes Android's span before the IME supplies the
        // replacement. Restore it so the old spelling is replaced, not appended.
        if (replace.isNotEmpty() && pendingStart >= 0) {
            super.setComposingRegion(pendingStart, pendingStart + replace.length)
        }
        pendingStart = -1
        return super.commitText(text, newCursorPosition)
    }

    override fun performEditorAction(actionCode: Int): Boolean {
        if (sequence.preedit.isNotEmpty() && !finishComposingText()) return false
        return apply(sequence.performEditorAction())
    }

    fun reset() {
        releaseHeldKeys()
        if (sequence.preedit.isNotEmpty() || sequence.unsyncedAccepted.isNotEmpty()) {
            apply(sequence.commitText(""))
        }
        while (sequence.batchDepth > 0) apply(sequence.endBatchEdit())
        sequence = GuestImeSequence()
        pendingStart = -1
        editable?.let {
            removeComposingSpans(it)
            it.clear()
            Selection.setSelection(it, 0)
        }
        updateSelection()
    }

    fun releaseHeldKeys() {
        if (!output.ready()) {
            held.clear()
            return
        }
        for (key in held.toList()) {
            try {
                output.key(key, false, 0)
            } catch (_: IllegalStateException) {
                break
            }
        }
        held.clear()
    }

    private fun apply(op: GuestImeOp): Boolean {
        if (!output.ready()) return false
        val editsText = op is GuestImeOp.Commit && op.delivered || op is GuestImeOp.Delete ||
            op is GuestImeOp.MoveCursor || op == GuestImeOp.Enter || op is GuestImeOp.Finish && op.accepted.isNotEmpty() ||
            op is GuestImeOp.EndBatch && op.accepted.isNotEmpty()
        return try {
            output.send(op)
            if (editsText) view.onEdit?.invoke()
            true
        } catch (failure: IllegalStateException) {
            Log.i(TAG, "guest IME ${op.javaClass.simpleName} rejected: ${failure.message}")
            if (editsText) {
                Toast.makeText(view.context, uiText(R.string.session_input_failed, failure.message), Toast.LENGTH_LONG).show()
            }
            false
        }
    }

    private fun emitMapped(keyCode: Int, pressed: Boolean, modifiers: Int): Boolean {
        if (!output.ready()) return false
        val key = remoteKey(keyCode) ?: return false
        try {
            output.key(key, pressed, modifiers)
        } catch (_: IllegalStateException) {
            return false
        }
        if (pressed) held.add(key) else held.remove(key)
        return true
    }

    private companion object {
        const val TAG = "LinuxSession"
    }
}

private fun deliverGuestIme(handle: Long, op: GuestImeOp) {
    when (op) {
        is GuestImeOp.Preedit -> NativeBridge.setGuestPreedit(handle, op.text)
        is GuestImeOp.Finish -> NativeBridge.finishGuestComposition(handle)
        is GuestImeOp.Commit -> NativeBridge.commitText(handle, op.text)
        is GuestImeOp.Delete -> NativeBridge.deleteSurroundingTextInCodePoints(handle, op.before, op.after)
        is GuestImeOp.MoveCursor -> NativeBridge.moveGuestTextCursor(handle, op.steps)
        GuestImeOp.Enter -> NativeBridge.editorEnter(handle)
        GuestImeOp.BeginBatch -> NativeBridge.beginGuestTextBatch(handle)
        is GuestImeOp.EndBatch -> NativeBridge.endGuestTextBatch(handle)
    }
}
