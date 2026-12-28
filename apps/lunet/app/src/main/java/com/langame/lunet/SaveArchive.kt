package com.langame.lunet

import java.io.DataInputStream
import java.io.DataOutputStream
import java.io.File
import java.io.IOException
import java.io.InputStream
import java.io.OutputStream
import java.nio.file.Files
import java.nio.file.LinkOption
import java.nio.file.StandardCopyOption
import java.nio.file.attribute.BasicFileAttributes
import java.security.MessageDigest
import java.util.Base64
import java.util.UUID
import java.util.zip.ZipEntry
import java.util.zip.ZipInputStream
import java.util.zip.ZipOutputStream

/**
 * Save export / import for one user-chosen local or Epic game: pure file logic, no UI.
 *
 * An archive is a zip with `manifest.txt` first (format [SaveManifest]) and one entry per file
 * under `files/<root>/<path>`. Every path is checked by [SavePaths.safe] (no `..`, no absolute
 * or drive paths, no backslashes or control characters) and by [SaveExclusions] (Steam client
 * and account data are never exported or imported). Import verifies the manifest against the
 * zip (no extra, missing or duplicate entries, sizes and SHA-256 match) before anything is
 * written, refuses while a Linux session runs, backs up every file it would overwrite, and then
 * moves the verified files in.
 *
 * Where a game keeps its saves is not decided here: the caller passes the [SaveRoot] directories
 * and the folders the user picked ([SaveLocations] only proposes candidates).
 */
internal enum class SaveRoot(val id: String) {
    /** The Wine prefix the game runs in (`drive_c/...`). */
    Prefix("prefix"),
    /** The game's own install folder. */
    Game("game");

    companion object {
        fun of(id: String): SaveRoot? = entries.firstOrNull { it.id == id }
    }
}

internal object SavePaths {
    const val MAX_PATH = 400
    private const val MAX_SEGMENT = 200

    /** `a/b/c` for a safe relative path, else null. */
    fun safe(path: String): String? {
        if (path.isEmpty() || path.length > MAX_PATH) return null
        if (path.startsWith("/") || path.contains('\\') || path.contains(':')) return null
        if (path.any { it.code < 0x20 || it.code == 0x7F }) return null
        val parts = path.split('/')
        if (parts.any { it.isEmpty() || it == "." || it == ".." || it.length > MAX_SEGMENT || it.endsWith(" ") }) return null
        return parts.joinToString("/")
    }

    /** [path] under [root], or null when it is unsafe or leaves [root]. */
    fun resolve(root: File, path: String): File? {
        val rel = safe(path) ?: return null
        val base = root.canonicalFile
        val target = File(base, rel)
        val canonical = target.canonicalFile
        return if (canonical.path.startsWith(base.path + File.separator)) target else null
    }
}

/**
 * Steam client and account data, excluded explicitly on export and import: `steamapps`,
 * `userdata`, `config` folders, `loginusers*`, `ssfn*`, `*.vdf`, and anything that looks like a
 * token or credential. A game's own folder named `config` is excluded too (the safe side).
 */
internal object SaveExclusions {
    private val SEGMENTS = setOf("steamapps", "userdata", "config", "steam")
    private val FILE_PREFIXES = listOf("loginusers", "ssfn")
    private val WORDS = listOf("token", "credential", "password", "cookie")

    fun excluded(path: String): Boolean {
        val parts = path.lowercase().split('/')
        if (parts.any { it in SEGMENTS }) return true
        val name = parts.last()
        if (FILE_PREFIXES.any { name.startsWith(it) } || name.endsWith(".vdf")) return true
        return parts.any { part -> WORDS.any { part.contains(it) } }
    }
}

internal data class SaveEntry(val root: SaveRoot, val path: String, val size: Long, val sha256: String)

internal data class SaveManifest(
    val source: String,
    val gameId: String,
    val title: String,
    val createdAtMs: Long,
    val entries: List<SaveEntry>,
) {
    fun encode(): String = buildString {
        append(MAGIC).append('\n')
        append("source\t").append(source).append('\n')
        append("game\t").append(gameId).append('\n')
        append("title\t").append(B64.encodeToString(title.toByteArray(Charsets.UTF_8))).append('\n')
        append("created\t").append(createdAtMs).append('\n')
        for (e in entries) {
            append("entry\t").append(e.root.id).append('\t').append(e.size).append('\t').append(e.sha256).append('\t').append(e.path).append('\n')
        }
    }

    companion object {
        const val MAGIC = "lunet-saves 1"
        const val FILE = "manifest.txt"
        const val MAX_ENTRIES = 10_000
        const val MAX_MANIFEST = 4L shl 20
        private val B64 = Base64.getEncoder()
        private val ID = Regex("[A-Za-z0-9._-]{1,128}")
        private val SHA = Regex("[0-9a-f]{64}")

        /** Null for anything that is not exactly this format, or names an unsafe or excluded path. */
        fun decode(text: String): SaveManifest? {
            val lines = text.split('\n').let { if (it.lastOrNull() == "") it.dropLast(1) else it }
            if (lines.firstOrNull() != MAGIC) return null
            val head = mutableMapOf<String, String>()
            val entries = mutableListOf<SaveEntry>()
            val seen = HashSet<String>()
            for (line in lines.drop(1)) {
                val f = line.split('\t')
                when (f.first()) {
                    "source", "game", "title", "created" -> {
                        if (f.size != 2 || head.put(f[0], f[1]) != null) return null
                    }
                    "entry" -> {
                        if (f.size != 5 || entries.size >= MAX_ENTRIES) return null
                        val root = SaveRoot.of(f[1]) ?: return null
                        val size = f[2].toLongOrNull()?.takeIf { it >= 0 } ?: return null
                        if (!SHA.matches(f[3])) return null
                        val path = SavePaths.safe(f[4])?.takeIf { it == f[4] && !SaveExclusions.excluded(it) } ?: return null
                        if (!seen.add("${root.id}/${path.lowercase()}")) return null
                        entries += SaveEntry(root, path, size, f[3])
                    }
                    else -> return null
                }
            }
            val source = head["source"]?.takeIf { it == "steam" || TitleSource.fromId(it) != null } ?: return null
            val game = head["game"]?.takeIf(ID::matches) ?: return null
            if (source == "steam" && (game == "0" || game.toUIntOrNull()?.toString() != game)) return null
            val title = head["title"]?.let { runCatching { String(Base64.getDecoder().decode(it), Charsets.UTF_8) }.getOrNull() } ?: return null
            val created = head["created"]?.toLongOrNull() ?: return null
            return SaveManifest(source, game, title, created, entries)
        }

        internal fun readLimited(input: InputStream): String? {
            val out = java.io.ByteArrayOutputStream()
            val buf = ByteArray(8192)
            while (true) {
                val n = input.read(buf)
                if (n < 0) break
                out.write(buf, 0, n)
                if (out.size() > MAX_MANIFEST) return null
            }
            return String(out.toByteArray(), Charsets.UTF_8)
        }
    }
}

/** One file to export: [path] relative to its [root] directory. */
internal data class SaveFile(val root: SaveRoot, val path: String, val file: File)

internal object SaveCollect {
    const val MAX_FILES = SaveManifest.MAX_ENTRIES

    /**
     * Links and excluded paths are deliberately omitted. An incomplete scan must never replace
     * the last checkpoint or be published as the new shared version.
     */
    fun collect(roots: Map<SaveRoot, File>, picked: List<Pair<SaveRoot, String>>): List<SaveFile> {
        val out = LinkedHashMap<String, SaveFile>()
        for ((root, rel) in picked) {
            val base = roots[root] ?: continue
            val start = SavePaths.resolve(base, rel) ?: continue
            // A new device may not have this game's save folder until its first download.
            if (Files.notExists(start.toPath(), LinkOption.NOFOLLOW_LINKS)) continue
            walk(base, start) { file, path ->
                out.putIfAbsent("${root.id}/$path", SaveFile(root, path, file))
                check(out.size <= MAX_FILES) { uiText(R.string.saves_archive_too_many_files) }
            }
        }
        return out.values.toList()
    }

    private fun walk(base: File, file: File, visit: (File, String) -> Unit) {
        val rel = file.relativeTo(base).invariantSeparatorsPath
        if (SaveExclusions.excluded(rel)) return
        val attributes = Files.readAttributes(file.toPath(), BasicFileAttributes::class.java, LinkOption.NOFOLLOW_LINKS)
        if (attributes.isSymbolicLink) return
        require(SavePaths.safe(rel) != null) { uiText(R.string.saves_archive_invalid_path) }
        when {
            attributes.isRegularFile -> visit(file, rel)
            attributes.isDirectory -> {
                val children = checkNotNull(file.listFiles()) { uiText(R.string.saves_archive_read_failed) }
                children.sortedBy { it.name }.forEach { walk(base, it, visit) }
            }
        }
    }
}

internal sealed class SaveImportResult {
    data class Done(val written: Int, val backedUp: Int, val backupDir: File?) : SaveImportResult()
    data class Refused(val reason: String) : SaveImportResult()
}

internal object SaveArchive {
    private const val FILES = "files/"
    private const val MAX_BYTES = 2L shl 30
    private const val PENDING = ".pending-restore"

    fun pending(backups: File): Boolean = !Files.notExists(File(backups, PENDING).toPath(), LinkOption.NOFOLLOW_LINKS)

    private fun withinLimit(entries: List<SaveEntry>): Boolean {
        var remaining = MAX_BYTES
        for (entry in entries) {
            if (entry.size !in 0..remaining) return false
            remaining -= entry.size
        }
        return true
    }

    /** Writes the archive for [files] of the chosen game; returns its manifest. */
    fun export(out: OutputStream, source: TitleSource, gameId: String, title: String, files: List<SaveFile>, nowMs: Long): SaveManifest =
        export(out, source.id, gameId, title, files, nowMs)

    fun export(out: OutputStream, source: String, gameId: String, title: String, files: List<SaveFile>, nowMs: Long): SaveManifest {
        val manifest = snapshot(source, gameId, title, files, nowMs)
        write(out, manifest, files)
        return manifest
    }

    fun snapshot(source: String, gameId: String, title: String, files: List<SaveFile>, nowMs: Long): SaveManifest {
        val entries = files.map { f ->
            val (size, sha) = f.file.inputStream().use(::digest)
            SaveEntry(f.root, SavePaths.safe(f.path) ?: error(uiText(R.string.saves_archive_unsafe_path)), size, sha)
        }
        val manifest = SaveManifest(source, gameId, title, nowMs, entries)
        check(withinLimit(entries) && SaveManifest.decode(manifest.encode()) == manifest) { uiText(R.string.saves_archive_invalid_manifest) }
        return manifest
    }

    fun write(out: OutputStream, manifest: SaveManifest, files: List<SaveFile>) {
        val entries = manifest.entries
        check(entries.size == files.size && files.indices.all {
            entries[it].path == files[it].path && entries[it].root == files[it].root
        }) { uiText(R.string.saves_archive_export_changed) }
        ZipOutputStream(out).use { zip ->
            zip.putNextEntry(ZipEntry(SaveManifest.FILE))
            zip.write(manifest.encode().toByteArray(Charsets.UTF_8))
            zip.closeEntry()
            for ((f, e) in files.zip(entries)) {
                zip.putNextEntry(ZipEntry(FILES + e.root.id + "/" + e.path))
                f.file.inputStream().use { input ->
                    val copied = digest(LimitedInput(input, e.size + 1), zip)
                    check(copied == (e.size to e.sha256)) { "${e.path} changed while exporting" }
                }
                zip.closeEntry()
            }
        }
    }

    /** Bounded, display-only metadata. Restoring still requires [verify] on the entire archive. */
    fun preview(archive: InputStream): SaveManifest = ZipInputStream(archive).use { zip ->
        require(zip.nextEntry?.name == SaveManifest.FILE) { uiText(R.string.saves_archive_not_supported) }
        val text = requireNotNull(SaveManifest.readLimited(zip)) { uiText(R.string.saves_archive_manifest_too_large) }
        requireNotNull(SaveManifest.decode(text)?.takeIf { withinLimit(it.entries) }) { uiText(R.string.saves_archive_invalid_manifest) }
    }

    /**
     * Checks [archive] completely into an empty [staging] directory: the manifest, then each entry
     * against it. Returns the manifest, or a [SaveImportResult.Refused] reason.
     */
    fun verify(archive: InputStream, staging: File): Pair<SaveManifest?, String?> {
        check(staging.mkdirs() || staging.isDirectory && !Files.isSymbolicLink(staging.toPath()) &&
            staging.list()?.isEmpty() == true) { uiText(R.string.saves_archive_staging_not_empty) }
        var manifest: SaveManifest? = null
        val pending = HashMap<String, SaveEntry>()
        ZipInputStream(archive).use { zip ->
            var first = true
            while (true) {
                val entry = zip.nextEntry ?: break
                if (first) {
                    first = false
                    if (entry.name != SaveManifest.FILE) return null to uiText(R.string.saves_archive_not_supported)
                    val text = SaveManifest.readLimited(zip) ?: return null to uiText(R.string.saves_archive_manifest_too_large)
                    manifest = SaveManifest.decode(text) ?: return null to uiText(R.string.saves_archive_unrecognized)
                    if (!withinLimit(manifest!!.entries)) return null to uiText(R.string.saves_archive_too_large)
                    manifest!!.entries.forEach { pending["${it.root.id}/${it.path}"] = it }
                    continue
                }
                val name = entry.name.removePrefix(FILES).takeIf { entry.name.startsWith(FILES) && !entry.isDirectory }
                    ?: return null to uiText(R.string.saves_archive_extra)
                val expected = pending.remove(name) ?: return null to uiText(R.string.saves_archive_duplicates)
                val target = SavePaths.resolve(File(staging, expected.root.id).apply { mkdirs() }, expected.path)
                    ?: return null to uiText(R.string.saves_archive_unsafe_entry)
                target.parentFile?.mkdirs()
                val (size, sha) = target.outputStream().use { out -> digest(LimitedInput(zip, expected.size + 1), out) }
                if (size != expected.size || sha != expected.sha256) return null to uiText(R.string.saves_archive_integrity, expected.path)
            }
        }
        if (manifest == null) return null to uiText(R.string.saves_archive_not_supported)
        if (pending.isNotEmpty()) return null to uiQuantity(R.plurals.saves_archive_incomplete, pending.size, pending.size)
        return manifest to null
    }

    /**
     * Moves verified files from [staging] into [roots] for the game [source]/[gameId]. Refuses
     * while [sessionLive] or when the manifest is for another game; every existing file that
     * would be replaced is first copied to [backupDir] under `<root>/<path>`.
     */
    fun apply(
        manifest: SaveManifest,
        staging: File,
        roots: Map<SaveRoot, File>,
        source: TitleSource,
        gameId: String,
        sessionLive: Boolean,
        backupDir: File,
    ): SaveImportResult = apply(manifest, staging, roots, source.id, gameId, sessionLive, backupDir)

    fun apply(
        manifest: SaveManifest,
        staging: File,
        roots: Map<SaveRoot, File>,
        source: String,
        gameId: String,
        sessionLive: Boolean,
        backupDir: File,
        ensureActive: () -> Unit = {},
    ): SaveImportResult {
        if (sessionLive) return SaveImportResult.Refused(uiText(R.string.saves_archive_session_live))
        if (manifest.source != source || manifest.gameId != gameId) return SaveImportResult.Refused(uiText(R.string.saves_archive_wrong_game))
        if (!withinLimit(manifest.entries) || SaveManifest.decode(manifest.encode()) != manifest)
            return SaveImportResult.Refused(uiText(R.string.saves_archive_bad_manifest))
        val moves = manifest.entries.map { e ->
            val base = roots[e.root] ?: return SaveImportResult.Refused(uiText(R.string.saves_archive_missing_root))
            val from = SavePaths.resolve(File(staging, e.root.id), e.path)
                ?: return SaveImportResult.Refused(uiText(R.string.saves_archive_unsafe_entry))
            val to = SavePaths.resolve(base, e.path) ?: return SaveImportResult.Refused(uiText(R.string.saves_archive_unsafe_entry))
            destinationError(base, to)?.let {
                // A failed mkdir has always been an I/O error for transfer callers. Detect it
                // before touching the first save, even if the blocked directory is last.
                if (it == DestinationIssue.BlockedParent) throw IOException(it.message)
                return SaveImportResult.Refused(it.message)
            }
            if (!from.isFile || from.absoluteFile != from.canonicalFile ||
                from.inputStream().use(::digest) != (e.size to e.sha256))
                return SaveImportResult.Refused(uiText(R.string.saves_archive_import_changed))
            Triple(e, from, to)
        }
        val backups = requireNotNull(backupDir.absoluteFile.parentFile)
        check(!pending(backups)) {
            uiText(R.string.saves_archive_interrupted)
        }
        check(backupDir.canonicalFile == backupDir.absoluteFile &&
            (!backupDir.exists() || backupDir.list()?.isEmpty() == true)) { uiText(R.string.saves_archive_backup_not_empty) }
        val originals = mutableListOf<SaveEntry>()
        for ((e, _, to) in moves) {
            if (to.exists()) {
                val copy = File(File(backupDir, e.root.id), e.path)
                copy.parentFile?.mkdirs()
                check(!copy.exists()) { uiText(R.string.saves_archive_backup_exists) }
                val (size, hash) = copy.outputStream().use { out ->
                    val result = to.inputStream().use { digest(it, out) }
                    out.fd.sync()
                    result
                }
                originals += e.copy(size = size, sha256 = hash)
            }
        }
        require(withinLimit(originals)) { uiText(R.string.saves_archive_backup_limit) }
        val previous = manifest.copy(entries = originals, createdAtMs = System.currentTimeMillis())
        if (originals.isNotEmpty()) {
            val bytes = previous.encode().toByteArray()
            require(bytes.size <= SaveManifest.MAX_MANIFEST) { uiText(R.string.saves_archive_original_manifest_size) }
            publish(File(backupDir, SaveManifest.FILE)) { it.write(bytes) }
        }
        // All app imports target one Wine prefix. Single-file replacement is already atomic.
        val pending = if (moves.size > 1 && manifest.entries.all { it.root == SaveRoot.Prefix }) {
            val root = roots.getValue(SaveRoot.Prefix)
            check(backupDir.mkdirs() || backupDir.isDirectory)
            val text = manifest.encode()
            val bytes = text.toByteArray()
            require(bytes.size <= SaveManifest.MAX_MANIFEST) { uiText(R.string.saves_archive_restore_manifest_size) }
            val checksum = restoreDigest(root, backupDir, previous.takeIf { originals.isNotEmpty() }, text)
            syncParents(originals.map { File(backupDir, "prefix/${it.path}") } + backupDir, backups)
            File(backups, PENDING).also { record ->
                publish(record) {
                    it.writeUTF(backupDir.name)
                    it.writeUTF(checksum)
                    it.write(bytes)
                }
            }
        } else null
        val scratch = if (pending != null) backupDir else null
        val committed = mutableListOf<Pair<File, File?>>()
        try {
            for ((e, from, to) in moves) {
                val original = if (to.exists()) File(File(backupDir, e.root.id), e.path) else null
                replace(from, to, scratch)
                committed += to to original
                ensureActive()
            }
            if (pending != null) {
                syncParents(committed.map { it.first }, roots.getValue(SaveRoot.Prefix))
                Files.delete(pending.toPath())
            }
        } catch (failure: Exception) {
            for ((to, original) in committed.asReversed()) {
                runCatching {
                    if (original != null) replace(original, to, scratch) else Files.delete(to.toPath())
                }.exceptionOrNull()?.let(failure::addSuppressed)
            }
            if (failure.suppressed.isNotEmpty()) error(uiText(R.string.saves_archive_incomplete_restore, backupDir.path))
            if (pending != null) {
                syncParents(committed.map { it.first }, roots.getValue(SaveRoot.Prefix))
                Files.delete(pending.toPath())
                syncDirectory(backups)
            }
            throw failure
        }
        if (pending != null) syncDirectory(backups)
        return SaveImportResult.Done(moves.size, originals.size, backupDir.takeIf { originals.isNotEmpty() })
    }

    /** Bind the confirmation to the original bytes too, including changes at the same filename. */
    fun conflicts(root: File, manifest: SaveManifest): List<SaveEntry> = manifest.entries.mapNotNull { e ->
        val file = requireNotNull(SavePaths.resolve(root, e.path)) { uiText(R.string.saves_archive_invalid_destination) }
        destinationError(root, file)?.let { throw IllegalArgumentException(it.message) }
        if (!file.exists()) return@mapNotNull null
        val (size, hash) = file.inputStream().use(::digest)
        e.copy(size = size, sha256 = hash)
    }

    /** Runs only under RuntimeDataLease for this title and prefix. Check the whole set
     * before rolling anything back, so later player edits never get silently discarded.
     * Each step is restartable, including a second interruption during rollback. */
    fun recover(root: File, backups: File, title: TransferTitle) {
        val record = File(backups, PENDING)
        if (Files.notExists(record.toPath(), LinkOption.NOFOLLOW_LINKS)) return
        check(record.isFile && record.absoluteFile == record.canonicalFile) { uiText(R.string.saves_archive_invalid_record_path) }
        val (name, checksum, text) = DataInputStream(record.inputStream()).use {
            Triple(it.readUTF(), it.readUTF(), checkNotNull(SaveManifest.readLimited(it)) { uiText(R.string.saves_archive_record_size) })
        }
        check(SavePaths.safe(name) == name && '/' !in name && !name.startsWith('.')) { uiText(R.string.saves_archive_invalid_backup_path) }
        val backup = File(backups, name)
        check(backup.isDirectory && backup.absoluteFile == backup.canonicalFile) { uiText(R.string.saves_archive_missing_backup) }
        val incoming = checkNotNull(SaveManifest.decode(text)) { uiText(R.string.saves_archive_damaged_record) }
        SaveTransfer.validate(incoming, title)
        val index = File(backup, SaveManifest.FILE)
        val previous = if (Files.notExists(index.toPath(), LinkOption.NOFOLLOW_LINKS)) null else {
            check(index.isFile && index.absoluteFile == index.canonicalFile) { uiText(R.string.saves_archive_original_manifest_path) }
            checkNotNull(index.inputStream().use(SaveManifest::readLimited)?.let(SaveManifest::decode)) {
                uiText(R.string.saves_archive_original_manifest_damaged)
            }
        }
        check(restoreDigest(root, backup, previous, text) == checksum) { uiText(R.string.saves_archive_record_mismatch) }
        val originals = previous?.entries.orEmpty().associateBy { it.path }
        val current = conflicts(root, incoming).associateBy { it.path }
        val changes = incoming.entries.mapNotNull { next ->
            val old = originals[next.path]
            val copy = old?.let {
                File(backup, "prefix/${it.path}").also { file ->
                    check(file.isFile && file.absoluteFile == file.canonicalFile &&
                        file.inputStream().use(::digest) == (it.size to it.sha256)) { uiText(R.string.saves_archive_changed_backup) }
                }
            }
            val actual = current[next.path]
            if (actual == old) return@mapNotNull null
            check(actual == next) { uiText(R.string.saves_archive_local_changed) }
            File(root, next.path) to copy
        }
        for ((to, original) in changes.asReversed()) {
            if (original != null) replace(original, to, backup)
            else {
                // Keep newly added files outside the live save directory for inspection.
                val retained = File(backup, "interrupted-${UUID.randomUUID()}.save")
                Files.move(to.toPath(), retained.toPath(), StandardCopyOption.ATOMIC_MOVE)
            }
        }
        syncDirectory(backup)
        syncParents(changes.map { it.first }, root)
        Files.delete(record.toPath())
        syncDirectory(backups)
    }

    private fun restoreDigest(root: File, backup: File, previous: SaveManifest?, incoming: String): String =
        digest(listOf(root.canonicalPath, backup.canonicalPath, previous?.encode().orEmpty(), incoming)
            .joinToString("\u0000").byteInputStream()).second

    private fun publish(target: File, write: (DataOutputStream) -> Unit) {
        val dir = requireNotNull(target.parentFile)
        check(!Files.exists(target.toPath(), LinkOption.NOFOLLOW_LINKS)) { uiText(R.string.saves_archive_duplicate_record) }
        val temp = File.createTempFile("restore-", ".tmp", dir)
        try {
            temp.outputStream().use {
                write(DataOutputStream(it))
                it.fd.sync()
            }
            Files.move(temp.toPath(), target.toPath(), StandardCopyOption.ATOMIC_MOVE)
            syncDirectory(dir)
        } finally {
            Files.deleteIfExists(temp.toPath())
        }
    }

    private fun syncParents(files: List<File>, root: File) {
        val dirs = mutableSetOf(root)
        for (file in files) {
            var parent = file.parentFile
            while (parent != null && dirs.add(parent)) parent = parent.parentFile
        }
        dirs.sortedByDescending { it.path.length }.forEach(::syncDirectory)
    }

    private fun syncDirectory(dir: File) {
        // Only Android has these directory descriptor APIs. JVM tests simulate abrupt
        // process exit after persisted files and atomic renames, not a storage power cut.
        if (android.os.Build.VERSION.SDK_INT < 29) return
        check(dir.isDirectory && !Files.isSymbolicLink(dir.toPath())) { uiText(R.string.saves_archive_invalid_folder) }
        val fd = android.system.Os.open(dir.path, android.system.OsConstants.O_RDONLY, 0)
        try { android.system.Os.fsync(fd) } finally { android.system.Os.close(fd) }
    }

    private fun replace(from: File, to: File, scratch: File? = null) {
        val parent = requireNotNull(to.parentFile)
        parent.mkdirs()
        val tmp = File.createTempFile(".lunet-", ".save", scratch ?: parent)
        try {
            from.inputStream().use { input -> tmp.outputStream().use { output ->
                input.copyTo(output)
                output.fd.sync()
            } }
            Files.move(tmp.toPath(), to.toPath(), StandardCopyOption.ATOMIC_MOVE, StandardCopyOption.REPLACE_EXISTING)
        } finally {
            tmp.delete()
        }
    }

    private enum class DestinationIssue(private val messageId: Int) {
        Link(R.string.saves_archive_link),
        Directory(R.string.saves_archive_conflict),
        BlockedParent(R.string.saves_archive_blocked_parent);

        val message get() = uiText(messageId)
    }

    /** Check every destination before the first backup or write, including missing subtrees
     * where an existing file would prevent mkdirs midway through a multi-file restore. */
    private fun destinationError(base: File, target: File): DestinationIssue? {
        var f: File? = target
        val stop = base.absoluteFile
        if (stop != base.canonicalFile || Files.isSymbolicLink(stop.toPath())) return DestinationIssue.Link
        if (stop.exists() && !stop.isDirectory) return DestinationIssue.BlockedParent
        while (f != null && f.absoluteFile != stop) {
            if (Files.isSymbolicLink(f.toPath())) return DestinationIssue.Link
            if (f == target) {
                if (f.exists() && !f.isFile) return DestinationIssue.Directory
            } else if (f.exists() && !f.isDirectory) return DestinationIssue.BlockedParent
            f = f.parentFile
        }
        return null
    }

    private fun digest(input: InputStream, out: OutputStream? = null): Pair<Long, String> {
        val md = MessageDigest.getInstance("SHA-256")
        val buf = ByteArray(64 * 1024)
        var total = 0L
        while (true) {
            val n = input.read(buf)
            if (n < 0) break
            md.update(buf, 0, n)
            out?.write(buf, 0, n)
            total += n
        }
        return total to md.digest().joinToString("") { "%02x".format(it) }
    }

    /** Stops after [limit] bytes so a lying entry cannot fill the disk. */
    private class LimitedInput(private val input: InputStream, private var left: Long) : InputStream() {
        override fun read(): Int = if (left <= 0) -1 else input.read().also { if (it >= 0) left-- }
        override fun read(b: ByteArray, off: Int, len: Int): Int {
            if (left <= 0) return -1
            val n = input.read(b, off, minOf(len.toLong(), left).toInt())
            if (n > 0) left -= n
            return n
        }
    }
}

/**
 * Candidate save folders in a Wine prefix for the user to pick from: the first level under each
 * user's `AppData/Roaming`, `AppData/Local`, `AppData/LocalLow`, `Saved Games` and
 * `Documents/My Games`, without Wine's own and Windows system folders. Which user directory Wine
 * creates in Lunet's guest is not known yet (to check on a device), so every user folder under `drive_c/users`
 * except `Public` is looked at.
 */
internal object SaveLocations {
    val BASES = listOf("AppData/Roaming", "AppData/Local", "AppData/LocalLow", "Saved Games", "Documents/My Games")
    private val SYSTEM = setOf("microsoft", "temp", "wine", "openal", "crashdumps", "packages", "programs", "d3dscache")

    fun candidates(prefix: File): List<String> {
        val users = File(prefix, "drive_c/users").listFiles().orEmpty()
            .filter { it.isDirectory && !Files.isSymbolicLink(it.toPath()) && !it.name.equals("Public", true) }
            .sortedBy { it.name }
        return users.flatMap { user ->
            BASES.flatMap { base ->
                File(user, base).listFiles().orEmpty()
                    .filter { it.isDirectory && !Files.isSymbolicLink(it.toPath()) && it.name.lowercase() !in SYSTEM }
                    .sortedBy { it.name.lowercase() }
                    .mapNotNull { SavePaths.safe("drive_c/users/${user.name}/$base/${it.name}") }
                    .filterNot(SaveExclusions::excluded)
            }
        }
    }
}
