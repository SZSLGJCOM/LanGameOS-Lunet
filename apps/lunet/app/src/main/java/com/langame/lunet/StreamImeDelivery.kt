package com.langame.lunet

import android.view.KeyEvent
import kotlin.math.abs

private const val MAX_GUEST_TEXT_BYTES = 768 // lunet_stream_protocol::MAX_GUEST_TEXT_BYTES

internal fun String.fitsGuestTextLimit() =
    length <= MAX_GUEST_TEXT_BYTES && toByteArray(Charsets.UTF_8).size <= MAX_GUEST_TEXT_BYTES

/** One IME connection. Both callbacks enqueue on the same reliable stream, in call order. */
internal class StreamImeDelivery(
    private val commit: (String) -> Unit,
    private val stroke: (RemoteKey) -> Unit,
) {
    // GuestImeSequence reports accepted text on Finish/EndBatch, but a subsequent edit
    // can flush an unfinished batch before EndBatch. Keep just that pending spelling.
    private var composing = ""
    private var pending = ""

    fun deliver(op: GuestImeOp) {
        when (op) {
            GuestImeOp.BeginBatch -> Unit
            is GuestImeOp.Preedit -> {
                composing = op.text
                if (op.text.isNotEmpty()) flushPending()
            }
            is GuestImeOp.Finish -> {
                if (op.accepted.isEmpty() && composing.isNotEmpty()) pending = composing
                composing = ""
                if (op.accepted.isNotEmpty()) sendText(op.accepted)
            }
            is GuestImeOp.EndBatch -> if (op.accepted.isNotEmpty()) {
                pending = ""
                sendText(op.accepted)
            }
            is GuestImeOp.Commit -> {
                composing = ""
                pending = ""
                if (op.delivered && op.text.isNotEmpty()) sendText(op.text)
            }
            is GuestImeOp.Delete -> {
                flushPending()
                check(op.before in 0..MAX_STROKES && op.after in 0..(MAX_STROKES - op.before)) { uiText(R.string.stream_delete_too_long) }
                repeat(op.before) { key(KeyEvent.KEYCODE_DEL) }
                repeat(op.after) { key(KeyEvent.KEYCODE_FORWARD_DEL) }
            }
            is GuestImeOp.MoveCursor -> {
                flushPending()
                check(op.steps in -MAX_STROKES..MAX_STROKES) { uiText(R.string.stream_move_too_far) }
                val code = if (op.steps < 0) KeyEvent.KEYCODE_DPAD_LEFT else KeyEvent.KEYCODE_DPAD_RIGHT
                repeat(abs(op.steps)) { key(code) }
            }
            GuestImeOp.Enter -> {
                flushPending()
                key(KeyEvent.KEYCODE_ENTER)
            }
        }
    }

    private fun flushPending() {
        val text = pending
        pending = ""
        if (text.isNotEmpty()) sendText(text)
    }

    private fun key(code: Int) = stroke(checkNotNull(remoteKey(code)))

    private fun sendText(text: String) {
        // Validate the entire commit before sending any prefix. The host accepts no
        // control characters in GuestTextInputEvent, including newlines and tabs.
        check(text.fitsGuestTextLimit()) { uiText(R.string.stream_type_too_long) }
        val value = text.replace("\r\n", "\n").replace('\r', '\n')
        var controls = 0
        var i = 0
        while (i < value.length) {
            val point = value.codePointAt(i)
            if (point == '\n'.code || point == '\t'.code) {
                check(++controls <= MAX_STROKES) { uiText(R.string.stream_too_many_breaks) }
            } else {
                check(!Character.isISOControl(point) && point !in 0xd800..0xdfff) { uiText(R.string.stream_unsupported_characters) }
            }
            i += Character.charCount(point)
        }
        if (controls == 0) return commit(value)
        var start = 0
        for (index in value.indices) {
            val ch = value[index]
            if (ch != '\n' && ch != '\t') continue
            if (start < index) commit(value.substring(start, index))
            key(if (ch == '\n') KeyEvent.KEYCODE_ENTER else KeyEvent.KEYCODE_TAB)
            start = index + 1
        }
        if (start < value.length) commit(value.substring(start))
    }

    private companion object {
        // Each stroke queues a down/up pair on the shared 1024-message control queue.
        const val MAX_STROKES = 128
    }
}
