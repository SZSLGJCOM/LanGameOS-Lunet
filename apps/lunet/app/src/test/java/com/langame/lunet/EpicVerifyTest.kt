package com.langame.lunet

import java.io.ByteArrayOutputStream
import java.io.File
import java.nio.ByteBuffer
import java.nio.ByteOrder.LITTLE_ENDIAN
import java.nio.file.Files
import java.security.MessageDigest
import java.util.zip.DeflaterOutputStream
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Assume.assumeNoException
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

class EpicVerifyTest {
    @get:Rule val temporary = TemporaryFolder()
    private val game by lazy { temporary.newFolder("Game").canonicalFile }
    private val manifest by lazy {
        File(game, ".egstore/0123456789ABCDEF0123456789ABCDEF.manifest").apply { parentFile!!.mkdirs() }
    }

    private fun verify() = EpicVerify.check(game, { true }) { _, _ -> }
    private fun install(name: String, bytes: String) = File(game, name).apply {
        parentFile!!.mkdirs()
        writeText(bytes)
    }

    @Test fun compressedAndStoredListsCheckOnlyNamedFilesAndRespectInstallTags() {
        val primary = install("Game.exe", "abc")
        val data = install("Content/音频.pak", "abc")
        val save = install("Saved/SaveGames/profile.sav", "mine")
        for (version in 0..2) {
            manifest.writeBytes(build(version = version, compressed = version != 0))
            assertEquals(EpicVerifyResult(2, 0, 1, 1, null), verify())
        }
        install("empty.dat", "")
        install("Extra/English.pak", "abc")
        val progress = mutableListOf<Pair<Int, Int>>()
        val complete = EpicVerify.check(game, { true }) { done, total -> progress += done to total }
        assertEquals(EpicVerifyResult(4, 0, 0, 0, null), complete)
        assertEquals((0..4).map { it to 4 }, progress)
        primary.writeText("abd") // Same length, different SHA-1.
        data.writeText("abcXYZ") // Correct prefix with trailing bytes.
        assertEquals(EpicVerifyResult(4, 2, 0, 0, null), verify())
        assertEquals("mine", save.readText())
        assertEquals("abd", primary.readText())
    }

    @Test fun missingAndAmbiguousManifestsNeverProduceSuccess() {
        assertEquals(EpicVerifyIssue.NO_MANIFEST, verify().issue)
        manifest.writeBytes(build())
        install(".egstore/11111111111111111111111111111111.manifest", "other version")
        assertEquals(EpicVerifyIssue.AMBIGUOUS, verify().issue)
    }

    @Test fun legacyJsonAcceptsDecimalByteStringsAndRejectsOutOfRangeBytesAndDuplicateKeys() {
        val json = """
            {"FileManifestList":[{"Filename":"Game.exe",
            "FileHash":"169153062054071006129106186062037113120080194108156208216157",
            "FileChunkParts":[{"Size":"003000000000"}],"InstallTags":["English"]}]}
        """.trimIndent()
        manifest.writeText("\uFEFF$json")
        assertEquals(EpicVerifyResult(0, 0, 0, 1, null), verify())
        install("Game.exe", "abc")
        assertEquals(EpicVerifyResult(1, 0, 0, 0, null), verify())
        manifest.writeText(json.replace("169153", "999153"))
        assertEquals(EpicVerifyIssue.INVALID, verify().issue)
        manifest.writeText(json.replace("\"Filename\":", "\"Filename\":\"x\",\"Filename\":"))
        assertEquals(EpicVerifyIssue.INVALID, verify().issue)
    }

    @Test fun malformedOrUnsupportedManifestsAreRejectedBeforeHashingAnyFile() {
        install("Game.exe", "abc")
        val valid = build()
        val invalid = listOf(
            valid.copyOf(30),
            valid.copyOf(valid.size - 1),
            valid.copyOf(valid.size + 1).apply { ByteBuffer.wrap(this).order(LITTLE_ENDIAN).putInt(12, size - 41) },
            valid.copyOf().apply {
                val header = ByteBuffer.wrap(this).order(LITTLE_ENDIAN)
                header.putInt(8, header.getInt(8) - 1)
            },
            valid.copyOf().apply { this[16] = (this[16].toInt() xor 1).toByte() },
            valid.copyOf().apply { this[36] = 2 }, // Encrypted
            valid.copyOf().apply { ByteBuffer.wrap(this).order(LITTLE_ENDIAN).putInt(8, Int.MAX_VALUE) },
            build(version = 3),
            build(fileCount = Int.MAX_VALUE),
            build(first = "extra/ENGLISH.PAK"), // Duplicate under Windows case folding
            build(first = "../outside"),
            build(first = "C:\\users\\player\\outside"),
            build(first = "/absolute"),
            build(first = "data:file"),
            build(first = ".egstore/private"),
            build(first = "Saved/SaveGames/player.sav"),
        )
        for ((index, bytes) in invalid.withIndex()) {
            manifest.writeBytes(bytes)
            val result = verify()
            assertTrue("invalid manifest $index", result.issue in setOf(EpicVerifyIssue.INVALID, EpicVerifyIssue.UNSUPPORTED))
            assertEquals(0, result.checked)
        }
    }

    @Test fun cancellationReturnsPartialCounts() {
        manifest.writeBytes(build())
        install("Game.exe", "abc")
        var run = true
        val result = EpicVerify.check(game, { run }) { done, _ -> if (done == 1) run = false }
        assertEquals(EpicVerifyResult(1, 0, 0, 0, EpicVerifyIssue.CANCELLED), result)
        assertEquals(EpicVerifyIssue.CANCELLED, EpicVerify.check(game, { false }) { _, _ -> error("cancelled") }.issue)
    }

    @Test fun linkedParentIsNeverTreatedAsGameContent() {
        val outside = temporary.newFolder("Other")
        File(outside, "Game.exe").writeText("abc")
        manifest.writeBytes(build(first = "linked/Game.exe"))
        try {
            Files.createSymbolicLink(File(game, "linked").toPath(), outside.toPath())
        } catch (e: Exception) {
            assumeNoException("Creating symbolic links requires local privileges", e)
        }
        assertEquals(EpicVerifyIssue.INVALID, verify().issue)
    }

    /** Four fixed payloads. Game.exe spans two parts, the second path is UTF-16, the last file is empty. */
    private fun build(
        version: Int = 0, compressed: Boolean = true, first: String = "Game.exe", fileCount: Int = 4,
    ): ByteArray {
        fun sha(bytes: ByteArray) = MessageDigest.getInstance("SHA-1").digest(bytes)
        val content = sha("abc".toByteArray())
        val data = ByteBuffer.allocate(2048).order(LITTLE_ENDIAN)
        fun string(text: String) {
            val bytes = text.toByteArray()
            data.putInt(bytes.size + 1).put(bytes).put(0)
        }
        fun section(write: () -> Unit) {
            val start = data.position()
            data.putInt(0)
            write()
            data.putInt(start, data.position() - start)
        }
        fun part(offset: Int, size: Int) {
            data.putInt(28).put(ByteArray(16) { 1 }).putInt(offset).putInt(size)
        }
        section {
            data.put(0).putInt(18).put(0).putInt(1)
            string("sample")
            string("1.0")
            string("Game.exe")
            repeat(5) { data.putInt(0) }
        }
        section {
            data.put(0).putInt(1).put(ByteArray(16) { 1 }).putLong(0).put(content).put(0).putInt(3).putLong(3)
        }
        section {
            data.put(version.toByte()).putInt(fileCount)
            string(first)
            val wideName = "Content\\音频.pak\u0000"
            data.putInt(-wideName.length).put(wideName.toByteArray(Charsets.UTF_16LE))
            string("Extra/English.pak")
            string("empty.dat")
            repeat(4) { data.putInt(0) } // Symlink targets
            data.put(content).put(content).put(content).put(sha(byteArrayOf()))
            data.putInt(0) // Four flag bytes
            data.putInt(0).putInt(0).putInt(1)
            string("English")
            data.putInt(0)
            data.putInt(2)
            part(0, 1)
            part(1, 2)
            repeat(2) {
                data.putInt(1)
                part(0, 3)
            }
            data.putInt(0)
            if (version >= 1) {
                data.putInt(1).put(ByteArray(16)).putInt(0).putInt(0).putInt(0)
                repeat(4) { string("application/octet-stream") }
            }
            if (version >= 2) data.put(ByteArray(128))
        }
        section { data.put(0).putInt(0) }
        val raw = data.array().copyOf(data.position())
        val packed = if (!compressed) raw else ByteArrayOutputStream().also { out ->
            DeflaterOutputStream(out).use { it.write(raw) }
        }.toByteArray()
        return ByteBuffer.allocate(41 + packed.size).order(LITTLE_ENDIAN)
            .putInt(0x44bec00c).putInt(41).putInt(raw.size).putInt(packed.size)
            .put(sha(raw)).put((if (compressed) 1 else 0).toByte()).putInt(18).put(packed).array()
    }
}
