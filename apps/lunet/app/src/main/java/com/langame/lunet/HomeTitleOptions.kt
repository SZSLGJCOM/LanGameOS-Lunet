package com.langame.lunet

internal object HomeTitleOptions {
    enum class Entry { Rename, Cover, AddToHomeScreen }

    fun entries(shortcutsOn: Boolean): List<Entry> =
        buildList {
            add(Entry.Rename)
            add(Entry.Cover)
            if (shortcutsOn) add(Entry.AddToHomeScreen)
        }

    /**
     * Labels of the 「换封面」 list, one per [paths] entry (paths relative to the game folder,
     * `/`-separated, as [LocalCoverArt.Candidate.path]): just the file name. When two names match
     * (ignoring case), each one in a subfolder gets its parent folder in brackets, 「cover.jpg（art）」,
     * and one at the top of the game folder gets [HomeUiText.titleCoverTopFolder], 「cover.jpg（最外层）」. Labels that would still collide fall
     * back to the relative path, so every row stays distinguishable.
     */
    fun coverLabels(paths: List<String>): List<String> {
        fun name(p: String) = p.trimEnd('/').substringAfterLast('/')
        fun parent(p: String) = p.trimEnd('/').substringBeforeLast('/', "").substringAfterLast('/')
        val dupNames = paths.groupingBy { name(it).lowercase() }.eachCount().filterValues { it > 1 }.keys
        val first = paths.map { p ->
            val n = name(p)
            val dir = parent(p)
            when {
                n.lowercase() !in dupNames -> n
                dir.isEmpty() -> uiText(R.string.label_detail, n, HomeUiText.titleCoverTopFolder)
                else -> uiText(R.string.label_detail, n, dir)
            }
        }
        val clash = first.groupingBy { it.lowercase() }.eachCount().filterValues { it > 1 }.keys
        return first.mapIndexed { i, label -> if (label.lowercase() in clash) paths[i] else label }
    }
}
