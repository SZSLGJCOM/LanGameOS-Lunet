package com.langame.lunet

import android.content.Context
import java.io.File
import java.io.IOException
import java.io.InputStream
import java.nio.file.Files
import java.nio.file.StandardCopyOption
import java.security.MessageDigest
import java.util.concurrent.atomic.AtomicBoolean

/** One copy operation. A failed selection must never replace a working image. */
internal class GuestRootfsInstaller(
    private val target: File,
    private val expectedSha256: String,
) {
    constructor(context: Context, type: GuestSessionType = GuestSessionType.VKCUBE) : this(
        GuestRuntimeFiles.bundle(context, type),
        GuestRuntimeFiles.bundleSha256(type),
    )

    class ImageMismatch : IOException("Image does not match the selected runtime")

    private val cancelled = AtomicBoolean()

    fun cancel() = cancelled.set(true)

    /** Native import also verifies the file it actually opens before extraction. */
    fun install(source: InputStream, totalBytes: Long, progress: (copied: Long, total: Long) -> Unit): Boolean =
        source.use { input ->
            if (cancelled.get()) return false
            val part = File.createTempFile(target.name, ".part", target.absoluteFile.parentFile)
            try {
                val digest = MessageDigest.getInstance("SHA-256")
                part.outputStream().use { output ->
                    val buffer = ByteArray(1 shl 20)
                    var copied = 0L
                    while (!cancelled.get()) {
                        val n = input.read(buffer)
                        if (n < 0) break
                        output.write(buffer, 0, n)
                        digest.update(buffer, 0, n)
                        copied += n
                        progress(copied, totalBytes)
                    }
                    if (cancelled.get()) return false
                    val actual = digest.digest().joinToString("") { "%02x".format(it) }
                    if (actual != expectedSha256) throw ImageMismatch()
                    output.fd.sync()
                }
                if (cancelled.get()) return false
                Files.move(part.toPath(), target.toPath(), StandardCopyOption.ATOMIC_MOVE, StandardCopyOption.REPLACE_EXISTING)
                true
            } finally {
                part.delete()
            }
        }
}
