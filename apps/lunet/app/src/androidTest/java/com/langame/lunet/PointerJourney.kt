package com.langame.lunet

import android.app.Activity
import android.app.Instrumentation
import android.content.pm.ActivityInfo
import android.content.res.Configuration
import android.graphics.Bitmap
import android.os.Bundle
import android.os.SystemClock
import android.view.InputDevice
import android.view.MotionEvent
import android.view.View
import android.widget.Button
import android.widget.TextView

/** Emits real UI gestures, then leaves remote acknowledgement to the host ledger. */
internal fun verifyPointerUi(instrumentation: Instrumentation, activity: Activity, admission: PlaybackAdmissionEvidence,
    holdForExternalDisconnect: Boolean = true) {
    fun views() = lunetViews(activity)
    fun button(label: String) = views().filterIsInstance<Button>().single { it.text == label && it.isShown }
    lateinit var heldButton: Button
    clickLiveStreamTool(instrumentation, activity, "输入方式", requireInput = true)
    clickLunetDialog(instrumentation, "触控板")
    fun verifyControlsLayout(name: String, requested: Int, orientation: Int) {
        instrumentation.onMainChecked("Request pointer orientation") { activity.requestedOrientation = requested }
        val deadline = SystemClock.elapsedRealtime() + 25_000
        var settled = false
        while (!settled && SystemClock.elapsedRealtime() < deadline) {
            instrumentation.onMainChecked("Await pointer orientation") {
                settled = activity.resources.configuration.orientation == orientation &&
                    views().filterIsInstance<Button>().any { it.text == "左键" && it.isShown && it.height > 0 } &&
                    NativeBridge.nearbySnapshot().let { it[0] == 1L && it[1] >= 30 && it[2] == admission.nativeValue }
            }
            if (!settled) Thread.sleep(50)
        }
        check(settled) { "Pointer controls did not recover after orientation change" }
        instrumentation.waitForIdleSync()
        instrumentation.onMainChecked("Verify pointer controls layout") {
            for (label in listOf("左键", "右键", "键盘")) {
                val control = button(label)
                val bounds = android.graphics.Rect()
                check(control.getGlobalVisibleRect(bounds) && bounds.width() == control.width && bounds.height() == control.height) {
                    "Pointer control is clipped: $label"
                }
            }
        }
        val screenshot = requireNotNull(instrumentation.uiAutomation.takeScreenshot())
        try {
            requireNotNull(instrumentation.targetContext.getExternalFilesDir(null)).resolve(name).outputStream().use {
                check(screenshot.compress(Bitmap.CompressFormat.PNG, 100, it))
            }
        } finally { screenshot.recycle() }
    }
    verifyControlsLayout("input-controls-landscape.png", ActivityInfo.SCREEN_ORIENTATION_LANDSCAPE, Configuration.ORIENTATION_LANDSCAPE)
    verifyControlsLayout("input-controls-reverse-landscape.png", ActivityInfo.SCREEN_ORIENTATION_REVERSE_LANDSCAPE, Configuration.ORIENTATION_LANDSCAPE)
    instrumentation.sendStatus(1, Bundle().apply {
        putString("stream", "Pointer controls landscape/reverse landscape: all controls reachable and one rendered session passed.\n")
    })
    instrumentation.onMainChecked("Dispatch authorized pointer gesture journey") {
        val viewport = views().filterIsInstance<StreamViewport>().single()
        val density = activity.resources.displayMetrics.density
        val time = SystemClock.uptimeMillis()
        fun dispatch(view: View, event: MotionEvent) {
            val consumed = view.dispatchTouchEvent(event)
            val snapshot = NativeBridge.nearbySnapshot()
            val status = views().filterIsInstance<TextView>().joinToString(" | ") { it.text.toString() }
            val action = MotionEvent.actionToString(event.action)
            val observation = "action=$action, pointers=${event.pointerCount}, view=${view.javaClass.simpleName}, " +
                "consumed=$consumed, enabled=${view.isEnabled}, shown=${view.isShown}, " +
                "native=${snapshot.contentToString()}, UI=$status"
            check(snapshot[0] == 1L && snapshot[2] == admission.nativeValue &&
                !status.contains("输入连接已停止") && !status.contains("串流已停止")) {
                "Pointer action stopped the authorized session: $observation"
            }
            check(consumed) { "Pointer gesture was not consumed: $observation" }
        }
        fun touch(view: View, action: Int, x: Float = view.width / 2f, y: Float = view.height / 2f) {
            val event = MotionEvent.obtain(time, SystemClock.uptimeMillis(), action, x, y, 0)
            try { dispatch(view, event) } finally { event.recycle() }
        }
        touch(viewport, MotionEvent.ACTION_DOWN, 60 * density, 40 * density)
        touch(viewport, MotionEvent.ACTION_MOVE, 100 * density, 60 * density)
        touch(viewport, MotionEvent.ACTION_UP, 100 * density, 60 * density)
        for (label in listOf("左键", "右键")) {
            val key = button(label)
            touch(key, MotionEvent.ACTION_DOWN)
            touch(key, MotionEvent.ACTION_UP)
        }
        fun twoFinger(action: Int, y: Float) {
            val properties = Array(2) { index -> MotionEvent.PointerProperties().apply {
                id = index; toolType = MotionEvent.TOOL_TYPE_FINGER
            } }
            val coordinates = Array(2) { index -> MotionEvent.PointerCoords().apply {
                x = (60 + index * 40) * density; this.y = y * density; pressure = 1f; size = 1f
            } }
            val event = MotionEvent.obtain(time, SystemClock.uptimeMillis(), action, 2, properties,
                coordinates, 0, 0, 1f, 1f, 0, 0, InputDevice.SOURCE_TOUCHSCREEN, 0)
            try { dispatch(viewport, event) } finally { event.recycle() }
        }
        touch(viewport, MotionEvent.ACTION_DOWN, 60 * density, 80 * density)
        twoFinger(MotionEvent.ACTION_POINTER_DOWN or (1 shl MotionEvent.ACTION_POINTER_INDEX_SHIFT), 80f)
        twoFinger(MotionEvent.ACTION_MOVE, 50f)
        twoFinger(MotionEvent.ACTION_POINTER_UP or (1 shl MotionEvent.ACTION_POINTER_INDEX_SHIFT), 50f)
        touch(viewport, MotionEvent.ACTION_UP, 60 * density, 50 * density)
        heldButton = button("左键")
        touch(heldButton, MotionEvent.ACTION_DOWN)
        // A second finger's short touch during a held-button drag must not
        // generate a conflicting Click and terminate the authorized stream.
        touch(viewport, MotionEvent.ACTION_DOWN, 60 * density, 40 * density)
        touch(viewport, MotionEvent.ACTION_UP, 60 * density, 40 * density)
        check(NativeBridge.nearbySnapshot()[0] == 1L && heldButton.isPressed) {
            "A short Surface touch while dragging stopped the input session"
        }
    }
    if (!holdForExternalDisconnect) {
        instrumentation.onMainChecked("Release completed pointer journey") {
            val event = MotionEvent.obtain(0, SystemClock.uptimeMillis(), MotionEvent.ACTION_CANCEL, 0f, 0f, 0)
            try { heldButton.dispatchTouchEvent(event) } finally { event.recycle() }
        }
        clickLiveStreamTool(instrumentation, activity, "输入方式"); clickLunetDialog(instrumentation, "仅观看")
        instrumentation.sendStatus(1, Bundle().apply {
            putString("stream", "Pointer UI gesture journey enqueued and released; host application evidence is separate.\n")
        })
        return
    }
    instrumentation.sendStatus(1, Bundle().apply {
        putString("stream", "Pointer UI actions enqueued: move(40,20), left press/release, right press/release, wheel(0,1), left press held. Verify host sink and workload applied/held evidence before external am force-stop. This is not a host acknowledgement.\n")
    })
    // The external runner force-stops only after independent host confirmation.
    // A timeout is failure, never inferred acknowledgement or successful cleanup.
    val deadline = SystemClock.elapsedRealtime() + 90_000
    while (SystemClock.elapsedRealtime() < deadline) Thread.sleep(100)
    instrumentation.onMainChecked("Cancel held pointer after external-confirmation timeout") {
        val event = MotionEvent.obtain(0, SystemClock.uptimeMillis(), MotionEvent.ACTION_CANCEL, 0f, 0f, 0)
        try { heldButton.dispatchTouchEvent(event) } finally { event.recycle() }
    }
    error("No externally confirmed input disconnect arrived within 90 seconds")
}
