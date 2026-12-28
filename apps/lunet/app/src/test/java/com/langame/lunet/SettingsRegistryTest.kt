package com.langame.lunet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File

class SettingsRegistryTest {
    private companion object {
        /** The device report reads playback/controller/display; the reset walks [SettingsRegistry.resetPrefs]. */
        val ITERATING = setOf("DiagnosticDeviceReport.kt", "SettingsResetScreen.kt")
    }

    private val sources = listOf(File("src/main/java"), File("app/src/main/java")).first { it.isDirectory }

    /** Every SharedPreferences file name the app opens, resolved from literals and same-file constants. */
    private fun openedPrefs(): Map<String, String> {
        val call = Regex("""getSharedPreferences\(\s*("([^"]+)"|([A-Za-z_][A-Za-z0-9_]*))""")
        val found = linkedMapOf<String, String>()
        sources.walk().filter { it.isFile && it.extension == "kt" }.forEach { file ->
            val text = file.readText()
            call.findAll(text).forEach { match ->
                val literal = match.groupValues[2]
                val name = if (literal.isNotEmpty()) literal else {
                    val ident = match.groupValues[3]
                    Regex("""\b$ident\s*=\s*"([^"]+)"""").find(text)?.groupValues?.get(1)
                }
                if (name != null) found[name] = file.name
                // Only these iterate names that are registered elsewhere; anything else must resolve.
                else assertTrue("unresolved store name in ${file.name}", file.name in ITERATING)
            }
        }
        return found
    }

    @Test
    fun everyPreferencesFileIsRegisteredOnce() {
        val opened = openedPrefs()
        assertTrue("scan found nothing", opened.size >= 10)
        val registered = SettingsRegistry.PREFS.map { it.name }
        assertEquals(registered.size, registered.toSet().size)
        for ((name, file) in opened) assertTrue("$name ($file) is not in SettingsRegistry.PREFS", name in registered)
        for (name in registered) assertTrue("$name is registered but never opened", name in opened)
    }

    @Test
    fun resetKeepsLibraryHistoryLearnedStateAndDiagnostics() {
        val reset = SettingsRegistry.resetPrefs
        assertTrue(reset.containsAll(listOf("playback", "controller", "arcade-pad", "display", "lunet_session_hud", "lunet_screen_pad", StorageLocationStore.PREFS, StorageLocationStore.ENABLED_PREFS, GameShortcuts.PREFS, GuestLanguage.PREFS)))
        listOf("home_local_games", SteamProton.PREFS, TitleEditStore.PREFS, "lunet_title_recent", "decoder-experience", "lunet.updates", "permissions", DiagnosticKeep.PREFS, SessionKinds.PREFS)
            .forEach { assertFalse(it, it in reset) }
        SettingsRegistry.PREFS.filter { it.fate == SettingsFate.Keep }.forEach { assertTrue(it.name, it.reason.isNotEmpty()) }
        assertFalse("lunet-library" in reset)
        assertTrue("lunet-library-view" in reset)
        val effect = SettingsRegistry.effect()
        listOf("游戏文件", "存档与 Wine 前缀", "Steam 登录", "已下载的组件", "诊断报告和会话日志", "已配对的电脑")
            .forEach { assertTrue(it, effect.keeps.contains(it)) }
        assertTrue(effect.removes.contains("串流画质") && effect.removes.contains("按键布局"))
        assertTrue(effect.recoverable.contains("撤销"))
    }

    @Test
    fun backupCodecRoundTripsEveryPreferenceType() {
        val stores = mapOf(
            "playback" to mapOf<String, Any?>("fps" to 60, "codec" to "h265", "enhancement" to "a\tb\nc，中文"),
            "controller" to mapOf<String, Any?>("haptics" to false, "big" to (1L shl 40), "scale" to 1.5f,
                "set" to setOf("x", "y,z"), "empty" to emptySet<String>(), "null" to null),
        )
        val decoded = SettingsBackupCodec.decode(SettingsBackupCodec.encode(stores))
        assertEquals(mapOf("fps" to 60, "codec" to "h265", "enhancement" to "a\tb\nc，中文"), decoded["playback"])
        assertEquals(mapOf("haptics" to false, "big" to (1L shl 40), "scale" to 1.5f, "set" to setOf("x", "y,z"), "empty" to emptySet<String>()),
            decoded["controller"])
        assertTrue(SettingsBackupCodec.decode("").isEmpty())
        assertThrows(IllegalArgumentException::class.java) { SettingsBackupCodec.decode("garbage\nx\ty\tq\tz\n\t\t\t") }
        val record = SettingsBackupCodec.encode(stores)
        assertThrows(IllegalArgumentException::class.java) { SettingsBackupCodec.decode(record + record) }
    }
}
