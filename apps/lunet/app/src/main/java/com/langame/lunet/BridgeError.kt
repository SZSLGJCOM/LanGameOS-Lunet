package com.langame.lunet

/**
 * A component-bridge op refused because a Linux session holds the component store (Rust
 * `ComponentError::SessionActive`; on the wire `session_active <原文>`, see
 * `components_api::SESSION_ACTIVE_CODE`). [message] is the original text without the code, so
 * code that shows `message` or catches [IllegalStateException] keeps working unchanged.
 *
 * Refused while a session runs: `resetPrefix`, `resetSettings`, `restoreSettings`,
 * `steamRefetch` and `gc` ([ComponentManager.collectGarbage]).
 */
internal class SessionActiveException(message: String, cause: Throwable? = null) :
    IllegalStateException(message, cause)

/** Typed views of bridge failures (`<code> <message>` texts thrown by `ComponentNative.call`). */
internal object BridgeError {
    const val SESSION_ACTIVE = "session_active"
    private const val SESSION_ACTIVE_PREFIX = "$SESSION_ACTIVE "

    /** [e] as a [SessionActiveException] when it carries the `session_active` code, else [e] itself. */
    fun typed(e: IllegalStateException): IllegalStateException {
        val text = e.message ?: return e
        if (e is SessionActiveException || !text.startsWith(SESSION_ACTIVE_PREFIX)) return e
        return SessionActiveException(text.substring(SESSION_ACTIVE_PREFIX.length), e)
    }
}
