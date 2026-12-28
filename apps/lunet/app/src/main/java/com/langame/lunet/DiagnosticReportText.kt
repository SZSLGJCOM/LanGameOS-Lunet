package com.langame.lunet

import java.time.Instant
import java.time.ZoneId
import java.time.format.DateTimeFormatter

/** One local report as listed by the native outbox (newest first). */
internal data class LocalDiagnosticReport(
    val id: String,
    val createdAtUnixMs: Long,
    val category: String,
    val sizeBytes: Long,
)

internal data class LocalDiagnosticReports(
    val reports: List<LocalDiagnosticReport>,
    val maxReports: Int,
    val retentionDays: Int,
)

/** User-facing wording for the diagnostics page; kept free of Android types for unit tests. */
internal object DiagnosticReportText {
    /** Long reports stay complete in the shared file; the on-screen preview is bounded. */
    const val PREVIEW_CHARACTERS = 60_000
    private val timeFormat get() = DateTimeFormatter.ofPattern(uiText(R.string.diag_time), uiLocale)

    fun title(category: String): String = when (category) {
        "device_report" -> uiText(R.string.diag_manual_package)
        "application_error" -> uiText(R.string.diag_app_error)
        "rust_panic" -> uiText(R.string.diag_component_error)
        "native_crash" -> uiText(R.string.diag_native_crash)
        "hang" -> uiText(R.string.diag_app_hang)
        "webview_failure" -> uiText(R.string.diag_webview_error)
        "user_feedback" -> uiText(R.string.diag_feedback)
        else -> uiText(R.string.diag_record)
    }

    fun description(report: LocalDiagnosticReport, zone: ZoneId): String =
        "${time(report.createdAtUnixMs, zone)} · ${size(report.sizeBytes)}"

    fun time(unixMs: Long, zone: ZoneId): String = timeFormat.format(Instant.ofEpochMilli(unixMs).atZone(zone))

    fun size(bytes: Long): String = when {
        bytes < 1024 -> "$bytes B"
        else -> String.format(uiLocale, "%.1f KB", bytes / 1024.0)
    }

    fun section(count: Int, max: Int) = uiText(R.string.diag_reports, count, max)

    fun retention(max: Int, days: Int) =
        uiText(R.string.diag_retention, max, days)

    /** No telemetry: nothing leaves the device unless the user shares or saves it. */
    val PRIVACY: String get() = uiText(R.string.diag_privacy)

    /** Short title of an archived Linux session from its end reason. */
    fun sessionTitle(reason: String): String =
        DiagnosticTriage.sessionEnd(reason)?.let { "${it.kind.label} · ${it.reason}" } ?: uiText(R.string.diag_normal_end)

    fun sessionDescription(log: SessionLog, zone: ZoneId): String = uiText(R.string.diag_session_end, time(log.endedAtMs, zone), size(log.sizeBytes))

    fun sessionSection(count: Int, keep: Int) = uiText(R.string.diag_sessions, count, keep)

    /** Retention as the user set it; report age limit comes from the native outbox. */
    fun keepLine(reportKeep: Int, sessionKeep: Int, days: Int) =
        uiText(R.string.diag_limits, reportKeep, sessionKeep, days)

    fun preview(body: String): String =
        if (body.length <= PREVIEW_CHARACTERS) body
        else body.substring(0, PREVIEW_CHARACTERS) + uiText(R.string.diag_preview_limit, PREVIEW_CHARACTERS)
}
