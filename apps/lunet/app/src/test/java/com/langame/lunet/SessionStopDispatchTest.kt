package com.langame.lunet

import org.junit.Assert.assertEquals
import org.junit.Test

class SessionStopDispatchTest {
    @Test
    fun finishActionPostsWhenCalledOffTheMainThread() {
        assertEquals(FinishAction.PostToMain, SessionStopDispatch.finishAction(isFinishing = false, onMainThread = false))
        assertEquals(FinishAction.FinishNow, SessionStopDispatch.finishAction(isFinishing = false, onMainThread = true))
        assertEquals(FinishAction.None, SessionStopDispatch.finishAction(isFinishing = true, onMainThread = false))
        assertEquals(FinishAction.None, SessionStopDispatch.finishAction(isFinishing = true, onMainThread = true))
    }

    @Test
    fun sessionStopLogsAreQueuedBeforeStopped() {
        assertEquals("guest text fixture status=queued reason=session-stop", SessionStopDispatch.QUEUED_LOG)
        assertEquals("guest text fixture status=stopped reason=session-stop", SessionStopDispatch.STOPPED_LOG)
    }
}