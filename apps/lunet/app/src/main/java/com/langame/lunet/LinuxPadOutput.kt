package com.langame.lunet

import android.view.KeyEvent
import android.view.MotionEvent

/** Each source owns a hold until its own up. Only the first down and last up cross JNI. */
internal class InputHolds<T>(private val emit: (T, Boolean) -> Boolean) {
    private val held = mutableMapOf<T, MutableSet<Int>>()

    operator fun contains(target: T) = target in held

    fun set(target: T, owner: Int, down: Boolean): Boolean {
        val owners = held[target]
        if (down) {
            if (owners == null) {
                if (!emit(target, true)) return false
                held[target] = mutableSetOf(owner)
            } else owners.add(owner)
        } else if (owners != null && owners.remove(owner) && owners.isEmpty()) {
            held.remove(target)
            return emit(target, false)
        }
        return true
    }

    fun releaseOwner(owner: Int) {
        for (target in held.keys.toList()) set(target, owner, false)
    }

    fun release() {
        held.keys.forEach { emit(it, false) }
        held.clear()
    }
}

/** One Linux guest seat. Only a title's built-in mouse fallback also routes hardware input. */
internal class LinuxPadOutput(
    private val sendButton: (Int, Boolean) -> Boolean,
    private val sendStick: (Int, Float, Int, Float) -> Unit,
    private val sendTrigger: (Int, Float) -> Unit,
    sendMapping: (PadBinding, Boolean) -> Boolean,
    private val mouseVelocity: (Float, Float) -> Unit,
    private val onLeftTrigger: (Boolean) -> Unit,
) {
    var profile = PadProfile()
        private set
    private var physicalMouse = false
    private val mappings = InputHolds(sendMapping)
    private val triggers = floatArrayOf(0f, 0f)
    private val triggerTargets = intArrayOf(LT, RT)
    private val triggerButtons = IntArray(2)
    private var mappedLt = false
    private var digitalLt = false
    private var digitalRt = false
    private val pad = InputHolds<Int> { code, down ->
        val accepted = sendButton(code, down)
        if ((accepted || !down) && (code == LT || code == RT)) {
            val index = if (code == LT) 0 else 1
            if (code == LT) digitalLt = down else digitalRt = down
            if (!down && triggers[index] > 0f) sendTrigger(triggerAxis(index), triggers[index])
            updateLt()
        }
        accepted
    }
    private val touch = FloatArray(4)
    private class Device {
        val keys = mutableMapOf<Int, Int>()
        val axes = FloatArray(4)
        val lt = GamepadTrigger()
        val rt = GamepadTrigger()
        var hat = 0
    }

    private val devices = mutableMapOf<Int, Device>()
    private val hardware = FloatArray(4)
    private val last = FloatArray(4)
    private var gyroX = 0f
    private var gyroY = 0f
    private var hat = 0
    private val hatTargets = IntArray(4)
    private var wasd = 0

    fun configure(next: PadProfile, usePhysicalMouse: Boolean = false) {
        release()
        profile = next
        physicalMouse = usePhysicalMouse
    }

    fun button(code: Int, down: Boolean): Boolean {
        val binding = profile.bindings[code] ?: return pad.set(code, TOUCH, down)
        val sent = mappings.set(binding, code, down)
        if (code == LT && (sent || !down)) {
            mappedLt = down
            updateLt()
        }
        return sent
    }

    fun physicalKey(original: Int, code: Int, down: Boolean, deviceId: Int = 0, hasTriggerAxis: Boolean = false): Boolean {
        val device = if (down) devices.getOrPut(deviceId, ::Device) else devices[deviceId] ?: return false
        // Preserve the accepted destination until up, including duplicate downs.
        if (down && original in device.keys) return true
        val target = if (down) code else device.keys.remove(original) ?: return false
        if (nativeTrigger(original, target)) {
            val trigger = if (original == LT) device.lt else device.rt
            if (down) triggerTargets[original - LT] = target
            trigger.key(down, hasTriggerAxis)
            mergeTriggers()
        } else if (down) {
            if (!physicalButton(original, target, true)) return false
        } else {
            return devices.values.any { it.keys[original] == target } || physicalButton(original, target, false)
        }
        if (down) device.keys[original] = target
        return true
    }

    private fun nativeTrigger(original: Int, code: Int): Boolean =
        original in LT..RT && code in LT..RT && !(physicalMouse && profile.bindings[code]?.mouse != null)

    private fun physicalButton(original: Int, code: Int, down: Boolean): Boolean {
        val binding = if (physicalMouse) profile.bindings[code] else null
        // Touch owns the positive key code. Releasing either source must leave the other held.
        if (binding?.mouse != null) return mappings.set(binding, -original, down)
        return pad.set(code, original, down)
    }

    fun releaseDevice(deviceId: Int, remap: Map<Int, Int>) {
        val removed = devices.remove(deviceId) ?: return
        for ((original, code) in removed.keys) {
            if (!nativeTrigger(original, code) && devices.values.none { it.keys[original] == code }) {
                physicalButton(original, code, false)
            }
        }
        mergeDevices(remap)
    }

    fun stick(axisX: Int, x: Float, axisY: Int, y: Float) {
        val left = axisX == MotionEvent.AXIS_X && axisY == MotionEvent.AXIS_Y
        when {
            left && profile.leftWasd -> {
                wasd = updateDirections(wasd, padDirections(x, y)) { i, down ->
                    mappings.set(PadBinding.keyboard(WASD[i]), WASD_OWNER, down)
                }
            }
            !left && profile.rightMouse && !physicalMouse -> mouseVelocity(x, y)
            else -> {
                val i = if (left) 0 else 2
                touch[i] = x
                touch[i + 1] = y
                publish(i)
            }
        }
    }

    fun gyro(x: Float, y: Float) {
        gyroX = x
        gyroY = y
        publish(2)
    }

    fun motion(
        deviceId: Int, remap: Map<Int, Int>,
        lx: Float = 0f, ly: Float = 0f, rx: Float = 0f, ry: Float = 0f,
        hatX: Float = 0f, hatY: Float = 0f, lt: Float = 0f, rt: Float = 0f,
    ) {
        val device = devices.getOrPut(deviceId, ::Device)
        device.axes[0] = lx
        device.axes[1] = ly
        device.axes[2] = rx
        device.axes[3] = ry
        triggerTargets[0] = remap[LT] ?: LT
        triggerTargets[1] = remap[RT] ?: RT
        device.lt.motion(lt)
        device.rt.motion(rt)
        device.hat = (if (hatY < -.5f) 1 else if (hatY > .5f) 2 else 0) or
            (if (hatX < -.5f) 4 else if (hatX > .5f) 8 else 0)
        mergeDevices(remap)
    }

    private fun mergeDevices(remap: Map<Int, Int>) {
        hardware.fill(0f)
        var nextHat = 0
        for (device in devices.values) {
            hardware.mergeSticks(device.axes)
            nextHat = nextHat or device.hat
        }
        publish(0)
        publish(2)
        physicalHat(nextHat, remap)
        mergeTriggers()
    }

    private fun mergeTriggers() {
        var lt = 0f
        var rt = 0f
        for (device in devices.values) {
            lt = maxOf(lt, device.lt.value)
            rt = maxOf(rt, device.rt.value)
        }
        // Merge devices before mapping. A trigger swap keeps analog travel, while a
        // button destination shares its hold with any duplicate Android key event.
        var left = 0f
        var right = 0f
        for (i in triggerTargets.indices) {
            val pressure = if (i == 0) lt else rt
            val target = triggerTargets[i]
            val held = triggerButtons[i]
            val owner = TRIGGER_OWNER - i
            if (held != 0 && (held != target || pressure <= .20f)) {
                pad.set(held, owner, false)
                triggerButtons[i] = 0
            }
            when (target) {
                LT -> left = maxOf(left, pressure)
                RT -> right = maxOf(right, pressure)
                else -> if (pressure > .25f && triggerButtons[i] == 0 && pad.set(target, owner, true)) {
                    triggerButtons[i] = target
                }
            }
        }
        physicalTriggers(left, right)
    }

    private fun publish(i: Int) {
        val right = i == 2
        val base = if (touch.stickMagnitudeSquared(i) >= hardware.stickMagnitudeSquared(i)) touch else hardware
        val pointer = right && physicalMouse
        if (pointer) mouseVelocity(base[i], base[i + 1])
        // Keep any independently configured gyro on its own output.
        val x = ((if (pointer) 0f else base[i]) + if (right) gyroX else 0f).coerceIn(-1f, 1f)
        val y = ((if (pointer) 0f else base[i + 1]) + if (right) gyroY else 0f).coerceIn(-1f, 1f)
        if (last[i] == x && last[i + 1] == y) return
        last[i] = x
        last[i + 1] = y
        if (right) sendStick(MotionEvent.AXIS_Z, x, MotionEvent.AXIS_RZ, y)
        else sendStick(MotionEvent.AXIS_X, x, MotionEvent.AXIS_Y, y)
    }

    private fun physicalHat(next: Int, remap: Map<Int, Int>) {
        hat = updateDirections(hat, next) { i, down ->
            val code = KeyEvent.KEYCODE_DPAD_UP + i
            if (down) hatTargets[i] = remap[code] ?: code
            pad.set(hatTargets[i], HAT_OWNER - i, down)
        }
    }

    /** Release opposite directions before pressing their replacements. Retry rejected presses on the next sample. */
    private inline fun updateDirections(held: Int, next: Int, send: (Int, Boolean) -> Boolean): Int {
        if (held == next) return held
        var accepted = held and next
        for (i in 0..3) {
            if ((held and next.inv()) and (1 shl i) != 0) send(i, false)
        }
        for (i in 0..3) {
            val bit = 1 shl i
            if ((next and held.inv()) and bit != 0 && send(i, true)) accepted = accepted or bit
        }
        return accepted
    }

    private fun physicalTriggers(left: Float, right: Float) {
        for (i in 0..1) {
            val value = (if (i == 0) left else right).coerceIn(0f, 1f)
            if (triggers[i] == value) continue
            triggers[i] = value
            if (!(if (i == 0) digitalLt else digitalRt)) sendTrigger(triggerAxis(i), value)
            if (i == 0) updateLt()
        }
    }

    private fun triggerAxis(i: Int) = if (i == 0) MotionEvent.AXIS_LTRIGGER else MotionEvent.AXIS_RTRIGGER
    private fun updateLt() = onLeftTrigger(mappedLt || digitalLt || triggers[0] > .25f)

    fun release() {
        mouseVelocity(0f, 0f)
        mappedLt = false
        mappings.release()
        physicalTriggers(0f, 0f)
        pad.release()
        triggerButtons.fill(0)
        triggerTargets[0] = LT
        triggerTargets[1] = RT
        wasd = 0
        hat = 0
        hatTargets.fill(0)
        touch.fill(0f)
        devices.clear()
        hardware.fill(0f)
        gyroX = 0f
        gyroY = 0f
        publish(0)
        publish(2)
        updateLt()
    }

    private companion object {
        const val LT = KeyEvent.KEYCODE_BUTTON_L2
        const val RT = KeyEvent.KEYCODE_BUTTON_R2
        const val TOUCH = -1
        const val WASD_OWNER = -2
        const val HAT_OWNER = -3
        const val TRIGGER_OWNER = HAT_OWNER - 4
        val WASD = intArrayOf(KeyEvent.KEYCODE_W, KeyEvent.KEYCODE_S, KeyEvent.KEYCODE_A, KeyEvent.KEYCODE_D)
    }
}
