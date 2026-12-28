package com.langame.lunet

import java.io.File
import java.io.FileNotFoundException
import java.io.FileOutputStream
import java.io.InputStream

/** Debug APK data source. Rust verifies the signed catalog and hashes the completed part at install. */
internal object OfflineComponent {
    private const val BASE = "apk://lunet-offline"
    private val hex = Regex("[0-9a-f]{64}")
    private val sizeError get() = uiText(R.string.setup_offline_size_error)

    /** Only this source can select the APK-specific key. Keep normal and development keys separate. */
    fun isBundled(sourcesJson: String?): Boolean {
        val root = sourcesJson?.let { MiniJson.parse(it, strict = true) } as? Map<*, *> ?: return false
        val sources = root["sources"] as? Map<*, *> ?: return false
        if (BASE !in sources.values) return false
        check(root.size == 1 && sources.size == 1 && sources["bundled"] == BASE) {
            uiText(R.string.setup_offline_invalid_source)
        }
        return true
    }

    /** Only an exact, reviewed offline predecessor may use a successor's full signed kit.
     * Never add a retired key to the set of keys trusted for arbitrary imports. */
    fun isPredecessor(debug: Boolean, stored: String, read: (String) -> String): Boolean {
        if (!debug) return false
        val pin = try {
            read("lunet-offline/previous-setup.sha256")
        } catch (_: FileNotFoundException) {
            return false
        }
        check(hex.matches(pin)) { uiText(R.string.setup_offline_invalid_fingerprint) }
        val digest = java.security.MessageDigest.getInstance("SHA-256").digest(stored.toByteArray())
        val hash = digest.joinToString("") { "%02x".format(it) }
        if (hash == pin) return true
        // A device can skip a release or still have the original setup on disk. The kit
        // builder checks every link against the next kit and preserves all prior entries.
        val older = try {
            read("lunet-offline/ancestor-setups.sha256").split('\n')
        } catch (_: FileNotFoundException) {
            return false
        }
        check(older.size <= 16 && older.all(hex::matches)) { uiText(R.string.setup_offline_invalid_fingerprint) }
        return hash in older
    }

    fun trustedKey(debug: Boolean, signed: Boolean, read: (String) -> String): String {
        check(debug && signed) { uiText(R.string.setup_offline_debug_required) }
        val key = try {
            read("lunet-offline/public-key.hex")
        } catch (missing: FileNotFoundException) {
            throw IllegalStateException(uiText(R.string.setup_offline_missing_key), missing)
        }
        check(hex.matches(key)) { uiText(R.string.setup_offline_invalid_key) }
        return key
    }

    fun transfer(
        digest: String,
        part: File,
        offset: Long,
        size: Long,
        open: (String) -> InputStream,
        cancelled: () -> Boolean,
        progress: (Long, Long) -> Unit,
    ) {
        check(hex.matches(digest)) { uiText(R.string.setup_offline_invalid_sha) }
        check(size > 0 && offset in 0..size && part.isFile && part.length() == offset) {
            uiText(R.string.setup_offline_resume_changed)
        }
        fun checkActive() { if (cancelled()) throw DownloadCancelled() }
        checkActive()
        val asset = try {
            open("lunet-offline/${digest}.bin")
        } catch (missing: FileNotFoundException) {
            throw IllegalStateException(uiText(R.string.setup_offline_missing), missing)
        }
        asset.use { input ->
            val buffer = ByteArray(64 * 1024)
            var remaining = offset
            while (remaining > 0) {
                checkActive()
                // A compressed asset can return a short skip or no progress.
                val skipped = input.skip(minOf(remaining, 4L * 1024 * 1024))
                if (skipped > 0) {
                    remaining -= skipped
                } else {
                    val n = input.read(buffer, 0, minOf(remaining, buffer.size.toLong()).toInt())
                    check(n > 0) { sizeError }
                    remaining -= n
                }
            }
            checkActive()
            FileOutputStream(part, true).use { out ->
                var copied = offset
                while (copied < size) {
                    checkActive()
                    val n = input.read(buffer)
                    check(n > 0 && n <= size - copied) { sizeError }
                    out.write(buffer, 0, n)
                    copied += n
                    progress(copied, size)
                }
                checkActive()
                check(input.read() == -1) { sizeError }
                out.fd.sync()
            }
        }
        if (offset == size) progress(size, size)
        checkActive()
    }
}
