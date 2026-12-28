package com.langame.lunet

import android.content.Context
import android.media.MediaCodec
import android.media.MediaFormat
import android.os.Build
import android.os.Handler
import android.os.HandlerThread
import android.view.Surface
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicLong
import java.util.concurrent.atomic.AtomicReference
import org.json.JSONObject

internal class StreamVideoPlayer(private val context: Context, private val surface: Surface, private val worker: SurfacePlaybackWorker,
    private val requestRecovery: ((JSONObject) -> Unit)?,
    private val playbackDisplay: PlaybackDisplay,
    private val report: (message: String, details: String, failed: Boolean) -> Unit) : AutoCloseable, RemoteClipboardSession, DirectStreamInputTarget, StreamTextTarget {
    private var source: PlaybackSource? = null
    private val cancelled = AtomicBoolean()
    private val handle = AtomicLong()
    private val presented = AtomicReference<VideoTarget?>()
    @Volatile private var modeRecovery: VideoModeRecovery? = null
    private val timing = AtomicReference<PlaybackTimingSnapshot?>()
    private val activeTarget = AtomicReference<VideoTarget?>()
    internal fun currentTarget(): VideoTarget? = activeTarget.get()
    override fun sessionIdentity(): Long = handle.get()
    override fun readClipboard(generation: Long): String = NativeBridge.readClipboard(generation)
    override fun writeClipboard(generation: Long, text: String) = NativeBridge.writeClipboard(generation, text)

    internal fun timingSnapshot(): PlaybackTimingSnapshot? = timing.get()

    /** First-connect presentation guard (lead design 25s). After the first frame, the original 15s idle policy applies. Local guest playback does not use this class. */
    private val firstConnectStarted = System.nanoTime()
    private companion object {
        const val FIRST_CONNECT_WATCHDOG_NS = 25_000_000_000L
    }

    /** Queue-to-output time of this decoder; read by the streaming HUD. */
    private val decodeTimer = DecodeTimer()
    private val measurement = AtomicReference<StreamCheck?>()
    @Volatile private var decoderDescription: String? = null
    internal fun currentCheck(): StreamCheck? = measurement.get()
    internal val response = AtomicReference<StreamResponse?>()
    internal fun invalidateCheck() {
        measurement.set(null)
        response.set(null)
    }
    private fun sampling() = measurement.get()?.takeIf { it.report == null }

    internal fun startCheck(): StreamCheck? {
        val prior = measurement.get()
        if (prior != null && prior.report == null) return null
        val target = currentTarget() ?: return null
        val start = hudReading() ?: return null
        val next = StreamCheck(target, start, System.nanoTime(), decoderDescription)
        return next.takeIf { hasPresentedFrame() && target == currentTarget() && measurement.compareAndSet(prior, next) }
    }

    internal fun finishCheck(check: StreamCheck, bitrateBps: Long): Boolean {
        if (measurement.get() !== check) return false
        val end = hudReading()
        if (end == null || currentTarget() != check.target) {
            measurement.compareAndSet(check, null)
            return false
        }
        check.finish(end, System.nanoTime(), bitrateBps)
        return measurement.get() === check
    }

    private fun resetMeasurements() {
        invalidateCheck()
        decodeTimer.reset()
    }

    private fun outputReady(pts: Long) {
        val now = System.nanoTime()
        decodeTimer.decoded(pts, now)
        sampling()?.decoded(pts, now)
    }

    /** Receiver-side HUD sample of the running session; `null` before connect or after stop. */
    internal fun hudReading(): StreamHudReading? {
        val id = handle.get()
        if (cancelled.get() || id == 0L) return null
        return StreamHudLine.parse(StreamHudNative.snapshot(id), decodeTimer.reading())
    }

    internal fun presentedTarget(): VideoTarget? = if (cancelled.get()) null else presented.get()
    override fun hasPresentedFrame(): Boolean = presentedTarget() != null
    internal fun updateRecoveryPolicy(grant: NearbyGrant) = requireNotNull(modeRecovery).update(grant)
    internal fun requestKeyFrame() { val id = handle.get(); if (!cancelled.get() && id != 0L) NativeBridge.requestVideoRecovery(id) }

    override fun inputPermissions(): Int = handle.get().let { if (cancelled.get() || it == 0L) 0 else NativeBridge.inputPermissions(it) }
    override fun inputReady(): Boolean = handle.get().let { !cancelled.get() && it != 0L && NativeBridge.inputReady(it) }
    override fun movePointer(x: Int, y: Int) {
        NativeBridge.movePointer(handle.get(), x, y)
    }
    override fun movePointerAbsolute(x: Int, y: Int) {
        NativeBridge.movePointerAbsolute(handle.get(), x, y)
    }
    override fun scrollPointer(x: Int, y: Int) = NativeBridge.scrollPointer(handle.get(), x, y)
    override fun pointerButton(right: Boolean, pressed: Boolean) = NativeBridge.mouseButton(handle.get(), if (right) 1 else 0, if (pressed) 0 else 1)
    override fun pointerClick(right: Boolean) = NativeBridge.mouseButton(handle.get(), if (right) 1 else 0, 2)
    override fun releasePointer() { if (inputReady()) NativeBridge.releasePointer(handle.get()) }
    override fun keyboardKey(key: RemoteKey, pressed: Boolean, modifiers: Int) =
        NativeBridge.keyboardKey(handle.get(), key.scanCode, key.extended, pressed, modifiers)
    override fun gamepadButton(button: Int, pressed: Boolean) {
        val run = if (button == 0) response.get()?.takeIf { it.result == null } else null
        val sentAt = if (run != null) System.nanoTime() else 0L
        NativeBridge.gamepadButton(handle.get(), button, pressed)
        run?.button(pressed, sentAt)
    }
    override fun gamepadAxis(axis: Int, value: Int) = NativeBridge.gamepadAxis(handle.get(), axis, value)
    override fun commitText(text: String) = NativeBridge.commitText(handle.get(), text)

    private fun progress(message: String, details: String) = report(message, details, false)

    fun start(source: PlaybackSource) {
        this.source = source
        val accepted = worker.execute {
            if (cancelled.get()) return@execute
            var codec: MediaCodec? = null
            var audio: PlaybackAudioWorker? = null
            val rumble = HapticRumbleController(context)
            val wifi = PlaybackWifiRequest(context)
            val callbacks = HandlerThread("lunet-nearby-render").apply { start() }
            val videoOutput = VideoEnhancementOutput(surface, PlaybackPreferences(context).enhancement,
                Handler(callbacks.looper), cancelled::get)
            try {
                try {
                    android.os.Process.setThreadPriority(android.os.Process.THREAD_PRIORITY_DISPLAY)
                } catch (denied: SecurityException) {
                    LunetDiagnostics.event("lunet.decoder", "display priority unavailable")
                }
                var target = requireNotNull(source.target) { uiText(R.string.stream_quality_pending) }
                progress(uiText(R.string.stream_preparing), target.label)
                if (Build.VERSION.SDK_INT >= 30) surface.setFrameRate(target.fps.toFloat(), Surface.FRAME_RATE_COMPATIBILITY_FIXED_SOURCE)
                val frames = AtomicInteger()
                val callbackFence = Any()
                val decoderGeneration = AtomicInteger()
                val decoderFailures = SessionDecoderFailures()
                val decoderExperiences = DecoderExperienceStore(context)
                val decoderRecoveryPolicy = DecoderRecoveryPolicy()
                val outputProgress = DecoderOutputProgress()
                var configuredKind: SurfaceDecoderKind? = null
                var configurationGeneration = 0L
                var callbackConfiguration = AtomicLong()
                fun prepare(preferred: DecoderCandidate? = null): PreparedDecoder<MediaCodec> {
                    require(!target.yuv444) { uiText(R.string.stream_yuv444_unsupported) }
                    videoOutput.prepare(target)
                    val preparedEnhancement = videoOutput.enhanced
                    val preparedTarget = target
                    val currentGeneration = decoderGeneration.incrementAndGet()
                    // Each decoder retains its own wire generation, including delayed callbacks.
                    val wireGeneration = AtomicLong(configurationGeneration)
                    callbackConfiguration = wireGeneration
                    return prepareSurfaceDecoder(target, videoOutput.decoderSurface, Handler(callbacks.looper), cancelled::get,
                    format = { MediaFormat.createVideoFormat(target.mime, target.width, target.height).apply {
                        setInteger(MediaFormat.KEY_COLOR_STANDARD, if (target.hdr) MediaFormat.COLOR_STANDARD_BT2020 else MediaFormat.COLOR_STANDARD_BT709)
                        setInteger(MediaFormat.KEY_COLOR_RANGE, if (target.hdr) MediaFormat.COLOR_RANGE_FULL else MediaFormat.COLOR_RANGE_LIMITED)
                        setInteger(MediaFormat.KEY_COLOR_TRANSFER, if (target.hdr) MediaFormat.COLOR_TRANSFER_ST2084 else MediaFormat.COLOR_TRANSFER_SDR_VIDEO)
                        if (target.hdr && !target.yuv444) {
                            val hdrProfile = when (target.mime) {
                                "video/av01" -> android.media.MediaCodecInfo.CodecProfileLevel.AV1ProfileMain10
                                else -> android.media.MediaCodecInfo.CodecProfileLevel.HEVCProfileMain10
                            }
                            setInteger(MediaFormat.KEY_PROFILE, hdrProfile)
                        }
                    } }, frameRendered = { _, presentationTimeUs, renderTimeNanos ->
                    synchronized(callbackFence) {
                    val active = handle.get()
                    if (!cancelled.get() && active != 0L && decoderGeneration.get() == currentGeneration) {
                        // Keep the genuine decoder-Surface observation. A GLES swap is never
                        // fabricated as a MediaCodec callback or physical scanout receipt.
                        if (NativeBridge.surfaceFrameRendered(active, wireGeneration.get(), presentationTimeUs, renderTimeNanos)) {
                            sampling()?.rendered(presentationTimeUs, renderTimeNanos)
                            if (!preparedEnhancement) {
                                presented.set(preparedTarget)
                                frames.incrementAndGet()
                            }
                        }
                    }
                    }
                }, failures = decoderFailures, requiredKind = configuredKind,
                    experiences = decoderExperiences, preferredCanonicalName = preferred?.canonicalName).also {
                        decoderDescription = uiText(R.string.stream_decoder_info, it.candidate.name, it.candidate.kind.label, it.rung.label)
                    }
                }
                var prepared = prepare()
                codec = prepared.decoder
                var decoder = prepared.candidate
                var confirmedDecoder: PreparedDecoder<MediaCodec>? = null
                fun <T> codecOperation(operation: () -> T): T = retryTransientDecoderOperation(
                    cancelled = cancelled::get,
                    transient = { it is MediaCodec.CodecException && it.isTransient &&
                        it.errorCode != MediaCodec.CodecException.ERROR_RECLAIMED },
                    waitMillis = Thread::sleep,
                    observed = { decoderExperiences.failure(decoder, target, DecoderFailureClass.TRANSIENT,
                        (it as MediaCodec.CodecException).diagnosticInfo) }, operation = operation)
                fun decodedOutput() {
                    // The first real output settles this decoder's rung; later sessions start there.
                    if (confirmedDecoder !== prepared) {
                        confirmedDecoder = prepared
                        decoderExperiences.lowLatencyRungConfirmed(decoder, target, prepared.rung)
                    }
                    if (outputProgress.decoded(System.nanoTime())) decoderExperiences.sustainedOutput(decoder, target)
                }
                val decoderKind = decoder.kind
                configuredKind = decoderKind
                activeTarget.set(target)
                if (source.audioEnabled) {
                    audio = PlaybackAudioWorker(context) { session -> !cancelled.get() && handle.get() == session }
                    audio.prepare()
                }
                if (cancelled.get()) return@execute
                // MediaCodec is executing before the authorized host can send its
                // first IDR; cold decoder preparation cannot saturate ingress.
                wifi.acquire()
                if (cancelled.get()) return@execute
                val receiverCapabilities = source.admittedVideoCapabilities(
                    receiverSupportsExactTarget(context, target, prepared.decoder.codecInfo)) {
                    probeReceiverVideo(context, it).actual()
                }
                val id = source.connectConfiguredDecoder(decoderKind, receiverCapabilities?.toString().orEmpty())
                val videoModeRecovery = if (receiverCapabilities != null && requestRecovery != null)
                    VideoModeRecovery(receiverCapabilities, source.bitrateBps, requestRecovery) else null
                modeRecovery = videoModeRecovery
                handle.set(id)
                audio?.start(id)
                val feedback = PlaybackFeedback(id)
                var presentationClock = VideoPresentationClock(target.numerator, target.denominator)
                val info = MediaCodec.BufferInfo()
                var pending: CompressedFrame? = null
                var pendingOutput = -1
                var outputMediaUs = 0L
                var outputDequeuedNanos = 0L
                var configurationSent = false
                var reportedAt = 0L
                val idle = PlaybackIdleWatchdog(System.nanoTime())
                val decodeLiveness = VideoDecodeLiveness()
                val recovery = DecoderRecoveryBudget()
                var recoveryFrames = -1
                while (!cancelled.get()) {
                    check(surface.isValid) { uiText(R.string.stream_surface_invalid) }
                    val now = System.nanoTime()
                    audio?.checkFailure()
                    val recoveryChanged = idle.observeRecovery(source.isRecovering(id), now)
                    if (recoveryChanged) {
                        decodeLiveness.reset()
                        outputProgress.reset()
                        if (idle.recovering) {
                            audio?.suspendForTransport()
                            synchronized(callbackFence) { decoderGeneration.incrementAndGet(); presented.set(null) }
                            val previousCodec = codec; codec = null
                            try { previousCodec?.release() } catch (failure: Exception) {
                                throw SurfaceOwnershipFailure(uiText(R.string.stream_release_during_recovery), failure)
                            }
                            pending = null; pendingOutput = -1; configurationSent = false
                            resetMeasurements()
                            recovery.transportInterrupted()
                        } else audio?.resumeAfterTransport()
                    }
                    // Shared join/replace waits for the new Surface proof before recovery ends.
                    // Keep decoding its fresh generation while the old audio path is suspended.
                    if (!idle.recovering) {
                        rumble.applyPacked(NativeBridge.pollGamepadRumble(id))
                    }
                    try {
                    if (codec == null) {
                        pending = NativeBridge.pollVideoFrame(id)
                        if (pending == null || pending?.configurationGeneration == configurationGeneration) {
                            pending = null
                            if (now - reportedAt > 500_000_000L) {
                                val connectionStatus = streamStatus(source.status(id))
                                val stage = if (idle.recovering) R.string.stream_reconnecting_room else R.string.stream_waiting_picture
                                progress(uiText(stage), connectionStatus)
                                reportedAt = now
                            }
                            check(idle.recovering || now - idle.receivedAt < PlaybackIdleWatchdog.TIMEOUT) { uiText(R.string.stream_recovery_timeout) }
                            Thread.sleep(1); continue
                        }
                    }
                    var activeCodec = codec
                    if (now - reportedAt > 500_000_000) {
                        timing.set(PlaybackTimingSnapshot(now, presentationClock.scheduled, presentationClock.dropped,
                            presentationClock.latePresented, presentationClock.audioScheduled, presentationClock.audioOutOfRange, presentationClock.resets,
                            presentationClock.lastAudioSkewMicros, presentationClock.maximumWaitMicros, audio?.clockSnapshot(now)))
                        audio?.let { NativeBridge.recordAudioPlayback(id, it.playbackCounters()) }
                        val connectionStatus = streamStatus(source.status(id))
                        val presentation = if (frames.get() == 0) uiText(R.string.stream_waiting_first_frame) else
                            decoderKind.label
                        val connectedLabel = if (idle.recovering) uiText(R.string.stream_reconnecting_room) else if (audio != null && frames.get() > 0) {
                            if (audio.playedFrames() > 0) uiText(R.string.stream_audio_video_connected) else uiText(R.string.stream_waiting_for_audio)
                        } else connectionStatus
                        progress("$connectedLabel\n${target.label}\n$presentation",
                            uiText(R.string.stream_playback_info, target.label, frames.get(), decoderKind.label,
                                decoder.name, prepared.lowLatencyDetails(target)) + prepared.rejectionDetails() +
                                (audio?.let { "\n${it.details()}\n${it.clockDetails(now)}" } ?: "") +
                                "\n${videoOutput.details}" + (if (videoOutput.enhanced) uiText(R.string.stream_enhanced_submissions, videoOutput.submittedFrames) else "") +
                                "\n${presentationClock.details()}\n${wifi.details()}\n${NativeBridge.gameplayFeedbackStatus(id)}")
                        reportedAt = now
                    }
                    if (pending == null) pending = NativeBridge.pollVideoFrame(id)
                    val frame = pending
                    var queuedInput = false
                    if (frame != null) {
                        if (frame.configurationGeneration != configurationGeneration) {
                            idle.beginPresentation(now)
                            decodeLiveness.reset()
                            outputProgress.reset()
                            check(frame.keyFrame && frame.decoderConfig.isNotEmpty()) { uiText(R.string.stream_mode_data_missing) }
                            val nextTarget = target.forStreamConfiguration(frame, receiverCapabilities != null)
                            if (codec == null || configurationGeneration != 0L || nextTarget != target) {
                                synchronized(callbackFence) { decoderGeneration.incrementAndGet(); presented.set(null) }
                                val previousCodec = codec; codec = null
                                try { previousCodec?.release() } catch (failure: Exception) {
                                    throw SurfaceOwnershipFailure(uiText(R.string.stream_release_during_switch), failure)
                                }
                                target = nextTarget
                                try {
                                    prepared = prepare(); codec = prepared.decoder; decoder = prepared.candidate
                                } catch (failure: Exception) {
                                    if (failure is SurfaceOwnershipFailure || cancelled.get() ||
                                        videoModeRecovery?.request(target, true, now) != true) throw failure
                                    NativeBridge.recordVideoDecoderFault(id, frame.configurationGeneration)
                                    configurationGeneration = frame.configurationGeneration
                                    pending = null; pendingOutput = -1; configurationSent = false
                                    idle.receivedAt = System.nanoTime()
                                    progress(uiText(R.string.stream_renegotiating), uiText(R.string.stream_trying_format))
                                    continue
                                }
                                activeCodec = prepared.decoder
                                pendingOutput = -1; configurationSent = false
                                presentationClock = VideoPresentationClock(target.numerator, target.denominator)
                                if (Build.VERSION.SDK_INT >= 30) surface.setFrameRate(target.fps.toFloat(), Surface.FRAME_RATE_COMPATIBILITY_FIXED_SOURCE)
                            }
                            configurationGeneration = frame.configurationGeneration
                            callbackConfiguration.set(configurationGeneration)
                            feedback.beginConfiguration(configurationGeneration)
                            resetMeasurements()
                            activeTarget.set(target)
                        }
                        val inputCodec = requireNotNull(activeCodec)
                        // Drain output first when the decoder has run out of input slots.
                        val index = codecOperation { inputCodec.dequeueInputBuffer(if (pendingOutput >= 0) 1_000L else 0L) }
                        if (index >= 0) {
                            val input = requireNotNull(codecOperation { inputCodec.getInputBuffer(index) })
                            val isConfig = !configurationSent && frame.decoderConfig.isNotEmpty()
                            val data = if (isConfig) frame.decoderConfig else frame.payload
                            require(data.size <= input.capacity()) { uiText(R.string.stream_frame_too_large) }
                            input.put(data)
                            codecOperation { inputCodec.queueInputBuffer(index, 0, data.size, frame.timestampUs,
                                if (isConfig) MediaCodec.BUFFER_FLAG_CODEC_CONFIG else 0) }
                            queuedInput = true
                            configurationSent = true
                            if (!isConfig) {
                                val submitted = System.nanoTime()
                                decodeTimer.submitted(frame.timestampUs, submitted)
                                sampling()?.submitted(frame.timestampUs, submitted)
                                NativeBridge.recordVideoSubmitted(id, configurationGeneration)
                                decodeLiveness.submitted(now)
                                idle.receivedAt = now
                                pending = null
                            }
                        } else if (now - idle.receivedAt > 2_000_000_000L && videoModeRecovery?.request(target, false, now) == true) {
                            progress(uiText(R.string.stream_lowering_load), uiText(R.string.stream_lowering_quality))
                        }
                    }
                    val outputCodec = requireNotNull(activeCodec)
                    val output = if (pendingOutput < 0) codecOperation {
                        outputCodec.dequeueOutputBuffer(info, if (queuedInput) 0L else 2_000L)
                    } else MediaCodec.INFO_TRY_AGAIN_LATER
                    if (cancelled.get()) break
                    if (output >= 0) {
                        codecOperation { feedback.decoded(outputCodec, output, info) }
                        if (info.flags and (MediaCodec.BUFFER_FLAG_CODEC_CONFIG or MediaCodec.BUFFER_FLAG_END_OF_STREAM) != 0) {
                            codecOperation { outputCodec.releaseOutputBuffer(output, false) }
                        } else {
                            outputReady(info.presentationTimeUs)
                            decodeLiveness.decoded()
                            decodedOutput()
                            pendingOutput = output; outputMediaUs = info.presentationTimeUs
                            outputDequeuedNanos = System.nanoTime()
                        }
                    } else if (output == MediaCodec.INFO_OUTPUT_FORMAT_CHANGED) {
                        feedback.outputFormatChanged(codecOperation { outputCodec.outputFormat })
                    }
                    if (pendingOutput >= 0) {
                        val scheduleNow = System.nanoTime()
                        var plan = presentationClock.plan(outputMediaUs, outputDequeuedNanos,
                            audio?.presentationTimeNanos(scheduleNow), scheduleNow)
                        var replacement = -1
                        var replacementMediaUs = 0L
                        if (plan.drop) {
                            // One nonblocking lookahead, never a decoded-frame queue.
                            // Dropping every late live frame would otherwise starve
                            // presentation when audio consistently leads the video path.
                            val next = codecOperation { outputCodec.dequeueOutputBuffer(info, 0) }
                            if (next >= 0) {
                                codecOperation { feedback.decoded(outputCodec, next, info) }
                                if (info.flags and (MediaCodec.BUFFER_FLAG_CODEC_CONFIG or MediaCodec.BUFFER_FLAG_END_OF_STREAM) != 0) {
                                    codecOperation { outputCodec.releaseOutputBuffer(next, false) }
                                } else {
                                    outputReady(info.presentationTimeUs)
                                    decodeLiveness.decoded()
                                    decodedOutput()
                                    replacement = next; replacementMediaUs = info.presentationTimeUs
                                }
                            } else if (next == MediaCodec.INFO_OUTPUT_FORMAT_CHANGED) feedback.outputFormatChanged(codecOperation { outputCodec.outputFormat })
                            plan = presentationClock.resolveLate(plan, replacement >= 0 && replacementMediaUs > outputMediaUs, scheduleNow)
                        }
                        val lead = if (videoOutput.enhanced) presentationClock.releaseLeadNanos
                        else playbackDisplay.releaseLead(scheduleNow, presentationClock.releaseLeadNanos)
                        if (plan.drop || plan.renderNanos - scheduleNow <= lead) {
                            if (plan.drop) {
                                codecOperation { outputCodec.releaseOutputBuffer(pendingOutput, false) }
                                NativeBridge.recordVideoPresentationDrop(id, configurationGeneration, outputMediaUs)
                                sampling()?.discarded(outputMediaUs)
                            } else {
                                val timestamp = if (videoOutput.enhanced || plan.latePresentation) plan.renderNanos
                                else playbackDisplay.timestamp(plan.renderNanos, scheduleNow, presentationClock.framePeriodNanos)
                                codecOperation { outputCodec.releaseOutputBuffer(pendingOutput, timestamp) }
                            }
                            presentationClock.record(plan, outputDequeuedNanos, scheduleNow)
                            pendingOutput = replacement
                            if (replacement >= 0) { outputMediaUs = replacementMediaUs; outputDequeuedNanos = scheduleNow }
                        } else if (frame == null) {
                            // Keep polling for input and cancellation while one output is held.
                            val remaining = plan.renderNanos - lead - System.nanoTime()
                            if (remaining > 0) java.util.concurrent.locks.LockSupport.parkNanos(minOf(remaining, 1_000_000L))
                        }
                    }
                    if (videoOutput.presentLatest()) {
                        presented.set(target)
                        frames.incrementAndGet()
                    }
                    if (recoveryFrames >= 0 && frames.get() > recoveryFrames) { recovery.presented(); recoveryFrames = -1 }
                    check(!recovery.expired(now)) { uiText(R.string.stream_no_frame_after_recovery) }
                    decodeLiveness.checkProgress(now)
                    if (frames.get() > 0) {
                        // A new configuration or a replacement decoder has its own presentation
                        // deadline, even minutes after the first connection's watchdog expired.
                        idle.failure(now, hasPresentedFrame())?.let { error(it) }
                    } else if (now - firstConnectStarted >= FIRST_CONNECT_WATCHDOG_NS) {
                        error(uiText(R.string.stream_startup_timeout))
                    }
                    } catch (failure: Exception) {
                        val diagnostic = when (failure) {
                            is MediaCodec.CodecException -> failure.diagnosticInfo
                            is VideoDecodeStall -> requireNotNull(failure.message)
                            is VideoEnhancementFailure -> requireNotNull(failure.message)
                            else -> throw failure
                        }
                        if (cancelled.get()) break
                        val stalledRung = if (failure is VideoDecodeStall) decoder.nextLowLatencyRung(prepared.rung) else null
                        val reuseCandidate = if (failure is VideoEnhancementFailure) {
                            // Only one attempt per connection; ordinary codec recovery cannot
                            // re-enable the failing optional pass or taint decoder experience.
                            videoOutput.disableAfterFailure(failure)
                            true
                        } else {
                            val failureClass = if (failure is MediaCodec.CodecException)
                                classifyDecoderFailure(failure.isTransient, failure.isRecoverable,
                                    failure.errorCode == MediaCodec.CodecException.ERROR_RECLAIMED)
                                else DecoderFailureClass.NO_OUTPUT
                            // A silent low-latency rung rejects that rung before its decoder.
                            val reuse = if (stalledRung != null) {
                                decoderExperiences.lowLatencyRungFailed(decoder, target, prepared.rung, failureClass, diagnostic)
                                true
                            } else {
                                decoderExperiences.failure(decoder, target, failureClass, diagnostic)
                                decoderRecoveryPolicy.reuseCandidate(decoderExperiences.key(decoder, target), failureClass)
                            }
                            NativeBridge.recordVideoDecoderFault(id, configurationGeneration)
                            if (!reuse) decoderFailures.reject(decoder, diagnostic, target.decoderIdentity())
                            reuse
                        }
                        if (!recovery.begin(System.nanoTime())) {
                            throw IllegalStateException(uiText(R.string.stream_decoder_recovery_failed, diagnostic), failure)
                        }
                        decodeLiveness.reset()
                        outputProgress.reset()
                        progress(uiText(R.string.stream_recovering, recovery.count), when {
                            failure is VideoEnhancementFailure -> uiText(R.string.stream_sharpening_recovery)
                            stalledRung != null -> uiText(R.string.stream_latency_recovery, decoder.name, prepared.rung.ordinal)
                            else -> uiText(R.string.stream_decoder_recovery)
                        })
                        synchronized(callbackFence) {
                            decoderGeneration.incrementAndGet()
                            presented.set(null)
                            idle.beginPresentation(System.nanoTime())
                            recoveryFrames = frames.get()
                            NativeBridge.requestVideoRecovery(id)
                        }
                        val failedCodec = codec; codec = null
                        pending = null; pendingOutput = -1; configurationSent = false
                        try {
                            prepared = videoOutput.replaceDecoder(failedCodec, if (reuseCandidate) decoder else null, ::prepare)
                            codec = prepared.decoder; decoder = prepared.candidate
                        } catch (preparationFailure: Exception) {
                            if (preparationFailure is SurfaceOwnershipFailure ||
                                videoModeRecovery?.request(target, true, System.nanoTime()) != true) throw preparationFailure
                            idle.receivedAt = System.nanoTime()
                            progress(uiText(R.string.stream_switching), uiText(R.string.stream_decoder_fallback))
                            continue
                        }
                        check(decoder.kind == decoderKind) { uiText(R.string.stream_reconnect_required) }
                        feedback.beginConfiguration(configurationGeneration)
                        resetMeasurements()
                        // Preparation may outlast the three-frame ingress queue at high FPS.
                        // Request a fresh chain after the replacement decoder is executing.
                        NativeBridge.requestVideoRecovery(id)
                        presentationClock = VideoPresentationClock(target.numerator, target.denominator)
                        idle.receivedAt = System.nanoTime()
                    }
                }
            } catch (failure: Exception) {
                if (failure is SurfaceOwnershipFailure) worker.quarantine(failure)
                if (!cancelled.get()) {
                    val reason = failure.message ?: failure.javaClass.simpleName
                    LunetDiagnostics.fault("lunet.playback", "Streaming stopped: $reason", failure)
                    report(uiText(R.string.stream_stopped, reason), "$reason\n${source.recoveryHint}", true)
                }
            } finally {
                cancelled.set(true)
                worker.releaseResource(uiText(R.string.video_audio)) { audio?.close() }
                source.stop(handle.getAndSet(0))
                worker.releaseResource(uiText(R.string.video_wifi_request)) { wifi.close() }
                worker.releaseResource(uiText(R.string.video_rumble)) { rumble.close() }
                worker.releaseResource(uiText(R.string.video_decoder)) { codec?.release() }
                worker.releaseResource(uiText(R.string.video_enhanced_surface)) { videoOutput.close() }
                worker.releaseResource(uiText(R.string.video_callback_thread)) {
                    callbacks.quitSafely()
                    callbacks.join(1_000)
                    check(!callbacks.isAlive) { uiText(R.string.video_callback_timeout) }
                }
            }
        }
        if (!accepted) report(uiText(R.string.video_playback_release_failed),
            worker.failure()?.toString() ?: uiText(R.string.video_worker_closed), true)
    }

    override fun close() {
        cancelled.set(true)
        invalidateCheck()
        source?.stop(handle.getAndSet(0))
    }
}
