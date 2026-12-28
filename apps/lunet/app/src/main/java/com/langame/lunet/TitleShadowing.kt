package com.langame.lunet

import android.content.Context
import org.json.JSONObject
import java.io.File

/**
 * An id listed by more than one [TitleLibraryLocations] directory of [source]. The listing
 * ([HomeTitles.merge]) shows the copy in [shownDir] (the first candidate, `filesDir`) and hides
 * the ones in [hiddenDirs] (e.g. a copy [LocalGameImporter] wrote to the external directory).
 * A direct launch of a hidden copy is refused natively with `launch_error=title_shadowed`.
 */
internal data class TitleShadow(val source: TitleSource, val id: String, val shownDir: File, val hiddenDirs: List<File>)

/** Detects shadowed ids across the library directories of a source, without changing the listing. */
internal object TitleShadowing {
    /** Stable `launch_error` code of a refused launch of a hidden copy ([GuestLaunchStatus]). */
    const val LAUNCH_ERROR = "title_shadowed"

    /**
     * [listings] are `(libraryDir, ids)` in candidate order, as [HomeTitles.scan] lists them; one
     * entry per id listed by two or more directories, in first-listing order.
     */
    fun detect(source: TitleSource, listings: List<Pair<File, List<String>>>): List<TitleShadow> {
        val dirsById = LinkedHashMap<String, MutableList<File>>()
        for ((dir, ids) in listings) {
            for (id in ids.distinct()) dirsById.getOrPut(id) { mutableListOf() } += dir
        }
        return dirsById.filterValues { it.size > 1 }
            .map { (id, dirs) -> TitleShadow(source, id, dirs.first(), dirs.drop(1)) }
    }

    /** The shadow that hides [title]'s copy, or null when [title] is the listed copy (or unique). */
    fun hiding(title: DirectTitle, shadows: List<TitleShadow>): TitleShadow? = shadows.firstOrNull { shadow ->
        shadow.source == title.source && shadow.id == title.id && shadow.hiddenDirs.any { sameDir(it, title.libraryDir) }
    }

    /**
     * Lists every existing directory of [source] through [ComponentManager.titleLibrary] (the
     * same calls as [HomeTitles.scan]) and returns the shadowed ids. A directory whose listing
     * fails is left out. Blocking; call off the main thread.
     */
    fun scan(context: Context, source: TitleSource): List<TitleShadow> {
        val dirs = TitleLibraryLocations.existing(
            TitleLibraryLocations.candidates(source, context.filesDir, context.getExternalFilesDir(null)),
        )
        val listings = dirs.mapNotNull { dir ->
            runCatching { dir to ids(ComponentManager.titleLibrary(context, source, dir)) }.getOrNull()
        }
        return detect(source, listings)
    }

    private fun ids(result: JSONObject): List<String> {
        val games = result.optJSONArray("games") ?: return emptyList()
        return (0 until games.length()).mapNotNull { games.optJSONObject(it)?.optString("id")?.takeIf(String::isNotBlank) }
    }

    private fun sameDir(a: File, b: File): Boolean =
        runCatching { a.canonicalPath == b.canonicalPath }.getOrDefault(a.absolutePath == b.absolutePath)
}
