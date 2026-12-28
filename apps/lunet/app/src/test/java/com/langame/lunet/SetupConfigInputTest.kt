package com.langame.lunet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertThrows
import org.junit.Test
import java.nio.charset.CharacterCodingException

class SetupConfigInputTest {
    @Test fun preservesSignedTextExactly() {
        val text = "{\r\n  \"catalog\": \"中文\\n\"\r\n}\n"
        assertEquals(text, SetupConfigInput.read(text.byteInputStream()))
    }

    @Test fun refusesOversizedOrEmptyDocuments() {
        assertThrows(IllegalArgumentException::class.java) { SetupConfigInput.read(ByteArray(SetupConfigInput.MAX_BYTES + 1).inputStream()) }
        assertThrows(IllegalArgumentException::class.java) { SetupConfigInput.read(ByteArray(0).inputStream()) }
    }

    @Test fun rejectsBrokenUtf8InsteadOfChangingSignedBytes() {
        assertThrows(CharacterCodingException::class.java) { SetupConfigInput.read(byteArrayOf(0xc3.toByte(), 0x28).inputStream()) }
    }
}
