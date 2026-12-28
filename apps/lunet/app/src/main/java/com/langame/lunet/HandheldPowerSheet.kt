package com.langame.lunet

import android.app.Activity
import android.content.ActivityNotFoundException
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.net.Uri
import android.os.BatteryManager
import android.os.Build
import android.os.PowerManager
import android.provider.Settings
import android.widget.Toast
import java.util.concurrent.Executors

/** Only the runtime process owns the OEM settings and undo record. */
internal object HandheldPowerSheet {
    const val PREFS = "handheld-power-undo"
    private const val PERFORMANCE = "performance_mode"
    private const val FAN = "fan_mode"
    private val worker = Executors.newSingleThreadExecutor { task -> Thread(task, "lunet-handheld-power") }
    private val model = HandheldPower.profile(Build.MANUFACTURER, Build.MODEL, Build.DEVICE)

    private class AndroidDevice(private val context: Context, override val profile: HandheldPower.Profile) : HandheldPower.Device {
        private val prefs = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
        private val savedPerformance = profile.undoPrefix + PERFORMANCE
        private val savedFan = profile.undoPrefix + FAN
        override fun canWrite(): Boolean = Settings.System.canWrite(context)
        override fun current(): HandheldPower.Modes? {
            val performance = Settings.System.getString(context.contentResolver, PERFORMANCE)?.toIntOrNull() ?: return null
            val fan = Settings.System.getString(context.contentResolver, FAN)?.toIntOrNull() ?: return null
            return HandheldPower.Modes(performance, fan)
        }
        override fun original(): HandheldPower.Modes? =
            if (!prefs.contains(savedPerformance) && !prefs.contains(savedFan)) null
            else HandheldPower.Modes(prefs.getInt(savedPerformance, -1), prefs.getInt(savedFan, -1))

        override fun saveOriginal(value: HandheldPower.Modes?): Boolean =
            if (value == null) prefs.edit().remove(savedPerformance).remove(savedFan).commit()
            else prefs.edit().putInt(savedPerformance, value.performance).putInt(savedFan, value.fan).commit()

        override fun writePerformance(mode: Int): Boolean = Settings.System.putInt(context.contentResolver, PERFORMANCE, mode)
        override fun writeFan(mode: Int): Boolean = Settings.System.putInt(context.contentResolver, FAN, mode)
    }

    fun addTo(sheet: LunetSheet, activity: Activity) {
        val detail = model?.label ?: uiText(R.string.controls_power_temperature)
        sheet.action(title, description = detail, icon = R.drawable.ic_performance) { show(activity) }
    }

    private val title get() = if (model == null) uiText(R.string.controls_battery_thermal) else uiText(R.string.controls_performance_fan)

    fun showSensors(activity: Activity) = show(activity, sensorsOnly = true)

    private fun show(activity: Activity, sensorsOnly: Boolean = false, change: ((HandheldPower.Device) -> Unit)? = null) {
        if (activity.isDestroyed || activity.isFinishing) return
        val model = this.model.takeUnless { sensorsOnly }
        val title = if (sensorsOnly) uiText(R.string.controls_battery_thermal) else this.title
        val progress = LunetSheet(activity, title)
            .text(if (change == null) uiText(R.string.controls_reading) else uiText(R.string.controls_applying)).show()
        val app = activity.applicationContext
        worker.execute {
            var failure: String? = null
            val state = if (model == null) null else try {
                val device = AndroidDevice(app, model)
                change?.invoke(device)
                HandheldPower.read(device)
            } catch (error: HandheldPower.Rejected) {
                failure = error.message
                null
            } catch (_: SecurityException) {
                failure = uiText(R.string.controls_access_denied)
                null
            } catch (_: IllegalArgumentException) {
                // AOSP may reject private Settings.System keys even when canWrite is true.
                failure = uiText(R.string.controls_firmware_restricted)
                null
            }
            val reading = readSensors(app)
            activity.runOnUiThread {
                if (!progress.isShowing) return@runOnUiThread
                progress.dismiss()
                if (activity.isFinishing || activity.isDestroyed) return@runOnUiThread
                val sheet = LunetSheet(activity, title).text(reading)
                if (state != null) controls(activity, sheet, state)
                else failure?.let { sheet.text(it) }
                sheet.action(if (model == null) uiText(R.string.controls_refresh_sensors) else uiText(R.string.controls_refresh_all)) { show(activity, sensorsOnly) }
                if (model != null) sheet.action(
                    if (model.settingsPackage == null) uiText(R.string.controls_open_settings) else uiText(R.string.controls_open_vendor_settings, model.vendor),
                    description = if (model.settingsPackage == null) uiText(R.string.controls_vendor_menu) else uiText(R.string.controls_vendor_settings_fallback),
                ) {
                    val vendor = model.settingsPackage?.let { activity.packageManager.getLaunchIntentForPackage(it) }
                    if ((vendor == null || !launch(activity, vendor)) && !launch(activity, Intent(Settings.ACTION_SETTINGS))) {
                        Toast.makeText(activity, uiText(R.string.controls_settings_failed), Toast.LENGTH_LONG).show()
                    }
                }
                sheet.show()
            }
        }
    }

    /** Read on demand only. A plugged-in device may charge and run on external power at once. */
    private fun readSensors(context: Context): String {
        val battery = try {
            context.registerReceiver(null, IntentFilter(Intent.ACTION_BATTERY_CHANGED))
                ?.takeIf { it.getBooleanExtra(BatteryManager.EXTRA_PRESENT, false) }
        } catch (_: SecurityException) { null }
        val thermal = try {
            context.getSystemService(PowerManager::class.java)?.currentThermalStatus
        } catch (_: SecurityException) { null }
        val current = try {
            context.getSystemService(BatteryManager::class.java)?.getIntProperty(BatteryManager.BATTERY_PROPERTY_CURRENT_NOW)
        } catch (_: SecurityException) { null }
        return HandheldSensors.describe(
            plugged = battery?.getIntExtra(BatteryManager.EXTRA_PLUGGED, -1),
            discharging = battery?.getIntExtra(BatteryManager.EXTRA_STATUS, -1) == BatteryManager.BATTERY_STATUS_DISCHARGING,
            millivolts = battery?.getIntExtra(BatteryManager.EXTRA_VOLTAGE, -1),
            microamps = current,
            batteryTenthsC = battery?.getIntExtra(BatteryManager.EXTRA_TEMPERATURE, Int.MIN_VALUE),
            thermalStatus = thermal,
        )
    }

    private fun controls(activity: Activity, sheet: LunetSheet, state: HandheldPower.Snapshot) {
        val current = state.current
        sheet.text(uiText(R.string.controls_modes_persist, current.label))
        if (!state.canWrite) {
            sheet.text(uiText(R.string.controls_permission_hint))
            sheet.action(uiText(R.string.controls_grant_permission), dismissBeforeAction = false) {
                val permission = Intent(Settings.ACTION_MANAGE_WRITE_SETTINGS, Uri.parse("package:${activity.packageName}"))
                if (!launch(activity, permission)) {
                    Toast.makeText(activity, uiText(R.string.controls_permission_page_failed), Toast.LENGTH_LONG).show()
                }
            }
            return
        }
        fun choose(modes: HandheldPower.Modes) = show(activity) { HandheldPower.apply(it, state, modes) }
        state.original?.let { original ->
            sheet.action(uiText(R.string.controls_restore_modes), description = original.label) { choose(original) }
        }
        sheet.section(uiText(R.string.controls_performance_mode))
        for ((id, labelRes) in HandheldPower.performanceModes) {
            val next = current.copy(performance = id)
            val compatible = state.profile.accepts(next)
            sheet.action(uiText(labelRes), selected = id == current.performance, enabled = compatible && next != current,
                description = if (!compatible) uiText(R.string.controls_fan_first) else "") { choose(next) }
        }
        sheet.section(uiText(R.string.controls_fan_mode))
        for ((id, labelRes) in HandheldPower.fanModes) {
            if (id == 6 && current.fan != 6) continue // Custom duty is owned by the OEM.
            val next = current.copy(fan = id)
            val compatible = state.profile.accepts(next)
            sheet.action(uiText(labelRes), selected = id == current.fan, enabled = compatible && next != current,
                description = if (!compatible) uiText(R.string.controls_standard_first) else "") { choose(next) }
        }
    }

    private fun launch(activity: Activity, intent: Intent): Boolean = try {
        activity.startActivity(intent)
        true
    } catch (_: ActivityNotFoundException) {
        false
    } catch (_: SecurityException) {
        false
    }
}
