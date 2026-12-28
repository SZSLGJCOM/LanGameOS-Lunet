package com.langame.lunet

import java.time.Instant
import java.time.ZoneId
import java.time.format.DateTimeFormatter

/** Pure formatting for the Steam card status lines; no Android types. */
internal object HomeUiFormat {
    enum class DesktopKind { Checking, Ready, NeedComponents, Unsupported }

    enum class SteamAction { Open, InstallDriver, Retry, Stream }

    fun steamAction(kind: DesktopKind, needsDriver: Boolean, checkFailed: Boolean): SteamAction = when {
        kind == DesktopKind.Unsupported -> if (checkFailed) SteamAction.Retry else SteamAction.Stream
        kind == DesktopKind.NeedComponents && needsDriver -> SteamAction.InstallDriver
        else -> SteamAction.Open
    }

    fun lastLaunch(epochMs: Long, nowMs: Long, zone: ZoneId = ZoneId.systemDefault()): String? {
        if (epochMs <= 0L) return null
        val launch = Instant.ofEpochMilli(epochMs).atZone(zone)
        val launchDate = launch.toLocalDate()
        val today = Instant.ofEpochMilli(nowMs).atZone(zone).toLocalDate()
        val time = DateTimeFormatter.ofPattern("HH:mm", uiLocale).format(launch)
        val day = when (launchDate) {
            today -> HomeUiText.lastLaunchToday
            today.minusDays(1) -> HomeUiText.lastLaunchYesterday
            else -> {
                val pattern = if (launchDate.year == today.year) R.string.date_month_day else R.string.date_full
                DateTimeFormatter.ofPattern(uiText(pattern), uiLocale).format(launchDate)
            }
        }
        return HomeUiText.lastLaunchPrefix + day + " " + time
    }

    /**
     * Hero meta for a real recorded start, short and without the clock time: 「今天玩过」,
     * 「昨天玩过」, 「3 天前玩过」 (under a week), else 「10月3日玩过」. Null when never started.
     */
    fun playedAgo(epochMs: Long, nowMs: Long, zone: ZoneId = ZoneId.systemDefault()): String? {
        if (epochMs <= 0L) return null
        val day = Instant.ofEpochMilli(epochMs).atZone(zone).toLocalDate()
        val today = Instant.ofEpochMilli(nowMs).atZone(zone).toLocalDate()
        val days = java.time.temporal.ChronoUnit.DAYS.between(day, today)
        return when {
            days <= 0L -> HomeUiText.playedToday
            days == 1L -> HomeUiText.playedYesterday
            days < 7L -> uiQuantity(R.plurals.home_played_days_ago, days.toInt(), days)
            else -> uiText(R.string.home_played_on, DateTimeFormatter.ofPattern(uiText(R.string.date_month_day), uiLocale).format(day))
        }
    }

    /** 「正在导入 42%」 while bytes are known, else 「正在导入…」. */
    fun importProgress(copied: Long, total: Long): String =
        if (total <= 0L) HomeUiText.importing
        else HomeUiText.importingPrefix + " " + (copied.coerceIn(0L, total) * 100 / total) + "%"

    /** 「已导入 1 个，已在库里 1 个，…」; zero counts are left out. */
    fun importSummary(imported: Int, already: Int, failed: Int): String = listOf(
        R.string.home_imported_count to imported,
        R.string.home_already_count to already,
        R.string.home_failed_count to failed,
    ).filter { it.second > 0 }.joinToString(uiText(R.string.list_separator)) { (id, count) -> uiText(id, count) }

    fun epicInvalid(count: Int): String =
        uiQuantity(R.plurals.home_unreadable_manifests, count, count)

    fun localFound(count: Int): String =
        uiQuantity(R.plurals.home_executables_found, count, count)

    fun status(kind: DesktopKind, unsupportedStatus: String? = null): String = when (kind) {
        DesktopKind.Checking -> HomeUiText.desktopChecking
        DesktopKind.Ready -> HomeUiText.desktopReady
        DesktopKind.NeedComponents -> HomeUiText.desktopNeedComponents
        DesktopKind.Unsupported -> unsupportedStatus ?: HomeUiText.desktopUnsupported
    }

    /** Product sheet and status copy for [DesktopKind.Unsupported]. */
    data class UnsupportedExplain(val status: String, val body: String, val action: String = HomeUiText.seeStreaming)

    fun unsupportedExplain(probe: GpuProbeResult?, hasHost: Boolean): UnsupportedExplain = when {
        probe == null || probe.routeFailed -> UnsupportedExplain(
            HomeUiText.desktopUnsupportedCheckIncomplete, HomeUiText.unsupportedBodyCheckFailed,
        )
        hasHost -> UnsupportedExplain(HomeUiText.desktopUnsupportedPaired, HomeUiText.unsupportedBodyPaired)
        else -> UnsupportedExplain(HomeUiText.desktopUnsupportedNone, HomeUiText.unsupportedBodyNone)
    }

    /** Native routing already checked the driver. The fingerprint status is diagnostic only. */
    fun classify(probe: GpuProbeResult, steamReady: Boolean, needsDriver: Boolean = false): DesktopKind = when {
        probe.routeFailed -> DesktopKind.Unsupported
        probe.route == GpuCapabilityProbe.ROUTE_NONE && needsDriver -> DesktopKind.NeedComponents
        probe.route == GpuCapabilityProbe.ROUTE_NEEDS_COMPONENTS -> DesktopKind.NeedComponents
        probe.route != GpuCapabilityProbe.ROUTE_LOCAL -> DesktopKind.Unsupported
        steamReady -> DesktopKind.Ready
        else -> DesktopKind.NeedComponents
    }
}
