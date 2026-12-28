package com.langame.lunet

import java.io.File
import java.io.IOException
import java.nio.file.DirectoryIteratorException
import java.nio.file.Files
import java.nio.file.LinkOption.NOFOLLOW_LINKS
import java.nio.file.NoSuchFileException
import java.nio.file.Path
import java.nio.file.attribute.BasicFileAttributes
import java.security.MessageDigest

internal enum class EpicVerifyIssue { NO_MANIFEST, AMBIGUOUS, UNSUPPORTED, INVALID, UNREADABLE, CANCELLED }

/**
 * [checked] includes [damaged]. [missing] excludes absent files with install tags ([optional]),
 * since the imported game does not tell us which languages or optional packs were selected.
 * A non-null [issue] means the counts are partial. Zero checked files never proves integrity.
 */
internal data class EpicVerifyResult(
    val checked: Int,
    val damaged: Int,
    val missing: Int,
    val optional: Int,
    val issue: EpicVerifyIssue?,
)

internal class EpicVerifyFailure(val issue: EpicVerifyIssue) : Exception()

/** Compares a single, idle installation with its local build manifest. No directory-wide scan. */
internal object EpicVerify {
    private val manifestName = Regex(
        """(?:[a-f0-9]{32}|[a-f0-9]{8}(?:-[a-f0-9]{4}){3}-[a-f0-9]{12})\.manifest""",
        RegexOption.IGNORE_CASE,
    )

    fun check(directory: File, active: () -> Boolean, progress: (Int, Int) -> Unit): EpicVerifyResult {
        var checked = 0
        var damaged = 0
        var missing = 0
        var optional = 0
        fun ensureActive() {
            if (Thread.currentThread().isInterrupted || !active()) throw EpicVerifyFailure(EpicVerifyIssue.CANCELLED)
        }
        val issue = try {
            ensureActive()
            val root = directory.absoluteFile
            if (root != root.canonicalFile || !Files.isDirectory(root.toPath(), NOFOLLOW_LINKS)) {
                throw EpicVerifyFailure(EpicVerifyIssue.UNREADABLE)
            }
            val manifest = findManifest(root.toPath(), ::ensureActive)
            val entries = EpicVerifyManifest.read(manifest, ::ensureActive)
            val digest = MessageDigest.getInstance("SHA-1")
            val buffer = ByteArray(256 * 1024)
            val step = (entries.size / 200).coerceAtLeast(1)
            progress(0, entries.size)
            for ((index, entry) in entries.withIndex()) {
                ensureActive()
                val path = installedFile(root.toPath(), entry.name)
                if (path == null) {
                    if (entry.tagged) optional++ else missing++
                } else {
                    if (!matches(path, entry, digest, buffer, ::ensureActive)) damaged++
                    checked++
                }
                val done = index + 1
                if (done % step == 0 || done == entries.size) progress(done, entries.size)
            }
            ensureActive()
            null
        } catch (error: EpicVerifyFailure) {
            error.issue
        } catch (_: IOException) {
            EpicVerifyIssue.UNREADABLE
        } catch (_: DirectoryIteratorException) {
            EpicVerifyIssue.UNREADABLE
        } catch (_: SecurityException) {
            EpicVerifyIssue.UNREADABLE
        }
        return EpicVerifyResult(checked, damaged, missing, optional, issue)
    }

    private fun attributes(path: Path): BasicFileAttributes? = try {
        Files.readAttributes(path, BasicFileAttributes::class.java, NOFOLLOW_LINKS)
    } catch (_: NoSuchFileException) {
        null
    }

    private fun findManifest(root: Path, ensureActive: () -> Unit): Path {
        val store = root.resolve(".egstore")
        val info = attributes(store) ?: throw EpicVerifyFailure(EpicVerifyIssue.NO_MANIFEST)
        if (!info.isDirectory) throw EpicVerifyFailure(EpicVerifyIssue.INVALID)
        var candidate: Path? = null
        Files.newDirectoryStream(store).use { children ->
            for ((index, child) in children.withIndex()) {
                ensureActive()
                if (index >= 4096) throw EpicVerifyFailure(EpicVerifyIssue.UNSUPPORTED)
                if (!child.fileName.toString().endsWith(".manifest", ignoreCase = true)) continue
                // An update or DLC may leave several builds. Do not pick one by timestamp.
                if (candidate != null) throw EpicVerifyFailure(EpicVerifyIssue.AMBIGUOUS)
                candidate = child
            }
        }
        val path = candidate ?: throw EpicVerifyFailure(EpicVerifyIssue.NO_MANIFEST)
        if (!manifestName.matches(path.fileName.toString())) throw EpicVerifyFailure(EpicVerifyIssue.UNSUPPORTED)
        if (attributes(path)?.isRegularFile != true) throw EpicVerifyFailure(EpicVerifyIssue.INVALID)
        return path
    }

    /** Check each component without following links, including links to absent targets. */
    private fun installedFile(root: Path, name: String): Path? {
        var current = root
        val parts = name.split('/')
        for ((index, part) in parts.withIndex()) {
            current = current.resolve(part)
            val info = attributes(current) ?: return null
            val safe = if (index == parts.lastIndex) info.isRegularFile else info.isDirectory
            if (!safe) throw EpicVerifyFailure(EpicVerifyIssue.INVALID)
        }
        return current
    }

    private fun matches(
        path: Path,
        entry: EpicVerifyManifest.Entry,
        digest: MessageDigest,
        buffer: ByteArray,
        ensureActive: () -> Unit,
    ): Boolean {
        digest.reset()
        Files.newInputStream(path, NOFOLLOW_LINKS).use { input ->
            var remaining = entry.bytes
            while (remaining > 0) {
                ensureActive()
                val count = input.read(buffer, 0, minOf(remaining, buffer.size.toLong()).toInt())
                if (count < 0) return false
                digest.update(buffer, 0, count)
                remaining -= count
            }
            return input.read() < 0 && digest.digest().contentEquals(entry.sha1)
        }
    }
}
