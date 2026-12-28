package com.langame.lunet

import android.content.Context
import android.content.ContextWrapper
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Color
import android.os.SystemClock
import android.view.InputDevice
import android.view.MotionEvent
import org.json.JSONArray

/** Run on the instrumentation main thread. Exercises Android's real pointer coordinates and Canvas. */
internal fun checkVirtualPadTouches(context: Context) {
    val view = VirtualPadView(context)
    view.layout(0, 0, 1000, 500)
    view.setProfile(JSONArray("""
        [
          {"kind":"button","id":"A","keyCode":96,"x":0.8,"y":0.6,"size":0.16},
          {"kind":"stick","id":"LSTICK","axisX":0,"axisY":1,"x":0.1,"y":0.7,"size":0.30}
        ]
    """.trimIndent()), .8, true)
    val buttons = mutableListOf<Pair<Int, Boolean>>()
    view.onButton = { key, down -> buttons.add(key to down); true }
    val sticks = mutableListOf<Float>()
    view.onStick = { _, x, _, _ -> sticks.add(x) }
    data class Pointer(val action: Int, val index: Int, val ids: List<Int>, val raw: Float, val local: Float, val start: Long)
    val mouse = mutableListOf<Pointer>()
    view.onPointer = { e ->
        mouse.add(Pointer(e.actionMasked, e.actionIndex, List(e.pointerCount) { e.getPointerId(it) }, e.rawX, e.x, e.downTime))
    }
    val now = SystemClock.uptimeMillis()
    fun event(ms: Long, action: Int, index: Int, vararg points: Triple<Int, Float, Float>) {
        val properties = points.map { (id, _, _) -> MotionEvent.PointerProperties().apply {
            this.id = id
            toolType = MotionEvent.TOOL_TYPE_FINGER
        } }.toTypedArray()
        val coords = points.map { (_, x, y) -> MotionEvent.PointerCoords().apply {
            this.x = x
            this.y = y
            pressure = 1f
            size = 1f
        } }.toTypedArray()
        val e = MotionEvent.obtain(now, now + ms, action or (index shl MotionEvent.ACTION_POINTER_INDEX_SHIFT),
            points.size, properties, coords, 0, 0, 1f, 1f, 0, 0, InputDevice.SOURCE_TOUCHSCREEN, 0)
        try {
            e.offsetLocation(-8f, -14f)
            check(view.touch(e)) { "Virtual pad lost touch event $action" }
        } finally {
            e.recycle()
        }
    }

    val a = Triple(3, 800f, 300f)
    val drag = Triple(7, 530f, 310f)
    val moved = Triple(7, 640f, 311f)
    val second = Triple(11, 420f, 360f)
    val stick = Triple(18, 162f, 350f)
    event(0, MotionEvent.ACTION_DOWN, 0, stick)
    event(400, MotionEvent.ACTION_POINTER_DOWN, 1, stick, drag)
    event(405, MotionEvent.ACTION_POINTER_DOWN, 2, stick, drag, a)
    event(410, MotionEvent.ACTION_MOVE, 0, stick, moved, a)
    event(412, MotionEvent.ACTION_POINTER_DOWN, 3, stick, moved, a, second)
    event(415, MotionEvent.ACTION_POINTER_UP, 1, stick, moved, a, second)
    event(418, MotionEvent.ACTION_POINTER_UP, 0, stick, a, second)
    event(420, MotionEvent.ACTION_POINTER_UP, 0, a, second)
    event(425, MotionEvent.ACTION_UP, 0, second)
    check(mouse == listOf(
        Pointer(MotionEvent.ACTION_DOWN, 0, listOf(7), 530f, 522f, now + 400),
        Pointer(MotionEvent.ACTION_MOVE, 0, listOf(7), 640f, 632f, now + 400),
        Pointer(MotionEvent.ACTION_POINTER_DOWN, 1, listOf(7, 11), 640f, 632f, now + 400),
        Pointer(MotionEvent.ACTION_POINTER_UP, 0, listOf(7, 11), 640f, 632f, now + 400),
        Pointer(MotionEvent.ACTION_UP, 0, listOf(11), 420f, 412f, now + 400),
    )) { "Mixed pointer split did not preserve mouse gesture: $mouse" }
    check(buttons == listOf(96 to true, 96 to false))
    check(sticks.first() > .9f && sticks.last() == 0f && !view.touching)

    mouse.clear()
    buttons.clear()
    event(0, MotionEvent.ACTION_DOWN, 0, drag)
    event(10, MotionEvent.ACTION_POINTER_DOWN, 1, drag, a)
    event(14, MotionEvent.ACTION_POINTER_DOWN, 2, drag, a, a.copy(first = 12))
    event(18, MotionEvent.ACTION_POINTER_UP, 1, drag, a, a.copy(first = 12))
    check(buttons == listOf(96 to true) && mouse.size == 1)
    view.releaseAll()
    view.releaseAll()
    event(21, MotionEvent.ACTION_POINTER_UP, 1, drag, a.copy(first = 12))
    event(23, MotionEvent.ACTION_UP, 0, drag)
    check(mouse.map { it.action } == listOf(MotionEvent.ACTION_DOWN, MotionEvent.ACTION_CANCEL))
    check(buttons == listOf(96 to true, 96 to false) && !view.touching)

    mouse.clear()
    buttons.clear()
    event(0, MotionEvent.ACTION_DOWN, 0, a)
    event(10, MotionEvent.ACTION_POINTER_DOWN, 1, a, drag)
    event(20, MotionEvent.ACTION_CANCEL, 0, a)
    check(mouse.map { it.action } == listOf(MotionEvent.ACTION_DOWN, MotionEvent.ACTION_CANCEL))
    check(buttons == listOf(96 to true, 96 to false) && !view.touching)

    val image = Bitmap.createBitmap(view.width, view.height, Bitmap.Config.ARGB_8888)
    try {
        val canvas = Canvas(image)
        val samples = PadSkin.entries.map { skin ->
            view.skin = skin
            image.eraseColor(Color.TRANSPARENT)
            view.draw(canvas)
            image.getPixel(775, 300)
        }
        check(samples.all { Color.alpha(it) > 0 } && samples.toSet().size == PadSkin.entries.size) {
            "Skin paint should change the face-button fill: $samples"
        }
    } finally {
        image.recycle()
    }

    view.setProfile(JSONArray("""
        [
          {"kind":"button","id":"A","keyCode":96,"x":0.8,"y":0.6,"size":0.16},
          {"kind":"button","id":"B","keyCode":97,"x":0.92,"y":0.6,"size":0.16},
          {"kind":"stick","id":"LSTICK","axisX":0,"axisY":1,"x":0.1,"y":0.7,"size":0.30}
        ]
    """.trimIndent()), .8, true)
    mouse.clear()
    buttons.clear()
    val between = a.copy(second = 860f)
    event(0, MotionEvent.ACTION_DOWN, 0, stick)
    event(20, MotionEvent.ACTION_POINTER_DOWN, 1, stick, between)
    check(buttons == listOf(96 to true, 97 to true))
    event(35, MotionEvent.ACTION_POINTER_UP, 1, stick, between)
    check(sticks.last() > .9f && buttons.takeLast(2) == listOf(96 to false, 97 to false))
    event(40, MotionEvent.ACTION_UP, 0, stick)
    check(mouse.isEmpty() && !view.touching)

    buttons.clear()
    event(0, MotionEvent.ACTION_DOWN, 0, a)
    event(10, MotionEvent.ACTION_MOVE, 0, a.copy(second = 920f))
    check(buttons == listOf(96 to true, 97 to true))
    view.chord = ActionChord(false, setOf(96, 97))
    check(!view.touching && buttons.takeLast(2) == listOf(96 to false, 97 to false))
    event(25, MotionEvent.ACTION_UP, 0, a)
    val extra = view.displayedControls.single { it.keyCode == ACTION_CHORD_CODE }
    check(extra.label == "A+B" && view.profileControls.none { it.id == extra.id })
    val combo = Triple(14, extra.x * view.width, extra.y * view.height)
    buttons.clear()
    event(0, MotionEvent.ACTION_DOWN, 0, a)
    event(5, MotionEvent.ACTION_MOVE, 0, a.copy(second = 920f))
    check(buttons == listOf(96 to true))
    event(10, MotionEvent.ACTION_POINTER_DOWN, 1, a, combo)
    event(20, MotionEvent.ACTION_POINTER_UP, 1, a, combo)
    check(buttons == listOf(96 to true, 97 to true, 97 to false))
    event(25, MotionEvent.ACTION_CANCEL, 0, a)
    check(!view.touching && buttons.last() == 96 to false && mouse.isEmpty())

    // Drag the local-only key, including the same save/clear sequence as a successful Rust write-back.
    buttons.clear()
    view.editing = true
    event(0, MotionEvent.ACTION_DOWN, 0, combo)
    val shifted = combo.copy(second = 570f, third = 310f)
    event(10, MotionEvent.ACTION_MOVE, 0, shifted)
    event(20, MotionEvent.ACTION_UP, 0, shifted)
    view.editing = false
    check(buttons.isEmpty() && view.placements().keys == setOf(extra.id) && view.writeBackPlacements().isEmpty())
    val temp = "instrumentation.pad-chord." + java.util.UUID.randomUUID()
    val isolated = object : ContextWrapper(context) {
        override fun getSharedPreferences(name: String, mode: Int) = super.getSharedPreferences(temp, mode)
    }
    try {
        val store = ScreenPadStore(isolated)
        val moved = view.placements() + ("A" to PadPlacement(.78f, .6f, .16f))
        view.setLocalLayout(moved, null)
        check(view.writeBackPlacements().keys == view.profileControls.map { it.id }.toSet())
        store.save("game:1", moved, null)
        store.clear("game:1", keepChord = true)
        val saved = ScreenPadStore(isolated).placements("game:1")
        check(saved.keys == setOf(extra.id) && store.placements("game:2").isEmpty())
        view.setLocalLayout(saved, null)
        event(0, MotionEvent.ACTION_DOWN, 0, shifted)
        check(buttons == listOf(96 to true, 97 to true))
        view.visibility = android.view.View.GONE
        check(buttons.takeLast(2) == listOf(96 to false, 97 to false) && !view.touching)
        store.clear("game:1")
        check(store.placements("game:1").isEmpty())
    } finally {
        context.deleteSharedPreferences(temp)
    }
}
