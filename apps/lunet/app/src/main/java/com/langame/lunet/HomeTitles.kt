package com.langame.lunet

import android.content.Context
import org.json.JSONArray
import org.json.JSONObject
import java.io.File

/**
 * One row of [ComponentManager.titleLibrary] (Rust `TitleEntry`), with the directory it was
 * listed from: [DirectTitle] needs that directory to start it.
 */
internal data class TitleRow(
    val source: TitleSource,
    val libraryDir: File,
    val id: String,
    val title: String,
    val installDir: String = "",
    val exe: String? = null,
    val machine: String? = null,
    val launchable: Boolean = false,
    val error: String? = null,
    val detail: String? = null,
    val epic: EpicListing? = null,
    val manifestProduct: EpicProduct? = null,
) {
    fun directTitle(): DirectTitle = DirectTitle(source, libraryDir, id)
}

/**
 * Result of listing every existing library directory of one source. [shadowed]: ids listed by
 * more than one directory ([TitleShadowing.detect]); [rows] keep only the first (internal) copy.
 */
internal data class TitleScan(
    val rows: List<TitleRow>,
    val invalid: List<String>,
    val failure: String? = null,
    val shadowed: List<TitleShadow> = emptyList(),
    val epic: EpicStoreState? = null,
)

/**
 * Display and launch rules for the Local / Epic home tabs. Only what the listing reports goes in:
 * a row is offered as startable only when Rust says `launchable` and gives no `error` code.
 */
internal object HomeTitles {
    /** Startable right now (the same check native repeats at start). */
    fun canLaunch(row: TitleRow): Boolean = row.launchable && row.error == null

    /** Short line under the tile. */
    fun status(row: TitleRow): String = if (canLaunch(row)) HomeUiText.titleReady else blockedLabel(row.error)

    /** Why a row cannot start, by the `launch_error` code of the listing. */
    fun blockedLabel(code: String?): String = FailureHelp.forTitle(code).label

    /** First letter or digit of [title] (upper-cased; CJK kept), for tiles without art; null when there is none. */
    fun monogram(title: String): String? {
        var i = 0
        while (i < title.length) {
            val cp = title.codePointAt(i)
            if (Character.isLetterOrDigit(cp)) return String(Character.toChars(cp)).uppercase()
            i += Character.charCount(cp)
        }
        return null
    }

    /** Merges listings of several directories; the first directory wins on a repeated id. */
    fun merge(listings: List<List<TitleRow>>): List<TitleRow> = listings.flatten().distinctBy { it.id }

    fun mergeSteam(games: List<SteamGame>): List<SteamGame> =
        games.distinctBy { it.appId }.sortedBy { it.title.lowercase() }

    /** Directory shown to the player for copying games in: the app's external one when present. */
    fun shownDir(candidates: List<File>): File? = candidates.lastOrNull()

    /**
     * Lists every existing directory of [source]; a failing directory does not hide the others.
     * Shadowed ids come from these same listings through [TitleShadowing.detect] (what
     * [TitleShadowing.scan] would list again with a second round of native calls).
     */
    fun scan(context: Context, source: TitleSource): TitleScan {
        val candidates = TitleLibraryLocations.candidates(source, context.filesDir, context.getExternalFilesDir(null))
        // The directory the player copies into: create it so it can be found from a file manager.
        shownDir(candidates)?.let { runCatching { it.mkdirs() } }
        val listings = mutableListOf<Pair<File, List<TitleRow>>>()
        val invalid = mutableListOf<String>()
        var failure: String? = null
        for (dir in TitleLibraryLocations.existing(candidates)) {
            runCatching { ComponentManager.titleLibrary(context, source, dir) }
                .onSuccess { result ->
                    listings += dir to rows(result.optJSONArray("games"), source, dir)
                    strings(result.optJSONArray("invalid")).forEach { invalid += it }
                }
                .onFailure { failure = it.message ?: it.javaClass.simpleName }
        }
        val local = assemble(source, listings, invalid, failure)
        return if (source == TitleSource.Epic) EpicStore.scan(context, local) else local
    }

    /** [scan] without the native calls: merged rows plus the shadowed ids of the same listings. */
    fun assemble(source: TitleSource, listings: List<Pair<File, List<TitleRow>>>, invalid: List<String> = emptyList(), failure: String? = null): TitleScan =
        TitleScan(
            merge(listings.map { it.second }), invalid, failure,
            TitleShadowing.detect(source, listings.map { (dir, rows) -> dir to rows.map(TitleRow::id) }),
        )

    /** The shadow hiding [title]'s copy in [scan] ([TitleShadowing.hiding]); null for a listed copy. */
    fun hiddenBy(title: DirectTitle, scan: TitleScan?): TitleShadow? =
        scan?.let { TitleShadowing.hiding(title, it.shadowed) }

    /**
     * Tab note for a scan with shadowed copies: what happens and what to do, then up to
     * [SHADOW_NOTE_TITLES] of the shown titles. Null when nothing is shadowed.
     */
    fun shadowNote(scan: TitleScan?): String? {
        val found = scan ?: return null
        val shadowed = found.shadowed
        if (shadowed.isEmpty()) return null
        val titles = shadowed.map { shadow -> found.rows.firstOrNull { it.id == shadow.id }?.title ?: shadow.id }
        val shown = titles.take(SHADOW_NOTE_TITLES).joinToString(uiText(R.string.name_separator))
        return HomeUiText.titleShadowedNote + shown + if (titles.size > SHADOW_NOTE_TITLES) "…" else ""
    }

    const val SHADOW_NOTE_TITLES = 3

    private fun rows(array: JSONArray?, source: TitleSource, dir: File): List<TitleRow> {
        if (array == null) return emptyList()
        return List(array.length()) { array.optJSONObject(it) }.filterNotNull().mapNotNull { row(it, source, dir) }
    }

    private fun row(obj: JSONObject, fallback: TitleSource, dir: File): TitleRow? {
        val id = obj.optString("id").takeIf { it.isNotBlank() } ?: return null
        val source = TitleSource.fromId(obj.optString("source")) ?: fallback
        return TitleRow(
            source = source,
            libraryDir = dir,
            id = id,
            title = obj.optString("title").ifBlank { id },
            installDir = obj.optString("installDir"),
            exe = obj.optNullable("exe"),
            machine = obj.optNullable("machine"),
            launchable = obj.optBoolean("launchable", false),
            error = obj.optNullable("error"),
            detail = obj.optNullable("detail"),
            manifestProduct = if (source == TitleSource.Epic) {
                EpicProduct.from(obj.opt("namespace") as? String, obj.opt("catalogItemId") as? String, id)
            } else null,
        )
    }

    private fun JSONObject.optNullable(key: String): String? =
        if (isNull(key)) null else optString(key).takeIf { it.isNotBlank() }

    private fun strings(array: JSONArray?): List<String> =
        if (array == null) emptyList() else List(array.length()) { array.optString(it) }.filter { it.isNotBlank() }
}

/** Per-title start times for the home rail. Arcade and desktop ids use separate prefixes. */
internal class TitleRecentStore(context: Context) {
    private val prefs = context.getSharedPreferences(PREFS, 0)

    fun startedAt(row: TitleRow): Long = prefs.getLong(key(row), 0L)

    fun startedAt(game: ArcadeGame): Long = prefs.getLong(game.wallKey, 0L)

    fun record(game: ArcadeGame) {
        prefs.edit().putLong(game.wallKey, System.currentTimeMillis()).apply()
    }

    fun record(row: TitleRow, nowMs: Long = System.currentTimeMillis()) {
        prefs.edit().putLong(key(row), nowMs).apply()
    }

    private fun key(row: TitleRow) = "${row.source.id}:${row.id}"

    private companion object {
        const val PREFS = "lunet_title_recent"
    }
}

/**
 * Rust readiness profiles (`status.profiles.<name>`) of the home session types. D3D11 (Local /
 * Epic direct start) has its own `d3d11` profile; vkcube readiness does not stand in for it.
 */
internal object HomeReadiness {
    const val READY = "ready"

    fun profileName(type: GuestSessionType): String = when (type) {
        GuestSessionType.STEAM, GuestSessionType.X11ECHO, GuestSessionType.XIMECHO -> "steam"
        GuestSessionType.VKCUBE -> "vkcube"
        GuestSessionType.D3D11 -> "d3d11"
        GuestSessionType.DESKTOP -> "desktop"
    }

    /** Product session types whose profile reads `ready`; [readiness] is `profiles.optString`. */
    fun readyTypes(readiness: (String) -> String?): Set<GuestSessionType> =
        GuestSessionType.entries.filter {
            it != GuestSessionType.X11ECHO && it != GuestSessionType.XIMECHO && readiness(profileName(it)) == READY
        }.toSet()

    /** Local / Epic titles start only on a ready `d3d11` profile. */
    fun canStartTitles(readyTypes: Set<GuestSessionType>): Boolean = GuestSessionType.D3D11 in readyTypes
}
