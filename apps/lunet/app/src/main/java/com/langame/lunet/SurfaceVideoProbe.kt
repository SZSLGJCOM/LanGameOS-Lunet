package com.langame.lunet

import android.content.Context
import android.media.MediaCodec
import android.media.MediaExtractor
import android.media.MediaFormat
import android.net.Uri
import android.os.Build
import android.os.Handler
import android.os.HandlerThread
import android.view.Surface
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicReference

/** One owner per active Surface; close only cancels, and the Activity owns bounded destruction handoff. */
internal class SurfaceVideoProbe(private val context: Context, private val surface: Surface,
    private val executor: SurfacePlaybackWorker,
    private val report: (String) -> Unit) : AutoCloseable {
    private val cancelled = AtomicBoolean(false)

    fun start(uri: Uri) {
        val accepted = executor.execute {
            if (cancelled.get()) return@execute
            val extractor = MediaExtractor()
            var codec: MediaCodec? = null
            val callbacks = HandlerThread("lunet-render-events").apply { start() }
            try {
                extractor.setDataSource(context, uri, null)
                val track = (0 until extractor.trackCount).firstOrNull {
                    extractor.getTrackFormat(it).getString(MediaFormat.KEY_MIME)?.startsWith("video/") == true
                } ?: error(uiText(R.string.video_no_track))
                extractor.selectTrack(track)
                val format = extractor.getTrackFormat(track)
                val target = VideoTarget.from(format)
                if (Build.VERSION.SDK_INT >= 30) surface.setFrameRate(target.fps.toFloat(), Surface.FRAME_RATE_COMPATIBILITY_FIXED_SOURCE)
                val rendered = AtomicInteger()
                val preparedDetails = AtomicReference("")
                val sdr = supportsSdrProbe(format)
                val prepared = prepareSurfaceDecoder(target, surface, Handler(callbacks.looper), cancelled::get,
                    format = { extractor.getTrackFormat(track) }, frameRendered = { decoder, _, _ ->
                    if (!cancelled.get() && rendered.incrementAndGet() == 1) {
                        val admitted = sdr && NativeBridge.acceptSurfaceProbe(target.mime,
                            target.width, target.height, target.numerator, target.denominator,
                            decoder.kind == SurfaceDecoderKind.HARDWARE, rendered.get())
                        val admission = when {
                            admitted -> uiText(R.string.video_first_frame_verified)
                            decoder.kind != SurfaceDecoderKind.HARDWARE -> uiText(R.string.video_excluded, decoder.kind.label)
                            else -> uiText(R.string.video_sdr_unverified)
                        }
                        report("$admission\n${target.label}\n${decoder.name}" + preparedDetails.get())
                    }
                })
                val configuredCodec = prepared.decoder
                codec = configuredCodec
                val decoder = prepared.candidate
                preparedDetails.set("\n${prepared.lowLatencyDetails(target)}" + prepared.rejectionDetails())
                report(uiText(R.string.video_verifying, target.label, decoder.name, decoder.kind.label) + preparedDetails.get())
                decode(extractor, configuredCodec, rendered)
                if (!cancelled.get()) report(uiText(R.string.video_verified, rendered.get(), target.label, decoder.name, decoder.kind.label) + preparedDetails.get())
            } catch (failure: Exception) {
                if (failure is SurfaceOwnershipFailure) executor.quarantine(failure)
                if (!cancelled.get()) report(uiText(R.string.video_verify_failed, failure.message ?: failure.javaClass.simpleName))
            } finally {
                cancelled.set(true)
                executor.releaseResource(uiText(R.string.video_decoder)) { codec?.release() }
                executor.releaseResource(uiText(R.string.video_media_reader)) { extractor.release() }
                executor.releaseResource(uiText(R.string.video_callback_thread)) {
                    callbacks.quitSafely()
                    callbacks.join(1_000)
                    check(!callbacks.isAlive) { uiText(R.string.video_callback_timeout) }
                }
            }
        }
        if (!accepted) report(uiText(R.string.video_probe_release_failed, executor.failure()?.message ?: uiText(R.string.video_worker_closed)))
    }

    private fun decode(extractor: MediaExtractor, codec: MediaCodec, rendered: AtomicInteger) {
        val info = MediaCodec.BufferInfo()
        var inputEnded = false
        var outputEnded = false
        var originPts = -1L
        var originNanos = 0L
        val started = System.nanoTime()
        while (!cancelled.get() && !outputEnded) {
            check(surface.isValid) { uiText(R.string.video_surface_invalid) }
            check(System.nanoTime() - started < 30_000_000_000L) { uiText(R.string.video_timeout) }
            if (!inputEnded) {
                val index = codec.dequeueInputBuffer(2_000)
                if (index >= 0) {
                    val input = requireNotNull(codec.getInputBuffer(index))
                    val bytes = extractor.readSampleData(input, 0)
                    if (bytes < 0) {
                        codec.queueInputBuffer(index, 0, 0, 0, MediaCodec.BUFFER_FLAG_END_OF_STREAM)
                        inputEnded = true
                    } else {
                        require(bytes <= input.capacity()) { uiText(R.string.video_input_too_large) }
                        codec.queueInputBuffer(index, 0, bytes, extractor.sampleTime, 0)
                        extractor.advance()
                    }
                }
            }
            val index = codec.dequeueOutputBuffer(info, 2_000)
            if (cancelled.get()) break
            if (index >= 0) {
                outputEnded = info.flags and MediaCodec.BUFFER_FLAG_END_OF_STREAM != 0
                if (!outputEnded) {
                    if (originPts < 0) {
                        originPts = info.presentationTimeUs
                        originNanos = System.nanoTime()
                    }
                    codec.releaseOutputBuffer(index, originNanos + (info.presentationTimeUs - originPts) * 1_000)
                } else codec.releaseOutputBuffer(index, false)
            }
            check(rendered.get() > 0 || System.nanoTime() - started < 5_000_000_000L) { uiText(R.string.video_surface_timeout) }
        }
        if (!cancelled.get()) {
            check(rendered.get() > 0) { uiText(R.string.video_missing_presentation) }
        }
    }

    override fun close() { cancelled.set(true) }
}
