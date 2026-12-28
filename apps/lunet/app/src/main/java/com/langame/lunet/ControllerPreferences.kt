package com.langame.lunet

import android.content.Context

internal enum class ControllerLayout(private val labelRes: Int) {
    STICK(R.string.controls_stick_first), DIRECTION(R.string.controls_dpad_first);

    val label: String get() = uiText(labelRes)
}

internal data class ControllerConfiguration(
    val layout: ControllerLayout = ControllerLayout.STICK,
    val sizePercent: Int = 100,
    val opacityPercent: Int = 75,
    val haptics: Boolean = true,
    val gyroMode: GyroActivationMode = GyroActivationMode.OFF,
    val gyroTarget: GyroOutputTarget = GyroOutputTarget.RIGHT_STICK,
    val gyroSensitivityPercent: Int = 100,
    val gyroInvertY: Boolean = false,
)

/** Touch and gyro preferences are applied before input is sent to the host. */
internal class ControllerPreferences(context: Context) {
    private val values = context.getSharedPreferences("controller", Context.MODE_PRIVATE)

    fun read() = ControllerConfiguration(
        layout = ControllerLayout.entries.firstOrNull { it.name == values.getString("layout", null) } ?: ControllerLayout.STICK,
        sizePercent = values.getInt("sizePercent", 100).coerceIn(100, 130),
        opacityPercent = values.getInt("opacityPercent", 75).coerceIn(35, 100),
        haptics = values.getBoolean("haptics", true),
        gyroMode = GyroActivationMode.entries.firstOrNull { it.name == values.getString("gyroMode", null) } ?: GyroActivationMode.OFF,
        gyroTarget = GyroOutputTarget.entries.firstOrNull { it.name == values.getString("gyroTarget", null) } ?: GyroOutputTarget.RIGHT_STICK,
        gyroSensitivityPercent = values.getInt("gyroSensitivityPercent", 100).coerceIn(25, 400),
        gyroInvertY = values.getBoolean("gyroInvertY", false),
    )

    fun save(configuration: ControllerConfiguration) {
        require(configuration.sizePercent in 100..130 && configuration.opacityPercent in 35..100 &&
            configuration.gyroSensitivityPercent in 25..400)
        values.edit().putString("layout", configuration.layout.name)
            .putInt("sizePercent", configuration.sizePercent).putInt("opacityPercent", configuration.opacityPercent)
            .putBoolean("haptics", configuration.haptics)
            .putString("gyroMode", configuration.gyroMode.name)
            .putString("gyroTarget", configuration.gyroTarget.name)
            .putInt("gyroSensitivityPercent", configuration.gyroSensitivityPercent)
            .putBoolean("gyroInvertY", configuration.gyroInvertY)
            .apply()
    }

    fun reset(): ControllerConfiguration = ControllerConfiguration().also(::save)
}
