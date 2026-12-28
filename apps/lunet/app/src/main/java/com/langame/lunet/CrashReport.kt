package com.langame.lunet

import android.app.ActivityManager
import android.app.ApplicationExitInfo
import android.content.Context
import android.content.Intent
import android.os.Build
import android.util.Log
import org.json.JSONObject
import java.io.File

/**
 * Structured crash/bug payload persisted atomically before a process terminates (or recovered on
 * next resume after a native SIGSEGV/SIGABRT/ANR), displayed by [CrashReportActivity] so an
 * unexpected fault shows a readable bug report instead of silently vanishing to the launcher.
 */
internal data class CrashReportData(
    val timestampMs: Long,
    val process: String,
    val thread: String,
    val kind: String,
    val title: String,
    val summary: String,
    val stackTrace: String,
    val guestStderrTail: String = "",
) {
    fun toJsonString(): String = JSONObject()
        .put("timestampMs", timestampMs)
        .put("process", process)
        .put("thread", thread)
        .put("kind", kind)
        .put("title", title)
        .put("summary", summary)
        .put("stackTrace", stackTrace)
        .put("guestStderrTail", guestStderrTail)
        .toString()

    /** Only the failing program's output can suggest a cause. Timeline and probe names are metadata. */
    fun diagnosis(): DiagnosedCause? {
        if (kind == CrashReportStore.KIND_LOW_MEMORY || kind == CrashReportStore.KIND_EXCESSIVE_RESOURCE ||
            kind == CrashReportStore.KIND_ANR) return null
        val stderr = guestStderrTail.lineSequence().takeWhile { !it.startsWith("--- ") }.joinToString("\n")
        return GuestErrorDiagnoser.diagnose("$summary\n$stackTrace\n$stderr")
    }

    fun formattedForClipboard(): String = buildString {
        appendLine("=== Lunet Bug Report ===")
        appendLine("Title: $title")
        appendLine("Kind: $kind")
        appendLine("Process: $process | Thread: $thread")
        appendLine("TimestampMs: $timestampMs")
        if (summary.isNotBlank()) {
            appendLine("Summary: $summary")
        }
        appendLine()
        appendLine("--- Stack / Error Detail ---")
        appendLine(stackTrace.ifBlank { "(none)" })
        if (guestStderrTail.isNotBlank()) {
            appendLine()
            appendLine("--- Recent Guest Stderr ---")
            appendLine(guestStderrTail)
        }
    }

    companion object {
        fun fromJsonString(raw: String): CrashReportData? = runCatching {
            val o = JSONObject(raw)
            CrashReportData(
                timestampMs = o.optLong("timestampMs", 0L),
                process = o.optString("process", ""),
                thread = o.optString("thread", ""),
                kind = o.optString("kind", "unknown"),
                title = o.optString("title", uiText(R.string.files_app_exception)),
                summary = o.optString("summary", ""),
                stackTrace = o.optString("stackTrace", ""),
                guestStderrTail = o.optString("guestStderrTail", ""),
            )
        }.getOrNull()
    }
}

internal object CrashReportStore {
    const val KIND_MAIN_EXCEPTION = "main_exception"
    const val KIND_RUNTIME_EXCEPTION = "runtime_exception"
    const val KIND_NATIVE_CRASH = "native_crash"
    const val KIND_ANR = "anr"
    const val KIND_RUST_PANIC = "rust_panic"
    const val KIND_LOW_MEMORY = "low_memory"
    const val KIND_EXCESSIVE_RESOURCE = "excessive_resource_usage"

    private const val TAG = "LunetCrashUi"
    private const val PENDING_FILE = "diagnostics/pending-crash-report.json"
    private const val RUNTIME_CRASH_FILE = "diagnostics/runtime-last-crash.txt"
    private const val GUARD_FILE = "diagnostics/last-crash-ui-launch.txt"
    private const val ACK_FILE = "diagnostics/last-crash-ack.txt"

    /** Minimum gap between automatic crash-viewer launches to prevent any hypothetical crash loop. */
    internal const val CRASH_LOOP_GUARD_MS = 3_000L
    /** Only surface OS historical exits from the recent session window (5 minutes). */
    internal const val RECENT_EXIT_WINDOW_MS = 5 * 60_000L
    private const val MAX_STACK_CHARS = 12_000
    private const val MAX_STDERR_CHARS = 6_000

    fun pendingFile(context: Context): File = File(context.noBackupFilesDir, PENDING_FILE)
    fun runtimeCrashFile(context: Context): File = File(context.noBackupFilesDir, RUNTIME_CRASH_FILE)
    private fun guardFile(context: Context): File = File(context.noBackupFilesDir, GUARD_FILE)
    private fun ackFile(context: Context): File = File(context.noBackupFilesDir, ACK_FILE)

    internal fun shouldLaunchViewer(nowMs: Long, lastLaunchMs: Long): Boolean =
        lastLaunchMs <= 0L || nowMs < lastLaunchMs || (nowMs - lastLaunchMs) >= CRASH_LOOP_GUARD_MS

    internal fun isUserReportableExitReason(reason: Int): Boolean =
        reason == ApplicationExitInfo.REASON_CRASH ||
            reason == ApplicationExitInfo.REASON_CRASH_NATIVE ||
            reason == ApplicationExitInfo.REASON_ANR ||
            reason == ApplicationExitInfo.REASON_LOW_MEMORY ||
            reason == ApplicationExitInfo.REASON_EXCESSIVE_RESOURCE_USAGE

    /** Pure selection rule for unit tests: picks the newest unacknowledged reportable exit. */
    internal fun pickRecentCrashExit(
        exits: List<AndroidExitDiagnostics.RecordedExit>,
        lastAckMs: Long,
        nowMs: Long,
    ): AndroidExitDiagnostics.RecordedExit? = exits
        .asSequence()
        .filter { isUserReportableExitReason(it.reason) }
        .filter { it.timestamp > lastAckMs }
        .filter { nowMs >= it.timestamp && (nowMs - it.timestamp) <= RECENT_EXIT_WINDOW_MS }
        .maxByOrNull { it.timestamp }

    internal fun readRecentGuestDiagnostics(filesDir: File): String = runCatching {
        val parts = mutableListOf<String>()
        val stderrFile = File(filesDir, "guest/run/stderr_tail")
        if (stderrFile.isFile) {
            val text = stderrFile.readText(Charsets.UTF_8).trim()
            if (text.isNotEmpty()) parts += text.takeLast(3_200)
        }
        val stageFile = File(filesDir, "guest/run/session-events.jsonl")
        if (stageFile.isFile) {
            val lines = stageFile.readText(Charsets.UTF_8).lines().filter { it.isNotBlank() }.takeLast(12)
            if (lines.isNotEmpty()) parts += "--- Session Stage Timeline ---\n${lines.joinToString("\n")}"
        }
        val memFile = File(filesDir, "guest/run/mem-pressure.log")
        if (memFile.isFile) {
            val memText = memFile.readText(Charsets.UTF_8).trim()
            if (memText.isNotEmpty()) parts += "--- Memory Pressure Snapshot ---\n${memText.takeLast(1_000)}"
        }
        val sigsysFile = File(filesDir, "guest/run/native-sigsys-fallback.log")
        if (sigsysFile.isFile) {
            val sigText = sigsysFile.readText(Charsets.UTF_8).trim()
            if (sigText.isNotEmpty()) parts += "--- Native VFS SIGSYS Fallback ---\n${sigText.takeLast(600)}"
        }
        val combined = parts.joinToString("\n\n")
        if (combined.length <= MAX_STDERR_CHARS) combined else combined.takeLast(MAX_STDERR_CHARS)
    }.getOrDefault("")

    fun readRecentGuestStderr(context: Context): String = readRecentGuestDiagnostics(context.filesDir)

    fun buildExceptionReport(
        context: Context,
        processName: String,
        threadName: String,
        throwable: Throwable,
        isRuntimeProcess: Boolean,
        nowMs: Long = System.currentTimeMillis(),
    ): CrashReportData {
        val stack = Log.getStackTraceString(throwable).take(MAX_STACK_CHARS)
        val kind = if (isRuntimeProcess) KIND_RUNTIME_EXCEPTION else KIND_MAIN_EXCEPTION
        val title = if (isRuntimeProcess) uiText(R.string.files_game_exception) else uiText(R.string.files_lunet_exception)
        val summary = "${throwable.javaClass.simpleName}: ${throwable.message ?: uiText(R.string.app_no_error_details)}"
        val stderr = if (isRuntimeProcess) readRecentGuestStderr(context) else ""
        return CrashReportData(
            timestampMs = nowMs,
            process = processName,
            thread = threadName,
            kind = kind,
            title = title,
            summary = summary,
            stackTrace = stack,
            guestStderrTail = stderr,
        )
    }

    fun writePending(context: Context, report: CrashReportData): File? = runCatching {
        val out = pendingFile(context)
        out.parentFile?.mkdirs()
        val tmp = File(out.parentFile, "${out.name}.tmp")
        tmp.writeText(report.toJsonString(), Charsets.UTF_8)
        if (!tmp.renameTo(out)) {
            out.writeText(report.toJsonString(), Charsets.UTF_8)
            tmp.delete()
        }
        out
    }.getOrNull()

    fun readPending(context: Context): CrashReportData? = runCatching {
        val f = pendingFile(context)
        if (!f.isFile) return@runCatching null
        CrashReportData.fromJsonString(f.readText(Charsets.UTF_8))
    }.getOrNull()

    fun acknowledge(context: Context, timestampMs: Long) {
        runCatching {
            val prev = readLastAckMs(context)
            if (timestampMs > prev) {
                val f = ackFile(context)
                f.parentFile?.mkdirs()
                val tmp = File(f.parentFile, "${f.name}.tmp")
                tmp.writeText(timestampMs.toString(), Charsets.UTF_8)
                if (!tmp.renameTo(f)) {
                    f.writeText(timestampMs.toString(), Charsets.UTF_8)
                    tmp.delete()
                }
            }
            val pending = pendingFile(context)
            if (pending.isFile) {
                val cur = CrashReportData.fromJsonString(pending.readText(Charsets.UTF_8))
                if (cur == null || cur.timestampMs <= timestampMs) {
                    pending.delete()
                }
            }
        }
    }

    /**
     * Persists [report] and opens [CrashReportActivity] in the isolated `:crash` process.
     * Returns true if the Activity launch was handed to AMS cleanly.
     */
    fun recordAndLaunchViewer(context: Context, report: CrashReportData): Boolean {
        val saved = writePending(context, report)
        val nowMs = report.timestampMs.takeIf { it > 0L } ?: System.currentTimeMillis()
        val lastLaunchMs = readLastLaunchMs(context)
        if (!shouldLaunchViewer(nowMs, lastLaunchMs)) {
            Log.w(TAG, "skipping crash viewer launch due to 3s crash-loop guard")
            return false
        }
        writeLastLaunchMs(context, nowMs)
        return runCatching {
            val intent = Intent(context, CrashReportActivity::class.java).apply {
                addFlags(
                    Intent.FLAG_ACTIVITY_NEW_TASK or
                        Intent.FLAG_ACTIVITY_CLEAR_TASK or
                        Intent.FLAG_ACTIVITY_NO_ANIMATION,
                )
                putExtra(CrashReportActivity.EXTRA_REPORT_JSON, report.toJsonString())
                if (saved != null) putExtra(CrashReportActivity.EXTRA_REPORT_PATH, saved.absolutePath)
            }
            context.startActivity(intent)
            true
        }.onFailure { err ->
            Log.e(TAG, "failed to start CrashReportActivity", err)
        }.getOrDefault(false)
    }

    /**
     * Called on [MainActivity.onResume] (background thread) to catch native crashes (`SIGSEGV` /
     * `SIGABRT`), Rust panics written to `runtime-last-crash.txt`, or OS-recorded `ANR`s that
     * bypassed Java's `UncaughtExceptionHandler` and returned the user to Home.
     */
    fun findUnacknowledgedCrash(context: Context, nowMs: Long = System.currentTimeMillis()): CrashReportData? {
        val lastAckMs = readLastAckMs(context)

        // 1. Pending structured report not yet acknowledged (e.g. written right before kill).
        readPending(context)?.let { pending ->
            if (pending.timestampMs > lastAckMs) return pending
        }

        // 2. Runtime crash text file (written by Rust panic hook or :runtime crash recorder).
        val rtFile = runtimeCrashFile(context)
        if (rtFile.isFile) {
            val ts = parseTimestampFromRuntimeFile(rtFile) ?: rtFile.lastModified()
            if (ts > lastAckMs && nowMs >= ts && (nowMs - ts) <= RECENT_EXIT_WINDOW_MS) {
                val body = runCatching { rtFile.readText(Charsets.UTF_8).take(MAX_STACK_CHARS) }.getOrDefault("")
                val isPanic = body.contains("rust_panic", ignoreCase = true) || body.contains("panicked at")
                return CrashReportData(
                    timestampMs = ts,
                    process = "${context.packageName}:runtime",
                    thread = if (isPanic) "lunet-guest (Rust)" else "runtime",
                    kind = if (isPanic) KIND_RUST_PANIC else KIND_RUNTIME_EXCEPTION,
                    title = if (isPanic) uiText(R.string.files_rust_panic) else uiText(R.string.files_runtime_exception),
                    summary = body.lineSequence().firstOrNull {
                        it.startsWith("message=") || it.contains("Exception") || it.contains("Error") || it.contains("panicked")
                    } ?: uiText(R.string.files_runtime_exit),
                    stackTrace = body,
                    guestStderrTail = readRecentGuestStderr(context),
                )
            }
        }

        // 3. OS ApplicationExitInfo for native crash / crash / ANR (API 30+).
        if (Build.VERSION.SDK_INT >= 30) {
            val manager = context.getSystemService(ActivityManager::class.java) ?: return null
            val exits = runCatching {
                manager.getHistoricalProcessExitReasons(context.packageName, 0, 16).map { e ->
                    AndroidExitDiagnostics.RecordedExit(e.timestamp, e.reason, e.status, e.description.orEmpty(), e.importance)
                }
            }.getOrDefault(emptyList())
            val hit = pickRecentCrashExit(exits, lastAckMs, nowMs) ?: return null
            val (kind, title) = when (hit.reason) {
                ApplicationExitInfo.REASON_CRASH_NATIVE -> KIND_NATIVE_CRASH to uiText(R.string.files_native_crash)
                ApplicationExitInfo.REASON_ANR -> KIND_ANR to uiText(R.string.files_anr)
                ApplicationExitInfo.REASON_LOW_MEMORY -> KIND_LOW_MEMORY to uiText(R.string.files_low_memory)
                ApplicationExitInfo.REASON_EXCESSIVE_RESOURCE_USAGE -> KIND_EXCESSIVE_RESOURCE to uiText(R.string.files_limit)
                else -> KIND_RUNTIME_EXCEPTION to uiText(R.string.files_process_exit)
            }
            val desc = hit.description.ifBlank { "exitStatus=${hit.status}, reason=${hit.reason}" }
            val reasonTag = when (hit.reason) {
                ApplicationExitInfo.REASON_LOW_MEMORY -> "REASON_LOW_MEMORY"
                ApplicationExitInfo.REASON_EXCESSIVE_RESOURCE_USAGE -> "REASON_EXCESSIVE_RESOURCE_USAGE"
                ApplicationExitInfo.REASON_CRASH_NATIVE -> "REASON_CRASH_NATIVE"
                ApplicationExitInfo.REASON_ANR -> "REASON_ANR"
                else -> "REASON_CRASH"
            }
            return CrashReportData(
                timestampMs = hit.timestamp,
                process = context.packageName,
                thread = "os-exit-info",
                kind = kind,
                title = title,
                summary = desc.take(300),
                stackTrace = "ApplicationExitInfo\nreason=${hit.reason} ($reasonTag / $kind)\nstatus=${hit.status}\nimportance=${hit.importance}\ndescription=$desc",
                guestStderrTail = readRecentGuestStderr(context),
            )
        }
        return null
    }

    private fun parseTimestampFromRuntimeFile(file: File): Long? = runCatching {
        file.useLines { lines ->
            lines.firstOrNull { it.startsWith("timestampMs=") }
                ?.substringAfter("timestampMs=")
                ?.trim()
                ?.toLongOrNull()
        }
    }.getOrNull()

    private fun readLastAckMs(context: Context): Long = runCatching {
        val f = ackFile(context)
        if (f.isFile) f.readText(Charsets.UTF_8).trim().toLongOrNull() ?: 0L else 0L
    }.getOrDefault(0L)

    private fun readLastLaunchMs(context: Context): Long = runCatching {
        val f = guardFile(context)
        if (f.isFile) f.readText(Charsets.UTF_8).trim().toLongOrNull() ?: 0L else 0L
    }.getOrDefault(0L)

    private fun writeLastLaunchMs(context: Context, nowMs: Long) {
        runCatching {
            val f = guardFile(context)
            f.parentFile?.mkdirs()
            val tmp = File(f.parentFile, "${f.name}.tmp")
            tmp.writeText(nowMs.toString(), Charsets.UTF_8)
            if (!tmp.renameTo(f)) {
                f.writeText(nowMs.toString(), Charsets.UTF_8)
                tmp.delete()
            }
        }
    }
}
