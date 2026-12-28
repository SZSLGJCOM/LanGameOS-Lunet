package com.langame.lunet

/**
 * Streaming-HUD entry points in `liblunet_core.so` (`android_session.rs`), kept apart from the
 * shared [NativeBridge]. Both calls are cheap, never throw for a missing session, and are safe
 * from the UI thread.
 */
internal object StreamHudNative {
    init { System.loadLibrary("lunet_core") }

    /** `key=value` receiver line for [handle] (see [StreamHudLine]); empty for no such session. */
    @JvmStatic external fun snapshot(handle: Long): String

    /** Failure code of the most recent session, kept after it stopped; empty when it did not fail. */
    @JvmStatic external fun lastFailure(): String
}
