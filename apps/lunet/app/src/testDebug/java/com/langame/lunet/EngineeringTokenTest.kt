package com.langame.lunet

import java.io.File
import java.nio.file.Files
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class EngineeringTokenTest {
    private val directory: File = Files.createTempDirectory("lunet-engineering-token").toFile()
    private val file get() = File(directory, EngineeringToken.FILE_NAME)

    @After
    fun cleanUp() {
        directory.deleteRecursively()
    }

    @Test
    fun firstCheckGeneratesAPrivateRandomTokenAndRejectsTheCaller() {
        assertFalse(EngineeringToken.matchesIn(directory, "anything"))
        val token = file.readText()
        assertTrue(Regex("^[0-9a-f]{64}$").matches(token))
        assertTrue(EngineeringToken.matchesIn(directory, token))
        assertEquals(token, file.readText())
    }

    @Test
    fun emptyMissingAndWrongValuesAreRejected() {
        assertFalse(EngineeringToken.matchesIn(directory, null))
        val token = file.readText()
        assertFalse(EngineeringToken.matchesIn(directory, ""))
        assertFalse(EngineeringToken.matchesIn(directory, token.dropLast(1)))
        assertFalse(EngineeringToken.matchesIn(directory, token.uppercase()))
    }

    @Test
    fun separateDevicesGetDifferentTokens() {
        val other = Files.createTempDirectory("lunet-engineering-token-other").toFile()
        try {
            EngineeringToken.matchesIn(directory, null)
            EngineeringToken.matchesIn(other, null)
            assertNotEquals(file.readText(), File(other, EngineeringToken.FILE_NAME).readText())
        } finally {
            other.deleteRecursively()
        }
    }

    @Test
    fun hostProvisionedTokenIsUsedAndMalformedFilesFailClosed() {
        val provisioned = "ab".repeat(32)
        file.writeText(provisioned + "\n")
        assertTrue(EngineeringToken.matchesIn(directory, provisioned))
        file.writeText("short")
        assertFalse(EngineeringToken.matchesIn(directory, "short"))
        assertEquals("short", file.readText())
    }
}
