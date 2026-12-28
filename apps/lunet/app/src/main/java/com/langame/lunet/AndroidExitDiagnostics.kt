package com.langame.lunet

import android.app.ActivityManager
import android.app.ApplicationExitInfo
import android.content.Context
import android.os.Build
import org.json.JSONObject

/** API 30's OS records are summaries of terminated processes, not crash dumps, lmkd, or live ANR detection. */
internal object AndroidExitDiagnostics {
    const val CATEGORY_LOW_MEMORY = "low_memory"

    @android.annotation.TargetApi(30)
    fun recover(context: Context, persist: (ByteArray, String) -> Unit) {
        val manager = context.getSystemService(ActivityManager::class.java) ?: return
        manager.getHistoricalProcessExitReasons(context.packageName, 0, 16).asSequence()
            .filter { category(it.reason) != null }
            .sortedByDescending { it.timestamp }.take(8).forEach { exit ->
                val category = category(exit.reason) ?: return@forEach
                val runtime = JSONObject().put("capture", "android_application_exit_info")
                    .put("reasonCode", exit.reason).put("exitStatus", exit.status)
                    .put("description", boundedText(exit.description.orEmpty(), 2048))
                    .put("importance", exit.importance).put("nativeDumpIncluded", false)
                if (category == CATEGORY_LOW_MEMORY) {
                    runtime.put("lmkdCollected", false).put("killinfoCollected", false)
                }
                val report = JSONObject().put("occurredAtUnixMs", exit.timestamp)
                    .put("category", category).put("severity", "fatal").put("component", "lunet.android_exit")
                    .put("message", message(category))
                    .put("runtime", runtime)
                persist(report.toString().toByteArray(Charsets.UTF_8), "exit:${exit.timestamp}:${exit.pid}:${exit.reason}")
            }
    }

    /** One historical [ApplicationExitInfo] row, for package drafts and tests. */
    internal data class RecordedExit(
        val timestamp: Long,
        val reason: Int,
        val status: Int,
        val description: String,
        val importance: Int,
    )

    fun packageLowMemory(context: Context): JSONObject = lowMemoryForPackage(context).toJson()

    internal fun lowMemoryForPackage(context: Context): LowMemoryPackageField {
        if (Build.VERSION.SDK_INT < 30) return lowMemoryForPackage(Build.VERSION.SDK_INT, emptyList())
        val manager = context.getSystemService(ActivityManager::class.java)
            ?: return lowMemoryForPackage(Build.VERSION.SDK_INT, null)
        val exits = try {
            manager.getHistoricalProcessExitReasons(context.packageName, 0, 16).map { exit ->
                RecordedExit(exit.timestamp, exit.reason, exit.status, exit.description.orEmpty(), exit.importance)
            }
        } catch (_: Exception) {
            return lowMemoryForPackage(Build.VERSION.SDK_INT, null)
        }
        return lowMemoryForPackage(Build.VERSION.SDK_INT, exits)
    }

    /**
     * Confirmed [ApplicationExitInfo.REASON_LOW_MEMORY] for a diagnostic package.
     * [exits] null means the system history could not be queried. Never infers LMK from
     * remaining memory, and never claims lmkd or killinfo was collected.
     * A data class so JVM unit tests do not need [JSONObject] (android.jar stubs throw).
     */
    internal fun lowMemoryForPackage(androidApi: Int, exits: List<RecordedExit>?): LowMemoryPackageField {
        if (androidApi < 30) {
            return LowMemoryPackageField(
                available = false,
                unavailableReason = "android_api_below_30",
                note = "ApplicationExitInfo is not available below API 30, so a confirmed system LOW_MEMORY record cannot be obtained. This package does not include lmkd or killinfo.",
            )
        }
        if (exits == null) {
            return LowMemoryPackageField(
                available = false,
                unavailableReason = "application_exit_info_unavailable",
                note = "The system ApplicationExitInfo history could not be read. This package does not include lmkd or killinfo.",
            )
        }
        val exit = exits.filter { it.reason == ApplicationExitInfo.REASON_LOW_MEMORY }
            .maxByOrNull { it.timestamp }
            ?: return LowMemoryPackageField(
                available = false,
                unavailableReason = "no_confirmed_low_memory_record",
                note = "No confirmed ApplicationExitInfo.REASON_LOW_MEMORY record is in the recent process-exit history. This package does not include lmkd or killinfo.",
            )
        return LowMemoryPackageField(
            available = true,
            source = "android_application_exit_info",
            reasonCode = exit.reason,
            exitStatus = exit.status,
            occurredAtUnixMs = exit.timestamp,
            importance = exit.importance,
            description = boundedText(exit.description, 2048),
            note = "This record is the system ApplicationExitInfo.REASON_LOW_MEMORY only. This package does not include lmkd or killinfo.",
        )
    }

    /** Package field written under runtime.systemLowMemory. */
    internal data class LowMemoryPackageField(
        val available: Boolean,
        val unavailableReason: String? = null,
        val source: String? = null,
        val reasonCode: Int? = null,
        val exitStatus: Int? = null,
        val occurredAtUnixMs: Long? = null,
        val importance: Int? = null,
        val description: String? = null,
        val note: String,
        val lmkdCollected: Boolean = false,
        val killinfoCollected: Boolean = false,
    ) {
        fun toJson(): JSONObject {
            val json = JSONObject()
                .put("lmkdCollected", lmkdCollected)
                .put("killinfoCollected", killinfoCollected)
                .put("available", available)
                .put("note", note)
            if (unavailableReason != null) json.put("unavailableReason", unavailableReason)
            if (source != null) json.put("source", source)
            if (reasonCode != null) json.put("reasonCode", reasonCode)
            if (exitStatus != null) json.put("exitStatus", exitStatus)
            if (occurredAtUnixMs != null) json.put("occurredAtUnixMs", occurredAtUnixMs)
            if (importance != null) json.put("importance", importance)
            if (description != null) json.put("description", description)
            return json
        }
    }

    internal fun category(reason: Int): String? = when (reason) {
        ApplicationExitInfo.REASON_CRASH -> "application_error"
        ApplicationExitInfo.REASON_CRASH_NATIVE -> "native_crash"
        ApplicationExitInfo.REASON_ANR -> "hang"
        ApplicationExitInfo.REASON_LOW_MEMORY -> CATEGORY_LOW_MEMORY
        else -> null
    }

    internal fun message(category: String): String = when (category) {
        "native_crash" -> "Android recorded a native process crash"
        "hang" -> "Android terminated an unresponsive process (ANR)"
        CATEGORY_LOW_MEMORY -> "Android recorded that the system reclaimed the process due to low memory (ApplicationExitInfo). This report does not include lmkd or killinfo."
        else -> "Android recorded an application process crash"
    }
}
