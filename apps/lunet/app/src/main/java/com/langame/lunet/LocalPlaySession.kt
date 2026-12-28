package com.langame.lunet

/**
 * Acceptance for the current local/stream session. First-present is only a
 * local pass when the runtime is in a different process and has not failed.
 * Stream success never flips [LocalPlayability.Acceptance.localPassed].
 */
internal object LocalPlaySession {
    private val lock = Any()
    private var acceptance = LocalPlayability.Acceptance()

    fun current(): LocalPlayability.Acceptance = synchronized(lock) { acceptance }

    fun resetForTests() {
        synchronized(lock) { acceptance = LocalPlayability.Acceptance() }
    }

    fun onLocalFirstPresent(): LocalPlayability.Acceptance =
        onLocalFirstPresent(LocalRuntimeState.appIdentity(), LocalRuntimeState.selfIdentity())

    fun onLocalFirstPresent(
        app: LocalRuntimeProcess.Identity,
        runtime: LocalRuntimeProcess.Identity,
        failed: Boolean = false,
    ): LocalPlayability.Acceptance {
        val next = LocalRuntimeProcess.recordLocalOutcome(
            current(), app, runtime, firstPresent = true, failed = failed,
        )
        synchronized(lock) { acceptance = next }
        publishToRuntimeState(failed)
        return next
    }

    fun onLocalFailed(
        app: LocalRuntimeProcess.Identity = LocalRuntimeState.appIdentity(),
        runtime: LocalRuntimeProcess.Identity = LocalRuntimeState.selfIdentity(),
    ): LocalPlayability.Acceptance {
        val next = LocalRuntimeProcess.recordLocalOutcome(
            current(), app, runtime, firstPresent = false, failed = true,
        )
        synchronized(lock) { acceptance = next }
        publishToRuntimeState(failed = true)
        return next
    }

    fun onStreamPresented(): LocalPlayability.Acceptance =
        record(
            LocalPlayability.Outcome(
                LocalPlayability.Path.Stream,
                firstPresent = true,
                completed = true,
            ),
        )

    private fun record(outcome: LocalPlayability.Outcome): LocalPlayability.Acceptance =
        synchronized(lock) {
            acceptance = LocalPlayability.record(acceptance, outcome)
            acceptance
        }

    private fun publishToRuntimeState(failed: Boolean) {
        val ctx = LocalRuntimeState.boundContext() ?: return
        val previous = LocalRuntimeState.current(ctx) ?: return
        if (previous.handle == 0L) return
        LocalRuntimeState.publish(ctx, previous.recordPresentation(failed))
    }
}
