package com.langame.lunet

import java.util.concurrent.atomic.AtomicBoolean

/** One setup-catalog result; cancellation rejects late worker/UI success. Callbacks run on main. */
internal class SetupCatalogPick(private val onImported: () -> Unit, private val onCancelled: () -> Unit) {
    private val open = AtomicBoolean(true)
    val pending: Boolean get() = open.get()
    fun imported(): Boolean {
        if (!open.compareAndSet(true, false)) return false
        onImported()
        return true
    }
    fun cancel(): Boolean {
        if (!open.compareAndSet(true, false)) return false
        onCancelled()
        return true
    }
}
