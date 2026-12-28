package com.langame.lunet

/** Outcomes are kept separate so that a failed reset or undo never hides a partial change. */
internal sealed interface SideOutcome {
    /** Reset (or restored). */
    object Done : SideOutcome
    /** No backup to restore for this side. */
    object None : SideOutcome
    /** The component service predates the op. */
    object Unavailable : SideOutcome
    data class Failed(val detail: String) : SideOutcome
}

internal sealed interface ResetStep {
    object Confirm : ResetStep
    /** A game or the desktop is running: end it first. Nothing changed. */
    object SessionActive : ResetStep
    /** After the reset: each side's outcome; [undo] when either side kept a backup. */
    data class Done(val app: SideOutcome, val store: SideOutcome, val undo: Boolean) : ResetStep
    /** After the undo: each side's outcome ([SideOutcome.None] = no backup on that side). */
    data class Restored(val app: SideOutcome, val store: SideOutcome) : ResetStep
    object Interrupted : ResetStep
    object Recovered : ResetStep
    object NothingToRestore : ResetStep
    /** The component thread is busy installing. */
    object Busy : ResetStep
    data class Failed(val detail: String) : ResetStep
}

internal enum class ResetChoice { Confirm, Cancel, Undo, Recover, Done, Back }

internal data class ResetView(val title: String, val body: String, val choices: List<ResetChoice>)

internal object SettingsResetFlow {
    /** What [errorOf] hands the pure steps for a [SessionActiveException]; never shown. */
    const val SESSION_ACTIVE = "SessionActive"
    // Fixed marker from the native component bridge, independent of the app language.
    const val UNKNOWN_OP = "未知操作"

    fun start(sessionLive: Boolean): ResetStep = if (sessionLive) ResetStep.SessionActive else ResetStep.Confirm

    fun afterRestore(storeError: String?, storeRestored: Boolean?, appError: String?, appRestored: Boolean): ResetStep {
        if (storeError != null && sessionActive(storeError)) return ResetStep.SessionActive
        val store = when {
            storeError?.contains(UNKNOWN_OP) == true -> SideOutcome.Unavailable
            storeError != null -> SideOutcome.Failed(storeError)
            storeRestored == true -> SideOutcome.Done
            else -> SideOutcome.None
        }
        val app = when {
            appError != null -> SideOutcome.Failed(appError)
            appRestored -> SideOutcome.Done
            else -> SideOutcome.None
        }
        if (app == SideOutcome.None && (store == SideOutcome.None || store == SideOutcome.Unavailable)) return ResetStep.NothingToRestore
        return ResetStep.Restored(app, store)
    }

    fun sessionActive(error: String?): Boolean = error == SESSION_ACTIVE

    fun errorOf(e: Throwable): String =
        if (e is SessionActiveException) SESSION_ACTIVE else e.message ?: e.javaClass.simpleName

    /** 「应用设置：已恢复默认」 / 「按游戏设置和按键布局：没有重置（磁盘已满）」. */
    fun line(label: String, outcome: SideOutcome, restore: Boolean): String =
        uiText(R.string.setup_label_value, label, when (outcome) {
            SideOutcome.Done -> if (restore) HomeUiText.restoreSideDone else HomeUiText.resetSideDone
            SideOutcome.None -> HomeUiText.restoreSideNone
            SideOutcome.Unavailable -> HomeUiText.resetSideUnavailable
            is SideOutcome.Failed -> uiText(R.string.storage_with_reason,
                if (restore) HomeUiText.restoreSideFailed else HomeUiText.resetSideFailed, outcome.detail)
        })

    fun view(step: ResetStep): ResetView = when (step) {
        ResetStep.Confirm -> ResetView(HomeUiText.resetConfirmTitle, HomeUiText.resetConfirmBody,
            listOf(ResetChoice.Confirm, ResetChoice.Cancel))
        ResetStep.SessionActive -> ResetView(HomeUiText.resetSessionActiveTitle, HomeUiText.resetSessionActiveBody,
            listOf(ResetChoice.Back))
        is ResetStep.Done -> {
            val choices = if (step.undo) listOf(ResetChoice.Undo, ResetChoice.Done) else listOf(ResetChoice.Done)
            when {
                step.app == SideOutcome.Done && step.store == SideOutcome.Done ->
                    ResetView(HomeUiText.resetDoneTitle, HomeUiText.resetDoneBody, choices)
                else -> ResetView(
                    if (step.app != SideOutcome.Done && step.store != SideOutcome.Done) HomeUiText.resetFailedTitle else HomeUiText.resetPartialTitle,
                    listOf(line(HomeUiText.resetSideApp, step.app, false), line(HomeUiText.resetSideStore, step.store, false))
                        .joinToString("\n") + (if (step.undo) "\n" + HomeUiText.resetPartialUndo else ""),
                    choices)
            }
        }
        is ResetStep.Restored -> when {
            step.app == SideOutcome.Done && step.store == SideOutcome.Done ->
                ResetView(HomeUiText.resetRestoredTitle, HomeUiText.resetRestoredBody, listOf(ResetChoice.Done))
            else -> {
                val failed = step.app is SideOutcome.Failed || step.store is SideOutcome.Failed
                val title = when {
                    !failed -> HomeUiText.resetRestoredTitle
                    step.app == SideOutcome.Done || step.store == SideOutcome.Done -> HomeUiText.restorePartialTitle
                    else -> HomeUiText.resetFailedTitle
                }
                val body = listOf(line(HomeUiText.resetSideApp, step.app, true),
                    line(HomeUiText.resetSideStore, step.store, true)).joinToString("\n")
                if (failed) ResetView(title, uiText(R.string.storage_reset_retry, body),
                    listOf(ResetChoice.Undo, ResetChoice.Done))
                else ResetView(title, body, listOf(ResetChoice.Done))
            }
        }
        ResetStep.Interrupted -> ResetView(uiText(R.string.storage_reset_interrupted), uiText(R.string.storage_reset_recover_desc),
            listOf(ResetChoice.Recover, ResetChoice.Back))
        ResetStep.Recovered -> ResetView(uiText(R.string.storage_reset_recovered), uiText(R.string.storage_reset_recovered_desc),
            listOf(ResetChoice.Done))
        ResetStep.NothingToRestore -> ResetView(HomeUiText.resetNothingTitle, HomeUiText.resetNothingBody, listOf(ResetChoice.Done))
        ResetStep.Busy -> ResetView(HomeUiText.resetFailedTitle, HomeUiText.resetBusyBody, listOf(ResetChoice.Back))
        is ResetStep.Failed -> ResetView(HomeUiText.resetFailedTitle, step.detail, listOf(ResetChoice.Back))
    }

    fun label(choice: ResetChoice): String = when (choice) {
        ResetChoice.Confirm -> HomeUiText.resetConfirmAction
        ResetChoice.Cancel -> HomeUiText.resetCancel
        ResetChoice.Undo -> HomeUiText.resetUndo
        ResetChoice.Recover -> uiText(R.string.storage_reset_recover)
        ResetChoice.Done -> HomeUiText.resetDone
        ResetChoice.Back -> HomeUiText.resetBack
    }

    fun description(choice: ResetChoice): String = if (choice == ResetChoice.Undo) HomeUiText.resetUndoDescription else ""
}
