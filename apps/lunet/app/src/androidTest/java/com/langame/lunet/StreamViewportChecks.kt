package com.langame.lunet

import android.app.Activity
import android.app.Instrumentation
import android.graphics.Bitmap
import android.graphics.Color
import android.graphics.Paint
import android.os.SystemClock
import android.view.InputDevice
import android.view.MotionEvent
import android.view.View
import android.view.ViewConfiguration
import android.view.ViewGroup
import android.widget.FrameLayout
import android.widget.TextView

/** Dispatch through the actual view tree so controls can claim their own fingers. */
internal class StreamFingers(private val stage: View) {
    private var down = 0L
    private var time = SystemClock.uptimeMillis()

    fun send(action: Int, x: Float, y: Float, span: Float = 0f) {
        time += 12L
        if (action == MotionEvent.ACTION_DOWN) down = time
        val count = if (span == 0f) 1 else 2
        val flags = if (action == MotionEvent.ACTION_POINTER_DOWN || action == MotionEvent.ACTION_POINTER_UP)
            1 shl MotionEvent.ACTION_POINTER_INDEX_SHIFT else 0
        val props = Array(count) { index -> MotionEvent.PointerProperties().apply {
            id = 3 + index
            toolType = MotionEvent.TOOL_TYPE_FINGER
        } }
        val points = Array(count) { index -> MotionEvent.PointerCoords().apply {
            this.x = x + if (index == 0) -span / 2 else span / 2
            this.y = y
            pressure = 1f
            size = 1f
        } }
        val event = MotionEvent.obtain(down, time, action or flags, count, props, points, 0, 0, 1f, 1f,
            0, 0, InputDevice.SOURCE_TOUCHSCREEN, 0)
        try { check(stage.dispatchTouchEvent(event)) { "Touch $action not handled" } } finally { event.recycle() }
    }

    fun pair(x: Float, y: Float, span: Float, dx: Float, dy: Float, scale: Float) {
        send(MotionEvent.ACTION_DOWN, x - span / 2, y)
        send(MotionEvent.ACTION_POINTER_DOWN, x, y, span)
        send(MotionEvent.ACTION_MOVE, x + dx, y + dy, span * scale)
        send(MotionEvent.ACTION_POINTER_UP, x + dx, y + dy, span * scale)
        send(MotionEvent.ACTION_MOVE, x, y)
        send(MotionEvent.ACTION_UP, x, y)
    }

    fun doubleTap(x: Float, y: Float) {
        repeat(2) {
            send(MotionEvent.ACTION_DOWN, x, y)
            send(MotionEvent.ACTION_UP, x, y)
        }
    }
}

/** Explicitly opt in on a paired PC running response_target.py --touch.
 * Require the live test pattern before sending a single click. Never save desktop pixels. */
internal fun verifyLiveTouchTarget(test: Instrumentation, activity: MainActivity): String {
    val viewport = test.onMainChecked("Find the live picture") {
        lunetViews(activity).filterIsInstance<StreamViewport>().single { it.isShown }
    }
    fun marker(): StreamResponse.Marker {
        val frame = Bitmap.createBitmap(100, 10, Bitmap.Config.ARGB_8888)
        val result = java.util.concurrent.CompletableFuture<StreamResponse.Marker>()
        android.view.PixelCopy.request(viewport.picture, frame, { status ->
            val tiles = IntArray(5) { frame.getPixel(30 + 10 * it, 5) }
            frame.recycle()
            result.complete(if (status == android.view.PixelCopy.SUCCESS)
                StreamResponse.classify(tiles) else StreamResponse.Marker.UNKNOWN)
        }, android.os.Handler(activity.mainLooper))
        return result.get(2, java.util.concurrent.TimeUnit.SECONDS)
    }
    check(marker() == StreamResponse.Marker.DARK) { "Touch target not visible. No input sent." }
    val owner = activity.playbackSessionIdentity()
    val status = test.onMainChecked("Tap the off-centre target through the production view tree") {
        check(activity.hasWindowFocus() && !viewport.zoomed && viewport.touchpad?.direct != null)
        val x = viewport.left + viewport.picture.left + viewport.picture.width * 0.4f
        val y = viewport.top + viewport.picture.top + viewport.picture.height * 0.5f
        val fingers = StreamFingers(viewport.parent as View)
        fingers.send(MotionEvent.ACTION_DOWN, x, y)
        fingers.send(MotionEvent.ACTION_UP, x, y)
        activity.playbackStatus().lineSequence().first()
    }
    val deadline = SystemClock.elapsedRealtime() + 3500
    while (SystemClock.elapsedRealtime() < deadline) {
        check(activity.playbackSessionIdentity() == owner)
        if (marker() == StreamResponse.Marker.BRIGHT) return "Direct tap confirmed by host video. $status\n"
        SystemClock.sleep(40)
    }
    error("No optical acknowledgement of the direct tap")
}

/** Optional check on a paired receiver. Stay in watch mode and never act on the remote desktop. */
internal fun verifyLiveStreamViewport(test: Instrumentation, activity: MainActivity): String {
    clickLiveStreamTool(test, activity, "输入方式")
    clickLunetDialog(test, "仅观看")
    val session = activity.playbackSessionIdentity()
    val start = NativeBridge.nearbySnapshot()[1]
    lateinit var viewport: StreamViewport
    lateinit var fingers: StreamFingers
    val metrics = test.onMainChecked("Pinch an active receiver") {
        fun descendants(v: View): List<View> = listOf(v) + if (v is ViewGroup)
            (0 until v.childCount).flatMap { descendants(v.getChildAt(it)) } else emptyList()
        val views = descendants(activity.findViewById(android.R.id.content))
        viewport = views.filterIsInstance<StreamViewport>().single()
        val strip = views.filterIsInstance<HudStrip>().single()
        check(viewport.touchpad == null && strip.isShown)
        check(strip.contentDescription.matches(Regex("FPS [0-9]+.*"))) { strip.contentDescription }
        fingers = StreamFingers(viewport.parent as View)
        fingers.pair(viewport.width / 2f, viewport.height / 2f, viewport.width / 6f, 0f, 0f, 2f)
        check(viewport.zoomed)
        strip.contentDescription.toString()
    }
    val deadline = SystemClock.elapsedRealtime() + 5000
    while (NativeBridge.nearbySnapshot()[1] < start + 15 && SystemClock.elapsedRealtime() < deadline) {
        SystemClock.sleep(50)
    }
    val end = NativeBridge.nearbySnapshot()[1]
    test.onMainChecked("Reset without reconnecting") {
        check(viewport.zoomed && end >= start + 15 && activity.playbackSessionIdentity() == session)
        fingers.doubleTap(viewport.width / 2f, viewport.height / 2f)
        check(!viewport.zoomed)
    }
    return "$metrics, zoomed callbacks=${end - start}"
}

/** Use a fixed layout to exercise real Android transforms without sending clicks to a PC. */
private class DirectTouchFixture(activity: Activity) {
    private val stage = FrameLayout(activity)
    private val viewport = StreamViewport(activity)
    private val chrome = StreamChrome(activity, {}, {}, {}, {}, {}, {}, {}, {})
    private val input = mutableListOf<String>()
    private val target = object : DirectStreamInputTarget {
        var frame = false
        var permissions = 22
        override fun hasPresentedFrame() = frame
        override fun inputReady() = true
        override fun inputPermissions() = permissions
        override fun movePointerAbsolute(x: Int, y: Int) { input += "$x,$y" }
        override fun pointerClick(right: Boolean) { check(!right); input += "click" }
        override fun pointerButton(right: Boolean, pressed: Boolean) {
            check(!right)
            input += if (pressed) "press" else "release"
        }
        override fun releasePointer() = Unit
        override fun movePointer(x: Int, y: Int) = error("relative movement in direct mode")
        override fun scrollPointer(x: Int, y: Int) = error("unexpected scroll")
        override fun keyboardKey(key: RemoteKey, pressed: Boolean, modifiers: Int) = error("unexpected key")
        override fun gamepadButton(button: Int, pressed: Boolean) = error("unexpected button")
        override fun gamepadAxis(axis: Int, value: Int) = error("unexpected axis")
    }
    private val controls = StreamInputControls(activity, stage, viewport, chrome, {}, {}, ::error)
    private val fingers = StreamFingers(stage)

    init {
        stage.addView(viewport, FrameLayout.LayoutParams(-1, -1))
        stage.addView(chrome, FrameLayout.LayoutParams(-1, -1))
        chrome.render("测试电脑", null, true, "已连接", true, StreamInputMode.DIRECT)
        // Attach so Android actually runs the long-press callback between gestures.
        activity.setContentView(FrameLayout(activity).apply {
            addView(stage, FrameLayout.LayoutParams(2200, 900))
        })
    }

    private fun layout() {
        fun exact(n: Int) = View.MeasureSpec.makeMeasureSpec(n, View.MeasureSpec.EXACTLY)
        stage.measure(exact(2200), exact(900))
        stage.layout(0, 0, 2200, 900)
    }
    private fun tap(x: Float, y: Float) {
        fingers.send(MotionEvent.ACTION_DOWN, x, y)
        fingers.send(MotionEvent.ACTION_UP, x, y)
    }
    private fun expect(vararg events: String) {
        check(input == events.toList()) { "Expected ${events.toList()}, received $input" }
        input.clear()
    }
    fun startSwipe() {
        controls.bind(target)
        layout()
        tap(700f, 450f)
        check(viewport.touchpad == null)
        target.frame = true
        target.permissions = 0
        controls.bind(target)
        check(viewport.touchpad == null)
        target.permissions = 22
        controls.bind(target)
        layout()
        check(controls.mode == StreamInputMode.DIRECT && controls.controlsHeight == 0)
        check(viewport.picture.left == 300)
        tap(700f, 20f)
        fingers.send(MotionEvent.ACTION_DOWN, 700f, 20f)
        fingers.send(MotionEvent.ACTION_MOVE, 1100f, 450f)
        fingers.send(MotionEvent.ACTION_UP, 1100f, 450f)
        chrome.setToolbarVisible(false)
        layout()
        tap(290f, 450f)
        fingers.send(MotionEvent.ACTION_DOWN, 290f, 450f)
        fingers.send(MotionEvent.ACTION_MOVE, 700f, 450f)
        fingers.send(MotionEvent.ACTION_UP, 700f, 450f)
        expect()
        tap(700f, 450f)
        expect("16384,32768", "click")
        fingers.send(MotionEvent.ACTION_DOWN, 700f, 450f)
        fingers.send(MotionEvent.ACTION_UP, 1500f, 450f)
        expect("49151,32768")
        fingers.send(MotionEvent.ACTION_DOWN, 700f, 450f)
        fingers.send(MotionEvent.ACTION_MOVE, 1100f, 450f)
        expect("32768,32768")
    }

    fun finishSwipeAndStartHold() {
        fingers.send(MotionEvent.ACTION_UP, 1500f, 450f)
        expect("49151,32768")
        fingers.send(MotionEvent.ACTION_DOWN, 700f, 450f)
        expect()
    }

    fun checkDragAndZoom() {
        expect("16384,32768", "press")
        fingers.send(MotionEvent.ACTION_MOVE, 1500f, 450f)
        fingers.send(MotionEvent.ACTION_CANCEL, 1500f, 450f)
        expect("49151,32768", "release")
        fingers.pair(1100f, 450f, 400f, 0f, 0f, 2f)
        check(viewport.zoomed)
        fingers.send(MotionEvent.ACTION_DOWN, 300f, 450f)
        fingers.send(MotionEvent.ACTION_MOVE, 1100f, 450f)
        fingers.send(MotionEvent.ACTION_UP, 1100f, 450f)
        expect("32768,32768")
        fingers.doubleTap(1100f, 450f)
        check(!viewport.zoomed)
        viewport.fit(2.0, true, 0)
        layout()
        check(viewport.picture.top == -100)
        tap(550f, 725f)
        expect("16384,49151", "click")
        controls.showKeyboard(true)
        check(controls.keyboardVisible)
        controls.showKeyboard(false)
        check(controls.mode == StreamInputMode.DIRECT)
        fingers.send(MotionEvent.ACTION_DOWN, 550f, 725f)
    }

    fun checkDisconnect() {
        fingers.send(MotionEvent.ACTION_MOVE, 1100f, 450f)
        controls.bind(null)
        expect("16384,49151", "press", "32768,32768", "release")
        controls.bind(target)
        check(controls.mode == StreamInputMode.DIRECT && viewport.touchpad != null)
        fingers.send(MotionEvent.ACTION_UP, 1100f, 450f)
        target.permissions = 20
        controls.bind(target)
        check(controls.mode == StreamInputMode.WATCH && viewport.touchpad == null)
        target.permissions = 22
        controls.bind(target)
        tap(550f, 725f)
        controls.select(StreamInputMode.WATCH)
        controls.bind(null)
        controls.bind(target)
        check(controls.mode == StreamInputMode.WATCH && viewport.touchpad == null)
        expect()
        controls.resetSelection()
        controls.bind(target)
        check(controls.mode == StreamInputMode.DIRECT)
    }

    fun close() = controls.close()
}

internal fun verifyStreamViewport(test: Instrumentation): String {
    val activity = launchProbeActivity(test)
    lateinit var stage: FrameLayout
    lateinit var viewport: StreamViewport
    lateinit var chrome: StreamChrome
    lateinit var pad: TouchpadControls
    lateinit var fingers: StreamFingers
    val input = mutableListOf<String>()
    var settingsOpened = false
    val sample = StreamHudReading(modeFps = 60, receiveFps = 59.8, receiveKbps = 14500,
        networkRttMs = 6.5, windowUnrecoverableFrames = 0, decodeMsP50 = 3.6, decodeMsP95 = 6.8,
        hostEncodeFps = 60.0, presentedFps = 58.0)
    val hud = test.onMainChecked("Create stream performance strip") {
        StreamSessionHudView(activity, { settingsOpened = true }) { sample }
    }
    fun capture(name: String) {
        test.waitForIdleSync()
        SystemClock.sleep(120)
        val bitmap = requireNotNull(test.uiAutomation.takeScreenshot())
        try {
            requireNotNull(activity.getExternalFilesDir(null)).resolve("stream-$name.png").outputStream().use {
                check(bitmap.compress(Bitmap.CompressFormat.PNG, 100, it))
            }
        } finally { bitmap.recycle() }
    }
    try {
        verifyHostPlaybackPreferences(test, activity)
        val direct = test.onMainChecked("Attach direct touch fixture") { DirectTouchFixture(activity) }
        val holdTime = ViewConfiguration.getLongPressTimeout().toLong()
        try {
            test.onMainChecked("Check toolbar, black bars, taps and swipes", direct::startSwipe)
            SystemClock.sleep(holdTime)
            test.onMainChecked("A paused swipe never presses", direct::finishSwipeAndStartHold)
            SystemClock.sleep(holdTime)
            test.onMainChecked("Long press, drag, cancel, zoom and crop", direct::checkDragAndZoom)
            SystemClock.sleep(holdTime)
            test.onMainChecked("Release drag on disconnect, reconnect and revoke", direct::checkDisconnect)
        } finally { test.onMainChecked("Release direct touch fixture", direct::close) }
        test.onMainChecked("Attach stream picture and HUD") {
            stage = FrameLayout(activity)
            viewport = StreamViewport(activity)
            stage.addView(viewport, FrameLayout.LayoutParams(-1, -1))
            chrome = StreamChrome(activity, {}, {}, {}, {}, {}, {}, {}, {}).apply {
                setPadding(dp(20), dp(12), dp(20), dp(12))
                render("串流测试", null, true, "已连接", true, StreamInputMode.WATCH)
            }
            stage.addView(chrome, FrameLayout.LayoutParams(-1, -1))
            chrome.attachHud(hud)
            hud.start(HudSettings())
            activity.setContentView(stage)
            fingers = StreamFingers(stage)
        }
        test.waitForIdleSync()
        test.onMainChecked("Draw real surface and check standard HUD") {
            val holder = viewport.picture.holder
            val canvas = checkNotNull(holder.lockCanvas())
            try {
                val paint = Paint()
                for (i in 0..7) {
                    paint.color = Color.rgb(16 + 24 * i, 48 + 8 * i, 112 + 11 * i)
                    canvas.drawRect(canvas.width * i / 8f, 0f, canvas.width * (i + 1) / 8f, canvas.height.toFloat(), paint)
                    paint.color = Color.WHITE
                    paint.textSize = activity.dp(24).toFloat()
                    canvas.drawText((i + 1).toString(), canvas.width * (i + .45f) / 8f, canvas.height / 2f, paint)
                }
            } finally { holder.unlockCanvasAndPost(canvas) }
            val strip = hud.getChildAt(0) as HudStrip
            check(strip.contentDescription.toString() == "FPS 60，RTT 6.5ms，码率 14.5Mbps，丢帧 0") { strip.contentDescription }
            check(hud.top >= chrome.paddingTop + activity.dp(48))
            check(hud.gear.performClick() && settingsOpened)
        }
        capture("standard")
        test.onMainChecked("Anchored pinch and watch-only drag") {
            val x = stage.width / 2f
            val y = stage.height / 2f
            fingers.pair(x, y, x / 3, 0f, 0f, 2f)
            check(kotlin.math.abs(viewport.picture.scaleX - 2f) < .01f && viewport.zoomed)
            fingers.send(MotionEvent.ACTION_DOWN, x, y)
            fingers.send(MotionEvent.ACTION_MOVE, x + 100f, y - 60f)
            fingers.send(MotionEvent.ACTION_UP, x + 100f, y - 60f)
            check(viewport.picture.translationX in 99f..101f && viewport.picture.translationY in -61f..-59f)
            hud.start(HudSettings(mode = HudMode.Pro, bottom = true, opacity = 60, size = 120))
        }
        capture("zoom")
        test.onMainChecked("Pro HUD, reset and attach touchpad") {
            val x = stage.width / 2f
            val y = stage.height / 2f
            val strip = hud.getChildAt(0) as HudStrip
            check(strip.contentDescription.contains("解码 3.6ms") && strip.contentDescription.contains("编码 60fps"))
            check(hud.bottom == stage.height - chrome.paddingBottom && hud.scaleX == 1f)
            fingers.doubleTap(x, y)
            check(!viewport.zoomed && viewport.picture.translationX == 0f && viewport.picture.translationY == 0f)
            pad = TouchpadControls(activity, viewport, object : PointerActions {
                override fun move(x: Int, y: Int) { input.add("move") }
                override fun scroll(x: Int, y: Int) { input.add("scroll") }
                override fun button(right: Boolean, pressed: Boolean) { input.add("button") }
                override fun click(right: Boolean) { input.add("click") }
                override fun releaseAll() = Unit
                override fun key(key: RemoteKey, pressed: Boolean, modifiers: Int) = Unit
            })
            stage.addView(pad, FrameLayout.LayoutParams(-1, -2, android.view.Gravity.BOTTOM))
            chrome.bringToFront()
            hud.start(HudSettings(mode = HudMode.Minimal))
            chrome.setToolbarVisible(false)
        }
        test.waitForIdleSync()
        test.onMainChecked("Pinch, pan and double tap never send remote input") {
            val x = stage.width / 2f
            val y = stage.height / 2f
            val span = x / 3
            check(!hud.gear.isShown && hud.getChildAt(0).contentDescription == "FPS 60")
            fingers.pair(x, y, span, span / 3, 0f, 2f)
            check(viewport.zoomed)
            val before = viewport.picture.translationX
            fingers.pair(x, y, span, -span / 2, 0f, 1f)
            check(viewport.picture.translationX < before)
            fingers.doubleTap(x, y)
            check(!viewport.zoomed && input.isEmpty()) { input }
            fingers.pair(x, y, span, 0f, activity.dp(35).toFloat(), 1f)
            fingers.doubleTap(x, y)
            check(input == listOf("scroll", "click", "click")) { input }
            fingers.pair(x, y, span, 0f, 0f, 2f)
            fingers.send(MotionEvent.ACTION_DOWN, x, y)
            fingers.send(MotionEvent.ACTION_MOVE, x + 100f, y)
            fingers.send(MotionEvent.ACTION_UP, x + 100f, y)
            check(viewport.zoomed && input.last() == "move")
            val left = (pad.getChildAt(0) as ViewGroup).getChildAt(0)
            val held = StreamFingers(left)
            held.send(MotionEvent.ACTION_DOWN, 8f, 8f)
            check(pad.dragging)
            fingers.send(MotionEvent.ACTION_DOWN, x, y)
            fingers.send(MotionEvent.ACTION_UP, x, y)
            held.send(MotionEvent.ACTION_UP, 8f, 8f)
            check(!pad.dragging)
        }
        SystemClock.sleep(400)
        test.onMainChecked("Releasing a drag does not turn its second finger into a click") {
            check(input == listOf("scroll", "click", "click", "move", "button", "button")) { input }
            input.clear()
            val x = stage.width / 2f
            val y = stage.height / 2f
            fingers.send(MotionEvent.ACTION_DOWN, x, y)
            fingers.send(MotionEvent.ACTION_UP, x, y)
            pad.detach()
            viewport.fit(16.0 / 9.0, false, activity.dp(110))
            hud.start(HudSettings(mode = HudMode.Off))
        }
        SystemClock.sleep(400)
        test.onMainChecked("No pending click after detach, no masked controls") {
            check(input.isEmpty()) { input }
            val visible = android.graphics.Rect()
            check(viewport.picture.getGlobalVisibleRect(visible))
            check(viewport.zoomed && viewport.picture.scaleX > 1f && !hud.isShown)
            check(visible.bottom <= stage.height - activity.dp(110))
            viewport.fit(16.0 / 9.0, false, 0)
            check(viewport.zoomed && viewport.clipBounds == null)
            val store = SessionHudStore(activity)
            val original = store.settings
            var settings = HudSettings()
            val sheet = showHudSettings(activity, settings, {
                settings = it
                store.settings = it
            }, {}, streaming = true)
            try {
                fun views(v: View): List<View> = listOf(v) + if (v is ViewGroup)
                    (0 until v.childCount).flatMap { views(v.getChildAt(it)) } else emptyList()
                val choices = views(requireNotNull(sheet.window).decorView).filterIsInstance<TextView>()
                check(choices.none { it.text == "GPU" })
                for (name in listOf("专业", "底部", "大", "60%", "丢帧")) {
                    check(choices.single { it.text == name && it.isClickable }.performClick())
                }
                check(settings == HudSettings(HudMode.Pro, true, 60, 120, setOf(HudMetric.Loss)))
                check(SessionHudStore(activity.applicationContext).settings == settings)
            } finally {
                store.settings = original
                sheet.dismiss()
            }
        }
        return "Android stream direct touch, gesture routing, surface transform, touchpad events, HUD modes and settings passed. Fixture video and metrics.\n"
    } finally {
        test.onMainChecked("Release fixture") { hud.stop(); activity.finish() }
    }
}
