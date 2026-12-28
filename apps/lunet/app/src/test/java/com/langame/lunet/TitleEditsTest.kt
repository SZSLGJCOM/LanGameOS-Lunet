package com.langame.lunet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File
import java.nio.file.Files

class TitleEditsTest {
    private fun row(id: String, title: String, source: TitleSource = TitleSource.Local) =
        TitleRow(source, File("/lib"), id, title, installDir = "/lib/$id")

    @Test
    fun namesAreTrimmedFoldedStrippedAndBounded() {
        assertEquals("Hollow Knight", TitleEditRules.cleanName("  Hollow \t\n Knight  "))
        assertEquals("空洞骑士", TitleEditRules.cleanName("空洞\u0000\u200B骑士\u0007"))
        assertNull(TitleEditRules.cleanName("   \n\t "))
        assertNull(TitleEditRules.cleanName(""))
        assertNull(TitleEditRules.cleanName(null))
        val long = TitleEditRules.cleanName("😀".repeat(100))!!
        assertEquals(TitleEditRules.MAX_NAME, long.codePointCount(0, long.length))
        val spaced = TitleEditRules.cleanName("a".repeat(63) + " b")!!
        assertEquals("a".repeat(63), spaced)
    }

    @Test
    fun coverPathsStayInsideTheFolderAndAreImages() {
        listOf("cover.jpg", "art/Poster.PNG", "a b/boxart.webp").forEach { assertTrue(it, TitleEditRules.validCoverPath(it)) }
        listOf(
            null, "", "/etc/cover.jpg", "../cover.jpg", "art/../../x.png", "./cover.jpg", "a//b.png",
            "C:/cover.jpg", "art\\cover.jpg", "a/b/c.png", ".hidden/cover.png", "cover.gif", "cover", "co\u0000ver.jpg",
        ).forEach { assertFalse(it.toString(), TitleEditRules.validCoverPath(it)) }
    }

    @Test
    fun coverFileResolvesOnlyRealImagesUnderTheInstallFolder() {
        val root = Files.createTempDirectory("edits").toFile()
        try {
            val game = root.resolve("game").apply { mkdirs() }
            game.resolve("cover.jpg").writeBytes(ByteArray(8 * 1024))
            game.resolve("tiny.png").writeBytes(ByteArray(16))
            game.resolve("art").mkdirs(); game.resolve("art/poster.png").writeBytes(ByteArray(8 * 1024))
            root.resolve("outside.png").writeBytes(ByteArray(8 * 1024))
            assertEquals(game.resolve("cover.jpg").canonicalFile, TitleEditRules.coverFile(game, "cover.jpg"))
            assertEquals(game.resolve("art/poster.png").canonicalFile, TitleEditRules.coverFile(game, "art/poster.png"))
            assertNull(TitleEditRules.coverFile(game, "tiny.png"))
            assertNull(TitleEditRules.coverFile(game, "../outside.png"))
            assertNull(TitleEditRules.coverFile(game, "missing.jpg"))
            assertNull(TitleEditRules.coverFile(game, "art"))
        } finally { root.deleteRecursively() }
    }

    @Test
    fun choicesListUsableImagesCoverLikeNamesFirst() {
        fun c(path: String, kb: Long = 100) = LocalCoverArt.Candidate(path, kb * 1024)
        val list = TitleEditRules.choices(listOf(
            c("zz.png"), c("cover.jpg"), c("readme.txt"), c("art/poster.png"), c("tiny.png", 1), c("aa.webp"), c("game.exe"),
        )).map { it.path }
        assertEquals(listOf("cover.jpg", "art/poster.png", "aa.webp", "zz.png"), list)
        assertEquals(TitleEditRules.MAX_CHOICES, TitleEditRules.choices((1..200).map { c("img$it.png") }).size)
    }

    @Test
    fun editsRenameBySourceAndIdOnly() {
        val a = row("a", "Game A")
        val epicA = row("a", "Epic A", TitleSource.Epic)
        val scan = TitleScan(listOf(a, row("b", "Game B"), epicA), listOf("bad"))
        val edits = mapOf(TitleEditRules.key(a) to TitleEdit(name = "我的 A"), "epic:zz" to TitleEdit(name = "gone"))
        val out = TitleEditRules.apply(scan, edits)
        assertEquals(listOf("我的 A", "Game B", "Epic A"), out.rows.map { it.title })
        assertEquals(scan.rows.map { it.directTitle() }, out.rows.map { it.directTitle() })
        assertEquals(listOf("bad"), out.invalid)
        assertSame(scan, TitleEditRules.apply(scan, emptyMap()))
        assertSame(a, TitleEditRules.apply(a, TitleEdit(cover = "cover.jpg")))
        assertEquals("local:a", TitleEditRules.key(a))
        assertEquals("epic:a", TitleEditRules.key(epicA))
    }

    @Test
    fun storedValuesDecodeAndInvalidOnesAreIgnored() {
        val edits = TitleEditRules.decode(mapOf(
            TitleEditRules.nameKey("local:a") to "  新名字 ",
            TitleEditRules.coverKey("local:a") to "art/poster.png",
            TitleEditRules.coverKey("local:b") to "../../etc/x.png",
            TitleEditRules.nameKey("local:c") to "   ",
            TitleEditRules.nameKey("") to "x",
            "other" to "x",
            TitleEditRules.nameKey("epic:d") to 5,
        ))
        assertEquals(mapOf("local:a" to TitleEdit("新名字", "art/poster.png")), edits)
        assertTrue(TitleEdit().isEmpty)
    }
}
