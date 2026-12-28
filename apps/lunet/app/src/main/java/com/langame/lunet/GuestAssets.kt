package com.langame.lunet

import java.io.File
import java.io.FileNotFoundException
import java.io.IOException
import java.io.InputStream
import java.io.OutputStream
import java.nio.file.Files
import java.nio.file.LinkOption.NOFOLLOW_LINKS
import java.security.MessageDigest

/** Read the sha256sum manifest shared by keyboard layouts and bundled guest files. */
internal fun assetDigests(bytes: ByteArray): Map<String, String> = buildMap {
    for (line in bytes.toString(Charsets.UTF_8).lineSequence()) {
        if (line.isBlank()) continue
        val name = line.drop(66)
        val sha = line.take(64)
        require(line.startsWith("  ", 64) && sha.all { it in "0123456789abcdef" }) { "Invalid asset digest" }
        require('\\' !in name && name.split('/').none { it.isEmpty() || it == ".." || it == "." }) { "Invalid asset path" }
        require(put(name, sha) == null) { "Duplicate asset: $name" }
    }
}

/** One store per app process. The APK manifest supplies the digest before opening a large archive. */
internal class GuestAssets(val directory: File, private val open: (String) -> InputStream) {
    private data class Verified(val size: Long, val modified: Long)
    private val verified = mutableMapOf<String, Verified>()
    private val digests by lazy {
        val stream = try {
            open("guest/MANIFEST.sha256")
        } catch (_: FileNotFoundException) {
            null // Most APKs download components separately.
        }
        stream?.use { assetDigests(it.readBytes()) }.orEmpty()
    }

    /** False means the optional component was not bundled. Keep the previous file on any failed copy. */
    @Synchronized
    fun install(name: String): Boolean {
        try {
            val expected = digests[name] ?: return false
            val file = File(directory, name)
            val archive = name.endsWith(".tar.zst")
            val stamp = if (archive) File(directory, ".${name.removeSuffix(".tar.zst")}.sha256") else null
            val exists = Files.isRegularFile(file.toPath(), NOFOLLOW_LINKS)
            val cached = exists && verified[name] == Verified(file.length(), file.lastModified())
            if (!cached && (!exists || file.inputStream().use { digest(it) } != expected)) {
                file.replaceAtomically { tmp ->
                    val actual = open("guest/$name").use { src ->
                        tmp.outputStream().use { dst -> digest(src, dst) }
                    }
                    check(tmp.length() > 0 && actual == expected) { uiText(R.string.session_verify_failed) }
                    tmp.setReadable(true, false)
                    if (!archive) tmp.setExecutable(true, false)
                }
            }
            // The native Proton overlay updater also reads this completion marker.
            if (stamp != null && (!stamp.isFile || stamp.length() != 64L || stamp.readText() != expected)) {
                stamp.replaceAtomically { it.writeText(expected) }
            }
            if (!cached) verified[name] = Verified(file.length(), file.lastModified())
            return true
        } catch (e: IOException) {
            throw IllegalStateException(uiText(R.string.session_prepare_failed), e)
        }
    }

    private fun digest(src: InputStream, dst: OutputStream? = null): String {
        val hash = MessageDigest.getInstance("SHA-256")
        val buffer = ByteArray(64 * 1024)
        while (true) {
            val n = src.read(buffer)
            if (n < 0) break
            hash.update(buffer, 0, n)
            dst?.write(buffer, 0, n)
        }
        return hash.digest().joinToString("") { "%02x".format(it) }
    }
}
