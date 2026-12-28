package com.langame.lunet

import android.view.Surface

/** Each device runs its own cabinet with library-owned files in app storage. */
internal object ArcadeNative {
    init { System.loadLibrary("lunet_core") }

    @JvmStatic external fun inspect(path: String): String
    @JvmStatic external fun validateFirmware(path: String)

    /** The worker starts paused, without a Surface. */
    @JvmStatic external fun start(path: String): Long
    @JvmStatic external fun startLan(path: String, hosting: Boolean, address: String, code: String): Long
    /** 0 waiting, 1 playing, 2 peer paused, 3 seated, 4 ready, 5–7 countdown, 10 waiting for a frame. */
    @JvmStatic external fun lanStatus(handle: Long): Int
    /** TCP RTT in ms (-1 if unknown), corrections, window, completed frames, predictions,
     * recoveries, last verified frame and the host's open-seat notice (0 if none). */
    @JvmStatic external fun lanMetrics(handle: Long): LongArray
    /** 1 ready, 2 cancel ready, 3 start. The worker confirms the change through [lanStatus]. */
    @JvmStatic external fun lanRoomAction(handle: Long, action: Int)
    @JvmStatic external fun setSurface(handle: Long, surface: Surface?)
    @JvmStatic external fun setPaused(handle: Long, paused: Boolean)
    @JvmStatic external fun localPlayers(handle: Long): Int
    @JvmStatic external fun setPad(handle: Long, player1: Int, player2: Int)
    @JvmStatic external fun setPads(handle: Long, player1: Int, player2: Int, player3: Int, player4: Int)
    /** Interleaved stereo PCM16, 48 kHz, or null when no samples are pending. */
    @JvmStatic external fun pollAudio(handle: Long): ShortArray?
    /** Empty while healthy. */
    @JvmStatic external fun status(handle: Long): String
    @JvmStatic external fun saveState(handle: Long, path: String)
    @JvmStatic external fun loadState(handle: Long, path: String)
    @JvmStatic external fun stop(handle: Long)
}
