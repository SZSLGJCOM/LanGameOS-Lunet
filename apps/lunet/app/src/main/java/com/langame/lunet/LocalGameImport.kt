package com.langame.lunet

import java.io.File
import java.io.FileOutputStream
import java.io.IOException
import java.io.InputStream
import java.nio.charset.StandardCharsets
import java.nio.file.FileVisitResult
import java.nio.file.Files
import java.nio.file.LinkOption
import java.nio.file.Path
import java.nio.file.SimpleFileVisitor
import java.nio.file.StandardCopyOption
import java.nio.file.attribute.BasicFileAttributes
import java.util.UUID
import java.util.concurrent.Semaphore

/*
 * Pure (JVM-testable) half of [LocalGameImporter]: copies a game tree into the real directories
 * that [TitleLibraryLocations] / Rust `title_library` scan, so a [DirectTitle] can bind it into the
 * guest. SAF trees of [LocalGameStore] cannot be bound; this is the copy step between them.
 * The app imports into the external-files candidates (`getExternalFilesDir(null)/games|epic`);
 * the engine itself writes only below the root it is given, including staging and journals.
 *
 * - Local: `<gamesDir>/<id>/…` where `<id>` is a single title id ([DirectTitleIds]).
 * - Epic: `<epicDir>/Manifests/<file>.item` plus `<epicDir>/<folder>/…`, `<folder>` being the
 *   name Rust `EpicItem::folders` resolves (last part of `InstallLocation`, else
 *   `MandatoryAppFolderName`). The Windows path in the manifest is never followed.
 *
 * Copies are staged in `<root>/.lunet-import-<uuid>/` (a leading dot is never a title id, so a
 * half copy is never listed) and moved into place with same-directory renames. A journal in
 * the staging directory lets [LocalGameImports.recover] undo an import interrupted by a process
 * death. Nothing is ever written into the source tree.
 */

/** One entry of an import source: a SAF document or a plain file. */
internal interface ImportNode {
    val name: String
    val isDirectory: Boolean
    /** Bytes; negative when the provider does not report a size. */
    val size: Long
    fun children(): List<ImportNode>
    fun open(): InputStream
}

/** A real directory or file as an import source. Symbolic links are refused, never followed. */
internal class FileImportNode(private val file: File) : ImportNode {
    override val name: String get() = file.name
    override val isDirectory: Boolean get() = Files.isDirectory(file.toPath(), LinkOption.NOFOLLOW_LINKS)
    override val size: Long get() = if (isDirectory) 0 else file.length()

    override fun children(): List<ImportNode> {
        val entries = file.listFiles() ?: throw IOException(uiText(R.string.files_list_failed, file.name))
        return entries.sortedBy { it.name }.map { child ->
            if (Files.isSymbolicLink(child.toPath())) {
                throw ImportFailure(ImportFailureReason.UnsafeEntry, uiText(R.string.files_link, child.name))
            }
            FileImportNode(child)
        }
    }

    override fun open(): InputStream = Files.newInputStream(file.toPath(), LinkOption.NOFOLLOW_LINKS)
}

/** What to do when the target title already exists in the library. */
internal enum class ImportConflict {
    /** Leave the existing copy untouched and report [LocalGameImportResult.AlreadyImported]. */
    Skip,
    /** Swap in the new copy; the old one is restored if the swap fails. */
    Replace,
    /** Local only: import under the next free id (`Name (2)`). Epic treats it as [Skip]. */
    KeepBoth,
}

/** Stable failure codes of an import; [code] is safe to log or map to UI copy. */
internal enum class ImportFailureReason(val code: String) {
    InvalidId("invalid_id"),
    SourceUnreadable("source_unreadable"),
    UnsafeEntry("unsafe_entry"),
    EmptySource("empty_source"),
    TooManyEntries("too_many_entries"),
    NoSpace("no_space"),
    TargetOccupied("target_occupied"),
    ManifestInvalid("manifest_invalid"),
    InstallIncomplete("install_incomplete"),
    InstallDirMissing("install_dir_missing"),
    Busy("busy"),
    Cancelled("cancelled"),
    Io("io_error"),
}

internal class ImportFailure(val reason: ImportFailureReason, val detail: String) : Exception(detail)

internal sealed interface LocalGameImportResult {
    val source: TitleSource

    /** Copied into [installDir]; [title] starts it with `startSession(title = …)`. */
    data class Imported(
        val title: DirectTitle,
        val installDir: File,
        val files: Int,
        val bytes: Long,
        val replaced: Boolean,
    ) : LocalGameImportResult {
        override val source: TitleSource get() = title.source
    }

    /** The library already had this title ([ImportConflict.Skip]); nothing was copied. */
    data class AlreadyImported(val title: DirectTitle, val installDir: File) : LocalGameImportResult {
        override val source: TitleSource get() = title.source
    }

    /** Nothing changed in the library. [id] is the title id when it was known. */
    data class Failed(
        override val source: TitleSource,
        val id: String?,
        val reason: ImportFailureReason,
        val detail: String,
    ) : LocalGameImportResult
}

/** Copied bytes / expected bytes (expected is a lower bound when the provider omits sizes). */
internal typealias ImportProgress = (copiedBytes: Long, totalBytes: Long) -> Unit

/** The fields of an Epic `.item` manifest the import needs (Rust `title_library::EpicItem`). */
internal data class EpicManifest(
    val appName: String,
    val installLocation: String,
    val mandatoryAppFolderName: String,
    val incomplete: Boolean,
    /** `bIsApplication != false && bIsExecutable != false` (DLC and engines are not titles). */
    val isTitle: Boolean,
)

/** Title ids and folder names accepted by Rust `title_library` (`title_id` / `safe_part`). */
internal object DirectTitleIds {
    /** Generated ids stay well below the 255-byte file name limit. */
    const val MAX_ID_BYTES = 128

    fun isValid(id: String): Boolean =
        id.isNotEmpty() && id != "." && id != ".." && !id.startsWith('.') &&
            id.none { it == '/' || it == '\\' || it == '\u0000' } &&
            id.toByteArray(StandardCharsets.UTF_8).size <= 255

    /**
     * Id for a game folder named [name]: separators, `:` (a PRoot bind separator) and control
     * characters become `_`, leading dots and surrounding blanks are dropped. Null when nothing
     * usable is left.
     */
    fun fromFolderName(name: String): String? {
        val mapped = buildString {
            for (c in name) append(if (c == '/' || c == '\\' || c == ':' || c.isISOControl()) '_' else c)
        }
        val id = truncateUtf8(mapped.trim().trimStart('.').trim(), MAX_ID_BYTES).trim()
        return id.takeIf { isValid(it) }
    }

    /** [base], else `base (2)`, `base (3)`, …; null when 999 names are taken. */
    fun nextFree(base: String, taken: (String) -> Boolean): String? {
        if (isValid(base) && !taken(base)) return base
        for (n in 2..999) {
            val suffix = " ($n)"
            val candidate = truncateUtf8(base, MAX_ID_BYTES - suffix.length).trim() + suffix
            if (isValid(candidate) && !taken(candidate)) return candidate
        }
        return null
    }

    /** Install folder names inside `epicDir`, best first (Rust `EpicItem::folders`). */
    fun epicFolders(installLocation: String, mandatoryAppFolderName: String): List<String> {
        val last = installLocation.trimEnd('/', '\\').split('/', '\\').last()
        val out = mutableListOf<String>()
        for (name in listOf(last, mandatoryAppFolderName)) {
            if (isValid(name) && name !in out) out += name
        }
        return out
    }

    private fun truncateUtf8(text: String, maxBytes: Int): String {
        var bytes = 0
        val out = StringBuilder()
        var i = 0
        while (i < text.length) {
            val cp = text.codePointAt(i)
            val len = String(Character.toChars(cp)).toByteArray(StandardCharsets.UTF_8).size
            if (bytes + len > maxBytes) break
            out.appendCodePoint(cp)
            bytes += len
            i += Character.charCount(cp)
        }
        return out.toString()
    }
}

/** Copy engine shared by local and Epic imports. Callers run it off the main thread. */
internal object LocalGameImports {
    const val STAGING_PREFIX = ".lunet-import-"
    const val EPIC_MANIFESTS = "Manifests"

    /** The preflight and copy must pick the same source. Prefer the launcher layout over loose items. */
    fun <T> epicManifestFolder(children: List<T>, directoryName: (T) -> String?): T? =
        children.firstOrNull { directoryName(it).equals(EPIC_MANIFESTS, ignoreCase = true) }
    /** Free space kept beyond the copy. */
    const val SPACE_MARGIN = 64L * 1024 * 1024
    const val MAX_ENTRIES = 500_000
    const val MAX_DEPTH = 64
    const val MAX_MANIFEST = 1024 * 1024
    /** Launch-argument files of local titles, next to the game folders ([LaunchArgsFile]). */
    const val LAUNCH_DIR = ".lunet-launch"

    /** One import at a time per process (not re-entrant: a nested call is [ImportFailureReason.Busy]). */
    private val gate = Semaphore(1)

    /**
     * Copies the folder [source] to `<gamesDir>/<id>`. [id] defaults to
     * [DirectTitleIds.fromFolderName] of the source folder name. A null [gamesDir] (no external
     * storage) is [ImportFailureReason.Io] with [TARGET_UNAVAILABLE]; there is no fallback root.
     * [usableSpace] reports the free bytes of the storage holding the (created) target root.
     * [args] are the game's launch arguments, recorded with the copy in `<gamesDir>/.lunet-launch/<id>.json`
     * ([LaunchArgsFile]) and passed to the executable as separate argv elements; empty records none
     * and removes an older file of the same id. Throws [IllegalArgumentException] when
     * [LaunchArgsFile.valid] refuses them (nothing is touched then).
     */
    fun importLocal(
        source: ImportNode,
        gamesDir: File?,
        id: String? = null,
        conflict: ImportConflict = ImportConflict.Skip,
        progress: ImportProgress = { _, _ -> },
        cancel: () -> Boolean = { false },
        usableSpace: (File) -> Long = { it.usableSpace },
        args: List<String> = emptyList(),
        sourceTag: TitleSource = TitleSource.Local,
    ): LocalGameImportResult {
        val tag = sourceTag
        require(LaunchArgsFile.valid(args)) { uiText(R.string.files_arguments) }
        if (gamesDir == null) return failed(tag, id, ImportFailureReason.Io, TARGET_UNAVAILABLE)
        if (!gate.tryAcquire()) return failed(tag, id, ImportFailureReason.Busy, uiText(R.string.files_busy))
        try {
            runCatching { prepareRoot(gamesDir) }.onFailure { e ->
                return asFailed(tag, id, e as? Exception ?: throw e)
            }
            if (!source.isDirectory) return failed(tag, id, ImportFailureReason.SourceUnreadable, uiText(R.string.files_folder, source.name))
            val base = if (id != null) id.takeIf(DirectTitleIds::isValid) else DirectTitleIds.fromFolderName(source.name)
            if (base == null) return failed(tag, id, ImportFailureReason.InvalidId, uiText(R.string.files_invalid_id, id ?: source.name))
            var name = base
            val replace = exists(File(gamesDir, base))
            if (replace) {
                when (conflict) {
                    ImportConflict.Skip -> {
                        val existing = File(gamesDir, base)
                        return if (isRealDir(existing)) {
                            LocalGameImportResult.AlreadyImported(DirectTitle(tag, gamesDir, base), existing)
                        } else {
                            failed(tag, base, ImportFailureReason.TargetOccupied, uiText(R.string.files_regular_folder, base))
                        }
                    }
                    ImportConflict.KeepBoth -> name = DirectTitleIds.nextFree(base) { exists(File(gamesDir, it)) }
                        ?: return failed(tag, base, ImportFailureReason.TargetOccupied, uiText(R.string.files_names_exhausted, base))
                    ImportConflict.Replace -> Unit
                }
            }
            val replacing = replace && conflict == ImportConflict.Replace
            return guarded(tag, name) {
                val plan = Plan.of(source, cancel)
                if (plan.files == 0) throw ImportFailure(ImportFailureReason.EmptySource, uiText(R.string.files_empty, source.name))
                checkSpace(gamesDir, plan.bytes, usableSpace)
                Staging.create(gamesDir).use { staging ->
                    plan.copyInto(staging.file(PAYLOAD), progress, cancel)
                    // Arguments live next to the game, never inside it. An older file of this id (the
                    // replaced copy's, or one a deleted folder left behind) moves aside with the swap.
                    val argsTarget = LaunchArgsFile.relPath(name)
                    val installs = mutableListOf(PAYLOAD to name)
                    if (args.isNotEmpty()) {
                        staging.file(ARGS).writeText(LaunchArgsFile.encode(args), StandardCharsets.UTF_8)
                        File(gamesDir, LAUNCH_DIR).mkdirs()
                        installs += ARGS to argsTarget
                    }
                    val olds = mutableListOf<String>()
                    if (replacing) olds += name
                    if (exists(File(gamesDir, argsTarget))) olds += argsTarget
                    staging.commit(installs = installs, olds = olds)
                }
                LocalGameImportResult.Imported(DirectTitle(tag, gamesDir, name), File(gamesDir, name), plan.files, plan.bytes, replacing)
            }
        } finally {
            gate.release()
        }
    }

    /**
     * Imports every Epic title of [source] (a folder laid out like `epicDir`: a `Manifests` folder of `.item` files
     * next to the install folders), or only the `AppName`s in [appNames]. One result per title in
     * manifest file order; one [LocalGameImportResult.Failed] with a null id when the source
     * itself is unusable. [parse] reads a manifest (throws on invalid JSON). A null [epicDir] and
     * [usableSpace] behave as in [importLocal].
     */
    fun importEpic(
        source: ImportNode,
        epicDir: File?,
        parse: (String) -> EpicManifest,
        appNames: Set<String>? = null,
        conflict: ImportConflict = ImportConflict.Skip,
        progress: ImportProgress = { _, _ -> },
        cancel: () -> Boolean = { false },
        usableSpace: (File) -> Long = { it.usableSpace },
    ): List<LocalGameImportResult> {
        val tag = TitleSource.Epic
        if (epicDir == null) return listOf(failed(tag, null, ImportFailureReason.Io, TARGET_UNAVAILABLE))
        if (!gate.tryAcquire()) return listOf(failed(tag, null, ImportFailureReason.Busy, uiText(R.string.files_busy)))
        try {
            runCatching { prepareRoot(epicDir) }.onFailure { e ->
                return listOf(asFailed(tag, null, e as? Exception ?: throw e))
            }
            val children = try {
                if (!source.isDirectory) throw ImportFailure(ImportFailureReason.SourceUnreadable, uiText(R.string.files_folder, source.name))
                source.children()
            } catch (e: Exception) {
                return listOf(asFailed(tag, null, e))
            }
            val manifestDir = epicManifestFolder(children) { if (it.isDirectory) it.name else null }
            val items = try {
                (manifestDir?.children() ?: children)
                    .filter { !it.isDirectory && it.name.endsWith(".item", ignoreCase = true) }.sortedBy { it.name }
            } catch (e: Exception) {
                return listOf(asFailed(tag, null, e))
            }
            if (manifestDir == null && items.isEmpty()) {
                return listOf(failed(tag, null, ImportFailureReason.ManifestInvalid, uiText(R.string.files_manifest, EPIC_MANIFESTS)))
            }
            val results = mutableListOf<LocalGameImportResult>()
            val seen = HashSet<String>()
            for (item in items) {
                if (cancel()) {
                    results += failed(tag, null, ImportFailureReason.Cancelled, uiText(R.string.files_cancelled))
                    break
                }
                val (bytes, manifest) = try {
                    val raw = readSmall(item)
                    raw to parse(String(raw, StandardCharsets.UTF_8).trimStart('\uFEFF'))
                } catch (e: Exception) {
                    results += failed(tag, null, ImportFailureReason.ManifestInvalid, "${item.name}: ${e.message ?: e.javaClass.simpleName}")
                    continue
                }
                if (!manifest.isTitle || !seen.add(manifest.appName)) continue
                if (appNames != null && manifest.appName !in appNames) continue
                val result = importEpicTitle(item.name, bytes, manifest, children, epicDir, parse, conflict, progress, cancel, usableSpace)
                results += result
                if (result is LocalGameImportResult.Failed && result.reason == ImportFailureReason.Cancelled) break
            }
            return results
        } finally {
            gate.release()
        }
    }

    private fun importEpicTitle(
        manifestName: String,
        manifestBytes: ByteArray,
        item: EpicManifest,
        sourceChildren: List<ImportNode>,
        epicDir: File,
        parse: (String) -> EpicManifest,
        conflict: ImportConflict,
        progress: ImportProgress,
        cancel: () -> Boolean,
        usableSpace: (File) -> Long,
    ): LocalGameImportResult {
        val tag = TitleSource.Epic
        val id = item.appName
        if (!DirectTitleIds.isValid(id)) return failed(tag, null, ImportFailureReason.InvalidId, uiText(R.string.files_bad_app_name, manifestName))
        if (!DirectTitleIds.isValid(manifestName)) return failed(tag, id, ImportFailureReason.ManifestInvalid, uiText(R.string.files_bad_manifest, manifestName))
        if (item.incomplete) return failed(tag, id, ImportFailureReason.InstallIncomplete, uiText(R.string.files_incomplete, id))
        val folders = DirectTitleIds.epicFolders(item.installLocation, item.mandatoryAppFolderName)
        if (folders.isEmpty()) return failed(tag, id, ImportFailureReason.ManifestInvalid, uiText(R.string.files_bad_location, id))
        val chosenIndex = folders.indexOfFirst { f -> sourceChildren.any { it.isDirectory && it.name == f } }
        if (chosenIndex < 0) return failed(tag, id, ImportFailureReason.InstallDirMissing, uiText(R.string.files_game_missing, id, folders[0]))
        val folder = folders[chosenIndex]
        val folderNode = sourceChildren.first { it.isDirectory && it.name == folder }
        val title = DirectTitle(tag, epicDir, id)
        val manifestsDir = File(epicDir, EPIC_MANIFESTS)
        val manifestRel = "$EPIC_MANIFESTS/$manifestName"

        val sameApp = manifestFiles(manifestsDir).filter { f ->
            runCatching { parse(String(readSmall(FileImportNode(f)), StandardCharsets.UTF_8).trimStart('\uFEFF')).appName }.getOrNull() == id
        }
        val nameTaken = File(manifestsDir, manifestName).let { exists(it) && sameApp.none { s -> s.name == it.name } }
        if (nameTaken) return failed(tag, id, ImportFailureReason.TargetOccupied, uiText(R.string.files_manifest_exists, manifestName))
        val existingFolders = folders.filter { exists(File(epicDir, it)) }
        if (sameApp.isNotEmpty() || existingFolders.isNotEmpty()) {
            if (conflict != ImportConflict.Replace) {
                val installed = existingFolders.map { File(epicDir, it) }.firstOrNull(::isRealDir)
                return if (sameApp.isNotEmpty() && installed != null) {
                    LocalGameImportResult.AlreadyImported(title, installed)
                } else {
                    failed(tag, id, ImportFailureReason.TargetOccupied, uiText(R.string.files_partial, id, existingFolders.joinToString()))
                }
            }
            // Rust resolves the first existing candidate; never delete a folder this import does not replace.
            if (folders.take(chosenIndex).any { exists(File(epicDir, it)) }) {
                return failed(tag, id, ImportFailureReason.TargetOccupied, uiText(R.string.files_shadowed, folders[0], folder))
            }
        }
        val replacing = sameApp.isNotEmpty() || folder in existingFolders
        return guarded(tag, id) {
            val plan = Plan.of(folderNode, cancel)
            checkSpace(epicDir, plan.bytes + manifestBytes.size, usableSpace)
            manifestsDir.mkdirs()
            if (!isRealDir(manifestsDir)) throw ImportFailure(ImportFailureReason.TargetOccupied, uiText(R.string.files_epic_folder, EPIC_MANIFESTS))
            Staging.create(epicDir).use { staging ->
                plan.copyInto(staging.file(PAYLOAD), progress, cancel)
                staging.file(MANIFEST).writeBytes(manifestBytes)
                val olds = sameApp.map { "$EPIC_MANIFESTS/${it.name}" } + listOfNotNull(folder.takeIf { it in existingFolders })
                // Folder first: a manifest without its folder is listed as broken, a folder alone is not listed.
                staging.commit(installs = listOf(PAYLOAD to folder, MANIFEST to manifestRel), olds = olds)
            }
            LocalGameImportResult.Imported(title, File(epicDir, folder), plan.files, plan.bytes, replacing)
        }
    }

    /**
     * Undoes or finishes imports interrupted by a process death in [root]: an uncommitted
     * import's new entries are removed and replaced entries restored; a committed one is only
     * cleaned up. A staging directory whose restore fails is kept for the next attempt.
     */
    fun recover(root: File) {
        val stale = root.listFiles { f -> f.name.startsWith(STAGING_PREFIX) } ?: return
        for (dir in stale) {
            if (!isRealDir(dir)) continue
            val ok = runCatching { Staging.recover(root, dir) }.getOrDefault(false)
            if (ok) runCatching { deleteTree(dir.toPath()) }
        }
    }

    /** Detail of the [ImportFailureReason.Io] returned when the target storage is missing. */
    // Internal discriminator. An import can finish after the UI language changes.
    const val TARGET_UNAVAILABLE = "target_unavailable"

    private const val PAYLOAD = "payload"
    private const val ARGS = "launch-args.json"
    private const val MANIFEST = "manifest.item"

    private fun prepareRoot(root: File) {
        root.mkdirs()
        if (!isRealDir(root)) throw IOException(uiText(R.string.files_not_folder, root.path))
        recover(root)
    }

    private inline fun guarded(tag: TitleSource, id: String?, block: () -> LocalGameImportResult): LocalGameImportResult =
        try {
            block()
        } catch (e: Exception) {
            asFailed(tag, id, e)
        }

    private fun asFailed(tag: TitleSource, id: String?, e: Exception): LocalGameImportResult.Failed = when (e) {
        is ImportFailure -> failed(tag, id, e.reason, e.detail)
        is IOException -> failed(tag, id, ImportFailureReason.Io, e.message ?: e.javaClass.simpleName)
        // Content providers report revoked grants and vanished documents this way.
        is SecurityException, is IllegalArgumentException, is IllegalStateException, is UnsupportedOperationException ->
            failed(tag, id, ImportFailureReason.SourceUnreadable, e.message ?: e.javaClass.simpleName)
        else -> throw e
    }

    private fun failed(tag: TitleSource, id: String?, reason: ImportFailureReason, detail: String) =
        LocalGameImportResult.Failed(tag, id, reason, detail)

    private fun checkSpace(root: File, bytes: Long, usableSpace: (File) -> Long) {
        // Removable storage may disappear while the document provider enumerates the source.
        if (!isRealDir(root)) throw IOException(TARGET_UNAVAILABLE)
        val free = usableSpace(root)
        if (free < bytes + SPACE_MARGIN) {
            throw ImportFailure(ImportFailureReason.NoSpace, uiText(R.string.files_required, mib(bytes + SPACE_MARGIN), mib(free)))
        }
    }

    private fun mib(bytes: Long) = (bytes + (1 shl 20) - 1) / (1 shl 20)

    private fun readSmall(node: ImportNode): ByteArray = node.open().use { input ->
        // InputStream.readNBytes needs API 33; minSdk is 29.
        val out = java.io.ByteArrayOutputStream()
        val buffer = ByteArray(8192)
        while (true) {
            val n = input.read(buffer)
            if (n < 0) break
            out.write(buffer, 0, n)
            if (out.size() > MAX_MANIFEST) throw ImportFailure(ImportFailureReason.ManifestInvalid, uiText(R.string.files_large, node.name))
        }
        out.toByteArray()
    }

    private fun manifestFiles(dir: File): List<File> =
        (dir.listFiles() ?: emptyArray()).filter { it.name.endsWith(".item", ignoreCase = true) && Files.isRegularFile(it.toPath(), LinkOption.NOFOLLOW_LINKS) }

    internal fun exists(file: File) = Files.exists(file.toPath(), LinkOption.NOFOLLOW_LINKS)

    internal fun isRealDir(file: File) = Files.isDirectory(file.toPath(), LinkOption.NOFOLLOW_LINKS)

    /** Deletes [path] and everything below it; symbolic links are removed, never followed. */
    internal fun deleteTree(path: Path) {
        if (!Files.exists(path, LinkOption.NOFOLLOW_LINKS)) return
        Files.walkFileTree(path, object : SimpleFileVisitor<Path>() {
            override fun visitFile(file: Path, attrs: BasicFileAttributes): FileVisitResult {
                Files.delete(file)
                return FileVisitResult.CONTINUE
            }

            override fun postVisitDirectory(dir: Path, exc: IOException?): FileVisitResult {
                if (exc != null) throw exc
                Files.delete(dir)
                return FileVisitResult.CONTINUE
            }
        })
    }

    /** The validated tree of one source folder, listed once before anything is written. */
    private class Plan(private val entries: List<Pair<String, ImportNode>>, val files: Int, val bytes: Long) {
        fun copyInto(target: File, progress: ImportProgress, cancel: () -> Boolean) {
            if (!target.mkdirs() && !isRealDir(target)) throw IOException(uiText(R.string.files_create, target.path))
            val buffer = ByteArray(1 shl 20)
            var copied = 0L
            for ((rel, node) in entries) {
                if (cancel()) throw ImportFailure(ImportFailureReason.Cancelled, uiText(R.string.files_cancelled))
                val out = File(target, rel)
                if (node.isDirectory) {
                    if (!out.mkdir()) throw IOException(uiText(R.string.files_create_folder, rel))
                    continue
                }
                node.open().use { input ->
                    FileOutputStream(out).use { output ->
                        while (true) {
                            val n = input.read(buffer)
                            if (n < 0) break
                            output.write(buffer, 0, n)
                            copied += n
                            progress(copied, maxOf(bytes, copied))
                            if (cancel()) throw ImportFailure(ImportFailureReason.Cancelled, uiText(R.string.files_cancelled))
                        }
                    }
                }
            }
        }

        companion object {
            fun of(root: ImportNode, cancel: () -> Boolean): Plan {
                val entries = mutableListOf<Pair<String, ImportNode>>()
                var files = 0
                var bytes = 0L
                // Pre-order: a directory is listed before its children.
                fun walk(dir: ImportNode, prefix: String, depth: Int) {
                    if (cancel()) throw ImportFailure(ImportFailureReason.Cancelled, uiText(R.string.files_cancelled))
                    if (depth > MAX_DEPTH) throw ImportFailure(ImportFailureReason.TooManyEntries, uiText(R.string.files_depth, prefix))
                    val names = HashSet<String>()
                    for (child in dir.children()) {
                        val name = child.name
                        if (!safeEntryName(name)) throw ImportFailure(ImportFailureReason.UnsafeEntry, uiText(R.string.files_bad_name, prefix, name))
                        if (!names.add(name)) throw ImportFailure(ImportFailureReason.UnsafeEntry, uiText(R.string.files_duplicate, prefix, name))
                        if (entries.size >= MAX_ENTRIES) throw ImportFailure(ImportFailureReason.TooManyEntries, uiText(R.string.files_too_many, MAX_ENTRIES))
                        val rel = prefix + name
                        entries += rel to child
                        if (child.isDirectory) {
                            walk(child, "$rel/", depth + 1)
                        } else {
                            files++
                            bytes += child.size.coerceAtLeast(0)
                        }
                    }
                }
                walk(root, "", 0)
                return Plan(entries, files, bytes)
            }

            fun safeEntryName(name: String): Boolean =
                name.isNotEmpty() && name != "." && name != ".." && name.none { it == '/' || it == '\\' || it == '\u0000' } &&
                    name.toByteArray(StandardCharsets.UTF_8).size <= 255
        }
    }

    /**
     * `<root>/.lunet-import-<uuid>/`: the new copy, the replaced entries (`old/<n>`) and a
     * journal written (and synced) before every move:
     * `old\t<staged>\t<target>`, `new\t<staged>\t<target>`, then `committed`.
     */
    private class Staging private constructor(private val root: File, private val dir: File) : AutoCloseable {
        private val journal = File(dir, JOURNAL)
        private var committed = false

        fun file(rel: String) = File(dir, rel)

        /** Moves [olds] (root-relative) aside, then each staged entry of [installs] to its target. */
        fun commit(installs: List<Pair<String, String>>, olds: List<String>) {
            val moved = mutableListOf<Pair<String, String>>()
            val placed = mutableListOf<Pair<String, String>>()
            try {
                olds.forEachIndexed { index, target ->
                    val staged = "$OLD/$index"
                    File(dir, OLD).mkdirs()
                    append("old\t$staged\t$target")
                    move(File(root, target), File(dir, staged))
                    moved += staged to target
                }
                for ((staged, target) in installs) {
                    if (exists(File(root, target))) throw ImportFailure(ImportFailureReason.TargetOccupied, uiText(R.string.files_exists, target))
                    append("new\t$staged\t$target")
                    move(File(dir, staged), File(root, target))
                    placed += staged to target
                }
                append(COMMITTED)
                committed = true
            } catch (e: Exception) {
                placed.asReversed().forEach { (staged, target) -> runCatching { move(File(root, target), File(dir, staged)) } }
                moved.asReversed().forEach { (staged, target) -> runCatching { move(File(dir, staged), File(root, target)) } }
                throw e
            }
        }

        /** Deletes the staging directory (the new copy on failure, the replaced entries on success). */
        override fun close() {
            if (!committed) {
                // A failed rollback above leaves entries here; recover() retries them later.
                if (runCatching { recover(root, dir) }.getOrDefault(false)) runCatching { deleteTree(dir.toPath()) }
            } else {
                runCatching { deleteTree(dir.toPath()) }
            }
        }

        private fun append(line: String) {
            FileOutputStream(journal, true).use { out ->
                out.write("$line\n".toByteArray(StandardCharsets.UTF_8))
                out.fd.sync()
            }
        }

        companion object {
            private const val JOURNAL = "journal"
            private const val OLD = "old"
            private const val COMMITTED = "committed"

            fun create(root: File): Staging {
                val dir = File(root, STAGING_PREFIX + UUID.randomUUID())
                if (!dir.mkdir()) throw IOException(uiText(R.string.files_staging))
                val staging = Staging(root, dir)
                staging.journal.createNewFile()
                return staging
            }

            /** True when [dir] holds nothing of the library any more and can be deleted. */
            fun recover(root: File, dir: File): Boolean {
                val journal = File(dir, JOURNAL)
                if (!journal.isFile) return true
                val lines = journal.readLines(StandardCharsets.UTF_8).map { it.trim() }.filter { it.isNotEmpty() }
                if (COMMITTED in lines) return true
                var clean = true
                val steps = lines.mapNotNull { line ->
                    val parts = line.split('\t')
                    if (parts.size != 3 || !safeRel(parts[1]) || !safeRel(parts[2])) null else Triple(parts[0], parts[1], parts[2])
                }
                for ((kind, staged, target) in steps.asReversed()) {
                    val inLibrary = File(root, target)
                    val inStaging = File(dir, staged)
                    val pending = when (kind) {
                        // Placed new entry: take it back out of the library.
                        "new" -> exists(inLibrary) && !exists(inStaging)
                        // Replaced entry moved aside: put it back.
                        "old" -> exists(inStaging) && !exists(inLibrary)
                        else -> false
                    }
                    if (!pending) continue
                    val ok = runCatching {
                        if (kind == "new") move(inLibrary, inStaging) else move(inStaging, inLibrary)
                    }.isSuccess
                    if (!ok) clean = false
                }
                return clean
            }

            private fun safeRel(rel: String) = rel.split('/').all { Plan.safeEntryName(it) }

            private fun move(from: File, to: File) {
                Files.move(from.toPath(), to.toPath(), StandardCopyOption.ATOMIC_MOVE)
            }
        }
    }
}

/**
 * Launch arguments of a local title: `<gamesDir>/.lunet-launch/<id>.json` = `{"args":[…]}`, read by
 * Rust `title_library::local_args` and passed to the executable as argv elements after it (never
 * through a shell, so spaces, quotes and `$(…)` stay literal). Limits match Rust `args_ok`.
 */
internal object LaunchArgsFile {
    const val MAX_ARGS = 32
    const val MAX_ARG_BYTES = 1024

    fun valid(args: List<String>): Boolean =
        args.size <= MAX_ARGS && args.all { it.toByteArray(StandardCharsets.UTF_8).size <= MAX_ARG_BYTES && '\u0000' !in it }

    /** Library-root-relative path of [id]'s file. */
    fun relPath(id: String) = "${LocalGameImports.LAUNCH_DIR}/$id.json"

    /** Compact JSON (`org.json` is not available to JVM unit tests, so it is written by hand). */
    fun encode(args: List<String>): String = buildString {
        append("{\"args\":[")
        args.forEachIndexed { i, arg ->
            if (i > 0) append(',')
            append('"')
            for (c in arg) {
                when {
                    c == '"' -> append("\\\"")
                    c == '\\' -> append("\\\\")
                    c == '\n' -> append("\\n")
                    c == '\r' -> append("\\r")
                    c == '\t' -> append("\\t")
                    c < ' ' -> append("\\u%04x".format(c.code))
                    else -> append(c)
                }
            }
            append('"')
        }
        append("]}")
    }
}
