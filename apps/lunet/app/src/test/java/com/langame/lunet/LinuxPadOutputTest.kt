package com.langame.lunet

import android.view.KeyEvent
import android.view.MotionEvent
import org.junit.Assert.*
import org.junit.Test

class LinuxPadOutputTest {
    private val events = mutableListOf<String>()
    private var reject = false
    private val a = KeyEvent.KEYCODE_BUTTON_A
    private val b = KeyEvent.KEYCODE_BUTTON_B
    private val up = KeyEvent.KEYCODE_DPAD_UP
    private val lt = KeyEvent.KEYCODE_BUTTON_L2
    private val pad = LinuxPadOutput(
        sendButton = { k, d -> events += "key $k $d"; !reject },
        sendStick = { axis, x, _, y -> events += "stick $axis $x $y" },
        sendTrigger = { _, x -> events += "trigger $x" },
        sendMapping = { k, d -> events += "map ${k.label} $d"; !reject },
        mouseVelocity = { x, y -> events += "mouse $x $y" },
        onLeftTrigger = { events += "aim $it" },
    )

    @Test fun pointerFallbackSharesMouseHoldsAndReleasesOnUnplug() {
        val profile = requireNotNull(PadProfile.gameDefault("game:3478050", "builtIn", false))
        pad.configure(profile, usePhysicalMouse = true)
        events.clear()
        assertTrue(pad.physicalKey(a, a, true, 3))
        assertTrue(pad.button(a, true))
        assertTrue(pad.physicalKey(a, a, false, 3))
        assertEquals(listOf("map 左键 true"), events)
        assertTrue(pad.button(a, false))
        assertTrue(pad.physicalKey(b, b, true, 3))
        assertTrue(pad.physicalKey(b, b, true, 7))
        pad.releaseDevice(3, emptyMap())
        assertFalse("map 右键 false" in events)
        pad.releaseDevice(7, emptyMap())
        assertEquals(listOf("map 左键 true", "map 左键 false", "map 右键 true", "map 右键 false"),
            events.filterNot { it.startsWith("mouse ") })
    }

    @Test fun pointerFallbackMergesRightSticksAndOnlyOverridesTheDefaultProfile() {
        val profile = requireNotNull(PadProfile.gameDefault("game:3478050", "builtIn", false))
        pad.configure(profile, usePhysicalMouse = true)
        events.clear()
        pad.motion(3, emptyMap(), rx = .8f, ry = -.5f)
        assertEquals(listOf("mouse 0.8 -0.5"), events)
        pad.stick(MotionEvent.AXIS_Z, .4f, MotionEvent.AXIS_RZ, 0f)
        assertEquals("mouse 0.8 -0.5", events.last())
        pad.releaseDevice(3, emptyMap())
        assertEquals("mouse 0.4 0.0", events.last())
        pad.stick(MotionEvent.AXIS_Z, 0f, MotionEvent.AXIS_RZ, 0f)
        assertEquals("mouse 0.0 0.0", events.last())
        assertFalse(events.any { it.startsWith("stick ") })
        // The same mappings saved by a player are for the screen pad only.
        pad.configure(profile)
        events.clear()
        pad.physicalKey(a, a, true)
        pad.motion(0, emptyMap(), rx = .6f)
        assertEquals(listOf("key $a true", "stick ${MotionEvent.AXIS_Z} 0.6 0.0"), events)
    }

    @Test fun sequelKeepsNativeConfirmationAndBackForFocusNavigation() {
        val profile = requireNotNull(PadProfile.gameDefault("game:4148240", "builtIn", false))
        pad.configure(profile, usePhysicalMouse = profile.rightMouse)
        events.clear()
        pad.physicalKey(a, a, true)
        pad.physicalKey(a, a, false)
        pad.button(b, true)
        pad.button(b, false)
        assertEquals(listOf("key $a true", "key $a false", "key $b true", "key $b false"), events)
    }

    @Test fun failedPressHasNoOwnerAndCanBeRetried() {
        reject = true
        assertFalse(pad.button(a, true))
        reject = false
        assertTrue(pad.button(a, true))
        pad.physicalKey(b, a, true)
        pad.button(a, false)
        assertEquals(listOf("key $a true", "key $a true"), events)
        pad.physicalKey(b, a, false)
        assertEquals("key $a false", events.last())
    }

    @Test fun hatAndKeyUpDoNotReleaseTouchDirection() {
        pad.button(up, true)
        pad.motion(0, emptyMap(), hatY = -1f)
        pad.physicalKey(up, up, true)
        pad.physicalKey(up, up, false)
        pad.motion(0, emptyMap())
        assertEquals(listOf("key $up true"), events)
        pad.button(up, false)
        assertEquals("key $up false", events.last())
    }

    @Test fun reversingTheHatOrMappedStickReleasesOldDirectionsFirst() {
        val down = KeyEvent.KEYCODE_DPAD_DOWN
        val left = KeyEvent.KEYCODE_DPAD_LEFT
        val right = KeyEvent.KEYCODE_DPAD_RIGHT
        pad.motion(3, emptyMap(), hatX = 1f, hatY = 1f)
        pad.motion(3, emptyMap(), hatX = -1f, hatY = -1f)
        assertEquals(listOf("key $down true", "key $right true", "key $down false", "key $right false",
            "key $up true", "key $left true"), events)

        pad.configure(PadProfile(leftWasd = true))
        events.clear()
        fun move(value: Float) = pad.stick(MotionEvent.AXIS_X, value, MotionEvent.AXIS_Y, value)
        move(1f)
        move(-1f)
        move(-1f)
        move(0f)
        assertEquals(listOf("map S true", "map D true", "map S false", "map D false",
            "map W true", "map A true", "map W false", "map A false"), events)
    }

    @Test fun rejectedHatDirectionsCanRetryWithoutReleasingAnotherSource() {
        pad.button(up, true)
        reject = true
        pad.motion(3, emptyMap(), hatY = 1f)
        reject = false
        pad.motion(3, emptyMap(), hatY = 1f)
        pad.motion(3, emptyMap(), hatY = -1f)
        pad.releaseDevice(3, emptyMap())
        val down = KeyEvent.KEYCODE_DPAD_DOWN
        assertEquals(listOf("key $up true", "key $down true", "key $down true", "key $down false"), events)
        pad.button(up, false)
        assertEquals("key $up false", events.last())
    }

    @Test fun unplugPreservesTheSecondDeviceAndTheTouchStick() {
        pad.physicalKey(a, a, true, 3)
        pad.physicalKey(a, a, true, 7)
        pad.stick(MotionEvent.AXIS_X, .4f, MotionEvent.AXIS_Y, 0f)
        pad.motion(3, emptyMap(), lx = -.8f, hatY = -1f)
        events.clear()
        pad.releaseDevice(3, emptyMap())
        assertEquals(listOf("stick 0 0.4 0.0", "key $up false"), events)
        pad.releaseDevice(7, emptyMap())
        assertEquals("key $a false", events.last())
    }

    @Test fun disconnectUsesTheMappingOfEachHeldKeyAndHat() {
        assertTrue(pad.physicalKey(a, b, true, 3))
        assertTrue(pad.physicalKey(a, a, true, 7))
        pad.motion(3, mapOf(up to lt), hatY = -1f)
        pad.releaseDevice(3, emptyMap())
        assertEquals(listOf("key $b true", "key $a true", "key $lt true", "key $b false", "key $lt false"),
            events.filter { it.startsWith("key ") })
        pad.releaseDevice(7, emptyMap())
        assertEquals("key $a false", events.last())
        events.clear()
        pad.release()
        assertFalse(events.any { it.startsWith("key ") })
    }

    @Test fun repeatedHotplugWithReusedIdsPreservesIndependentInputsAndClearsTheChord() {
        val chord = SessionMenuChord()
        val select = KeyEvent.KEYCODE_BUTTON_SELECT
        val start = KeyEvent.KEYCODE_BUTTON_START
        repeat(50) {
            events.clear()
            assertEquals(ChordDecision.Forward, chord.onKey(select, true, 3))
            assertEquals(ChordDecision.Forward, chord.onKey(start, true, 7))
            pad.physicalKey(a, a, true, 3)
            pad.physicalKey(a, a, true, 7)
            pad.motion(3, emptyMap(), lx = .8f, lt = .9f, hatY = -1f)
            pad.motion(7, emptyMap(), lx = -.4f, lt = .3f, hatY = -1f)
            chord.releaseDevice(3)
            pad.releaseDevice(3, emptyMap())
            pad.releaseDevice(3, emptyMap())
            assertFalse(pad.physicalKey(a, a, false, 3))
            assertEquals("stick 0 -0.4 0.0", events.last { it.startsWith("stick ") })
            assertEquals("trigger 0.3", events.last { it.startsWith("trigger ") })
            assertFalse(events.any { it.startsWith("key ") && it.endsWith(" false") })
            assertEquals(ChordDecision.Forward, chord.onKey(start, true, 3))
            assertEquals(ChordDecision.Open(listOf(start)), chord.onKey(select, true, 7))
            chord.releaseDevice(7)
            pad.releaseDevice(7, emptyMap())
            assertEquals("stick 0 0.0 0.0", events.last { it.startsWith("stick ") })
            assertEquals("trigger 0.0", events.last { it.startsWith("trigger ") })
            assertEquals("aim false", events.last())
            assertEquals(listOf("key $a true", "key $up true", "key $a false", "key $up false"),
                events.filter { it.startsWith("key ") })
            chord.reset()
            pad.release()
        }
    }

    @Test fun diagonalAndTwoBindingsHaveIndependentOwnership() {
        val w = PadBinding.keyboard(KeyEvent.KEYCODE_W)
        pad.configure(PadProfile(bindings = mapOf(a to w, b to w), leftWasd = true, rightMouse = true))
        events.clear()
        pad.button(a, true)
        pad.button(b, true)
        pad.stick(MotionEvent.AXIS_X, 1f, MotionEvent.AXIS_Y, -1f)
        pad.button(a, false)
        pad.button(b, false)
        assertEquals(listOf("map W true", "map D true"), events)
        pad.stick(MotionEvent.AXIS_Z, .5f, MotionEvent.AXIS_RZ, -.5f)
        assertEquals("mouse 0.5 -0.5", events.last())
        pad.configure(PadProfile())
        assertEquals(listOf("mouse 0.0 0.0", "map W false", "map D false", "aim false"), events.takeLast(4))
        pad.button(a, true)
        assertEquals("key $a true", events.last())
    }

    @Test fun deviceDeadZoneStopsDriftAndPreservesSmallDeliberateMoves() {
        fun move(x: Float, y: Float) = pad.motion(3, emptyMap(), stickAxis(x, .1f), stickAxis(y, .05f))
        move(-.1f, .05f)
        move(.08f, -.01f)
        assertTrue(events.isEmpty())
        move(.08f, -.06f)
        move(-.03f, .05f)
        move(0f, 0f)
        assertEquals(listOf("stick 0 0.0 -0.06", "stick 0 0.0 0.0"), events)
        assertEquals(.03f, stickAxis(.03f, 0f), 0f)
    }

    @Test fun physicalNeutralAndGyroDoNotCancelTheHeldStick() {
        pad.stick(MotionEvent.AXIS_Z, .8f, MotionEvent.AXIS_RZ, 0f)
        pad.motion(0, emptyMap())
        pad.gyro(.4f, .2f)
        pad.gyro(0f, 0f)
        pad.stick(MotionEvent.AXIS_Z, 0f, MotionEvent.AXIS_RZ, 0f)
        val z = MotionEvent.AXIS_Z
        assertEquals(listOf("stick $z 0.8 0.0", "stick $z 1.0 0.2", "stick $z 0.8 0.0", "stick $z 0.0 0.0"), events)
    }

    @Test fun releasingTheDigitalTriggerRestoresPhysicalPressure() {
        pad.button(lt, true)
        pad.motion(0, emptyMap(), lt = .5f)
        assertFalse(events.any { it.startsWith("trigger") })
        pad.button(lt, false)
        assertEquals(listOf("trigger 0.5", "aim true"), events.takeLast(2))
        pad.motion(0, emptyMap())
        assertEquals(listOf("trigger 0.0", "aim false"), events.takeLast(2))
    }

    @Test fun analogTriggerNeverJumpsToFullPressureOnDuplicateKeyEvents() {
        assertTrue(pad.physicalKey(lt, lt, true, 3, hasTriggerAxis = true))
        assertTrue(events.isEmpty())
        pad.motion(3, emptyMap(), lt = .4f)
        pad.motion(3, emptyMap(), lt = .7f)
        assertTrue(pad.physicalKey(lt, lt, false, 3))
        pad.physicalKey(lt, lt, true, 3)
        pad.motion(3, emptyMap())
        pad.physicalKey(lt, lt, false, 3)
        assertEquals(listOf("trigger 0.4", "trigger 0.7", "trigger 0.0"), events.filter { it.startsWith("trigger") })
        assertEquals("aim false", events.last())
    }

    @Test fun digitalOnlyTriggerAndAnalogPadAreIndependentAcrossHotplug() {
        val rt = KeyEvent.KEYCODE_BUTTON_R2
        pad.motion(3, emptyMap(), rt = .5f)
        pad.physicalKey(rt, rt, true, 7)
        pad.motion(7, emptyMap())
        pad.motion(3, emptyMap(), rt = .3f)
        pad.releaseDevice(7, emptyMap())
        pad.releaseDevice(3, emptyMap())
        pad.physicalKey(rt, rt, true, 3)
        pad.physicalKey(rt, rt, false, 3)
        assertEquals(listOf("trigger 0.5", "trigger 1.0", "trigger 0.3", "trigger 0.0",
            "trigger 1.0", "trigger 0.0"), events)
    }

    @Test fun triggerRemapOwnsItsAcceptedKeyUntilRelease() {
        assertTrue(pad.physicalKey(lt, a, true, 3, hasTriggerAxis = true))
        assertTrue(pad.physicalKey(lt, lt, false, 3))
        assertEquals(listOf("key $a true", "key $a false"), events)
    }

    @Test fun remappedTriggerUsesOneButtonAcrossAnalogDigitalAndHotplug() {
        val remap = mapOf(lt to a)
        pad.motion(3, remap, lt = .4f)
        pad.motion(3, remap, lt = .23f)
        assertTrue(pad.physicalKey(lt, a, true, 3, hasTriggerAxis = true))
        pad.motion(7, remap, lt = .6f)
        pad.releaseDevice(3, remap)
        assertEquals(listOf("key $a true"), events)
        pad.releaseDevice(7, remap)
        assertEquals(listOf("key $a true", "key $a false"), events)
    }

    @Test fun swappedTriggersPreservePressureAndIgnoreDuplicateDigitalEdges() {
        val rt = KeyEvent.KEYCODE_BUTTON_R2
        val remap = mapOf(lt to rt, rt to lt)
        assertTrue(pad.physicalKey(lt, rt, true, 3, hasTriggerAxis = true))
        pad.motion(3, remap, lt = .4f)
        assertTrue(pad.physicalKey(lt, rt, false, 3))
        pad.motion(3, remap, rt = .6f)
        pad.motion(3, remap)
        assertEquals(listOf("trigger 0.4", "trigger 0.6", "aim true", "trigger 0.0", "trigger 0.0", "aim false"),
            events)
    }
}
