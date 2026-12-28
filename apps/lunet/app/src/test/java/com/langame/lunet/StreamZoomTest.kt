package com.langame.lunet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Test

class StreamZoomTest {
    @Test fun offCentrePinchKeepsTheSamePixelUnderMovingFingers() {
        val zoom = StreamZoom()
        zoom.transform(2f, 600f, 200f, 630f, 225f, 1000, 500, 800, 500)
        assertEquals(2f, zoom.scale)
        assertEquals(-70f, zoom.x)
        assertEquals(75f, zoom.y)
        zoom.transform(.5f, 630f, 225f, 600f, 200f, 1000, 500, 800, 500)
        assertFalse(zoom.zoomed)
        assertEquals(0f, zoom.x)
        assertEquals(0f, zoom.y)
    }

    @Test fun barsStayCentredAndDraggingStopsAtEveryEdge() {
        val zoom = StreamZoom()
        zoom.transform(1.2f, 500f, 250f, 900f, 40f, 1000, 500, 800, 500)
        assertEquals(0f, zoom.x)
        assertEquals(-50f, zoom.y, .001f)
        zoom.transform(10f, 500f, 250f, -5000f, 9000f, 1000, 500, 800, 500)
        assertEquals(4f, zoom.scale)
        assertEquals(-1100f, zoom.x)
        assertEquals(750f, zoom.y)
        zoom.transform(1f, 500f, 250f, 9999f, -9999f, 1000, 500, 800, 500)
        assertEquals(1100f, zoom.x)
        assertEquals(-750f, zoom.y)
        zoom.transform(.1f, 300f, 150f, 600f, 400f, 1000, 500, 1100, 500)
        assertEquals(1f, zoom.scale)
        assertEquals(0f, zoom.x)
    }

    @Test fun intentDistinguishesWheelFromPinchAndZoomedPan() {
        assertEquals(TwoFingerAction.Pending, twoFingerAction(3f, 5f, 8, false))
        assertEquals(TwoFingerAction.Transform, twoFingerAction(-50f, 25f, 8, false))
        assertEquals(TwoFingerAction.Transform, twoFingerAction(30f, 22f, 8, false))
        assertEquals(TwoFingerAction.Wheel, twoFingerAction(2f, 22f, 8, false))
        assertEquals(TwoFingerAction.Transform, twoFingerAction(2f, 22f, 8, true))
    }

    @Test fun streamStripReadsTheCorrectEndAndWindow() {
        val sample = requireNotNull(StreamHudLine.parse("v=1 rx_window_unrecoverable=2 rx_unrecoverable=190 " +
            "rx_fps_x10=599 rx_kbps=12600 rtt_us=4200 host_fps_x100=5900 presented_fps_x100=5712",
            DecodeTimer.Reading(3.2, 7.5, 80)))
        val r = HudReading(fps = sample.receiveFps, stream = sample)
        assertEquals(listOf("60", "4.2", "12.6", "2"), HudItem.streamStandard.map { it.value(r) })
        assertEquals(listOf("3.2", "7.5", "59", "57"), HudItem.streamDetail.map { it.value(r) })
        assertEquals("—", HudItem.Encode.value(HudReading()))
        assertEquals("—", HudItem.Rtt.value(HudReading()))
        assertEquals(listOf(HudItem.Fps, HudItem.Rtt), HudItem.fit(HudItem.streamStandard, 125f) { 60f })
    }
}
