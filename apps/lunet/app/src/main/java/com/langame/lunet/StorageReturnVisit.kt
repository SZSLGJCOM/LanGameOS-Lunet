package com.langame.lunet

import java.util.Collections
import java.util.IdentityHashMap

/** A storage UI visit's EXIT barrier, not a runtime lease. Reuses actual StorageUiTask CAS.
 * Returned callback may run on the finishing worker: Android owner MUST post it to main.
 * Every cleanup side effect must be inside Work.run or a Child held until its real exit.
 */
internal class StorageReturnVisit(private val onReturned: () -> Unit = {}) {
    private enum class State { Open, Closing, Returned, Abandoned }
    private val monitor = Any()
    private var state = State.Open
    private var generation = 0L
    private val work = Collections.newSetFromMap(IdentityHashMap<Work, Boolean>())
    private val children = Collections.newSetFromMap(IdentityHashMap<Child, Boolean>())
    // IO may have ended while its main-thread result is still queued. Keep that UI revocable.
    private val uiTasks = Collections.newSetFromMap(IdentityHashMap<StorageUiTask, Boolean>())
    val open: Boolean get() = synchronized(monitor) { state == State.Open }
    fun replacePrimary(): Long? = synchronized(monitor) { if (state == State.Open) ++generation else null }
    fun dismissPrimary(token: Long): Boolean {
        val accepted = synchronized(monitor) { state == State.Open && token > 0 && token == generation }
        if (!accepted) return false
        return close(false, token)
    }
    /** Activity destruction: request teardown, but never navigate back into a dead owner. */
    fun abandon() { close(true, null) }
    fun register(task: StorageUiTask): Work? = synchronized(monitor) {
        if (state != State.Open) { task.close(); null } else Work(task).also { work.add(it); uiTasks.add(task) }
    }
    /** closeRequest asks the child to stop; it is NOT evidence of actual completion. */
    fun child(closeRequest: () -> Unit): Child? = synchronized(monitor) {
        if (state != State.Open) null else Child(closeRequest).also { children.add(it) }
    }
    private fun close(abandon: Boolean, token: Long?): Boolean {
        val requests: List<() -> Unit>
        var deliver: (() -> Unit)?
        synchronized(monitor) {
            if (abandon) {
                if (state in setOf(State.Returned, State.Abandoned)) return false
                state = State.Abandoned
            } else {
                if (state != State.Open || token != generation) return false
                state = State.Closing
            }
            // Same monitor as Work.begin; task.close shares its CAS with existing UI cancellation.
            uiTasks.forEach { it.close() }; uiTasks.clear()
            work.toList().forEach { ticket ->
                if (!ticket.started) { ticket.done = true; work.remove(ticket) }
            }
            requests = children.filter { !it.closeRequested }.map { it.closeRequested = true; it.closeRequest }
            deliver = completion()
        }
        // No callback while the visit monitor is held. Failure never pretends a child exited.
        var failure: Throwable? = null
        requests.forEach { request ->
            try { request() } catch (error: Throwable) {
                if (failure == null) failure = error else failure?.addSuppressed(error)
            }
        }
        deliver?.invoke()
        failure?.let { throw it }
        return true
    }
    private fun completion(): (() -> Unit)? {
        if (state != State.Closing || work.isNotEmpty() || children.isNotEmpty()) return null
        state = State.Returned
        return onReturned
    }
    inner class Work internal constructor(internal val task: StorageUiTask) {
        internal var started = false
        internal var done = false
        private fun begin(): Boolean = synchronized(monitor) {
            if (state != State.Open || done || started) return false
            if (!task.tryStart()) { done = true; work.remove(this); return false }
            started = true; true
        }
        /** After StorageUiTaskPanel.complete/close, reclaim the now-terminal UI registration. */
        fun uiCompleted(): Boolean = synchronized(monitor) {
            if (!done || task.isBusy) return false
            uiTasks.remove(task)
        }
        /** All real synchronous work, including discard/cleanup, must finish before finally exits. */
        fun <T> run(body: () -> T): T? {
            if (!begin()) return null
            return try { body() } finally {
                val deliver = synchronized(monitor) {
                    done = true; work.remove(this); completion()
                }
                // Do not call task.finish(): StorageUiTaskPanel still owns UI-result completion.
                deliver?.invoke()
            }
        }
    }
    inner class Child internal constructor(internal val closeRequest: () -> Unit) {
        internal var closeRequested = false
        private var exited = false
        /** Call only AFTER the actual child operation/IO has ended, never merely after dismiss. */
        fun exited(): Boolean {
            val deliver: (() -> Unit)?
            synchronized(monitor) {
                if (exited) return false
                exited = true; children.remove(this); deliver = completion()
            }
            deliver?.invoke(); return true
        }
    }
}
