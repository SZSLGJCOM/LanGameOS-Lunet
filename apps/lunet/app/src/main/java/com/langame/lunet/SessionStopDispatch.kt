package com.langame.lunet

internal enum class FinishAction {
    None,
    FinishNow,
    PostToMain,
}

/** Testable dispatch for engineering session-stop / finishLive. */
internal object SessionStopDispatch {
    const val QUEUED_LOG = "guest text fixture status=queued reason=session-stop"
    const val STOPPED_LOG = "guest text fixture status=stopped reason=session-stop"

    fun finishAction(isFinishing: Boolean, onMainThread: Boolean): FinishAction = when {
        isFinishing -> FinishAction.None
        onMainThread -> FinishAction.FinishNow
        else -> FinishAction.PostToMain
    }
}