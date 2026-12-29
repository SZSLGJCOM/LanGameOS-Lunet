package com.langame.lunet

import android.content.Context
import android.view.InputDevice
import android.view.KeyEvent
import android.view.MotionEvent
import android.view.View
import android.widget.FrameLayout
import kotlin.math.roundToInt

internal interface GamepadActions {
    fun button(index: Int, pressed: Boolean)
    fun axis(index: Int, value: Int)
    fun releaseAll()
}

/** Touch, physical keys and physical hats retain independent ownership until their own release. */
internal class GamepadControls(context: Context, private val actions: GamepadActions) : FrameLayout(context) {
    private class PhysicalPad {
        var buttons = 0
        var hat = 0
        val sticks = FloatArray(4)
        val lt = GamepadTrigger()
        val rt = GamepadTrigger()
    }

    private val devices = mutableMapOf<Int, PhysicalPad>()
    private val held = IntArray(14)
    private val touchAxes = IntArray(6)
    private val physicalAxes = IntArray(6)
    private val sticks = FloatArray(4)
    private val sent = IntArray(4)
    private val gyroAxes = IntArray(2)
    private var ltActive = false
    var onLeftTriggerChanged: ((Boolean) -> Unit)? = null
    private val preferences = ControllerPreferences(context)
    private var configuration = preferences.read()
    private val controls = mutableListOf<ControllerButton>()
    private val protocolButtons = mutableMapOf<Int, ControllerButton>()
    private val directionPad = ControllerDirectionPad(context, { index, pressed -> button(index, pressed, 8) }, ::haptic)
    private val leftStick = ControllerStick(context, "L", { x, y -> stick(0, touchAxes, x, y) }, ::haptic)
    private val rightStick = ControllerStick(context, "R", { x, y -> stick(2, touchAxes, x, y) }, ::haptic)
    private val leftTrigger = trigger("LT", 4)
    private val rightTrigger = trigger("RT", 5)

    init {
        contentDescription = uiText(R.string.controls_virtual_gamepad)
        isMotionEventSplittingEnabled = true
        clipChildren = false
        addView(leftStick); addView(rightStick); addView(directionPad)
        listOf("A", "B", "X", "Y", "LB", "RB", "Select", "Start", "L3", "R3", "↑", "↓", "←", "→")
            .forEachIndexed { index, label ->
                val description = when (index) {
                    10 -> uiText(R.string.controls_gamepad_up); 11 -> uiText(R.string.controls_gamepad_down)
                    12 -> uiText(R.string.controls_gamepad_left); 13 -> uiText(R.string.controls_gamepad_right)
                    else -> uiText(R.string.controls_gamepad_button, label)
                }
                val control = ControllerButton(context, label, description, { button(index, it, 1) }, ::haptic)
                controls.add(control); protocolButtons[index] = control
                if (index >= 10) directionPad.addDirection(index, control) else addView(control)
            }
        applyAppearance()
    }

    private fun trigger(label: String, index: Int): ControllerButton =
        ControllerButton(context, label, uiText(R.string.controls_gamepad_button, label), { trigger(index, if (it) 32767 else 0) }, ::haptic)
            .also { controls.add(it); addView(it) }

    private fun haptic(view: View) {
        if (configuration.haptics) view.performHapticFeedback(android.view.HapticFeedbackConstants.VIRTUAL_KEY)
    }

    private fun button(index: Int, pressed: Boolean, source: Int) {
        val before = held[index]
        held[index] = if (pressed) before or source else before and source.inv()
        if ((before != 0) != (held[index] != 0)) actions.button(index, held[index] != 0)
    }

    private fun trigger(index: Int, value: Int, owner: IntArray = touchAxes) {
        val before = maxOf(physicalAxes[index], touchAxes[index])
        owner[index] = value
        val after = maxOf(physicalAxes[index], touchAxes[index])
        if (before != after) actions.axis(index, after)
        if (index == 4) {
            val active = after > 8192
            if (ltActive != active) {
                ltActive = active
                onLeftTriggerChanged?.invoke(active)
            }
        }
    }

    private fun IntArray.magnitudeSquared(i: Int) = this[i] * this[i] + this[i + 1] * this[i + 1]

    private fun stick(i: Int, owner: IntArray, x: Int, y: Int) {
        if (owner[i] == x && owner[i + 1] == y) return
        owner[i] = x
        owner[i + 1] = y
        publishStick(i)
    }

    // Select a complete pair, then add gyro aim. A resting thumb cannot steer the other axis.
    private fun publishStick(i: Int) {
        val base = if (touchAxes.magnitudeSquared(i) >= physicalAxes.magnitudeSquared(i)) touchAxes else physicalAxes
        val x = if (i == 0) base[i] else (base[i] + gyroAxes[0]).coerceIn(-32767, 32767)
        val y = if (i == 0) base[i + 1] else (base[i + 1] + gyroAxes[1]).coerceIn(-32767, 32767)
        // The stream sends individual axes. Clear the old vertical direction before a horizontal turn.
        if (y == 0 && sent[i + 1] != 0) actions.axis(i + 1, 0)
        if (x != sent[i]) actions.axis(i, x)
        if (y != 0 && y != sent[i + 1]) actions.axis(i + 1, y)
        sent[i] = x
        sent[i + 1] = y
    }

    fun setGyroStick(rx: Int, ry: Int) {
        gyroAxes[0] = rx.coerceIn(-32767, 32767)
        gyroAxes[1] = ry.coerceIn(-32767, 32767)
        publishStick(2)
    }

    fun reloadPreferences() = applyConfiguration(preferences.read())

    fun applyConfiguration(next: ControllerConfiguration) {
        if (configuration == next) return
        // Moving a held hit target must not leave the old touch pressed or release a physical hold.
        releaseTouch()
        configuration = next
        applyAppearance(); requestLayout()
    }

    private fun applyAppearance() {
        val opacity = configuration.opacityPercent / 100f
        controls.forEach { it.alpha = if (it.parent === directionPad) 1f else opacity }
        directionPad.alpha = opacity
        leftStick.alpha = opacity
        rightStick.alpha = opacity
    }

    private fun releaseTouch() {
        directionPad.resetTouch()
        controls.forEach { it.resetTouch() }
        leftStick.resetTouch(); rightStick.resetTouch()
        for (index in held.indices) button(index, false, 1)
        trigger(4, 0)
        trigger(5, 0)
    }

    fun cancel() {
        devices.clear()
        held.fill(0); touchAxes.fill(0); physicalAxes.fill(0); gyroAxes.fill(0); sent.fill(0)
        if (ltActive) {
            ltActive = false
            onLeftTriggerChanged?.invoke(false)
        }
        releaseTouch()
        actions.releaseAll()
    }

    override fun onDetachedFromWindow() { cancel(); super.onDetachedFromWindow() }

    fun dispatch(event: KeyEvent): Boolean {
        if (!event.isFromSource(InputDevice.SOURCE_GAMEPAD) && !event.isFromSource(InputDevice.SOURCE_JOYSTICK) &&
            !event.isFromSource(InputDevice.SOURCE_DPAD)) return false
        if (event.action != KeyEvent.ACTION_DOWN && event.action != KeyEvent.ACTION_UP) return false
        if (event.keyCode == KeyEvent.KEYCODE_BUTTON_L2 || event.keyCode == KeyEvent.KEYCODE_BUTTON_R2) {
            val device = devices.getOrPut(event.deviceId) { PhysicalPad() }
            val trigger = if (event.keyCode == KeyEvent.KEYCODE_BUTTON_L2) device.lt else device.rt
            trigger.key(event.action == KeyEvent.ACTION_DOWN, event.hasTriggerAxis())
            mergePhysical()
            return true
        }
        val index = when (event.keyCode) {
            KeyEvent.KEYCODE_BUTTON_A -> 0; KeyEvent.KEYCODE_BUTTON_B -> 1
            KeyEvent.KEYCODE_BUTTON_X -> 2; KeyEvent.KEYCODE_BUTTON_Y -> 3
            KeyEvent.KEYCODE_BUTTON_L1 -> 4; KeyEvent.KEYCODE_BUTTON_R1 -> 5
            KeyEvent.KEYCODE_BUTTON_SELECT -> 6; KeyEvent.KEYCODE_BUTTON_START -> 7
            KeyEvent.KEYCODE_BUTTON_THUMBL -> 8; KeyEvent.KEYCODE_BUTTON_THUMBR -> 9
            KeyEvent.KEYCODE_DPAD_UP -> 10; KeyEvent.KEYCODE_DPAD_DOWN -> 11
            KeyEvent.KEYCODE_DPAD_LEFT -> 12; KeyEvent.KEYCODE_DPAD_RIGHT -> 13
            else -> return false
        }
        val device = devices.getOrPut(event.deviceId) { PhysicalPad() }
        val bit = 1 shl index
        device.buttons = if (event.action == KeyEvent.ACTION_DOWN) device.buttons or bit else device.buttons and bit.inv()
        mergePhysical()
        return true
    }

    fun motion(event: MotionEvent): Boolean {
        if (!event.isFromSource(InputDevice.SOURCE_JOYSTICK) || event.actionMasked != MotionEvent.ACTION_MOVE) return false
        val device = devices.getOrPut(event.deviceId) { PhysicalPad() }
        event.readGamepadMotion(defaultFlat = .1f) { lx, ly, rx, ry, hatX, hatY, lt, rt ->
            device.sticks[0] = lx
            device.sticks[1] = -ly
            device.sticks[2] = rx
            device.sticks[3] = -ry
            device.lt.motion(lt)
            device.rt.motion(rt)
            device.hat = (if (hatY < -.5f) 1 shl 10 else if (hatY > .5f) 1 shl 11 else 0) or
                (if (hatX < -.5f) 1 shl 12 else if (hatX > .5f) 1 shl 13 else 0)
            mergePhysical()
        }
        return true
    }

    fun releaseDevice(deviceId: Int) {
        if (devices.remove(deviceId) != null) mergePhysical()
    }

    /** Several Android devices share one remote seat. An unplug must leave all other owners intact. */
    private fun mergePhysical() {
        sticks.fill(0f)
        var buttons = 0
        var lt = 0f
        var rt = 0f
        for (device in devices.values) {
            buttons = buttons or device.buttons or device.hat
            sticks.mergeSticks(device.sticks)
            lt = maxOf(lt, device.lt.value)
            rt = maxOf(rt, device.rt.value)
        }
        for (i in held.indices) if (buttons and (1 shl i) == 0) button(i, false, 2)
        for (i in held.indices) if (buttons and (1 shl i) != 0) button(i, true, 2)
        for (i in 0..2 step 2) {
            stick(i, physicalAxes, (sticks[i] * 32767).roundToInt(), (sticks[i + 1] * 32767).roundToInt())
        }
        trigger(4, (lt * 32767).roundToInt(), physicalAxes)
        trigger(5, (rt * 32767).roundToInt(), physicalAxes)
    }

    override fun onMeasure(widthMeasureSpec: Int, heightMeasureSpec: Int) {
        val width = MeasureSpec.getSize(widthMeasureSpec)
        val height = MeasureSpec.getSize(heightMeasureSpec)
        setMeasuredDimension(width, height)
        val usableWidth = width - paddingLeft - paddingRight
        val usableHeight = height - paddingTop - paddingBottom
        // Safe area and toolbar clearance cap enlargement; hit targets never shrink below 48 dp.
        val scale = minOf(configuration.sizePercent / 100f,
            usableWidth / dp(528).toFloat(), (usableHeight - dp(52)) / dp(256).toFloat()).coerceAtLeast(1f)
        val key = (dp(48) * scale).roundToInt()
        for (control in controls) {
            val wide = control === leftTrigger || control === rightTrigger ||
                control === protocolButtons[4] || control === protocolButtons[5]
            control.measure(MeasureSpec.makeMeasureSpec(if (wide) (key * 64 / 48f).roundToInt() else key, MeasureSpec.EXACTLY),
                MeasureSpec.makeMeasureSpec(key, MeasureSpec.EXACTLY))
        }
        for (stick in listOf(leftStick, rightStick)) {
            val size = (key * 104 / 48f).roundToInt()
            stick.measure(MeasureSpec.makeMeasureSpec(size, MeasureSpec.EXACTLY), MeasureSpec.makeMeasureSpec(size, MeasureSpec.EXACTLY))
        }
        directionPad.measure(MeasureSpec.makeMeasureSpec(key * 3, MeasureSpec.EXACTLY),
            MeasureSpec.makeMeasureSpec(key * 3, MeasureSpec.EXACTLY))
    }

    override fun onLayout(changed: Boolean, left: Int, top: Int, right: Int, bottom: Int) {
        if (changed) releaseTouch()
        val w = width - paddingLeft - paddingRight
        val h = height - paddingTop - paddingBottom
        val keySize = requireNotNull(protocolButtons[0]).measuredWidth
        fun unit(value: Int) = (keySize * value / 48f).roundToInt()
        fun place(view: View, x: Int, y: Int) = view.layout(paddingLeft + x, paddingTop + y,
            paddingLeft + x + view.measuredWidth, paddingTop + y + view.measuredHeight)
        fun key(index: Int, x: Int, y: Int) = place(requireNotNull(protocolButtons[index]), x, y)
        key(4, 0, h - unit(256)); place(leftTrigger, unit(72), h - unit(256))
        key(5, w - unit(64), h - unit(256)); place(rightTrigger, w - unit(136), h - unit(256))
        key(6, w / 2 - unit(52), h - unit(256)); key(7, w / 2 + unit(4), h - unit(256))
        val directionFirst = configuration.layout == ControllerLayout.DIRECTION
        place(leftStick, if (directionFirst) unit(156) else 0, h - unit(if (directionFirst) 104 else 196))
        val dpadX = if (directionFirst) 0 else unit(116)
        val dpadY = h - unit(if (directionFirst) 196 else 144)
        place(directionPad, dpadX, dpadY)
        key(8, unit(28), h - unit(48))
        val faceX = w - unit(144); val faceY = h - unit(196)
        key(3, faceX + unit(48), faceY); key(0, faceX + unit(48), faceY + unit(96))
        key(2, faceX, faceY + unit(48)); key(1, faceX + unit(96), faceY + unit(48))
        place(rightStick, w - unit(260), h - unit(104)); key(9, w - unit(96), h - unit(48))
    }
}
