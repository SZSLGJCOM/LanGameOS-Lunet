package com.langame.lunet

import android.content.Context
import android.system.Os
import java.io.File
import java.io.FileOutputStream
import java.io.InputStream

/**
 * Unpacks the Wine payload once and reconstructs the runtime tree under filesDir/g.
 *
 * `untrusted_app` may not map its own data files executable, so every ELF ships inside the APK's
 * nativeLibraryDir (as `lib*.so`, which is executable) and is linked into the tree by symlink;
 * only the PE/data files are real copies, and Wine's PE loader maps those through the
 * `lunet-tmpdirshim` mprotect fallback. The launch scripts are generated here with absolute paths.
 *
 * The payload is a plain USTAR archive (`assets/winefs/winefs.tar`); it is parsed inline to avoid
 * pulling in a new dependency.
 */
class WineDeploy(private val context: Context) {
    val root: File = File(context.filesDir, "g")
    private val nativeDir: String = context.applicationInfo.nativeLibraryDir
    var elfCount = 0
        private set

    fun ensureDeployed(log: (String) -> Unit) {
        val stamp = File(root, ".deployed-$VERSION")
        val map = readElfMap()
        if (stamp.exists()) {
            log("payload present (stamp ${stamp.name}); relinking for current nativeLibraryDir")
        } else {
            if (root.exists()) root.deleteRecursively()
            root.mkdirs()
            log("unpacking winefs.tar...")
            val files = context.assets.open("winefs/winefs.tar").use { extractUstar(it) { n -> if (n % 100 == 0) log("  ...$n files") } }
            log("unpacked $files PE/data files")
        }
        // Always (re)create ELF symlinks: nativeLibraryDir changes on every (re)install, so links
        // from an earlier install dangle and the loader reports the targets as missing. Relinking
        // is cheap and keeps the tree pointing at the current executable libraries.
        log("linking ${map.size} ELF images...")
        for ((rel, lib) in map) {
            val link = File(root, rel)
            link.parentFile?.mkdirs()
            link.delete() // removes a stale or dangling symlink; no-op otherwise
            Os.symlink(File(nativeDir, lib).absolutePath, link.absolutePath)
        }
        elfCount = map.size
        writeScripts()
        if (!stamp.exists()) stamp.writeText("ok")
    }

    /** Minimal USTAR reader: regular files and directories, name+prefix fields, octal sizes. */
    private fun extractUstar(input: InputStream, progress: (Int) -> Unit): Int {
        val header = ByteArray(512)
        var files = 0
        while (true) {
            if (!readFully(input, header)) break
            if (header.all { it.toInt() == 0 }) break
            val name = cstr(header, 0, 100)
            val prefix = cstr(header, 345, 155)
            val full = if (prefix.isEmpty()) name else "$prefix/$name"
            val size = octal(header, 124, 12)
            val type = header[156].toInt().let { if (it == 0) '0'.code else it }.toChar()
            val padded = ((size + 511L) / 512L) * 512L
            val dst = File(root, full)
            when (type) {
                '5' -> dst.mkdirs()
                '0', '\u0000' -> {
                    dst.parentFile?.mkdirs()
                    FileOutputStream(dst).use { copyExactly(input, it, size) }
                    skip(input, padded - size)
                    files++
                    progress(files)
                }
                else -> skip(input, padded)
            }
        }
        return files
    }

    private fun readFully(input: InputStream, buf: ByteArray): Boolean {
        var off = 0
        while (off < buf.size) {
            val r = input.read(buf, off, buf.size - off)
            if (r < 0) return off == 0 && false
            off += r
        }
        return true
    }

    private fun copyExactly(input: InputStream, out: FileOutputStream, size: Long) {
        val chunk = ByteArray(64 * 1024)
        var left = size
        while (left > 0) {
            val r = input.read(chunk, 0, minOf(chunk.size.toLong(), left).toInt())
            if (r < 0) throw java.io.IOException("short tar entry")
            out.write(chunk, 0, r)
            left -= r
        }
    }

    private fun skip(input: InputStream, count: Long) {
        var left = count
        val chunk = ByteArray(64 * 1024)
        while (left > 0) {
            val r = input.read(chunk, 0, minOf(chunk.size.toLong(), left).toInt())
            if (r < 0) break
            left -= r
        }
    }

    private fun cstr(b: ByteArray, off: Int, len: Int): String {
        var end = off
        while (end < off + len && b[end].toInt() != 0) end++
        return String(b, off, end - off, Charsets.US_ASCII)
    }

    private fun octal(b: ByteArray, off: Int, len: Int): Long {
        val s = cstr(b, off, len).trim()
        return if (s.isEmpty()) 0L else s.toLong(8)
    }

    private fun readElfMap(): List<Pair<String, String>> =
        context.assets.open("winefs/elfmap.txt").bufferedReader().useLines { lines ->
            lines.mapNotNull { l ->
                val parts = l.split('\t')
                if (parts.size == 2 && parts[0].isNotBlank()) parts[0] to parts[1] else null
            }.toList()
        }

    private fun writeScripts() {
        val g = root.absolutePath
        val ld = File(nativeDir, LD_LINUX).absolutePath
        // icd.json shipped with a baked gfxprobe path; repoint it at this package's PanVK symlink.
        val panvk = File(nativeDir, PANVK).absolutePath
        File(root, "icd.json").writeText(
            "{\"file_format_version\":\"1.0.1\",\"ICD\":{\"library_path\":\"$panvk\",\"api_version\":\"1.4.0\"}}"
        )
        File(root, "run-smoke.sh").writeText(script(g, ld, "$g/test", "d3d11smoke.exe", null))
        File(root, "run-cube.sh").writeText(script(g, ld, "$g/test/cube", "cube_offscreen.exe", "3000"))
    }

    private fun script(g: String, ld: String, workDir: String, exe: String, frames: String?): String {
        val framesLine = if (frames != null) "export LUNET_FRAMES=$frames\n" else ""
        return """
            |#!/system/bin/sh
            |G=$g
            |export VK_ICD_FILENAMES=${'$'}G/icd.json
            |export VK_DRIVER_FILES=${'$'}G/icd.json
            |export HOME=${'$'}G/home
            |export XDG_CACHE_HOME=${'$'}G/home/.cache
            |export TMPDIR=${'$'}G/tmp
            |export WINEPREFIX=${'$'}G/home/prefix
            |export WINEDEBUG=err+all,fixme-all
            |export WINEDLLOVERRIDES="d3d11,dxgi=n,b;mscoree,mshtml="
            |export DXVK_LOG_LEVEL=info
            |export DXVK_LOG_PATH=${'$'}G/home
            |export WINELOADER=${'$'}G/wine/usr/lib/wine/wine64
            |export WINESERVER=${'$'}G/wine/usr/lib/wine/wineserver64
            |${framesLine}unset DISPLAY WAYLAND_DISPLAY
            |mkdir -p ${'$'}G/home/.cache ${'$'}G/tmp ${'$'}G/home/prefix
            |cd $workDir
            |exec /system/bin/env LD_PRELOAD=${File(nativeDir, SHIM).absolutePath} $ld --library-path ${'$'}G/lib ${'$'}G/wine/usr/lib/wine/wine64 $exe
            |""".trimMargin()
    }

    private companion object {
        // Bumped when guest glibc PanVK ICD pin moves (v26.3.1-3 glibc replaces de6e217c…).
        const val VERSION = 2
        const val LD_LINUX = "lunetw_lib_ld_linux_aarch64_so_1.so"
        const val SHIM = "lunetw_lib_lunet_tmpdirshim_so.so"
        /** Guest glibc PanVK ICD (Wine). Not the Verified Android/Bionic ICD. */
        const val PANVK = "lunetw_lib_libvulkan_panfrost_so.so"
        /**
         * Verified Android/Bionic PanVK ICD in jniLibs (probe / App track).
         * Dual-track with [PANVK]; do not symlink this into the Wine guest tree.
         */
        const val PANVK_ANDROID = "liblunet_panvk_android.so"
    }
}
