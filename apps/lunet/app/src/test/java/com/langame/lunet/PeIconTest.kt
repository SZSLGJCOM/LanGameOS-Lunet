package com.langame.lunet

import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.ByteArrayOutputStream
import java.io.File
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.nio.file.Files

class PeIconTest {
    private val png = byteArrayOf(0x89.toByte(), 'P'.code.toByte(), 'N'.code.toByte(), 'G'.code.toByte(), 13, 10, 26, 10) + ByteArray(40) { it.toByte() }
    private val dib = ByteArray(64) { (it * 3).toByte() }.also { it[0] = 40 }

    /** A minimal PE32+ with one `.rsrc` section: RT_ICON ids 1 (big) and 2 (small), one RT_GROUP_ICON. */
    private fun pe(bigIcon: ByteArray, groupFirstSmall: Boolean = true, pe32: Boolean = false): ByteArray {
        val smallIcon = ByteArray(16) { 7 }
        // Resource section layout (offsets from its start).
        val rsrc = ByteBuffer.allocate(4096).order(ByteOrder.LITTLE_ENDIAN)
        fun dir(at: Int, entries: List<Pair<Int, Int>>) {
            rsrc.putShort(at + 14, entries.size.toShort())
            entries.forEachIndexed { i, (id, off) -> rsrc.putInt(at + 16 + i * 8, id); rsrc.putInt(at + 20 + i * 8, off) }
        }
        val sub = 0x80000000.toInt()
        dir(0, listOf(3 to (0x40 or sub), 14 to (0x80 or sub)))
        dir(0x40, listOf(1 to (0x100 or sub), 2 to (0x140 or sub)))
        dir(0x80, listOf(1 to (0x180 or sub)))
        dir(0x100, listOf(0x409 to 0x200))
        dir(0x140, listOf(0x409 to 0x210))
        dir(0x180, listOf(0x409 to 0x220))
        val rva = 0x1000
        val group = ByteArrayOutputStream().apply {
            val b = ByteBuffer.allocate(6 + 28).order(ByteOrder.LITTLE_ENDIAN)
            b.putShort(0); b.putShort(1); b.putShort(2)
            fun entry(w: Int, bits: Int, size: Int, id: Int) {
                b.put(w.toByte()); b.put(w.toByte()); b.put(0); b.put(0); b.putShort(1); b.putShort(bits.toShort()); b.putInt(size); b.putShort(id.toShort())
            }
            if (groupFirstSmall) { entry(16, 32, smallIcon.size, 2); entry(0, 32, bigIcon.size, 1) }
            else { entry(0, 32, bigIcon.size, 1); entry(16, 32, smallIcon.size, 2) }
            write(b.array())
        }.toByteArray()
        fun data(at: Int, payloadAt: Int, payload: ByteArray) {
            rsrc.putInt(at, rva + payloadAt); rsrc.putInt(at + 4, payload.size)
            payload.forEachIndexed { i, v -> rsrc.put(payloadAt + i, v) }
        }
        data(0x200, 0x400, bigIcon)
        data(0x210, 0x300, smallIcon)
        data(0x220, 0x340, group)
        val rsrcBytes = rsrc.array()

        val optSize = if (pe32) 224 else 240
        val headers = ByteBuffer.allocate(0x200).order(ByteOrder.LITTLE_ENDIAN)
        headers.put(0, 'M'.code.toByte()); headers.put(1, 'Z'.code.toByte()); headers.putInt(0x3C, 0x40)
        headers.putInt(0x40, 0x00004550)
        headers.putShort(0x44, (if (pe32) 0x14c else 0x8664).toShort())
        headers.putShort(0x46, 1)
        headers.putShort(0x54, optSize.toShort())
        val opt = 0x58
        headers.putShort(opt, (if (pe32) 0x10B else 0x20B).toShort())
        val (countAt, dirsAt) = if (pe32) 92 to 96 else 108 to 112
        headers.putInt(opt + countAt, 16)
        headers.putInt(opt + dirsAt + 16, rva); headers.putInt(opt + dirsAt + 20, rsrcBytes.size)
        val sec = opt + optSize
        ".rsrc".forEachIndexed { i, c -> headers.put(sec + i, c.code.toByte()) }
        headers.putInt(sec + 8, rsrcBytes.size); headers.putInt(sec + 12, rva)
        headers.putInt(sec + 16, rsrcBytes.size); headers.putInt(sec + 20, 0x200)
        return headers.array() + rsrcBytes
    }

    @Test
    fun theLargestImageOfTheFirstGroupIsReturnedAsStoredPng() {
        val icon = PeIcon.extract(PeIcon.BytesSource(pe(png)))
        assertArrayEquals(png, icon)
        assertArrayEquals(png, PeIcon.extract(PeIcon.BytesSource(pe(png, groupFirstSmall = false))))
        assertArrayEquals(png, PeIcon.extract(PeIcon.BytesSource(pe(png, pe32 = true))))
    }

    @Test
    fun aDibIsWrappedAsAOneImageIco() {
        val ico = PeIcon.extract(PeIcon.BytesSource(pe(dib)))!!
        val b = ByteBuffer.wrap(ico).order(ByteOrder.LITTLE_ENDIAN)
        assertEquals(0, b.getShort(0).toInt()); assertEquals(1, b.getShort(2).toInt()); assertEquals(1, b.getShort(4).toInt())
        assertEquals(0, ico[6].toInt()) // width 0 = 256
        assertEquals(32, b.getShort(12).toInt())
        assertEquals(dib.size, b.getInt(14)); assertEquals(22, b.getInt(18))
        assertArrayEquals(dib, ico.copyOfRange(22, ico.size))
    }

    @Test
    fun readsFromAFile() {
        val f = Files.createTempFile("peicon", ".exe").toFile()
        try {
            f.writeBytes(pe(png))
            assertArrayEquals(png, PeIcon.read(f))
        } finally { f.delete() }
        assertNull(PeIcon.read(File("/definitely/not/here.exe")))
    }

    @Test
    fun malformedFilesAreNullNotErrors() {
        assertNull(PeIcon.extract(PeIcon.BytesSource(ByteArray(0))))
        assertNull(PeIcon.extract(PeIcon.BytesSource("MZ".toByteArray() + ByteArray(100))))
        val good = pe(png)
        // Truncated anywhere: never an exception.
        for (cut in listOf(10, 0x60, 0x150, 0x210, 0x300, 0x500, good.size - 1)) {
            PeIcon.extract(PeIcon.BytesSource(good.copyOf(cut)))
        }
        // Random corruption of the resource tree.
        val rnd = java.util.Random(7)
        repeat(200) {
            val bad = good.copyOf()
            repeat(8) { bad[0x200 + rnd.nextInt(0x400)] = rnd.nextInt(256).toByte() }
            PeIcon.extract(PeIcon.BytesSource(bad))
        }
        // An absurd icon size is refused.
        val huge = good.copyOf()
        ByteBuffer.wrap(huge).order(ByteOrder.LITTLE_ENDIAN).putInt(0x200 + 0x200 + 4, PeIcon.MAX_ICON_BYTES + 1)
        assertNull(PeIcon.extract(PeIcon.BytesSource(huge)))
        assertTrue(PeIcon.isPng(png))
    }
}
