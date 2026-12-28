package com.langame.lunet

import java.text.Collator

internal enum class LibraryFilter(private val text: () -> String, val source: WallSource?) {
    All({ HomeUiText.libraryFilterAll }, null), Steam({ HomeUiText.tabSteam }, WallSource.Steam),
    Epic({ HomeUiText.tabEpic }, WallSource.Epic), Gog({ HomeUiText.libraryFilterGog }, WallSource.Gog),
    Arcade({ SystemTab.Arcade.label }, WallSource.Arcade),
    Local({ HomeUiText.libraryFilterLocal }, WallSource.Local);

    val label get() = text()

    fun step(delta: Int) = entries[Math.floorMod(ordinal + delta, entries.size)]
}

internal enum class LibrarySort(private val labelId: Int) {
    Recent(R.string.library_sort_recent), Title(R.string.library_sort_title), Favorites(R.string.library_sort_favorites);

    val label get() = uiText(labelId)
}

internal enum class LibraryLayout(private val labelId: Int, val minimumWidthDp: Int) {
    Covers(R.string.library_layout_covers, 116), Compact(R.string.library_layout_compact, 88), List(R.string.library_layout_list, 340);

    val label get() = uiText(labelId)

    val gapDp get() = if (this == Compact) 9 else 12

    /** On short screens, add columns until the focused poster fits, down to an 80dp cover. */
    fun columns(width: Int, availableHeight: Int, dp: (Int) -> Int): Int {
        val gap = dp(gapDp)
        val preferred = ((width + gap) / (dp(minimumWidthDp) + gap)).coerceAtLeast(1)
        if (availableHeight <= 0 || this == List) return preferred
        val limit = maxOf(dp(80), availableHeight * 2 / 3)
        return maxOf(preferred, (width + gap + limit + gap - 1) / (limit + gap))
    }
}

/** Only local scan results belong in the library. Discovery stays on the home rail. */
internal data class LibraryCatalog(
    val sort: LibrarySort = LibrarySort.Recent,
    val layout: LibraryLayout = LibraryLayout.Covers,
    val favorites: Set<String> = emptySet(),
    val onlyFavorites: Boolean = false,
    val query: String = "",
) {
    fun items(cards: List<WallCard>, filter: LibraryFilter): List<WallCard> {
        if (cards.isEmpty()) return emptyList()
        val terms = if (query.isBlank()) emptyList() else query.trim().split(Regex("\\s+"))
        val matching = cards.filter { card ->
            card.store == null && (filter.source == null || card.source == filter.source) &&
                (!onlyFavorites || card.key in favorites) && terms.all { card.title.contains(it, ignoreCase = true) }
        }
        if (matching.size < 2) return matching
        val recent = HomeWall.order(matching, Int.MAX_VALUE).cards
        return when (sort) {
            LibrarySort.Recent -> recent
            LibrarySort.Favorites -> recent.sortedBy { it.key !in favorites }
            LibrarySort.Title -> {
                val collator = Collator.getInstance(uiLocale)
                recent.sortedWith(compareBy<WallCard, String>(collator) { it.title }.thenBy { it.key })
            }
        }
    }

    fun toggle(card: WallCard): LibraryCatalog {
        if (card.store != null) return this
        return copy(favorites = if (card.key in favorites) favorites - card.key else favorites + card.key)
    }
}
