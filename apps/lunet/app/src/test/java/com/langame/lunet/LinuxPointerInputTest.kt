package com.langame.lunet

import android.view.KeyEvent
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class LinuxPointerInputTest {
    @Test
    fun gradualSwipeAndReturnCannotClickOrOpenTheKeyboard() {
        val tap = PointerTap(8f)
        tap.begin()
        repeat(12) { tap.move(1f, 0f) }
        repeat(12) { tap.move(-1f, 0f) }
        assertFalse(tap.finish(0f, 0f, 180))

        tap.begin()
        repeat(12) { tap.move(0f, -2f) }
        assertFalse(tap.finish(0f, 0f, 150))
    }

    @Test
    fun tapChecksTheLastSampleAndIgnoresCancelledContacts() {
        val tap = PointerTap(8f)
        tap.begin()
        assertFalse(tap.finish(9f, 0f, 50))
        tap.begin()
        tap.cancel()
        assertFalse(tap.finish(0f, 0f, 50))
        tap.begin()
        assertFalse(tap.finish(0f, 0f, 250))
        tap.begin()
        repeat(10) { tap.move(2f, 0f); tap.move(-2f, 0f) }
        assertTrue(tap.finish(3f, -2f, 150))
    }

    @Test
    fun screenOriginIsSharedByTouchAndCursor() {
        val mapper = PointerCoordinateMapper()
        mapper.update(40f, 12f, 2322f, 1038f, 2322f, 1038f)
        assertEquals(GuestPoint(200f, 50f, true), mapper.toGuest(240f, 62f))
        assertEquals(240f, mapper.screenX(200f), 0f)
        assertEquals(62f, mapper.screenY(50f), 0f)
    }

    @Test
    fun letterboxClampsTheCursorButKeepsOutsideTouchesDistinct() {
        val mapper = PointerCoordinateMapper()
        mapper.update(0f, 0f, 2322f, 1038f, 2400f, 1080f)
        val point = mapper.toGuest(103.77778f, 38.44444f)
        assertTrue(point.inside)
        assertEquals(100f, point.x, 0.0001f)
        assertEquals(40f, point.y, 0.0001f)
        assertEquals(103.77778f, mapper.screenX(100f), 0.0001f)
        assertEquals(38.44444f, mapper.screenY(40f), 0.0001f)
        assertFalse(mapper.toGuest(1f, 1f).inside)
        assertEquals(GuestPoint(2399f, 1079f, false), mapper.toGuest(2322f, 1038f))
    }

    @Test
    fun rotationReplacesThePreviousScaleAndInsets() {
        val mapper = PointerCoordinateMapper()
        mapper.update(40f, 12f, 2322f, 1038f, 2322f, 1038f)
        mapper.update(0f, 0f, 1080f, 2322f, 2322f, 1038f)
        assertFalse(mapper.toGuest(540f, 400f).inside)
        val point = mapper.toGuest(mapper.screenX(400f), mapper.screenY(200f))
        assertTrue(point.inside)
        assertEquals(400f, point.x, 0.0001f)
        assertEquals(200f, point.y, 0.0001f)
    }

    @Test
    fun shortcutsAndMappedPadKeysDoNotReleaseEachOther() {
        val events = mutableListOf<Triple<Int, Boolean, Int>>()
        val pointer = LinuxPointerInput(1f, { _, key, down, mask ->
            events.add(Triple(key.scanCode, down, mask))
        }) { 1L }
        val space = PadBinding.keyboard(KeyEvent.KEYCODE_SPACE)
        val ctrl = PadBinding.keyboard(KeyEvent.KEYCODE_CTRL_LEFT)
        val spaceKey = requireNotNull(space.key)
        val ctrlKey = requireNotNull(ctrl.key)
        pointer.mapping(space, true)
        pointer.shortcut(spaceKey, true)
        pointer.shortcut(spaceKey, false)
        assertEquals(listOf(Triple(0x39, true, 0)), events)
        pointer.mapping(space, false)
        pointer.shortcut(ctrlKey, true)
        pointer.mapping(ctrl, true)
        pointer.shortcut(ctrlKey, false)
        pointer.shortcut(spaceKey, true)
        pointer.shortcut(spaceKey, false)
        pointer.mapping(ctrl, false)
        assertEquals(listOf(
            Triple(0x39, true, 0), Triple(0x39, false, 0), Triple(0x1d, true, 1),
            Triple(0x39, true, 1), Triple(0x39, false, 1), Triple(0x1d, false, 0),
        ), events)
    }

    @Test
    fun keyboardDisconnectReleasesOnlyItsOwnHoldsAndForgetsItsModifiers() {
        val events = mutableListOf<Triple<Int, Boolean, Int>>()
        val pointer = LinuxPointerInput(1f, { _, key, down, mask ->
            events.add(Triple(key.scanCode, down, mask))
        }) { 1L }
        val ctrl = requireNotNull(remoteKey(KeyEvent.KEYCODE_CTRL_LEFT))
        val w = requireNotNull(remoteKey(KeyEvent.KEYCODE_W))
        val space = PadBinding.keyboard(KeyEvent.KEYCODE_SPACE)
        pointer.hardwareKey(1, ctrl, true, 1)
        pointer.hardwareKey(1, w, true, 1)
        pointer.hardwareKey(2, w, true, 1)
        pointer.hardwareKey(1, requireNotNull(space.key), true, 1)
        pointer.mapping(space, true)
        pointer.releaseDevice(1)
        pointer.releaseDevice(1)
        assertEquals(listOf(
            Triple(0x1d, true, 1), Triple(0x11, true, 1), Triple(0x39, true, 1), Triple(0x1d, false, 0),
        ), events)

        events.clear()
        pointer.mapping(space, false)
        pointer.hardwareKey(2, w, false, 0)
        pointer.hardwareKey(1, w, true, 0)
        pointer.releaseDevice(1)
        pointer.release()
        assertEquals(listOf(
            Triple(0x39, false, 0), Triple(0x11, false, 0), Triple(0x11, true, 0), Triple(0x11, false, 0),
        ), events)
    }

    @Test
    fun rejectedShortcutAndSessionReleaseLeaveNoModifiersOrExtraKeyUps() {
        val events = mutableListOf<Triple<Int, Boolean, Int>>()
        var live = false
        val pointer = LinuxPointerInput(1f, { _, key, down, mask ->
            check(live)
            events.add(Triple(key.scanCode, down, mask))
        }) { 1L }
        val ctrl = requireNotNull(remoteKey(KeyEvent.KEYCODE_CTRL_LEFT))
        val enter = requireNotNull(remoteKey(KeyEvent.KEYCODE_ENTER))
        assertFalse(pointer.shortcut(ctrl, true))
        live = true
        assertTrue(pointer.shortcut(enter, true))
        pointer.release()
        pointer.shortcut(enter, false)
        assertTrue(pointer.shortcut(ctrl, true))
        pointer.release()
        pointer.shortcut(enter, true)
        pointer.shortcut(enter, false)
        assertEquals(listOf(
            Triple(0x1c, true, 0), Triple(0x1c, false, 0), Triple(0x1d, true, 1),
            Triple(0x1d, false, 0), Triple(0x1c, true, 0), Triple(0x1c, false, 0),
        ), events)
    }

    @Test
    fun absolutePressRequiresTheRequestedPixelToBeInsideTheNativePicture() {
        val pointer = LinuxPointerInput(1f) { 0L }
        val left = (344L shl 32) or 600L
        assertFalse(pointer.applyAbsoluteSeat(100, 600, left))
        assertEquals(344f, pointer.seatX, 0f)
        assertFalse(pointer.applyAbsoluteSeat(344, 600, Long.MIN_VALUE))
        assertTrue(pointer.applyAbsoluteSeat(344, 600, left))
        assertFalse(pointer.applyAbsoluteSeat(344, 0, (344L shl 32) or 135L))
        assertEquals(135f, pointer.seatY, 0f)
    }

    @Test
    fun startingANewSessionDiscardsOldPositionsAndVisibility() {
        val pointer = LinuxPointerInput(1f) { 0L }
        val visibility = mutableListOf<Boolean>()
        pointer.onSeatMoved = { _, _, visible -> visibility += visible }
        val old = GuestLaunchStatus.Cursor(0, hidden = true)
        pointer.syncCursor(old, pointer.seatRevision)
        val pending = pointer.seatRevision
        pointer.resetSeat()
        pointer.syncCursor(old, pending)
        assertFalse(pointer.hasLiveSeat)
        assertTrue(pointer.applyAbsoluteSeat(0, 0, 0L))
        assertEquals(listOf(false, true), visibility)
    }

    @Test
    fun cursorFollowsTheSeatWhileHiddenAndRestoresAtTheLatestPosition() {
        val pointer = LinuxPointerInput(1f) { 0L }
        val events = mutableListOf<Triple<Float, Float, Boolean>>()
        pointer.onSeatMoved = { x, y, visible -> events += Triple(x, y, visible) }
        val center = GuestLaunchStatus.Cursor((1304L shl 32) or 600L, hidden = false)
        val edge = GuestLaunchStatus.Cursor((2182L shl 32) or 184L, hidden = true)
        pointer.syncCursor(center, pointer.seatRevision)
        val pending = pointer.seatRevision
        pointer.syncCursor(edge, pointer.seatRevision)
        assertTrue(pointer.hasLiveSeat)
        pointer.syncCursor(center, pending)
        pointer.syncCursor(edge.copy(hidden = false), pointer.seatRevision)
        assertEquals(listOf(
            Triple(1304f, 600f, true),
            Triple(2182f, 184f, false),
            Triple(2182f, 184f, true),
        ), events)
    }
}
