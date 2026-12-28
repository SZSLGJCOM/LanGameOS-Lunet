package com.langame.lunet

import android.content.Context
import android.media.AudioAttributes
import android.media.AudioFocusRequest
import android.media.AudioFormat
import android.media.AudioManager
import android.media.AudioTrack
import android.media.AudioTimestamp
import android.media.AudioRouting
import android.media.MediaCodec
import android.media.MediaFormat
import android.os.Handler
import android.os.Looper
import android.os.Process
import android.util.Log
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.util.concurrent.atomic.AtomicInteger

/** MediaCodec and AudioTrack stay on the audio worker, including transport recovery. */
internal class NearbyAudioRenderer(context: Context, private val state: PlaybackAudioState) : PlaybackAudioOutput {
    private val manager = requireNotNull(context.getSystemService(AudioManager::class.java))
    private val focusChange = AtomicInteger(AudioManager.AUDIOFOCUS_GAIN)
    private val attributes = AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_GAME)
        .setContentType(AudioAttributes.CONTENT_TYPE_MUSIC).build()
    private val focus = AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN)
        .setAudioAttributes(attributes).setAcceptsDelayedFocusGain(false)
        .setOnAudioFocusChangeListener({ change ->
            focusChange.set(change)
        }, Handler(Looper.getMainLooper())).build()
    private var ownsFocus = false
    private var codec: MediaCodec? = null
    private var track: AudioTrack? = null
    private var pendingInput: CompressedAudioFrame? = null
    private var outputIndex = -1
    private var output: ByteBuffer? = null
    private var outputTimestampUs = 0L
    private var outputWrittenFrames = 0L
    private val info = MediaCodec.BufferInfo()
    private var playing = false
    private var lastPlaybackHead = 0L
    private var playbackWrap = 0L
    private var retiredPlayedFrames = 0L
    private var lastQueuedTimestampUs: Long? = null
    private var lastDecodedTimestampUs: Long? = null
    private var submittedPackets = 0L
    private var liveness = AudioPlaybackLiveness()
    private var appliedVolume = -1f
    private val deviceTimestamp = AudioTimestamp()
    private val routingListener = AudioRouting.OnRoutingChangedListener { state.routeChanged.set(true) }
    private var nextTimestampPollNanos = 0L
    private var nextProgressNanos = 0L
    private var unavailableTimestampPolls = 0
    private var decodedFrames = 0L
    private var nonSilentSamples = 0L
    private var recoveries = 0
    private var gaps = 0

    override fun prepare() {
        try {
            Process.setThreadPriority(Process.THREAD_PRIORITY_AUDIO)
        } catch (denied: SecurityException) {
            Log.w("LunetAudio", "Audio thread priority unavailable", denied)
        }
        check(manager.requestAudioFocus(focus) == AudioManager.AUDIOFOCUS_REQUEST_GRANTED) { uiText(R.string.video_audio_focus_denied) }
        ownsFocus = true
        createDecoderAndTrack()
    }

    private fun createDecoderAndTrack() {
        // LGSA carries raw live Opus, with no container pre-skip metadata. Existing
        // The native decoder keeps the lookahead samples.
        val head = ByteBuffer.allocate(19).order(ByteOrder.LITTLE_ENDIAN).apply {
            put("OpusHead".toByteArray(Charsets.US_ASCII)); put(1); put(2)
            putShort(0); putInt(48_000); putShort(0); put(0)
        }.array()
        val format = MediaFormat.createAudioFormat(MediaFormat.MIMETYPE_AUDIO_OPUS, 48_000, 2).apply {
            setInteger(MediaFormat.KEY_PCM_ENCODING, AudioFormat.ENCODING_PCM_16BIT)
            setInteger(MediaFormat.KEY_PRIORITY, 0)
            setByteBuffer("csd-0", ByteBuffer.wrap(head))
            setByteBuffer("csd-1", nativeNanoseconds(0))
            setByteBuffer("csd-2", nativeNanoseconds(80_000_000))
        }
        codec = MediaCodec.createDecoderByType(MediaFormat.MIMETYPE_AUDIO_OPUS)
        requireNotNull(codec).configure(format, null, null, 0)
        requireNotNull(codec).start()
        val minimum = AudioTrack.getMinBufferSize(48_000, AudioFormat.CHANNEL_OUT_STEREO, AudioFormat.ENCODING_PCM_16BIT)
        check(minimum > 0) { uiText(R.string.video_audio_format_unsupported) }
        track = AudioTrack.Builder().setAudioAttributes(attributes)
            .setAudioFormat(AudioFormat.Builder().setSampleRate(48_000).setChannelMask(AudioFormat.CHANNEL_OUT_STEREO)
                .setEncoding(AudioFormat.ENCODING_PCM_16BIT).build())
            .setTransferMode(AudioTrack.MODE_STREAM).setPerformanceMode(AudioTrack.PERFORMANCE_MODE_LOW_LATENCY)
            .setBufferSizeInBytes(maxOf(minimum, 960 * 4)).build()
        check(requireNotNull(track).state == AudioTrack.STATE_INITIALIZED) { uiText(R.string.video_audio_init_failed) }
        requireNotNull(track).addOnRoutingChangedListener(routingListener, Handler(Looper.getMainLooper()))
        state.ledger { resetTrack(); state.underruns = 0 }
        nextTimestampPollNanos = 0; unavailableTimestampPolls = 0; nextProgressNanos = 0
        state.routeChanged.set(false)
        playing = false; lastPlaybackHead = 0; playbackWrap = 0
        lastQueuedTimestampUs = null; lastDecodedTimestampUs = null
        liveness = AudioPlaybackLiveness()
        appliedVolume = -1f
    }

    override fun pump(handle: Long, active: () -> Boolean) {
        if (!active()) return
        pumpCodec(handle, active)
        val now = System.nanoTime()
        if (active() && now >= nextProgressNanos) {
            refreshTimestamp(now)
            checkProgress(now)
            nextProgressNanos = now + 10_000_000L
        }
    }

    private fun pumpCodec(handle: Long, active: () -> Boolean) {
        val currentFocus = focusChange.get()
        check(currentFocus != AudioManager.AUDIOFOCUS_LOSS && currentFocus != AudioManager.AUDIOFOCUS_LOSS_TRANSIENT) {
            uiText(R.string.video_audio_focus_lost)
        }
        // Audio focus callbacks never touch an AudioTrack owned by this worker.
        val volume = if (currentFocus == AudioManager.AUDIOFOCUS_LOSS_TRANSIENT_CAN_DUCK) 0.2f else 1f
        if (appliedVolume != volume) {
            check(requireNotNull(track).setVolume(volume) == AudioTrack.SUCCESS) { uiText(R.string.video_audio_volume_failed) }
            appliedVolume = volume
        }
        repeat(4) {
            if (!active()) return
            var currentCodec = requireNotNull(codec)
            val pendingOutput = output
            if (pendingOutput != null) {
                val written = requireNotNull(track).write(pendingOutput, pendingOutput.remaining(), AudioTrack.WRITE_NON_BLOCKING)
                check(written >= 0) { uiText(R.string.video_audio_write_failed, written) }
                check(written % 4 == 0) { uiText(R.string.video_audio_input_alignment) }
                state.ledger { recordWrite(outputTimestampUs, outputWrittenFrames, written / 4) }
                outputWrittenFrames += written / 4
                if (written > 0 && !playing) { requireNotNull(track).play(); playing = true }
                if (pendingOutput.hasRemaining()) return
                currentCodec.releaseOutputBuffer(outputIndex, false)
                output = null; outputIndex = -1
            }
            if (pendingInput == null) {
                if (!active()) return
                pendingInput = NativeBridge.pollAudioFrame(handle)
                if (!active()) return
            }
            val frame = pendingInput
            if (frame != null) {
                if (frame.discontinuity) {
                    gaps++
                    // Forward loss keeps decoder state. Restarting for every
                    // missing packet stalls playback and creates further backlog.
                    // Only a backwards/reset presentation timeline needs a new owner.
                    if (lastQueuedTimestampUs?.let { frame.timestampUs <= it } == true) {
                        releaseDecoderAndTrack(); createDecoderAndTrack(); recoveries++
                        currentCodec = requireNotNull(codec)
                    }
                    pendingInput = frame.copy(discontinuity = false)
                }
                val index = currentCodec.dequeueInputBuffer(0)
                if (index >= 0) {
                    val input = requireNotNull(currentCodec.getInputBuffer(index))
                    require(frame.payload.size <= input.capacity()) { uiText(R.string.video_audio_packet_oversize) }
                    input.put(frame.payload)
                    currentCodec.queueInputBuffer(index, 0, frame.payload.size, frame.timestampUs, 0)
                    submittedPackets++
                    lastQueuedTimestampUs = frame.timestampUs
                    pendingInput = null
                }
            }
            val index = currentCodec.dequeueOutputBuffer(info, 0)
            if (index >= 0) {
                check(info.flags and MediaCodec.BUFFER_FLAG_END_OF_STREAM == 0) { uiText(R.string.video_audio_decode_ended) }
                val buffer = requireNotNull(currentCodec.getOutputBuffer(index))
                buffer.position(info.offset); buffer.limit(info.offset + info.size)
                require(info.size % 4 == 0) { uiText(R.string.video_audio_output_alignment) }
                decodedFrames += info.size / 4
                if (info.size > 0) lastDecodedTimestampUs = maxOf(lastDecodedTimestampUs ?: 0, info.presentationTimeUs)
                val samples = buffer.duplicate().order(ByteOrder.nativeOrder()).asShortBuffer()
                while (samples.hasRemaining()) if (samples.get().toInt() != 0) nonSilentSamples++
                output = buffer; outputIndex = index
                outputTimestampUs = info.presentationTimeUs; outputWrittenFrames = 0
            } else if (index == MediaCodec.INFO_OUTPUT_FORMAT_CHANGED) {
                val actual = currentCodec.outputFormat
                require(actual.getInteger(MediaFormat.KEY_SAMPLE_RATE) == 48_000 &&
                    actual.getInteger(MediaFormat.KEY_CHANNEL_COUNT) == 2 &&
                    actual.getInteger(MediaFormat.KEY_PCM_ENCODING, AudioFormat.ENCODING_PCM_16BIT) == AudioFormat.ENCODING_PCM_16BIT) {
                    uiText(R.string.video_audio_output_format)
                }
            } else if (frame == null) return
        }
    }

    private fun playedFrames(): Long {
        val active = track ?: return retiredPlayedFrames
        val raw = Integer.toUnsignedLong(active.playbackHeadPosition)
        if (raw < lastPlaybackHead) playbackWrap += 1L shl 32
        lastPlaybackHead = raw
        return retiredPlayedFrames + playbackWrap + raw
    }

    private fun checkProgress(nowNanos: Long) {
        val queued = lastQueuedTimestampUs
        val played = playedFrames()
        val failure = liveness.failure(nowNanos, pendingInput != null,
            queued != null && (lastDecodedTimestampUs?.let { it < queued } != false), output?.hasRemaining() == true,
            submittedPackets, decodedFrames, state.ledger { writtenFrames }, played - retiredPlayedFrames)
        check(failure == null) { requireNotNull(failure) }
        state.counters = PlaybackAudioCounters(submittedPackets, decodedFrames, played, nonSilentSamples, gaps, recoveries)
    }

    override fun suspendForTransport() {
        pendingInput = null
        releaseDecoderAndTrack()
        liveness.reset()
    }

    override fun resumeAfterTransport() {
        createDecoderAndTrack()
        recoveries++
    }

    private fun refreshTimestamp(nowNanos: Long) {
        val active = track ?: return
        if (!playing) return
        val underruns = active.underrunCount
        state.ledger {
            if (state.routeChanged.getAndSet(false) || underruns != state.underruns) {
                invalidateTimestamp(); nextTimestampPollNanos = 0; unavailableTimestampPolls = 0
            }
            state.underruns = underruns
        }
        if (nowNanos >= nextTimestampPollNanos) {
            val available = active.getTimestamp(deviceTimestamp)
            val advancing = available && state.ledger {
                observeTimestamp(deviceTimestamp.framePosition, deviceTimestamp.nanoTime, nowNanos)
            }
            if (!available) { state.ledger { invalidateTimestamp() }; unavailableTimestampPolls++ }
            // Android recommends infrequent sampling after the clock stabilizes.
            // During warmup/route recovery, wait for two advancing device samples.
            nextTimestampPollNanos = nowNanos + when {
                advancing -> 10_000_000_000L
                unavailableTimestampPolls >= 20 -> 1_000_000_000L
                else -> 100_000_000L
            }
        }
    }

    private fun releaseDecoderAndTrack() {
        state.ledger { invalidateTimestamp() }
        val oldTrack = track
        val oldCodec = codec
        val wasPlaying = playing
        try {
            retiredPlayedFrames = playedFrames()
            oldTrack?.removeOnRoutingChangedListener(routingListener)
        } finally {
            track = null; codec = null; playing = false
            output = null; outputIndex = -1
            try { oldCodec?.release() } finally {
                try { if (wasPlaying) oldTrack?.stop() } finally { oldTrack?.release() }
            }
        }
    }

    override fun close() {
        try { releaseDecoderAndTrack() } finally {
            if (ownsFocus) { manager.abandonAudioFocusRequest(focus); ownsFocus = false }
        }
    }

    private fun nativeNanoseconds(value: Long): ByteBuffer = ByteBuffer.allocate(8)
        .order(ByteOrder.nativeOrder()).putLong(value).apply { flip() }
}
