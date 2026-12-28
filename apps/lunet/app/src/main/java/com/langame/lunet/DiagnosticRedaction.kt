package com.langame.lunet

/**
 * Second redaction pass of the app. The native outbox already redacts when a record is written
 * and again whenever a report is read; this pass runs once more on every text that goes into a
 * shared or saved package, and at write time on the Linux session logs the app archives itself
 * ([DiagnosticSessionLogs]). Rules are the app's own; they only ever replace, never add text, and
 * applying them twice gives the same result.
 *
 * Replaced: credential headers, bearer tokens, JWTs, secrets in `key=value` / `"key":"value"`
 * form, credentials inside URLs, e-mail addresses, MAC addresses, non-loopback IP addresses,
 * Steam IDs, and paths that name a person or the device's shared storage. Kept: component
 * hashes, session UUIDs (random per app start), guest-internal paths.
 */
internal object DiagnosticRedaction {
    const val REDACTED = "[REDACTED]"
    const val PATH = "[PATH]"
    const val EMAIL = "[EMAIL]"
    const val ADDRESS = "[IP]"
    const val MAC = "[MAC]"

    private const val SECRET_KEYS =
        "authorization|cookie|access_?token|refresh_?token|auth_?token|id_?token|token|secret|password|passwd|" +
            "private_?key|api_?key|session_?key|login_?key|credential|account_?id|steam_?id(?:64)?"

    private class Rule(val pattern: Regex, val replace: (MatchResult) -> String)

    private val rules = listOf(
        Rule(Regex("(?im)((?:^|[\\s;\"'])(?:authorization|proxy-authorization|cookie|set-cookie)[\"']?\\s*[:=]\\s*)[^\\r\\n]+")) {
            it.groupValues[1] + REDACTED
        },
        Rule(Regex("(?i)\\bbearer\\s+(?!\\[REDACTED\\])[a-z0-9._~+/=-]+")) { "Bearer $REDACTED" },
        Rule(Regex("\\beyJ[a-zA-Z0-9_-]{8,}\\.[a-zA-Z0-9_-]{8,}\\.[a-zA-Z0-9_-]{8,}")) { REDACTED },
        Rule(Regex("(?i)(\\b[a-z][a-z0-9+.-]*://)(?!\\[REDACTED\\]@)[^\\s/\"'<>@]+@")) { it.groupValues[1] + REDACTED + "@" },
        Rule(Regex("(?i)([\"']?\\b(?:[a-z0-9]+[_-])*(?:$SECRET_KEYS)\\b[\"']?\\s*[:=]\\s*)(\"(?:\\\\.|[^\"\\\\])*\"|'[^']*'|[^\\s,\"'};&]+)")) {
            val value = it.groupValues[2]
            it.groupValues[1] + when {
                value.startsWith("\"") -> "\"$REDACTED\""
                value.startsWith("'") -> "'$REDACTED'"
                else -> REDACTED
            }
        },
        Rule(Regex("[A-Za-z0-9._%+-]+@[A-Za-z0-9-]+(?:\\.[A-Za-z0-9-]+)*\\.[A-Za-z]{2,}")) { EMAIL },
        Rule(Regex("(?i)\\b[0-9a-f]{2}(?::[0-9a-f]{2}){5}\\b")) { MAC },
        Rule(Regex("(?<![\\w.])(?:(?:25[0-5]|2[0-4]\\d|1\\d\\d|[1-9]?\\d)\\.){3}(?:25[0-5]|2[0-4]\\d|1\\d\\d|[1-9]?\\d)(?![\\w.])")) {
            if (it.value.startsWith("127.") || it.value == "0.0.0.0") it.value else ADDRESS
        },
        Rule(Regex("(?i)(?<![\\w:])(?:[0-9a-f]{1,4}:){4,7}[0-9a-f]{1,4}(?![\\w:])")) { ADDRESS },
        Rule(Regex("\\b7656119\\d{10}\\b")) { REDACTED },
        Rule(Regex("(?i)\\bSTEAM_[0-5]:[01]:\\d+\\b")) { REDACTED },
        Rule(Regex("(?:/storage/emulated/\\d+|/storage/[0-9A-F]{4}-[0-9A-F]{4}|/sdcard|/mnt/media_rw/[^/\\s\"']+|" +
            "/data/user(?:_de)?/\\d+/[^/\\s\"']+|/data/data/[^/\\s\"']+|/home/[^/\\s\"']+|/Users/[^/\\s\"']+)(?:/[^\\s\"']*)?")) { PATH },
        Rule(Regex("(?i)\\b[a-z]:\\\\(?:users|documents and settings)\\\\[^\\s\"']+")) { PATH },
    )

    fun redact(text: String): String = rules.fold(text) { current, rule -> rule.pattern.replace(current, rule.replace) }

    fun redactLines(lines: List<String>): List<String> = lines.map(::redact)
}
