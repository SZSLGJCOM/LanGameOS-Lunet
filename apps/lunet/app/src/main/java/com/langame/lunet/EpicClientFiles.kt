package com.langame.lunet

import java.io.File
import java.io.InputStream
import java.io.RandomAccessFile
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.nio.file.Files
import java.util.UUID

/** The prefix is the one selected by the D3D11 session. No paths come from the imported .item. */
internal object EpicClientFiles {
    const val MAX_BYTES = 512L * 1024 * 1024
    private val stagedName = Regex("epic-install-[0-9a-f-]{36}\\.(msi|exe)")

    fun launcher(prefix: File): String? {
        if (!prefix.isDirectory || prefix.canonicalFile != prefix) return null
        EpicInstallIndex.modernLauncher(prefix)?.let { return it }
        for (root in listOf("Program Files (x86)", "Program Files")) {
            for (arch in listOf("Win64", "Win32")) {
                val rel = "$root/Epic Games/Launcher/Portal/Binaries/$arch/EpicGamesLauncher.exe"
                if (ExecutableDetector.isWindowsProgram(prefix, "drive_c/$rel")) return "C:\\" + rel.replace('/', '\\')
            }
        }
        return null
    }

    private fun runtime(files: File): File {
        val dir = File(files.canonicalFile, "guest/run")
        check(dir.canonicalFile == dir) { uiText(R.string.epic_runtime_folder) }
        return dir
    }

    fun staged(files: File, name: String): File {
        require(stagedName.matches(name))
        return File(runtime(files), name)
    }

    /** Run only under RuntimeDataLease with no live guest. Preserve all unrelated files. */
    fun discardStale(files: File) {
        val limit = System.currentTimeMillis() - 24 * 60 * 60 * 1000L
        for (file in runtime(files).listFiles().orEmpty()) {
            if (stagedName.matches(file.name) && file.lastModified() < limit && file.isFile && file.canonicalFile == file) {
                Files.deleteIfExists(file.toPath())
            }
        }
    }

    fun stage(files: File, input: InputStream, exe: Boolean = false, official: EpicBootstrap.Package? = null,
              active: () -> Boolean): File {
        val dir = runtime(files)
        check(dir.isDirectory || dir.mkdirs()) { uiText(R.string.epic_create_folder_failed) }
        val extension = if (exe) "exe" else "msi"
        val target = staged(files, "epic-install-${UUID.randomUUID()}.$extension")
        Files.createFile(target.toPath())
        var complete = false
        try {
            val digest = official?.let { java.security.MessageDigest.getInstance("SHA-256") }
            target.outputStream().use { out ->
                val block = ByteArray(128 * 1024)
                var count = 0L
                while (true) {
                    check(active()) { uiText(R.string.epic_canceled) }
                    val n = input.read(block)
                    if (n < 0) break
                    count += n
                    require(count <= MAX_BYTES) { uiText(R.string.epic_installer_size) }
                    digest?.update(block, 0, n)
                    out.write(block, 0, n)
                }
            }
            if (official != null) {
                check(!exe && target.length() == official.size &&
                    checkNotNull(digest).digest().joinToString("") { "%02x".format(it) } == official.sha256) {
                    uiText(R.string.epic_installer_checksum)
                }
            }
            if (exe) {
                require(ExecutableDetector.isWindowsProgram(dir, target.name)) { uiText(R.string.epic_installer_required) }
            } else require(isInstaller(target)) { uiText(R.string.epic_msi_required) }
            complete = true
            return target
        } finally {
            if (!complete) Files.deleteIfExists(target.toPath())
        }
    }

    // Check the MS-CFB root storage CLSID for a Windows Installer package. This checks the
    // container type only. It does not authenticate the publisher or authorize execution.
    private fun isInstaller(file: File): Boolean = RandomAccessFile(file, "r").use { input ->
        if (input.length() < 1024 || input.readLong() != 0xd0cf11e0a1b11ae1UL.toLong()) return false
        val header = ByteBuffer.allocate(52).order(ByteOrder.LITTLE_ENDIAN)
        input.seek(0)
        input.readFully(header.array())
        val shift = header.getShort(30).toInt()
        if (shift != 9 && shift != 12) return false
        val sector = header.getInt(48)
        val offset = (sector + 1L) shl shift
        if (sector < 0 || offset + 128 > input.length()) return false
        input.seek(offset + 66)
        if (input.read() != 5) return false
        input.seek(offset + 80)
        input.readLong() == 0x84100c0000000000UL.toLong() && input.readLong() == 0xc000000000000046UL.toLong()
    }
}
