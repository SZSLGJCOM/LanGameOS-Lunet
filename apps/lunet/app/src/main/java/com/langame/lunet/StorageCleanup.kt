package com.langame.lunet

import java.io.File
import java.io.IOException
import java.nio.file.Files
import java.nio.file.LinkOption

/** Bytes below [file] without following links (unreadable entries count 0). */
internal fun diskUsage(file: File): Long = when {
    Files.isSymbolicLink(file.toPath()) -> 0
    Files.isDirectory(file.toPath(), LinkOption.NOFOLLOW_LINKS) -> file.listFiles().orEmpty().sumOf(::diskUsage)
    Files.isRegularFile(file.toPath(), LinkOption.NOFOLLOW_LINKS) -> file.length()
    else -> 0
}

internal data class CleanupResult(
    val freedBytes: Long = 0,
    val deleted: Int = 0,
    /** Entry name → why it stayed. */
    val skipped: List<Pair<String, String>> = emptyList(),
) {
    operator fun plus(other: CleanupResult) =
        CleanupResult(freedBytes + other.freedBytes, deleted + other.deleted, skipped + other.skipped)
}

/**
 * Deletes the contents of app-owned cache directories, never the directories themselves and
 * nothing outside them. Guard rails:
 *
 * - Only a root listed in [allowedRoots] (compared canonically) that is a real directory.
 * - Symbolic links are never followed: a link is removed as a link, its target stays.
 * - An entry with a lock file, a name of a credential or ownership file, or any change within
 *   [activeWindowMs] (an active task) is skipped, with the reason.
 * - A shared temporary directory is never emptied wholesale: each top-level entry is judged on its
 *   own. The caller has already refused while a session, install or download runs.
 */
internal class StorageCleanup(
    allowedRoots: List<File>,
    private val nowMs: () -> Long = System::currentTimeMillis,
    private val activeWindowMs: Long = ACTIVE_WINDOW_MS,
) {
    private val allowed = allowedRoots.map { it.absoluteFile.normalize() }

    fun clearChildren(root: File, keep: (File) -> Boolean = { false }): CleanupResult {
        val normalized = root.absoluteFile.normalize()
        if (normalized !in allowed) return CleanupResult(skipped = listOf(root.name to uiText(R.string.storage_skip_outside)))
        if (isLink(normalized)) return CleanupResult(skipped = listOf(root.name to uiText(R.string.storage_skip_link)))
        if (!Files.isDirectory(normalized.toPath(), LinkOption.NOFOLLOW_LINKS)) return CleanupResult()
        var result = CleanupResult()
        for (child in normalized.listFiles().orEmpty().sortedBy { it.name }) {
            result += judge(child, keep)
        }
        return result
    }

    /** Bytes [clearChildren] would free now (a dry run with the same rules). */
    fun measure(root: File, keep: (File) -> Boolean = { false }): Long {
        val normalized = root.absoluteFile.normalize()
        if (normalized !in allowed || isLink(normalized) || !isRealDirectory(normalized)) return 0
        return normalized.listFiles().orEmpty().filter { reason(it, keep) == null }.sumOf(::bytes)
    }

    private fun bytes(entry: File): Long = when {
        isLink(entry) -> 0
        isRealDirectory(entry) -> entry.listFiles().orEmpty().sumOf(::bytes)
        else -> entry.length()
    }

    private fun judge(entry: File, keep: (File) -> Boolean): CleanupResult {
        val name = entry.name
        reason(entry, keep)?.let { return CleanupResult(skipped = listOf(name to it)) }
        return try {
            val freed = delete(entry)
            CleanupResult(freedBytes = freed, deleted = 1)
        } catch (_: IOException) {
            CleanupResult(skipped = listOf(name to uiText(R.string.storage_skip_failed)))
        } catch (_: SecurityException) {
            CleanupResult(skipped = listOf(name to uiText(R.string.storage_skip_permission)))
        }
    }

    /** Why [entry] stays, or null to delete it. */
    internal fun reason(entry: File, keep: (File) -> Boolean): String? = when {
        keep(entry) -> uiText(R.string.storage_skip_unrelated)
        isLink(entry) -> null
        PROTECTED.containsMatchIn(entry.name) -> uiText(R.string.storage_skip_credentials)
        LOCK.containsMatchIn(entry.name) -> uiText(R.string.storage_skip_lock)
        isRealDirectory(entry) && entry.listFiles().orEmpty().any { LOCK.containsMatchIn(it.name) } -> uiText(R.string.storage_skip_locked)
        nowMs() - newestChange(entry) < activeWindowMs -> uiText(R.string.storage_skip_recent)
        else -> null
    }

    private fun newestChange(entry: File): Long {
        var newest = entry.lastModified()
        if (isRealDirectory(entry)) {
            for (child in entry.listFiles().orEmpty()) {
                if (!isLink(child)) newest = maxOf(newest, newestChange(child))
            }
        }
        return newest
    }

    /** Deletes [entry] without following links; returns the bytes of regular files removed. */
    private fun delete(entry: File): Long {
        val path = entry.toPath()
        var freed = 0L
        if (isRealDirectory(entry)) {
            for (child in entry.listFiles().orEmpty()) freed += delete(child)
        } else if (Files.isRegularFile(path, LinkOption.NOFOLLOW_LINKS)) {
            freed = entry.length()
        }
        Files.deleteIfExists(path)
        return freed
    }

    private fun isLink(file: File) = Files.isSymbolicLink(file.toPath())

    private fun isRealDirectory(file: File) = Files.isDirectory(file.toPath(), LinkOption.NOFOLLOW_LINKS)

    internal companion object {
        const val ACTIVE_WINDOW_MS = 10L * 60 * 1000

        /** Lock files and X11 display locks. */
        val LOCK = Regex("(?i)(\\.lock|\\.lck|^lock$|^\\.X\\d+-lock$)")

        /** Credentials and ownership files a running guest needs; never treated as cache. */
        val PROTECTED = Regex("(?i)(xauth|^\\.Xauthority|cookie|token|credential|secret|\\.pem$|\\.key$|^owner|" +
            "^\\.X11-unix$|^\\.ICE-unix$|^\\.ssh$|^\\.gnupg$|keyring|^pulse)")
    }
}
