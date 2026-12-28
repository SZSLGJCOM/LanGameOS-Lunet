package com.langame.lunet

import android.app.Activity
import android.app.Instrumentation
import android.content.pm.ActivityInfo
import android.content.res.Configuration
import android.graphics.Bitmap
import android.graphics.Rect
import android.os.Bundle
import android.os.SystemClock
import android.view.KeyEvent
import android.view.View
import android.view.ViewGroup
import android.view.SurfaceView
import android.widget.Button
import org.json.JSONArray
import org.json.JSONObject

internal fun verifyRemoteKeyboardMapping() {
    check(remoteKey(KeyEvent.KEYCODE_A) == RemoteKey(0x1e))
    check(remoteKey(KeyEvent.KEYCODE_Z) == RemoteKey(0x2c))
    check(remoteKey(KeyEvent.KEYCODE_CTRL_LEFT) == RemoteKey(0x1d, false, 1))
    check(remoteKey(KeyEvent.KEYCODE_CTRL_RIGHT) == RemoteKey(0x1d, true, 1))
    check(remoteKey(KeyEvent.KEYCODE_NUMPAD_ENTER) == RemoteKey(0x1c, true))
    check(remoteKey(KeyEvent.KEYCODE_ENTER) == RemoteKey(0x1c))
    for (key in listOf(KeyEvent.KEYCODE_BACK, KeyEvent.KEYCODE_HOME, KeyEvent.KEYCODE_VOLUME_UP, KeyEvent.KEYCODE_POWER)) {
        check(remoteKey(key) == null)
    }
    val failure = runCatching { NativeBridge.keyboardKey(0, 0x1e, false, true, 0) }.exceptionOrNull()
    check(failure is IllegalStateException && failure.message == "Lunet input generation is closed") {
        "Keyboard JNI must reject an inactive generation: $failure"
    }
}

internal fun verifyRemoteKeyboardOwnership(instrumentation: Instrumentation) {
    instrumentation.onMainChecked("Panel and physical keyboard share held keys") {
        val events = mutableListOf<Pair<RemoteKey, Boolean>>()
        val controls = RemoteKeyboardControls(instrumentation.targetContext) { key, pressed, _ -> events.add(key to pressed) }
        fun click(label: String) {
            val rows = (0 until controls.childCount).map { controls.getChildAt(it) as ViewGroup }
            val button = rows.flatMap { row -> (0 until row.childCount).map { row.getChildAt(it) } }
                .filterIsInstance<Button>().single { it.text == label }
            check(button.performClick())
        }
        fun physical(code: Int, pressed: Boolean) {
            check(controls.dispatch(KeyEvent(if (pressed) KeyEvent.ACTION_DOWN else KeyEvent.ACTION_UP, code)))
        }
        val control = requireNotNull(remoteKey(KeyEvent.KEYCODE_CTRL_LEFT))
        click("Ctrl")
        physical(KeyEvent.KEYCODE_CTRL_LEFT, true); physical(KeyEvent.KEYCODE_CTRL_LEFT, false)
        check(events.none { it == control to false }) { "Physical release cleared a panel-held Ctrl" }
        click("Ctrl")
        check(events.last() == control to false)
        events.clear()
        physical(KeyEvent.KEYCODE_CTRL_LEFT, true)
        click("Ctrl"); click("Ctrl")
        check(events.none { it == control to false }) { "Panel release cleared a physically held Ctrl" }
        physical(KeyEvent.KEYCODE_CTRL_LEFT, false)
        check(events.last() == control to false)
        events.clear()
        val letter = requireNotNull(remoteKey(KeyEvent.KEYCODE_A))
        physical(KeyEvent.KEYCODE_A, true); click("A")
        check(events.none { it == letter to false }) { "Panel tap cleared a physically held letter" }
        physical(KeyEvent.KEYCODE_A, false)
        check(events.last() == letter to false)

        fun press(deviceId: Int, key: Int) {
            val now = SystemClock.uptimeMillis()
            check(controls.dispatch(KeyEvent(now, now, KeyEvent.ACTION_DOWN, key, 0, 0, deviceId, 0)))
        }
        click("Ctrl")
        press(401, KeyEvent.KEYCODE_CTRL_LEFT)
        press(401, KeyEvent.KEYCODE_A)
        press(401, KeyEvent.KEYCODE_B)
        press(402, KeyEvent.KEYCODE_A)
        events.clear()
        controls.releaseDevice(403)
        check(events.isEmpty())
        controls.releaseDevice(401)
        check(events == listOf(requireNotNull(remoteKey(KeyEvent.KEYCODE_B)) to false)) {
            "Unplugging a keyboard released another keyboard or panel modifier: $events"
        }
        controls.releaseDevice(402)
        check(events.last() == letter to false)
        click("Ctrl")
        check(events.last() == control to false)
    }
}

internal fun verifyKeyboardUi(instrumentation: Instrumentation, activity: Activity) {
    fun keyboardState(phase: String, open: Boolean = true): TouchpadControls {
        val views = lunetViews(activity)
        val controls = views.filterIsInstance<TouchpadControls>().singleOrNull()
        val panel = views.filterIsInstance<RemoteKeyboardControls>().singleOrNull()
        val authorized = views.filterIsInstance<StreamChrome>().singleOrNull()?.let { chrome ->
            descendants(chrome).any { it.contentDescription == "键盘" && it.isEnabled }
        } == true
        val snapshot = NativeBridge.nearbySnapshot()
        val state = JSONObject().put("event", "lunetKeyboardState").put("phase", phase)
            .put("wallTimeMillis", System.currentTimeMillis())
            .put("status", (activity as MainActivity).playbackStatus())
            .put("keyboardActionEnabled", authorized)
            .put("controlsIdentity", controls?.let(System::identityHashCode) ?: 0)
            .put("panelIdentity", panel?.let(System::identityHashCode) ?: 0)
            .put("controlsShown", controls?.isShown == true)
            .put("keyboardVisible", controls?.keyboardVisible == true)
            .put("panelShown", panel?.isShown == true)
            .put("nativeSnapshot", JSONArray().apply { snapshot.forEach { put(it) } })
        instrumentation.sendStatus(1, Bundle().apply { putString("stream", "$state\n") })
        check(!activity.isDestroyed && snapshot[0] == 1L && authorized &&
            controls?.isShown == true && controls.keyboardVisible == open && panel?.isShown == open) {
            "Remote keyboard state changed: $state"
        }
        return requireNotNull(controls)
    }
    fun button(label: String, phase: String): Button {
        val controls = keyboardState(phase)
        val root = if (label == "收起键盘") controls else
            descendants(controls).filterIsInstance<RemoteKeyboardControls>().single()
        return descendants(root).filterIsInstance<Button>().singleOrNull { it.text == label && it.isShown }
            ?: error("Remote key $label is absent from the active keyboard; status=${(activity as MainActivity).playbackStatus()}")
    }
    fun click(label: String) {
        instrumentation.onMainChecked("Reveal remote keyboard $label") {
            val button = button(label, "before reveal $label")
            button.requestRectangleOnScreen(Rect(0, 0, button.width, button.height), true)
        }
        instrumentation.waitForIdleSync()
        instrumentation.onMainChecked("Remote keyboard $label") {
            val button = button(label, "before click $label")
            val visible = Rect()
            check(button.getGlobalVisibleRect(visible) && visible.height() >= button.height) {
                "Remote keyboard $label is clipped: visible=$visible height=${button.height}"
            }
            check(button.isEnabled && button.performClick())
            // A handled click can still synchronously revoke playback after JNI or
            // transport failure. Preserve that cause before searching for the next key.
            keyboardState("after click $label", open = label != "收起键盘")
        }
        instrumentation.waitForIdleSync()
        instrumentation.onMainChecked("Remote keyboard settled after $label") {
            keyboardState("after idle $label", open = label != "收起键盘")
        }
    }
    fun inspectPicture(name: String) {
        instrumentation.waitForIdleSync()
        instrumentation.onMainChecked("Remote picture remains above keyboard") {
            val views = descendants(activity.findViewById(android.R.id.content))
            val surface = views.filterIsInstance<SurfaceView>().single()
            val controls = views.filterIsInstance<TouchpadControls>().single()
            val picture = Rect(); val panel = Rect()
            check(surface.getGlobalVisibleRect(picture) && controls.getGlobalVisibleRect(panel))
            check(picture.height() >= 40 && picture.bottom <= panel.top) {
                "Keyboard obscures the remote picture: picture=$picture controls=$panel"
            }
        }
        val screenshot = requireNotNull(instrumentation.uiAutomation.takeScreenshot())
        requireNotNull(instrumentation.targetContext.getExternalFilesDir(null)).resolve(name).outputStream().use {
            check(screenshot.compress(Bitmap.CompressFormat.PNG, 100, it))
        }
        screenshot.recycle()
    }
    clickLiveStreamTool(instrumentation, activity, "输入方式", requireInput = true)
    clickLunetDialog(instrumentation, "电脑键盘")
    inspectPicture("lunet-keyboard-landscape.png")
    for (label in listOf("Ctrl", "A", "Ctrl", "Tab", "退格", "←", "Enter")) click(label)
    instrumentation.onMainChecked("Hardware keyboard activity dispatch") {
        for ((code, action) in listOf(KeyEvent.KEYCODE_CTRL_RIGHT to KeyEvent.ACTION_DOWN,
            KeyEvent.KEYCODE_B to KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_B to KeyEvent.ACTION_UP,
            KeyEvent.KEYCODE_CTRL_RIGHT to KeyEvent.ACTION_UP)) {
            check(activity.dispatchKeyEvent(KeyEvent(action, code)))
        }
    }
    // Leave the keyboard visible for screenshot inspection. This is only an enqueue receipt;
    // independent host input and Windows message ledgers provide the application receipt.
    instrumentation.sendStatus(0, android.os.Bundle().apply { putString("stream", "Keyboard UI and physical key events enqueued; awaiting host evidence\n") })
    Thread.sleep(8_000)
    instrumentation.onMainChecked("Keyboard reverse landscape") {
        activity.requestedOrientation = ActivityInfo.SCREEN_ORIENTATION_REVERSE_LANDSCAPE
    }
    val rotationDeadline = SystemClock.elapsedRealtime() + 5_000
    var landscapeLayout = false
    while (!landscapeLayout && SystemClock.elapsedRealtime() < rotationDeadline) {
        instrumentation.onMainChecked("Await landscape keyboard layout") {
            val decor = activity.window.decorView
            landscapeLayout = activity.resources.configuration.orientation == Configuration.ORIENTATION_LANDSCAPE &&
                decor.width > decor.height
        }
        if (!landscapeLayout) Thread.sleep(50)
    }
    check(landscapeLayout) { "Landscape configuration did not reach the actual window layout" }
    // Android publishes configuration before its screenshot rotation animation finishes.
    // Wait only in this visual fixture so the screenshot represents the final layout.
    Thread.sleep(500)
    check(activity.resources.configuration.orientation == Configuration.ORIENTATION_LANDSCAPE)
    inspectPicture("lunet-keyboard-reverse-landscape.png")
    instrumentation.onMainChecked("Recreate Surface with keyboard open") {
        descendants(activity.findViewById(android.R.id.content)).filterIsInstance<SurfaceView>().single().visibility = View.GONE
    }
    check((activity as MainActivity).awaitPlaybackIdle(3_000)) { "Keyboard Surface generation did not release" }
    instrumentation.onMainChecked("Restore Surface with keyboard open") {
        descendants(activity.findViewById(android.R.id.content)).filterIsInstance<SurfaceView>().single().visibility = View.VISIBLE
    }
    val restoreDeadline = SystemClock.elapsedRealtime() + 15_000
    var restored = false
    var restorationState = ""
    while (!restored && SystemClock.elapsedRealtime() < restoreDeadline) {
        instrumentation.onMainChecked("Await authorized keyboard restoration") {
            val controls = descendants(activity.findViewById(android.R.id.content)).filterIsInstance<TouchpadControls>()
                .singleOrNull()
            val snapshot = NativeBridge.nearbySnapshot()
            restored = controls?.keyboardVisible == true && snapshot[1] >= 30
            restorationState = JSONObject().put("event", "lunetSurfaceRestoration")
                .put("wallTimeMillis", System.currentTimeMillis())
                .put("status", activity.playbackStatus())
                .put("permissions", activity.playbackInputPermissions())
                .put("controlsPresent", controls != null)
                .put("keyboardVisible", controls?.keyboardVisible == true)
                .put("nativeSnapshot", JSONArray().apply { snapshot.forEach { put(it) } }).toString()
        }
        if (!restored) Thread.sleep(50)
    }
    instrumentation.sendStatus(1, Bundle().apply { putString("stream", "$restorationState\n") })
    check(restored) { "Surface recreation lost the selected input mode or open keyboard: $restorationState" }
    inspectPicture("lunet-keyboard-restored-landscape.png")
    click("Enter")
    click("收起键盘")
    clickLiveStreamTool(instrumentation, activity, "输入方式"); clickLunetDialog(instrumentation, "仅观看")
    instrumentation.onMainChecked("Restore keyboard orientation") {
        activity.requestedOrientation = ActivityInfo.SCREEN_ORIENTATION_SENSOR_LANDSCAPE
    }
}
