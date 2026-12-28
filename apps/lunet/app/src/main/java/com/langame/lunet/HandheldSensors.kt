package com.langame.lunet

import android.os.PowerManager
import java.util.Locale

/** BatteryService reports voltage in mV, temperature in tenths of °C, and current in µA.
 * Negative current is discharge. These are a gauge estimate and a system thermal status.
 * Neither reading establishes SoC power or silicon temperature.
 */
internal object HandheldSensors {
    fun dischargeWatts(plugged: Int?, discharging: Boolean, millivolts: Int?, microamps: Int?): Double? {
        if (plugged != 0 || !discharging || millivolts == null || microamps == null) return null
        // Reject unavailable gauges (including Int.MIN_VALUE), opposite polarity and unit mismatches.
        if (millivolts !in 1_000..20_000 || microamps !in -50_000_000..-1) return null
        return millivolts.toDouble() * -microamps / 1_000_000_000.0
    }

    fun describe(
        plugged: Int?,
        discharging: Boolean,
        millivolts: Int?,
        microamps: Int?,
        batteryTenthsC: Int?,
        thermalStatus: Int?,
    ): String {
        val watts = dischargeWatts(plugged, discharging, millivolts, microamps)
        val power = when {
            plugged != null && plugged > 0 -> uiText(R.string.controls_plugged_in)
            watts == null -> uiText(R.string.controls_discharge_unavailable)
            watts < 0.01 -> uiText(R.string.controls_discharge_low)
            else -> uiText(R.string.controls_discharge_estimate, String.format(Locale.ROOT, "%.2f", watts))
        }
        val temperature = if (batteryTenthsC != null && batteryTenthsC in 100..850)
            uiText(R.string.controls_battery_temperature, batteryTenthsC / 10.0) else uiText(R.string.controls_temperature_unavailable)
        val thermal = when (thermalStatus) {
            PowerManager.THERMAL_STATUS_NONE -> uiText(R.string.controls_thermal_none)
            PowerManager.THERMAL_STATUS_LIGHT -> uiText(R.string.controls_thermal_light)
            PowerManager.THERMAL_STATUS_MODERATE -> uiText(R.string.controls_thermal_moderate)
            PowerManager.THERMAL_STATUS_SEVERE -> uiText(R.string.controls_thermal_severe)
            PowerManager.THERMAL_STATUS_CRITICAL -> uiText(R.string.controls_thermal_critical)
            PowerManager.THERMAL_STATUS_EMERGENCY -> uiText(R.string.controls_thermal_emergency)
            PowerManager.THERMAL_STATUS_SHUTDOWN -> uiText(R.string.controls_thermal_shutdown)
            else -> uiText(R.string.controls_thermal_unknown)
        }
        return "$power\n$temperature\n$thermal"
    }
}
