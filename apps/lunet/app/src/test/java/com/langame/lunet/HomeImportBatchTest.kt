package com.langame.lunet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class HomeImportBatchTest {
    @Test
    fun confirmListsEveryGameWithImportFirst() {
        val c = HomeImportBatch.confirm(listOf("A Short Hike", "Celeste", "Hades"))
        assertEquals("导入 3 个游戏？", c.title)
        assertEquals(HomeUiText.importBatchConfirm, c.confirm)
        assertEquals(HomeUiText.importBatchCancel, c.cancel)
        assertEquals(listOf("A Short Hike", "Celeste", "Hades"), c.games)
        assertTrue(c.body.contains("取消"))
    }

    @Test
    fun progressCountsFromOneAndAddsPercentOnlyWithATotal() {
        assertEquals("正在导入 第 1/5 个", HomeImportBatch.progress(0, 5, 0, 0))
        val progress = HomeImportBatch.progress(1, 5, 42, 100)
        assertEquals("正在导入 第 2/5 个 · 42%", progress)
        assertEquals(ImportButtonState(progress, false, null),
            HomeImport.importButton(TitleSource.Local, TitleSource.Local, progress, cancelling = false))
        assertEquals("正在导入 第 5/5 个 · 100%", HomeImportBatch.progress(4, 5, 150, 100))
        // Out-of-range input never shows 「第 0/…」 or 「第 6/5」.
        assertEquals("正在导入 第 1/1 个", HomeImportBatch.progress(-1, 0, 0, 0))
        assertEquals("正在导入 第 5/5 个", HomeImportBatch.progress(9, 5, 0, -1))
    }

    @Test
    fun tooManyNamesBothCounts() {
        val m = HomeImportBatch.tooMany(40)
        assertEquals(HomeUiText.importFailedTitle, m.title)
        assertEquals(listOf("找到 40 个游戏，一次最多导入 ${LocalBatchImport.MAX_GAMES} 个。请分批选择。"), m.lines)
        assertEquals(ImportRecovery.ChooseFolder, m.recovery)
    }

    @Test
    fun fellBackNoteOnlyWhenTheChosenCardIsMissing() {
        assertEquals(HomeUiText.importTargetFellBack, HomeImportBatch.fellBackNote(true, "1234-ABCD", listOf(StorageVolumes.PRIMARY)))
        assertEquals(null, HomeImportBatch.fellBackNote(true, "1234-ABCD", listOf(StorageVolumes.PRIMARY, "1234-ABCD")))
        // Switch off, nothing chosen, or the phone's storage chosen: imports go where they always did.
        assertEquals(null, HomeImportBatch.fellBackNote(false, "1234-ABCD", listOf(StorageVolumes.PRIMARY)))
        assertEquals(null, HomeImportBatch.fellBackNote(true, null, listOf(StorageVolumes.PRIMARY)))
        assertEquals(null, HomeImportBatch.fellBackNote(true, StorageVolumes.PRIMARY, emptyList()))
        // Same rule as the storage page's StorageVolumes.fellBack.
        assertEquals(StorageVolumes.fellBack("1234-ABCD", emptyList()), HomeImportBatch.fellBackNote(true, "1234-ABCD", emptyList()) != null)
    }
}
