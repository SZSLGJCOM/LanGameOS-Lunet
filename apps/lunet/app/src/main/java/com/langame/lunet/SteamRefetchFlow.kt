package com.langame.lunet

import android.app.Activity
import java.io.File

/**
 * 「重新获取 Steam 客户端」 uses two confirmations and two operations.
 * `steamRefetchPlan` (changes nothing: `removeBytes`, `remove`, `keep`, …) and `steamRefetch`
 * (`{scope, removed, freed}`). Only [SCOPE] `package` (downloads + install record) is used; the
 * `client` scope stays closed until it is verified on a device. Every decision is in
 * [SteamRefetchFlow] (pure); [SteamRefetchSheet] only shows its views and runs the ops.
 */
internal sealed interface RefetchStep {
    /** `steamRefetchPlan` is running. */
    object Reading : RefetchStep
    /** First confirmation: what the plan frees, games and saves stay, ~655 MiB comes back later. */
    data class Plan(val removeBytes: Long) : RefetchStep
    /** Second confirmation, right before deleting. */
    data class Final(val removeBytes: Long) : RefetchStep
    object Working : RefetchStep
    data class Done(val freed: Long) : RefetchStep
    /** The plan lists nothing to delete. */
    object Nothing : RefetchStep
    /** No Steam directory yet. */
    object NoSteam : RefetchStep
    object SessionActive : RefetchStep
    object Busy : RefetchStep
    /** The component service predates these ops. */
    object Unavailable : RefetchStep
    data class Failed(val detail: String) : RefetchStep
}

internal enum class RefetchChoice { Continue, Confirm, Cancel, Done, Back }

internal data class RefetchView(val title: String, val body: String, val choices: List<RefetchChoice>)

internal object SteamRefetchFlow {
    /** The only scope offered; `client` waits for on-device verification. */
    const val SCOPE = "package"
    /** What the Steam client download weighs (bootstrap package), said in both confirmations. */
    const val REDOWNLOAD_BYTES = 655L * 1024 * 1024

    /** A running session is told first, before reading the plan. */
    fun start(sessionLive: Boolean): RefetchStep = if (sessionLive) RefetchStep.SessionActive else RefetchStep.Reading

    /** After `steamRefetchPlan` ([error] null = ok). */
    fun afterPlan(error: String?, removeBytes: Long?, removeCount: Int): RefetchStep = when {
        error != null -> failure(error)
        removeCount <= 0 -> RefetchStep.Nothing
        else -> RefetchStep.Plan((removeBytes ?: 0L).coerceAtLeast(0L))
    }

    /** The step after [choice] on [step]; null closes the sheet (cancel, back, done). */
    fun next(step: RefetchStep, choice: RefetchChoice): RefetchStep? = when {
        step is RefetchStep.Plan && choice == RefetchChoice.Continue -> RefetchStep.Final(step.removeBytes)
        step is RefetchStep.Final && choice == RefetchChoice.Confirm -> RefetchStep.Working
        else -> null
    }

    /** After `steamRefetch`; [freed] from `{freed}`, else the planned bytes. */
    fun afterRefetch(error: String?, freed: Long?, planned: Long): RefetchStep =
        if (error == null) RefetchStep.Done((freed ?: planned).coerceAtLeast(0L)) else failure(error)

    private fun failure(error: String): RefetchStep = when {
        SettingsResetFlow.sessionActive(error) -> RefetchStep.SessionActive
        error.contains(SettingsResetFlow.UNKNOWN_OP) -> RefetchStep.Unavailable
        error.contains(HomeUiText.refetchNoSteamBody) -> RefetchStep.NoSteam
        error == StoragePolicy.INSTALLING -> RefetchStep.Busy
        else -> RefetchStep.Failed(error)
    }

    fun size(bytes: Long): String = StoragePolicy.size(bytes)

    fun view(step: RefetchStep): RefetchView = when (step) {
        RefetchStep.Reading -> RefetchView(HomeUiText.refetchTitle, HomeUiText.refetchReading, emptyList())
        is RefetchStep.Plan -> RefetchView(HomeUiText.refetchPlanTitle,
            uiText(R.string.home_refetch_plan_body, size(step.removeBytes), size(REDOWNLOAD_BYTES)),
            listOf(RefetchChoice.Continue, RefetchChoice.Cancel))
        is RefetchStep.Final -> RefetchView(HomeUiText.refetchFinalTitle,
            uiText(R.string.home_refetch_final_body, size(step.removeBytes), size(REDOWNLOAD_BYTES)),
            listOf(RefetchChoice.Confirm, RefetchChoice.Cancel))
        RefetchStep.Working -> RefetchView(HomeUiText.refetchTitle, HomeUiText.refetchWorking, emptyList())
        is RefetchStep.Done -> RefetchView(HomeUiText.refetchDoneTitle,
            uiText(R.string.home_refetch_done_body, size(step.freed), size(REDOWNLOAD_BYTES)), listOf(RefetchChoice.Done))
        RefetchStep.Nothing -> RefetchView(HomeUiText.refetchNothingTitle, HomeUiText.refetchNothingBody, listOf(RefetchChoice.Done))
        RefetchStep.NoSteam -> RefetchView(HomeUiText.refetchTitle, HomeUiText.refetchNoSteamBody, listOf(RefetchChoice.Back))
        RefetchStep.SessionActive -> RefetchView(HomeUiText.resetSessionActiveTitle, HomeUiText.refetchSessionActiveBody,
            listOf(RefetchChoice.Back))
        RefetchStep.Busy -> RefetchView(HomeUiText.resetFailedTitle, HomeUiText.resetBusyBody, listOf(RefetchChoice.Back))
        RefetchStep.Unavailable -> RefetchView(HomeUiText.resetFailedTitle, HomeUiText.refetchUnavailableBody, listOf(RefetchChoice.Back))
        is RefetchStep.Failed -> RefetchView(HomeUiText.resetFailedTitle, step.detail, listOf(RefetchChoice.Back))
    }

    fun label(choice: RefetchChoice): String = when (choice) {
        RefetchChoice.Continue -> HomeUiText.refetchContinue
        RefetchChoice.Confirm -> HomeUiText.refetchConfirmAction
        RefetchChoice.Cancel -> HomeUiText.resetCancel
        RefetchChoice.Done -> HomeUiText.resetDone
        RefetchChoice.Back -> HomeUiText.resetBack
    }
}

/**
 * The sheets of [SteamRefetchFlow]; the ops run on the component thread ([ComponentThreadGate]).
 * [closed] runs when the flow ends (to return to the repair steps).
 */
internal class SteamRefetchSheet(private val activity: Activity, private val closed: () -> Unit = {}) {
    private val app = activity.applicationContext

    fun show() {
        val step = SteamRefetchFlow.start(StorageScreen.sessionLive())
        if (step == RefetchStep.Reading) work(step) { plan() } else render(step)
    }

    private fun render(step: RefetchStep) {
        if (activity.isFinishing || activity.isDestroyed) return
        val view = SteamRefetchFlow.view(step)
        val sheet = LunetSheet(activity, view.title).text(view.body)
        for (choice in view.choices) {
            sheet.action(SteamRefetchFlow.label(choice), destructive = choice == RefetchChoice.Confirm) { choose(step, choice) }
        }
        sheet.show()
    }

    private fun choose(step: RefetchStep, choice: RefetchChoice) {
        when (val next = SteamRefetchFlow.next(step, choice)) {
            null -> closed()
            RefetchStep.Working -> work(next) { refetch((step as RefetchStep.Final).removeBytes) }
            else -> render(next)
        }
    }

    private fun work(step: RefetchStep, block: () -> RefetchStep) {
        if (activity.isFinishing || activity.isDestroyed) return
        val view = SteamRefetchFlow.view(step)
        val working = LunetSheet(activity, view.title).text(view.body)
        working.show()
        ComponentThreadGate.run(block, busy = { working.dialog.dismiss(); render(RefetchStep.Busy) }) { result ->
            working.dialog.dismiss()
            render(result.getOrElse { SteamRefetchFlow.afterRefetch(errorOf(it), null, 0L) })
        }
    }

    /** Component thread. */
    private fun plan(): RefetchStep {
        val dir = steamDir() ?: return RefetchStep.NoSteam
        var bytes: Long? = null
        var count = 0
        val error = runCatching {
            val plan = ComponentManager.steamRefetchPlan(app, dir, SteamRefetchFlow.SCOPE)
            bytes = plan.optLong("removeBytes", 0L)
            count = plan.optJSONArray("remove")?.length() ?: 0
        }.exceptionOrNull()?.let(::errorOf)
        return SteamRefetchFlow.afterPlan(error, bytes, count)
    }

    /** Component thread. */
    private fun refetch(planned: Long): RefetchStep {
        val dir = steamDir() ?: return RefetchStep.NoSteam
        var freed: Long? = null
        val error = runCatching {
            freed = ComponentManager.steamRefetch(app, dir, SteamRefetchFlow.SCOPE).optLong("freed", planned)
        }.exceptionOrNull()?.let(::errorOf)
        return SteamRefetchFlow.afterRefetch(error, freed, planned)
    }

    private fun steamDir(): File? = GuestRuntimeFiles.defaultSteamDir(app)

    /** A refused op ([SessionActiveException]) by type, or a running session by state; see [SettingsResetFlow.errorOf]. */
    private fun errorOf(e: Throwable): String =
        if (e !is SessionActiveException && StorageScreen.sessionLive()) SettingsResetFlow.SESSION_ACTIVE else SettingsResetFlow.errorOf(e)
}
