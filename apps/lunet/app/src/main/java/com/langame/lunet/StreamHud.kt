package com.langame.lunet

import java.util.Locale

/**
 * One streaming-HUD sample. Every value is measured on this phone (the receiving end); `null`
 * means "not available on the phone" and is shown as [StreamHudText.EMPTY], never guessed and
 * never filled with zero.
 *
 * - Resolution / frame rate / codec: the video mode the host configured for the current stream.
 * - 接收端帧率 / 码率: video access units the transport handed to Lunet over the last
 *   [receiveWindowMs]; the bitrate counts the reassembled payload (no QUIC / FEC headers).
 * - 接收端不可恢复帧: frames the transport gave up on with fragments missing; 迟到帧: frames that
 *   were complete but arrived after a newer frame; 接收队列丢弃: frames the receive queue dropped.
 * - 解码耗时: time from handing a frame to MediaCodec to getting its output back ([DecodeTimer]),
 *   not decoder execution time and not input-to-display latency.
 * - 网络 RTT / 协议: from the transport session (`StreamClientSession.link_stats`): QUIC's
 *   smoothed RTT, lost / sent packets, `lunet-direct/<n>` and the agreed capability bits.
 * - 主机端 rows: measured on the PC and sent once a second over `lunet-direct/2` when both
 *   sides agreed `HOST_LIVE_STATS` (window, encode frame rate, bitrate, dropped / skipped
 *   frames) and `HOST_WARNINGS` (warning codes). Older hosts leave them `null`.
 */
internal data class StreamHudReading(
    val width: Int? = null,
    val height: Int? = null,
    val modeFps: Int? = null,
    val codec: String? = null,
    val receiveWindowMs: Long? = null,
    val receiveFps: Double? = null,
    val receiveKbps: Long? = null,
    val receivedFrames: Long? = null,
    val receivedBytes: Long? = null,
    val unrecoverableFrames: Long? = null,
    val lateFrames: Long? = null,
    val windowUnrecoverableFrames: Long? = null,
    val windowLateFrames: Long? = null,
    val receiveQueueDroppedFrames: Long? = null,
    val decodedFps: Double? = null,
    val presentedFps: Double? = null,
    val decodeMsP50: Double? = null,
    val decodeMsP95: Double? = null,
    val networkRttMs: Double? = null,
    val protocolVersion: Int? = null,
    val lostPackets: Long? = null,
    val sentPackets: Long? = null,
    val capabilities: Long? = null,
    val fecIntactFrames: Long? = null,
    val fecRecoveredFrames: Long? = null,
    val hostWindowMs: Long? = null,
    val hostEncodeFps: Double? = null,
    val hostKbps: Long? = null,
    val hostDroppedFrames: Long? = null,
    val hostSkippedFrames: Long? = null,
    /** `null`: the host does not send warnings; empty: it has none. */
    val hostWarnings: List<String>? = null,
    val failureCode: String? = null,
)

/** Parses the native `key=value` line (`stream_receive_stats::hud_line`, version 1). Pure. */
internal object StreamHudLine {
    const val VERSION = "1"

    fun parse(line: String?, decode: DecodeTimer.Reading? = null): StreamHudReading? {
        if (line.isNullOrBlank()) return null
        val values = line.trim().split(' ').mapNotNull { token ->
            token.split('=', limit = 2).takeIf { it.size == 2 && it[0].isNotEmpty() }?.let { it[0] to it[1] }
        }.toMap()
        if (values["v"] != VERSION) return null
        fun long(key: String) = values[key]?.toLongOrNull()?.takeIf { it >= 0 }
        fun int(key: String) = long(key)?.takeIf { it <= Int.MAX_VALUE }?.toInt()
        return StreamHudReading(
            width = int("width"), height = int("height"), modeFps = int("mode_fps"),
            codec = values["codec"]?.takeIf { it.isNotEmpty() },
            receiveWindowMs = long("rx_window_ms"),
            receiveFps = long("rx_fps_x10")?.let { it / 10.0 },
            receiveKbps = long("rx_kbps"),
            receivedFrames = long("rx_frames"),
            receivedBytes = long("rx_bytes"),
            unrecoverableFrames = long("rx_unrecoverable"),
            lateFrames = long("rx_late"),
            windowUnrecoverableFrames = long("rx_window_unrecoverable"),
            windowLateFrames = long("rx_window_late"),
            receiveQueueDroppedFrames = long("ingress_dropped"),
            decodedFps = long("decoded_fps_x100")?.let { it / 100.0 },
            presentedFps = long("presented_fps_x100")?.let { it / 100.0 },
            decodeMsP50 = decode?.p50Ms, decodeMsP95 = decode?.p95Ms,
            networkRttMs = long("rtt_us")?.let { it / 1_000.0 },
            protocolVersion = int("proto"),
            lostPackets = long("lost_packets"), sentPackets = long("sent_packets"),
            capabilities = long("caps"),
            fecIntactFrames = long("fec_intact"), fecRecoveredFrames = long("fec_recovered"),
            hostWindowMs = long("host_window_ms"),
            hostEncodeFps = long("host_fps_x100")?.let { it / 100.0 },
            hostKbps = long("host_kbps"),
            hostDroppedFrames = long("host_dropped"), hostSkippedFrames = long("host_skipped"),
            hostWarnings = values["host_warnings"]?.split(',')?.filter(String::isNotEmpty),
            failureCode = values["failure"]?.takeIf { it.isNotEmpty() },
        )
    }
}

/**
 * Time from `queueInputBuffer` to the matching `dequeueOutputBuffer`, matched by presentation
 * timestamp. Unmatched outputs (decoders that rewrite timestamps) are ignored rather than guessed.
 * Thread-safe: the decode loop writes, the HUD reads.
 */
internal class DecodeTimer(private val pendingCapacity: Int = 64, private val sampleCapacity: Int = 120) {
    data class Reading(val p50Ms: Double, val p95Ms: Double, val samples: Int)

    private val pendingUs = LongArray(pendingCapacity)
    private val pendingNanos = LongArray(pendingCapacity) { -1L }
    private var nextPending = 0
    private val samples = ArrayDeque<Double>()

    @Synchronized fun submitted(presentationUs: Long, nowNanos: Long) {
        pendingUs[nextPending] = presentationUs
        pendingNanos[nextPending] = nowNanos
        nextPending = (nextPending + 1) % pendingCapacity
    }

    @Synchronized fun decoded(presentationUs: Long, nowNanos: Long) {
        for (index in 0 until pendingCapacity) {
            if (pendingNanos[index] >= 0 && pendingUs[index] == presentationUs) {
                val elapsed = nowNanos - pendingNanos[index]
                pendingNanos[index] = -1L
                if (elapsed >= 0) {
                    samples.addLast(elapsed / 1_000_000.0)
                    while (samples.size > sampleCapacity) samples.removeFirst()
                }
                return
            }
        }
    }

    /** Decoder replaced or flushed: pending inputs will never come out. */
    @Synchronized fun reset() {
        pendingNanos.fill(-1L)
        samples.clear()
    }

    /** `null` until [MIN_SAMPLES] outputs were matched. */
    @Synchronized fun reading(): Reading? {
        if (samples.size < MIN_SAMPLES) return null
        val sorted = samples.sorted()
        fun at(quantile: Double) = sorted[((sorted.size - 1) * quantile).toInt()]
        return Reading(at(0.5), at(0.95), sorted.size)
    }

    companion object { const val MIN_SAMPLES = 5 }
}

internal typealias StreamHudTone = HudTone

/** HUD labels; every name says which end measured it. */
internal object StreamHudText {
    val EMPTY get() = HomeUiText.streamHudEmpty
    val PICTURE get() = HomeUiText.streamHudPicture
    val RECEIVE_FPS get() = HomeUiText.streamHudReceiveFps
    val RECEIVE_BITRATE get() = HomeUiText.streamHudReceiveBitrate
    val RECEIVE_LOSS get() = HomeUiText.streamHudReceiveLoss
    val DECODE_PRESENT get() = HomeUiText.streamHudDecodePresent
    val DECODE_TIME get() = HomeUiText.streamHudDecodeTime
    val NETWORK_RTT get() = HomeUiText.streamHudNetworkRtt
    val PROTOCOL get() = HomeUiText.streamHudProtocol
    val NOT_ON_PHONE get() = HomeUiText.streamHudNotOnPhone
    /** Group of rows measured on the PC. */
    val HOST_GROUP get() = HomeUiText.streamHudHostGroup
    val HOST_ENCODE_FPS get() = HomeUiText.streamHudHostEncodeFps
    val HOST_BITRATE get() = HomeUiText.streamHudHostBitrate
    val HOST_DROPS get() = HomeUiText.streamHudHostDrops
    val HOST_WARNINGS get() = HomeUiText.streamHudHostWarnings
    val NOT_FROM_HOST get() = HomeUiText.streamHudNotFromHost
    val NO_HOST_WARNINGS get() = HomeUiText.streamHudNoHostWarnings
}

/** Text and tone rules of the streaming HUD (pure; a view only paints them). */
internal object StreamHudFormat {
    /** Receive rate at or above this share of the stream's frame rate reads as smooth. */
    const val GOOD_RATIO = 0.9
    /** Below this share it reads as poor; in between fair. */
    const val FAIR_RATIO = 0.5

    fun tone(reading: StreamHudReading?): StreamHudTone {
        if (reading == null) return StreamHudTone.Unknown
        val fps = reading.receiveFps ?: return StreamHudTone.Unknown
        val expected = reading.modeFps?.takeIf { it > 0 }?.toDouble() ?: return StreamHudTone.Unknown
        val byRate = when {
            fps >= expected * GOOD_RATIO -> StreamHudTone.Good
            fps >= expected * FAIR_RATIO -> StreamHudTone.Fair
            else -> StreamHudTone.Poor
        }
        // Any frame lost for good in the window caps the tone at fair.
        return if (byRate == StreamHudTone.Good && (reading.windowUnrecoverableFrames ?: 0) > 0) StreamHudTone.Fair else byRate
    }

    fun fps(value: Double?): String = value?.let { String.format(Locale.ROOT, "%.1f", it) } ?: StreamHudText.EMPTY

    fun bitrate(kbps: Long?): String = when {
        kbps == null -> StreamHudText.EMPTY
        kbps >= 1_000 -> String.format(Locale.ROOT, "%.1f Mbps", kbps / 1_000.0)
        else -> "$kbps kbps"
    }

    fun codec(value: String?): String =
        if (value == null) StreamHudText.EMPTY else StreamCodec.fromWire(value)?.label ?: value

    /** `接收端 59.8 帧 · 9.6 Mbps · 不可恢复 0`; unknown parts read 「—」. */
    fun compact(reading: StreamHudReading?): String {
        val lost = reading?.windowUnrecoverableFrames?.toString() ?: StreamHudText.EMPTY
        return uiText(R.string.hud_summary, fps(reading?.receiveFps), bitrate(reading?.receiveKbps), lost)
    }

    /** Label → value rows of the detailed HUD, in display order; the [StreamHudText.HOST_GROUP]
     *  rows (labels starting with 「主机端」) come last. */
    fun detailed(reading: StreamHudReading?): List<Pair<String, String>> {
        val r = reading ?: StreamHudReading()
        val empty = StreamHudText.EMPTY
        val window = r.receiveWindowMs?.takeIf { it > 0 }?.let { uiText(R.string.hud_window, it / 1_000.0) } ?: ""
        val picture = if (r.width != null && r.height != null)
            uiText(R.string.hud_picture, r.width, r.height, r.modeFps ?: empty, codec(r.codec)) else empty
        val loss = if (r.unrecoverableFrames == null) empty else
            uiText(R.string.hud_recent, r.windowUnrecoverableFrames ?: empty, r.windowLateFrames ?: empty) +
                uiText(R.string.hud_total, r.unrecoverableFrames, r.lateFrames ?: empty, r.receiveQueueDroppedFrames ?: empty)
        val decodePresent = if (r.decodedFps == null && r.presentedFps == null) empty else
            uiText(R.string.hud_decode_display, fps(r.decodedFps), fps(r.presentedFps))
        val p50 = r.decodeMsP50
        val decodeTime = if (p50 == null) empty else
            uiText(R.string.hud_decode_percentiles, p50, r.decodeMsP95 ?: p50)
        val lost = r.lostPackets?.let { lost -> uiText(R.string.hud_lost_packets, lost) + (r.sentPackets?.let { "/$it" } ?: "") } ?: ""
        val rtt = r.networkRttMs?.let { String.format(Locale.ROOT, "%.1f ms", it) + lost } ?: uiText(R.string.hud_missing, empty, StreamHudText.NOT_ON_PHONE)
        val fec = if (r.fecIntactFrames == null && r.fecRecoveredFrames == null) "" else
            uiText(R.string.hud_fec, r.fecIntactFrames ?: empty, r.fecRecoveredFrames ?: empty)
        val protocol = r.protocolVersion?.let { version ->
            "lunet-direct/$version" + (r.capabilities?.let { uiText(R.string.hud_capabilities, java.lang.Long.toHexString(it)) } ?: "") + fec
        } ?: uiText(R.string.hud_missing, empty, StreamHudText.NOT_ON_PHONE)
        val notFromHost = uiText(R.string.hud_missing, empty, StreamHudText.NOT_FROM_HOST)
        val hostWindow = r.hostWindowMs?.takeIf { it > 0 }?.let { uiText(R.string.hud_window, it / 1_000.0) } ?: ""
        val hostLive = r.hostWindowMs != null || r.hostEncodeFps != null || r.hostKbps != null ||
            r.hostDroppedFrames != null || r.hostSkippedFrames != null
        val hostFps = if (!hostLive) notFromHost else r.hostEncodeFps?.let { uiText(R.string.hud_frame_rate, fps(it), hostWindow) } ?: empty
        val hostBitrate = if (!hostLive) notFromHost else r.hostKbps?.let { "${bitrate(it)}$hostWindow" } ?: empty
        val hostDrops = if (!hostLive) notFromHost else
            uiText(R.string.hud_drops, r.hostDroppedFrames ?: empty, r.hostSkippedFrames ?: empty)
        val warnings = r.hostWarnings?.let { codes ->
            if (codes.isEmpty()) StreamHudText.NO_HOST_WARNINGS
            else codes.joinToString(uiText(R.string.hud_warning_separator)) { StreamFailureText.forCode(it)?.title ?: it }
        } ?: notFromHost
        return listOf(
            StreamHudText.PICTURE to picture,
            StreamHudText.RECEIVE_FPS to (r.receiveFps?.let { uiText(R.string.hud_frame_rate, fps(it), window) } ?: empty),
            StreamHudText.RECEIVE_BITRATE to (r.receiveKbps?.let { uiText(R.string.hud_payload_bitrate, bitrate(it), window) } ?: empty),
            StreamHudText.RECEIVE_LOSS to loss,
            StreamHudText.DECODE_PRESENT to decodePresent,
            StreamHudText.DECODE_TIME to decodeTime,
            StreamHudText.NETWORK_RTT to rtt,
            StreamHudText.PROTOCOL to protocol,
            StreamHudText.HOST_ENCODE_FPS to hostFps,
            StreamHudText.HOST_BITRATE to hostBitrate,
            StreamHudText.HOST_DROPS to hostDrops,
            StreamHudText.HOST_WARNINGS to warnings,
        )
    }
}
