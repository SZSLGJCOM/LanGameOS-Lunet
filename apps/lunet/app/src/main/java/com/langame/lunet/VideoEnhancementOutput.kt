package com.langame.lunet

import android.media.MediaCodec
import android.os.Handler
import android.view.Surface

/** One playback worker owns this optional display pass. Decoder replacement always releases
 * its producer before retiring the EGL consumer. A display fault disables the pass for this
 * connection; it does not classify or penalize a decoder. */
internal class VideoEnhancementOutput(private val output: Surface, private val mode: VideoEnhancement,
    private val callbacks: Handler, private val cancelled: () -> Boolean) : AutoCloseable {
    private var renderer: EnhancedVideoSurface? = null
    private var disabledReason: String? = null
    var details = uiText(R.string.video_native_output)
        private set
    val enhanced: Boolean get() = renderer != null
    val decoderSurface: Surface get() = renderer?.decoderSurface ?: output
    val submittedFrames: Long get() = renderer?.submittedFrames ?: 0L
    val lastSubmittedTimestampNanos: Long? get() = renderer?.lastSubmittedTimestampNanos
    val lastSubmittedDataSpace: Int? get() = renderer?.lastSubmittedDataSpace

    /** The caller has released any prior decoder before reconfiguring its consumer. */
    fun prepare(target: VideoTarget) {
        close()
        details = when {
            target.hdr -> uiText(R.string.video_hdr_output)
            disabledReason != null -> uiText(R.string.video_disabled, disabledReason)
            else -> uiText(R.string.video_native_output)
        }
        if (mode.enabledFor(target) && disabledReason == null) {
            try {
                renderer = EnhancedVideoSurface.create(output, target, mode, callbacks)
                details = uiText(R.string.video_enabled)
            } catch (failure: Exception) {
                if (failure is SurfaceOwnershipFailure) throw failure
                details = uiText(R.string.video_sharpen_unavailable, failure.message ?: failure.javaClass.simpleName)
                LunetDiagnostics.fault("lunet.enhancement", details, failure)
            }
        }
    }

    fun presentLatest(): Boolean = try { renderer?.presentLatest() == true }
    catch (failure: Exception) {
        if (cancelled() || !output.isValid || failure is SurfaceOwnershipFailure) throw failure
        throw VideoEnhancementFailure(failure)
    }

    fun disableAfterFailure(failure: VideoEnhancementFailure) {
        check(renderer != null && disabledReason == null) { uiText(R.string.video_recovery_limit) }
        disabledReason = requireNotNull(failure.message)
        LunetDiagnostics.fault("lunet.enhancement", "关闭空间锐化并恢复原生 Surface", failure)
    }

    /** Used by live decoder recovery and the real-codec fixture, with the same ownership order.
     * Preparation retains the session's required decoder kind and preferred canonical candidate. */
    fun replaceDecoder(previous: MediaCodec?, preferred: DecoderCandidate?,
        prepare: (DecoderCandidate?) -> PreparedDecoder<MediaCodec>): PreparedDecoder<MediaCodec> {
        try { previous?.release() } catch (failure: Exception) {
            throw SurfaceOwnershipFailure(uiText(R.string.video_decoder_release_failed), failure)
        }
        close()
        return prepare(preferred)
    }

    override fun close() {
        try { renderer?.close() } catch (failure: Exception) {
            throw SurfaceOwnershipFailure(uiText(R.string.video_surface_release_failed), failure)
        }
        renderer = null
    }
}
