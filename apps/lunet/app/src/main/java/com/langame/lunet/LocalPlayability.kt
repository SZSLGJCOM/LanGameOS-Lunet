package com.langame.lunet

/**
 * Records whether a finished session may count as a local-runtime / local-game pass.
 * Stream, store, and local are separate paths: a successful stream or store session
 * never sets [Acceptance.localPassed] and never changes a local [TitleRow]'s launchability.
 * A failed local import or recovery likewise must not be recorded as a local pass.
 */
internal object LocalPlayability {
    enum class Path { Local, Stream, Store }

    data class Outcome(
        val path: Path,
        val firstPresent: Boolean,
        val completed: Boolean = firstPresent,
    )

    data class Acceptance(
        val localPassed: Boolean = false,
        val streamSucceeded: Boolean = false,
        val storeSucceeded: Boolean = false,
    )

    fun record(previous: Acceptance, outcome: Outcome): Acceptance {
        val streamOk = outcome.path == Path.Stream && (outcome.firstPresent || outcome.completed)
        val storeOk = outcome.path == Path.Store && (outcome.firstPresent || outcome.completed)
        val localOk = outcome.path == Path.Local && outcome.firstPresent
        return Acceptance(
            localPassed = previous.localPassed || localOk,
            streamSucceeded = previous.streamSucceeded || streamOk,
            storeSucceeded = previous.storeSucceeded || storeOk,
        )
    }

    /**
     * Session outcomes do not rewrite [TitleRow]. Rust remains the source of [TitleRow.launchable];
     * a stream or store success in particular must not flip a blocked local title to startable.
     */
    fun applySession(row: TitleRow, outcome: Outcome): TitleRow = row
}