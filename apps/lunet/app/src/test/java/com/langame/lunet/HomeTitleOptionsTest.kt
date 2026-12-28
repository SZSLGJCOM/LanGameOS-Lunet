package com.langame.lunet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class HomeTitleOptionsTest {
    @Test
    fun switchingOffShortcutsKeepsRenameAndCover() {
        assertEquals(listOf(HomeTitleOptions.Entry.Rename, HomeTitleOptions.Entry.Cover),
            HomeTitleOptions.entries(shortcutsOn = false))
        assertEquals(listOf(HomeTitleOptions.Entry.Rename, HomeTitleOptions.Entry.Cover, HomeTitleOptions.Entry.AddToHomeScreen),
            HomeTitleOptions.entries(shortcutsOn = true))
    }

    @Test
    fun coverLabelsShowOnlyTheFileName() {
        assertEquals(listOf("cover.jpg", "box.png", "hero.webp"),
            HomeTitleOptions.coverLabels(listOf("cover.jpg", "art/box.png", "Data/img/hero.webp")))
        assertEquals(emptyList<String>(), HomeTitleOptions.coverLabels(emptyList()))
    }

    @Test
    fun repeatedFileNamesGetTheirParentFolderInBrackets() {
        // Order follows the input; the top-level one is marked 「最外层」.
        assertEquals(listOf("cover.jpg（最外层）", "cover.jpg（art）", "cover.jpg（Media）", "logo.png"),
            HomeTitleOptions.coverLabels(listOf("cover.jpg", "art/cover.jpg", "Media/cover.jpg", "logo.png")))
        // Names that differ only in case count as the same name.
        assertEquals(listOf("Cover.JPG（a）", "cover.jpg（b）"),
            HomeTitleOptions.coverLabels(listOf("a/Cover.JPG", "b/cover.jpg")))
        assertEquals(listOf("Cover.png（最外层）", "cover.PNG（x）"), HomeTitleOptions.coverLabels(listOf("Cover.png", "x/cover.PNG")))
        assertEquals("最外层", HomeUiText.titleCoverTopFolder)
    }

    @Test
    fun labelsThatStillCollideFallBackToTheRelativePath() {
        assertEquals(listOf("x/a/cover.jpg", "y/a/cover.jpg", "cover.jpg（b）"),
            HomeTitleOptions.coverLabels(listOf("x/a/cover.jpg", "y/a/cover.jpg", "b/cover.jpg")))
    }

    @Test
    fun shortcutHintNamesTheActualMenuAndAction() {
        assertEquals("添加游戏到桌面（实验）", HomeUiText.shortcutLabSwitch)
        assertTrue(HomeUiText.shortcutLabOn.contains(HomeUiText.manageTitle) && HomeUiText.shortcutLabOn.contains(HomeUiText.addToHomeScreen))
        assertTrue(HomeUiText.shortcutLabOff.startsWith("已关闭"))
    }
}
