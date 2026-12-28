package com.langame.lunet

import java.io.OutputStream
import java.time.Instant
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import java.util.zip.ZipEntry
import java.util.zip.ZipOutputStream

/**
 * Layout of the user-shared diagnostic ZIP. Pure JVM code: the caller supplies the redacted report
 * body and its log excerpts, so nothing here reads private storage or decides what is redacted.
 */
internal object DiagnosticPackage {
    /** Cache subdirectory served read-only by [DiagnosticShareProvider]; holds at most one file. */
    const val SHARE_DIRECTORY = "diagnostic-share"
    const val MIME_TYPE = "application/zip"
    val FILE_NAME = Regex("lunet-diagnostics-\\d{8}-\\d{6}\\.zip")

    private val SESSION = Regex("\"sessionId\"\\s*:\\s*\"([0-9a-fA-F-]{36})\"")
    private val CATEGORY = Regex("[a-z0-9_]{1,32}")
    private val STAMP = DateTimeFormatter.ofPattern("yyyyMMdd-HHmmss")
    private val READABLE = DateTimeFormatter.ofPattern("yyyy-MM-dd HH:mm:ss xxx")

    fun fileName(createdAtUnixMs: Long, zone: ZoneId): String =
        "lunet-diagnostics-${STAMP.format(Instant.ofEpochMilli(createdAtUnixMs).atZone(zone))}.zip"

    /** Log lines are JSON envelopes from the shared log worker; unparseable lines stay together. */
    fun sessionOf(line: String): String = SESSION.find(line)?.groupValues?.get(1)?.lowercase() ?: "unknown"

    /** Log categories of the native report, in package order; [LINUX_SESSIONS] is the app's archive. */
    val LOG_CATEGORIES = listOf("application", "startup", "crash")
    const val LINUX_SESSIONS = "linux_session"
    val ALL_CATEGORIES: Set<String> = (LOG_CATEGORIES + LINUX_SESSIONS).toSet()

    /** A package prepared for sharing is kept this long, then removed by [stale]. */
    const val SHARE_TTL_MS = 10L * 60 * 1000

    /**
     * Ordered entries: guide, full redacted report, one directory per application session, then
     * the archived Linux sessions. [include] selects log categories (null: all); a category left
     * out is also absent from the caller's report.json (see [LunetDiagnostics.preparePackage]).
     */
    fun entries(reportJson: String, logs: List<Pair<String, List<String>>>, createdAtUnixMs: Long,
        zone: ZoneId, include: Set<String>? = null,
        linuxSessions: List<Pair<String, List<Pair<String, String>>>> = emptyList()): List<Pair<String, String>> {
        val sessions = LinkedHashMap<String, LinkedHashMap<String, MutableList<String>>>()
        for ((category, lines) in logs) {
            if (include != null && category !in include) continue
            val safeCategory = if (CATEGORY.matches(category)) category else "other"
            for (line in lines) {
                sessions.getOrPut(sessionOf(line)) { LinkedHashMap() }
                    .getOrPut(safeCategory) { mutableListOf() }.add(line)
            }
        }
        val linux = if (include == null || LINUX_SESSIONS in include) linuxSessions.filter { SESSION_LOG_ID.matches(it.first) } else emptyList()
        val result = mutableListOf("README.txt" to guide(createdAtUnixMs, zone, sessions.size, include, linux.size),
            "report.json" to reportJson)
        sessions.forEach { (session, categories) ->
            categories.forEach { (category, lines) ->
                result += "sessions/$session/$category.log" to lines.joinToString("\n", postfix = "\n")
            }
        }
        linux.forEach { (id, files) ->
            files.filter { SESSION_FILE.matches(it.first) }.forEach { (name, body) -> result += "linux-sessions/$id/$name" to body }
        }
        return result
    }

    /** One archived Linux session on its own: guide and that session's files. */
    fun sessionEntries(id: String, files: List<Pair<String, String>>, reason: String, createdAtUnixMs: Long,
        zone: ZoneId): List<Pair<String, String>> {
        require(SESSION_LOG_ID.matches(id)) { "session log id" }
        return listOf("README.txt" to sessionGuide(createdAtUnixMs, zone, id, reason)) +
            files.filter { SESSION_FILE.matches(it.first) }.map { (name, body) -> "linux-sessions/$id/$name" to body }
    }

    /** Second redaction layer: every body except the app's own guide goes through [DiagnosticRedaction]. */
    fun redacted(entries: List<Pair<String, String>>): List<Pair<String, String>> =
        entries.map { (name, body) -> name to if (name == "README.txt") body else DiagnosticRedaction.redact(body) }

    /** Names of prepared packages (and leftovers) older than [SHARE_TTL_MS]; [files] are `name to lastModified`. */
    fun stale(files: List<Pair<String, Long>>, nowMs: Long): List<String> =
        files.filter { nowMs - it.second >= SHARE_TTL_MS }.map { it.first }

    fun write(entries: List<Pair<String, String>>, output: OutputStream) {
        ZipOutputStream(output).use { zip ->
            for ((name, body) in entries) {
                zip.putNextEntry(ZipEntry(name))
                zip.write(body.toByteArray(Charsets.UTF_8))
                zip.closeEntry()
            }
        }
    }

    private val SESSION_LOG_ID = Regex("\\d{13}")
    private val SESSION_FILE = Regex("[a-z-]{1,32}\\.log")

    fun categoryLabel(category: String) = when (category) {
        "application" -> uiText(R.string.diag_application_logs)
        "startup" -> uiText(R.string.diag_startup_logs)
        "crash" -> uiText(R.string.diag_crash_logs)
        LINUX_SESSIONS -> uiText(R.string.diag_linux_logs)
        else -> category
    }

    private fun guide(createdAtUnixMs: Long, zone: ZoneId, sessions: Int, include: Set<String>? = null, linuxSessions: Int = 0): String {
        val left = if (include == null) emptyList() else (LOG_CATEGORIES + LINUX_SESSIONS).filter { it !in include }
        val chosen = if (left.isEmpty()) "" else uiText(R.string.diag_omitted, left.joinToString(uiText(R.string.diag_list_separator)) { categoryLabel(it) })
        val linux = if (linuxSessions > 0) uiQuantity(R.plurals.diag_linux_guide, linuxSessions, linuxSessions) else ""
        return baseGuide(createdAtUnixMs, zone, sessions) + linux + chosen
    }

    private fun sessionGuide(createdAtUnixMs: Long, zone: ZoneId, id: String, reason: String) =
        uiText(R.string.diag_session_guide,
            READABLE.format(Instant.ofEpochMilli(createdAtUnixMs).atZone(zone)),
            READABLE.format(Instant.ofEpochMilli(id.toLong()).atZone(zone)), reason)

    private fun baseGuide(createdAtUnixMs: Long, zone: ZoneId, sessions: Int) =
        uiText(R.string.diag_base_guide, READABLE.format(Instant.ofEpochMilli(createdAtUnixMs).atZone(zone)), sessions)
}
