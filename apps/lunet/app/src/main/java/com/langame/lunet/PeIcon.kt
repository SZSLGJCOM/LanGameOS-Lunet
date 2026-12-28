package com.langame.lunet

import java.io.File
import java.io.RandomAccessFile

/**
 * Reads the application icon of a Windows executable from its own resources (no network, no
 * shell): the first `RT_GROUP_ICON` entry, the largest image in it. The result is either the
 * PNG stored in the file or the DIB wrapped as a one-image `.ico`, both of which
 * `BitmapFactory` decodes. Pure JVM; every offset is bounds-checked and anything malformed is
 * null, never an exception. Format knowledge is from Microsoft's published PE/COFF and resource
 * layouts; no third-party code.
 */
internal object PeIcon {
    /** Bytes of one icon image; real ones are well below this. */
    const val MAX_ICON_BYTES = 4 * 1024 * 1024
    private const val MAX_ENTRIES = 4096
    private const val RT_ICON = 3
    private const val RT_GROUP_ICON = 14
    private val PNG = byteArrayOf(0x89.toByte(), 'P'.code.toByte(), 'N'.code.toByte(), 'G'.code.toByte())

    /** Random access to an executable. */
    interface Source {
        val size: Long
        /** [len] bytes at [offset], or null past the end. */
        fun read(offset: Long, len: Int): ByteArray?
    }

    class BytesSource(private val bytes: ByteArray) : Source {
        override val size: Long get() = bytes.size.toLong()
        override fun read(offset: Long, len: Int): ByteArray? =
            if (offset < 0 || len < 0 || offset + len > bytes.size) null else bytes.copyOfRange(offset.toInt(), offset.toInt() + len)
    }

    /** The icon of [exe] (PNG or ICO bytes), or null. */
    fun read(exe: File): ByteArray? = runCatching {
        RandomAccessFile(exe, "r").use { file ->
            extract(object : Source {
                override val size: Long = file.length()
                override fun read(offset: Long, len: Int): ByteArray? {
                    if (offset < 0 || len < 0 || offset + len > size) return null
                    val out = ByteArray(len)
                    file.seek(offset)
                    file.readFully(out)
                    return out
                }
            })
        }
    }.getOrNull()

    fun isPng(bytes: ByteArray): Boolean = bytes.size >= 8 && (0 until 4).all { bytes[it] == PNG[it] }

    fun extract(src: Source): ByteArray? = runCatching { extractOrNull(src) }.getOrNull()

    private class Section(val va: Long, val vsize: Long, val raw: Long, val rawSize: Long)

    private fun extractOrNull(src: Source): ByteArray? {
        val mz = src.read(0, 64) ?: return null
        if (mz[0] != 'M'.code.toByte() || mz[1] != 'Z'.code.toByte()) return null
        val pe = u32(mz, 0x3C)
        val head = src.read(pe, 24) ?: return null
        if (u32(head, 0) != 0x00004550L) return null
        val sections = u16(head, 6)
        val optSize = u16(head, 20)
        val opt = src.read(pe + 24, optSize) ?: return null
        val (countAt, dirsAt) = when (u16(opt, 0)) {
            0x10B -> 92 to 96
            0x20B -> 108 to 112
            else -> return null
        }
        if (opt.size < countAt + 4 || u32(opt, countAt) < 3 || opt.size < dirsAt + 24) return null
        val rsrcRva = u32(opt, dirsAt + 16)
        if (rsrcRva == 0L) return null
        val table = src.read(pe + 24 + optSize, sections * 40) ?: return null
        val list = (0 until sections).map { i ->
            val o = i * 40
            Section(u32(table, o + 12), u32(table, o + 8), u32(table, o + 20), u32(table, o + 16))
        }
        fun offsetOf(rva: Long): Long? = list.firstOrNull { rva >= it.va && rva < it.va + maxOf(it.vsize, it.rawSize) }
            ?.let { it.raw + (rva - it.va) }?.takeIf { it < src.size }
        val base = offsetOf(rsrcRva) ?: return null

        fun entries(dirOffset: Long): List<Pair<Long, Long>> {
            val dir = src.read(base + dirOffset, 16) ?: return emptyList()
            val count = u16(dir, 12) + u16(dir, 14)
            if (count > MAX_ENTRIES) return emptyList()
            val raw = src.read(base + dirOffset + 16, count * 8) ?: return emptyList()
            return (0 until count).map { u32(raw, it * 8) to u32(raw, it * 8 + 4) }
        }
        fun isDir(off: Long) = off and 0x80000000L != 0L
        fun sub(off: Long) = off and 0x7FFFFFFFL
        /** Data of the first language under [nameEntry]'s directory. */
        fun data(off: Long): ByteArray? {
            var at = off
            repeat(2) {
                if (!isDir(at)) return@repeat
                at = entries(sub(at)).firstOrNull()?.second ?: return null
            }
            if (isDir(at)) return null
            val entry = src.read(base + at, 16) ?: return null
            val size = u32(entry, 4)
            if (size <= 0 || size > MAX_ICON_BYTES) return null
            return src.read(offsetOf(u32(entry, 0)) ?: return null, size.toInt())
        }

        val root = entries(0)
        val group = root.firstOrNull { !isNamed(it.first) && it.first == RT_GROUP_ICON.toLong() && isDir(it.second) } ?: return null
        val icons = root.firstOrNull { !isNamed(it.first) && it.first == RT_ICON.toLong() && isDir(it.second) } ?: return null
        val firstGroup = entries(sub(group.second)).firstOrNull() ?: return null
        val dir = data(firstGroup.second) ?: return null
        if (dir.size < 6 || u16(dir, 2) != 1) return null
        val count = u16(dir, 4)
        if (dir.size < 6 + count * 14) return null
        val best = (0 until count).map { 6 + it * 14 }.maxWithOrNull(
            compareBy<Int>({ side(dir[it]) }, { u16(dir, it + 6) }),
        ) ?: return null
        val wanted = u16(dir, best + 12).toLong()
        val iconEntry = entries(sub(icons.second)).firstOrNull { !isNamed(it.first) && it.first == wanted } ?: return null
        val image = data(iconEntry.second) ?: return null
        if (isPng(image)) return image
        return ico(dir.copyOfRange(best, best + 12), image)
    }

    /** A one-image `.ico`: ICONDIR, one ICONDIRENTRY (the group entry with an offset), the DIB. */
    fun ico(groupEntry: ByteArray, dib: ByteArray): ByteArray {
        val out = ByteArray(6 + 16 + dib.size)
        out[2] = 1; out[4] = 1
        System.arraycopy(groupEntry, 0, out, 6, 8)
        putU32(out, 6 + 8, dib.size.toLong())
        putU32(out, 6 + 12, 22)
        System.arraycopy(dib, 0, out, 22, dib.size)
        return out
    }

    private fun isNamed(id: Long) = id and 0x80000000L != 0L
    private fun side(b: Byte): Int = (b.toInt() and 0xFF).let { if (it == 0) 256 else it }
    private fun u16(b: ByteArray, o: Int): Int = (b[o].toInt() and 0xFF) or ((b[o + 1].toInt() and 0xFF) shl 8)
    private fun u32(b: ByteArray, o: Int): Long = (u16(b, o).toLong()) or (u16(b, o + 2).toLong() shl 16)
    private fun putU32(b: ByteArray, o: Int, v: Long) {
        for (i in 0 until 4) b[o + i] = (v shr (8 * i)).toByte()
    }
}
