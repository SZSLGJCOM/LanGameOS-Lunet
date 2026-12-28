package com.langame.lunet

import java.io.ByteArrayOutputStream
import java.io.InputStream
import java.nio.ByteBuffer
import java.nio.charset.CodingErrorAction

/** Bound the external document before handing its exact UTF-8 text to the native validator. */
internal object SetupConfigInput {
    const val MAX_BYTES = 1024 * 1024

    fun read(input: InputStream): String {
        val output = ByteArrayOutputStream()
        val buffer = ByteArray(8192)
        while (true) {
            val n = input.read(buffer)
            if (n < 0) break
            require(output.size() + n <= MAX_BYTES) { uiText(R.string.setup_input_too_large) }
            output.write(buffer, 0, n)
        }
        require(output.size() > 0) { uiText(R.string.setup_input_empty) }
        return Charsets.UTF_8.newDecoder().onMalformedInput(CodingErrorAction.REPORT)
            .onUnmappableCharacter(CodingErrorAction.REPORT).decode(ByteBuffer.wrap(output.toByteArray())).toString()
    }
}
