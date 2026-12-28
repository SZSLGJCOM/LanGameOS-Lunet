package com.langame.lunet

import android.content.Context
import java.io.File
import java.security.MessageDigest
import java.security.SecureRandom

/**
 * Debug-only engineering token for [EngineeringLaunchActivity] and
 * [EngineeringTextFixtureReceiver]. Nothing is compiled in: the first check on a device
 * generates 32 random bytes into the app-private `no_backup/$FILE_NAME` (hex, mode 0600).
 * A host test reads it with `adb shell run-as com.langame.lunet cat no_backup/$FILE_NAME`
 * or provisions its own value there the same way. The value is never logged.
 */
internal object EngineeringToken {
    const val FILE_NAME = "lunet-engineering-token"
    private val VALID = Regex("^[0-9a-f]{64}$")

    fun matches(context: Context, value: String?): Boolean = matchesIn(context.noBackupFilesDir, value)

    @Synchronized
    internal fun matchesIn(directory: File, value: String?): Boolean {
        val expected = runCatching { current(directory) }.getOrNull() ?: return false
        if (value.isNullOrEmpty()) return false
        return MessageDigest.isEqual(expected.toByteArray(), value.trim().toByteArray())
    }

    /** Existing well-formed token, else a freshly generated one; null when the file is unusable. */
    private fun current(directory: File): String? {
        val file = File(directory, FILE_NAME)
        if (!file.exists()) {
            directory.mkdirs()
            val bytes = ByteArray(32).also { SecureRandom().nextBytes(it) }
            val hex = bytes.joinToString("") { "%02x".format(it) }
            val temporary = File(directory, "$FILE_NAME.tmp")
            temporary.writeText(hex)
            temporary.setReadable(false, false)
            temporary.setReadable(true, true)
            temporary.setWritable(false, false)
            temporary.setWritable(true, true)
            if (!temporary.renameTo(file)) {
                temporary.delete()
            }
        }
        return file.takeIf { it.isFile }?.readText()?.trim()?.takeIf { VALID.matches(it) }
    }
}
