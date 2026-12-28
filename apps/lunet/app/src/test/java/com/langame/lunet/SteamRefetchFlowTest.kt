package com.langame.lunet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** Two confirmations over steamRefetchPlan / steamRefetch, package scope only. */
class SteamRefetchFlowTest {
    private val mib = 1024L * 1024

    @Test
    fun onlyThePackageScopeIsOffered() {
        assertEquals("package", SteamRefetchFlow.SCOPE)
        assertEquals(655 * mib, SteamRefetchFlow.REDOWNLOAD_BYTES)
    }

    @Test
    fun twoConfirmationsBeforeAnythingIsDeleted() {
        assertEquals(RefetchStep.SessionActive, SteamRefetchFlow.start(sessionLive = true))
        assertEquals(RefetchStep.Reading, SteamRefetchFlow.start(sessionLive = false))
        val plan = SteamRefetchFlow.afterPlan(null, 702 * mib, removeCount = 3)
        assertEquals(RefetchStep.Plan(702 * mib), plan)
        val first = SteamRefetchFlow.view(plan)
        assertTrue(first.body, first.body.startsWith("将释放约 702 MB，游戏和存档保留。"))
        assertTrue(first.body, first.body.contains("约 655 MB"))
        assertEquals(listOf(RefetchChoice.Continue, RefetchChoice.Cancel), first.choices)
        val final = SteamRefetchFlow.next(plan, RefetchChoice.Continue)
        assertEquals(RefetchStep.Final(702 * mib), final)
        val second = SteamRefetchFlow.view(final!!)
        assertTrue(second.body, second.body.contains("702 MB") && second.body.contains("655 MB") && second.body.contains("存档都保留"))
        assertEquals(listOf(RefetchChoice.Confirm, RefetchChoice.Cancel), second.choices)
        assertEquals(RefetchStep.Working, SteamRefetchFlow.next(final, RefetchChoice.Confirm))
        // Cancel at either step closes; Continue / Confirm on the wrong step never deletes.
        assertNull(SteamRefetchFlow.next(plan, RefetchChoice.Cancel))
        assertNull(SteamRefetchFlow.next(final, RefetchChoice.Cancel))
        assertNull(SteamRefetchFlow.next(plan, RefetchChoice.Confirm))
        assertNull(SteamRefetchFlow.next(final, RefetchChoice.Continue))
    }

    @Test
    fun emptyPlanAndResults() {
        assertEquals(RefetchStep.Nothing, SteamRefetchFlow.afterPlan(null, 0L, removeCount = 0))
        assertEquals(RefetchStep.Done(700 * mib), SteamRefetchFlow.afterRefetch(null, 700 * mib, planned = 702 * mib))
        assertEquals(RefetchStep.Done(702 * mib), SteamRefetchFlow.afterRefetch(null, null, planned = 702 * mib))
        assertTrue(SteamRefetchFlow.view(RefetchStep.Done(700 * mib)).body.startsWith("已释放约 700 MB。"))
    }

    @Test
    fun errorsAreFriendly() {
        val session = SettingsResetFlow.errorOf(BridgeError.typed(IllegalStateException("session_active Linux 会话正在运行，请先结束会话")))
        assertEquals(RefetchStep.SessionActive, SteamRefetchFlow.afterPlan(session, null, 0))
        // The wording alone (untyped) is no longer taken for a running session.
        assertEquals(RefetchStep.Failed("Linux 会话正在运行，请先结束会话"), SteamRefetchFlow.afterPlan("Linux 会话正在运行，请先结束会话", null, 0))
        assertEquals(RefetchStep.SessionActive, SteamRefetchFlow.afterRefetch(SettingsResetFlow.SESSION_ACTIVE, null, 0))
        assertEquals(RefetchStep.Unavailable, SteamRefetchFlow.afterPlan("未知操作：steamRefetchPlan", null, 0))
        assertEquals(RefetchStep.NoSteam, SteamRefetchFlow.afterRefetch(HomeUiText.refetchNoSteamBody, null, 0))
        assertEquals(RefetchStep.Busy, SteamRefetchFlow.afterRefetch(StoragePolicy.INSTALLING, null, 0))
        assertEquals(RefetchStep.Failed("磁盘出错"), SteamRefetchFlow.afterRefetch("磁盘出错", null, 0))
        val view = SteamRefetchFlow.view(RefetchStep.SessionActive)
        assertTrue(view.body.contains(SessionMenuText.end))
        assertTrue(!view.body.contains(BridgeError.SESSION_ACTIVE) && !view.title.contains(BridgeError.SESSION_ACTIVE))
    }
}
