package com.langame.lunet

import java.util.concurrent.atomic.AtomicReference

/** UI ownership and queued-work admission, NOT a session lease or rollback of running I/O. */
internal class StorageUiTask {
    private enum class State { Queued, Running, Finished, Cancelled, RunningClosed, FinishedClosed }
    private val state = AtomicReference(State.Queued)

    val isOpen: Boolean get() = state.get() in setOf(State.Queued, State.Running, State.Finished)
    val isBusy: Boolean get() = state.get() in setOf(State.Queued, State.Running, State.RunningClosed)

    /** Linearization point: close/cancel winning first prevents any work from starting. */
    fun tryStart(): Boolean = state.compareAndSet(State.Queued, State.Running)

    /** A deadline may discard queued work only; never report running I/O as cancelled. */
    fun cancelQueued(): Boolean = state.compareAndSet(State.Queued, State.Cancelled)

    fun close() {
        while (true) {
            val before = state.get()
            val after = when (before) {
                State.Queued -> State.Cancelled
                State.Running -> State.RunningClosed
                State.Finished -> State.FinishedClosed
                State.Cancelled, State.RunningClosed, State.FinishedClosed -> return
            }
            if (state.compareAndSet(before, after)) return
        }
    }

    /** Only one completion may deliver UI; a detached running operation still finishes. */
    fun finish(): Boolean {
        while (true) {
            val before = state.get()
            val after = when (before) {
                State.Running -> State.Finished
                State.RunningClosed -> State.FinishedClosed
                else -> return false
            }
            if (state.compareAndSet(before, after)) return before == State.Running
        }
    }
}
