package com.langame.lunet

import android.content.Context
import android.hardware.input.InputManager
import android.os.Build
import android.os.CombinedVibration
import android.os.VibrationEffect
import android.os.Vibrator
import android.os.VibratorManager
import android.view.InputDevice
import kotlin.math.roundToInt

/** Unpacked rumble payload received from the Windows host over QUIC control stream. */
internal data class UnpackedRumble(val slot: Int, val largeMotor: Int, val smallMotor: Int)

internal object HapticRumbleMath {
    /**
     * Unpack packed `jint` from `NativeBridge.pollGamepadRumble`:
     * `(slot << 16) | (large_motor << 8) | small_motor`, or `-1` when nothing pending.
     */
    fun unpack(packed: Int): UnpackedRumble? {
        if (packed < 0) return null
        val slot = (packed ushr 16) and 0xff
        val large = (packed ushr 8) and 0xff
        val small = packed and 0xff
        return UnpackedRumble(slot, large, small)
    }

    /**
     * Combine Xbox 360 low-frequency (`largeMotor`, 0..255) and high-frequency (`smallMotor`, 0..255)
     * intensities into a single Android vibration amplitude `0..=255` (0 = stop).
     */
    fun combinedAmplitude(largeMotor: Int, smallMotor: Int): Int {
        val large = largeMotor.coerceIn(0, 255)
        val small = smallMotor.coerceIn(0, 255)
        if (large == 0 && small == 0) return 0
        val peak = maxOf(large, small)
        val weighted = (large * 0.65f + small * 0.35f).roundToInt()
        return maxOf(peak, weighted).coerceIn(1, 255)
    }
}

/**
 * Translates XInput rumble commands into physical controller vibration (API 31+ `vibratorManager`
 * or legacy `InputDevice.getVibrator`) and falls back to phone haptics when no vibrating
 * controller is attached. Honors `ControllerPreferences(context).read().haptics`.
 */
internal class HapticRumbleController(private val context: Context) : AutoCloseable {
    private val preferences = ControllerPreferences(context)
    private var lastApplied: Pair<Int, Int>? = null
    private var closed = false

    fun applyPacked(packed: Int) {
        if (closed) return
        val rumble = HapticRumbleMath.unpack(packed) ?: return
        if (!preferences.read().haptics) {
            stop()
            return
        }
        val motors = rumble.largeMotor to rumble.smallMotor
        if (lastApplied == motors) return
        lastApplied = motors
        val amplitude = HapticRumbleMath.combinedAmplitude(rumble.largeMotor, rumble.smallMotor)
        if (amplitude <= 0) {
            cancelAll()
            return
        }
        vibrate(amplitude, rumble.largeMotor, rumble.smallMotor)
    }

    fun stop() {
        lastApplied = null
        cancelAll()
    }

    override fun close() {
        closed = true
        stop()
    }

    private fun vibrate(amplitude: Int, largeMotor: Int, smallMotor: Int) {
        val inputDevice = findVibratingGamepad()
        if (inputDevice != null && Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            val vm = inputDevice.vibratorManager
            val ids = vm.vibratorIds
            if (ids.isNotEmpty()) {
                val combined = CombinedVibration.startParallel().also { builder ->
                    ids.forEachIndexed { idx, id ->
                        val motorAmp = if (idx == 0) largeMotor.coerceIn(1, 255) else smallMotor.coerceIn(1, 255)
                        val effect = VibrationEffect.createOneShot(PULSE_MS, if (ids.size >= 2) motorAmp else amplitude)
                        builder.addVibrator(id, effect)
                    }
                }.combine()
                runCatching { vm.vibrate(combined) }
                return
            }
        }
        @Suppress("DEPRECATION")
        val legacyPadVibrator = inputDevice?.vibrator?.takeIf { it.hasVibrator() }
        val target = legacyPadVibrator ?: systemVibrator() ?: return
        if (!target.hasVibrator()) return
        runCatching {
            target.vibrate(VibrationEffect.createOneShot(PULSE_MS, amplitude))
        }
    }

    private fun cancelAll() {
        findVibratingGamepad()?.let { device ->
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                runCatching { device.vibratorManager.cancel() }
            }
            @Suppress("DEPRECATION")
            runCatching { device.vibrator.cancel() }
        }
        systemVibrator()?.let { runCatching { it.cancel() } }
    }

    private fun findVibratingGamepad(): InputDevice? {
        val manager = context.getSystemService(InputManager::class.java) ?: return null
        for (id in manager.inputDeviceIds) {
            val device = manager.getInputDevice(id) ?: continue
            val isPad = (device.sources and InputDevice.SOURCE_GAMEPAD) == InputDevice.SOURCE_GAMEPAD ||
                (device.sources and InputDevice.SOURCE_JOYSTICK) == InputDevice.SOURCE_JOYSTICK
            if (!isPad) continue
            val hasVib = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                device.vibratorManager.vibratorIds.isNotEmpty()
            } else {
                @Suppress("DEPRECATION")
                device.vibrator.hasVibrator()
            }
            if (hasVib) return device
        }
        return null
    }

    private fun systemVibrator(): Vibrator? =
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            context.getSystemService(VibratorManager::class.java)?.defaultVibrator
        } else {
            @Suppress("DEPRECATION")
            context.getSystemService(Vibrator::class.java)
        }

    private companion object {
        const val PULSE_MS = 180L
    }
}
