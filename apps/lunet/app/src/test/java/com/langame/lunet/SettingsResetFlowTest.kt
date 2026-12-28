package com.langame.lunet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import java.io.File

class SettingsResetFlowTest {
    @get:Rule val files = TemporaryFolder()
    private val record get() = File(files.root, "settings-backup/prefs.txt")
    private val snapshot = SettingsBackupCodec.encode(mapOf("playback" to mapOf("fps" to 60)))
    private val latest = SettingsBackupCodec.encode(mapOf("playback" to mapOf("fps" to 90)))
    private val noStore = SettingsBackupState(backup = false)
    private val legacyStore = SettingsBackupState(backup = true)

    /** What the bridge throws for a refused op (wire `session_active <原文>`), typed by [BridgeError]. */
    private val refused = BridgeError.typed(IllegalStateException("session_active Linux 会话正在运行，请先结束会话"))
    private val done = SideOutcome.Done

    @Test
    fun aRunningSessionIsToldBeforeAnyConfirmation() {
        assertEquals(ResetStep.SessionActive, SettingsResetFlow.start(sessionLive = true))
        assertEquals(ResetStep.Confirm, SettingsResetFlow.start(sessionLive = false))
        assertEquals(listOf(ResetChoice.Confirm, ResetChoice.Cancel), SettingsResetFlow.view(ResetStep.Confirm).choices)
    }

    @Test
    fun resetExplainsWhatChangesAndWhatCanBeUndone() {
        val body = SettingsResetFlow.view(ResetStep.Confirm).body
        assertTrue(body.contains("应用设置"))
        assertTrue(body.contains("按游戏设置"))
        assertTrue(body.contains("撤销"))
        assertTrue(body.contains("存档"))
    }

    @Test
    fun sessionActiveFromTheStoreIsAFriendlyEndTheGameFirst() {
        val e = SettingsResetFlow.errorOf(refused)
        assertEquals(SettingsResetFlow.SESSION_ACTIVE, e)
        val backup = SettingsBackup(record)
        backup.reset({ snapshot }, {}, {})
        val result = backup.reset({ "" }, { throw refused }, { error("app settings must be unchanged") })
        assertEquals(ResetStep.SessionActive, result)
        assertEquals(snapshot, record.readText())
        assertEquals(ResetStep.SessionActive, SettingsResetFlow.afterRestore(e, null, null, false))
        val view = SettingsResetFlow.view(ResetStep.SessionActive)
        assertTrue(view.body.contains(SessionMenuText.end))
        for (text in listOf(view.title, view.body)) {
            assertFalse(text.contains("SessionActive"))
            assertFalse(text.contains(BridgeError.SESSION_ACTIVE))
        }
        assertEquals(listOf(ResetChoice.Back), view.choices)
    }

    @Test
    fun aRunningSessionIsKnownByItsTypeNotItsWording() {
        // The same words without the type are an ordinary failure: no text matching any more.
        val words = IllegalStateException("Linux 会话正在运行，请先结束会话")
        assertEquals("Linux 会话正在运行，请先结束会话", SettingsResetFlow.errorOf(words))
        assertFalse(SettingsResetFlow.sessionActive(SettingsResetFlow.errorOf(words)))
        assertFalse(SettingsResetFlow.sessionActive(SettingsResetFlow.errorOf(IllegalStateException(StoragePolicy.SESSION_LIVE))))
        assertTrue(SettingsResetFlow.sessionActive(SettingsResetFlow.errorOf(SessionActiveException(StoragePolicy.SESSION_LIVE))))
        assertEquals("磁盘出错", SettingsResetFlow.errorOf(IllegalStateException("磁盘出错")))
        assertEquals("IllegalStateException", SettingsResetFlow.errorOf(IllegalStateException()))
        assertFalse(SettingsResetFlow.sessionActive(null))
        // Every "end the game first" line is ours: no wire code, and it says how to end the session.
        for (body in listOf(HomeUiText.resetSessionActiveBody, HomeUiText.refetchSessionActiveBody, HomeUiText.opSessionActiveBody)) {
            assertFalse(body.contains(BridgeError.SESSION_ACTIVE))
            assertTrue(body.contains(SessionMenuText.end))
        }
    }

    @Test
    fun backupFailureChangesNothing() {
        val step = SettingsBackup(record).reset(
            snapshot = { error("无法保存撤销记录") },
            resetStore = { error("store must be unchanged") },
            resetApp = { error("app must be unchanged") },
        )
        assertEquals(ResetStep.Failed(HomeUiText.resetBackupFailed + "无法保存撤销记录"), step)
        assertTrue(SettingsResetFlow.view(step).body.startsWith("没有重置任何设置"))
        assertFalse(record.exists())
    }

    @Test
    fun bothSidesResetAndUndoWhenEitherKeptABackup() {
        val backup = SettingsBackup(record)
        assertFalse(backup.prepare(noStore).backup)
        val calls = mutableListOf<String>()
        val step = backup.reset({ calls.add("backup"); snapshot }, { calls.add("store") }, { calls.add("app") })
        assertEquals(listOf("backup", "store", "app"), calls)
        assertEquals(ResetStep.Done(done, done, true), step)
        val view = SettingsResetFlow.view(step)
        assertEquals(HomeUiText.resetDoneTitle, view.title)
        assertTrue(view.body.startsWith("应用设置"))
        assertEquals(listOf(ResetChoice.Undo, ResetChoice.Done), view.choices)
        assertTrue(SettingsBackup(record).prepare(noStore).backup)
        val restored = backup.restore(legacyStore, { true }) { assertEquals(60, it["playback"]?.get("fps")) }
        assertEquals(ResetStep.Restored(done, done), restored)
        assertTrue(SettingsBackup(record).prepare(legacyStore).backup)
        assertFalse(SettingsBackup(record).prepare(noStore).backup)
        assertEquals(ResetStep.NothingToRestore, backup.restore(noStore, { false }) { error("already restored") })
    }

    @Test
    fun failedStoreResetPreservesThePreviousUndoAndDoesNotClearTheApp() {
        val backup = SettingsBackup(record)
        backup.reset({ snapshot }, {}, {})
        var cleared = false
        val step = backup.reset({ "" }, { error("磁盘已满") }, { cleared = true })
        assertFalse(cleared)
        assertEquals(snapshot, record.readText())
        assertEquals(HomeUiText.resetFailedTitle, SettingsResetFlow.view(step).title)
        assertTrue(SettingsResetFlow.view(step).body.contains("磁盘已满"))
        val unavailable = backup.reset({ "" }, { error("未知操作：resetSettings") }, { cleared = true })
        assertTrue(SettingsResetFlow.view(unavailable).body.contains(HomeUiText.resetSideUnavailable))
        assertFalse(cleared)
    }

    @Test
    fun failedAppResetAndFailedUndoBothKeepTheLatestSnapshot() {
        val backup = SettingsBackup(record)
        backup.reset({ "" }, {}, {})
        val appFailed = backup.reset({ snapshot }, {}, { error("设置没能写入") })
        assertEquals(ResetStep.Done(SideOutcome.Failed("设置没能写入"), done, true), appFailed)
        val view = SettingsResetFlow.view(appFailed)
        assertEquals(HomeUiText.resetPartialTitle, view.title)
        assertTrue(view.body.startsWith("应用设置：没有重置（设置没能写入）"))
        assertEquals(listOf(ResetChoice.Undo, ResetChoice.Done), view.choices)
        val failed = backup.restore(legacyStore, { true }) { error("write failed") }
        assertEquals(ResetStep.Restored(SideOutcome.Failed("write failed"), done), failed)
        assertEquals(snapshot, record.readText())
        val reopened = SettingsBackup(record)
        assertTrue(reopened.prepare(noStore).backup)
        val retry = reopened.restore(noStore, { false }) { assertEquals(60, it["playback"]?.get("fps")) }
        assertEquals(ResetStep.Restored(done, SideOutcome.None), retry)
        assertFalse(reopened.prepare(noStore).backup)
    }

    @Test
    fun corruptRecordNeverReachesThePreferenceWriter() {
        val backup = SettingsBackup(record)
        val broken = snapshot + "truncated"
        backup.reset({ broken }, {}, {})
        var wrote = false
        val result = backup.restore(noStore, { false }) { wrote = true }
        assertEquals(ResetStep.Restored(SideOutcome.Failed("撤销记录损坏，应用设置未更改。"), SideOutcome.None), result)
        assertFalse(wrote)
        assertEquals(broken, record.readText())
    }

    @Test
    fun aLostReplyAfterNativeCommitPairsTheNewSnapshotBeforeUndo() {
        val backup = SettingsBackup(record)
        backup.reset({ snapshot }, {}, {})
        var committed = ""
        val lost = backup.reset({ latest }, { committed = it; error("reply lost") }, { error("must not clear") })
        assertTrue(lost is ResetStep.Failed)
        assertEquals(snapshot, record.readText())
        val state = SettingsBackupState(true, committed)
        val reopened = SettingsBackup(record)
        var restored: Any? = null
        val result = reopened.restore(state, { assertEquals(latest, record.readText()); true }) {
            restored = it["playback"]?.get("fps")
        }
        assertEquals(90, restored)
        assertEquals(ResetStep.Restored(done, done), result)
        assertFalse(record.exists())
    }

    @Test
    fun rejectedResetKeepsTheEarlierManualUndoAndRetriesOnlyTheFailedStore() {
        val backup = SettingsBackup(record)
        var previous = ""
        backup.reset({ snapshot }, { previous = it }, {})
        backup.reset({ latest }, { error("store refused") }, { error("must not clear") })
        val state = SettingsBackupState(true, previous)
        assertEquals(latest, File(record.parent, "prefs.txt.pending").readText())
        var restored: Any? = null
        val partial = SettingsBackup(record).restore(state, { error("磁盘已满") }) {
            restored = it["playback"]?.get("fps")
        }
        assertEquals(60, restored)
        assertEquals(ResetStep.Restored(done, SideOutcome.Failed("磁盘已满")), partial)
        val retry = SettingsBackup(record).restore(state, { true }) { error("preferences already restored") }
        assertEquals(ResetStep.Restored(SideOutcome.None, done), retry)
    }

    @Test
    fun identicalPendingSnapshotCannotReplayAfterAppUndo() {
        val backup = SettingsBackup(record)
        var previous = ""
        backup.reset({ snapshot }, { previous = it }, {})
        backup.reset({ snapshot }, { error("store refused") }, { error("must not clear") })
        val state = SettingsBackupState(true, previous)
        var writes = 0
        backup.restore(state, { error("busy") }) { writes++ }
        val retry = SettingsBackup(record).restore(state, { true }) { writes++ }
        assertEquals(1, writes)
        assertEquals(ResetStep.Restored(SideOutcome.None, done), retry)
    }

    @Test
    fun interruptedNativeResetRollsBackWithoutConsumingThePreviousUndo() {
        val backup = SettingsBackup(record)
        var previous = ""
        backup.reset({ snapshot }, { previous = it }, {})
        backup.reset({ latest }, { error("interrupted") }, { error("must not clear") })
        val interrupted = SettingsBackupState(true, interrupted = true)
        assertTrue(backup.prepare(interrupted).interrupted)
        assertEquals(listOf(ResetChoice.Recover, ResetChoice.Back), SettingsResetFlow.view(ResetStep.Interrupted).choices)
        val recovery = backup.restore(interrupted, { true }) { error("unexpected preference write") }
        assertEquals(ResetStep.Recovered, recovery)
        assertEquals(snapshot, record.readText())
        val manual = SettingsBackup(record).restore(SettingsBackupState(true, previous), { true }) {
            assertEquals(60, it["playback"]?.get("fps"))
        }
        assertEquals(ResetStep.Restored(done, done), manual)
    }

    @Test
    fun unmatchedOrAmbiguousLegacyFilesBlockUndoBeforeEitherSideChanges() {
        val backup = SettingsBackup(record)
        backup.reset({ snapshot }, {}, {})
        val temporary = File(record.parent, "prefs.txt.tmp")
        temporary.writeText(latest)
        for (state in listOf(legacyStore, SettingsBackupState(true, "0".repeat(64)))) {
            assertThrows(IllegalStateException::class.java) {
                backup.restore(state, { error("unexpected store restore") }) { error("unexpected preference write") }
            }
            assertEquals(snapshot, record.readText())
            assertEquals(latest, temporary.readText())
        }
    }

    @Test
    fun undoReportsFailureWithoutLosingTheOtherSidesOutcome() {
        val partial = SettingsResetFlow.afterRestore(null, true, "保存失败", false)
        assertEquals(ResetStep.Restored(SideOutcome.Failed("保存失败"), done), partial)
        assertEquals(HomeUiText.restorePartialTitle, SettingsResetFlow.view(partial).title)
        assertTrue(ResetChoice.Undo in SettingsResetFlow.view(partial).choices)
        assertEquals(ResetStep.Restored(SideOutcome.None, done), SettingsResetFlow.afterRestore(null, true, null, false))
    }

    @Test
    fun undoRestoresBothAndReportsEach() {
        assertEquals(ResetStep.Restored(done, done), SettingsResetFlow.afterRestore(null, true, null, true))
        assertEquals(HomeUiText.resetRestoredBody, SettingsResetFlow.view(ResetStep.Restored(done, done)).body)
        val appOnly = SettingsResetFlow.afterRestore(null, false, null, true)
        assertEquals(ResetStep.Restored(done, SideOutcome.None), appOnly)
        assertEquals("应用设置：已恢复成重置前的样子\n按游戏设置和按键布局：没有可以撤销的记录", SettingsResetFlow.view(appOnly).body)
        val storeFailed = SettingsResetFlow.afterRestore("磁盘已满", null, null, true)
        assertEquals(ResetStep.Restored(done, SideOutcome.Failed("磁盘已满")), storeFailed)
        val view = SettingsResetFlow.view(storeFailed)
        assertEquals(HomeUiText.restorePartialTitle, view.title)
        assertTrue(ResetChoice.Undo in view.choices)
        assertTrue(view.body.contains("磁盘已满"))
        val retry = SettingsResetFlow.afterRestore(null, true, null, false)
        assertEquals(HomeUiText.resetRestoredTitle, SettingsResetFlow.view(retry).title)
        assertFalse(ResetChoice.Undo in SettingsResetFlow.view(retry).choices)
        assertEquals(ResetStep.NothingToRestore, SettingsResetFlow.afterRestore(null, false, null, false))
        assertEquals(ResetStep.NothingToRestore, SettingsResetFlow.afterRestore("未知操作：restoreSettings", null, null, false))
    }

    @Test
    fun everyStepHasAWayOut() {
        for (step in listOf(ResetStep.Confirm, ResetStep.SessionActive, ResetStep.Done(done, done, true),
            ResetStep.Done(done, SideOutcome.Failed("x"), false), ResetStep.Restored(done, done), ResetStep.Restored(done, SideOutcome.None),
            ResetStep.Interrupted, ResetStep.Recovered, ResetStep.NothingToRestore, ResetStep.Busy, ResetStep.Failed("x"))) {
            assertTrue("$step", SettingsResetFlow.view(step).choices.isNotEmpty())
        }
    }
}
