package com.langame.lunet

/** Main-thread, per-home-view Activity submission fence, NOT a Native/global session lease.
 * Acquire only after preflight/setup/switch confirmation, immediately around startActivity.
 * A sent Intent cannot be revoked by selecting another game. Release on an actual pause/return,
 * detach, or synchronous submission failure; a sheet focus round-trip alone is not a return.
 */
internal class HomeLaunchDispatch {
    private var attached = false
    private var paused = false
    private var closed = false
    private var pending: Any? = null
    private var afterCheck: (() -> Unit)? = null

    fun attach() { if (!closed) attached = true }
    fun pause() { paused = true; afterCheck = null }
    fun resume() {
        if (closed || !paused) return
        paused = false
        pending = null
    }
    fun detach() { attached = false; pending = null; afterCheck = null }
    fun close() { closed = true; detach() }

    /** A shortcut or button press can arrive before the GPU and installed files are known. */
    fun awaitCheck(action: () -> Unit) {
        if (attached && !paused && !closed && pending == null) afterCheck = action
    }

    fun checkFinished() {
        val action = afterCheck ?: return
        afterCheck = null
        if (attached && !paused && !closed && pending == null) action()
    }

    /** [submit] runs synchronously and returns true only after startActivity returned normally.
     * Preflight cancellation never calls this method, and holds no pending submission.
     */
    fun dispatch(submit: () -> Boolean): Boolean {
        if (!attached || paused || closed || pending != null) return false
        val ticket = Any()
        pending = ticket // before invoking: even a reentrant activation cannot submit twice.
        try {
            val sent = submit()
            if (!sent && pending === ticket) pending = null
            return sent
        } catch (failure: Throwable) {
            if (pending === ticket) pending = null
            throw failure
        }
    }
}
