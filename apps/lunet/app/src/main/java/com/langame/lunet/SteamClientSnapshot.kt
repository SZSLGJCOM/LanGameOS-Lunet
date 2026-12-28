package com.langame.lunet

import java.io.File
import org.json.JSONObject

/**
 * Read-only metadata from one app-owned Steam root. Read off the UI thread. A local
 * profile can survive logout, and a partial install can survive cancellation or exit.
 * Only Steam knows its current session, entitlements and actual transfer activity.
 */
internal class SteamClientSnapshot private constructor(
    val account: Account?,
    val games: List<SteamGame>,
    val downloads: List<Download>,
    val recentUnavailable: Boolean,
) {
    data class Account(val steamId64: String, val personaName: String?) {
        override fun toString() = "Account([redacted])"
    }

    enum class Phase { Pending, Downloading, Staging }

    data class Download(
        val appId: String,
        val name: String,
        val installed: Boolean,
        val phase: Phase,
        val done: Long?,
        val total: Long?,
    ) {
        // Steam still needs to finalize the installation when the last byte arrives.
        val percent: Int? = if (done != null && total != null && done in 0 until total) {
            (done * 100.0 / total).toInt().coerceAtMost(99)
        } else null
    }

    companion object {
        fun from(dir: File, data: JSONObject): SteamClientSnapshot {
            val account = data.optJSONObject("account")?.let {
                Account(it.getString("steamId64"), if (it.isNull("personaName")) null else it.getString("personaName"))
            }
            val installed = data.getJSONArray("games")
            val games = List(installed.length()) { index ->
                val game = installed.getJSONObject(index)
                SteamGame(
                    appId = game.getString("id"), title = game.getString("title"),
                    lastUpdatedSeconds = game.getLong("lastUpdatedSeconds"),
                    lastLaunchedMillis = game.optLong("lastLaunched"),
                    localCoverPath = if (game.isNull("cover")) null else game.getString("cover"),
                    steamDir = dir.absolutePath,
                )
            }
            val transfers = data.getJSONArray("transfers")
            val downloads = List(transfers.length()) { index ->
                val row = transfers.getJSONObject(index)
                Download(
                    row.getString("id"), row.getString("name"), row.getBoolean("installed"),
                    Phase.valueOf(row.getString("phase")),
                    if (row.isNull("done")) null else row.getLong("done"),
                    if (row.isNull("total")) null else row.getLong("total"),
                )
            }.sortedBy { it.name.lowercase() }
            return SteamClientSnapshot(account, games, downloads, data.getBoolean("recentUnavailable"))
        }
    }
}
