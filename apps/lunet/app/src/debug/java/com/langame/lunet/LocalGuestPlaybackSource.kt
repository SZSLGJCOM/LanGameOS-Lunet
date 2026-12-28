package com.langame.lunet

import android.content.Context
import android.media.AudioAttributes
import android.media.AudioFormat
import android.media.AudioTrack
import android.view.Surface
import java.io.File

/** Fixed-surface playback for WineProbeActivity's standalone image checks. */
internal class LocalGuestPlaybackSource(
    private val context: Context,
    private val surface: Surface,
    private val sessionType: GuestSessionType = GuestSessionType.VKCUBE,
    private val steamDir: File? = null,
    private val onFallback: (String) -> Unit,
) : AutoCloseable, StreamInputTarget {
    @Volatile private var handle = 0L
    @Volatile private var running = false
    private var pump: Thread? = null

    fun start() {
        // libxkbcommon.so reads its compiled-in root (files/xkb); install it before the compositor starts.
        XkbData.install(context)
        val files = context.filesDir
        val bundle = GuestRuntimeFiles.bundle(context, sessionType)
        val sha = GuestRuntimeFiles.bundleSha256(sessionType)
        val guest = when (sessionType) {
            GuestSessionType.VKCUBE -> GuestRuntimeFiles.vkcubeProgram.toTypedArray()
            GuestSessionType.STEAM -> arrayOf((steamDir ?: error("steam: no Steam directory configured")).absolutePath)
            GuestSessionType.D3D11 -> GuestRuntimeFiles.d3d11Program.toTypedArray()
            GuestSessionType.X11ECHO -> arrayOf(File(files, "lunet-x11-text-echo").absolutePath)
            GuestSessionType.XIMECHO -> arrayOf(File(files, "lunet-xim-bridge").absolutePath)
            // The KDE Plasma desktop starts through PlaySessionNative (component store), never this source.
            GuestSessionType.DESKTOP -> error("desktop: not an engineering guest source session")
        }
        val strings = arrayOf(
            context.applicationInfo.nativeLibraryDir,
            File(files, sessionType.rootfsDir).path,
            File(files, "guest/run").path,
            File(context.cacheDir, "guest-tmp").path,
            bundle.path,
            sha,
            sessionType.code,
        ) + guest
        GuestDns.publish(context)
        handle = NativeBridge.startSession(surface, strings)
        running = true
        pump = Thread({ pumpLoop(handle) }, "lunet-guest-audio").also { it.start() }
    }

    val status: String get() = handle.takeIf { it != 0L }?.let(NativeBridge::sessionStatus) ?: "no session"

    override fun inputPermissions(): Int =
        if (inputReady()) INPUT_PERMISSION_KNOWN or GAMEPAD or POINTER or KEYBOARD or SCROLL else 0
    override fun inputReady(): Boolean = running && handle != 0L
    override fun movePointer(x: Int, y: Int) {
        NativeBridge.movePointer(handle, x, y)
    }
    override fun scrollPointer(x: Int, y: Int) = NativeBridge.scrollPointer(handle, x, y)
    override fun pointerButton(right: Boolean, pressed: Boolean) =
        NativeBridge.mouseButton(handle, if (right) 1 else 0, if (pressed) 0 else 1)
    override fun pointerClick(right: Boolean) = NativeBridge.mouseButton(handle, if (right) 1 else 0, 2)
    override fun releasePointer() {
        if (!inputReady()) return
        NativeBridge.mouseButton(handle, 0, 1); NativeBridge.mouseButton(handle, 1, 1)
    }
    override fun keyboardKey(key: RemoteKey, pressed: Boolean, modifiers: Int) =
        NativeBridge.keyboardKey(handle, key.scanCode, key.extended, pressed, modifiers)
    override fun gamepadButton(button: Int, pressed: Boolean) = NativeBridge.gamepadButton(handle, button, pressed)
    override fun gamepadAxis(axis: Int, value: Int) = NativeBridge.gamepadAxis(handle, axis, value)
    private fun pumpLoop(session: Long) {
        val track = AudioTrack.Builder()
            .setAudioAttributes(AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_GAME)
                .setContentType(AudioAttributes.CONTENT_TYPE_MUSIC).build())
            .setAudioFormat(AudioFormat.Builder().setSampleRate(SAMPLE_RATE)
                .setEncoding(AudioFormat.ENCODING_PCM_16BIT)
                .setChannelMask(AudioFormat.CHANNEL_OUT_STEREO).build())
            .setTransferMode(AudioTrack.MODE_STREAM)
            .build()
        track.play()
        try {
            while (running) {
                if (NativeBridge.sessionRoute(session) != GpuCapabilityProbe.ROUTE_LOCAL) {
                    val reason = NativeBridge.sessionStatus(session)
                    running = false
                    onFallback(reason)
                    break
                }
                val pcm = NativeBridge.pollPcmFrame(session, PCM_FRAMES_PER_POLL)
                if (pcm != null) track.write(pcm, 0, pcm.size) else Thread.sleep(5)
            }
        } catch (_: InterruptedException) {
            Thread.currentThread().interrupt()
        } finally {
            track.stop(); track.release()
        }
    }

    override fun close() {
        running = false
        pump?.interrupt(); pump?.join(); pump = null
        if (handle != 0L) NativeBridge.stopSession(handle)
        handle = 0L
    }

    companion object {
        private const val SAMPLE_RATE = 48_000
        private const val PCM_FRAMES_PER_POLL = 960
        private const val GAMEPAD = 1
        private const val POINTER = 2
        private const val KEYBOARD = 4
        private const val SCROLL = 32
    }
}
