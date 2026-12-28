package com.langame.lunet

import java.io.File
import java.io.IOException
import java.nio.file.DirectoryIteratorException
import java.nio.file.Files
import java.nio.file.LinkOption

/** The picker suggests files. Rust verifies and records the choice, then resolves it on every scan. */
internal object LocalExePick {
    val TITLE get() = uiText(R.string.library_choose_exe)
    val NONE_FOUND get() = uiText(R.string.library_no_exe)

    private const val MAX_RESULTS = 200
    private const val MAX_VISITS = 800
    private const val MAX_DEPTH = 6

    fun offersChoice(row: TitleRow): Boolean =
        row.source == TitleSource.Local && (row.error == "exe_not_found" || row.error == "install_dir_missing")

    fun candidates(gamesDir: File, id: String, limit: Int = MAX_RESULTS): List<String> {
        if (!DirectTitleIds.isValid(id)) return emptyList()
        val install = File(gamesDir, id)
        if (!isRealDir(install)) return emptyList()
        val cap = limit.coerceAtMost(MAX_RESULTS).coerceAtLeast(0)
        if (cap == 0) return emptyList()
        val found = ArrayList<String>()
        var visits = 0
        fun walk(dir: File, rel: String, depth: Int) {
            if (found.size >= cap || visits >= MAX_VISITS || depth > MAX_DEPTH) return
            for (child in listChildren(dir, depth == 0)) {
                if (found.size >= cap || visits >= MAX_VISITS) return
                val name = child.name
                if (name.startsWith(".") || name.contains('\\')) continue
                visits++
                val childRel = if (rel.isEmpty()) name else "$rel/$name"
                when {
                    isRealDir(child) -> walk(child, childRel, depth + 1)
                    isRealFile(child) && name.lowercase().endsWith(".exe") -> {
                        if (ExecutableDetector.isWindowsProgram(install, childRel)) found += childRel
                    }
                }
            }
        }
        walk(install, "", 0)
        return found.sorted()
    }

    private fun listChildren(dir: File, root: Boolean): List<File> = try {
        Files.newDirectoryStream(dir.toPath()).use { stream ->
            stream.map { it.toFile() }.sortedBy { it.name.lowercase() }
        }
    } catch (e: IOException) {
        if (root) throw e
        emptyList()
    } catch (e: DirectoryIteratorException) {
        if (root) throw e
        emptyList()
    }

    private fun isRealDir(file: File): Boolean =
        Files.isDirectory(file.toPath(), LinkOption.NOFOLLOW_LINKS)

    private fun isRealFile(file: File): Boolean =
        Files.isRegularFile(file.toPath(), LinkOption.NOFOLLOW_LINKS)
}
