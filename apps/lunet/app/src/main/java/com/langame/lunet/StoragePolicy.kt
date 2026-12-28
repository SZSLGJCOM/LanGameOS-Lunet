package com.langame.lunet

import java.util.Locale

/**
 * Rules of the storage page and the low-space reminder. Pure (no Android types).
 *
 * What the page may free is fixed here, item by item, with what each one deletes, what it keeps
 * and whether that can be undone ([ActionEffect]). Games, saves and Wine prefixes, logins, app
 * settings, components in use and download breakpoints are never part of a clean-up ([KEPT]).
 */
internal enum class StorageArea(private val labelId: Int) {
    Games(R.string.storage_games),
    Prefixes(R.string.storage_prefixes),
    Components(R.string.storage_components),
    Downloads(R.string.storage_downloads),
    Caches(R.string.storage_cache),
    Diagnostics(R.string.storage_diagnostics),
    Other(R.string.storage_other);

    val label: String get() = uiText(labelId)
}

internal data class ActionEffect(val removes: String, val keeps: String, val recoverable: String) {
    fun lines(): String = uiText(R.string.storage_effects, removes, keeps, recoverable)
}

internal enum class CleanupItem(
    private val labelId: Int, val safe: Boolean,
    private val removesId: Int, private val keepsId: Int, private val recoveryId: Int,
) {
    UnusedComponents(R.string.storage_unused, true,
        R.string.storage_unused_removes, R.string.storage_unused_keeps, R.string.storage_unused_recover),
    SharePackages(R.string.storage_exports, true,
        R.string.storage_exports_removes, R.string.storage_exports_keeps, R.string.storage_exports_recover),
    SessionTemp(R.string.storage_session_temp, true,
        R.string.storage_session_temp_removes, R.string.storage_session_temp_keeps, R.string.storage_session_temp_recover),
    ArtCache(R.string.storage_art_cache, true,
        R.string.storage_art_cache_removes, R.string.storage_art_cache_keeps, R.string.storage_art_cache_recover),
    DesktopBreakpoint(R.string.storage_desktop_install, false,
        R.string.storage_desktop_install_removes, R.string.storage_desktop_install_keeps, R.string.storage_desktop_install_recover);

    val label: String get() = uiText(labelId)
    val effect: ActionEffect get() = ActionEffect(uiText(removesId), uiText(keepsId), uiText(recoveryId))

    companion object {
        /** Default selection: only the [safe] items. */
        val DEFAULT: Set<CleanupItem> = entries.filter { it.safe }.toSet()
    }
}

/** Kept on purpose; the page lists them with the reason. */
internal data class KeptItem(val label: String, val reason: String)

internal object StoragePolicy {
    /** First thing on the clean-up page. */
    val PROMISE get() = uiText(R.string.storage_cleanup_notice)

    val KEPT get() = listOf(
        KeptItem(uiText(R.string.storage_games), uiText(R.string.storage_games_reason)),
        KeptItem(uiText(R.string.storage_prefixes), uiText(R.string.storage_prefixes_reason)),
        KeptItem(uiText(R.string.storage_component_downloads), uiText(R.string.storage_component_downloads_reason)),
        KeptItem(uiText(R.string.storage_linux_runtime), uiText(R.string.storage_linux_runtime_reason)),
        KeptItem(uiText(R.string.storage_diagnostics), uiText(R.string.storage_diagnostics_reason)),
    )

    val SESSION_LIVE get() = uiText(R.string.storage_session_live)
    val INSTALLING get() = uiText(R.string.storage_installing)

    /** Why clean-up must not run now, or null. */
    fun blocker(sessionLive: Boolean, installing: Boolean): String? = when {
        sessionLive -> SESSION_LIVE
        installing -> INSTALLING
        else -> null
    }

    /** Known bytes of [selected]; items whose size is only known after the clean-up count 0. */
    fun estimate(selected: Set<CleanupItem>, sizes: Map<CleanupItem, Long?>): Long =
        selected.sumOf { sizes[it] ?: 0L }

    fun size(bytes: Long): String = when {
        bytes < 1024L * 1024 -> String.format(Locale.ROOT, "%.0f KB", bytes / 1024.0)
        bytes < 1024L * 1024 * 1024 -> String.format(Locale.ROOT, "%.0f MB", bytes / 1048576.0)
        else -> String.format(Locale.ROOT, "%.1f GB", bytes / 1073741824.0)
    }
}

/** Free-space level before a launch and on the storage page. */
internal object LowSpace {
    enum class Level { Ok, Low, Critical }

    const val LOW_BYTES = 2L * 1024 * 1024 * 1024
    const val CRITICAL_BYTES = 512L * 1024 * 1024

    /** [needBytes]: what the next step is known to write, when known. */
    fun level(freeBytes: Long, needBytes: Long? = null): Level = when {
        freeBytes < CRITICAL_BYTES -> Level.Critical
        needBytes != null && freeBytes < needBytes + CRITICAL_BYTES -> Level.Critical
        freeBytes < LOW_BYTES -> Level.Low
        else -> Level.Ok
    }

    fun title(level: Level) = if (level == Level.Critical) uiText(R.string.storage_critical) else uiText(R.string.storage_low)

    fun message(level: Level, freeBytes: Long): String = when (level) {
        Level.Critical -> uiText(R.string.storage_critical_desc, StoragePolicy.size(freeBytes))
        Level.Low -> uiText(R.string.storage_low_desc, StoragePolicy.size(freeBytes))
        Level.Ok -> uiText(R.string.storage_available, StoragePolicy.size(freeBytes))
    }
}
