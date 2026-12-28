package com.langame.lunet

import android.content.Context
import java.io.File
import java.io.IOException
import java.security.MessageDigest

/** Keyboard layouts verified against the APK manifest before the compositor starts. */
internal object XkbData {
    const val ASSET_DIR = "xkb"
    const val MANIFEST = "MANIFEST.sha256"
    const val MARKER = ".lunet-xkb-manifest-sha256"

    /** Reads one asset path (relative to the assets root). */
    fun interface Source {
        fun read(path: String): ByteArray
    }

    fun install(context: Context): File {
        val root = File(context.filesDir, ASSET_DIR)
        install(Source { context.assets.open(it).use { s -> s.readBytes() } }, root)
        // libxkbcommon reads these when Smithay creates the keyboard, including on secondary users.
        android.system.Os.setenv("XKB_CONFIG_ROOT", root.absolutePath, true)
        android.system.Os.setenv("XKB_CONFIG_EXTRA_PATH", root.absolutePath, true)
        return root
    }

    /** Returns true when files were (re)copied, false when the marker already matched. */
    @Synchronized
    fun install(source: Source, root: File): Boolean {
        val manifest = source.read("$ASSET_DIR/$MANIFEST")
        val want = hex(manifest)
        val marker = File(root, MARKER)
        if (marker.isFile && marker.readText() == want) return false

        val parent = root.absoluteFile.parentFile ?: throw IOException("xkb: no parent for $root")
        val stage = File(parent, "${root.name}.staging")
        if (stage.exists() && !stage.deleteRecursively()) throw IOException("xkb: cannot clear $stage")
        for ((rel, sha) in assetDigests(manifest)) {
            val bytes = source.read("$ASSET_DIR/$rel")
            check(hex(bytes) == sha) { "xkb: $rel does not match its manifest hash" }
            val out = File(stage, rel)
            out.parentFile?.mkdirs()
            out.writeBytes(bytes)
        }
        File(stage, MANIFEST).writeBytes(manifest)
        File(stage, MARKER).writeText(want)
        if (root.exists() && !root.deleteRecursively()) throw IOException("xkb: cannot replace $root")
        if (!stage.renameTo(root)) throw IOException("xkb: cannot move $stage to $root")
        return true
    }

    private fun hex(bytes: ByteArray): String =
        MessageDigest.getInstance("SHA-256").digest(bytes).joinToString("") { "%02x".format(it) }
}
