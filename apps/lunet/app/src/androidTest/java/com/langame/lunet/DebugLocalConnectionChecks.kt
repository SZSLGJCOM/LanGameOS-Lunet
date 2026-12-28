package com.langame.lunet

import android.content.Context
import android.content.ContextWrapper
import android.content.Intent
import android.content.pm.ApplicationInfo
import android.system.Os
import android.system.OsConstants
import java.io.File
import java.security.KeyStore
import java.util.UUID

/** Dedicated storage probe only: isolated files reuse, but never replace/remove, the existing key. */
internal fun verifyDebugLocalConnection(context: Context) {
    val alias = "com.langame.lunet.paired-host"
    check(KeyStore.getInstance("AndroidKeyStore").apply { load(null) }.containsAlias(alias)) {
        "Storage probe requires an existing saved test host; it must not create the user's key"
    }
    val existingFile = context.noBackupFilesDir.resolve("paired-host.enc")
    val existingCiphertext = existingFile.readBytes()
    val source = context.filesDir.resolve("nearby-grant.json").readBytes()
    val root = context.cacheDir.resolve("lunet-local-connection-check-${UUID.randomUUID()}")
    check(root.mkdir())
    val files = root.resolve("files").apply { check(mkdir()) }
    val saved = root.resolve("saved").apply { check(mkdir()) }
    val isolated = LocalConnectionContext(context, files, saved)
    val store = GrantStore(isolated)
    val staged = files.resolve("nearby-grant.json")
    try {
        val releaseContext = LocalConnectionContext(context, files, saved, debuggable = false)
        check(!DebugLocalConnection.takeRequest(releaseContext, Intent()))
        check(runCatching { DebugLocalConnection.takeRequest(releaseContext, Intent().putExtra("connectLocalHost", true)) }.isFailure)
        check(DebugLocalConnection.takeRequest(isolated, Intent().putExtra("connectLocalHost", true)))

        files.resolve("other-host.json").writeBytes(source)
        check(runCatching { DebugLocalConnection.consume(isolated, store).close() }.isFailure) {
            "Local connection accepted a different staging filename"
        }
        staged.writeBytes(source)
        DebugLocalConnection.consume(isolated, store).use { imported ->
            requireNotNull(store.load()).use { restored ->
                check(imported.endpoint == restored.endpoint && imported.sessionId == restored.sessionId)
            }
        }
        check(!staged.exists()) { "Successful local connection retained plaintext staging" }
        val isolatedCiphertext = saved.resolve("paired-host.enc").readBytes()

        staged.writeText("{}")
        check(runCatching { DebugLocalConnection.consume(isolated, store).close() }.isFailure)
        check(!staged.exists()) { "Invalid local import retained plaintext staging" }
        check(saved.resolve("paired-host.enc").readBytes().contentEquals(isolatedCiphertext)) {
            "Invalid local import replaced a saved host"
        }

        for (size in listOf(0, 131_073)) {
            staged.writeBytes(ByteArray(size))
            check(runCatching { DebugLocalConnection.consume(isolated, store).close() }.isFailure) {
                "Local connection accepted a staging file of $size bytes"
            }
            check(!staged.exists()) { "Invalid $size-byte local import retained plaintext staging" }
            check(saved.resolve("paired-host.enc").readBytes().contentEquals(isolatedCiphertext)) {
                "Invalid $size-byte local import replaced a saved host"
            }
        }

        // A file in place of the persistence directory deterministically fails
        // AtomicFile creation without changing permissions on any real host data.
        val blockedSaved = root.resolve("blocked-saved").apply { writeText("not-a-directory") }
        val saveFailureContext = LocalConnectionContext(context, files, blockedSaved)
        staged.writeBytes(source)
        check(runCatching { DebugLocalConnection.consume(saveFailureContext, GrantStore(saveFailureContext)).close() }.isFailure)
        check(!staged.exists()) { "Failed encrypted save retained plaintext staging" }
        check(saved.resolve("paired-host.enc").readBytes().contentEquals(isolatedCiphertext))

        staged.writeBytes(source)
        Os.chmod(files.path, OsConstants.S_IRUSR or OsConstants.S_IXUSR)
        try {
            val failure = runCatching { DebugLocalConnection.consume(isolated, store).close() }.exceptionOrNull()
                ?: error("Staging deletion failure was reported as connection success")
            check(failure.message?.contains("未能清理") == true)
            check(staged.isFile) { "Deletion failure fixture did not actually retain its staging file" }
            // Save completed before cleanup failed; the caller still receives a
            // failure and must not start a session with the returned credentials.
            requireNotNull(store.load()).close()
        } finally { Os.chmod(files.path, OsConstants.S_IRWXU) }
    } finally {
        source.fill(0)
        Os.chmod(files.path, OsConstants.S_IRWXU)
        check(root.canonicalFile.parentFile == context.cacheDir.canonicalFile)
        check(root.deleteRecursively()) { "Isolated local connection fixtures were not removed" }
        check(existingFile.readBytes().contentEquals(existingCiphertext)) { "Local connection probe changed the current saved host" }
        check(KeyStore.getInstance("AndroidKeyStore").apply { load(null) }.containsAlias(alias))
    }
}

private class LocalConnectionContext(
    base: Context,
    private val files: File,
    private val saved: File,
    private val debuggable: Boolean = true,
) : ContextWrapper(base) {
    override fun getFilesDir(): File = files
    override fun getNoBackupFilesDir(): File = saved
    override fun getApplicationInfo(): ApplicationInfo = ApplicationInfo(super.getApplicationInfo()).apply {
        flags = if (debuggable) flags or ApplicationInfo.FLAG_DEBUGGABLE else flags and ApplicationInfo.FLAG_DEBUGGABLE.inv()
    }
}
