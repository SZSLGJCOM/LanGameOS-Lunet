package com.langame.lunet

import java.util.concurrent.atomic.AtomicReference

/** Actual return-flow routing, shared by retries/catalog picking. No install or IO is started here. */
internal class SetupStorageReturn private constructor(val plan: SetupPlan.Install, chosen: Set<String>,
    private val intent: Intent) {
    constructor(plan: SetupPlan.Install, chosen: Set<String>) : this(plan, chosen, Intent())
    val chosen: Set<String> = chosen.toSet()
    val items: List<SetupItem> = plan.items + plan.optional.filter { it.id in this.chosen }
    private enum class Phase { Choosing, Storage, Catalog, Checking, Complete, Cancelled }
    private var phase = Phase.Choosing
    private class Intent {
        private enum class State { Pending, Confirmed, Cancelled }
        private val state = AtomicReference(State.Pending)
        fun pending(): Boolean = state.get() == State.Pending
        fun confirm(): Boolean = state.compareAndSet(State.Pending, State.Confirmed)
        fun cancel() { state.compareAndSet(State.Pending, State.Cancelled) }
    }
    sealed interface Step {
        data class Install(val pending: SetupStorageReturn, val free: Long) : Step
        data class Blocked(val pending: SetupStorageReturn, val blocks: List<SetupBlock>) : Step
        data class NoCatalog(val pending: SetupStorageReturn) : Step
        data object Unsupported : Step
        class Ready internal constructor(private val confirmOnce: () -> Boolean, private val cancelOnce: () -> Unit) : Step {
            fun confirm(action: () -> Unit): Boolean {
                if (!confirmOnce()) return false
                action() // terminal before callback, including reentrant/throwing callbacks
                return true
            }
            fun cancel() = cancelOnce()
        }
    }
    fun space(free: Long): SetupSpace = SetupSpace.of(items, free)
    fun refreshed(current: SetupPlan.Install): SetupStorageReturn = SetupStorageReturn(current,
        chosen.intersect(current.optional.map { it.id }.toSet()), intent)
    private fun fork() = SetupStorageReturn(plan, chosen, intent)
    fun selected(ids: Set<String>): SetupStorageReturn? =
        if (move(Phase.Choosing, Phase.Complete)) SetupStorageReturn(plan, ids, intent) else null
    fun openStorage(): Boolean = move(Phase.Choosing, Phase.Storage)
    fun returnedFromStorage(): Boolean = move(Phase.Storage, Phase.Checking)
    fun recheck(): Boolean = move(Phase.Choosing, Phase.Checking)
    fun beginCatalogPick(): Boolean = move(Phase.Choosing, Phase.Catalog)
    fun catalogPicked(): Boolean = move(Phase.Catalog, Phase.Checking)
    fun cancelCatalog() { if (phase == Phase.Catalog) cancel() }
    fun cancelChoosing() { if (phase == Phase.Choosing) cancel() }
    fun completeCheck(): Boolean = move(Phase.Checking, Phase.Complete)
    /** This is the ONLY route after recheck: never fall back to normal show/decide. */
    fun route(current: SetupPlan, free: Long): Step? {
        if (!completeCheck()) return null
        return when (current) {
            is SetupPlan.Install -> Step.Install(refreshed(current), free)
            is SetupPlan.Blocked -> Step.Blocked(fork(), current.blocks)
            SetupPlan.NoCatalog -> Step.NoCatalog(fork())
            SetupPlan.Ready -> Step.Ready(intent::confirm, intent::cancel)
            SetupPlan.Unsupported -> { intent.cancel(); Step.Unsupported }
        }
    }
    fun retryAfterFailure(): SetupStorageReturn? = if (completeCheck()) fork() else null
    fun confirmInstall(action: () -> Unit): Boolean {
        if (!move(Phase.Choosing, Phase.Complete) || !intent.confirm()) return false
        action(); return true
    }
    fun cancelCheck() { if (phase == Phase.Checking) cancel() }
    fun cancel() { phase = Phase.Cancelled; intent.cancel() }
    private fun move(from: Phase, to: Phase): Boolean {
        if (phase != from || !intent.pending()) return false
        phase = to; return true
    }
}
