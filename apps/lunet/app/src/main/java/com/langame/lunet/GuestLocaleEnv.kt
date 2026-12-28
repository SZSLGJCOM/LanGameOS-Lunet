package com.langame.lunet

import android.system.ErrnoException
import android.system.Os
import android.util.Log
import java.time.Instant
import java.time.ZoneId
import java.time.zone.ZoneOffsetTransitionRule
import java.time.zone.ZoneRules
import java.util.Locale
import java.util.TimeZone

/**
 * Publishes the device language and time zone in the app process environment before a Linux
 * session starts. The guest launcher (`lunet-guest-launcher` `guest_locale`) reads these keys
 * and maps them to the guest's `LANG` / `TZ`; nothing else consumes them.
 *
 * [TZ_RULE_ENV] is the zone's current rules as a POSIX `TZ` string ([posixRule]); the guest uses
 * it only when the rootfs has no tzdata for [TZ_ENV], so summer time still switches in a long
 * session instead of keeping the start-time offset.
 */
internal object GuestLocaleEnv {
    const val LOCALE_ENV = "LUNET_GUEST_LOCALE"
    const val TZ_ENV = "LUNET_GUEST_TZ"
    const val TZ_OFFSET_ENV = "LUNET_GUEST_TZ_OFFSET"
    const val TZ_RULE_ENV = "LUNET_GUEST_TZ_RULE"

    /**
     * ICU/Android placeholder ids that look like IANA names and may even exist under
     * `zoneinfo`, but SteamUI rejects them (`Invalid time zone specified: Etc/Unknown`).
     * They must not be published as [TZ_ENV]. This does not change the device time zone.
     */
    private val UNUSABLE_IANA_IDS = setOf("Etc/Unknown", "Factory")

    /** Key/value pairs for [locale], [zone] at [nowMs]; the offset is seconds east of UTC. */
    fun values(locale: Locale, zone: TimeZone, nowMs: Long): List<Pair<String, String>> = listOfNotNull(
        LOCALE_ENV to locale.toLanguageTag(),
        publishedIanaId(zone, nowMs)?.let { TZ_ENV to it },
        TZ_OFFSET_ENV to (zone.getOffset(nowMs) / 1000).toString(),
        runCatching { posixRule(zone.toZoneId().rules, Instant.ofEpochMilli(nowMs)) }.getOrNull()?.let { TZ_RULE_ENV to it },
    )

    /**
     * IANA id the guest should receive for [zone]. A legal device id is passed through.
     * An unusable or non-IANA default falls back to a legal id that matches the offset
     * when possible (`UTC`, or `Etc/GMT±N` with tzdb sign), otherwise [TZ_ENV] is omitted
     * and the guest keeps time from [TZ_OFFSET_ENV] / [TZ_RULE_ENV].
     */
    fun publishedIanaId(zone: TimeZone, nowMs: Long): String? {
        val id = zone.id
        if (isPublishableIanaId(id)) return id
        return fallbackIanaId(zone.getOffset(nowMs))
    }

    /** True when [id] is a real IANA zone id, not an empty, custom, or placeholder value. */
    fun isPublishableIanaId(id: String): Boolean {
        if (id.isEmpty() || UNUSABLE_IANA_IDS.any { it.equals(id, ignoreCase = true) }) return false
        return id in ZoneId.getAvailableZoneIds()
    }

    /**
     * Legal IANA stand-in for a raw UTC offset in milliseconds east of UTC.
     * `Etc/GMT-8` is UTC+8 (tzdb sign is inverted). The generated id is accepted
     * only when it is in [ZoneId.getAvailableZoneIds]; on JDK 17 that is
     * `Etc/GMT-14`..`Etc/GMT+12` (east hours -12..14). `Etc/GMT+14` does not exist.
     * Null when the offset is not a whole number of hours or has no such id, so
     * the caller can omit [TZ_ENV].
     */
    fun fallbackIanaId(offsetMillis: Int): String? {
        if (offsetMillis % 3_600_000 != 0) return null
        val hours = offsetMillis / 3_600_000
        if (hours == 0) return "UTC"
        val sign = if (hours > 0) "-" else "+"
        val id = "Etc/GMT$sign${kotlin.math.abs(hours)}"
        return id.takeIf { it in ZoneId.getAvailableZoneIds() }
    }

    /**
     * POSIX `TZ` for [rules] as they apply after [now]: `<+08>-8` without daylight saving time,
     * `<+01>-1<+02>-2,M3.5.0/2,M10.5.0/3` with yearly rules. Names are numeric (`<+01>`) because
     * the rules carry no abbreviations. Null when the rules cannot be written that way (a date
     * like "Sunday on or after the 2nd"), so the guest falls back to the fixed offset.
     */
    fun posixRule(rules: ZoneRules, now: Instant): String? {
        val yearly = rules.transitionRules
        // No recurring switch (fixed zones, Asia/Shanghai, …): the current offset. A one-off change
        // announced for later is not expressible; tzdata in the rootfs covers that case.
        if (yearly.isEmpty()) return posixOffset(rules.getOffset(now).totalSeconds)
        if (yearly.size != 2) return null
        val start = yearly.firstOrNull { it.offsetAfter.totalSeconds > it.offsetBefore.totalSeconds } ?: return null
        val end = yearly.firstOrNull { it !== start } ?: return null
        val std = start.offsetBefore.totalSeconds
        val dst = start.offsetAfter.totalSeconds
        if (end.offsetBefore.totalSeconds != dst || end.offsetAfter.totalSeconds != std) return null
        val startDate = posixDate(start) ?: return null
        val endDate = posixDate(end) ?: return null
        return "${posixOffset(std)}${offsetName(dst)}${posixValue(dst)},$startDate,$endDate"
    }

    /** `Mm.w.d/time` (or `Jn/time`) in the wall time in effect before the switch; null if not expressible. */
    private fun posixDate(rule: ZoneOffsetTransitionRule): String? {
        val month = rule.month.value
        val indicator = rule.dayOfMonthIndicator
        val days = intArrayOf(31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31)
        val date = when (val dow = rule.dayOfWeek) {
            null -> {
                if (indicator < 1) return null
                if (indicator > days[month - 1]) return null
                "J${days.take(month - 1).sum() + indicator}"
            }
            else -> {
                val week = when {
                    // tzdb "lastSun" arrives as -1, or as "Sun>=25" in a 31-day month (java.time).
                    indicator == -1 || (month != 2 && indicator == days[month - 1] - 6) -> 5
                    indicator > 0 && (indicator - 1) % 7 == 0 && indicator <= 22 -> (indicator - 1) / 7 + 1
                    else -> return null
                }
                "M$month.$week.${dow.value % 7}"
            }
        }
        var secs = rule.localTime.toSecondOfDay() + if (rule.isMidnightEndOfDay) 86_400 else 0
        secs += when (rule.timeDefinition) {
            ZoneOffsetTransitionRule.TimeDefinition.UTC -> rule.offsetBefore.totalSeconds
            ZoneOffsetTransitionRule.TimeDefinition.STANDARD -> rule.offsetBefore.totalSeconds - rule.standardOffset.totalSeconds
            ZoneOffsetTransitionRule.TimeDefinition.WALL, null -> 0
        }
        if (kotlin.math.abs(secs) > 167 * 3600) return null
        return "$date/${clock(secs)}"
    }

    /** `<+0530>-5:30` for 19800 seconds east of UTC (POSIX counts west as positive). */
    private fun posixOffset(east: Int): String = offsetName(east) + posixValue(east)

    private fun offsetName(east: Int): String {
        val abs = kotlin.math.abs(east)
        val hours = abs / 3600
        val minutes = abs % 3600 / 60
        val sign = if (east < 0) "-" else "+"
        return if (minutes == 0) "<$sign%02d>".format(hours) else "<$sign%02d%02d>".format(hours, minutes)
    }

    private fun posixValue(east: Int): String = clock(-east)

    /** `[-]h[:mm[:ss]]`. */
    private fun clock(secs: Int): String {
        val abs = kotlin.math.abs(secs)
        val sign = if (secs < 0) "-" else ""
        val (h, m, s) = Triple(abs / 3600, abs % 3600 / 60, abs % 60)
        return when {
            s != 0 -> "$sign$h:%02d:%02d".format(m, s)
            m != 0 -> "$sign$h:%02d".format(m)
            else -> "$sign$h"
        }
    }

    /** [posixRule] for an IANA [id]; null for an unknown id. */
    fun posixRule(id: String, now: Instant): String? =
        runCatching { posixRule(ZoneId.of(id).rules, now) }.getOrNull()

    /**
     * Best effort: without these keys the guest keeps `C.UTF-8` and the rootfs default zone.
     * [locale] is the device language unless the user chose a guest language ([GuestLanguage]).
     */
    fun apply(locale: Locale = Locale.getDefault()) {
        for ((key, value) in values(locale, TimeZone.getDefault(), System.currentTimeMillis())) {
            try {
                Os.setenv(key, value, true)
            } catch (e: ErrnoException) {
                Log.w(TAG, "setenv $key failed: ${e.message}")
            }
        }
    }

    private const val TAG = "LunetGuestLocale"
}
