package com.langame.lunet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.time.Instant
import java.time.ZoneId
import java.time.ZoneOffset
import java.util.Locale
import java.util.SimpleTimeZone
import java.util.TimeZone

class GuestLocaleRuleTest {
    private val now: Instant = Instant.parse("2026-11-12T06:00:00Z")

    private fun rule(id: String) = GuestLocaleEnv.posixRule(id, now)

    @Test
    fun zonesWithoutSummerTimeGetTheirOffset() {
        assertEquals("<+08>-8", rule("Asia/Shanghai"))
        assertEquals("<+0530>-5:30", rule("Asia/Kolkata"))
        assertEquals("<+00>0", rule("UTC"))
        assertEquals("<-03>3", GuestLocaleEnv.posixRule(ZoneOffset.ofHours(-3).rules, now))
    }

    @Test
    fun summerTimeRulesUseTheWallClockBeforeEachSwitch() {
        // Last Sunday of March 01:00 UTC = 02:00 CET; last Sunday of October 01:00 UTC = 03:00 CEST.
        assertEquals("<+01>-1<+02>-2,M3.5.0/2,M10.5.0/3", rule("Europe/Berlin"))
        assertEquals("<+00>0<+01>-1,M3.5.0/1,M10.5.0/2", rule("Europe/London"))
        assertEquals("<-05>5<-04>4,M3.2.0/2,M11.1.0/2", rule("America/New_York"))
        assertEquals("<-0330>3:30<-0230>2:30,M3.2.0/2,M11.1.0/2", rule("America/St_Johns"))
        // Southern hemisphere: summer time starts in October, standard-time switch times.
        assertEquals("<+10>-10<+11>-11,M10.1.0/2,M4.1.0/3", rule("Australia/Sydney"))
    }

    @Test
    fun rulesPosixCannotSayAreLeftToTheFixedOffset() {
        // Chile switches on "the first Sunday on or after the 2nd": no Mm.w.d form.
        assertNull(rule("America/Santiago"))
        assertNull(rule("Not/AZone"))
    }

    @Test
    fun theRuleIsPublishedNextToTheOffset() {
        val values = GuestLocaleEnv.values(Locale.GERMANY, TimeZone.getTimeZone(ZoneId.of("Europe/Berlin")), now.toEpochMilli()).toMap()
        assertEquals("Europe/Berlin", values[GuestLocaleEnv.TZ_ENV])
        assertEquals("3600", values[GuestLocaleEnv.TZ_OFFSET_ENV])
        assertEquals("<+01>-1<+02>-2,M3.5.0/2,M10.5.0/3", values[GuestLocaleEnv.TZ_RULE_ENV])
        val chile = GuestLocaleEnv.values(Locale.US, TimeZone.getTimeZone("America/Santiago"), now.toEpochMilli()).toMap()
        assertNull(chile[GuestLocaleEnv.TZ_RULE_ENV])
    }

    @Test
    fun unknownDeviceZoneIsNotPublishedAsGuestTz() {
        val unknown = SimpleTimeZone(0, "Etc/Unknown")
        val values = GuestLocaleEnv.values(Locale.US, unknown, now.toEpochMilli()).toMap()
        assertNotEquals("Etc/Unknown", values[GuestLocaleEnv.TZ_ENV])
        assertEquals("UTC", values[GuestLocaleEnv.TZ_ENV])
        assertEquals("0", values[GuestLocaleEnv.TZ_OFFSET_ENV])
        assertTrue(GuestLocaleEnv.isPublishableIanaId(values.getValue(GuestLocaleEnv.TZ_ENV)))
    }

    @Test
    fun unknownZoneWithOffsetFallsBackToMatchingEtcGmt() {
        val unknown = SimpleTimeZone(8 * 3_600_000, "Etc/Unknown")
        val values = GuestLocaleEnv.values(Locale.CHINA, unknown, now.toEpochMilli()).toMap()
        assertNotEquals("Etc/Unknown", values[GuestLocaleEnv.TZ_ENV])
        assertEquals("Etc/GMT-8", values[GuestLocaleEnv.TZ_ENV])
        assertEquals("28800", values[GuestLocaleEnv.TZ_OFFSET_ENV])
    }

    @Test
    fun factoryAndEmptyIdsUseTheSameFallback() {
        assertEquals("UTC", GuestLocaleEnv.publishedIanaId(SimpleTimeZone(0, "Factory"), now.toEpochMilli()))
        assertEquals("UTC", GuestLocaleEnv.publishedIanaId(SimpleTimeZone(0, ""), now.toEpochMilli()))
        assertEquals("UTC", GuestLocaleEnv.fallbackIanaId(0))
        assertNull(GuestLocaleEnv.fallbackIanaId(8 * 3_600_000 + 30 * 60_000))
        val odd = GuestLocaleEnv.values(Locale.US, SimpleTimeZone(8 * 3_600_000 + 30 * 60_000, "Etc/Unknown"), now.toEpochMilli()).toMap()
        assertNull(odd[GuestLocaleEnv.TZ_ENV])
        assertEquals("30600", odd[GuestLocaleEnv.TZ_OFFSET_ENV])
    }

    @Test
    fun customGmtIdsAreNotPassedThrough() {
        val custom = TimeZone.getTimeZone("GMT+08:00")
        val values = GuestLocaleEnv.values(Locale.US, custom, now.toEpochMilli()).toMap()
        assertNotEquals("GMT+08:00", values[GuestLocaleEnv.TZ_ENV])
        assertEquals("Etc/GMT-8", values[GuestLocaleEnv.TZ_ENV])
    }

    @Test
    fun legalAsiaShanghaiIdIsPassedThrough() {
        val zone = TimeZone.getTimeZone(ZoneId.of("Asia/Shanghai"))
        val values = GuestLocaleEnv.values(Locale.CHINA, zone, now.toEpochMilli()).toMap()
        assertEquals("Asia/Shanghai", values[GuestLocaleEnv.TZ_ENV])
        assertEquals("28800", values[GuestLocaleEnv.TZ_OFFSET_ENV])
        assertTrue(GuestLocaleEnv.isPublishableIanaId("Asia/Shanghai"))
    }

    @Test
    fun fallbackIanaIdCoversDocumentedEtcGmtRange() {
        // JDK 17 ZoneId.getAvailableZoneIds(): Etc/GMT-14 (east +14) through Etc/GMT+12 (east -12).
        // Etc/GMT+13 and Etc/GMT+14 are absent; a range of -14..12 would invert those cases.
        assertEquals("Etc/GMT-14", GuestLocaleEnv.fallbackIanaId(14 * 3_600_000))
        assertTrue("Etc/GMT-14" in ZoneId.getAvailableZoneIds())
        assertEquals("Etc/GMT-13", GuestLocaleEnv.fallbackIanaId(13 * 3_600_000))
        assertEquals("Etc/GMT+12", GuestLocaleEnv.fallbackIanaId(-12 * 3_600_000))
        assertTrue("Etc/GMT+12" in ZoneId.getAvailableZoneIds())
        assertNull(GuestLocaleEnv.fallbackIanaId(-13 * 3_600_000))
        assertTrue("Etc/GMT+13" !in ZoneId.getAvailableZoneIds())
        assertNull(GuestLocaleEnv.fallbackIanaId(-14 * 3_600_000))
        assertTrue("Etc/GMT+14" !in ZoneId.getAvailableZoneIds())
        val plus14 = GuestLocaleEnv.values(Locale.US, SimpleTimeZone(14 * 3_600_000, "Etc/Unknown"), now.toEpochMilli()).toMap()
        assertEquals("Etc/GMT-14", plus14[GuestLocaleEnv.TZ_ENV])
        assertEquals("50400", plus14[GuestLocaleEnv.TZ_OFFSET_ENV])
        val minus12 = GuestLocaleEnv.values(Locale.US, SimpleTimeZone(-12 * 3_600_000, "Etc/Unknown"), now.toEpochMilli()).toMap()
        assertEquals("Etc/GMT+12", minus12[GuestLocaleEnv.TZ_ENV])
        assertEquals("-43200", minus12[GuestLocaleEnv.TZ_OFFSET_ENV])
        val minus14 = GuestLocaleEnv.values(Locale.US, SimpleTimeZone(-14 * 3_600_000, "Etc/Unknown"), now.toEpochMilli()).toMap()
        assertNull(minus14[GuestLocaleEnv.TZ_ENV])
        assertEquals("-50400", minus14[GuestLocaleEnv.TZ_OFFSET_ENV])
    }

}
