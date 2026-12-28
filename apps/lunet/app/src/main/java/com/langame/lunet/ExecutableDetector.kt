package com.langame.lunet

import java.io.DataInputStream
import java.io.File
import java.io.IOException
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.nio.file.Files
import java.nio.file.LinkOption.NOFOLLOW_LINKS

/** Validates a selected Windows launcher before it is offered to Wine. */
internal object ExecutableDetector {
    private const val PE_HEADER_LIMIT = 64 * 1024 // Matches the Rust direct-launch reader.

    fun isWindowsProgram(root: File, relative: String): Boolean {
        if (!relative.endsWith(".exe", ignoreCase = true)) return false
        var file = root
        for (part in relative.split('/')) {
            if (part.isEmpty() || part == "." || part == ".." || '\\' in part || '\u0000' in part) return false
            if (!Files.isDirectory(file.toPath(), NOFOLLOW_LINKS)) return false
            file = File(file, part)
        }
        val path = file.toPath()
        if (!Files.isRegularFile(path, NOFOLLOW_LINKS)) return false
        return try {
            DataInputStream(Files.newInputStream(path, NOFOLLOW_LINKS)).use { input ->
                val header = ByteArray(64)
                input.readFully(header)
                if (header[0] != 'M'.code.toByte() || header[1] != 'Z'.code.toByte()) return false
                val offset = ByteBuffer.wrap(header).order(ByteOrder.LITTLE_ENDIAN).getInt(0x3c)
                if (offset !in header.size..(PE_HEADER_LIMIT - 6)) return false
                if (input.skipBytes(offset - header.size) != offset - header.size) return false
                if (input.readInt() != 0x50450000) return false // PE\0\0
                input.readUnsignedShort() // machine
                true
            }
        } catch (_: IOException) {
            false
        }
    }

}
