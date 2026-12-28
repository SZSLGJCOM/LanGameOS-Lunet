package com.langame.lunet

import android.app.Instrumentation
import android.graphics.Bitmap
import android.graphics.Color
import android.media.MediaCodec
import android.media.MediaCodecList
import android.media.MediaExtractor
import android.opengl.EGL14
import android.os.Handler
import android.os.HandlerThread
import android.view.SurfaceHolder
import android.view.SurfaceView
import android.widget.FrameLayout
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import kotlin.math.abs

private data class DecodedSurfaceReceipt(val generation: Int, val mediaUs: Long, val renderedNanos: Long)

/** Actual H.264 encoder/decoder, shared display owner and real EGL state failure. No Canvas producer,
 * network session, audio device, physical scanout or real-device performance is claimed. */
internal fun verifyDecodedVideoEnhancement(instrumentation: Instrumentation, requestedDecoder: String?,
    expectNativeFallback: Boolean = false): String {
    val target = VideoTarget("video/avc", 320, 240, 30, 1)
    var encoder = ""
    val uri = generateSurfaceFixture(instrumentation.targetContext, target.mime, target) { encoder = it }
    val activity = try { launchProbeActivity(instrumentation) } catch (failure: Exception) {
        instrumentation.targetContext.contentResolver.delete(uri, null, null)
        throw failure
    }
    val callbacks = HandlerThread("lunet-decoded-enhancement").apply { start() }
    val handler = Handler(callbacks.looper)
    lateinit var container: FrameLayout
    val evidence = StringBuilder("Local H.264 fixture: encoder=$encoder; target=${target.label}\n")
    try {
        val requested = requestedDecoder?.let { name ->
            MediaCodecList(MediaCodecList.REGULAR_CODECS).codecInfos.singleOrNull { !it.isEncoder && it.name == name }
                ?: error("Requested fixture decoder is unavailable: $name")
        }
        instrumentation.onMainChecked("Create decoded enhancement stage") {
            container = FrameLayout(activity)
            activity.setContentView(container)
        }
        repeat(3) { cycle ->
            lateinit var view: SurfaceView
            val created = CountDownLatch(1)
            val destroyed = CountDownLatch(1)
            instrumentation.onMainChecked("Create real decoded output Surface") {
                view = SurfaceView(activity)
                view.holder.addCallback(object : SurfaceHolder.Callback {
                    override fun surfaceCreated(holder: SurfaceHolder) = Unit
                    override fun surfaceChanged(holder: SurfaceHolder, format: Int, width: Int, height: Int) { created.countDown() }
                    override fun surfaceDestroyed(holder: SurfaceHolder) { destroyed.countDown() }
                })
                container.addView(view, FrameLayout.LayoutParams(target.width, target.height))
            }
            check(created.await(5, TimeUnit.SECONDS))
            val display = VideoEnhancementOutput(view.holder.surface, VideoEnhancement.SHARPEN, handler) { false }
            val extractor = MediaExtractor()
            var codec: MediaCodec? = null
            var enhancedPixels: Bitmap? = null
            try {
                extractor.setDataSource(activity, uri, null)
                val track = (0 until extractor.trackCount).single { extractor.getTrackFormat(it).getString("mime") == target.mime }
                extractor.selectTrack(track)
                val feeder = DecodedEnhancementFrames(extractor)
                val receipts = CopyOnWriteArrayList<DecodedSurfaceReceipt>()
                val failures = SessionDecoderFailures()
                var generation = 0
                var requiredKind = requested?.let(::surfaceDecoderKind)
                fun prepare(preferred: DecoderCandidate?): PreparedDecoder<MediaCodec> {
                    display.prepare(target)
                    val currentGeneration = ++generation
                    return prepareSurfaceDecoder(target, display.decoderSurface, handler, { false },
                        format = { extractor.getTrackFormat(track) },
                        frameRendered = { _, pts, nanos -> receipts += DecodedSurfaceReceipt(currentGeneration, pts, nanos) },
                        failures = failures, requiredKind = requiredKind,
                        preferredCanonicalName = preferred?.canonicalName ?: requested?.canonicalName)
                }
                var prepared = prepare(null)
                codec = prepared.decoder
                if (requested != null) check(prepared.candidate.canonicalName == requested.canonicalName) {
                    "Requested decoder was not the configured decoder: ${prepared.candidate.name}"
                }
                requiredKind = prepared.candidate.kind
                if (expectNativeFallback) {
                    check(!display.enhanced && display.details.contains("已使用原生 Surface")) {
                        "Expected a real unsupported-capability fallback: ${display.details}"
                    }
                    val fallbackFrames = mutableListOf<Long>()
                    val clock = VideoPresentationClock(target.numerator, target.denominator)
                    repeat(8) { index ->
                        val (buffer, pts) = feeder.next(prepared.decoder)
                        val now = System.nanoTime()
                        val plan = clock.resolveLate(clock.plan(pts, now, null, now), false, now)
                        prepared.decoder.releaseOutputBuffer(buffer, plan.renderNanos)
                        awaitDecodedEnhancement("actual native frame after capability fallback") {
                            receipts.any { it.generation == 1 && it.mediaUs == pts && it.renderedNanos > 0 }
                        }
                        check(!display.presentLatest() && display.submittedFrames == 0L)
                        fallbackFrames += pts
                        if (index == 0) copyDecodedEnhancementPixels(view, handler).recycle()
                    }
                    check(failures.reason(prepared.candidate, target.decoderIdentity()) == null)
                    evidence.append("Native fallback cycle ${cycle + 1}: decoder=${prepared.candidate.name}; " +
                        "kind=${prepared.candidate.kind}; PTS=$fallbackFrames; reason=${display.details}; decoded pixels passed.\n")
                    return@repeat
                }
                check(display.enhanced) { "Real-codec fixture did not activate GLES: ${display.details}" }
                val originalCandidate = prepared.candidate
                val originalInput = display.decoderSurface
                var clock = VideoPresentationClock(target.numerator, target.denominator)
                val submitted = mutableListOf<Pair<Long, Long>>()
                val dataSpaces = mutableListOf<Int>()
                repeat(4) { index ->
                    val (buffer, pts) = feeder.next(prepared.decoder)
                    val now = System.nanoTime()
                    val plan = clock.resolveLate(clock.plan(pts, now, null, now), false, now)
                    prepared.decoder.releaseOutputBuffer(buffer, plan.renderNanos)
                    awaitDecodedEnhancement("real decoded frame enters GLES") { display.presentLatest() }
                    check(display.lastSubmittedTimestampNanos == plan.renderNanos) {
                        "Decoded Surface timestamp changed: expected ${plan.renderNanos}, actual ${display.lastSubmittedTimestampNanos}"
                    }
                    submitted += pts to plan.renderNanos
                    dataSpaces += checkNotNull(display.lastSubmittedDataSpace)
                    check(display.submittedFrames == (index + 1).toLong())
                    check(!display.presentLatest()) { "A decoded frame was submitted twice" }
                    if (index == 0) enhancedPixels = copyDecodedEnhancementPixels(view, handler)
                }
                awaitDecodedEnhancement("actual decoder callbacks for enhanced frames") {
                    submitted.all { (pts, _) -> receipts.any { it.generation == 1 && it.mediaUs == pts && it.renderedNanos > 0 } }
                }
                val (faultBuffer, faultPts) = feeder.next(prepared.decoder)
                val faultNow = System.nanoTime()
                val faultPlan = clock.resolveLate(clock.plan(faultPts, faultNow, null, faultNow), false, faultNow)
                // SurfaceTexture clears pending GL error flags while binding a decoded image,
                // so detach the real current context instead. updateTexImage must reject it;
                // the owned context/Surface remain alive for the normal release sequence.
                val eglDisplay = EGL14.eglGetCurrentDisplay()
                check(eglDisplay != EGL14.EGL_NO_DISPLAY)
                check(EGL14.eglMakeCurrent(eglDisplay, EGL14.EGL_NO_SURFACE, EGL14.EGL_NO_SURFACE, EGL14.EGL_NO_CONTEXT))
                check(EGL14.eglGetCurrentContext() == EGL14.EGL_NO_CONTEXT)
                prepared.decoder.releaseOutputBuffer(faultBuffer, faultPlan.renderNanos)
                var observedFault: VideoEnhancementFailure? = null
                awaitDecodedEnhancement("missing EGL context reaches production recovery boundary") {
                    try { display.presentLatest(); false }
                    catch (failure: VideoEnhancementFailure) { observedFault = failure; true }
                }
                val failure = checkNotNull(observedFault)
                check(failure.cause is IllegalStateException && display.submittedFrames == 4L && originalInput.isValid) {
                    "Missing EGL context did not fail before the next submission: $failure"
                }
                display.disableAfterFailure(failure)
                val retired = prepared.decoder
                codec = null // replacement owns release, including its failure path
                feeder.rewind()
                prepared = display.replaceDecoder(retired, originalCandidate, ::prepare)
                codec = prepared.decoder
                check(prepared.decoder !== retired && prepared.candidate.canonicalName == originalCandidate.canonicalName &&
                    prepared.candidate.kind == originalCandidate.kind) { "Recovery changed the admitted decoder" }
                check(!originalInput.isValid && !display.enhanced && display.decoderSurface === view.holder.surface)
                check(runCatching { retired.dequeueInputBuffer(0) }.exceptionOrNull() is IllegalStateException) {
                    "The old decoder was still usable after replacement"
                }
                check(failures.reason(originalCandidate, target.decoderIdentity()) == null) { "GL failure poisoned decoder selection" }
                clock = VideoPresentationClock(target.numerator, target.denominator)
                val recovered = mutableListOf<Long>()
                repeat(4) { index ->
                    val (buffer, pts) = feeder.next(prepared.decoder)
                    val now = System.nanoTime()
                    val plan = clock.resolveLate(clock.plan(pts, now, null, now), false, now)
                    prepared.decoder.releaseOutputBuffer(buffer, plan.renderNanos)
                    awaitDecodedEnhancement("native Surface frame after GL recovery") {
                        receipts.any { it.generation == 2 && it.mediaUs == pts && it.renderedNanos > 0 }
                    }
                    recovered += pts
                    check(!display.presentLatest() && display.submittedFrames == 0L)
                    if (index == 0) {
                        val direct = copyDecodedEnhancementPixels(view, handler)
                        try {
                            val enhanced = checkNotNull(enhancedPixels)
                            if (cycle == 0) {
                                val directory = checkNotNull(activity.getExternalFilesDir(null))
                                for ((name, bitmap) in listOf("lunet-decoded-enhanced.png" to enhanced, "lunet-decoded-recovered.png" to direct)) {
                                    directory.resolve(name).outputStream().use { check(bitmap.compress(Bitmap.CompressFormat.PNG, 100, it)) }
                                }
                            }
                            for (x in listOf(30, 180, 280)) {
                                val a = enhanced.getPixel(x, 120); val b = direct.getPixel(x, 120)
                                check(abs(Color.red(a) - Color.red(b)) <= 5 && abs(Color.green(a) - Color.green(b)) <= 5 &&
                                    abs(Color.blue(a) - Color.blue(b)) <= 5) {
                                    "Fallback changed decoded flat-field color at $x: enhanced=${Integer.toHexString(a)}, native=${Integer.toHexString(b)}"
                                }
                            }
                        } finally { direct.recycle() }
                    }
                }
                evidence.append("Cycle ${cycle + 1}: decoder=${originalCandidate.name}; kind=${originalCandidate.kind}; " +
                    "enhancedPTS=${submitted.map { it.first }}; exactSubmittedNanos=${submitted.map { it.second }}; " +
                    "latchedDataSpaces=$dataSpaces; output=GL_LINEAR framebuffer with native sRGB tag; " +
                    "recoveredPTS=$recovered; injectedEglFailure=${failure.cause?.message}; " +
                    "same-candidate native recovery and real decoded pixels passed.\n")
            } finally {
                try { codec?.release() } finally {
                    try { display.close() } finally {
                        extractor.release(); enhancedPixels?.recycle()
                        instrumentation.onMainChecked("Destroy decoded output Surface") { container.removeView(view) }
                        check(destroyed.await(5, TimeUnit.SECONDS))
                    }
                }
            }
        }
        return evidence.append(if (expectNativeFallback)
            "24 actual decoded native Surface callbacks and pixels across three output Surface lifecycles after real capability rejection passed. No enhanced rendering or runtime enhancement recovery claim.\n"
        else "Three real H.264 decode→GLES→Surface cycles, exact scheduled timestamp propagation, decoded pixels, missing EGL context→same admitted decoder/native Surface recovery, and Surface destruction/recreation passed. Local compressed-media integration only; no network session, audio clock, physical scanout or performance qualification.\n").toString()
    } finally {
        instrumentation.targetContext.contentResolver.delete(uri, null, null)
        callbacks.quitSafely(); callbacks.join(1_000)
        check(!callbacks.isAlive)
        instrumentation.onMainChecked("Close decoded enhancement fixture") { activity.finish() }
    }
}
