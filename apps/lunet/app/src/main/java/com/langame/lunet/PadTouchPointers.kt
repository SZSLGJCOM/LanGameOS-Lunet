package com.langame.lunet

import android.os.Build
import android.os.SystemClock
import android.view.MotionEvent

internal val MotionEvent.pointerCancelled: Boolean
    get() = Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU && flags and MotionEvent.FLAG_CANCELED != 0

/**
 * Project the fingers that began off the pad into their own gesture. Android's indexed
 * POINTER_DOWN / UP refer to the original event and its first finger may be a held stick.
 * The mouse needs its own action indices, down time and *raw* screen coordinates.
 */
internal class PadTouchPointers {
    private val ids = mutableSetOf<Int>()
    private var downTime = 0L
    private var properties = emptyArray<MotionEvent.PointerProperties>()
    private var coords = emptyArray<MotionEvent.PointerCoords>()
    val active: Boolean get() = ids.isNotEmpty()

    fun add(id: Int, time: Long) {
        if (ids.isEmpty()) downTime = time
        ids.add(id)
    }

    fun dispatch(event: MotionEvent, send: (MotionEvent) -> Boolean) {
        if (!active) return
        val action = event.actionMasked
        val changed = event.getPointerId(event.actionIndex)
        if (action != MotionEvent.ACTION_MOVE && action != MotionEvent.ACTION_CANCEL && changed !in ids) return
        // Android may synthesize CANCEL with arbitrary pointer coordinates or ids. Always notify
        // the mouse owner, even when no id in this event still matches the active subset.
        if (action == MotionEvent.ACTION_CANCEL || (action == MotionEvent.ACTION_UP && event.pointerCancelled)) {
            cancel(send)
            return
        }
        if (ids.size == event.pointerCount && downTime == event.downTime) {
            send(event)
        } else {
            dispatchSubset(event, send)
        }
        if (action == MotionEvent.ACTION_UP || action == MotionEvent.ACTION_POINTER_UP) ids.remove(changed)
    }

    private fun dispatchSubset(event: MotionEvent, send: (MotionEvent) -> Boolean) {
        if (properties.size < ids.size) {
            properties = Array(ids.size) { MotionEvent.PointerProperties() }
            coords = Array(ids.size) { MotionEvent.PointerCoords() }
        }
        var count = 0
        var index = 0
        for (i in 0 until event.pointerCount) {
            if (event.getPointerId(i) !in ids) continue
            if (i == event.actionIndex) index = count
            event.getPointerProperties(i, properties[count])
            event.getPointerCoords(i, coords[count])
            coords[count].x = event.getRawX(i)
            coords[count].y = event.getRawY(i)
            count++
        }
        if (count == 0) return
        val action = when (event.actionMasked) {
            MotionEvent.ACTION_POINTER_DOWN -> if (count == 1) MotionEvent.ACTION_DOWN
                else MotionEvent.ACTION_POINTER_DOWN or (index shl MotionEvent.ACTION_POINTER_INDEX_SHIFT)
            MotionEvent.ACTION_POINTER_UP -> if (count > 1)
                MotionEvent.ACTION_POINTER_UP or (index shl MotionEvent.ACTION_POINTER_INDEX_SHIFT)
                else if (event.pointerCancelled) MotionEvent.ACTION_CANCEL else MotionEvent.ACTION_UP
            else -> event.actionMasked
        }
        val subset = MotionEvent.obtain(
            downTime, event.eventTime, action, count, properties, coords,
            event.metaState, event.buttonState, event.xPrecision, event.yPrecision,
            event.deviceId, event.edgeFlags, event.source, event.flags,
        )
        try {
            subset.offsetLocation(event.x - event.rawX, event.y - event.rawY)
            send(subset)
        } finally {
            subset.recycle()
        }
    }

    /** Focus loss, hiding the pad, or transitioning into the layout editor. */
    fun cancel(send: ((MotionEvent) -> Boolean)?) {
        if (!active) return
        ids.clear()
        if (send == null) return
        val event = MotionEvent.obtain(downTime, SystemClock.uptimeMillis(), MotionEvent.ACTION_CANCEL, 0f, 0f, 0)
        try {
            send(event)
        } finally {
            event.recycle()
        }
    }
}
