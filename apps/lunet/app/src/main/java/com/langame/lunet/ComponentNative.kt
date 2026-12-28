package com.langame.lunet

/** JSON bridge to the Rust component manager (`crates/lunet-components`). Blocking; worker thread only. */
internal object ComponentNative {
    init { System.loadLibrary("lunet_core") }

    /** Returns the JSON response or throws [IllegalStateException] with a user-facing message. */
    @JvmStatic external fun call(request: String): String
}
