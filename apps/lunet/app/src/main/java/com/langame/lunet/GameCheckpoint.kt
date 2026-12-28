package com.langame.lunet

import java.io.File
import java.io.RandomAccessFile
import java.nio.file.Files
import java.nio.file.StandardCopyOption
import java.security.MessageDigest
import java.util.UUID

/** The app recovers saves before either local or mirrored launches. The runtime
 * process only checks markers, because opening and closing its own lease file
 * there could release the native worker's process-scoped lock. */
internal class LaunchSaveRecovery private constructor(val key: String, private val title: TransferTitle) {
    val profile = if (title.source == "steam") "steam" else "vkcube"
    private val separate = "$profile.games/$key"
    private fun backups(files: File, prefix: String) = File(files, "save-backups/$profile-$key/$prefix")

    fun pending(files: File) = SaveArchive.pending(backups(files, profile)) || SaveArchive.pending(backups(files, separate))

    fun requireReady(files: File) {
        check(!pending(files)) { uiText(R.string.saves_point_interrupted) }
    }

    fun prepare(files: File, components: File, live: () -> Boolean, separatePrefix: () -> Boolean) {
        if (!pending(files)) return
        RuntimeDataLease.acquire(files).use {
            check(!live()) { uiText(R.string.saves_point_exit_before_restore) }
            val isolated = separatePrefix()
            check(!SaveArchive.pending(backups(files, if (isolated) profile else separate))) {
                uiText(R.string.saves_point_previous_prefix)
            }
            val prefix = if (isolated) separate else profile
            val root = File(components.canonicalFile, "prefixes/$prefix")
            check(root.isDirectory && root.canonicalFile == root) { uiText(R.string.saves_point_missing_prefix) }
            SaveArchive.recover(root, backups(files, prefix), title)
            requireReady(files)
        }
    }

    companion object {
        fun forGame(game: String?, direct: DirectTitle?): LaunchSaveRecovery? {
            if (direct?.isGame == false) return null
            val key = direct?.settingsKey() ?: game ?: return null
            val title = TransferTitle.of(key, direct) ?: return null
            return LaunchSaveRecovery(key, title)
        }
    }
}

/**
 * One device-only save archive per explicitly selected game, Wine prefix and folder.
 * The runtime only reads the binding and issues an exit ticket. Only the app process can
 * enter [access], because the native worker owns the process-scoped file lock in :runtime.
 */
internal class GameCheckpoint(private val privateDir: File) {
    private val directory = File(privateDir, "game-checkpoints-v1")
    private val pending = File(directory, "pending")

    data class Binding(val key: String, val title: TransferTitle, val prefix: String, val folder: String) {
        val profile = if (title.source == "steam") "steam" else "vkcube"
        init {
            require(if (title.source == "steam") TransferTitle.of(key, null) == title
                else TitleSource.fromId(title.source) != null && key.startsWith(title.source + "-") &&
                    key.substringAfter('-').matches(Regex("[0-9a-f]{48}")) && title.id.matches(Regex("[0-9a-f]{64}")))
            require(prefix == profile || prefix == "$profile.games/$key")
            require(SavePaths.safe(folder) == folder && !SaveExclusions.excluded(folder))
            val parts = folder.split('/')
            require(parts.size >= 5 && parts[0] == "drive_c" && parts[1] == "users" && !parts[2].equals("Public", true) &&
                parts.drop(3).dropLast(1).joinToString("/") in SaveLocations.BASES) { uiText(R.string.saves_point_single_folder) }
        }

        fun encode() = listOf(key, title.source, title.id, prefix, folder).joinToString("\t")
        val token = MessageDigest.getInstance("SHA-256").digest(encode().toByteArray())
            .joinToString("") { "%02x".format(it) }

        fun checkManifest(manifest: SaveManifest) {
            SaveTransfer.validate(manifest, title)
            require(manifest.title == token && SaveTransfer.folders(manifest).single() == folder) {
                uiText(R.string.saves_point_mismatch)
            }
        }
    }

    data class Preview(val point: SaveManifest, val existing: List<SaveEntry>)

    private fun index(key: String): File {
        require(key.matches(Regex("[a-z0-9-]{1,64}")))
        return File(directory, "$key.binding")
    }
    private fun archive(binding: Binding) = File(directory, binding.token + ".zip")
    fun exists(binding: Binding) = archive(binding).isFile

    fun binding(key: String): Binding? {
        val file = index(key)
        if (!file.isFile) return null
        require(file.length() in 1..2048) { uiText(R.string.saves_point_invalid_record) }
        val fields = file.readText().split('\t')
        require(fields.size == 5 && fields.first() == key) { uiText(R.string.saves_point_wrong_game) }
        return Binding(key, TransferTitle(fields[1], fields[2]), fields[3], fields[4])
    }

    private fun commit(target: File, write: (File) -> Unit) {
        directory.mkdirs()
        val temp = File.createTempFile("point-", ".tmp", directory)
        try {
            write(temp)
            RandomAccessFile(temp, "rw").use { it.fd.sync() }
            Files.move(temp.toPath(), target.toPath(), StandardCopyOption.ATOMIC_MOVE, StandardCopyOption.REPLACE_EXISTING)
        } finally {
            Files.deleteIfExists(temp.toPath())
        }
    }

    // This nonce never schedules work. A later launch invalidates any queued exit callback,
    // even if it runs the very same title and exits before the app's file worker is free.
    fun invalidateExit() {
        check(!pending.exists() || pending.delete() || !pending.exists()) { uiText(R.string.saves_point_clear_failed) }
    }

    fun requestExit(binding: Binding): String {
        require(this.binding(binding.key) == binding) { uiText(R.string.saves_point_local_changed) }
        val ticket = binding.token + "-" + UUID.randomUUID()
        commit(pending) { it.writeText(ticket) }
        return ticket
    }

    /** The live-state check is additional to the lease. Publishing handle zero can precede
     * the last guest write. The lease must cover configuration, conflict checks and writes. */
    fun <T> access(files: File, binding: Binding, live: () -> Boolean, separatePrefix: () -> Boolean,
                   components: File, cache: File, operation: Access.() -> T): T =
        RuntimeDataLease.acquire(files).use {
            check(!live()) { uiText(R.string.saves_point_exit_first) }
            val profile = binding.profile
            val expected = if (separatePrefix()) "$profile.games/" + binding.key else profile
            require(binding.prefix == expected) { uiText(R.string.saves_point_prefix_changed) }
            val root = File(components.canonicalFile, "prefixes/$expected")
            require(root.canonicalFile == root && root.isDirectory) { uiText(R.string.saves_point_missing_environment) }
            val backups = File(files, "save-backups/$profile-" + binding.key + "/$expected")
            SaveArchive.recover(root, backups, binding.title)
            Access(binding, root, backups, cache.canonicalFile).operation()
        }

    inner class Access internal constructor(
        private val target: Binding, private val root: File, private val backups: File, private val cache: File,
    ) {
        private fun checkBinding() = check(binding(target.key) == target) { uiText(R.string.saves_point_folder_changed) }

        private fun folder(): File {
            val base = requireNotNull(SavePaths.resolve(root, target.folder)) { uiText(R.string.saves_point_invalid_folder) }
            require(base.canonicalFile == base && !Files.isSymbolicLink(base.toPath())) { uiText(R.string.saves_point_link) }
            return base
        }

        fun bind() {
            require(binding(target.key) == null) { uiText(R.string.saves_point_unlink_first) }
            require(folder().isDirectory && target.folder in SaveLocations.candidates(root)) { uiText(R.string.saves_point_pick_folder) }
            invalidateExit()
            commit(index(target.key)) { it.writeText(target.encode()) }
        }

        fun create(ticket: String? = null): SaveManifest {
            checkBinding()
            if (ticket != null) {
                check(ticket.startsWith(target.token + "-") && pending.isFile && pending.readText() == ticket) {
                    uiText(R.string.saves_point_session_changed)
                }
            }
            invalidateExit()
            require(folder().isDirectory) { uiText(R.string.saves_point_linked_missing) }
            val files = SaveCollect.collect(mapOf(SaveRoot.Prefix to root), listOf(SaveRoot.Prefix to target.folder))
            require(files.isNotEmpty() && files.all { SaveTransfer.allowed(SaveEntry(it.root, it.path, 0, "")) }) {
                uiText(R.string.saves_point_unsupported)
            }
            val manifest = SaveArchive.snapshot(target.title.source, target.title.id, target.token, files, System.currentTimeMillis())
            target.checkManifest(manifest)
            commit(archive(target)) { temp ->
                temp.outputStream().use { SaveArchive.write(it, manifest, files) }
                verified(temp) { actual, _ -> check(actual == manifest) { uiText(R.string.saves_point_verification) } }
            }
            return manifest
        }

        private fun <T> verified(file: File, read: (SaveManifest, File) -> T): T {
            require(file.isFile) { uiText(R.string.saves_point_missing) }
            val staging = File(cache, "checkpoint-" + UUID.randomUUID())
            try {
                val (manifest, failure) = file.inputStream().use { SaveArchive.verify(it, staging) }
                requireNotNull(manifest) { failure ?: uiText(R.string.saves_point_damaged) }
                target.checkManifest(manifest)
                return read(manifest, staging)
            } finally {
                staging.deleteRecursively()
            }
        }

        fun preview(): Preview {
            checkBinding()
            return verified(archive(target)) { manifest, _ ->
                Preview(manifest, SaveArchive.conflicts(root, manifest))
            }
        }

        fun restore(confirmed: Preview): SaveImportResult.Done {
            checkBinding()
            return verified(archive(target)) { manifest, staging ->
                require(confirmed == Preview(manifest, SaveArchive.conflicts(root, manifest))) {
                    uiText(R.string.saves_point_changed)
                }
                invalidateExit()
                val result = SaveArchive.apply(manifest, staging, mapOf(SaveRoot.Prefix to root),
                    target.title.source, target.title.id, false, File(backups, UUID.randomUUID().toString()))
                when (result) {
                    is SaveImportResult.Done -> result
                    is SaveImportResult.Refused -> error(result.reason)
                }
            }
        }
    }

    // Allow removal even if the user changed the game's prefix or the game was uninstalled.
    fun unbind(target: Binding) {
        check(binding(target.key) == target) { uiText(R.string.saves_point_folder_changed) }
        invalidateExit()
        Files.delete(index(target.key).toPath())
    }
}
