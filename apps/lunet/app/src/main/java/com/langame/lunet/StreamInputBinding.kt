package com.langame.lunet

internal enum class StreamInputMode { WATCH, DIRECT, TOUCHPAD, GAMEPAD }
internal enum class StreamInputBinding { PENDING, REVOKED, READY }

// Local JNI snapshot bit: lower bits retain gamepad/mouse/keyboard/clipboard.
// An authoritative view-only grant differs from no grant received yet.
internal const val INPUT_PERMISSION_KNOWN = 16

internal fun streamInputBinding(mode: StreamInputMode, ready: Boolean, permissions: Int): StreamInputBinding {
    if (!ready || permissions and INPUT_PERMISSION_KNOWN == 0) return StreamInputBinding.PENDING
    val allowed = when (mode) {
        StreamInputMode.WATCH -> true
        StreamInputMode.DIRECT -> permissions and 2 != 0
        StreamInputMode.TOUCHPAD -> permissions and 6 != 0
        StreamInputMode.GAMEPAD -> permissions and 1 != 0
    }
    return if (allowed) StreamInputBinding.READY else StreamInputBinding.REVOKED
}
