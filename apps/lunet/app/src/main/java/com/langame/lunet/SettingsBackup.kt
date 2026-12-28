package com.langame.lunet

import java.io.File
import java.nio.file.Files
import java.nio.file.StandardCopyOption
import java.security.MessageDigest

internal data class SettingsBackupState(val backup: Boolean, val id: String? = null, val interrupted: Boolean = false)

internal class SettingsBackup(private val file: File) {
    private val pending = File(file.parentFile, "${file.name}.pending")

    /** A crash can leave the new store backup next to the previous preferences. Match
     * both files before undoing either side, including after an interrupted JNI call. */
    fun prepare(store: SettingsBackupState): SettingsBackupState {
        if (store.interrupted) return store
        val id = store.id
        if (id != null) {
            // Consume a matching staging file even when both copies are identical. A
            // store-only retry must not find and replay an already restored snapshot.
            if (pending.isFile && digest(pending.readBytes()) == id) publish()
            else check(!file.exists() || file.isFile && digest(file.readBytes()) == id) {
                uiText(R.string.storage_reset_mismatch)
            }
        } else {
            // Older builds staged the snapshot without a matching store identifier.
            val legacy = File(file.parentFile, "${file.name}.tmp")
            check(!file.isFile || !legacy.isFile || file.readBytes().contentEquals(legacy.readBytes())) {
                uiText(R.string.storage_reset_conflict)
            }
        }
        return store.copy(backup = store.backup || file.isFile)
    }

    fun reset(snapshot: () -> String, resetStore: (String) -> Unit, resetApp: () -> Unit): ResetStep {
        val id = try {
            val directory = file.parentFile ?: error(uiText(R.string.storage_reset_undo_failed))
            check(directory.isDirectory || directory.mkdirs()) { uiText(R.string.storage_reset_undo_failed) }
            val bytes = snapshot().toByteArray()
            pending.outputStream().use {
                it.write(bytes)
                it.fd.sync()
            }
            digest(bytes)
        } catch (e: Exception) {
            return ResetStep.Failed(HomeUiText.resetBackupFailed + SettingsResetFlow.errorOf(e))
        }
        try {
            resetStore(id)
        } catch (e: Exception) {
            // Losing the reply does not tell us whether the store published this id.
            if (e is SessionActiveException) return ResetStep.SessionActive
            val error = SettingsResetFlow.errorOf(e)
            val reason = if (error.contains(SettingsResetFlow.UNKNOWN_OP)) HomeUiText.resetSideUnavailable else error
            return ResetStep.Failed(uiText(R.string.storage_reset_unconfirmed, reason))
        }
        val app = try {
            publish()
            resetApp()
            SideOutcome.Done
        } catch (e: Exception) {
            SideOutcome.Failed(SettingsResetFlow.errorOf(e))
        }
        return ResetStep.Done(app, SideOutcome.Done, undo = true)
    }

    fun restore(
        store: SettingsBackupState,
        restoreStore: () -> Boolean,
        write: (Map<String, Map<String, Any>>) -> Unit,
    ): ResetStep {
        if (store.interrupted) {
            check(restoreStore()) { uiText(R.string.storage_reset_missing) }
            return ResetStep.Recovered
        }
        prepare(store)
        val native = runCatching { restoreStore() }
        val storeError = native.exceptionOrNull()?.let(SettingsResetFlow::errorOf)
        if (SettingsResetFlow.sessionActive(storeError)) return ResetStep.SessionActive
        val prefs = runCatching {
            if (!file.isFile) return@runCatching false
            write(SettingsBackupCodec.decode(file.readText()))
            check(file.delete()) { uiText(R.string.storage_reset_cleanup_failed) }
            true
        }
        return SettingsResetFlow.afterRestore(storeError, native.getOrNull(),
            prefs.exceptionOrNull()?.let(SettingsResetFlow::errorOf), prefs.getOrDefault(false))
    }

    private fun publish() {
        Files.move(pending.toPath(), file.toPath(), StandardCopyOption.ATOMIC_MOVE, StandardCopyOption.REPLACE_EXISTING)
    }

    private fun digest(bytes: ByteArray): String =
        MessageDigest.getInstance("SHA-256").digest(bytes).joinToString("") { "%02x".format(it) }
}
