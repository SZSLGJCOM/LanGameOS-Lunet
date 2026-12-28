package com.langame.lunet

import android.content.Context
import android.hardware.Sensor
import android.hardware.SensorEvent
import android.hardware.SensorEventListener
import android.hardware.SensorManager
import android.os.Build
import android.view.Surface
import android.view.WindowManager
import kotlin.math.abs
import kotlin.math.roundToInt
import kotlin.math.sqrt

internal enum class GyroActivationMode(private val labelRes: Int) {
    OFF(R.string.controls_off),
    LEFT_TRIGGER(R.string.controls_gyro_lt),
    ALWAYS(R.string.controls_gyro_always);

    val label: String get() = uiText(labelRes)
}

internal enum class GyroOutputTarget(private val labelRes: Int) {
    RIGHT_STICK(R.string.controls_right_stick),
    MOUSE(R.string.controls_relative_mouse);

    val label: String get() = uiText(labelRes)
}

internal data class GyroSampleOutput(
    val stickX: Int,
    val stickY: Int,
    val mouseDeltaX: Int,
    val mouseDeltaY: Int,
)

/**
 * Pure math for converting device gyroscope angular velocity (`rad/s`) into right-stick
 * deflection (`-32767..32767`) or relative mouse deltas (`dx, dy`).
 */
internal object GyroAimMath {
    private const val MIN_SENSITIVITY_PCT = 25
    private const val MAX_SENSITIVITY_PCT = 400
    private const val DEADZONE_RAD_PER_SEC = 0.04f
    private const val STICK_FULL_SCALE_RAD = 2.6f
    private const val MOUSE_RAD_TO_COUNTS = 260f

    fun remapAxesForRotation(gx: Float, gy: Float, gz: Float, rotation: Int): Pair<Float, Float> {
        // Rotate phone angular velocity into screen space: yaw = horizontal aim, pitch = vertical aim.
        return when (rotation) {
            Surface.ROTATION_90 -> Pair(-gx, gy)   // landscape left (USB right)
            Surface.ROTATION_270 -> Pair(gx, -gy)  // landscape right (USB left)
            Surface.ROTATION_180 -> Pair(gy, gx)
            else -> Pair(-gy, -gx)                 // portrait (ROTATION_0)
        }.let { (yaw, pitch) ->
            // Blend roll (gz) gently when tilted in landscape so handheld wrist turn maps smoothly.
            val blendYaw = if (rotation == Surface.ROTATION_90 || rotation == Surface.ROTATION_270) {
                if (rotation == Surface.ROTATION_90) yaw - gz * 0.45f else yaw + gz * 0.45f
            } else {
                yaw - gz * 0.45f
            }
            blendYaw to pitch
        }
    }

    fun computeOutput(
        rawGx: Float,
        rawGy: Float,
        rawGz: Float,
        dtSec: Float,
        sensitivityPercent: Int,
        invertY: Boolean,
        target: GyroOutputTarget,
        rotation: Int,
    ): GyroSampleOutput {
        val sens = sensitivityPercent.coerceIn(MIN_SENSITIVITY_PCT, MAX_SENSITIVITY_PCT) / 100f
        val (yawRaw, pitchRaw) = remapAxesForRotation(rawGx, rawGy, rawGz, rotation)
        val pitchSigned = if (invertY) -pitchRaw else pitchRaw
        val mag = sqrt(yawRaw * yawRaw + pitchSigned * pitchSigned)
        if (mag <= DEADZONE_RAD_PER_SEC) {
            return GyroSampleOutput(0, 0, 0, 0)
        }
        val activeScale = (mag - DEADZONE_RAD_PER_SEC) / mag
        val yaw = yawRaw * activeScale
        val pitch = pitchSigned * activeScale
        return when (target) {
            GyroOutputTarget.RIGHT_STICK -> {
                val rx = ((yaw * sens) / STICK_FULL_SCALE_RAD * 32767f)
                    .roundToInt()
                    .coerceIn(-32767, 32767)
                val ry = ((pitch * sens) / STICK_FULL_SCALE_RAD * 32767f)
                    .roundToInt()
                    .coerceIn(-32767, 32767)
                GyroSampleOutput(rx, ry, 0, 0)
            }
            GyroOutputTarget.MOUSE -> {
                val clampedDt = dtSec.coerceIn(0.001f, 0.05f)
                val dx = (yaw * clampedDt * MOUSE_RAD_TO_COUNTS * sens).roundToInt().coerceIn(-120, 120)
                val dy = (pitch * clampedDt * MOUSE_RAD_TO_COUNTS * sens).roundToInt().coerceIn(-120, 120)
                GyroSampleOutput(0, 0, dx, dy)
            }
        }
    }
}

/**
 * Hardware gyroscope aiming controller shared by PC streaming (`StreamInputControls`) and local
 * Linux/Wine sessions (`LinuxSessionActivity`). Unregisters immediately on `OFF` or `stop()`.
 */
internal class GyroAimController(
    private val context: Context,
    private val onStick: (rx: Int, ry: Int) -> Unit,
    private val onMouseDelta: (dx: Int, dy: Int) -> Unit,
) : SensorEventListener {
    private val sensorManager = context.getSystemService(SensorManager::class.java)
    private val gyroSensor: Sensor? = sensorManager?.getDefaultSensor(Sensor.TYPE_GYROSCOPE)
    private var config: ControllerConfiguration = ControllerPreferences(context).read()
    private var leftTriggerPressed = false
    private var registered = false
    private var lastTimestampNs = 0L
    private var lastStickZeroed = true
    private var enabled = true

    val hasGyroHardware: Boolean get() = gyroSensor != null

    fun applyConfiguration(next: ControllerConfiguration) {
        val changedMode = config.gyroMode != next.gyroMode
        val changedTarget = config.gyroTarget != next.gyroTarget
        config = next
        if (changedMode || changedTarget) {
            neutralizeStick()
        }
        syncRegistration()
    }

    fun reloadPreferences() {
        applyConfiguration(ControllerPreferences(context).read())
    }

    fun setLeftTriggerPressed(pressed: Boolean) {
        if (leftTriggerPressed == pressed) return
        leftTriggerPressed = pressed
        if (!isActiveNow()) {
            neutralizeStick()
        }
        syncRegistration()
    }

    fun start() {
        enabled = true
        syncRegistration()
    }

    fun stop() {
        enabled = false
        unregisterSensor()
        neutralizeStick()
    }

    private fun isActiveNow(): Boolean = when {
        !enabled || gyroSensor == null -> false
        config.gyroMode == GyroActivationMode.ALWAYS -> true
        config.gyroMode == GyroActivationMode.LEFT_TRIGGER -> leftTriggerPressed
        else -> false
    }

    private fun syncRegistration() {
        val want = enabled && gyroSensor != null && config.gyroMode != GyroActivationMode.OFF
        if (want && !registered && sensorManager != null) {
            lastTimestampNs = 0L
            registered = sensorManager.registerListener(this, gyroSensor, SensorManager.SENSOR_DELAY_GAME)
        } else if (!want && registered) {
            unregisterSensor()
            neutralizeStick()
        }
    }

    private fun unregisterSensor() {
        if (registered) {
            sensorManager?.unregisterListener(this)
            registered = false
        }
        lastTimestampNs = 0L
    }

    private fun neutralizeStick() {
        if (!lastStickZeroed) {
            lastStickZeroed = true
            onStick(0, 0)
        }
    }

    override fun onAccuracyChanged(sensor: Sensor?, accuracy: Int) = Unit

    override fun onSensorChanged(event: SensorEvent) {
        if (!isActiveNow()) {
            lastTimestampNs = event.timestamp
            neutralizeStick()
            return
        }
        val dtSec = if (lastTimestampNs == 0L) 0.01f
        else ((event.timestamp - lastTimestampNs) / 1_000_000_000f).coerceIn(0.001f, 0.05f)
        lastTimestampNs = event.timestamp

        val rotation = currentDisplayRotation()
        val out = GyroAimMath.computeOutput(
            rawGx = event.values.getOrElse(0) { 0f },
            rawGy = event.values.getOrElse(1) { 0f },
            rawGz = event.values.getOrElse(2) { 0f },
            dtSec = dtSec,
            sensitivityPercent = config.gyroSensitivityPercent,
            invertY = config.gyroInvertY,
            target = config.gyroTarget,
            rotation = rotation,
        )
        when (config.gyroTarget) {
            GyroOutputTarget.RIGHT_STICK -> {
                if (out.stickX != 0 || out.stickY != 0) {
                    lastStickZeroed = false
                    onStick(out.stickX, out.stickY)
                } else if (!lastStickZeroed) {
                    neutralizeStick()
                }
            }
            GyroOutputTarget.MOUSE -> {
                if (abs(out.mouseDeltaX) > 0 || abs(out.mouseDeltaY) > 0) {
                    onMouseDelta(out.mouseDeltaX, out.mouseDeltaY)
                }
            }
        }
    }

    private fun currentDisplayRotation(): Int {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            runCatching { context.display?.rotation }.getOrNull()?.let { return it }
        }
        @Suppress("DEPRECATION")
        return (context.getSystemService(WindowManager::class.java))?.defaultDisplay?.rotation ?: Surface.ROTATION_90
    }
}
