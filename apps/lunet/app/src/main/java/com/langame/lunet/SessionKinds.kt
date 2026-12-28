package com.langame.lunet

import android.content.Context

/**
 * Type of the last Linux session that started (`steam`, `vkcube`, …), so an archived session log
 * can say which kind of session ended ([SessionLog.kind]). Written by
 * [LunetDiagnostics.sessionStarted] (the session owner's hook); without that hook every kind stays
 * unknown and only Steam-specific end reasons count as Steam ([SteamRefetchPolicy]).
 */
internal object SessionKinds {
    const val PREFS = "diagnostics-session-kind"

    fun started(context: Context, kind: String, atMs: Long) {
        context.getSharedPreferences(PREFS, Context.MODE_PRIVATE).edit()
            .putString("kind", kind).putLong("startedAtMs", atMs).apply()
    }

    /** Kind of the session that ended at [endedAtMs]: the last start not after that end. */
    fun at(context: Context, endedAtMs: Long): String? {
        val prefs = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
        return pick(prefs.getString("kind", null), prefs.getLong("startedAtMs", 0), endedAtMs)
    }

    fun pick(kind: String?, startedAtMs: Long, endedAtMs: Long): String? =
        kind?.takeIf { startedAtMs in 1..endedAtMs }

    /** Wall-clock start of the session that ended at [endedAtMs], when known. */
    fun startedAtMs(context: Context, endedAtMs: Long): Long? {
        val started = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE).getLong("startedAtMs", 0)
        return recordedStart(started, endedAtMs)
    }

    fun recordedStart(startedAtMs: Long, endedAtMs: Long): Long? =
        startedAtMs.takeIf { it in 1..endedAtMs }
}
