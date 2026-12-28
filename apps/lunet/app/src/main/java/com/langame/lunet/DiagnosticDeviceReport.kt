package com.langame.lunet

import android.app.ActivityManager
import android.content.Context
import android.hardware.display.DisplayManager
import android.os.Build
import android.os.PowerManager
import android.os.StatFs
import android.provider.Settings
import android.view.Display
import android.view.InputDevice
import org.json.JSONArray
import org.json.JSONObject
import java.util.TimeZone

/**
 * Device and system-setting facts written at the start of every log session and attached to
 * user-requested packages. No identifiers: no serial, Android ID, account, or network address.
 */
internal object DiagnosticDeviceReport {
    fun build(context: Context): JSONObject {
        val version = try {
            context.packageManager.getPackageInfo(context.packageName, 0).let { (it.versionName ?: "unknown") to it.longVersionCode }
        } catch (_: Exception) { "unknown" to 0L }
        val memory = ActivityManager.MemoryInfo()
        val activity = context.getSystemService(ActivityManager::class.java)
        activity?.getMemoryInfo(memory)
        val storage = try { StatFs(context.filesDir.absolutePath) } catch (_: IllegalArgumentException) { null }
        val metrics = context.resources.displayMetrics
        val power = context.getSystemService(PowerManager::class.java)
        val gamepads = InputDevice.getDeviceIds().count { id ->
            InputDevice.getDevice(id)?.let { !it.isVirtual && it.supportsSource(InputDevice.SOURCE_GAMEPAD) } == true
        }
        return JSONObject()
            .put("device", JSONObject()
                .put("manufacturer", Build.MANUFACTURER).put("model", Build.MODEL)
                .put("soc", if (Build.VERSION.SDK_INT >= 31) Build.SOC_MODEL else JSONObject.NULL)
                .put("abis", JSONArray(Build.SUPPORTED_ABIS.toList())))
            .put("system", JSONObject()
                .put("androidRelease", Build.VERSION.RELEASE).put("androidApi", Build.VERSION.SDK_INT)
                .put("securityPatch", Build.VERSION.SECURITY_PATCH)
                .put("locale", GuestLanguage.systemLocale(context).toLanguageTag())
                .put("timeZone", TimeZone.getDefault().id))
            .put("app", JSONObject().put("version", version.first).put("versionCode", version.second)
                .put("locale", uiLocale.toLanguageTag()))
            .put("memory", JSONObject()
                .put("totalMiB", memory.totalMem / MIB).put("availableMiB", memory.availMem / MIB)
                .put("low", memory.lowMemory).put("heapClassMiB", activity?.memoryClass ?: 0))
            .put("storage", JSONObject()
                .put("freeMiB", storage?.availableBytes?.div(MIB) ?: JSONObject.NULL)
                .put("totalMiB", storage?.totalBytes?.div(MIB) ?: JSONObject.NULL))
            .put("display", JSONObject()
                .put("widthPx", metrics.widthPixels).put("heightPx", metrics.heightPixels)
                .put("densityDpi", metrics.densityDpi)
                .put("refreshHz", context.getSystemService(DisplayManager::class.java)
                    ?.getDisplay(Display.DEFAULT_DISPLAY)?.refreshRate?.toDouble() ?: JSONObject.NULL))
            .put("settings", JSONObject()
                .put("powerSave", power?.isPowerSaveMode ?: JSONObject.NULL)
                .put("thermalStatus", power?.currentThermalStatus ?: JSONObject.NULL)
                .put("animatorScale", Settings.Global.getFloat(context.contentResolver,
                    Settings.Global.ANIMATOR_DURATION_SCALE, 1f).toDouble())
                .put("fontScale", context.resources.configuration.fontScale.toDouble()))
            .put("input", JSONObject().put("gamepads", gamepads))
            .put("enhancedDiagnostics", EnhancedDiagnostics.code(EnhancedDiagnostics.state(context)))
            .put("guestLocale", guestLocale(GuestLanguage.stored(context), GuestLocaleResult.read(context)))
    }

    /**
     * The guest language override and what the last session start really used, from the
     * launcher's record ([GuestLocaleResult]); `lang` is null ("unknown") without that record.
     */
    fun guestLocale(override: String?, result: GuestLocaleResult?): JSONObject = JSONObject()
        .put("override", override ?: "system")
        .put("requested", result?.requested ?: JSONObject.NULL)
        .put("lang", result?.lang ?: JSONObject.NULL)
        .put("fallback", result?.fallback ?: JSONObject.NULL)
        .put("source", if (result == null) "unknown_until_session_start" else "launcher_record")

    /**
     * The app's own settings that matter for a diagnosis: playback, controller and display
     * preferences. Only flags, numbers and short enum-like strings; never keys that look like a
     * secret, never game names or paths (other stores are not read).
     */
    fun appSettings(context: Context): JSONObject {
        val result = JSONObject()
        for (store in SETTINGS_STORES) {
            val values = JSONObject()
            context.getSharedPreferences(store, Context.MODE_PRIVATE).all.entries
                .filter { (key, _) -> !SECRET_KEY.containsMatchIn(key) }
                .sortedBy { it.key }.take(MAX_SETTINGS_PER_STORE)
                .forEach { (key, value) ->
                    when (value) {
                        is Boolean, is Int, is Long -> { values.put(key, value) }
                        is Float -> { values.put(key, value.toDouble()) }
                        is String -> { if (SHORT_VALUE.matches(value)) values.put(key, value) }
                        else -> {}
                    }
                }
            if (values.length() > 0) result.put(store, values)
        }
        return result
    }

    /** Startup log event; the shared log keeps each record within its 3 KiB payload budget. */
    fun startupEvent(context: Context): ByteArray =
        build(context).put("event", "device_report").toString().toByteArray(Charsets.UTF_8)

    /** Draft for a user-requested package; category and component are fixed by the native side. */
    fun packageDraft(context: Context, nowUnixMs: Long, desktop: DesktopInstallSummary? = null): ByteArray = JSONObject()
        .put("occurredAtUnixMs", nowUnixMs).put("category", "device_report").put("severity", "warning")
        .put("component", "lunet.device_report").put("message", "Diagnostic package requested by the user")
        .put("stackTrace", JSONObject.NULL)
        .put("runtime", build(context).put("capture", "user_requested").put("appSettings", appSettings(context))
            .put("systemLowMemory", AndroidExitDiagnostics.packageLowMemory(context))
            .apply { if (desktop != null) put("desktopInstall", JSONObject().put("code", desktop.code).put("status", desktop.status)) })
        .toString().toByteArray(Charsets.UTF_8)

    private const val MIB = 1024L * 1024L
    private const val MAX_SETTINGS_PER_STORE = 40
    private val SETTINGS_STORES = listOf("playback", "controller", "display")
    private val SECRET_KEY = Regex("(?i)(token|secret|password|key|auth|cookie|account|host|address|id$)")
    private val SHORT_VALUE = Regex("[A-Za-z0-9_.:-]{1,32}")
}
