package com.langame.lunet

/**
 * InputConnection lifecycle used by [GuestImeAnchor].
 *
 * This tracks the accepted-text model shared with `GuestTextEngine`. It does
 * not own Android's Editable, composing span, cursor, or selection;
 * [GuestImeConnection] owns those through BaseInputConnection.
 *
 * `setComposingText` updates local preedit only. `commitText` sends that
 * replacement once. Finish inside an open batch stays unflushed until
 * `endBatchEdit` or a `commitText` in the same batch replaces it. Once finish
 * has already flushed, a later independent commit is a new submit even when
 * the text matches. There is no string-matching echo suppression.
 */
internal class GuestImeSequence {
    var preedit: String = ""
        private set
    val unsyncedAccepted: String get() = pendingAccept.orEmpty()
    var batchDepth: Int = 0
        private set
    private var pendingAccept: String? = null

    fun setComposingText(text: CharSequence?): GuestImeOp {
        val value = text?.toString().orEmpty()
        if (value.isEmpty()) {
            preedit = ""
            return GuestImeOp.Preedit("")
        }
        flushPending()
        preedit = value
        return GuestImeOp.Preedit(preedit)
    }

    fun finishComposingText(): GuestImeOp.Finish {
        val text = preedit
        preedit = ""
        if (text.isEmpty()) {
            return GuestImeOp.Finish(accepted = "")
        }
        if (batchDepth > 0) {
            pendingAccept = text
            return GuestImeOp.Finish(accepted = "")
        }
        return GuestImeOp.Finish(accepted = text)
    }

    fun commitText(text: CharSequence?): GuestImeOp {
        val value = text?.toString().orEmpty()
        preedit = ""
        pendingAccept = null
        val send = value.isNotEmpty()
        return GuestImeOp.Commit(utf16 = value.length, scalars = scalarCount(value), text = value, delivered = send)
    }

    fun delete(before: Int, after: Int): GuestImeOp {
        flushPending()
        return GuestImeOp.Delete(before, after)
    }

    fun moveCursor(steps: Int): GuestImeOp {
        flushPending()
        return GuestImeOp.MoveCursor(steps)
    }

    fun beginBatchEdit(): GuestImeOp {
        batchDepth += 1
        return GuestImeOp.BeginBatch
    }

    fun endBatchEdit(): GuestImeOp.EndBatch {
        if (batchDepth > 0) batchDepth -= 1
        return GuestImeOp.EndBatch(accepted = if (batchDepth == 0) flushPending() else "")
    }

    fun performEditorAction(): GuestImeOp {
        flushPending()
        return GuestImeOp.Enter
    }

    private fun flushPending(): String {
        val text = pendingAccept ?: return ""
        pendingAccept = null
        return text
    }

    companion object {
        fun scalarCount(text: String): Int = text.codePointCount(0, text.length)
    }
}

/** Keep UTF-16 offsets and code point boundaries without copying login text into the editor. */
internal fun maskedImeText(text: CharSequence): String = buildString(text.length) {
    for (ch in text) append(when {
        ch.isHighSurrogate() -> '\uD83D'
        ch.isLowSurrogate() -> '\uDD12'
        else -> '\u2022'
    })
}

/** Android positions <= 0 are relative to the insertion start. Positive ones count from its end. */
internal fun guestImeCursor(text: CharSequence, end: Int, inserted: Int, position: Int): Int {
    val origin = if (position > 0) end - 1 else end - inserted
    val target = (origin.toLong() + position).coerceIn(0L, text.length.toLong()).toInt()
    if (target in 1 until text.length && Character.isSurrogatePair(text[target - 1], text[target])) {
        return if (target < end) target - 1 else target + 1
    }
    return target
}

internal sealed class GuestImeOp {
    data class Preedit(val text: String) : GuestImeOp()
    data class Finish(val accepted: String) : GuestImeOp()
    data class Commit(val utf16: Int, val scalars: Int, val text: String, val delivered: Boolean = true) : GuestImeOp()
    /** Guest key pulses, in code points. Android UTF-16 counts never cross JNI. */
    data class Delete(val before: Int, val after: Int) : GuestImeOp()
    data class MoveCursor(val steps: Int) : GuestImeOp()
    data object Enter : GuestImeOp()
    data object BeginBatch : GuestImeOp()
    data class EndBatch(val accepted: String = "") : GuestImeOp()
}

/** Range to remove from Android's mirror, and the subset already committed to the guest. */
internal data class GuestImeDeletion(val start: Int, val end: Int, val before: Int, val after: Int) {
    // The local mirror may contain password masks. Edit the uncommitted word by its offsets.
    fun remainingPreedit(word: String, composingStart: Int, left: Int, right: Int): String {
        fun offset(index: Int) = (index - composingStart).coerceIn(0, word.length)
        return word.removeRange(offset(right), offset(end)).removeRange(offset(start), offset(left))
    }
}

internal fun guestImeDeletion(
    text: CharSequence, left: Int, right: Int, before: Int, after: Int, codePoints: Boolean,
    composingStart: Int = -1, composingEnd: Int = -1,
): GuestImeDeletion? {
    if (left !in 0..text.length || right !in left..text.length || before < 0 || after < 0) return null
    fun splitsPair(i: Int) = i in 1 until text.length && Character.isSurrogatePair(text[i - 1], text[i])
    if (splitsPair(left) || splitsPair(right)) return null
    // Walk only available text, including when an IME passes Int.MAX_VALUE for "clear".
    // A UTF-16 request cutting through an emoji removes the entire pair, once.
    var start = left
    var backspaces = 0
    var remaining = before
    while (start > 0 && remaining > 0) {
        val width = Character.charCount(Character.codePointBefore(text, start))
        start -= width
        if (width == 1 && text[start].isSurrogate()) return null
        if (start !in composingStart until composingEnd) backspaces++
        remaining -= if (codePoints) 1 else width
    }
    var end = right
    var deletes = 0
    remaining = after
    while (end < text.length && remaining > 0) {
        val width = Character.charCount(Character.codePointAt(text, end))
        if (width == 1 && text[end].isSurrogate()) return null
        if (end !in composingStart until composingEnd) deletes++
        end += width
        remaining -= if (codePoints) 1 else width
    }
    // We cannot read the guest's existing text. Still let a single press edit it,
    // without turning an unbounded "clear editor" request into speculative key repeats.
    if (before == 1 && left == 0) backspaces = 1
    if (after == 1 && right == text.length) deletes = 1
    return GuestImeDeletion(start, end, backspaces, deletes)
}
