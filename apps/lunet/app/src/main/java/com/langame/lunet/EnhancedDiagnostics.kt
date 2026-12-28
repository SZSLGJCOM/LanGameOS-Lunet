package com.langame.lunet

import android.content.Context
import java.io.File

/** One Linux session: the app process and its native session handle. */
internal data class SessionRef(val pid: Int, val handle: Long)

/**
 * One-shot enhanced diagnostics. Off by default; switched on for exactly one Linux session and off
 * again once that session ended.
 *
 * - [Off] → [arm] → [Armed]. Armed while a session runs: that session is [Armed.skip]ped (its
 *   guest is already set up), the next one is the one that counts.
 * - [Armed] → a new session is seen → [Active]; [Active] → that session is gone → [Off]
 *   ([EnhancedTransition.Finished]).
 * - An [Armed] state no session ever used switches itself off after [ARMED_TTL_MS].
 *
 * Sessions are seen through [sessionStarted] / [sessionEnded] when the session owner calls them,
 * and otherwise through [observe] with the live session, whenever the app looks (app start, the
 * diagnostics and storage pages). A handle is only unique within one process, so [SessionRef]
 * carries the pid: after a process restart an [Active] session is over.
 */
internal sealed interface EnhancedState {
    object Off : EnhancedState
    data class Armed(val armedAtMs: Long, val skip: SessionRef?) : EnhancedState
    data class Active(val session: SessionRef, val sinceMs: Long) : EnhancedState
}

internal enum class EnhancedTransition { Activated, Finished, Expired }

internal object EnhancedDiagnosticsMachine {
    const val ARMED_TTL_MS = 72L * 60 * 60 * 1000

    fun arm(state: EnhancedState, nowMs: Long, live: SessionRef?): EnhancedState =
        if (state is EnhancedState.Off) EnhancedState.Armed(nowMs, live) else state

    fun disarm(): EnhancedState = EnhancedState.Off

    fun sessionStarted(state: EnhancedState, session: SessionRef, nowMs: Long): Pair<EnhancedState, EnhancedTransition?> =
        if (state is EnhancedState.Armed && state.skip != session) EnhancedState.Active(session, nowMs) to EnhancedTransition.Activated
        else state to null

    fun sessionEnded(state: EnhancedState, session: SessionRef): Pair<EnhancedState, EnhancedTransition?> = when {
        state is EnhancedState.Active && state.session == session -> EnhancedState.Off to EnhancedTransition.Finished
        state is EnhancedState.Armed && state.skip == session -> state.copy(skip = null) to null
        else -> state to null
    }

    /** Reconciles with the session that is live now ([live] null: none). */
    fun observe(state: EnhancedState, live: SessionRef?, nowMs: Long): Pair<EnhancedState, EnhancedTransition?> = when (state) {
        EnhancedState.Off -> state to null
        is EnhancedState.Active -> if (live == state.session) state to null else EnhancedState.Off to EnhancedTransition.Finished
        is EnhancedState.Armed -> when {
            live != null && live != state.skip -> EnhancedState.Active(live, nowMs) to EnhancedTransition.Activated
            live == null && state.skip != null -> state.copy(skip = null) to null
            live == null && nowMs - state.armedAtMs >= ARMED_TTL_MS -> EnhancedState.Off to EnhancedTransition.Expired
            else -> state to null
        }
    }

    /** The guest's verbose stage log is wanted while armed (for the next spawn) and active. */
    fun markerWanted(state: EnhancedState): Boolean = state !is EnhancedState.Off
}

/** Page wording; free of Android types. */
internal object EnhancedDiagnosticsText {
    val title get() = uiText(R.string.stream_diagnostics_title)
    val cost get() = uiText(R.string.stream_diagnostics_cost)

    fun status(state: EnhancedState, sessionLive: Boolean): String = when (state) {
        EnhancedState.Off -> uiText(R.string.stream_diagnostics_off)
        is EnhancedState.Armed -> if (sessionLive && state.skip != null) {
            uiText(R.string.stream_diagnostics_deferred)
        } else {
            uiText(R.string.stream_diagnostics_armed)
        }
        is EnhancedState.Active -> uiText(R.string.stream_diagnostics_active)
    }

    fun finished(transition: EnhancedTransition): String? = when (transition) {
        EnhancedTransition.Finished -> uiText(R.string.stream_diagnostics_finished)
        EnhancedTransition.Expired -> uiText(R.string.stream_diagnostics_expired)
        EnhancedTransition.Activated -> null
    }
}

/**
 * Android side: the state lives in private preferences; the guest switch is the existing native
 * marker `files/guest/run/guest-stage.enable` (read by `android_guest_session`'s stage probe), the
 * only verbose-log channel a release build has. Main thread or the diagnostics worker.
 */
internal object EnhancedDiagnostics {
    const val PREFS = "diagnostics-enhanced"
    private const val SIGNATURE = "app=enhanced_diagnostics\n"
    private const val MARKER = "guest-stage.enable"

    fun state(context: Context): EnhancedState {
        val p = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
        return when (p.getString("enhanced", "off")) {
            "armed" -> EnhancedState.Armed(p.getLong("armedAt", 0),
                if (p.contains("skipPid")) SessionRef(p.getInt("skipPid", 0), p.getLong("skipHandle", 0)) else null)
            "active" -> EnhancedState.Active(SessionRef(p.getInt("activePid", 0), p.getLong("activeHandle", 0)), p.getLong("activeSince", 0))
            else -> EnhancedState.Off
        }
    }

    fun liveSession(): SessionRef? =
        LinuxSessionService.currentHandle().takeIf { it != 0L }?.let { SessionRef(android.os.Process.myPid(), it) }

    fun arm(context: Context) = save(context, EnhancedDiagnosticsMachine.arm(state(context), System.currentTimeMillis(), liveSession()))

    fun disarm(context: Context) = save(context, EnhancedDiagnosticsMachine.disarm())

    /** Reconcile with the live session; returns what changed, if anything. */
    fun observe(context: Context): EnhancedTransition? {
        val (next, transition) = EnhancedDiagnosticsMachine.observe(state(context), liveSession(), System.currentTimeMillis())
        save(context, next)
        return transition
    }

    /** For the session owner (see the hook diff): exact start and end instead of [observe]. */
    fun sessionStarted(context: Context, handle: Long) {
        val (next, _) = EnhancedDiagnosticsMachine.sessionStarted(state(context),
            SessionRef(android.os.Process.myPid(), handle), System.currentTimeMillis())
        save(context, next)
    }

    fun sessionEnded(context: Context, handle: Long) {
        val (next, _) = EnhancedDiagnosticsMachine.sessionEnded(state(context), SessionRef(android.os.Process.myPid(), handle))
        save(context, next)
    }

    private fun save(context: Context, state: EnhancedState) {
        val editor = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE).edit().clear()
        when (state) {
            EnhancedState.Off -> editor.putString("enhanced", "off")
            is EnhancedState.Armed -> {
                editor.putString("enhanced", "armed").putLong("armedAt", state.armedAtMs)
                state.skip?.let { editor.putInt("skipPid", it.pid).putLong("skipHandle", it.handle) }
            }
            is EnhancedState.Active -> editor.putString("enhanced", "active").putInt("activePid", state.session.pid)
                .putLong("activeHandle", state.session.handle).putLong("activeSince", state.sinceMs)
        }
        editor.commit()
        val marker = File(context.filesDir, "guest/run/$MARKER")
        if (EnhancedDiagnosticsMachine.markerWanted(state)) {
            if (!marker.exists()) runCatching { marker.parentFile?.mkdirs(); marker.writeText(SIGNATURE) }
        } else if (marker.isFile && runCatching { marker.readText() }.getOrNull() == SIGNATURE) {
            // Only our own marker: one created by hand for engineering stays.
            marker.delete()
        }
    }

    /** Short code for the device report. */
    fun code(state: EnhancedState): String = when (state) {
        EnhancedState.Off -> "off"
        is EnhancedState.Armed -> "armed"
        is EnhancedState.Active -> "active"
    }
}
