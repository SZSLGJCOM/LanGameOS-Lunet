package com.langame.lunet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class HapticRumbleMathTest {
    @Test
    fun unpacks_packed_rumble_and_treats_negative_as_none() {
        assertNull(HapticRumbleMath.unpack(-1))
        val packed = (2 shl 16) or (200 shl 8) or 85
        assertEquals(UnpackedRumble(slot = 2, largeMotor = 200, smallMotor = 85), HapticRumbleMath.unpack(packed))
        assertEquals(UnpackedRumble(slot = 0, largeMotor = 0, smallMotor = 0), HapticRumbleMath.unpack(0))
    }

    @Test
    fun computes_clamped_combined_amplitude() {
        assertEquals(0, HapticRumbleMath.combinedAmplitude(0, 0))
        assertEquals(200, HapticRumbleMath.combinedAmplitude(200, 100))
        assertEquals(255, HapticRumbleMath.combinedAmplitude(255, 255))
        assertEquals(255, HapticRumbleMath.combinedAmplitude(999, 10))
        assertEquals(1, HapticRumbleMath.combinedAmplitude(0, 1))
    }
}
