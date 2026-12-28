package com.langame.lunet

import android.view.Surface
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class GyroAimMathTest {
    @Test
    fun deadzone_suppresses_micro_jitter() {
        val out = GyroAimMath.computeOutput(
            rawGx = 0.01f,
            rawGy = 0.01f,
            rawGz = 0.0f,
            dtSec = 0.016f,
            sensitivityPercent = 100,
            invertY = false,
            target = GyroOutputTarget.RIGHT_STICK,
            rotation = Surface.ROTATION_90,
        )
        assertEquals(GyroSampleOutput(0, 0, 0, 0), out)
    }

    @Test
    fun right_stick_and_mouse_modes_scale_and_invert_correctly() {
        val normal = GyroAimMath.computeOutput(
            rawGx = -1.2f,
            rawGy = 0.6f,
            rawGz = 0.0f,
            dtSec = 0.016f,
            sensitivityPercent = 150,
            invertY = false,
            target = GyroOutputTarget.RIGHT_STICK,
            rotation = Surface.ROTATION_90,
        )
        val inverted = GyroAimMath.computeOutput(
            rawGx = -1.2f,
            rawGy = 0.6f,
            rawGz = 0.0f,
            dtSec = 0.016f,
            sensitivityPercent = 150,
            invertY = true,
            target = GyroOutputTarget.RIGHT_STICK,
            rotation = Surface.ROTATION_90,
        )
        assertTrue(normal.stickX > 0)
        assertTrue(normal.stickY > 0)
        assertEquals(normal.stickX, inverted.stickX)
        assertEquals(-normal.stickY, inverted.stickY)
        assertEquals(0, normal.mouseDeltaX)

        val mouse = GyroAimMath.computeOutput(
            rawGx = -2.0f,
            rawGy = 1.0f,
            rawGz = 0.0f,
            dtSec = 0.016f,
            sensitivityPercent = 200,
            invertY = false,
            target = GyroOutputTarget.MOUSE,
            rotation = Surface.ROTATION_90,
        )
        assertTrue(mouse.mouseDeltaX > 0)
        assertTrue(mouse.mouseDeltaY > 0)
        assertEquals(0, mouse.stickX)
    }
}
