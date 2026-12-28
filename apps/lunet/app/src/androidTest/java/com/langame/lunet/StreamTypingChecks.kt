package com.langame.lunet

import android.app.Dialog
import android.app.Instrumentation
import android.graphics.Bitmap
import android.graphics.Color
import android.os.Bundle
import android.os.SystemClock
import android.view.MotionEvent
import android.view.WindowManager
import android.widget.FrameLayout
import kotlin.math.abs

/** Use the actual viewport, Surface buffers and editor. Record events at the stream owner boundary. */
internal fun verifyStreamIme(test: Instrumentation, typeOnKeyboard: Boolean): String {
    val activity = launchProbeActivity(test)
    lateinit var dialog: Dialog
    lateinit var stage: FrameLayout
    lateinit var viewport: StreamViewport
    lateinit var controls: StreamInputControls
    lateinit var chrome: StreamChrome
    lateinit var fingers: StreamFingers
    val submissions = mutableListOf<String>()
    val keys = mutableListOf<Pair<Int, Boolean>>()
    val taps = mutableListOf<StreamTouchPoint>()
    var clicks = 0
    val target = object : DirectStreamInputTarget, StreamTextTarget {
        var permissions = INPUT_PERMISSION_KNOWN or 6
        override fun hasPresentedFrame() = true
        override fun inputReady() = true
        override fun inputPermissions() = permissions
        override fun movePointerAbsolute(x: Int, y: Int) { taps.add(StreamTouchPoint(x, y)) }
        override fun pointerClick(right: Boolean) { check(!right); clicks++ }
        override fun releasePointer() = Unit
        override fun keyboardKey(key: RemoteKey, pressed: Boolean, modifiers: Int) { keys.add(key.scanCode to pressed) }
        override fun commitText(text: String) { submissions.add(text) }
        override fun pointerButton(right: Boolean, pressed: Boolean) = error("unexpected drag")
        override fun movePointer(x: Int, y: Int) = error("unexpected pointer move")
        override fun scrollPointer(x: Int, y: Int) = error("unexpected scroll")
        override fun gamepadButton(button: Int, pressed: Boolean) = error("unexpected button")
        override fun gamepadAxis(axis: Int, value: Int) = error("unexpected axis")
    }
    fun await(label: String, timeout: Long = 8000, check: () -> Boolean) {
        val end = SystemClock.elapsedRealtime() + timeout
        while (!test.onMainChecked(label, check)) {
            check(SystemClock.elapsedRealtime() < end) { "Timeout: $label" }
            SystemClock.sleep(50)
        }
    }
    fun tap(x: Float, y: Float) {
        fingers.send(MotionEvent.ACTION_DOWN, x, y)
        fingers.send(MotionEvent.ACTION_UP, x, y)
    }
    try {
        test.onMainChecked("Attach stream keyboard controls") {
            dialog = Dialog(activity, android.R.style.Theme_Black_NoTitleBar_Fullscreen)
            stage = FrameLayout(dialog.context)
            viewport = StreamViewport(dialog.context)
            chrome = StreamChrome(dialog.context, {}, {
                if (controls.keyboardVisible) controls.showKeyboard(false) else controls.showPhoneKeyboard()
            }, {}, {}, {}, {}, {}, toggleHud = {})
            stage.addView(viewport, FrameLayout.LayoutParams(-1, -1))
            stage.addView(chrome, FrameLayout.LayoutParams(-1, -1))
            controls = StreamInputControls(activity, stage, viewport, chrome, {
                viewport.fit(16.0 / 9.0, false, controls.reservedHeight)
                chrome.setTyping(controls.reservedHeight > 0)
            }, {}, ::error)
            controls.bind(target)
            chrome.render("测试电脑", null, true, "已连接", true, StreamInputMode.DIRECT)
            fingers = StreamFingers(stage)
            dialog.setContentView(stage)
            requireNotNull(dialog.window).setSoftInputMode(WindowManager.LayoutParams.SOFT_INPUT_ADJUST_NOTHING)
            dialog.show()
        }
        val picture = viewport.picture
        await("stream picture") { picture.hasWindowFocus() && picture.holder.surface.isValid && picture.width > 0 }
        val size = test.onMainChecked("Tap a field, then press the stream toolbar keyboard") {
            picture.drawTypingField(false)
            tap(picture.left + .34f * picture.width, picture.top + .6f * picture.height)
            check(clicks == 1 && taps.size == 1)
            check(descendants(chrome).single { it.contentDescription == "键盘" && it.isShown }.performClick())
            picture.width to picture.height
        }
        await("phone input and zoom") { controls.reservedHeight > 0 && picture.scaleX > 1f }
        test.uiAutomation.waitForIdle(450, 5000)
        val initialY = test.onMainChecked("Verify first crop follows touch") {
            val y = picture.y + picture.pivotY * (1 - picture.scaleY) + picture.height * .6f * picture.scaleY
            check(abs(y - (stage.height - controls.reservedHeight) / 2f) < 3)
            picture.translationY
        }
        // Move the caret to a different field without an Android touch. Only its blink changes the video.
        var blink = false
        val until = SystemClock.elapsedRealtime() + 7000
        while (test.onMainChecked("Wait for the real captured caret") { abs(picture.translationY - initialY) < 60f }) {
            check(SystemClock.elapsedRealtime() < until) { "The sampled caret never replaced the touch hint" }
            blink = !blink
            test.onMainChecked("Blink caret") { picture.drawTypingField(blink) }
            SystemClock.sleep(460)
        }
        test.onMainChecked("Show visible caret") { picture.drawTypingField(true) }
        if (typeOnKeyboard) {
            test.sendStatus(1, Bundle().apply { putString("stream", "Tap a, b and Backspace on the system keyboard") })
            await("Gboard delivery", 30_000L) { keys.size >= 2 }
        } else {
            test.onMainChecked("Simulate committed and deleted text") {
                val ic = descendants(stage).filterIsInstance<GuestImeAnchor>().single().engineeringInputConnection()
                check(ic.commitText("a", 1) && ic.commitText("b", 1) && ic.deleteSurroundingText(1, 0))
            }
        }
        test.waitForIdleSync()
        val point = test.onMainChecked("Verify magnification and physical deletion") {
            check(submissions == listOf("a", "b") && keys == listOf(14 to true, 14 to false))
            check((picture.width to picture.height) == size && picture.scaleY == picture.scaleX && picture.scaleX > 1f)
            val origin = IntArray(2)
            picture.getLocationOnScreen(origin)
            val x = origin[0] + picture.width * .66f * picture.scaleX
            val y = origin[1] + picture.height * .83f * picture.scaleY
            check(abs(y - (stage.height - controls.reservedHeight) / 2f) < 6)
            x.toInt() to y.toInt()
        }
        SystemClock.sleep(180)
        val image = requireNotNull(test.uiAutomation.takeScreenshot())
        try {
            requireNotNull(activity.getExternalFilesDir(null)).resolve("stream-ime.png").outputStream().use {
                check(image.compress(Bitmap.CompressFormat.PNG, 100, it))
            }
            val caret = image.getPixel(point.first, point.second)
            check(Color.red(caret) < 60 && Color.green(caret) > 200 && Color.blue(caret) > 200)
        } finally { image.recycle() }
        test.onMainChecked("Tap, pan and revoke the active keyboard") {
            val x = point.first.toFloat()
            val y = point.second.toFloat()
            tap(x, y)
            check(clicks == 2 && abs(taps.last().x / 65535f - .66f) < .002f && abs(taps.last().y / 65535f - .83f) < .002f)
            val prior = picture.translationX
            fingers.send(MotionEvent.ACTION_DOWN, x, y)
            fingers.send(MotionEvent.ACTION_MOVE, x + 100, y)
            fingers.send(MotionEvent.ACTION_UP, x + 100, y)
            check(picture.translationX > prior + 80 && clicks == 2 && taps.size == 2)
            val stale = descendants(stage).filterIsInstance<GuestImeAnchor>().single().engineeringInputConnection()
            target.permissions = INPUT_PERMISSION_KNOWN or 2
            controls.bind(target)
            check(!controls.keyboardVisible && !stale.commitText("blocked", 1) && submissions.size == 2)
            check(picture.scaleX == 1f && picture.translationY == 0f && viewport.clipBounds == null && chrome.toolbarVisible)
        }
        test.onMainChecked("Open the PC keyboard after authorization returns") {
            target.permissions = INPUT_PERMISSION_KNOWN or 6
            controls.bind(target)
            controls.showKeyboard(true)
        }
        await("PC keyboard and magnification") { controls.reservedHeight > 0 && picture.scaleX > 1f }
        test.waitForIdleSync()
        test.onMainChecked("PC keyboard keeps the same field visible") {
            val rect = android.graphics.Rect()
            check(picture.getGlobalVisibleRect(rect) && rect.bottom <= stage.height - controls.reservedHeight)
            check((picture.width to picture.height) == size && picture.scaleY == picture.scaleX)
            val origin = IntArray(2)
            picture.getLocationOnScreen(origin)
            val y = origin[1] + picture.height * .83f * picture.scaleY
            check(abs(y - (stage.height - controls.reservedHeight) / 2f) < 6)
            check(controls.keyboardVisible)
            controls.showKeyboard(false)
        }
        await("PC keyboard closed") {
            !controls.keyboardVisible && picture.scaleX == 1f && viewport.clipBounds == null
        }
        return "Stream IME: touch, caret, pan, typing, Backspace, permission revocation, PC keyboard and restore passed. " +
            "System typing=$typeOnKeyboard, visible caret at $point. Fixture only."
    } finally {
        test.onMainChecked("Close keyboard fixture") { controls.close(); dialog.dismiss(); activity.finish() }
    }
}
