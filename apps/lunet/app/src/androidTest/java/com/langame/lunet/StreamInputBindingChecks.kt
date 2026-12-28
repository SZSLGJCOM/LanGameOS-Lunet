package com.langame.lunet

internal fun verifyStreamInputBinding() {
    // A selected/open keyboard survives Surface detach, decoder preparation,
    // transport attachment and the wait for its new authoritative grant.
    for (mode in listOf(StreamInputMode.TOUCHPAD, StreamInputMode.GAMEPAD)) {
        check(streamInputBinding(mode, false, 0) == StreamInputBinding.PENDING)
        check(streamInputBinding(mode, false, 31) == StreamInputBinding.PENDING)
        check(streamInputBinding(mode, true, 0) == StreamInputBinding.PENDING)
        check(streamInputBinding(mode, true, 15) == StreamInputBinding.PENDING)
        check(streamInputBinding(mode, true, 31) == StreamInputBinding.READY)
        check(streamInputBinding(mode, true, INPUT_PERMISSION_KNOWN) == StreamInputBinding.REVOKED)
        check(streamInputBinding(mode, true, 0) == StreamInputBinding.PENDING)
    }
    check(streamInputBinding(StreamInputMode.TOUCHPAD, true, 18) == StreamInputBinding.READY)
    check(streamInputBinding(StreamInputMode.TOUCHPAD, true, 20) == StreamInputBinding.READY)
    check(streamInputBinding(StreamInputMode.TOUCHPAD, true, 17) == StreamInputBinding.REVOKED)
    check(streamInputBinding(StreamInputMode.GAMEPAD, true, 17) == StreamInputBinding.READY)
    check(streamInputBinding(StreamInputMode.GAMEPAD, true, 20) == StreamInputBinding.REVOKED)
    check(streamInputBinding(StreamInputMode.WATCH, true, 16) == StreamInputBinding.READY)
}
