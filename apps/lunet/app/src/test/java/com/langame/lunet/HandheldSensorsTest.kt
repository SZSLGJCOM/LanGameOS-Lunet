package com.langame.lunet

import android.os.PowerManager
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class HandheldSensorsTest {
    @Test fun batteryGaugeUsesMillivoltsAndNegativeMicroampsWithoutIntegerOverflow() {
        assertEquals(9.6, HandheldSensors.dischargeWatts(0, true, 4_000, -2_400_000)!!, 0.00001)
        val reading = HandheldSensors.describe(0, true, 4_000, -2_400_000, 385, PowerManager.THERMAL_STATUS_SEVERE)
        assertTrue(reading.contains("9.60 W"))
        assertTrue(reading.contains("电池温度 38.5 °C"))
        assertTrue(reading.contains("温控限制严重"))
    }

    @Test fun noFabricatedPowerOnChargeBypassOrUnsupportedGauges() {
        for (badCurrent in listOf(null, Int.MIN_VALUE, 0, 1_000_000)) {
            assertNull(HandheldSensors.dischargeWatts(0, true, 4_000, badCurrent))
        }
        for (badVoltage in listOf(null, -1, 0, 4_000_000)) {
            assertNull(HandheldSensors.dischargeWatts(0, true, badVoltage, -3_000_000))
        }
        for (unknownOrPlugged in listOf(null, -1, 1, 2, 4, 8)) {
            assertNull(HandheldSensors.dischargeWatts(unknownOrPlugged, true, 4_000, -1_000_000))
        }
        assertNull(HandheldSensors.dischargeWatts(0, false, 4_000, -1_000_000))
        val plugged = HandheldSensors.describe(1, true, 4_000, -2_000_000, 350, PowerManager.THERMAL_STATUS_NONE)
        assertTrue(plugged.contains("已接电源"))
        assertFalse(plugged.contains(" W"))
        assertTrue(plugged.contains("35.0 °C"))
        val unknown = HandheldSensors.describe(null, false, null, null, Int.MIN_VALUE, 999)
        assertEquals(3, unknown.lines().count { it.endsWith("不可用") })
    }
}
