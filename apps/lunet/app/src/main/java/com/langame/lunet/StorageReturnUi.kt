package com.langame.lunet

import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicReference

/** Preserve the existing sheet hook while lifecycle owners add independent revocation hooks. */
internal class SheetCloseHooks {
    var primary: (() -> Unit)? = null
    private val observers = mutableListOf<() -> Unit>()
    fun add(action: () -> Unit) { observers += action }
    fun close() {
        var failure: Throwable? = null
        (listOfNotNull(primary) + observers.toList()).forEach { action ->
            try { action() } catch (error: Throwable) {
                if (failure == null) failure = error else failure?.addSuppressed(error)
            }
        }
        failure?.let { throw it }
    }
    fun performAction(enabled: Boolean, dismissFirst: Boolean, dismiss: () -> Unit, action: () -> Unit) {
        if (!enabled) return
        if (dismissFirst) dismiss()
        action()
    }
}

/** One completion ticket spans ComponentManager -> WALKER, including rejected/unused branches. */
internal class StorageStatsExit(visit: StorageReturnVisit?, private val task: StorageUiTask) {
    private val finished = AtomicBoolean()
    private val child = AtomicReference<StorageReturnVisit.Child?>()
    val accepted: Boolean
    init {
        val ticket = visit?.child {
            task.close()
            // A queued CAS revoked before admission can never enter either body.
            if (!task.isBusy) exited()
        }
        child.set(ticket)
        accepted = visit == null || ticket != null
        if (finished.get()) ticket?.exited()
    }
    fun exited() { finished.set(true); child.get()?.exited() }
}

internal object StorageSetupPolicy {
    /** discard() has no true-exit callback yet. Never enqueue it in the return-to-install mode. */
    fun offered(items: List<CleanupItem>, returningToSetup: Boolean): List<CleanupItem> =
        if (returningToSetup) items.filter { it != CleanupItem.DesktopBreakpoint } else items
}
