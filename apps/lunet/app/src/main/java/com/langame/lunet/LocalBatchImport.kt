package com.langame.lunet

import java.io.File

/**
 * Batch import of a picked folder that holds several games side by side (`Games/A`, `Games/B`):
 * [plan] decides from names only (no file is read) whether the folder is one game or a
 * collection; [run] imports each game folder with [LocalGameImports.importLocal] one after the
 * other, so every game gets its own staging, journal and roll-back exactly as a single import.
 *
 * A collection is: no `.exe` directly in the folder, and at least two sub-folders that each have
 * an `.exe` directly inside. A sub-folder named like a part of one game (`bin`, `x64`, `Engine`,
 * `Redist`, …) makes the whole folder one game again, so a single game whose executables sit in
 * sub-folders is never split.
 */
internal object LocalBatchImport {
    /** More than this many games in one pick is refused as a mistake (whole drives). */
    const val MAX_GAMES = 32
    private val PART_OF_ONE_GAME = setOf(
        "bin", "bin32", "bin64", "binaries", "x64", "x86", "win32", "win64", "windows", "engine", "tools",
        "redist", "_commonredist", "commonredist", "directx", "vcredist", "support", "launcher", "plugins",
        "mono", "data", "crashreport", "crashreporter", "easyanticheat", "battleye", "system", "program",
    )

    sealed interface Plan {
        /** Import the picked folder as one game. */
        data object Single : Plan
        /** Import each of [games] as its own title. */
        data class Collection(val games: List<ImportNode>) : Plan
        /** Looks like a collection but has more than [MAX_GAMES] game folders. */
        data class TooMany(val count: Int) : Plan
    }

    fun plan(root: ImportNode): Plan {
        val children = runCatching { root.children() }.getOrNull() ?: return Plan.Single
        if (children.any { !it.isDirectory && isExe(it.name) }) return Plan.Single
        val games = children.filter { it.isDirectory && !it.name.startsWith(".") }.filter { dir ->
            runCatching { dir.children() }.getOrNull().orEmpty().any { !it.isDirectory && isExe(it.name) }
        }
        if (games.size < 2) return Plan.Single
        if (games.any { it.name.lowercase() in PART_OF_ONE_GAME }) return Plan.Single
        if (games.size > MAX_GAMES) return Plan.TooMany(games.size)
        return Plan.Collection(games)
    }

    private fun isExe(name: String) = name.endsWith(".exe", ignoreCase = true) && !name.startsWith(".")

    /**
     * Imports [games] into [gamesDir] in order. A game whose id [shadowed] says is already in the
     * internal library is skipped (it is reported by the caller); [cancel] stops before the next
     * game and inside the current copy. [progress] gets the index of the game being copied.
     */
    fun run(
        games: List<ImportNode>,
        gamesDir: File?,
        source: TitleSource = TitleSource.Local,
        otherLibraries: List<File> = emptyList(),
        shadowed: (String) -> Boolean = { false },
        progress: (index: Int, count: Int, copied: Long, total: Long) -> Unit = { _, _, _, _ -> },
        cancel: () -> Boolean = { false },
    ): BatchResult {
        val results = ArrayList<LocalGameImportResult>()
        val skipped = ArrayList<String>()
        for ((i, game) in games.withIndex()) {
            if (cancel()) break
            val id = DirectTitleIds.fromFolderName(game.name)
            if (id != null && shadowed(id)) {
                skipped += id
                continue
            }
            val copy = id?.let { StorageVolumes.localCopy(it, otherLibraries) }
            results += if (id != null && copy != null) {
                LocalGameImportResult.AlreadyImported(DirectTitle(source, requireNotNull(copy.parentFile), id), copy)
            } else {
                LocalGameImports.importLocal(game, gamesDir, id = id, sourceTag = source, cancel = cancel,
                    progress = { copied, total -> progress(i, games.size, copied, total) })
            }
        }
        return BatchResult(results, skipped, cancelled = cancel())
    }

    data class BatchResult(val results: List<LocalGameImportResult>, val shadowed: List<String>, val cancelled: Boolean)
}
