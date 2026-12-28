package com.langame.lunet

import java.io.BufferedInputStream
import java.io.DataInputStream
import java.io.EOFException
import java.nio.BufferUnderflowException
import java.nio.ByteBuffer
import java.nio.ByteOrder.LITTLE_ENDIAN
import java.nio.channels.Channels
import java.nio.charset.CharacterCodingException
import java.nio.file.Files
import java.nio.file.LinkOption.NOFOLLOW_LINKS
import java.nio.file.Path
import java.nio.file.StandardOpenOption.READ
import java.security.MessageDigest
import java.util.TreeSet
import java.util.zip.Inflater
import java.util.zip.InflaterInputStream
import java.util.zip.ZipException

/**
 * The BuildPatchServices binary FileManifestList is columnar. Older JSON stores one row per file.
 * Parse the entire list before opening any game file. SHA-1 only checks local consistency.
 * https://dev.epicgames.com/documentation/unreal-engine/API/Runtime/BuildPatchServices/IBuildManifest
 */
internal object EpicVerifyManifest {
    private const val MAGIC = 0x44bec00c
    private const val HEADER = 41
    private const val MAX_BODY = 32 * 1024 * 1024
    private const val MAX_FILES = 120_000
    private const val MAX_GAME = 1L shl 40
    private val privateFolders = setOf(".egstore", "save", "saved", "saves", "savegames", "savegame", "saved games", "userdata")
    private val device = Regex("""(?i)(?:con|prn|aux|nul|com[1-9]|lpt[1-9])(?:\..*)?""")

    class Entry(val name: String) {
        val sha1 = ByteArray(20)
        var tagged = false
        var bytes = 0L
    }

    fun read(path: Path, ensureActive: () -> Unit): List<Entry> = try {
        Files.newByteChannel(path, READ, NOFOLLOW_LINKS).use { channel ->
            val input = DataInputStream(BufferedInputStream(Channels.newInputStream(channel)))
            input.mark(4)
            val magic = Integer.reverseBytes(input.readInt())
            input.reset()
            if (magic != MAGIC) {
                readJson(input, channel.size(), ensureActive)
            } else {
                val body = unpack(input, channel.size(), ensureActive)
                body.section(14) // ManifestMeta
                body.section(9) // ChunkDataList. No download or chunk decompression needed.
                val files = body.section(9)
                body.section(9) // CustomFields
                valid(!body.hasRemaining())
                fileList(files, ensureActive)
            }
        }
    } catch (_: EOFException) {
        invalid()
    } catch (_: ZipException) {
        invalid()
    } catch (_: CharacterCodingException) {
        invalid()
    } catch (_: BufferUnderflowException) {
        invalid()
    }

    private fun unpack(input: DataInputStream, size: Long, ensureActive: () -> Unit): ByteBuffer {
        val header = ByteBuffer.wrap(ByteArray(HEADER).also { input.readFully(it) }).order(LITTLE_ENDIAN)
        header.skip(4)
        val headerSize = header.int
        val plainSize = header.int
        val storedSize = header.int
        val hash = ByteArray(20).also { header.get(it) }
        val storage = header.get().toInt()
        supported(storage in 0..1 && header.int >= 14 && headerSize >= HEADER)
        supported(headerSize <= 4096 && plainSize <= MAX_BODY && storedSize <= MAX_BODY)
        valid(plainSize > 0 && storedSize >= 0)
        val payloadSize = size - headerSize
        if (storage == 0) {
            valid(payloadSize == plainSize.toLong() && (storedSize == 0 || storedSize == plainSize))
        } else {
            valid(payloadSize == storedSize.toLong() && storedSize > 0)
        }
        if (headerSize > HEADER) input.readFully(ByteArray(headerSize - HEADER))
        ensureActive()
        val data = ByteArray(plainSize)
        val sha1 = MessageDigest.getInstance("SHA-1")
        val inflater = if (storage == 1) Inflater() else null
        try {
            val source = if (inflater == null) input else InflaterInputStream(input, inflater, 32 * 1024)
            var offset = 0
            while (offset < plainSize) {
                ensureActive()
                val length = source.read(data, offset, minOf(plainSize - offset, 128 * 1024))
                valid(length > 0)
                sha1.update(data, offset, length)
                offset += length
            }
            valid(source.read() == -1)
            if (inflater != null) valid(inflater.finished() && inflater.bytesRead == payloadSize)
        } finally {
            inflater?.end()
        }
        valid(sha1.digest().contentEquals(hash))
        return ByteBuffer.wrap(data).order(LITTLE_ENDIAN)
    }

    private fun readJson(input: DataInputStream, size: Long, ensureActive: () -> Unit): List<Entry> {
        // MiniJson materializes the tree, so give legacy manifests a tighter bound.
        supported(size in 4L..1_048_576L)
        ensureActive()
        val text = ByteArray(size.toInt()).also { input.readFully(it) }
            .decodeToString(throwOnInvalidSequence = true).removePrefix("\uFEFF")
        valid(input.read() == -1)
        supported(text.trimStart().startsWith('{'))
        val json = MiniJson.parse(text, strict = true) as? Map<*, *> ?: invalid()
        val rows = json["FileManifestList"] as? List<*> ?: invalid()
        valid(rows.isNotEmpty() && rows.size <= MAX_FILES)
        val names = TreeSet(String.CASE_INSENSITIVE_ORDER)
        var total = 0L
        return rows.map { value ->
            ensureActive()
            val row = value as? Map<*, *> ?: invalid()
            val name = (row["Filename"] as? String ?: invalid()).replace('\\', '/')
            validateName(name)
            valid(names.add(name))
            supported("SymlinkTarget" !in row || row["SymlinkTarget"] == "")
            val entry = Entry(name)
            decodeBlob(row["FileHash"], 20).copyInto(entry.sha1)
            valid(entry.sha1.any { it != 0.toByte() })
            if ("InstallTags" in row) {
                val tags = row["InstallTags"] as? List<*> ?: invalid()
                valid(tags.size <= 128 && tags.all { it is String })
                entry.tagged = tags.any { it != "" }
            }
            val parts = row["FileChunkParts"] as? List<*> ?: invalid()
            for ((index, part) in parts.withIndex()) {
                if (index % 1024 == 0) ensureActive()
                val bytes = decodeBlob((part as? Map<*, *>)?.get("Size"), 4)
                entry.bytes += (ByteBuffer.wrap(bytes).order(LITTLE_ENDIAN).int.toLong() and 0xffff_ffffL)
            }
            total += entry.bytes
            supported(total <= MAX_GAME)
            entry
        }
    }

    /** Legacy byte strings encode each byte as three decimal digits, including leading zeroes. */
    private fun decodeBlob(value: Any?, count: Int): ByteArray {
        val digits = value as? String ?: invalid()
        valid(digits.length == count * 3 && digits.all { it in '0'..'9' })
        return ByteArray(count) { index ->
            val byte = digits.substring(index * 3, index * 3 + 3).toInt()
            valid(byte <= 255)
            byte.toByte()
        }
    }

    private fun fileList(files: ByteBuffer, ensureActive: () -> Unit): List<Entry> {
        val version = files.get().toInt()
        supported(version in 0..2)
        val count = files.int
        valid(count > 0 && count <= files.remaining() / 37)
        supported(count <= MAX_FILES)
        val names = TreeSet(String.CASE_INSENSITIVE_ORDER)
        var characters = 0
        val entries = List(count) {
            ensureActive()
            val name = files.string().replace('\\', '/')
            characters += name.length
            supported(characters <= 8 * 1024 * 1024)
            validateName(name)
            valid(names.add(name))
            Entry(name)
        }
        repeat(count) { supported(files.string().isEmpty()) } // SymlinkTarget
        for (entry in entries) {
            files.get(entry.sha1)
            valid(entry.sha1.any { it != 0.toByte() })
        }
        files.skip(count) // FileMetaFlags
        for (entry in entries) {
            ensureActive()
            val tags = files.int
            valid(tags in 0..128)
            repeat(tags) { if (files.string().isNotEmpty()) entry.tagged = true }
        }
        var total = 0L
        for (entry in entries) {
            ensureActive()
            val parts = files.int
            valid(parts in 0..files.remaining() / 28)
            repeat(parts) { index ->
                if (index % 1024 == 0) ensureActive()
                val part = files.section(28)
                part.skip(20) // Chunk GUID and offset
                entry.bytes += (part.int.toLong() and 0xffff_ffffL)
            }
            total += entry.bytes
            supported(total <= MAX_GAME)
        }
        if (version >= 1) {
            repeat(count) {
                val hasMd5 = files.int
                valid(hasMd5 in 0..1)
                if (hasMd5 == 1) files.skip(16)
            }
            repeat(count) { index ->
                if (index % 1024 == 0) ensureActive()
                files.string() // MIME type
            }
        }
        if (version >= 2) files.skip(count * 32) // Additional SHA-256 column
        valid(!files.hasRemaining())
        return entries
    }

    private fun validateName(name: String) {
        valid(SavePaths.safe(name) != null && name.none { it in "<>\"|?*" })
        valid(name.codePoints().noneMatch { it in 0xD800..0xDFFF })
        val parts = name.split('/')
        valid(parts.size <= 64)
        for (part in parts) {
            valid(!part.endsWith('.') && !device.matches(part) && part.toByteArray().size <= 255)
            supported(part.lowercase() !in privateFolders)
        }
        supported(!name.endsWith(".sav", true) && !name.endsWith(".save", true))
    }

    /** Section sizes include the four-byte length itself. Cap the view at the section end. */
    private fun ByteBuffer.section(minSize: Int): ByteBuffer {
        val size = int
        valid(size >= minSize && size - 4 <= remaining())
        val result = slice().order(LITTLE_ENDIAN)
        result.limit(size - 4)
        skip(size - 4)
        return result
    }

    private fun ByteBuffer.skip(bytes: Int) {
        valid(bytes in 0..remaining())
        position(position() + bytes)
    }

    /** FString counts its NUL. Negative lengths count UTF-16LE code units. */
    private fun ByteBuffer.string(): String {
        val units = int
        if (units == 0) return ""
        valid(units in -4096..4096)
        val bytes = if (units < 0) -2 * units else units
        val encoded = slice()
        skip(bytes)
        encoded.limit(bytes)
        val charset = if (units < 0) Charsets.UTF_16LE else Charsets.UTF_8
        val result = charset.newDecoder().decode(encoded).toString()
        valid(result.endsWith('\u0000') && result.indexOf('\u0000') == result.lastIndex)
        return result.dropLast(1)
    }

    private fun valid(condition: Boolean) { if (!condition) invalid() }
    private fun invalid(): Nothing = throw EpicVerifyFailure(EpicVerifyIssue.INVALID)
    private fun supported(condition: Boolean) {
        if (!condition) throw EpicVerifyFailure(EpicVerifyIssue.UNSUPPORTED)
    }
}
