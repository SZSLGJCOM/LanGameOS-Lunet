package com.langame.lunet

import android.app.Activity
import android.app.Instrumentation
import android.graphics.Rect
import android.os.SystemClock
import android.view.Gravity
import android.view.InputDevice
import android.view.MotionEvent
import android.view.View
import android.widget.FrameLayout
import android.widget.HorizontalScrollView
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.TimeUnit
import org.json.JSONArray

/** Route screen coordinates through the live controls. Record key transitions at the JNI boundary. */
internal fun verifyLinuxHotkeys(test: Instrumentation, activity: Activity, chrome: SessionInputChrome) {
    lateinit var shortcuts: LinuxHotkeyBar
    val strokes = LinkedBlockingQueue<Triple<Int, Boolean, Int>>()
    var rejectCopy = false
    var pressedAt = 0L
    var tapDuration = 0L
    val pointerInput = LinuxPointerInput(1f, { _, key, down, mask ->
        check(!rejectCopy || key.scanCode != 0x2e || !down) { "Simulated guest rejection" }
        if (down) pressedAt = SystemClock.uptimeMillis() else tapDuration = SystemClock.uptimeMillis() - pressedAt
        strokes.add(Triple(key.scanCode, down, mask))
    }) { 1L }
    test.onMainChecked("Attach Linux shortcuts") {
        check(!chrome.toolbarVisible)
        shortcuts = LinuxHotkeyBar(chrome.context, pointerInput::shortcut) { shortcuts.visibility = View.GONE }
        activity.addContentView(shortcuts, FrameLayout.LayoutParams(activity.dp(320), -2, Gravity.CENTER))
    }
    test.waitForIdleSync()

    fun touch(action: Int, area: Rect, down: Long = SystemClock.uptimeMillis(), elapsed: Long = 0): Boolean {
        val event = MotionEvent.obtain(down, down + elapsed, action, area.exactCenterX(), area.exactCenterY(), 0)
        var reachedGame = false
        return try {
            if (!chrome.consumeTouch(event)) shortcuts.routeTouch(event) { reachedGame = true; true }
            !reachedGame
        } finally { event.recycle() }
    }
    fun hotkey(label: String) = uiText(R.string.controls_hotkey, label)
    fun button(label: String) = lunetViews(activity).single { it.contentDescription == label }
    fun shortcut(label: String): Rect {
        val key = button(label)
        val xy = IntArray(2)
        key.getLocationOnScreen(xy)
        return Rect(xy[0], xy[1], xy[0] + key.width, xy[1] + key.height)
    }
    fun tapShortcut(label: String) {
        test.onMainChecked("Tap $label with the Linux toolbar folded") {
            val key = shortcut(label)
            check(touch(MotionEvent.ACTION_DOWN, key) && touch(MotionEvent.ACTION_UP, key)) {
                "$label touch fell through to the gamepad or pointer"
            }
        }
        test.waitForIdleSync()
    }
    fun expectKey(scan: Int, down: Boolean, modifiers: Int = 0) {
        val event = strokes.poll(2, TimeUnit.SECONDS)
        check(event == Triple(scan, down, modifiers)) { "Expected scan $scan down=$down mask=$modifiers, got $event" }
    }

    for ((label, scan) in listOf("Esc" to 0x01, "Tab" to 0x0f, "Enter" to 0x1c, "Space" to 0x39)) {
        tapShortcut(hotkey(label))
        expectKey(scan, true)
        expectKey(scan, false)
        check(tapDuration >= 34L) { "$label was released within a single 30 Hz frame" }
    }
    test.onMainChecked("Tap Space while moving the stick") {
        tapWhileMoving(chrome, shortcuts, shortcut(hotkey("Space")))
    }
    expectKey(0x39, true)
    expectKey(0x39, false)
    val esc = test.onMainChecked("Shortcut drag, cancellation and scroll ownership") {
        val key = shortcut(hotkey("Esc"))
        val outside = Rect(key).apply { offset(0, height() * 2) }
        check(!touch(MotionEvent.ACTION_DOWN, outside))
        check(!touch(MotionEvent.ACTION_MOVE, key) && !touch(MotionEvent.ACTION_UP, key))
        check(touch(MotionEvent.ACTION_DOWN, key) && touch(MotionEvent.ACTION_CANCEL, key))
        val strip = shortcuts.getChildAt(0) as HorizontalScrollView
        val start = shortcut(hotkey("Space"))
        // Stop the drag before lifting. A fling consumes the next tap to brake,
        // and waitForIdleSync alone does not wait for scroll animations.
        val down = SystemClock.uptimeMillis() - 320
        check(touch(MotionEvent.ACTION_DOWN, start, down))
        start.offset(-activity.dp(40), 0)
        check(touch(MotionEvent.ACTION_MOVE, start, down, 40))
        start.offset(-activity.dp(100), 0)
        check(touch(MotionEvent.ACTION_MOVE, start, down, 80) && strip.scrollX > 0)
        check(touch(MotionEvent.ACTION_MOVE, outside, down, 110))
        check(touch(MotionEvent.ACTION_MOVE, outside, down, 300))
        check(touch(MotionEvent.ACTION_UP, outside, down, 320))
        strip.scrollTo(strip.getChildAt(0).width, 0)
        key
    }
    test.waitForIdleSync()
    check(strokes.isEmpty()) { "A cancelled or scrolling touch sent $strokes" }
    tapShortcut(hotkey("Ctrl+C"))
    expectKey(0x1d, true, 1)
    expectKey(0x2e, true, 1)
    expectKey(0x2e, false, 1)
    expectKey(0x1d, false)
    test.onMainChecked("A failed chord releases Ctrl, back-to-back taps release in order") {
        val copy = button(hotkey("Ctrl+C"))
        val paste = button(hotkey("Ctrl+V"))
        rejectCopy = true
        check(copy.performClick())
        rejectCopy = false
        check(copy.performClick() && paste.performClick())
        shortcuts.visibility = View.INVISIBLE
        check(strokes.size == 10) { "Hiding the bar must release the pending chord immediately: $strokes" }
        shortcuts.visibility = View.VISIBLE
    }
    expectKey(0x1d, true, 1)
    expectKey(0x1d, false)
    for (scan in listOf(0x2e, 0x2f)) {
        expectKey(0x1d, true, 1)
        expectKey(scan, true, 1)
        expectKey(scan, false, 1)
        expectKey(0x1d, false)
    }
    tapShortcut(uiText(R.string.controls_hide_hotkeys))
    test.onMainChecked("Hidden shortcuts return touches to the game") {
        check(!shortcuts.isShown && strokes.isEmpty())
        check(!touch(MotionEvent.ACTION_DOWN, esc) && !touch(MotionEvent.ACTION_UP, esc))
    }
}

private fun tapWhileMoving(
    chrome: SessionInputChrome,
    shortcuts: LinuxHotkeyBar,
    key: Rect,
) {
    val pad = VirtualPadView(chrome.context).apply {
        layout(0, 0, 1000, 500)
        setProfile(JSONArray("""[{"kind":"stick","id":"LSTICK","axisX":0,"axisY":1,"x":0.1,"y":0.7,"size":0.3}]"""), .8, true)
        onPointer = { error("Shortcut leaked through the pad to the guest mouse") }
    }
    val stick = mutableListOf<Float>()
    pad.onStick = { _, x, _, _ -> stick.add(x) }
    val now = SystemClock.uptimeMillis()
    val props = Array(2) { MotionEvent.PointerProperties().apply { id = it + 4; toolType = MotionEvent.TOOL_TYPE_FINGER } }
    val points = arrayOf(
        MotionEvent.PointerCoords().apply { x = 162f; y = 350f },
        MotionEvent.PointerCoords().apply { x = key.exactCenterX(); y = key.exactCenterY() },
    )
    fun event(ms: Long, action: Int, two: Boolean = false) {
        val e = MotionEvent.obtain(now, now + ms,
            if (two) action or (1 shl MotionEvent.ACTION_POINTER_INDEX_SHIFT) else action,
            if (two) 2 else 1, props, points, 0, 0, 1f, 1f, 0, 0, InputDevice.SOURCE_TOUCHSCREEN, 0)
        try {
            check(chrome.consumeTouch(e) || shortcuts.routeTouch(e, pad::touch))
        } finally { e.recycle() }
    }
    event(0, MotionEvent.ACTION_DOWN)
    event(10, MotionEvent.ACTION_POINTER_DOWN, true)
    event(70, MotionEvent.ACTION_POINTER_UP, true)
    check(pad.touching && stick.last() > .9f)
    event(90, MotionEvent.ACTION_UP)
    check(!pad.touching && stick.last() == 0f)
}
