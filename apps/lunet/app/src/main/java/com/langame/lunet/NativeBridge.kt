package com.langame.lunet

/** Compressed media and control cross JNI; decoded pixels remain in Surface. */
object NativeBridge {
    init { System.loadLibrary("lunet_core") }
    @JvmStatic external fun nearbyControl(request: ByteArray): ByteArray
    @JvmStatic external fun inputPermissions(handle: Long): Int
    @JvmStatic external fun requestVideoRecovery(handle: Long)
    /** Called by the EGL owner after window creation; tags encoded SDR output without copying pixels. */
    @JvmStatic external fun configureEnhancementOutputSrgb(surface: android.view.Surface): Int

    @JvmStatic external fun acceptSurfaceProbe(
        mime: String, width: Int, height: Int, numerator: Int, denominator: Int,
        hardware: Boolean, renderedFrames: Int,
    ): Boolean
    @JvmStatic external fun pollVideoFrame(handle: Long): CompressedFrame?
    @JvmStatic external fun pollAudioFrame(handle: Long): CompressedAudioFrame?
    @JvmStatic external fun recordAudioPlayback(handle: Long, counts: LongArray)
    @JvmStatic external fun surfaceFrameRendered(handle: Long, generation: Long, presentationTimeUs: Long, renderTimeNanos: Long): Boolean
    @JvmStatic external fun recordVideoSubmitted(handle: Long, generation: Long)
    @JvmStatic external fun recordVideoDecoded(handle: Long, generation: Long, presentationTimeUs: Long, width: Int, height: Int, completionTimeNanos: Long)
    @JvmStatic external fun recordVideoDecoderFault(handle: Long, generation: Long)
    @JvmStatic external fun recordVideoPresentationDrop(handle: Long, generation: Long, presentationTimeUs: Long)
    @JvmStatic external fun gameplayFeedbackStatus(handle: Long): String
    @JvmStatic external fun inputReady(handle: Long): Boolean
    @JvmStatic external fun movePointer(handle: Long, deltaX: Int, deltaY: Int): Long
    /** Local guests use output pixels. Streams use the captured display normalized to 0..65535. */
    @JvmStatic external fun movePointerAbsolute(handle: Long, x: Int, y: Int): Long
    @JvmStatic external fun scrollPointer(handle: Long, deltaX: Int, deltaY: Int)
    @JvmStatic external fun mouseButton(handle: Long, button: Int, state: Int)
    @JvmStatic external fun releasePointer(handle: Long)
    @JvmStatic external fun keyboardKey(handle: Long, scanCode: Int, extended: Boolean, pressed: Boolean, modifiers: Int)
    @JvmStatic external fun commitText(handle: Long, text: String)
    @JvmStatic external fun setGuestFormInput(handle: Long, enabled: Boolean)
    @JvmStatic external fun setGuestPreedit(handle: Long, text: String)
    @JvmStatic external fun finishGuestComposition(handle: Long)
    @JvmStatic external fun deleteSurroundingTextInCodePoints(handle: Long, beforeLength: Int, afterLength: Int)
    @JvmStatic external fun moveGuestTextCursor(handle: Long, steps: Int)
    @JvmStatic external fun beginGuestTextBatch(handle: Long)
    @JvmStatic external fun endGuestTextBatch(handle: Long)
    @JvmStatic external fun editorEnter(handle: Long)
    @JvmStatic external fun readClipboard(handle: Long): String
    @JvmStatic external fun writeClipboard(handle: Long, text: String)
    @JvmStatic external fun gamepadButton(handle: Long, button: Int, pressed: Boolean)
    @JvmStatic external fun gamepadAxis(handle: Long, axis: Int, value: Int)
    @JvmStatic external fun pollGamepadRumble(handle: Long): Int
    /** [active count, Surface callbacks, admission (0 pending/1 hardware/2 software/3 emulator), decoded audio frames, played audio frames, nonzero audio samples]. */
    @JvmStatic external fun nearbySnapshot(): LongArray

    /** APK nativeLibraryDir; required before route so Verified Android ICD SHA can be hashed. */
    @JvmStatic external fun setNativeLibraryDir(path: String)
    /** Component store root (`files/components`); used to inspect the guest glibc Turnip ICD. */
    @JvmStatic external fun setComponentStoreDir(path: String)
    /** [route, support, Vulkan available] from one native sample. */
    @JvmStatic external fun gpuRouteSnapshot(glRenderer: String?, streamAvailable: Boolean, localReady: Boolean, preference: Int, devTier: String?): IntArray
    /** Last assemble field dump: mali0/turnip_probe/kgsl/identity/LocalSupport/NoLocal. */
    @JvmStatic external fun gpuProbeExplain(): String
    /** [nativeLibraryDir, rootfs dir, runtime dir, tmp dir, rootfs bundle, bundle SHA-256, argv...]. */
    @JvmStatic external fun startSession(surface: android.view.Surface, strings: Array<String>): Long
    /** DNS servers of the active network for the next guest session's /etc/resolv.conf. */
    @JvmStatic external fun setGuestDns(servers: Array<String>)
    @JvmStatic external fun sessionRoute(handle: Long): Int
    @JvmStatic external fun sessionStatus(handle: Long): String
    /** Interleaved 16-bit 48 kHz stereo PCM from the guest, or null when none is queued. */
    @JvmStatic external fun pollPcmFrame(handle: Long, maxFrames: Int): ByteArray?
    @JvmStatic external fun stopSession(handle: Long)
    /** Next unused XIM IC focus event for this handle, or empty. */
    @JvmStatic external fun pollXimFocus(handle: Long): String
}

data class CompressedFrame(val payload: ByteArray, val decoderConfig: ByteArray,
    val timestampUs: Long, val keyFrame: Boolean, val configurationGeneration: Long,
    val mime: String, val width: Int, val height: Int, val durationUs: Long, val mediaProfile: String,
    /** A host source-timeline fact; platform decoder recovery remains its own policy. */
    val sourceDiscontinuity: Boolean = false)

data class CompressedAudioFrame(val payload: ByteArray, val timestampUs: Long, val discontinuity: Boolean)
