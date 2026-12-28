package com.langame.lunet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.nio.file.Files

class LocalCoverArtTest {
    private fun c(path: String, kb: Long = 200) = LocalCoverArt.Candidate(path, kb * 1024)

    @Test
    fun boxArtBeatsWideArtAndTopLevelBeatsSubFolders() {
        val files = listOf(c("header.jpg"), c("art/cover.png"), c("Cover.jpg"), c("readme.txt"), c("game.exe"))
        assertEquals("Cover.jpg", LocalCoverArt.pick(files)?.path)
        assertEquals("art/cover.png", LocalCoverArt.pick(files - c("Cover.jpg"))?.path)
        assertEquals("header.jpg", LocalCoverArt.pick(listOf(c("header.jpg"), c("splash.png")))?.path)
        assertEquals("folder.jpg", LocalCoverArt.pick(listOf(c("folder.jpg"), c("background.webp")))?.path)
    }

    @Test
    fun texturesIconsAndOddSizesAreNotCovers() {
        assertNull(LocalCoverArt.pick(listOf(c("texture_042.png"), c("ui/button_cover.png"), c("icon.png"), c("logo_cover.png"))))
        assertNull(LocalCoverArt.pick(listOf(c("cover.jpg", kb = 1), c("poster.png", kb = 20_000))))
        assertNull(LocalCoverArt.pick(listOf(c("cover.gif"), c("cover.tga"))))
        assertNull(LocalCoverArt.score("screenshot_cover.jpg"))
    }

    @Test
    fun candidatesCoverTopLevelAndOneLevelDown() {
        val dir = Files.createTempDirectory("covers").toFile()
        try {
            dir.resolve("cover.jpg").writeBytes(ByteArray(8))
            dir.resolve("art").mkdirs(); dir.resolve("art/poster.png").writeBytes(ByteArray(8))
            dir.resolve("art/deep").mkdirs(); dir.resolve("art/deep/boxart.png").writeBytes(ByteArray(8))
            dir.resolve(".hidden").mkdirs(); dir.resolve(".hidden/cover.png").writeBytes(ByteArray(8))
            val paths = LocalCoverArt.candidates(dir).map { it.path }
            assertEquals(listOf("cover.jpg", "art/poster.png"), paths)
        } finally { dir.deleteRecursively() }
    }

    @Test
    fun cacheKeysFollowFolderExeAndChanges() {
        val a = LocalCoverArt.key("/g/A", "a.exe", 1)
        assertEquals(a, LocalCoverArt.key("/g/A", "a.exe", 1))
        assertNotEquals(a, LocalCoverArt.key("/g/A", "a.exe", 2))
        assertNotEquals(a, LocalCoverArt.key("/g/A", "b.exe", 1))
        assertNotEquals(a, LocalCoverArt.key("/g/B", "a.exe", 1))
        assertTrue(a.matches(Regex("[0-9a-f]{24}")))
    }

    @Test
    fun pickedCoverChangesTheKeyButNoPickKeepsOldKeys() {
        val auto = LocalCoverArt.key("/g/A", "a.exe", 1)
        assertEquals(auto, LocalCoverArt.key("/g/A", "a.exe", 1, null))
        val picked = LocalCoverArt.key("/g/A", "a.exe", 1, "art/poster.png")
        assertNotEquals(auto, picked)
        assertNotEquals(picked, LocalCoverArt.key("/g/A", "a.exe", 1, "cover.jpg"))
        assertTrue(picked.matches(Regex("[0-9a-f]{24}")))
    }

    @Test
    fun iconsSitCentredWithoutHugeUpscaling() {
        val big = LocalCoverArt.iconRect(400, 600, 256, 256)
        assertEquals(180, big.right - big.left)
        assertEquals((400 - 180) / 2, big.left)
        val tiny = LocalCoverArt.iconRect(400, 600, 16, 16)
        assertEquals(64, tiny.right - tiny.left)
    }
}
