package com.langame.lunet

import android.app.Dialog
import android.app.Instrumentation
import android.graphics.Bitmap
import android.graphics.Color
import android.graphics.Paint
import android.os.Build
import android.os.Bundle
import android.os.SystemClock
import android.view.KeyEvent
import android.view.MotionEvent
import android.view.SurfaceHolder
import android.view.SurfaceView
import android.view.View
import android.view.WindowInsets
import android.view.WindowManager
import android.view.inputmethod.EditorInfo
import android.widget.FrameLayout
import kotlin.math.abs

/** Use Android's actual Editable and composing spans. Only the guest sink is replaced. */
private fun checkEdits(test: Instrumentation) = test.onMainChecked("Guest IME edits") {
    val events = mutableListOf<GuestImeOp>()
    var handle = 1L
    val anchor = GuestImeAnchor(test.targetContext, { handle }) { _, event -> events.add(event) }
    val info = EditorInfo()
    val input = anchor.onCreateInputConnection(info)
    check(info.imeOptions and EditorInfo.IME_FLAG_NO_FULLSCREEN != 0)
    check(info.inputType and EditorInfo.TYPE_TEXT_FLAG_NO_SUGGESTIONS != 0)
    fun before() = input.getTextBeforeCursor(100, 0).toString()
    fun edits() = events.filter {
        it is GuestImeOp.Delete || it is GuestImeOp.Commit || it is GuestImeOp.MoveCursor || it == GuestImeOp.Enter
    }
    check(input.setComposingText("ni", 1))
    check(input.deleteSurroundingText(1, 0) && before() == "n")
    check(edits().isEmpty() && events.last() == GuestImeOp.Preedit("n"))
    check(input.commitText("你🙂", 1) && before() == "你🙂")
    check(input.deleteSurroundingText(2, 0) && before() == "你")
    check(input.commitText("_!", 1))
    check(input.setSelection(2, 2) && input.deleteSurroundingTextInCodePoints(0, 1))
    check(input.getTextAfterCursor(10, 0).isNullOrEmpty() && before() == "你_")
    val down = KeyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_DEL)
    check(input.sendKeyEvent(down))
    check(input.sendKeyEvent(KeyEvent.changeTimeRepeat(down, SystemClock.uptimeMillis(), 1)))
    check(input.sendKeyEvent(KeyEvent(KeyEvent.ACTION_UP, KeyEvent.KEYCODE_DEL)))
    check(before().isEmpty())
    check(input.deleteSurroundingText(1, 0)) // The guest field can already have text.
    check(input.performEditorAction(EditorInfo.IME_ACTION_NONE))
    val backspace = GuestImeOp.Delete(1, 0)
    check(edits() == listOf(
        GuestImeOp.Commit(3, 2, "你🙂"), backspace, GuestImeOp.Commit(2, 2, "_!"),
        GuestImeOp.MoveCursor(-1), GuestImeOp.Delete(0, 1), backspace, backspace, backspace, GuestImeOp.Enter,
    ))
    check(input.setComposingText("cancel", 1) && input.commitText("", 1))
    check(input.finishComposingText() && before().isEmpty())
    check(edits().last() == GuestImeOp.Commit(0, 0, "", false))
    check(input.beginBatchEdit())
    check(input.setComposingText("ni", 1) && input.finishComposingText())
    check(input.commitText("你", 1))
    check(!input.endBatchEdit() && before() == "你")
    check(input.deleteSurroundingText(3, 0) && edits().last() == backspace && before().isEmpty())
    anchor.keyboardVisibilityChanged(true)
    check(input.commitText("abc", 1))
    anchor.onGuestClick()
    check(before().isEmpty())
    events.clear()
    check(input.deleteSurroundingText(3, 0) && edits().isEmpty())
    check(input.deleteSurroundingText(1, 0) && edits() == listOf(backspace))
    anchor.backspace()
    check(input.setComposingText("ni", 1))
    anchor.backspace()
    check(before() == "n" && events.last() == GuestImeOp.Preedit("n"))
    anchor.backspace()
    check(before().isEmpty() && edits() == listOf(backspace, backspace))
    check(input.sendKeyEvent(KeyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_A)))
    check(input.sendKeyEvent(KeyEvent(KeyEvent.ACTION_UP, KeyEvent.KEYCODE_A)))
    check(before() == "a" && edits() == listOf(backspace, backspace, GuestImeOp.Commit(1, 1, "a")))
    anchor.backspace()
    check(before().isEmpty() && edits().last() == backspace)
    events.clear()
    check(input.commitText("a🙂b", 1))
    check(!input.setComposingRegion(2, 4))
    check(input.setComposingRegion(4, 1) && input.finishComposingText())
    check(before() == "a🙂b" && edits().size == 1)
    check(input.setComposingRegion(1, 4) && input.setSelection(3, 3))
    check(input.commitText("你", 1) && before() == "a你")
    check(input.setComposingRegion(1, 2) && input.setComposingText("ha", 1))
    check(input.setComposingText("hao", 1) && input.commitText("好", 1))
    check(before() == "a好" && input.getTextAfterCursor(10, 0).isNullOrEmpty())
    check(edits() == listOf(
        GuestImeOp.Commit(4, 3, "a🙂b"), GuestImeOp.MoveCursor(-1), GuestImeOp.Delete(1, 1),
        GuestImeOp.Commit(1, 1, "你"), backspace, GuestImeOp.Commit(1, 1, "好"),
    ))
    events.clear()
    check(input.setComposingRegion(0, 1) && !input.commitText("stale", 1))
    check(before() == "a好" && edits().isEmpty())
    anchor.onGuestClick()
    check(input.beginBatchEdit() && input.setComposingText("ni", 1) && input.finishComposingText())
    check(input.setComposingRegion(0, 2) && input.setComposingText("ní", 1))
    check(input.commitText("你", 1) && !input.endBatchEdit() && before() == "你")
    check(edits().none { it is GuestImeOp.Delete } && edits().last() == GuestImeOp.Commit(1, 1, "你"))
    anchor.onGuestClick()
    if (Build.VERSION.SDK_INT >= 34) {
        events.clear()
        check(input.replaceText(0, 0, "a🙂", 1, null))
        check(!input.replaceText(2, 3, "x", 1, null) && before() == "a🙂")
        check(input.replaceText(3, 1, "你", 1, null) && before() == "a你")
        check(input.setComposingText("hao", 1))
        check(input.replaceText(2, 5, "好", 1, null) && before() == "a你好")
        check(edits() == listOf(
            GuestImeOp.Commit(3, 2, "a🙂"), backspace, GuestImeOp.Commit(1, 1, "你"), GuestImeOp.Commit(1, 1, "好"),
        ))
    }
    checkLoginEdits(test)
    val count = edits().size
    anchor.keyboardVisibilityChanged(false)
    anchor.backspace()
    check(edits().size == count)
    handle = 0
    check(!input.commitText("closed", 1) && before().isEmpty())
    check(!input.deleteSurroundingText(1, 0) && !input.performEditorAction(EditorInfo.IME_ACTION_NONE))
    val stale = GuestImeAnchor(test.targetContext, { Long.MAX_VALUE }).engineeringInputConnection()
    check(!stale.deleteSurroundingText(1, 0) && !stale.performEditorAction(EditorInfo.IME_ACTION_NONE))
}

private fun checkLoginEdits(test: Instrumentation) {
    val events = mutableListOf<GuestImeOp>()
    val anchor = GuestImeAnchor(test.targetContext, { 1L }) { _, op -> events.add(op) }
    anchor.setSensitiveInput(true)
    anchor.keyboardVisibilityChanged(true)
    val info = EditorInfo()
    val ic = anchor.onCreateInputConnection(info)
    check(info.inputType and EditorInfo.TYPE_MASK_VARIATION == EditorInfo.TYPE_TEXT_VARIATION_PASSWORD)
    check(info.imeOptions and EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING != 0)
    fun before() = ic.getTextBeforeCursor(64, 0).toString()
    fun after() = ic.getTextAfterCursor(64, 0).toString()
    fun accepted() = events.mapNotNull {
        when (it) {
            is GuestImeOp.Commit -> if (it.delivered) it.text else null
            is GuestImeOp.Finish -> it.accepted.takeIf(String::isNotEmpty)
            is GuestImeOp.EndBatch -> it.accepted.takeIf(String::isNotEmpty)
            else -> null
        }
    }

    check(ic.commitText("aA@22!!", 1) && before() == "•••••••")
    anchor.setSensitiveInput(true)
    check(ic.setSelection(4, 4) && before() == "••••" && after() == "•••")
    if (Build.VERSION.SDK_INT >= 31) {
        check(ic.getSurroundingText(64, 64, 0)?.text.toString() == "•••••••")
    }
    check(ic.deleteSurroundingText(1, 1))
    check(events.last() == GuestImeOp.Delete(1, 1))
    check(ic.setComposingText("xy🙂", 1) && before() == "•••••🔒")
    check(ic.deleteSurroundingTextInCodePoints(1, 0))
    check(events.last() == GuestImeOp.Preedit("xy"))
    anchor.onGuestClick()
    check(accepted() == listOf("aA@22!!", "xy"))
    check(before().isEmpty() && after().isEmpty())

    events.clear()
    check(ic.beginBatchEdit() && ic.beginBatchEdit())
    check(ic.setComposingText("next", 1) && ic.finishComposingText())
    check(accepted().isEmpty())
    anchor.onGuestClick()
    check(accepted() == listOf("next"))
    check(!ic.endBatchEdit() && ic.finishComposingText())
    check(accepted() == listOf("next") && before().isEmpty())

    if (Build.VERSION.SDK_INT >= 34) {
        events.clear()
        check(ic.replaceText(0, 0, "abc", 1, null) && before() == "•••")
        check(!ic.replaceText(0, 1, "stale", 1, null))
        check(ic.replaceText(1, 3, "d", 1, null) && before() == "••")
        check(events.filterIsInstance<GuestImeOp.Delete>() == listOf(GuestImeOp.Delete(2, 0)))
        check(ic.setComposingText("ef", 1) && ic.replaceText(2, 4, "@", 1, null))
        check(accepted() == listOf("abc", "d", "@") && before() == "•••")
        anchor.onGuestClick()
    }

    events.clear()
    check(ic.commitText("a🙂", 0) && before().isEmpty() && after() == "•🔒")
    check(events.last() == GuestImeOp.MoveCursor(-2))
    check(ic.commitText("X", 2) && before() == "••" && after() == "🔒")
    check(events.last() == GuestImeOp.MoveCursor(1))
    check(ic.setComposingText("discard", 1))
    anchor.setSensitiveInput(false)
    val normal = EditorInfo()
    val restored = anchor.onCreateInputConnection(normal)
    check(normal.inputType and EditorInfo.TYPE_MASK_VARIATION == EditorInfo.TYPE_TEXT_VARIATION_NORMAL)
    check(restored.getTextBeforeCursor(64, 0).isNullOrEmpty() && restored.getTextAfterCursor(64, 0).isNullOrEmpty())
    check(accepted() == listOf("a🙂", "X"))
    check(restored.commitText("ab", 0) && restored.commitText("X", 1))
    check(restored.getTextBeforeCursor(64, 0).toString() == "X")
    check(restored.getTextAfterCursor(64, 0).toString() == "ab")
}

/** A text field near the bottom of a live surface. The detector only sees sampled video pixels. */
internal fun SurfaceView.drawTypingField(showCaret: Boolean, x: Float = .66f, y: Float = .83f) {
    val canvas = requireNotNull(holder.lockCanvas())
    try {
        val w = canvas.width.toFloat()
        val h = canvas.height.toFloat()
        val cx = w * x
        val cy = h * y
        val ink = Paint(Paint.ANTI_ALIAS_FLAG)
        canvas.drawColor(Color.rgb(17, 25, 37))
        ink.color = Color.rgb(67, 123, 168)
        canvas.drawRoundRect(cx - h * .37f, cy - h * .046f, cx + h * .37f, cy + h * .046f, 14f, 14f, ink)
        ink.color = Color.rgb(29, 46, 69)
        canvas.drawRoundRect(cx - h * .37f + 2, cy - h * .046f + 2, cx + h * .37f - 2, cy + h * .046f - 2, 12f, 12f, ink)
        ink.color = Color.rgb(175, 193, 216)
        ink.textSize = h * .023f
        canvas.drawText("搜索游戏", cx - h * .34f, cy + h * .008f, ink)
        ink.color = Color.WHITE
        ink.textSize = h * .032f
        ink.textAlign = Paint.Align.RIGHT
        canvas.drawText("Lunet", cx - 8f, cy + h * .011f, ink)
        if (showCaret) {
            ink.color = Color.CYAN
            canvas.drawRect(cx - 2f, cy - h * .019f, cx + 2f, cy + h * .019f, ink)
        }
    } finally { holder.unlockCanvasAndPost(canvas) }
}

/** Verify a bottom field moves into the visible area without resizing the actual guest surface. */
internal fun verifyGuestIme(test: Instrumentation, mode: String): String {
    checkEdits(test)
    val activity = launchProbeActivity(test)
    lateinit var dialog: Dialog
    lateinit var anchor: GuestImeAnchor
    lateinit var picture: SurfaceView
    lateinit var chrome: SessionInputChrome
    lateinit var focus: TypingFocus
    var surfaceChanges = 0
    val typed = mutableListOf<GuestImeOp>()
    val mapper = PointerCoordinateMapper()
    fun await(label: String, timeout: Long = 10_000L, condition: () -> Boolean) {
        val deadline = SystemClock.elapsedRealtime() + timeout
        while (!test.onMainChecked(label, condition)) {
            check(SystemClock.elapsedRealtime() < deadline) { "Timed out waiting for $label" }
            SystemClock.sleep(50)
        }
    }
    try {
        test.onMainChecked("Mount guest surface and input controls") {
            dialog = Dialog(activity, android.R.style.Theme_Black_NoTitleBar_Fullscreen)
            val root = FrameLayout(dialog.context)
            picture = SurfaceView(dialog.context)
            picture.holder.addCallback(object : SurfaceHolder.Callback {
                override fun surfaceCreated(holder: SurfaceHolder) { surfaceChanges++ }
                override fun surfaceDestroyed(holder: SurfaceHolder) { surfaceChanges++ }
                override fun surfaceChanged(holder: SurfaceHolder, format: Int, width: Int, height: Int) { surfaceChanges++ }
            })
            anchor = GuestImeAnchor(dialog.context, { 1L }) { _, op ->
                if (op is GuestImeOp.Delete || op is GuestImeOp.Commit) typed.add(op)
            }
            chrome = SessionInputChrome(dialog.context, {}, {}, { anchor.hideKeyboard() }, {}, {}, {}, {}, {}, {}, {},
                onBackspace = anchor::backspace)
            focus = picture.followGuestIme(anchor, chrome::setKeyboardShown) { mapper.updateFromSurface(picture) }
            root.addView(picture, FrameLayout.LayoutParams(-1, -1))
            root.addView(anchor, FrameLayout.LayoutParams(1, 1))
            root.addView(chrome, FrameLayout.LayoutParams(-1, -1))
            dialog.setContentView(root)
            requireNotNull(dialog.window).setSoftInputMode(WindowManager.LayoutParams.SOFT_INPUT_ADJUST_NOTHING)
            dialog.show()
        }
        await("guest surface") { picture.hasWindowFocus() && picture.holder.surface.isValid && picture.width > 0 }
        val original = test.onMainChecked("Paint and open IME") {
            picture.drawTypingField(true)
            focus.clicked(.66f, .83f)
            val size = Triple(picture.width, picture.height, surfaceChanges)
            if (mode == "true") {
                anchor.setSensitiveInput(true)
                anchor.onLoginTap()
            } else {
                check(anchor.showKeyboard())
            }
            size
        }
        await("docked IME") { anchor.keyboardVisible && picture.scaleY > 1f }
        test.waitForIdleSync()
        test.uiAutomation.waitForIdle(500, 5_000)
        fun controls() = (0 until chrome.childCount).map(chrome::getChildAt).filter { it.visibility == View.VISIBLE }
        test.onMainChecked("Tap the guest backspace before typing") {
            val buttons = controls()
            check(!chrome.toolbarVisible && buttons.size == 2)
            check(buttons.all { it.width >= activity.dp(48) && it.height >= activity.dp(48) })
            val button = buttons.single { it.contentDescription == uiText(R.string.session_backspace) }
            val xy = IntArray(2)
            button.getLocationOnScreen(xy)
            val now = SystemClock.uptimeMillis()
            for (action in listOf(MotionEvent.ACTION_DOWN, MotionEvent.ACTION_UP)) {
                val event = MotionEvent.obtain(now, now, action, xy[0] + button.width / 2f, xy[1] + button.height / 2f, 0)
                try { check(chrome.consumeTouch(event)) } finally { event.recycle() }
            }
        }
        test.waitForIdleSync()
        test.onMainChecked("Keep IME focus and send one backspace") {
            check(anchor.hasFocus() && anchor.keyboardVisible && typed == listOf(GuestImeOp.Delete(1, 0)))
            typed.clear()
        }
        if (mode == "typing" || mode == "rename") {
            val backspace = GuestImeOp.Delete(1, 0)
            val a = GuestImeOp.Commit(1, 1, "a")
            val b = GuestImeOp.Commit(1, 1, "b")
            // The game owns the existing name. The phone has no text when the first two taps arrive.
            val expected = if (mode == "rename") listOf(backspace, backspace, a, a, b) else listOf(a, b, backspace)
            val taps = if (mode == "rename") "Backspace twice, a, a and b" else "a, b and Backspace"
            test.sendStatus(1, Bundle().apply { putString("stream", "Tap $taps on the system keyboard") })
            await("live system keyboard input", 30_000L) { typed.lastOrNull() == expected.last() }
            test.onMainChecked("Verify system keyboard events") {
                check(typed == expected)
            }
        }
        val bounds = test.onMainChecked("Verify input mapping and IME edge") {
            check(picture.scaleX == picture.scaleY && picture.scaleY > 1f)
            check(original == Triple(picture.width, picture.height, surfaceChanges))
            val xy = IntArray(2)
            picture.getLocationOnScreen(xy)
            val w = picture.width * picture.scaleX
            val h = picture.height * picture.scaleY
            val x = xy[0] + w * .66f
            val y = xy[1] + h * .83f
            if (Build.VERSION.SDK_INT >= 30) {
                val inset = picture.rootWindowInsets.getInsets(WindowInsets.Type.ime()).bottom
                val visibleHeight = picture.rootView.height - inset
                check(y in visibleHeight * .3f..visibleHeight * .7f && x in 0f..picture.width.toFloat())
            }
            val point = mapper.toGuest(x, y)
            check(point.inside && abs(point.x - original.first * .66f) < 1f && abs(point.y - original.second * .83f) < 1f)
            check(!mapper.toGuest(xy[0] - 4f, xy[1] + h / 2).inside)
            intArrayOf(x.toInt(), y.toInt())
        }
        val image = requireNotNull(test.uiAutomation.takeScreenshot())
        try {
            requireNotNull(activity.getExternalFilesDir(null)).resolve("guest-ime.png").outputStream().use {
                check(image.compress(Bitmap.CompressFormat.PNG, 100, it))
            }
            val caret = image.getPixel(bounds[0], bounds[1])
            check(Color.green(caret) > 200 && Color.blue(caret) > 200 && Color.red(caret) < 60)
        } finally { image.recycle() }
        test.onMainChecked("Close from the keyboard controls") {
            check(!chrome.toolbarVisible && controls().single { it.contentDescription == uiText(R.string.session_hide_keyboard) }.performClick())
        }
        await("full picture restored") { !anchor.keyboardVisible && picture.scaleX == 1f && picture.scaleY == 1f }
        test.onMainChecked("Verify full-size surface") {
            check(controls().isEmpty())
            check(original == Triple(picture.width, picture.height, surfaceChanges))
            check(mapper.viewW == mapper.guestW && mapper.viewH == mapper.guestH)
        }
        return "Guest IME edits, closed JNI, magnified caret and touch mapping passed. Mode=$mode. " +
            "Caret at ${bounds[0]},${bounds[1]}, buffer height ${original.second} px. Fixture only."
    } finally {
        test.onMainChecked("Finish IME fixture") { dialog.dismiss(); activity.finish() }
    }
}
