package com.langame.lunet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.time.ZoneId
import java.util.Locale

class GuestLanguageTest {
    @Test
    fun optionsAreTheSixGeneratedLocalesAsExactTags() {
        assertEquals(listOf("zh-Hans-CN", "zh-Hant-TW", "zh-Hant-HK", "ja-JP", "ko-KR", "en-US"), GuestLanguage.OPTIONS.map { it.tag })
        assertEquals(GuestLanguage.OPTIONS.size, GuestLanguage.OPTIONS.map { it.label }.toSet().size)
        // GuestLocaleEnv writes locale.toLanguageTag(); the tag must survive that round trip unchanged.
        for (option in GuestLanguage.OPTIONS) {
            assertEquals(option.tag, GuestLanguage.locale(option.tag, Locale.US).toLanguageTag())
        }
    }

    @Test
    fun followSystemUnlessAKnownOptionIsStored() {
        val system = Locale.forLanguageTag("de-DE")
        assertEquals(system, GuestLanguage.locale(null, system))
        assertEquals(system, GuestLanguage.locale("eo", system))
        assertEquals(system, GuestLanguage.locale("", system))
        assertEquals("ja-JP", GuestLanguage.locale("ja-JP", system).toLanguageTag())
        assertTrue(GuestLanguageText.choice(null, system).startsWith(GuestLanguageText.FOLLOW_SYSTEM))
        assertTrue(GuestLanguageText.choice(null, system).contains("de-DE"))
        assertEquals("日语", GuestLanguageText.choice("ja-JP", system))
        assertTrue(GuestLanguageText.NEXT_SESSION.contains("下次启动"))
    }

    @Test
    fun launcherRecordIsParsedStrictly() {
        val ok = GuestLocaleResult.parse("requested=zh-Hans-CN\nlang=zh_CN.UTF-8\nfallback=0\n", 5L)
        assertEquals(GuestLocaleResult("zh-Hans-CN", "zh_CN.UTF-8", false, 5L), ok)
        val fell = GuestLocaleResult.parse("requested=\nlang=C.UTF-8\nfallback=1\n", 5L)
        assertEquals(GuestLocaleResult("", "C.UTF-8", true, 5L), fell)
        for (bad in listOf("", "lang=C.UTF-8\nfallback=1", "requested=x\nlang=\nfallback=0", "requested=x\nlang=C.UTF-8\nfallback=yes",
            "requested=x\nlang=C.UTF-8 ; rm\nfallback=0", "requested=../etc\nlang=C/UTF-8\nfallback=0")) {
            assertNull(bad, GuestLocaleResult.parse(bad, 5L))
        }
    }

    @Test
    fun diagnosticsLineNamesTheRealResultOrUnknown() {
        val zone = ZoneId.of("Asia/Shanghai")
        assertEquals(HomeUiText.guestLangActualPrefix + GuestLanguageText.UNKNOWN, GuestLanguageText.actual(null, zone))
        val used = GuestLanguageText.actual(GuestLocaleResult("zh-Hans-CN", "zh_CN.UTF-8", false, 0L), zone)
        assertTrue(used, used.contains("LANG=zh_CN.UTF-8" + HomeUiText.guestLangAsChosen) && used.contains("1月1日 08:00") && used.contains(GuestLanguageText.SOURCE))
        val fell = GuestLanguageText.actual(GuestLocaleResult("zh-Hans-CN", "C.UTF-8", true, 0L), zone)
        assertTrue(fell, fell.contains("C.UTF-8" + HomeUiText.guestLangFellBackMissingPrefix) && fell.contains("zh-Hans-CN"))
        val unset = GuestLanguageText.actual(GuestLocaleResult("", "C.UTF-8", true, 0L), zone)
        assertTrue(unset, unset.contains(HomeUiText.guestLangFellBackNoRequest))
        for (text in listOf(GuestLanguageText.SCOPE, GuestLanguageText.NEXT_SESSION, used, fell)) {
            assertFalse(text, text.contains("http") || text.contains("www."))
        }
    }
}
