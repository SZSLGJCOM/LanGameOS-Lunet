package com.langame.lunet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.time.ZoneId
import java.time.ZonedDateTime
import java.util.Locale

class AppLanguageTest {
    @Test
    fun firstSupportedLanguageAndExplicitChoice() {
        assertEquals(AppLanguage.Chinese, AppLanguage.preferred(listOf(Locale.CHINA, Locale.US)))
        assertEquals(AppLanguage.English, AppLanguage.preferred(listOf(Locale.FRANCE, Locale.UK)))
        assertEquals(AppLanguage.Chinese, AppLanguage.preferred(listOf(Locale.JAPAN)))
        assertNull(AppLanguage.stored(null))
        assertNull(AppLanguage.stored("broken"))
        for (language in AppLanguage.entries) {
            assertEquals(language, AppLanguage.stored(language.tag))
            assertEquals(language, language.other.other)
        }
    }

    @Test
    fun updateMethodNamesDescribeHowFilesAreObtainedWithoutShowingHosts() {
        val modes = listOf(UpdateSources.AUTO, UpdateSources.FOLDER, UpdateSources.CUSTOM)
        assertEquals(listOf("在线更新", "离线目录", "自定义镜像"), modes.map(UpdateOptions::methodLabel))
        withUiStrings(XmlUiStrings(AppLanguage.English)) {
            assertEquals(listOf("Online", "Offline folder", "Custom mirror"), modes.map(UpdateOptions::methodLabel))
        }
    }

    @Test
    fun settingsHighlightsAnUpgradeUntilItIsInstalledWithoutFlaggingFirstRunSetup() {
        val file = UpdateFile(100, "digest", listOf("https://example.org/app.apk"))
        val app = AppRelease("2.0", 20, file)
        val release = UpdateRelease("stable", 2, "revision", "", app, file.copy(urls = listOf("https://example.org/setup.json")))
        val report = UpdateRepository.Report(release, newSetup = true, partial = true)
        assertEquals("发现新版本 2.0", report.notice(19, hasCatalog = true))
        assertNull(report.notice(20, hasCatalog = false))
        assertEquals(uiText(R.string.update_components_available), report.notice(20, hasCatalog = true))
        assertNull(report.copy(newSetup = false).notice(20, hasCatalog = true))
        val components = report.copy(release = release.copy(app = null))
        assertNull(components.notice(19, hasCatalog = false))
        withUiStrings(XmlUiStrings(AppLanguage.English)) {
            assertEquals("New version 2.0 available", report.notice(19, hasCatalog = false))
            assertEquals(uiText(R.string.update_components_available), components.notice(19, hasCatalog = true))
        }
    }

    @Test
    fun translationsMatchKeysAndNumberedFormatArguments() {
        val base = XmlUiStrings().values
        val english = XmlUiStrings(AppLanguage.English).values
        assertTrue(base.containsKey("string/home_settings"))
        assertEquals(base.keys, english.keys)
        val format = Regex("""%([0-9]+)\$[-0-9.]*([a-zA-Z])""")
        val unnumbered = Regex("""(?<!%)%[-0-9.]*[a-zA-Z]""")
        fun args(text: String) = format.findAll(text).map { it.groupValues.drop(1) }.toSet()
        for ((key, forms) in base) {
            val translated = english.getValue(key)
            val original = forms.getValue("other")
            assertFalse(key, original.isBlank())
            assertFalse(key, unnumbered.containsMatchIn(original))
            if (key.startsWith("plurals/")) assertTrue(key, "one" in translated)
            assertTrue(key, "other" in translated)
            for (text in translated.values) {
                assertFalse(key, text.isBlank())
                assertFalse(key, unnumbered.containsMatchIn(text))
                assertEquals(key, args(original), args(text))
            }
        }
    }

    @Test
    fun visibleTextSwitchesInBothDirectionsWithoutChangingStoredValues() {
        val tab = SystemTab.Arcade
        val layout = LibraryLayout.Covers
        val menu = SessionMenuItem.End
        val failure = StreamFailureText.forClient(StreamFailureText.TIMEOUT)
        val stored = "两端存档一致"
        val system = Locale.JAPAN
        val guest = requireNotNull(GuestLanguage.option("ja-JP"))
        assertEquals("设置", HomeUiText.settings)
        assertEquals("English", uiText(R.string.language_target))
        assertEquals("街机", tab.label)
        assertEquals("标准封面", layout.label)
        assertEquals("结束运行", menu.label)
        assertEquals("连不上主机", failure.title)
        withUiStrings(XmlUiStrings(AppLanguage.English)) {
            assertEquals("Settings", HomeUiText.settings)
            assertEquals("中文", uiText(R.string.language_target))
            assertEquals("Arcade", tab.label)
            assertEquals("Standard covers", layout.label)
            assertEquals("End session", menu.label)
            assertEquals("Cannot reach the host", failure.title)
            assertEquals("Saves are in sync", SaveSyncStatus.labelFor(stored))
            assertEquals("Found 1 executable", HomeUiFormat.localFound(1))
            assertEquals("Found 2 executables", HomeUiFormat.localFound(2))
            assertEquals("Imported: 2, Failed: 1", HomeUiFormat.importSummary(2, 0, 1))
            assertEquals(system, GuestLanguage.locale(null, system))
            assertEquals("Japanese", GuestLanguageText.choice("ja-JP", system))
            assertEquals("Japanese", guest.label)
            assertNull(playerMessage("无法打开文件"))
            assertEquals("The SHA-256 check failed. Lunet discarded the download.",
                ComponentSetupText.reason(IllegalStateException("SHA-256 校验失败，已丢弃下载")))
            assertEquals("All games (2)", HomeWall.allGamesLabel(2))
            val zone = ZoneId.of("UTC")
            fun at(day: Int) = ZonedDateTime.of(2026, 3, day, 12, 0, 0, 0, zone).toInstant().toEpochMilli()
            assertEquals("Played 2 days ago", HomeUiFormat.playedAgo(at(5), at(7), zone))
            assertEquals("Played on Mar 5", HomeUiFormat.playedAgo(at(5), at(20), zone))
        }
        assertEquals("设置", HomeUiText.settings)
        assertEquals("连不上主机", failure.title)
        assertEquals(stored, SaveSyncStatus.labelFor(stored))
        assertEquals("结束运行", menu.label)
    }
}
