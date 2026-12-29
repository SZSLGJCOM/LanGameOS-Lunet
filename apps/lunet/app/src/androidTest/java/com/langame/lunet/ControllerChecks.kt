package com.langame.lunet

import android.app.Instrumentation
import android.content.ContextWrapper
import android.content.SharedPreferences
import android.graphics.Rect
import android.os.SystemClock
import android.view.InputDevice
import android.view.KeyEvent
import android.view.MotionEvent
import android.view.View
import android.widget.Button

/** Real native touch dispatch against the production controls; no host or input permission is simulated. */
internal fun verifyControllerControls(instrumentation: Instrumentation) {
    val store = "instrumentation.controller." + java.util.UUID.randomUUID()
    val context = object : ContextWrapper(instrumentation.targetContext) {
        override fun getSharedPreferences(name: String, mode: Int): SharedPreferences =
            super.getSharedPreferences(if (name == "controller") store else name, mode)
    }
    try {
        instrumentation.onMainChecked("Controller layout, touch ownership and preferences") {
            val preferences = ControllerPreferences(context)
            val configured = ControllerConfiguration(ControllerLayout.DIRECTION, 130, 42, false)
            preferences.save(configured)
            check(ControllerPreferences(context).read() == configured) { "Controller preferences did not survive reconstruction" }
            check(preferences.reset() == ControllerConfiguration())
            check(ControllerPreferences(context).read() == ControllerConfiguration())
            val events = mutableListOf<String>()
            val pad = GamepadControls(context, object : GamepadActions {
                override fun button(index: Int, pressed: Boolean) { events.add("button:$index:$pressed") }
                override fun axis(index: Int, value: Int) { events.add("axis:$index:$value") }
                override fun releaseAll() { events.add("release") }
            }).apply { setPadding(dp(36), dp(16), dp(36), dp(28)) }
            fun children() = descendants(pad).drop(1)
            fun boundsInPad(view: View) = Rect(0, 0, view.width, view.height).also { pad.offsetDescendantRectToMyCoords(view, it) }
            fun button(label: String) = children().filterIsInstance<Button>().single { it.text == label }
            fun layout(width: Int, height: Int) {
                pad.measure(View.MeasureSpec.makeMeasureSpec(context.dp(width), View.MeasureSpec.EXACTLY),
                    View.MeasureSpec.makeMeasureSpec(context.dp(height), View.MeasureSpec.EXACTLY))
                pad.layout(0, 0, context.dp(width), context.dp(height))
            }
            for ((width, height) in listOf(640 to 360, 960 to 540, 1280 to 800)) {
                for (arrangement in ControllerLayout.entries) for (size in listOf(100, 115, 130)) {
                    pad.applyConfiguration(ControllerConfiguration(arrangement, size, 75, false))
                    layout(width, height)
                    val targets = children().filter { it is Button || it is ControllerStick }
                    check(targets.size == 18) { "Expected 14 buttons, 2 triggers and 2 sticks" }
                    for ((index, target) in targets.withIndex()) {
                        check(target.width >= context.dp(48) && target.height >= context.dp(48)) { "Small hit target: ${target.contentDescription}" }
                        if (target is Button && target.text in listOf("Select", "Start")) {
                            val textLayout = requireNotNull(target.layout)
                            val textWidth = target.width - target.compoundPaddingLeft - target.compoundPaddingRight
                            check(textLayout.lineCount == 1 && textLayout.getLineEnd(0) == target.text.length &&
                                textLayout.getLineWidth(0) <= textWidth) { "Controller label is clipped: ${target.text}" }
                        }
                        val bounds = boundsInPad(target)
                        check(bounds.left >= pad.paddingLeft && bounds.top >= pad.paddingTop &&
                            bounds.right <= pad.width - pad.paddingRight && bounds.bottom <= pad.height - pad.paddingBottom) {
                            "Clipped controller at $width × $height: ${target.contentDescription} $bounds"
                        }
                        for (other in targets.drop(index + 1)) check(!Rect.intersects(bounds, boundsInPad(other))) {
                            "Overlapping controls at $width × $height / $size%: ${target.contentDescription}, ${other.contentDescription}"
                        }
                    }
                }
            }
            pad.applyConfiguration(ControllerConfiguration(haptics = false)); layout(640, 360)
            events.clear()
            listOf("A", "B", "X", "Y", "LB", "RB", "Select", "Start", "L3", "R3", "↑", "↓", "←", "→")
                .forEachIndexed { index, label ->
                    button(label).performClick()
                    check(events.takeLast(2) == listOf("button:$index:true", "button:$index:false"))
                }
            for ((label, index) in listOf("LT" to 4, "RT" to 5)) {
                button(label).performClick()
                check(events.takeLast(2) == listOf("axis:$index:32767", "axis:$index:0"))
            }
            val now = SystemClock.uptimeMillis()
            fun touch(view: View, action: Int, points: List<Triple<Int, Float, Float>>) {
                val properties = points.map { (id, _, _) -> MotionEvent.PointerProperties().apply {
                    this.id = id; toolType = MotionEvent.TOOL_TYPE_FINGER
                } }.toTypedArray()
                val coordinates = points.map { (_, x, y) -> MotionEvent.PointerCoords().apply {
                    this.x = x; this.y = y; pressure = 1f; size = 1f
                } }.toTypedArray()
                val event = MotionEvent.obtain(now, SystemClock.uptimeMillis(), action, points.size, properties,
                    coordinates, 0, 0, 1f, 1f, 0, 0, InputDevice.SOURCE_TOUCHSCREEN, 0)
                try { check(view.dispatchTouchEvent(event)) } finally { event.recycle() }
            }
            fun one(view: View, action: Int, id: Int = 3, x: Float = view.width / 2f) =
                touch(view, action, listOf(Triple(id, x, view.height / 2f)))
            fun physical(key: Int, pressed: Boolean, deviceId: Int = 0) {
                check(pad.dispatch(KeyEvent(now, now, if (pressed) KeyEvent.ACTION_DOWN else KeyEvent.ACTION_UP,
                    key, 0, 0, deviceId, 0, 0, InputDevice.SOURCE_GAMEPAD)))
            }
            fun joystick(deviceId: Int, releaseInBatch: Boolean = false, axes: MotionEvent.PointerCoords.() -> Unit) {
                val event = MotionEvent.obtain(now, now, MotionEvent.ACTION_MOVE, 1,
                    arrayOf(MotionEvent.PointerProperties().apply { id = 0 }),
                    arrayOf(MotionEvent.PointerCoords().apply(axes)), 0, 0, 1f, 1f, deviceId, 0, InputDevice.SOURCE_JOYSTICK, 0)
                if (releaseInBatch) event.addBatch(now + 1, arrayOf(MotionEvent.PointerCoords()), 0)
                try { check(pad.motion(event)) } finally { event.recycle() }
            }
            events.clear()
            joystick(404, releaseInBatch = true) {
                setAxisValue(MotionEvent.AXIS_HAT_Y, -1f)
                setAxisValue(MotionEvent.AXIS_RTRIGGER, .75f)
            }
            check(events == listOf("button:10:true", "axis:5:24575", "button:10:false", "axis:5:0")) {
                "A batched D-pad tap or trigger pull was lost: $events"
            }
            pad.releaseDevice(404)
            events.clear()
            val dpadRight = KeyEvent(now, now, KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_DPAD_RIGHT,
                0, 0, 404, 0, 0, InputDevice.SOURCE_DPAD)
            check(pad.dispatch(dpadRight))
            joystick(404) { setAxisValue(MotionEvent.AXIS_HAT_X, 1f) }
            check(pad.dispatch(KeyEvent.changeAction(dpadRight, KeyEvent.ACTION_UP)))
            check(events == listOf("button:13:true"))
            pad.releaseDevice(404)
            check(events == listOf("button:13:true", "button:13:false"))
            val a = button("A")
            events.clear()
            one(a, MotionEvent.ACTION_DOWN)
            val pair = listOf(Triple(3, 20f, 20f), Triple(7, 30f, 30f))
            touch(a, MotionEvent.ACTION_POINTER_DOWN or (1 shl MotionEvent.ACTION_POINTER_INDEX_SHIFT), pair)
            touch(a, MotionEvent.ACTION_POINTER_UP, pair)
            one(a, MotionEvent.ACTION_MOVE, 7); one(a, MotionEvent.ACTION_UP, 7)
            check(events == listOf("button:0:true", "button:0:false")) { "A second finger inherited or re-clicked a released button" }

            events.clear()
            physical(KeyEvent.KEYCODE_BUTTON_A, true)
            one(a, MotionEvent.ACTION_DOWN); one(a, MotionEvent.ACTION_CANCEL)
            check(events == listOf("button:0:true")) { "Touch cancellation released a physical key" }
            physical(KeyEvent.KEYCODE_BUTTON_A, false)
            check(events.last() == "button:0:false")

            events.clear()
            val lt = button("LT")
            physical(KeyEvent.KEYCODE_BUTTON_L2, true); one(lt, MotionEvent.ACTION_DOWN)
            physical(KeyEvent.KEYCODE_BUTTON_L2, false)
            check(events == listOf("axis:4:32767")) { "Physical trigger release erased a touch trigger" }
            one(lt, MotionEvent.ACTION_CANCEL)
            check(events.last() == "axis:4:0")

            events.clear()
            one(a, MotionEvent.ACTION_DOWN); one(lt, MotionEvent.ACTION_DOWN)
            pad.setGyroStick(3200, 0)
            physical(KeyEvent.KEYCODE_BUTTON_A, true, 401)
            physical(KeyEvent.KEYCODE_BUTTON_L2, true, 401)
            physical(KeyEvent.KEYCODE_BUTTON_X, true, 401)
            physical(KeyEvent.KEYCODE_BUTTON_B, true, 402)
            physical(KeyEvent.KEYCODE_DPAD_RIGHT, true, 402)
            joystick(401) {
                setAxisValue(MotionEvent.AXIS_HAT_X, 1f)
                setAxisValue(MotionEvent.AXIS_Z, 1f)
            }
            check(events == listOf("button:0:true", "axis:4:32767", "axis:2:3200", "button:2:true",
                "button:1:true", "button:13:true", "axis:2:32767")) { "Shared controls lost an owner: $events" }
            events.clear()
            pad.releaseDevice(403)
            check(events.isEmpty())
            pad.releaseDevice(401)
            check(events == listOf("button:2:false", "axis:2:3200")) { "Device removal erased another owner: $events" }
            pad.releaseDevice(402)
            check(events.takeLast(2) == listOf("button:1:false", "button:13:false"))
            one(a, MotionEvent.ACTION_UP); one(lt, MotionEvent.ACTION_UP)
            pad.setGyroStick(0, 0)
            check(events.takeLast(3) == listOf("button:0:false", "axis:4:0", "axis:2:0"))

            events.clear()
            joystick(405) {
                setAxisValue(MotionEvent.AXIS_BRAKE, .5f)
                setAxisValue(MotionEvent.AXIS_GAS, .25f)
            }
            physical(KeyEvent.KEYCODE_BUTTON_L2, true, 405)
            one(lt, MotionEvent.ACTION_DOWN)
            one(lt, MotionEvent.ACTION_UP)
            joystick(405) {}
            physical(KeyEvent.KEYCODE_BUTTON_L2, false, 405)
            check(events == listOf("axis:4:16384", "axis:5:8192", "axis:4:32767", "axis:4:16384",
                "axis:4:0", "axis:5:0")) { "Duplicate keys or touch changed analog trigger pressure: $events" }

            events.clear()
            joystick(405) { setAxisValue(MotionEvent.AXIS_Z, .75f) }
            joystick(406) { setAxisValue(MotionEvent.AXIS_RZ, .5f) }
            check(events == listOf("axis:2:24575")) { "Sticks from two controllers created a diagonal: $events" }
            pad.releaseDevice(405)
            check(events.takeLast(2) == listOf("axis:2:0", "axis:3:-16383")) { "Second stick lost its direction: $events" }
            pad.releaseDevice(406)
            check(events.last() == "axis:3:0")

            events.clear()
            val b = button("B")
            val aPoint = Triple(0, a.left + a.width / 2f, a.top + a.height / 2f)
            val bPoint = Triple(1, b.left + b.width / 2f, b.top + b.height / 2f)
            touch(pad, MotionEvent.ACTION_DOWN, listOf(aPoint))
            touch(pad, MotionEvent.ACTION_POINTER_DOWN or (1 shl MotionEvent.ACTION_POINTER_INDEX_SHIFT), listOf(aPoint, bPoint))
            touch(pad, MotionEvent.ACTION_POINTER_UP, listOf(aPoint, bPoint))
            check(events == listOf("button:0:true", "button:1:true", "button:0:false")) { "Parent dispatch mixed simultaneous controls: $events" }
            touch(pad, MotionEvent.ACTION_UP, listOf(bPoint))
            check(events.last() == "button:1:false")

            events.clear()
            val leftStick = uiText(R.string.controls_gamepad_stick, "L")
            val stick = children().filterIsInstance<ControllerStick>().single { it.contentDescription == leftStick }
            one(stick, MotionEvent.ACTION_DOWN, x = stick.width.toFloat())
            check(events.contains("axis:0:32767"))
            touch(stick, MotionEvent.ACTION_POINTER_DOWN or (1 shl MotionEvent.ACTION_POINTER_INDEX_SHIFT),
                listOf(Triple(3, stick.width.toFloat(), stick.height / 2f), Triple(7, 0f, stick.height / 2f)))
            touch(stick, MotionEvent.ACTION_POINTER_UP, pair)
            val afterRelease = events.toList()
            one(stick, MotionEvent.ACTION_MOVE, 7, 0f); one(stick, MotionEvent.ACTION_UP, 7)
            check(events == afterRelease && events.last() == "axis:0:0") { "Stick ownership transferred after the first finger lifted" }

            events.clear()
            joystick(408) { setAxisValue(MotionEvent.AXIS_Y, .75f) }
            one(stick, MotionEvent.ACTION_DOWN, x = stick.width.toFloat())
            joystick(408) { setAxisValue(MotionEvent.AXIS_Y, .5f) }
            check(events == listOf("axis:1:-24575", "axis:1:0", "axis:0:32767")) {
                "A touch and a physical stick created a diagonal: $events"
            }
            one(stick, MotionEvent.ACTION_UP)
            check(events.takeLast(2) == listOf("axis:0:0", "axis:1:-16383")) {
                "Lifting the thumb did not restore the physical direction: $events"
            }
            pad.releaseDevice(408)
            check(events.last() == "axis:1:0")

            physical(KeyEvent.KEYCODE_BUTTON_A, true)
            one(lt, MotionEvent.ACTION_DOWN)
            events.clear()
            pad.applyConfiguration(ControllerConfiguration(ControllerLayout.DIRECTION, haptics = false))
            check(events == listOf("axis:4:0")) { "Reconfiguring touch released a physical hold or retained a trigger: $events" }
            physical(KeyEvent.KEYCODE_BUTTON_A, false)
            check(events.last() == "button:0:false")
            pad.cancel(); check(events.last() == "release")

            events.clear()
            val dpad = children().filterIsInstance<ControllerDirectionPad>().single()
            fun direction(action: Int, x: Float, y: Float) = touch(dpad, action,
                listOf(Triple(3, dpad.width * x, dpad.height * y)))
            direction(MotionEvent.ACTION_DOWN, 0.5f, 0.5f)
            check(events.isEmpty()) { "The D-pad center must be neutral" }
            direction(MotionEvent.ACTION_MOVE, 0.5f, 0.1f)
            direction(MotionEvent.ACTION_MOVE, 0.9f, 0.1f)
            direction(MotionEvent.ACTION_MOVE, 0.9f, 0.5f)
            direction(MotionEvent.ACTION_MOVE, 0.9f, 0.9f)
            direction(MotionEvent.ACTION_MOVE, 0.5f, 0.5f)
            direction(MotionEvent.ACTION_CANCEL, 0.5f, 0.5f)
            check(events == listOf("button:10:true", "button:13:true", "button:10:false", "button:11:true",
                "button:11:false", "button:13:false")) { "A thumb must slide across cardinal, diagonal and neutral D-pad states: $events" }
            events.clear()
            direction(MotionEvent.ACTION_DOWN, 0.9f, 0.5f)
            direction(MotionEvent.ACTION_MOVE, 0.1f, 0.5f)
            direction(MotionEvent.ACTION_MOVE, 0.5f, 0.9f)
            direction(MotionEvent.ACTION_MOVE, 0.5f, 0.1f)
            direction(MotionEvent.ACTION_CANCEL, 0.5f, 0.1f)
            val touchDirections = mutableSetOf<Int>()
            for (event in events) {
                val parts = event.split(':')
                val index = parts[1].toInt()
                if (parts[2] == "true") touchDirections.add(index) else touchDirections.remove(index)
                check(!(10 in touchDirections && 11 in touchDirections) && !(12 in touchDirections && 13 in touchDirections)) {
                    "One thumb briefly held opposite directions during reversal: $events"
                }
            }
            check(events == listOf("button:13:true", "button:13:false", "button:12:true", "button:12:false",
                "button:11:true", "button:11:false", "button:10:true", "button:10:false"))
            check(touchDirections.isEmpty())
            events.clear()
            physical(KeyEvent.KEYCODE_DPAD_RIGHT, true)
            direction(MotionEvent.ACTION_DOWN, 0.1f, 0.5f)
            check(events == listOf("button:13:true", "button:12:true")) {
                "A touch reversal policy must not suppress an independent physical direction"
            }
            direction(MotionEvent.ACTION_CANCEL, 0.1f, 0.5f)
            check(events.last() == "button:12:false")
            physical(KeyEvent.KEYCODE_DPAD_RIGHT, false)
            check(events.last() == "button:13:false")
            events.clear()
            physical(KeyEvent.KEYCODE_DPAD_UP, true)
            direction(MotionEvent.ACTION_DOWN, 0.9f, 0.1f)
            direction(MotionEvent.ACTION_CANCEL, 0.9f, 0.1f)
            check(events == listOf("button:10:true", "button:13:true", "button:13:false")) {
                "D-pad cancellation released a physical direction: $events"
            }
            physical(KeyEvent.KEYCODE_DPAD_UP, false)
            check(events.last() == "button:10:false")
            events.clear()
            direction(MotionEvent.ACTION_DOWN, 0.1f, 0.1f)
            val directionPointers = listOf(Triple(3, dpad.width * 0.1f, dpad.height * 0.1f),
                Triple(7, dpad.width * 0.9f, dpad.height * 0.9f))
            touch(dpad, MotionEvent.ACTION_POINTER_DOWN or (1 shl MotionEvent.ACTION_POINTER_INDEX_SHIFT), directionPointers)
            touch(dpad, MotionEvent.ACTION_POINTER_UP, directionPointers)
            one(dpad, MotionEvent.ACTION_MOVE, 7); one(dpad, MotionEvent.ACTION_UP, 7)
            check(events == listOf("button:10:true", "button:12:true", "button:10:false", "button:12:false")) {
                "A second finger inherited the direction pad: $events"
            }
        }
    } finally {
        check(instrumentation.targetContext.deleteSharedPreferences(store)) { "Controller fixture preferences were not removed" }
    }
}
