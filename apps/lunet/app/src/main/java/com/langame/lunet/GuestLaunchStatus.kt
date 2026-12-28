package com.langame.lunet

/**
 * The native session reports launch errors either immediately through [Refused]
 * or later through [LinuxSessionService.status]. See `crates/lunet-core/src/launch_status.rs`.
 *
 * - `first_present=1`: the first guest buffer reached the Surface ([firstPresent]); sticky.
 * - `launch_error=<code>`: why the session failed ([Failure.code]).
 * - `exit_signal=<n>`: only with `launch_error=steam_client_crashed`, the signal that killed the
 *   Steam client (11 = SIGSEGV) ([exitSignal]).
 * - `usable_present=0|1`: a present's buffer reached the Steam watchdog's usable size (>= 640x360
 *   and >= half the Surface); sticky ([usablePresent]; null when native does not send it).
 * - `launch_suggest=steam_client`: offer 「在 Steam 中启动」 ([Failure.suggestSteamClient]).
 * - `launch_hint=steam_api`: a direct launch next to `steam_api*.dll` ([steamApiHint]).
 * - `session_kind=<kind>`: the session type, lowercase ([sessionKind]; `desktop` = [DESKTOP_KIND]).
 * - `session_end=<reason>`: how a desktop session ended ([sessionEnd]); never on other types.
 *
 * Tokens are taken by key, not position: other `snake_case=value` fields (e.g. surface fields)
 * may sit anywhere in the run and any token may be missing.
 *
 * Native always writes `first_present=` before the free-form status, so only the token run that
 * starts at its first occurrence is read: text in the status or the guest's stderr tail can never
 * pose as a token.
 */
internal object GuestLaunchStatus {
    data class Failure(val code: String, val suggestSteamClient: Boolean, val detail: String)

    class Refused(val failure: Failure, cause: IllegalStateException) : IllegalStateException(failure.detail, cause)

    fun classifyStartFailure(error: IllegalStateException): IllegalStateException =
        parseStartFailure(error.message)?.let { Refused(it, error) } ?: error

    data class Fallback(val kind: String, val detail: String)

    /** Read the native fallback field once. The free-form stderr tail may also contain token text. */
    fun fallback(status: String?): Fallback? {
        if (status == null) return null
        val marker = status.indexOf("fallback=")
        if (marker < 0 || !status.startsWith("fallback=Some(", marker)) return null
        val start = marker + "fallback=Some(".length
        val end = status.indexOf(')', start)
        if (end <= start) return null
        val kind = status.substring(start, end)
        val detail = status.substringAfter(" fallback ", kind)
        val lines = detail.lineSequence().map(String::trim).filter(String::isNotEmpty).toList()
        val excerpt = (lines.take(1) + lines.drop(1).takeLast(4)).joinToString("\n")
        return Fallback(kind, excerpt)
    }

    const val DESKTOP_KIND = "desktop"

    /** `launch_error=` when a Steam session never produced a usable present. */
    const val STEAM_PRESENT_UNAVAILABLE = "steam_present_unavailable"

    /** `launch_error=` when the running Steam client died from a signal ([exitSignal]). */
    const val STEAM_CLIENT_CRASHED = "steam_client_crashed"

    /**
     * `launch_error=` of a Steam direct launch that exited before its first present: the game
     * ships `steam_api*.dll` and the Steamworks bridge (lsteamclient) was missing. Always with
     * `launch_suggest=steam_client`. The launch is not refused up front.
     */
    const val STEAMWORKS_BRIDGE_MISSING = "steamworks_bridge_missing"

    /** `launch_error=` when `hostGamesDir` / `hostEpicDir` is outside the allowed app library roots. */
    const val LIBRARY_DIR_NOT_ALLOWED = "library_dir_not_allowed"

    /** `launch_error=` when a game on an external volume is no longer reachable (card unplugged). */
    const val GAME_VOLUME_UNAVAILABLE = "game_volume_unavailable"
    const val REPEATED_STEAM_DIRECT_EXIT = "repeated_steam_direct_exit"

    /**
     * Every `LaunchError::code` of `crates/lunet-core/src/launch_status.rs` (`LaunchError::ALL`),
     * in the same order. Kept in lockstep by [GuestLaunchStatusTest.rustAllCodesMatchKotlinTable].
     */
    val CODES: List<String> = listOf(
        "app_not_installed",
        "install_incomplete",
        "manifest_invalid",
        "install_dir_missing",
        "exe_not_found",
        "anti_cheat",
        "exe_not_windows",
        "exe_arch_unsupported",
        "wine_missing",
        "wine_arch_missing",
        "steam_client_required",
        "exited_before_first_present",
        "no_first_present",
        "components_invalid",
        "spawn_failed",
        "presentation_lost",
        "steam_missing",
        "x86_launch_failed",
        "launcher_required",
        "desktop_not_installed",
        "desktop_exited",
        "space_insufficient",
        STEAM_PRESENT_UNAVAILABLE,
        "title_shadowed",
        STEAM_CLIENT_CRASHED,
        STEAMWORKS_BRIDGE_MISSING,
        LIBRARY_DIR_NOT_ALLOWED,
        GAME_VOLUME_UNAVAILABLE,
        REPEATED_STEAM_DIRECT_EXIT,
    )

    /** A token key; the run ends at the first word that is not `snake_case_key=value`. */
    private val KEY = Regex("[a-z][a-z0-9_]*")
    private val START = Regex("""(?:^|\s)(first_present=)""")

    fun firstPresent(status: String?): Boolean = tokens(status)["first_present"] == "1"

    /** Same packed window pixels as movePointer. The guest may draw its own cursor. */
    data class Cursor(val seat: Long, val hidden: Boolean)

    fun cursor(status: String?): Cursor? {
        val fields = tokens(status)
        val seat = fields["cursor_seat"]?.toLongOrNull()?.takeIf { it >= 0 } ?: return null
        return Cursor(seat, fields["cursor_hidden"] == "1")
    }

    /** Milliseconds from guest spawn to [firstPresent], or null. */
    fun firstPresentMs(status: String?): Long? = tokens(status)["first_present_ms"]?.toLongOrNull()

    /** Signal number from `exit_signal=` (with [STEAM_CLIENT_CRASHED]), or null. */
    fun exitSignal(status: String?): Int? = tokens(status)["exit_signal"]?.toIntOrNull()

    /**
     * `usable_present=`: true once a present was usable by the Steam watchdog's rule, false before;
     * null when the token is missing (older native, or no session), so callers keep their old path.
     */
    fun usablePresent(status: String?): Boolean? = when (tokens(status)["usable_present"]) {
        "1" -> true
        "0" -> false
        else -> null
    }

    fun steamApiHint(status: String?): Boolean = tokens(status)["launch_hint"] == "steam_api"

    /** Session type from `session_kind=` (`desktop`, `steam`, `vkcube`, `d3d11`, `wineapp`, …), or null. */
    fun sessionKind(status: String?): String? = tokens(status)["session_kind"]

    /**
     * How a desktop session ended, or null while it runs and for every other session type: the end
     * only counts together with `session_kind=desktop`, so a Steam session never takes this branch.
     */
    fun sessionEnd(status: String?): DesktopSessionEnd? {
        val tokens = tokens(status)
        if (tokens["session_kind"] != DESKTOP_KIND) return null
        val code = tokens["session_end"] ?: return null
        return DesktopSessionEnd.entries.firstOrNull { it.code == code }
    }

    /** The session's failure from its status line, or null while it has not failed. */
    fun failure(status: String?): Failure? {
        val tokens = tokens(status)
        val code = tokens["launch_error"] ?: return null
        return Failure(code, tokens["launch_suggest"] == "steam_client", "")
    }

    /**
     * A refused [PlaySessionNative.start]: `launch_error=<code>[ launch_suggest=steam_client] <detail>`.
     * Null for a message without the prefix (unclassified start failure).
     */
    fun parseStartFailure(message: String?): Failure? {
        if (message == null || !message.startsWith("launch_error=")) return null
        var rest: String = message
        var code: String? = null
        var suggest = false
        while (true) {
            val end = rest.indexOf(' ').let { if (it < 0) rest.length else it }
            val word = rest.substring(0, end)
            when {
                word.startsWith("launch_error=") -> code = word.removePrefix("launch_error=")
                word == "launch_suggest=steam_client" -> suggest = true
                else -> break
            }
            rest = rest.substring(end).trimStart(' ')
        }
        val parsed = code?.takeIf { it.isNotEmpty() } ?: return null
        return Failure(parsed, suggest, rest)
    }

    private fun tokens(status: String?): Map<String, String> {
        if (status == null) return emptyMap()
        val start = START.find(status)?.groups?.get(1)?.range?.first ?: return emptyMap()
        val out = HashMap<String, String>()
        for (word in status.substring(start).split(' ', '\n')) {
            val eq = word.indexOf('=')
            if (eq <= 0) break
            val key = word.substring(0, eq)
            if (!KEY.matches(key)) break
            out.putIfAbsent(key, word.substring(eq + 1))
        }
        return out
    }
}
