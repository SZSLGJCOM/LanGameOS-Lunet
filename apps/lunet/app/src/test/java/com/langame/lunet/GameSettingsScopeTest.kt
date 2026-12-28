package com.langame.lunet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** Same rule as Rust `game_config::shares_steam_app` (steam_app_config_tests). */
class GameSettingsScopeTest {
    @Test
    fun steamCardAndDirectLaunchShareOneRecordPerAppId() {
        assertTrue(GameSettingsScope.sharesSteamApp("steam", "570"))
        assertTrue(GameSettingsScope.sharesSteamApp("vkcube", "570"))
        assertEquals(GameSettingsScope.SHARED_NOTE, GameSettingsScope.note("steam", "1244020"))
    }

    @Test
    fun otherIdsAndSessionTypesStayPerType() {
        for (game in listOf("", "0", "0570", "+570", "570x", "Hollow", "99999999999999999999")) {
            assertFalse(game, GameSettingsScope.isSteamAppId(game))
            assertNull(game, GameSettingsScope.note("steam", game))
        }
        assertFalse(GameSettingsScope.sharesSteamApp("desktop", "570"))
        assertFalse(GameSettingsScope.sharesSteamApp("d3d11", "570"))
        assertTrue(GameSettingsScope.isSteamAppId("18446744073709551615"))
    }
}