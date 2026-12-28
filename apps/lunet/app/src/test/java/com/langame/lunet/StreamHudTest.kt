package com.langame.lunet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class StreamHudTest {
    private val full = "v=1 width=1920 height=1080 mode_fps=60 codec=h264 rx_window_ms=2000 rx_fps_x10=598 " +
        "rx_kbps=9640 rx_frames=7200 rx_bytes=120000000 rx_unrecoverable=3 rx_late=1 rx_window_unrecoverable=0 " +
        "rx_window_late=0 ingress_dropped=5 drop_queue=2 drop_keyframe_wait=3 drop_transport_loss=0 " +
        "drop_decoder_reset=0 decoded_fps_x100=5975 presented_fps_x100=5960"

    @Test fun codecsKeepTheirWireIdsAndPlayerLabels() {
        for ((wire, mime, label) in listOf(
            Triple("h264", "video/avc", "H.264"),
            Triple("h265", "video/hevc", "H.265"),
            Triple("av1", "video/av01", "AV1"),
        )) {
            val target = VideoTarget(mime, 1920, 1080, 60, 1)
            assertEquals(mime, StreamCodec.hostMime(wire))
            assertEquals(wire, target.codec?.wire)
            assertEquals(label, StreamHudFormat.codec(wire))
            assertTrue(label in target.label)
            assertEquals(wire != "h264", target.codec?.supportsHdr10Profile)
        }
        assertEquals("HEVC", StreamCodec.fromWire("h265")?.settingLabel)
        assertNull(StreamCodec.fromMime("video/unknown"))
        assertTrue(runCatching { StreamCodec.hostMime("unknown") }.isFailure)
        assertEquals("unknown", StreamHudFormat.codec("unknown"))
        assertEquals(StreamHudText.EMPTY, StreamHudFormat.codec(null))
    }

    @Test fun parsesTheNativeLine() {
        val reading = requireNotNull(StreamHudLine.parse(full))
        assertEquals(1920, reading.width); assertEquals(1080, reading.height); assertEquals(60, reading.modeFps)
        assertEquals("h264", reading.codec)
        assertEquals(59.8, requireNotNull(reading.receiveFps), 1e-9)
        assertEquals(9640L, reading.receiveKbps)
        assertEquals(3L, reading.unrecoverableFrames); assertEquals(1L, reading.lateFrames)
        assertEquals(5L, reading.receiveQueueDroppedFrames)
        assertEquals(59.75, requireNotNull(reading.decodedFps), 1e-9)
        assertNull(reading.networkRttMs); assertNull(reading.protocolVersion); assertNull(reading.failureCode)
    }

    @Test fun emptyOrForeignLinesAreNoReading() {
        assertNull(StreamHudLine.parse(null))
        assertNull(StreamHudLine.parse(""))
        assertNull(StreamHudLine.parse("v=2 rx_kbps=1"))
        assertNull(StreamHudLine.parse("present_latency_ms=4.0"))
    }

    @Test fun missingKeysStayUnknownNeverZero() {
        val reading = requireNotNull(StreamHudLine.parse("v=1 rx_window_ms=200 rx_frames=3 rx_unrecoverable=0 rx_late=0"))
        assertNull(reading.receiveFps); assertNull(reading.receiveKbps); assertNull(reading.width); assertNull(reading.decodedFps)
        assertEquals("接收端 — 帧 · — · 不可恢复 —", StreamHudFormat.compact(reading))
        val rows = StreamHudFormat.detailed(reading).toMap()
        assertEquals("—", rows[StreamHudText.RECEIVE_FPS]); assertEquals("—", rows[StreamHudText.PICTURE])
        assertEquals("—（手机端暂不可得）", rows[StreamHudText.NETWORK_RTT])
        assertEquals("—（手机端暂不可得）", rows[StreamHudText.PROTOCOL])
        assertEquals(StreamHudTone.Unknown, StreamHudFormat.tone(reading))
    }

    @Test fun malformedValuesAreIgnored() {
        val reading = requireNotNull(StreamHudLine.parse("v=1 rx_kbps=-5 width=abc rx_fps_x10= =7 junk"))
        assertNull(reading.receiveKbps); assertNull(reading.width); assertNull(reading.receiveFps)
    }

    @Test fun linkAndHostRowsShowWhatTheTransportReports() {
        val line = "$full rtt_us=4200 lost_packets=3 sent_packets=900 proto=2 caps=7 fec_intact=590 fec_recovered=7 " +
            "host_window_ms=5000 host_fps_x100=5990 host_kbps=9600 host_dropped=1 host_skipped=4 " +
            "host_warnings=gamepad-driver-missing,something-new"
        val reading = requireNotNull(StreamHudLine.parse(line))
        assertEquals(4.2, requireNotNull(reading.networkRttMs), 1e-9)
        assertEquals(2, reading.protocolVersion)
        assertEquals(listOf("gamepad-driver-missing", "something-new"), reading.hostWarnings)
        val rows = StreamHudFormat.detailed(reading)
        assertEquals(listOf("画面", "接收端帧率", "接收端码率", "接收端丢帧", "解码出帧 / 显示", "解码耗时", "网络 RTT", "协议",
            "主机端编码帧率", "主机端码率", "主机端丢帧 / 跳帧", "主机端提示"), rows.map { it.first })
        val map = rows.toMap()
        assertEquals("4.2 ms · 丢包 3/900", map["网络 RTT"])
        assertEquals("lunet-direct/2 · 能力 0x7 · FEC 完好 590 · 恢复 7", map["协议"])
        assertEquals("59.9 帧/秒（近 5.0 秒）", map["主机端编码帧率"])
        assertEquals("9.6 Mbps（近 5.0 秒）", map["主机端码率"])
        assertEquals("累计 丢帧 1 · 跳帧 4", map["主机端丢帧 / 跳帧"])
        assertEquals("${StreamFailureText.forCode("gamepad-driver-missing")?.title}；something-new", map["主机端提示"])
        assertEquals("无", StreamHudFormat.detailed(StreamHudLine.parse("v=1 host_warnings=")).toMap()["主机端提示"])
    }

    @Test fun olderHostsLeaveTheHostRowsEmpty() {
        val map = StreamHudFormat.detailed(StreamHudLine.parse("$full rtt_us=1000 proto=1 caps=0")).toMap()
        assertEquals("1.0 ms", map["网络 RTT"])
        assertEquals("lunet-direct/1 · 能力 0x0", map["协议"])
        listOf("主机端编码帧率", "主机端码率", "主机端丢帧 / 跳帧", "主机端提示").forEach {
            assertEquals(it, "—（主机未提供）", map[it])
        }
    }

    @Test fun failureCodeIsCarried() {
        assertEquals("network-lost", StreamHudLine.parse("v=1 failure=network-lost")?.failureCode)
    }

    @Test fun compactAndDetailedTextNameTheReceivingEnd() {
        val reading = requireNotNull(StreamHudLine.parse(full, DecodeTimer.Reading(6.2, 11.0, 60)))
        assertEquals("接收端 59.8 帧 · 9.6 Mbps · 不可恢复 0", StreamHudFormat.compact(reading))
        val rows = StreamHudFormat.detailed(reading)
        assertEquals(listOf("画面", "接收端帧率", "接收端码率", "接收端丢帧", "解码出帧 / 显示", "解码耗时", "网络 RTT", "协议",
            "主机端编码帧率", "主机端码率", "主机端丢帧 / 跳帧", "主机端提示"), rows.map { it.first })
        val map = rows.toMap()
        assertEquals("1920 × 1080 · 60 帧 · H.264", map["画面"])
        assertEquals("59.8 帧/秒（近 2.0 秒）", map["接收端帧率"])
        assertEquals("9.6 Mbps（视频载荷）（近 2.0 秒）", map["接收端码率"])
        assertEquals("近窗口 不可恢复 0 · 迟到 0｜累计 不可恢复 3 · 迟到 1 · 接收队列丢弃 5", map["接收端丢帧"])
        assertEquals("中位 6.2 ms · p95 11.0 ms（送入解码器到输出）", map["解码耗时"])
        // Never the misleading names.
        rows.forEach { (label, value) ->
            assertFalse(label, (label + value).contains("输入到显示"))
            assertFalse(label, label == "延迟")
        }
    }

    @Test fun toneFollowsTheStreamFrameRateAndRecentLoss() {
        fun tone(fps: Int, lost: Int = 0) = StreamHudFormat.tone(StreamHudLine.parse("v=1 mode_fps=60 rx_fps_x10=$fps rx_window_unrecoverable=$lost"))
        assertEquals(StreamHudTone.Good, tone(598))
        assertEquals(StreamHudTone.Fair, tone(598, lost = 1))
        assertEquals(StreamHudTone.Fair, tone(400))
        assertEquals(StreamHudTone.Poor, tone(200))
        assertEquals(StreamHudTone.Unknown, StreamHudFormat.tone(StreamHudLine.parse("v=1 rx_fps_x10=598")))
        assertEquals(StreamHudTone.Unknown, StreamHudFormat.tone(null))
    }

    @Test fun bitrateUnits() {
        assertEquals("—", StreamHudFormat.bitrate(null))
        assertEquals("850 kbps", StreamHudFormat.bitrate(850))
        assertEquals("12.3 Mbps", StreamHudFormat.bitrate(12_345))
    }

    @Test fun decodeTimerMatchesByTimestampAndNeedsEnoughSamples() {
        val timer = DecodeTimer(pendingCapacity = 4)
        assertNull(timer.reading())
        for (frame in 0 until 10L) {
            timer.submitted(frame * 16_667, frame * 16_000_000)
            timer.decoded(frame * 16_667, frame * 16_000_000 + (if (frame == 9L) 20_000_000 else 5_000_000))
        }
        val reading = assertNotNullAnd(timer.reading())
        assertEquals(10, reading.samples)
        assertEquals(5.0, reading.p50Ms, 1e-9)
        assertEquals(5.0, reading.p95Ms, 1e-9)
        // An output with a rewritten timestamp is ignored, not guessed.
        timer.decoded(123, 999_000_000)
        assertEquals(10, requireNotNull(timer.reading()).samples)
        timer.reset()
        assertNull(timer.reading())
    }

    @Test fun decodeTimerForgetsTheOldestPendingInput() {
        val timer = DecodeTimer(pendingCapacity = 2)
        timer.submitted(1, 0); timer.submitted(2, 0); timer.submitted(3, 0)
        timer.decoded(1, 1_000_000) // overwritten: no sample
        repeat(5) { timer.submitted(10L + it, 0); timer.decoded(10L + it, 2_000_000) }
        val reading = requireNotNull(timer.reading())
        assertEquals(5, reading.samples)
        assertTrue(reading.p95Ms == 2.0)
    }

    private fun <T> assertNotNullAnd(value: T?): T { assertNotNull(value); return value!! }
}
