package com.langame.lunet

import java.io.File
import java.io.InputStream
import java.io.OutputStream
import java.nio.file.Files
import java.security.MessageDigest
import java.util.UUID

/** A shared folder is append-only. A write becomes visible only after read-back and commit.
 * Revisions name their parents, so two offline writers produce a visible fork, never last-write-wins. */
internal interface SaveDirectory {
    fun names(): List<String>
    fun open(name: String): InputStream
    fun publish(name: String, write: (OutputStream) -> Unit, verify: (InputStream) -> Unit)
}

/** save-sync-v1 stores these exact values. Keep them stable across languages and app updates. */
internal enum class SaveSyncStatus(val stored: String, private val labelId: Int) {
    Waiting("等待首次同步", R.string.saves_status_waiting),
    Incomplete("上次同步未完成，请点按重试", R.string.saves_status_incomplete),
    Changed("选择后存档已有变化，请重新确认", R.string.saves_status_changed),
    Missing("上次同步的版本暂不可见，请检查云盘", R.string.saves_status_missing),
    Diverged("多台设备同时创建了不同版本", R.string.saves_status_diverged),
    Current("两端存档一致", R.string.saves_status_current),
    Empty("尚无存档", R.string.saves_status_empty),
    RemoteNewer("共享目录有新存档，下次启动前核对", R.string.saves_status_remote_newer),
    BothChanged("本机和共享目录都有新进度", R.string.saves_status_both_changed),
    DifferentFiles("两个版本的文件列表不同，不能自动删除本机文件", R.string.saves_status_different_files),
    Restored("已恢复共享存档", R.string.saves_status_restored),
    EmptyLocal("本机存档为空，不会用空目录覆盖进度", R.string.saves_status_empty_local),
    Merged("已恢复并保留本机独有文件", R.string.saves_status_merged),
    Uploaded("已保存到共享目录", R.string.saves_status_uploaded);

    val label get() = uiText(labelId)

    companion object {
        fun labelFor(stored: String): String = entries.firstOrNull { it.stored == stored }?.label ?: stored
    }
}

internal class SaveMirror(
    private val title: TransferTitle,
    private val folder: String,
    private val root: File,
    private val backups: File,
    private val cache: File,
    private val shared: SaveDirectory,
    private val active: () -> Boolean = { true },
) {
    data class Base(val revision: String, val local: String)
    data class State(val local: String, val heads: List<String>)
    data class Details(val timeMs: Long?, val count: Int, val bytes: Long)
    data class Choice(val shown: State, val remote: String?) // null means publish this device's copy
    sealed class Outcome {
        data class Done(val base: Base?, val status: SaveSyncStatus) : Outcome()
        data class Conflict(val state: State, val status: SaveSyncStatus, val local: Details,
                            val versions: Map<String, Details>) : Outcome()
    }

    private data class Revision(val id: String, val parents: List<String>, val file: String)
    private val prefix = versionPrefix(title, folder)
    private val roots = mapOf(SaveRoot.Prefix to root)

    private fun fingerprint(manifest: SaveManifest): String =
        digest(manifest.entries.sortedBy { it.path }.flatMap { listOf(it.path, it.size.toString(), it.sha256) })

    private fun revision(content: String, parents: List<String>): Revision {
        val id = digest(listOf(prefix, content) + parents)
        return Revision(id, parents, prefix + (listOf(id) + parents).joinToString("-") + ".zip")
    }

    private fun readHistory(): Map<String, Revision> {
        val result = mutableMapOf<String, Revision>()
        for (name in shared.names()) {
            if (!name.startsWith(prefix)) continue
            val parts = name.removePrefix(prefix).removeSuffix(".zip").split('-')
            val parents = parts.drop(1)
            require(name.endsWith(".zip") && parts.size in 1..5 && parts.distinct().size == parts.size &&
                parents == parents.sorted() && parts.all { it.matches(Regex("[a-f0-9]{32}")) }) {
                uiText(R.string.saves_sync_unexpected_files)
            }
            require(result.put(parts.first(), Revision(parts.first(), parents, name)) == null) { uiText(R.string.saves_sync_duplicate) }
            require(result.size <= MAX_VERSIONS) { uiText(R.string.saves_sync_too_many) }
        }
        val seen = mutableSetOf<String>()
        while (seen.size < result.size) {
            val before = seen.size
            for (node in result.values) if (seen.containsAll(node.parents)) seen.add(node.id)
            require(seen.size > before) { uiText(R.string.saves_sync_history_missing) }
        }
        return result
    }

    private fun latest(history: Map<String, Revision>) =
        (history.keys - history.values.flatMap { it.parents }.toSet()).sorted()

    private fun ensureActive() = check(active()) { uiText(R.string.saves_sync_stopped) }

    private fun readLocal(): Pair<List<SaveFile>, SaveManifest> {
        require(root.isDirectory && root.canonicalFile == root.absoluteFile) { uiText(R.string.saves_sync_unavailable) }
        val base = requireNotNull(SavePaths.resolve(root, folder)) { uiText(R.string.saves_sync_bad_folder) }
        require(base.canonicalFile == base.absoluteFile && !Files.isSymbolicLink(base.toPath()) &&
            (!base.exists() || (base.isDirectory && base.canRead()))) { uiText(R.string.saves_sync_unreadable) }
        val files = SaveCollect.collect(roots, listOf(SaveRoot.Prefix to folder))
        require(files.all { SaveTransfer.allowed(SaveEntry(it.root, it.path, 0, "")) }) {
            uiText(R.string.saves_sync_unsupported)
        }
        val manifest = SaveArchive.snapshot(title.source, title.id, "Lunet", files, System.currentTimeMillis())
        if (files.isNotEmpty()) checkScope(manifest)
        return files to manifest
    }

    private fun checkScope(manifest: SaveManifest) {
        SaveTransfer.validate(manifest, title)
        require(SaveTransfer.folders(manifest).single() == folder) { uiText(R.string.saves_sync_scope_mismatch) }
    }

    private fun checkRevision(manifest: SaveManifest, node: Revision) {
        checkScope(manifest)
        require(revision(fingerprint(manifest), node.parents) == node) { uiText(R.string.saves_sync_revision_mismatch) }
    }

    private fun <T> verified(input: InputStream, node: Revision, block: (SaveManifest, File) -> T): T {
        val staging = File(cache, "sync-" + UUID.randomUUID())
        try {
            val (data, error) = SaveArchive.verify(input, staging)
            val manifest = requireNotNull(data) { error ?: uiText(R.string.saves_sync_damaged) }
            checkRevision(manifest, node)
            return block(manifest, staging)
        } finally {
            staging.deleteRecursively()
        }
    }

    /** Called under RuntimeDataLease. Never replace files after an offline edit, a fork, a
     * missing ancestor or an expired confirmation. Never propagate deletions automatically. */
    fun sync(base: Base?, choice: Choice? = null, uploadOnly: Boolean = false): Outcome {
        ensureActive()
        SaveArchive.recover(root, backups, title)
        var (files, local) = readLocal()
        var content = fingerprint(local)
        val history = readHistory()
        val heads = latest(history)
        val state = State(content, heads)
        check(heads.size <= 4) { uiText(R.string.saves_sync_too_many_branches) }
        fun conflict(why: SaveSyncStatus, known: SaveManifest? = null): Outcome.Conflict {
            val versions = if (uploadOnly) emptyMap() else heads.associateWith { id ->
                ensureActive()
                val node = history.getValue(id)
                val manifest = known?.takeIf { heads.size == 1 }
                    ?: shared.open(node.file).use { SaveArchive.preview(it) }.also { checkRevision(it, node) }
                Details(manifest.createdAtMs, manifest.entries.size, manifest.entries.sumOf { it.size })
            }
            val here = Details(files.maxOfOrNull { it.file.lastModified() }, files.size, local.entries.sumOf { it.size })
            return Outcome.Conflict(state, why, here, versions)
        }
        if (choice != null && (choice.shown != state || choice.remote != null && choice.remote !in heads))
            return conflict(SaveSyncStatus.Changed)
        if (choice == null) {
            if (base != null && base.revision !in history)
                return conflict(SaveSyncStatus.Missing)
            if (heads.size > 1) return conflict(SaveSyncStatus.Diverged)
            if (base?.revision == heads.singleOrNull() && base?.local == content)
                return Outcome.Done(base, SaveSyncStatus.Current)
            if (heads.isEmpty() && files.isEmpty()) return Outcome.Done(null, SaveSyncStatus.Empty)
        }

        val selected = if (choice != null) choice.remote else heads.singleOrNull()?.takeUnless { it == base?.revision }
        var restored = false
        if (selected != null) {
            if (uploadOnly) return conflict(SaveSyncStatus.RemoteNewer)
            val node = history.getValue(selected)
            val decision = shared.open(node.file).use { input ->
                verified(input, node) { remote, staging ->
                    val remoteContent = fingerprint(remote)
                    if (remoteContent == content) return@verified null
                    val paths = remote.entries.mapTo(mutableSetOf()) { it.path }
                    val hasLocalOnly = local.entries.any { it.path !in paths }
                    if (choice == null) {
                        if ((base == null && files.isNotEmpty()) || (base != null && base.local != content))
                            return@verified conflict(SaveSyncStatus.BothChanged, remote)
                        if (hasLocalOnly)
                            return@verified conflict(SaveSyncStatus.DifferentFiles, remote)
                    }
                    // A merge needs a new version. Refuse before replacing any local files.
                    if (heads.size > 1 || hasLocalOnly) check(history.size < MAX_VERSIONS) { FULL_HISTORY }
                    ensureActive()
                    check(latest(readHistory()) == heads && fingerprint(readLocal().second) == content) { uiText(R.string.saves_sync_changing) }
                    ensureActive()
                    val applied = SaveArchive.apply(remote, staging, roots, title.source, title.id, false,
                        File(backups, UUID.randomUUID().toString()), ::ensureActive)
                    if (applied is SaveImportResult.Refused) error(applied.reason)
                    restored = true
                    null
                }
            }
            if (decision != null) return decision
            if (restored) {
                val current = readLocal()
                files = current.first
                local = current.second
                content = fingerprint(local)
            }
            if (heads.size == 1 && revision(content, node.parents) == node)
                return Outcome.Done(Base(selected, content), if (restored) SaveSyncStatus.Restored else SaveSyncStatus.Current)
        }

        if (files.isEmpty()) return conflict(SaveSyncStatus.EmptyLocal)
        check(history.size < MAX_VERSIONS) { FULL_HISTORY }
        val next = revision(content, heads)
        ensureActive()
        shared.publish(next.file, { out -> SaveArchive.write(out, local, files) }, { written ->
            verified(written, next) { _, _ -> Unit }
            ensureActive()
            check(latest(readHistory()) == heads) { uiText(R.string.saves_sync_newer) }
            ensureActive()
        })
        check(latest(readHistory()) == listOf(next.id)) { uiText(R.string.saves_sync_concurrent) }
        return Outcome.Done(Base(next.id, content), if (restored) SaveSyncStatus.Merged else SaveSyncStatus.Uploaded)
    }

    companion object {
        const val MAX_VERSIONS = 128
        private val FULL_HISTORY get() = uiText(R.string.saves_sync_history_full)

        fun versionPrefix(title: TransferTitle, folder: String) =
            "lunet-v1-" + digest(listOf(title.source, title.id, folder)) + "-"

        private fun digest(values: List<String>): String {
            val hash = MessageDigest.getInstance("SHA-256")
            for (value in values) {
                hash.update(value.toByteArray())
                hash.update(0)
            }
            return hash.digest().take(16).joinToString("") { "%02x".format(it) }
        }
    }
}
