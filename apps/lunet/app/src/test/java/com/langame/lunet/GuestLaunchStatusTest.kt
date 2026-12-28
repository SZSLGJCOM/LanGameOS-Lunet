package com.langame.lunet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class GuestLaunchStatusTest {
    @Test
    fun guestCursorComesOnlyFromTheSessionTokens() {
        val seat = (1304L shl 32) or 600L
        val cursor = "cursor_seat=$seat cursor_hidden=1"
        assertEquals(GuestLaunchStatus.Cursor(seat, true),
            GuestLaunchStatus.cursor("first_present=1 recovery_surface=in_session $cursor running"))
        assertEquals(GuestLaunchStatus.Cursor(0, false),
            GuestLaunchStatus.cursor("first_present=1 cursor_seat=0 cursor_hidden=0 running"))
        assertNull(GuestLaunchStatus.cursor("first_present=1 running $cursor"))
        assertNull(GuestLaunchStatus.cursor("first_present=0 cursor_seat=${Long.MIN_VALUE}"))
    }

    @Test
    fun firstPresentIsReadFromTheLeadingTokens() {
        val starting = "id=7 route=Local state=Preparing fallback=None first_present=0 starting compositor"
        assertFalse(GuestLaunchStatus.firstPresent(starting))
        assertNull(GuestLaunchStatus.firstPresentMs(starting))
        val running = "id=7 route=Local state=Running fallback=None first_present=1 first_present_ms=4120 " +
            "running frames=3 dmabuf=0 guest_commits=2"
        assertTrue(GuestLaunchStatus.firstPresent(running))
        assertEquals(4120L, GuestLaunchStatus.firstPresentMs(running))
        assertNull(GuestLaunchStatus.failure(running))
        assertFalse(GuestLaunchStatus.firstPresent(null))
        assertFalse(GuestLaunchStatus.firstPresent("未启动"))
    }

    @Test
    fun failureCarriesCodeAndSteamSuggestion() {
        val status = "id=7 route=Unavailable state=Preparing fallback=Some(SpawnFailed) first_present=0 " +
            "launch_hint=steam_api launch_error=steam_client_required launch_suggest=steam_client " +
            "fallback SpawnFailed: guest exited Clean\nstderr"
        assertTrue(GuestLaunchStatus.steamApiHint(status))
        val failure = GuestLaunchStatus.failure(status)!!
        assertEquals("steam_client_required", failure.code)
        assertTrue(failure.suggestSteamClient)
        val imported = "id=8 route=Unavailable state=Preparing fallback=Some(ComponentsInvalid) first_present=0 " +
            "launch_error=wine_arch_missing fallback ComponentsInvalid: 32 位"
        assertEquals("wine_arch_missing", GuestLaunchStatus.failure(imported)!!.code)
        assertFalse(GuestLaunchStatus.failure(imported)!!.suggestSteamClient)
    }

    @Test
    fun sessionEndCountsOnlyForDesktopSessions() {
        val running = "id=9 route=Local state=Running fallback=None first_present=1 first_present_ms=40210 " +
            "session_kind=desktop running frames=12"
        assertEquals("desktop", GuestLaunchStatus.sessionKind(running))
        assertNull(GuestLaunchStatus.sessionEnd(running))
        val logout = "id=9 route=Local state=Stopped fallback=None first_present=1 first_present_ms=40210 " +
            "session_kind=desktop session_end=user_logout desktop ended user_logout"
        assertEquals(DesktopSessionEnd.UserLogout, GuestLaunchStatus.sessionEnd(logout))
        val crash = "id=9 route=Unavailable state=Preparing fallback=Some(SpawnFailed) first_present=1 first_present_ms=40210 " +
            "launch_error=desktop_exited session_kind=desktop session_end=crash fallback SpawnFailed: desktop exited"
        assertEquals(DesktopSessionEnd.Crash, GuestLaunchStatus.sessionEnd(crash))
        assertEquals("desktop_exited", GuestLaunchStatus.failure(crash)!!.code)
        // A Steam session never ends through the desktop branch, even with the token in its text.
        val steam = "id=3 route=Local state=Stopped fallback=None first_present=1 first_present_ms=900 " +
            "session_kind=steam guest exited session_end=user_logout"
        assertEquals("steam", GuestLaunchStatus.sessionKind(steam))
        assertNull(GuestLaunchStatus.sessionEnd(steam))
        assertNull(GuestLaunchStatus.sessionKind("id=1 route=Local state=Running fallback=None first_present=0 starting"))
        // Taken by key: other fields between or after them, and the session tokens last before the text.
        val surface = "id=9 route=Local state=Stopped fallback=None first_present=1 first_present_ms=40210 " +
            "surface_generation=3 surface_present=1 content_present=1 session_kind=desktop session_end=host_stop desktop ended host_stop"
        assertEquals(DesktopSessionEnd.HostStop, GuestLaunchStatus.sessionEnd(surface))
        assertEquals(40210L, GuestLaunchStatus.firstPresentMs(surface))
        val reordered = "first_present=0 session_end=timeout surface_generation=1 session_kind=desktop launch_error=no_first_present stopped"
        assertEquals(DesktopSessionEnd.Timeout, GuestLaunchStatus.sessionEnd(reordered))
        assertEquals("no_first_present", GuestLaunchStatus.failure(reordered)!!.code)
    }

    @Test
    fun stderrTextCannotPoseAsAToken() {
        val status = "id=7 route=Local state=Running fallback=None first_present=0 " +
            "guest text first_present=1 launch_error=anti_cheat"
        assertFalse(GuestLaunchStatus.firstPresent(status))
        assertNull(GuestLaunchStatus.failure(status))
    }

    @Test
    fun startFailureSplitsTokensFromTheDetail() {
        val failure = GuestLaunchStatus.parseStartFailure(
            "launch_error=anti_cheat launch_suggest=steam_client Steam 游戏 80 带有反作弊（EasyAntiCheat）",
        )!!
        assertEquals("anti_cheat", failure.code)
        assertTrue(failure.suggestSteamClient)
        assertEquals("Steam 游戏 80 带有反作弊（EasyAntiCheat）", failure.detail)
        val missing = GuestLaunchStatus.parseStartFailure("launch_error=app_not_installed Steam 库里没有找到游戏 9")!!
        assertEquals("app_not_installed", missing.code)
        assertFalse(missing.suggestSteamClient)
        assertNull(GuestLaunchStatus.parseStartFailure("session stopping"))
        assertNull(GuestLaunchStatus.parseStartFailure("launch_error= x"))
        assertNull(GuestLaunchStatus.parseStartFailure(null))
    }

    @Test
    fun steamPresentUnavailableIsReadFromASteamStatusLine() {
        val status = "id=3 route=Unavailable state=Preparing fallback=Some(NoFrame) first_present=1 first_present_ms=8000 " +
            "surface_generation=2 surface_present=4 content_present=0 " +
            "session_kind=steam launch_error=" + GuestLaunchStatus.STEAM_PRESENT_UNAVAILABLE +
            " fallback NoFrame: no usable Steam present"
        assertEquals("steam", GuestLaunchStatus.sessionKind(status))
        assertNull(GuestLaunchStatus.sessionEnd(status))
        assertTrue(GuestLaunchStatus.firstPresent(status))
        val failure = GuestLaunchStatus.failure(status)!!
        assertEquals(GuestLaunchStatus.STEAM_PRESENT_UNAVAILABLE, failure.code)
        assertFalse(failure.suggestSteamClient)
    }

    @Test
    fun steamClientCrashIsReadWithItsSignal() {
        val status = "id=4 route=Unavailable state=Preparing fallback=Some(SpawnFailed) first_present=1 first_present_ms=5000 " +
            "launch_error=" + GuestLaunchStatus.STEAM_CLIENT_CRASHED + " exit_signal=11 " +
            "surface_generation=1 surface_present=1 content_present=1 usable_present=0 session_kind=steam " +
            "fallback SpawnFailed: guest exited Failed { code: Some(139) }\n" +
            "line 769: 16201 Segmentation fault exit_signal=6"
        val failure = GuestLaunchStatus.failure(status)!!
        assertEquals(GuestLaunchStatus.STEAM_CLIENT_CRASHED, failure.code)
        assertFalse(failure.suggestSteamClient)
        assertEquals(11, GuestLaunchStatus.exitSignal(status))
        assertEquals("steam", GuestLaunchStatus.sessionKind(status))
        assertNull(GuestLaunchStatus.exitSignal("id=1 first_present=0 starting"))
    }

    @Test
    fun usablePresentIsReadFromTheSurfaceGroup() {
        val tiny = "id=3 route=Local state=Running fallback=None first_present=1 first_present_ms=8000 " +
            "surface_generation=2 surface_present=4 content_present=1 usable_present=0 session_kind=steam running"
        assertEquals(false, GuestLaunchStatus.usablePresent(tiny))
        val full = tiny.replace("usable_present=0", "usable_present=1")
        assertEquals(true, GuestLaunchStatus.usablePresent(full))
        assertEquals("steam", GuestLaunchStatus.sessionKind(full))
        // Missing (older native) or only in free text: unknown, callers keep their old behaviour.
        assertNull(GuestLaunchStatus.usablePresent("id=3 first_present=1 surface_generation=2 session_kind=steam running"))
        assertNull(GuestLaunchStatus.usablePresent("id=3 first_present=0 starting usable_present=1"))
        assertNull(GuestLaunchStatus.usablePresent(null))
    }

    @Test
    fun rustAllCodesMatchKotlinTable() {
        val rust = rustLaunchErrorCodes()
        assertEquals("Rust LaunchError::ALL and GuestLaunchStatus.CODES must stay in lockstep", rust, GuestLaunchStatus.CODES)
        assertTrue(GuestLaunchStatus.CODES.contains(GuestLaunchStatus.STEAM_CLIENT_CRASHED))
        assertTrue(GuestLaunchStatus.CODES.contains(GuestLaunchStatus.STEAMWORKS_BRIDGE_MISSING))
        assertTrue(GuestLaunchStatus.CODES.contains(GuestLaunchStatus.LIBRARY_DIR_NOT_ALLOWED))
        assertTrue(GuestLaunchStatus.CODES.contains(GuestLaunchStatus.GAME_VOLUME_UNAVAILABLE))
    }

    @Test
    fun steamworksBridgeMissingIsClassifiedWithSteamClientSuggestion() {
        val status = "id=7 route=Unavailable state=Preparing fallback=Some(ComponentsInvalid) first_present=0 " +
            "launch_hint=steam_api launch_error=steamworks_bridge_missing launch_suggest=steam_client " +
            "fallback ComponentsInvalid: 这个游戏使用 Steam 运行库"
        val failure = GuestLaunchStatus.failure(status)!!
        assertEquals(GuestLaunchStatus.STEAMWORKS_BRIDGE_MISSING, failure.code)
        assertTrue(failure.suggestSteamClient)
        assertTrue(GuestLaunchStatus.steamApiHint(status))
    }

    /**
     * Codes from the `fn code` match in `launch_status.rs`, in source order. Walking up from
     * the Gradle work directory finds the crate, so this does not depend on a generated list.
     */
    private fun rustLaunchErrorCodes(): List<String> {
        val file = repoFile("crates", "lunet-core", "src", "launch_status.rs")
        assertTrue("missing ${file.absolutePath}", file.isFile)
        val text = file.readText()
        val start = text.indexOf("pub(crate) fn code(self)")
        val end = text.indexOf("pub(crate) fn suggests_steam_client", start)
        assertTrue("fn code match not found in $file", start >= 0 && end > start)
        val body = text.substring(start, end)
        val codes = Regex("""Self::\w+\s*=>\s*"([a-z0-9_]+)"""").findAll(body).map { it.groupValues[1] }.toList()
        assertTrue("parsed no LaunchError codes from $file", codes.isNotEmpty())
        return codes
    }

    private fun repoFile(vararg parts: String): java.io.File {
        val root = java.io.File(".").canonicalFile
        var dir = root
        repeat(10) {
            val candidate = parts.fold(dir) { acc, p -> java.io.File(acc, p) }
            if (candidate.isFile) return candidate
            dir = dir.parentFile ?: return candidate
        }
        return parts.fold(root) { acc, p -> java.io.File(acc, p) }
    }
}
