package com.langame.lunet

import java.io.InputStream
import java.io.Reader
import java.nio.charset.CharacterCodingException
import java.util.Base64

/**
 * A catalog may contain thousands of games with descriptions, DLC and multiple images each.
 * Frame only the outer array (or EGLv2's items dictionary) and let MiniJson decode one record
 * at a time. A truncated export must not replace a player's existing library.
 */
internal class EpicCatalogJson private constructor(private val reader: Reader) {
    enum class Source { Classic, Modern, Library, Export }

    companion object {
        private val FORMAT: String get() = uiText(R.string.epic_invalid_format)
        private const val MAX_RECORD_CHARS = 1024 * 1024
        const val MAX_BYTES = 32 * 1024 * 1024

        fun read(input: InputStream, source: Source, entry: (Map<*, *>) -> Unit) {
            val bounded = object : InputStream() {
                var left = MAX_BYTES
                override fun read(): Int {
                    val c = input.read()
                    if (c >= 0) require(--left >= 0) { uiText(R.string.epic_library_size) }
                    return c
                }
                override fun read(bytes: ByteArray, offset: Int, length: Int): Int {
                    val n = input.read(bytes, offset, minOf(left + 1, length))
                    require(n <= left) { uiText(R.string.epic_library_size) }
                    if (n > 0) left -= n
                    return n
                }
            }.buffered()
            val bytes = if (source == Source.Classic) Base64.getMimeDecoder().wrap(bounded).buffered() else bounded
            // Windows PowerShell can redirect JSON as UTF-16 with a BOM.
            bytes.mark(2)
            val bom = (bytes.read() shl 8) or bytes.read()
            bytes.reset()
            val charset = if (bom == 0xfffe || bom == 0xfeff) Charsets.UTF_16 else Charsets.UTF_8
            try {
                val stream = EpicCatalogJson(java.io.InputStreamReader(bytes, charset.newDecoder()).buffered())
                stream.consume('\uFEFF')
                when (source) {
                    Source.Modern -> stream.catalog(entry)
                    Source.Library -> stream.library(entry)
                    Source.Classic, Source.Export -> stream.array(entry)
                }
                stream.whitespace()
                require(stream.current == -1) { FORMAT }
            } catch (e: CharacterCodingException) {
                throw IllegalArgumentException(uiText(R.string.epic_encoding), e)
            }
        }
    }

    private var current = reader.read()

    private fun whitespace() {
        while (current != -1 && current.toChar() in " \r\n\t") current = reader.read()
    }

    private fun consume(c: Char): Boolean {
        whitespace()
        if (current != c.code) return false
        current = reader.read()
        return true
    }

    private fun array(entry: (Map<*, *>) -> Unit) {
        require(consume('[')) { FORMAT }
        if (consume(']')) return
        do {
            entry(value() as? Map<*, *> ?: throw IllegalArgumentException(FORMAT))
        } while (consume(','))
        require(consume(']')) { FORMAT }
    }

    private fun catalog(entry: (Map<*, *>) -> Unit) {
        var found = false
        dictionary { name ->
            if (name == "items") {
                found = true
                dictionary {
                    val wrapper = value() as? Map<*, *>
                    val item = wrapper?.get("item") as? Map<*, *>
                    if (item != null) entry(item)
                }
            } else value()
        }
        require(found) { FORMAT }
    }

    private fun library(entry: (Map<*, *>) -> Unit) {
        var found = false
        var version: Long? = null
        dictionary { name ->
            when (name) {
                "items" -> {
                    found = true
                    array(entry)
                }
                "schemaVersion" -> version = value() as? Long
                else -> value()
            }
        }
        require(found && version == 3L) { uiText(R.string.epic_unknown_cache) }
    }

    private fun dictionary(field: (String) -> Unit) {
        require(consume('{')) { FORMAT }
        if (consume('}')) return
        val keys = HashSet<String>()
        do {
            val name = value() as? String ?: throw IllegalArgumentException(FORMAT)
            require(name.length <= 1024 && keys.size < 32_768 && keys.add(name) && consume(':')) { FORMAT }
            field(name)
        } while (consume(','))
        require(consume('}')) { FORMAT }
    }

    private fun value(): Any? {
        whitespace()
        var quoted = false
        var escape = false
        var depth = 0
        val raw = StringBuilder()
        while (current != -1) {
            val c = current.toChar()
            if (!quoted && depth == 0 && c in ",:]}") break
            require(raw.length < MAX_RECORD_CHARS) { uiText(R.string.epic_metadata_large) }
            raw.append(c)
            when {
                escape -> escape = false
                quoted && c == '\\' -> escape = true
                c == '"' -> quoted = !quoted
                !quoted && (c == '{' || c == '[') -> depth++
                !quoted && (c == '}' || c == ']') -> depth--
            }
            current = reader.read()
        }
        val text = raw.toString()
        val parsed = MiniJson.parse(text, strict = true)
        require(parsed != null || text.trimEnd() == "null") { FORMAT }
        return parsed
    }
}
