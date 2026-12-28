package com.langame.lunet

import android.content.Context
import java.io.File
import java.io.IOException
import java.security.MessageDigest

/**
 * Installs the bundled xkeyboard-config subset (`assets/xkb`) into `filesDir/xkb`.
 *
 * Lunet's libxkbcommon.so is built with `-Dxkb-config-root=/data/data/com.langame.lunet/files/xkb`
 * (see `apps/lunet/tools/xkb/build-libxkbcommon.ps1`), so the compositor finds the evdev rules and
 * the pc/us components there without any environment variable. The copy is keyed by the SHA-256
 * of `assets/xkb/MANIFEST.sha256`: a missing or different marker re-copies the whole tree through a
 * staging directory, and every file is checked against its manifest hash.
 */
internal object XkbData {
    /** Must match the libxkbcommon meson option `xkb-config-root`. */
    const val COMPILED_ROOT = "/data/data/com.langame.lunet/files/xkb"
    const val ASSET_DIR = "xkb"
    const val MANIFEST = "MANIFEST.sha256"
    const val MARKER = ".lunet-xkb-manifest-sha256"

    /** Reads one asset path (relative to the assets root). */
    fun interface Source {
        fun read(path: String): ByteArray
    }

    /**
     * Installs into `filesDir/xkb`. `filesDir` is `/data/user/0/<pkg>/files`, and for user 0 that
     * resolves to the same directory as `/data/data/<pkg>/files`; any other user or a renamed
     * package fails here instead of silently missing the keymap.
     */
    fun install(context: Context): File {
        val root = File(context.filesDir, ASSET_DIR)
        val expected = File(COMPILED_ROOT)
        check(root.canonicalPath == expected.canonicalPath) {
            "xkb: ${root.path} (${root.canonicalPath}) is not libxkbcommon's root $COMPILED_ROOT"
        }
        install(Source { context.assets.open(it).use { s -> s.readBytes() } }, root)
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
