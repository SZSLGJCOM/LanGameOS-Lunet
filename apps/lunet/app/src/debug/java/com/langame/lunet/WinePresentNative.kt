package com.langame.lunet

import android.view.Surface

/**
 * Debug-only bridge to the Rust Wine on-screen presentation probe.
 *
 * Wires the four lunet-pc-runtime blocks into the Wine cube probe: the compositor paces and
 * scales the CPU-readback cube frame (`cube.bmp`) onto the SurfaceView, the overlay draws the
 * performance stats/graph, AAudio pulls a resampled tone through [pollAudio], and controller
 * buttons are pushed into the gamepad input ring through [setPad]. Pad bits match the Rust
 * `WinePresentNative` constants.
 */
object WinePresentNative {
    init { System.loadLibrary("lunet_core") }

    const val UP = 1 shl 0
    const val DOWN = 1 shl 1
    const val LEFT = 1 shl 2
    const val RIGHT = 1 shl 3
    const val A = 1 shl 4
    const val B = 1 shl 5
    const val X = 1 shl 6
    const val Y = 1 shl 7
    const val L = 1 shl 8
    const val R = 1 shl 9
    const val START = 1 shl 10
    const val SELECT = 1 shl 11

    /** Audio pull format produced by [pollAudio]; matches the Rust AUDIO_RATE/AUDIO_CHANNELS. */
    const val AUDIO_RATE = 48000
    const val AUDIO_CHANNELS = 2

    /** Spawn the present thread; returns a handle or throws on failure. */
    @JvmStatic external fun start(surface: Surface, bmpPath: String): Long

    /** Push the current controller button bitmask into the input ring. */
    @JvmStatic external fun setPad(handle: Long, bits: Int)

    /** Feed the cube's measured average FPS into the overlay status. */
    @JvmStatic external fun pushCubeFps(handle: Long, fps: Float)

    /** Pull one block of 48 kHz stereo float PCM for AAudio, or null when idle. */
    @JvmStatic external fun pollAudio(handle: Long): FloatArray?

    /** Current overlay status text (newline separated). */
    @JvmStatic external fun status(handle: Long): String

    /** Stop the present thread and release the native window. */
    @JvmStatic external fun stop(handle: Long)
}