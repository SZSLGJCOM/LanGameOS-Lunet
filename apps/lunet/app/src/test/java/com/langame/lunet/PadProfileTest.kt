package com.langame.lunet

import android.view.KeyEvent
import kotlin.math.abs
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test

class PadProfileTest {
    private val controls = listOf(
        PadControl("A", "A", PadKind.Button, 0.85f, 0.70f, 0.14f, keyCode = KeyEvent.KEYCODE_BUTTON_A),
        PadControl("RSTICK", "", PadKind.Stick, 0.66f, 0.75f, 0.21f, axisX = 11, axisY = 14),
        ScreenPadLayout.DEFAULT_MENU,
    )

    @Test
    fun movieGamesKeepTouchAndOnlyTheFirstNeedsMouseEmulation() {
        for (game in listOf("3478050", "4148240")) {
            val key = ScreenPadLayout.key(game, null)
            val profile = requireNotNull(PadProfile.gameDefault(key, "builtIn", customized = false))
            assertTrue(profile.allowPointer)
            assertFalse(profile.leftWasd)
            if (game == "3478050") {
                assertTrue(profile.rightMouse)
                assertEquals(mapOf(KeyEvent.KEYCODE_BUTTON_A to PadBinding.mouse(0),
                    KeyEvent.KEYCODE_BUTTON_B to PadBinding.mouse(1)), profile.bindings)
            } else {
                assertFalse(profile.hasMapping)
                assertEquals(PadProfile(), profile)
            }
            assertEquals(PadProfile(), profile.clearMapping())
            assertEquals(null, PadProfile.gameDefault(key, "builtIn", customized = true))
            for (source in listOf("game", "default", "")) {
                assertEquals(null, PadProfile.gameDefault(key, source, customized = false))
            }
            assertEquals(null, PadProfile.gameDefault(ScreenPadLayout.key(null, game), "builtIn", false))
        }
        assertEquals(null, PadProfile.gameDefault(ScreenPadLayout.key("620", null), "builtIn", false))
        assertEquals(null, PadProfile.gameDefault(ScreenPadLayout.key(null, null), "builtIn", false))
    }

    @Test
    fun genrePresetsKeepVisibleTargetsDistinctAndTheDpadContinuous() {
        val sourceNames = listOf("A", "B", "X", "Y", "L1", "R1", "L2", "R2", "THUMBL", "THUMBR",
            "START", "SELECT", "DPAD_UP", "DPAD_DOWN", "DPAD_LEFT", "DPAD_RIGHT")
        val buttons = sourceNames.map { PadControl(it, it, PadKind.Button, 0f, 0f, 0f) }
        val all = buttons + controls.drop(1) + PadControl("LSTICK", "", PadKind.Stick, 0f, 0f, 0f)
        assertTrue(PadProfilePreset.XBOX.placements(all, 2f).isEmpty())
        for (width in listOf(1080, 1440, 1920, 2400)) {
            val maps = PadProfilePreset.entries.filterNot { it == PadProfilePreset.XBOX }.map { preset ->
                val positions = preset.placements(all, width / 1080f)
                val moved = ScreenPadLayout.applyPlacements(all, positions)
                val layout = PadTouchLayout(moved, width, 1080)
                assertNotNull("$preset lost the D-pad", layout.cross)
                for ((index, target) in layout.targets.withIndex()) {
                    val id = target.control.id
                    assertEquals(id, layout.hit(target.x, target.y)?.control?.id)
                    assertTrue("$preset $id too small", target.control.size >= ScreenPadLayout.MIN_SIZE)
                    assertTrue("$preset $id clipped", target.x >= target.halfWidth && target.y >= target.halfHeight &&
                        target.x + target.halfWidth <= width && target.y + target.halfHeight <= 1080)
                    for (other in layout.targets.take(index)) {
                        if (id.startsWith("DPAD_") && other.control.id.startsWith("DPAD_")) continue
                        assertTrue("$preset $width $id overlaps ${other.control.id}",
                            abs(target.x - other.x) >= target.halfWidth + other.halfWidth ||
                                abs(target.y - other.y) >= target.halfHeight + other.halfHeight)
                    }
                }
                positions
            }
            assertEquals(4, maps.distinct().size)
        }
    }

    @Test
    fun keyboardTemplateIncludesAnalogAndDigitalAlternativesAndKeepsAppearance() {
        val original = PadProfile(skin = PadSkin.MONO, allowPointer = false)
        val example = original.keyboardExample()
        assertEquals(16, example.bindings.size)
        assertEquals(0, example.bindings[KeyEvent.KEYCODE_BUTTON_R2]?.mouse)
        assertEquals(1, example.bindings[KeyEvent.KEYCODE_BUTTON_L2]?.mouse)
        assertEquals(RemoteKey(0x39), example.bindings[KeyEvent.KEYCODE_BUTTON_A]?.key)
        assertEquals(RemoteKey(0x4d, true), example.bindings[KeyEvent.KEYCODE_DPAD_RIGHT]?.key)
        assertTrue(example.leftWasd && example.rightMouse)
        assertFalse(example.allowPointer)
        assertEquals(original, example.clearMapping())
        for (profile in listOf(original, example, PadProfile())) {
            assertEquals(profile, PadProfileCodec.readSettings(PadProfileCodec.settings(profile)))
        }
    }

    @Test
    fun interchangedLayoutPreservesBindingSkinOpacityAndOnlyMovesMatchingControls() {
        val profile = PadProfile(skin = PadSkin.ARCADE, allowPointer = false).keyboardExample()
        val code = PadProfileCodec.share(profile, controls, 0.67)
        val imported = PadProfileCodec.readShare(code, controls.reversed())
        assertEquals(profile, imported.profile)
        assertEquals(0.67, imported.opacity, 0.0)
        assertEquals(PadPlacement(0.85f, 0.70f, 0.14f), imported.placements["A"])
        assertEquals(controls.map { it.id }.toSet(), imported.placements.keys)
        assertEquals(code, PadProfileCodec.share(profile, controls.reversed(), 0.67))
        val swapped = controls.first().copy(keyCode = KeyEvent.KEYCODE_BUTTON_B)
        for (different in listOf(controls.drop(1), controls + controls.first().copy(id = "other"),
            listOf(swapped) + controls.drop(1))) {
            assertThrows(IllegalArgumentException::class.java) { PadProfileCodec.readShare(code, different) }
        }
    }

    @Test
    fun unknownKeysDuplicatesSystemBindingsAndCorruptCodesAreRejected() {
        for (invalid in listOf("1|XBOX|001|96=K3", "1|XBOX|001|96=K26", "1|XBOX|001|96=M3",
            "1|XBOX|001|96=K62,96=K29", "1|XBOX|001|42=K62", "2|MONO|001|", "1|XBOX|1011|",
            "1|UNSUPPORTED|001|", "1|XBOX|010|96=K29;K31")) {
            assertThrows(IllegalArgumentException::class.java) { PadProfileCodec.readSettings(invalid) }
        }
        val code = PadProfileCodec.share(PadProfile(), controls, 0.5)
        for (invalid in listOf(code + "x", code.dropLast(2), "x".repeat(4097), "LUNET-PAD-1.!!!.1")) {
            assertThrows(IllegalArgumentException::class.java) { PadProfileCodec.readShare(invalid, controls) }
        }
        val first = controls.first()
        for (bad in listOf(first.copy(size = Float.NaN), first.copy(x = Float.POSITIVE_INFINITY),
            first.copy(y = -0.1f), first.copy(size = 1f), controls.last())) {
            val invalid = PadProfileCodec.share(PadProfile(), listOf(bad) + controls.drop(1), 0.5)
            assertThrows(IllegalArgumentException::class.java) { PadProfileCodec.readShare(invalid, controls) }
        }
    }
}
