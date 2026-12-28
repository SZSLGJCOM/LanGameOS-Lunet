package com.langame.lunet

import com.langame.lunet.HandheldPower.Modes
import com.langame.lunet.HandheldPower.Profile
import com.langame.lunet.HandheldPower.Rejected
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test

class HandheldPowerTest {
    private class Fake(var state: Modes? = Modes(0, 4)) : HandheldPower.Device {
        override var profile: Profile? = Profile.Thor
        var permission = true
        var backup: Modes? = null
        var storageOk = true
        var accept = true
        var changeState = true
        var revokeAfterWrite = false
        val writes = mutableListOf<String>()

        override fun canWrite(): Boolean = permission
        override fun current() = state
        override fun original() = backup
        override fun saveOriginal(value: Modes?): Boolean {
            if (storageOk) backup = value
            return storageOk
        }
        private fun write(label: String, next: Modes): Boolean {
            check(permission && backup != null && profile?.accepts(next) == true)
            writes.add(label)
            if (accept && changeState) state = next
            if (revokeAfterWrite) permission = false
            return accept
        }
        override fun writePerformance(mode: Int) = write("power $mode", state!!.copy(performance = mode))
        override fun writeFan(mode: Int) = write("fan $mode", state!!.copy(fan = mode))
        fun choose(next: Modes) = HandheldPower.apply(this, HandheldPower.read(this), next)
    }

    @Test fun requireDocumentedManufacturerModelAndBoardTogether() {
        assertEquals(Profile.Thor, HandheldPower.profile("AYN", "AYN Thor", "kalama"))
        assertEquals(Profile.Thor, HandheldPower.profile("odin", "AYN THOR", "kalama"))
        assertNull(HandheldPower.profile("AYN", "AYN Thor Lite", "kalama"))
        assertNull(HandheldPower.profile("Other", "AYN Thor", "kalama"))
        assertNull(HandheldPower.profile("Odin", "AYN Thor", "other"))
        assertEquals(Profile.Duo, HandheldPower.profile("Moorechip", "Retroid Pocket Duo", "sun"))
        assertEquals(Profile.Nova, HandheldPower.profile("Moorechip", "Retroid Pocket Nova", "kalama"))
        assertNull(HandheldPower.profile("Moorechip", "Retroid Pocket Duo", "kalama"))
        assertNull(HandheldPower.profile("Moorechip", "Retroid Pocket Duo Lite", "sun"))
        assertNull(HandheldPower.profile("Moorechip", "Retroid Pocket 6", "kalama"))
        assertNull(HandheldPower.profile("AYN", "Retroid Pocket Nova", "kalama"))
        assertEquals("", Profile.Thor.undoPrefix)
        assertEquals(3, Profile.entries.map { it.undoPrefix }.distinct().size)
    }

    @Test fun retroidCoolingConstraintsAndRestorationAreModelSpecific() {
        assertTrue(Profile.Thor.accepts(Modes(1, 0)))
        assertTrue(Profile.Thor.accepts(Modes(2, 1)))
        for (model in listOf(Profile.Duo, Profile.Nova)) {
            val device = Fake(Modes(0, 1)).apply { profile = model }
            for (target in listOf(Modes(1, 0), Modes(2, 1), Modes(1, 2))) {
                assertThrows(Rejected::class.java) { device.choose(target) }
            }
            assertTrue(device.writes.isEmpty())
            device.choose(Modes(2, 4))
            device.choose(device.backup!!)
            assertEquals(listOf("fan 4", "power 2", "power 0", "fan 1"), device.writes)
            assertNull(device.backup)
        }
    }

    @Test fun staleModelOrUnknownFirmwareCannotWrite() {
        val device = Fake().apply { profile = Profile.Duo }
        val before = HandheldPower.read(device)
        device.profile = Profile.Nova
        assertThrows(Rejected::class.java) { HandheldPower.apply(device, before, Modes(1, 4)) }
        device.state = Modes(2, 1)
        assertThrows(Rejected::class.java) { device.choose(Modes(0, 4)) }
        assertTrue(device.writes.isEmpty())
        assertNull(device.backup)
    }

    @Test fun missingKeysPermissionUnknownModesAndFailedBackupBlockWrites() {
        for (device in listOf(Fake(null), Fake(Modes(1, 2)), Fake(Modes(3, 4)),
            Fake().apply { profile = null }, Fake().apply { permission = false },
            Fake().apply { storageOk = false })) {
            assertThrows(Rejected::class.java) { device.choose(Modes(1, 4)) }
            assertTrue(device.writes.isEmpty())
            assertNull(device.backup)
        }
    }

    @Test fun systemGrantNeverReplaysAnOldSelectionAndStaleValuesAreNotOverwritten() {
        val device = Fake().apply { permission = false }
        val before = HandheldPower.read(device)
        device.permission = true
        assertThrows(Rejected::class.java) { HandheldPower.apply(device, before, Modes(1, 4)) }
        val approved = HandheldPower.read(device)
        device.state = Modes(0, 1)
        assertThrows(Rejected::class.java) { HandheldPower.apply(device, approved, Modes(1, 4)) }
        assertTrue(device.writes.isEmpty())
    }

    @Test fun noHighPerformanceWithFanOffOrUnconfiguredCustomMode() {
        val device = Fake()
        for (target in listOf(Modes(2, 0), Modes(0, 6), Modes(1, 3), Modes(3, 4))) {
            assertThrows(Rejected::class.java) { device.choose(target) }
        }
        assertTrue(device.writes.isEmpty())
    }

    @Test fun preserveFirstBackupAndRestoreInSafeOrderAfterSeveralChanges() {
        val device = Fake(Modes(0, 0))
        device.choose(Modes(0, 4))
        device.choose(Modes(2, 4))
        assertEquals(Modes(0, 0), device.backup)
        device.choose(device.backup!!)
        assertEquals(listOf("fan 4", "power 2", "power 0", "fan 0"), device.writes)
        assertEquals(Modes(0, 0), device.state)
        assertNull(device.backup)
    }

    @Test fun failedWriteOrMismatchedReadbackCannotClaimSuccess() {
        for (device in listOf(Fake().apply { accept = false }, Fake().apply { changeState = false })) {
            assertThrows(Rejected::class.java) { device.choose(Modes(1, 4)) }
            assertEquals(Modes(0, 4), device.state)
            assertEquals(Modes(0, 4), device.backup)
        }
    }

    @Test fun interruptedRestoreKeepsOriginalCustomModeUntilBothKeysConfirmed() {
        val device = Fake(Modes(0, 0)).apply { backup = Modes(2, 6); revokeAfterWrite = true }
        assertThrows(Rejected::class.java) { device.choose(device.backup!!) }
        assertEquals(listOf("fan 6"), device.writes)
        assertEquals(Modes(2, 6), device.backup)
        device.permission = true
        device.revokeAfterWrite = false
        device.choose(device.backup!!)
        assertEquals(listOf("fan 6", "power 2"), device.writes)
        assertEquals(Modes(2, 6), device.state)
        assertNull(device.backup)
    }
}
