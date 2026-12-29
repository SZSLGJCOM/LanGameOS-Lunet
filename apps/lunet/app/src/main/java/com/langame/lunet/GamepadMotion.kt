package com.langame.lunet

import android.view.InputDevice
import android.view.KeyEvent
import android.view.MotionEvent
import kotlin.math.abs

internal enum class RightStickAxes(val x: Int, val y: Int) {
    Z_RZ(MotionEvent.AXIS_Z, MotionEvent.AXIS_RZ),
    RX_RY(MotionEvent.AXIS_RX, MotionEvent.AXIS_RY),
}

internal inline fun rightStickAxes(hasAxis: (Int) -> Boolean): RightStickAxes? = when {
    hasAxis(MotionEvent.AXIS_Z) && hasAxis(MotionEvent.AXIS_RZ) -> RightStickAxes.Z_RZ
    hasAxis(MotionEvent.AXIS_RX) && hasAxis(MotionEvent.AXIS_RY) -> RightStickAxes.RX_RY
    else -> null
}

internal fun stickAxis(value: Float, flat: Float): Float =
    if (abs(value) <= flat) 0f else value.coerceIn(-1f, 1f)

private fun MotionEvent.sample(axis: Int, history: Int): Float =
    if (history < 0) getAxisValue(axis) else getHistoricalAxisValue(axis, history)

private fun MotionEvent.axis(pad: InputDevice?, id: Int, defaultFlat: Float, history: Int): Float =
    stickAxis(sample(id, history), pad?.getMotionRange(id, source)?.flat ?: defaultFlat)

/** Leave Y positive down until the Linux or streaming input boundary. */
internal inline fun MotionEvent.readGamepadMotion(
    defaultFlat: Float,
    consume: (lx: Float, ly: Float, rx: Float, ry: Float, hatX: Float, hatY: Float, lt: Float, rt: Float) -> Unit,
) {
    val pad = device
    val right = rightStickAxes { pad?.getMotionRange(it, source) != null } ?: RightStickAxes.Z_RZ
    // Android can batch an entire D-pad tap or trigger pull into one MOVE.
    val past = historySize
    for (index in 0..past) {
        val history = if (index < past) index else -1
        consume(
            axis(pad, MotionEvent.AXIS_X, defaultFlat, history), axis(pad, MotionEvent.AXIS_Y, defaultFlat, history),
            axis(pad, right.x, defaultFlat, history), axis(pad, right.y, defaultFlat, history),
            sample(MotionEvent.AXIS_HAT_X, history), sample(MotionEvent.AXIS_HAT_Y, history),
            maxOf(0f, axis(pad, MotionEvent.AXIS_LTRIGGER, defaultFlat, history), axis(pad, MotionEvent.AXIS_BRAKE, defaultFlat, history)),
            maxOf(0f, axis(pad, MotionEvent.AXIS_RTRIGGER, defaultFlat, history), axis(pad, MotionEvent.AXIS_GAS, defaultFlat, history)),
        )
    }
}

internal fun KeyEvent.hasTriggerAxis(): Boolean {
    val left = keyCode == KeyEvent.KEYCODE_BUTTON_L2
    if (!left && keyCode != KeyEvent.KEYCODE_BUTTON_R2) return false
    val pad = device ?: return false
    fun reports(axis: Int) = pad.getMotionRange(axis, InputDevice.SOURCE_JOYSTICK) != null
    return if (left) reports(MotionEvent.AXIS_LTRIGGER) || reports(MotionEvent.AXIS_BRAKE)
    else reports(MotionEvent.AXIS_RTRIGGER) || reports(MotionEvent.AXIS_GAS)
}

/** A controller can report the same trigger as a key before or after the axis moves. */
internal class GamepadTrigger {
    private var analog = false
    var value = 0f
        private set

    fun key(down: Boolean, hasAxis: Boolean) {
        if (analog) return
        analog = hasAxis
        value = if (down && !analog) 1f else 0f
    }

    fun motion(pressure: Float) {
        if (pressure > 0f) analog = true
        if (analog) value = pressure.coerceIn(0f, 1f)
    }
}

internal fun FloatArray.stickMagnitudeSquared(i: Int): Float =
    this[i] * this[i] + this[i + 1] * this[i + 1]

/** Compare complete stick pairs so two controllers cannot produce a phantom diagonal. */
internal fun FloatArray.mergeSticks(axes: FloatArray) {
    for (i in 0..2 step 2) {
        if (axes.stickMagnitudeSquared(i) > stickMagnitudeSquared(i)) {
            this[i] = axes[i]
            this[i + 1] = axes[i + 1]
        }
    }
}
