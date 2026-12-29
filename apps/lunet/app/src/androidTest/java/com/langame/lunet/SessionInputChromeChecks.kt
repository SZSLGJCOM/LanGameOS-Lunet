package com.langame.lunet

import android.app.Instrumentation
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Insets
import android.graphics.Rect
import android.os.Build
import android.os.SystemClock
import android.view.ContextThemeWrapper
import android.view.DisplayCutout
import android.view.MotionEvent
import android.view.View
import android.view.ViewGroup
import android.view.WindowInsets
import android.widget.FrameLayout
import android.widget.HorizontalScrollView
import android.widget.ImageButton
import android.widget.LinearLayout

internal fun View.captureInputControls(name: String) {
    val bitmap = Bitmap.createBitmap(width, height, Bitmap.Config.ARGB_8888)
    try {
        draw(Canvas(bitmap))
        requireNotNull(context.getExternalFilesDir(null)).resolve("$name.png").outputStream().use {
            check(bitmap.compress(Bitmap.CompressFormat.PNG, 100, it))
        }
    } finally { bitmap.recycle() }
}

private fun checkToolbarInsets(toolbar: GameChrome) {
    val cutout = DisplayCutout(Insets.of(31, 0, 0, 0), Rect(0, 40, 31, 80), null, null, null)
    val gestures = Insets.of(48, 0, 48, 12)
    val stable = Insets.of(0, 21, 0, 47)
    val window = WindowInsets.Builder().setDisplayCutout(cutout).apply {
        if (Build.VERSION.SDK_INT >= 30) {
            setInsets(WindowInsets.Type.statusBars(), Insets.of(0, 21, 0, 0))
            setInsetsIgnoringVisibility(WindowInsets.Type.navigationBars(), stable)
            setInsets(WindowInsets.Type.systemGestures(), gestures)
            setInsets(WindowInsets.Type.ime(), Insets.of(0, 0, 0, 180))
        } else {
            @Suppress("DEPRECATION")
            setSystemWindowInsets(Insets.of(0, 21, 0, 180)).setSystemGestureInsets(gestures).setStableInsets(stable)
        }
    }.build()
    check(window.safeWindowInsets(includeIme = true) == Insets.of(31, 21, 0, 180))
    if (Build.VERSION.SDK_INT >= 30) {
        check(window.navigationBottom() == 0)
        check(window.safeWindowInsets(includeIme = false) == Insets.of(31, 21, 0, 0))
        val restored = WindowInsets.Builder(window)
            .setInsets(WindowInsets.Type.navigationBars(), Insets.of(0, 0, 0, 47)).build()
        check(restored.navigationBottom() == 47)
    } else check(window.navigationBottom() == 47)
    check(window.gamepadInsets() == Insets.of(31, 0, 0, 12))
    toolbar.dispatchApplyWindowInsets(window)
    check(toolbar.paddingLeft == toolbar.dp(16) + 31 && toolbar.paddingRight == toolbar.dp(16))
    check(toolbar.paddingTop == toolbar.dp(12) + 21 && toolbar.paddingBottom == toolbar.dp(12) + 12)
}

private fun hudLabel(action: Int) = uiText(R.string.session_hud_hint, uiText(action))

/** Measure the real Android controls at both sides of the streaming toolbar's breakpoint. */
private fun checkToolbars(test: Instrumentation) = test.onMainChecked("Check shared toolbar states and hit targets") {
    val context = ContextThemeWrapper(test.targetContext, R.style.LunetTheme)
    val size = context.dp(48)
    fun View.place(widthDp: Int, heightDp: Int) {
        fun exact(dp: Int) = View.MeasureSpec.makeMeasureSpec(context.dp(dp), View.MeasureSpec.EXACTLY)
        measure(exact(widthDp), exact(heightDp))
        layout(0, 0, measuredWidth, measuredHeight)
    }
    fun View.tool(label: String): ImageButton {
        val matches = ArrayList<View>()
        findViewsWithText(matches, label, View.FIND_VIEWS_WITH_CONTENT_DESCRIPTION)
        return (matches.single { it.contentDescription == label } as ImageButton).also {
            check(it.width >= size && it.height >= size && it.isFocusable && it.tooltipText == label)
        }
    }
    var closed = false
    val shortcuts = LinuxHotkeyBar(context, { _, _ -> error("unexpected key") }) { closed = true }
    shortcuts.place(320, 48)
    val close = shortcuts.tool(uiText(R.string.controls_hide_hotkeys))
    val scroller = shortcuts.getChildAt(0) as HorizontalScrollView
    check(close.right <= shortcuts.width && scroller.right <= close.left && scroller.canScrollHorizontally(1))
    scroller.scrollTo(scroller.getChildAt(0).width, 0)
    check(close.performClick() && closed)
    shortcuts.place(720, 48)
    shortcuts.captureInputControls("input-shortcuts")

    val stream = StreamChrome(context, {}, {}, {}, {}, {}, {}, {}, {})
    for (width in listOf(384, 720)) {
        stream.render("客厅电脑", null, true, "已连接", true, StreamInputMode.TOUCHPAD)
        stream.updateControls(0, true)
        stream.place(width, 112)
        val input = stream.tool(uiText(R.string.stream_input))
        val keyboard = stream.tool(uiText(R.string.controls_keyboard))
        val group = input.parent as ViewGroup
        val bounds = Rect(0, 0, group.width, group.height)
        stream.offsetDescendantRectToMyCoords(group, bounds)
        check(input.isSelected && keyboard.isSelected && bounds.left >= 0 && bounds.right == stream.width)
        check(bounds.bottom <= stream.height && bounds.top >= if (width == 384) size else 0)
        check(keyboard.right <= input.left && input.right <= stream.tool(uiText(R.string.stream_disconnect)).left)
        if (width == 720) group.captureInputControls("input-stream")
        stream.render("客厅电脑", null, true, "已连接", false, StreamInputMode.WATCH)
        stream.updateControls(0, false)
        check(!input.isSelected && !keyboard.isSelected && !keyboard.isEnabled)
        stream.setToolbarVisible(false)
        stream.place(width, 112)
        check(!stream.toolbarVisible && (0 until stream.childCount).none { stream.getChildAt(it).visibility == View.VISIBLE })
        stream.toggleToolbar()
        check(stream.toolbarVisible)
    }

    // Render the same safe area in each mode. Check both the stacked and single-row layouts.
    val pad = ArcadePad(context, 4, { _, _ -> }).apply { setPadding(dp(8), dp(8), dp(8), dp(8)) }
    val arcade = ArcadeChrome(context, pad, ArcadeGame("one", "one.zip", "星际竞速", "Cabinet", 4, 2), false, {}, {})
    val linux = SessionInputChrome(context, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}).apply {
        setGame("星海漫游", "Steam · Linux")
        setPadShown(true)
        setToolbarVisible(true)
    }
    stream.render("客厅电脑", VideoTarget("video/hevc", 1920, 1080, 60, 1), true, "已连接", true, StreamInputMode.DIRECT)
    val headers = listOf(linux, arcade, stream)
    checkToolbarInsets(linux)
    val comparison = LinearLayout(context).apply {
        orientation = LinearLayout.VERTICAL
        setBackgroundColor(0xff364857.toInt())
        for (view in headers) {
            view.safeInsets(0, 0, 0, 0)
            addView(view, LinearLayout.LayoutParams(-1, dp(144)))
        }
    }
    for (width in listOf(320, 384, 720)) {
        pad.place(width, 412)
        comparison.place(width, 432)
        val collapse = headers.map { header ->
            val button = header.tool(uiText(R.string.session_collapse))
            Rect(0, 0, button.width, button.height).also {
                header.offsetDescendantRectToMyCoords(button, it)
                check(it.top >= header.paddingTop && it.bottom <= header.height - header.paddingBottom) { it }
            }
        }
        check(collapse.distinct().size == 1 && collapse.first().right == comparison.width - context.dp(16)) { collapse }
        for (header in listOf(linux, stream)) {
            val gauge = header.tool(hudLabel(R.string.session_hide_hud))
            val rail = gauge.parent.parent as HorizontalScrollView
            check(!rail.canScrollHorizontally(1) && !rail.canScrollHorizontally(-1)) { "Clipped actions at ${width}dp" }
        }
        for (key in listOf("arcade-coin", "arcade-start")) {
            check(pad.findViewWithTag<View>(key).top >= arcade.toolbarBottom)
        }
        comparison.captureInputControls("game-toolbars-$width")
    }
    linux.setToolbarVisible(false)
}

/** Exercise the real floating view and its screen-coordinate dispatch without launching a guest. */
internal fun verifySessionInputChrome(test: Instrumentation) {
    checkToolbars(test)
    val activity = launchProbeActivity(test)
    lateinit var chrome: SessionInputChrome
    var pad = false
    var relative = false
    var keyboard = 0
    var openedMenu = 0
    var settingsOpened = 0
    var performance = HudMode.Pro
    val store = SessionHudStore(activity)
    val original = store.settings
    val originalVisible = if (original.mode == HudMode.Off) store.settingsAfterToggle() else original
    val activeHud = HudSettings(mode = HudMode.Pro, opacity = 95, hidden = setOf(HudMetric.Loss))
    lateinit var stream: StreamChrome
    val hud = test.onMainChecked("Create streaming performance strip") {
        StreamSessionHudView(activity, { settingsOpened++ }) {
            StreamHudReading(receiveFps = 60.0, networkRttMs = 7.0, receiveKbps = 18200,
                decodeMsP50 = 3.2, decodeMsP95 = 4.8, hostEncodeFps = 60.0, presentedFps = 60.0)
        }
    }
    var exits = 0
    fun button(label: String): View {
        val matches = ArrayList<View>()
        chrome.findViewsWithText(matches, label, View.FIND_VIEWS_WITH_CONTENT_DESCRIPTION)
        return matches.single { it.isShown && it.contentDescription == label }
    }
    fun bounds(view: View): Rect {
        val xy = IntArray(2)
        view.getLocationOnScreen(xy)
        check(view.width >= activity.dp(48) && view.height >= activity.dp(48))
        return Rect(xy[0], xy[1], xy[0] + view.width, xy[1] + view.height)
    }
    fun touch(action: Int, area: Rect): Boolean {
        val now = SystemClock.uptimeMillis()
        val event = MotionEvent.obtain(now, now, action, area.exactCenterX(), area.exactCenterY(), 0)
        return try { chrome.consumeTouch(event) } finally { event.recycle() }
    }
    fun tap(label: String): Rect {
        val area = test.onMainChecked(label) {
            val view = button(label)
            check(view.isEnabled && view.isFocusable && view.tooltipText == label)
            bounds(view).also { check(touch(MotionEvent.ACTION_DOWN, it) && touch(MotionEvent.ACTION_UP, it)) }
        }
        test.waitForIdleSync()
        SystemClock.sleep(HomeMotion.BASE_MS)
        return area
    }
    fun capture(name: String) = test.onMainChecked("Capture $name") { chrome.captureInputControls(name) }
    try {
        test.onMainChecked("Attach Linux input toolbar") {
            val context = ContextThemeWrapper(activity, android.R.style.Theme_Black_NoTitleBar_Fullscreen)
            chrome = SessionInputChrome(context, { pad = !pad; chrome.setPadShown(pad) },
                { relative = !relative; chrome.setRelative(relative) }, { keyboard++ }, {},
                { exits++ }, { openedMenu++ }, {}, { settingsOpened++ }, {
                    performance = performance.toggled(HudMode.Pro.id)
                    chrome.setHudMode(performance)
                }, {})
            chrome.setGame("星海漫游", "Steam · Linux")
            chrome.setBackgroundColor(0xff364857.toInt())
            chrome.setHudMode(performance)
            activity.addContentView(chrome, FrameLayout.LayoutParams(-1, -1))
        }
        test.waitForIdleSync()
        verifyLinuxHotkeys(test, activity, chrome)
        capture("input-folded")
        test.onMainChecked("Back reveals the previously hidden Linux toolbar") {
            check(!chrome.toolbarVisible && (0 until chrome.childCount).none { chrome.getChildAt(it).isShown })
            chrome.toggleToolbar()
        }
        test.waitForIdleSync()
        capture("input-direct")
        val gamepad = tap(uiText(R.string.session_show_pad))
        val pointer = tap(uiText(R.string.session_use_touchpad))
        val hidePad = uiText(R.string.session_hide_pad)
        val direct = uiText(R.string.session_use_direct)
        capture("input-touchpad")
        test.onMainChecked("Check state and gameplay drag crossing the toolbar") {
            check(pad && relative && button(hidePad).isSelected)
            check(bounds(button(hidePad)) == gamepad && bounds(button(direct)) == pointer)
            val outside = Rect(gamepad).apply { offset(0, height() * 2) }
            check(!touch(MotionEvent.ACTION_DOWN, outside))
            check(!touch(MotionEvent.ACTION_MOVE, gamepad) && !touch(MotionEvent.ACTION_UP, gamepad))
        }
        val visibleHud = hudLabel(R.string.session_hide_hud)
        val hiddenHud = hudLabel(R.string.session_show_hud)
        test.onMainChecked("Performance shortcut reflects the active mode") { check(button(visibleHud).isSelected) }
        val gauge = tap(visibleHud)
        test.onMainChecked("Long-press while off does not enable the strip") {
            check(performance == HudMode.Off && !button(hiddenHud).isSelected)
            check(touch(MotionEvent.ACTION_DOWN, gauge))
        }
        SystemClock.sleep(android.view.ViewConfiguration.getLongPressTimeout() + 250L)
        test.onMainChecked("Release after opening performance settings") {
            check(touch(MotionEvent.ACTION_UP, gauge))
        }
        test.waitForIdleSync()
        check(settingsOpened == 1 && performance == HudMode.Off)
        tap(hiddenHud)
        check(performance == HudMode.Pro)
        tap(SessionMenuText.keyboard)
        val collapse = tap(uiText(R.string.session_collapse))
        test.onMainChecked("No folded tab or invisible touch targets remain") {
            check(keyboard == 1 && pad && relative && !chrome.toolbarVisible)
            check((0 until chrome.childCount).none { chrome.getChildAt(it).isShown })
            check(!touch(MotionEvent.ACTION_DOWN, collapse) && !touch(MotionEvent.ACTION_UP, collapse))
            check(!touch(MotionEvent.ACTION_DOWN, gamepad) && !touch(MotionEvent.ACTION_UP, gamepad))
        }
        test.onMainChecked("Toggle the toolbar back on") { chrome.toggleToolbar() }
        test.waitForIdleSync()
        tap(hidePad)
        tap(direct)
        check(!pad && !relative && keyboard == 1)
        tap(SessionMenuText.menuTitle)
        test.uiAutomation.waitForIdle(150, 4_000)
        test.saveUiScreenshot(requireNotNull(activity.getExternalFilesDir(null)).resolve("game-menu.png"))
        clickLunetDialog(test, SessionMenuText.menuTitle)
        check(openedMenu == 1 && exits == 0)
        test.onMainChecked("Check Back keeps the game alive") {
            chrome.toggleToolbar()
            check(!chrome.toolbarVisible)
            chrome.toggleToolbar()
            check(chrome.toolbarVisible && exits == 0)
        }
        test.waitForIdleSync()
        tap(SessionMenuText.end)
        check(exits == 1)

        // The other menus must stay actionable without a paired host or a ROM.
        var picture = 0
        var pauses = 0
        test.onMainChecked("Attach streaming toolbar") {
            chrome.visibility = View.GONE
            store.settings = activeHud
            stream = StreamChrome(activity, {}, {}, {}, { picture++ }, {}, { exits++ }, { settingsOpened++ }, {
                val updated = SessionHudStore(activity).settingsAfterToggle()
                store.settings = updated
                stream.setHudMode(updated.mode)
                hud.start(updated)
            })
            stream.safeInsets(0, 0, 0, 0)
            stream.setBackgroundColor(0xff364857.toInt())
            stream.render("客厅电脑", VideoTarget("video/hevc", 1920, 1080, 60, 1), true, "已连接", true, StreamInputMode.DIRECT)
            stream.attachHud(hud)
            stream.setHudMode(store.settings.mode)
            activity.addContentView(stream, FrameLayout.LayoutParams(-1, activity.dp(148)))
            hud.start(store.settings)
        }
        test.waitForIdleSync()
        clickLunetView(test, activity, uiText(R.string.stream_menu))
        clickLunetDialog(test, HomeUiText.pictureSettings)
        check(picture == 1 && exits == 1)
        clickLunetView(test, activity, uiText(R.string.stream_menu))
        clickLunetDialog(test, uiText(R.string.session_hide_toolbar))
        check(!stream.toolbarVisible)
        test.onMainChecked("Back restores the streaming toolbar") {
            stream.toggleToolbar()
            check(stream.toolbarVisible)
        }
        test.waitForIdleSync()
        clickLunetView(test, activity, visibleHud)
        test.onMainChecked("Turning off performance leaves the toolbar open") {
            check(stream.toolbarVisible && !hud.isShown && store.settings == activeHud.copy(mode = HudMode.Off))
            check(settingsOpened == 1 && SessionHudStore(activity).settingsAfterToggle() == activeHud)
            stream.captureInputControls("stream-performance-off")
            val toggle = lunetViews(activity).single { it.isShown && it.contentDescription == hiddenHud }
            check(!toggle.isSelected && toggle.performLongClick() && settingsOpened == 2 && !hud.isShown)
        }
        clickLunetView(test, activity, hiddenHud)
        test.onMainChecked("Restore the saved performance mode and metrics") {
            check(store.settings == activeHud && hud.isShown && hud.top >= stream.toolbarBottom)
            stream.captureInputControls("stream-performance-on")
        }
        val arcade = test.onMainChecked("Attach arcade toolbar") {
            stream.visibility = View.GONE
            val game = ArcadeGame("one", "one.zip", "星际竞速", "Cabinet", 4, 2)
            val arcade = ArcadeChrome(activity, ArcadePad(activity, 4, { _, _ -> }), game, false, { pauses++ }, { exits++ })
            activity.addContentView(arcade, FrameLayout.LayoutParams(-1, -1))
            arcade
        }
        test.waitForIdleSync()
        test.onMainChecked("A toolbar press must not bring the gamepad back") {
            val pause = bounds(arcade.findViewWithTag("arcade-pause"))
            check(arcade.hitsToolbar(pause.exactCenterX(), pause.exactCenterY()))
            check(!arcade.hitsToolbar(pause.exactCenterX(), pause.bottom + pause.height().toFloat()))
        }
        clickLunetView(test, activity, uiText(R.string.arcade_ui_menu))
        clickLunetDialog(test, uiText(R.string.arcade_ui_pause_menu))
        check(pauses == 1 && exits == 1)

        // Start all three clocks together. Holding a finger on the Linux title suspends only its timer.
        val bars = listOf(chrome, stream, arcade)
        check(GameChrome.IDLE_MS == 4_000L)
        test.onMainChecked("Show all toolbars") {
            for (bar in bars) {
                bar.visibility = View.VISIBLE
                bar.setToolbarVisible(true)
            }
        }
        test.awaitUi("Toolbar window regains focus after closing the arcade menu") {
            bars.all { it.hasWindowFocus() && !it.isLayoutRequested }
        }
        val (title, started) = test.onMainChecked("Hold Linux title and start idle timers") {
            val area = Rect(activity.dp(94), chrome.paddingTop, activity.dp(138), chrome.toolbarBottom)
            check(bars.all { it.hasWindowFocus() })
            bars.forEach { it.setToolbarVisible(true) }
            check(touch(MotionEvent.ACTION_DOWN, area))
            area to SystemClock.uptimeMillis()
        }
        // Order the observations and the hide callbacks on the same queue, after the initial layout.
        test.onMainCheckedAt(started + 3_100, "No early dismissal, status updates do not restart the timer") {
            check(bars.all { it.toolbarVisible && it.hasWindowFocus() })
            stream.render("客厅电脑", null, true, "已连接", true, StreamInputMode.DIRECT)
            arcade.setWaiting(false)
        }
        test.onMainCheckedAt(started + 4_350, "Only the active press keeps the toolbar open") {
            check(chrome.toolbarVisible && !arcade.toolbarVisible && !stream.toolbarVisible)
        }
        test.waitForIdleSync()
        test.onMainChecked("Layout follows toolbar dismissal") {
            check(arcade.toolbarBottom == 0 && stream.toolbarBottom == 0)
            check(hud.isShown && hud.top == stream.paddingTop && store.settings == activeHud)
            stream.captureInputControls("stream-performance-only")
            check(touch(MotionEvent.ACTION_CANCEL, title))
            stream.beginConnection()
        }
        SystemClock.sleep(4_350)
        test.onMainChecked("Linux hides after release, a pending stream retains Cancel") {
            check(!chrome.toolbarVisible && stream.toolbarVisible)
            check(!touch(MotionEvent.ACTION_DOWN, title) && !touch(MotionEvent.ACTION_UP, title))
            check(!arcade.hitsToolbar(collapse.exactCenterX(), collapse.exactCenterY()))
            for (bar in listOf(chrome, arcade)) {
                bar.toggleToolbar()
                check(bar.toolbarVisible)
            }
            check(pauses == 1 && exits == 1)
            stream.visibility = View.GONE
            arcade.visibility = View.GONE
            chrome.setToolbarVisible(false)
        }
        checkPlayerSheets(test, activity)
    } finally {
        test.onMainChecked("Finish toolbar fixture") {
            hud.stop()
            if (original.mode == HudMode.Off) store.settings = originalVisible
            store.settings = original
            activity.finish()
        }
    }
}
