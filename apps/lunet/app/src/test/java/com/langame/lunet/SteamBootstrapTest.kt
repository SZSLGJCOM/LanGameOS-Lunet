package com.langame.lunet

import org.junit.Assert.*
import org.junit.Test
import java.io.File
import java.io.IOException
import java.net.URL
import java.nio.file.Files
import java.security.MessageDigest
import java.util.zip.ZipEntry
import java.util.zip.ZipOutputStream

class SteamBootstrapTest {
    private val name = "bins_linuxarm64_linuxarm64.zip." + "a".repeat(40)
    private val digest = "b".repeat(64)

    private fun manifest(file: String = name, size: String = "110587861", sha: String = digest): String = """
        "linuxarm64" {
            "version" "1794536281"
            "steam_steamrt_linuxarm64" { "file" "wrong-x86_64-package" }
            "bins_linuxarm64_linuxarm64" { "file" "$file" "size" "$size" "sha2" "$sha" }
        }
        "kvsign2" { "linuxarm64" "not-verified-by-this-installer" }
        "kvsignatures" { "linuxarm64" "not-verified-by-this-installer" }
    """.trimIndent()

    @Test fun selectsActualArm64PackageAndAcceptsValveSignatureMetadata() {
        val pkg = SteamBootstrap.parseManifest(manifest())
        assertEquals(name, pkg.file)
        assertEquals(110587861L, pkg.size)
        assertEquals(digest, pkg.sha256)
        assertEquals("https://client-update.steamstatic.com/$name", pkg.address(SteamCdn.PRIMARY))
    }

    @Test fun onlyValvePackageRoutesCanSupplyArchiveRanges() {
        for (host in SteamCdn.hosts) {
            val url = URL("https://$host/$name")
            assertTrue(SteamCdn.allows(url, manifest = false))
            assertEquals(host == SteamCdn.PRIMARY, SteamCdn.allows(url, manifest = true))
        }
        for (url in listOf("http://client-update.steamstatic.com/", "https://client-update.steamstatic.com.bad.example/",
            "https://other@client-update.akamai.steamstatic.com/", "https://client-update.fastly.steamstatic.com:8080/")) {
            assertFalse(SteamCdn.allows(URL(url), manifest = false))
        }
        assertTrue(SteamCdn.matchesRange("bytes 32-63/100", 32, 63, 100))
        for (value in listOf(null, "bytes 31-63/100", "bytes 32-62/100", "bytes 32-63/200")) {
            assertFalse(SteamCdn.matchesRange(value, 32, 63, 100))
        }
    }

    @Test fun routeSelectionKeepsOnlyAnEntireSuccessfulSample() {
        val bytes = ByteArray(SteamCdn.SAMPLE_BYTES) { it.toByte() }
        val sample = SteamCdn.fastest(listOf("offline", "short", "ready")) {
            when (it) {
                "offline" -> throw IOException()
                "short" -> byteArrayOf(1)
                else -> bytes
            }
        }
        assertEquals("ready", sample?.host)
        assertArrayEquals(bytes, sample?.bytes)
        assertNull(SteamCdn.fastest(listOf("ignored-range")) { throw IOException() })
    }

    @Test fun sustainedSlowTransferYieldsToAnotherRoute() {
        val window = SteamCdn.RateWindow(0)
        assertFalse(window.slow(500_000_000L, 10))
        assertFalse(window.slow(8_000_000_000L, 2_000_000L))
        assertTrue(window.slow(16_000_000_000L, 2_250_000L))
    }

    @Test fun rejectsMalformedAmbiguousOrUnsafeManifest() {
        val bad = listOf(
            manifest(file = "../$name"), manifest(file = "https://example.com/$name"),
            manifest(size = "0"), manifest(size = "536870913"), manifest(size = "-1"),
            manifest(sha = "BAD"), manifest().dropLast(1),
            manifest().replace("\"size\" \"110587861\"", "\"size\" \"1\" \"size\" \"110587861\""),
            manifest().replace("\"bins_linuxarm64_linuxarm64\"", "\"not_the_updater\""),
        )
        for (text in bad) expectIo { SteamBootstrap.parseManifest(text) }
    }

    private fun elf(machine: Int = 183): ByteArray = ByteArray(128).apply {
        this[0] = 0x7f; this[1] = 'E'.code.toByte(); this[2] = 'L'.code.toByte(); this[3] = 'F'.code.toByte()
        this[4] = 2; this[5] = 1; this[6] = 1; this[16] = 3
        this[18] = machine.toByte(); this[19] = (machine shr 8).toByte()
    }

    private fun archive(root: File, files: Map<String, ByteArray>): Pair<File, SteamBootstrap.Package> {
        val file = File(root, "download.zip")
        ZipOutputStream(file.outputStream()).use { zip ->
            files.forEach { (name, data) ->
                zip.putNextEntry(ZipEntry(name)); zip.write(data); zip.closeEntry()
            }
        }
        val sha = MessageDigest.getInstance("SHA-256").digest(file.readBytes()).joinToString("") { "%02x".format(it) }
        return file to SteamBootstrap.Package(name, file.length(), sha)
    }

    private fun scratch(block: (File) -> Unit) {
        val root = Files.createTempDirectory("lunet-steam-bootstrap-").toFile()
        try { block(root) } finally { root.deleteRecursively() }
    }

    @Test fun extractsOnlyValidatedSeedAndLeavesUserDataUntouched() = scratch { root ->
        val steam = File(root, "steam").apply { mkdirs() }
        val save = File(steam, "userdata/save.dat").apply { requireNotNull(parentFile).mkdirs(); writeText("keep save") }
        val (zip, pkg) = archive(root, mapOf(
            SteamBootstrap.SEED_PATH to elf(), "userdata/save.dat" to "replace".toByteArray(),
            "../escaped" to "no".toByteArray(), "steamrt64/steam" to elf(62),
        ))
        SteamBootstrap.installArchive(steam, zip, pkg)
        assertTrue(SteamBootstrap.ready(steam))
        assertArrayEquals(elf(), File(steam, SteamBootstrap.SEED_PATH).readBytes())
        assertEquals("keep save", save.readText())
        assertFalse(File(root, "escaped").exists())
        assertFalse(File(steam, "steamrt64").exists())
        assertEquals(listOf("steam"), File(steam, "steamrtarm64").list()!!.toList())
    }

    @Test fun wrongHashOrSizeNeverPublishesSeed() = scratch { root ->
        val steam = File(root, "steam")
        val (zip, pkg) = archive(root, mapOf(SteamBootstrap.SEED_PATH to elf()))
        expectIo { SteamBootstrap.installArchive(steam, zip, pkg.copy(sha256 = "0".repeat(64))) }
        expectIo { SteamBootstrap.installArchive(steam, zip, pkg.copy(size = pkg.size + 1)) }
        assertFalse(File(steam, SteamBootstrap.SEED_PATH).exists())
    }

    @Test fun rejectsX86SeedEvenWhenArchiveHashAndNameAreCorrect() = scratch { root ->
        val steam = File(root, "steam")
        val (zip, pkg) = archive(root, mapOf(SteamBootstrap.SEED_PATH to elf(62)))
        expectIo { SteamBootstrap.installArchive(steam, zip, pkg) }
        assertFalse(File(steam, SteamBootstrap.SEED_PATH).exists())
        assertEquals(0, File(steam, "steamrtarm64").list()!!.size)
    }

    @Test fun missingSeedIsNotMistakenForInstalledClient() = scratch { root ->
        val steam = File(root, "steam")
        val (zip, pkg) = archive(root, mapOf("steamrt64/steam" to elf(62)))
        expectIo { SteamBootstrap.installArchive(steam, zip, pkg) }
        assertFalse(SteamBootstrap.ready(steam))
    }

    @Test fun leavingSetupKeepsTheMatchingDownloadUntilInstallationSucceeds() = scratch { root ->
        val steam = File(root, "steam").apply { mkdirs() }
        val (zip, pkg) = archive(root, mapOf(SteamBootstrap.SEED_PATH to elf()))
        val part = File(steam, ".lunet-steam-${pkg.sha256.take(16)}.zip.part")
        val bytes = zip.readBytes()
        val prefix = bytes.copyOf(32)
        part.writeBytes(prefix)
        val cancel = SteamBootstrap.Cancellation()
        assertThrows(SteamBootstrap.Cancelled::class.java) {
            SteamBootstrap.installPackage(steam, pkg, cancel) {
                assertEquals(SteamBootstrap.Phase.Download, it.phase)
                assertEquals(prefix.size.toLong(), it.bytes)
                cancel.cancel()
            }
        }
        assertArrayEquals(prefix, part.readBytes())
        assertFalse(SteamBootstrap.ready(steam))

        part.appendBytes(bytes.copyOfRange(prefix.size, bytes.size))
        SteamBootstrap.installPackage(steam, pkg, SteamBootstrap.Cancellation()) {}
        assertTrue(SteamBootstrap.ready(steam))
        assertFalse(part.exists())
    }

    @Test fun cancellationLeavesNoSeedAndRetryWorks() = scratch { root ->
        val steam = File(root, "steam")
        val (zip, pkg) = archive(root, mapOf(SteamBootstrap.SEED_PATH to elf()))
        val cancel = SteamBootstrap.Cancellation()
        expectIo {
            SteamBootstrap.installArchive(steam, zip, pkg, cancel) {
                if (it.phase == SteamBootstrap.Phase.Install) cancel.cancel()
            }
        }
        assertFalse(File(steam, SteamBootstrap.SEED_PATH).exists())
        SteamBootstrap.installArchive(steam, zip, pkg)
        assertTrue(SteamBootstrap.ready(steam))
    }

    @Test fun existingUpdaterIsNeverReplacedAndInvalidExistingFileIsPreserved() = scratch { root ->
        val steam = File(root, "steam")
        val seed = File(steam, SteamBootstrap.SEED_PATH).apply { requireNotNull(parentFile).mkdirs(); writeBytes(elf()); setExecutable(true, true) }
        val original = seed.readBytes()
        val (zip, pkg) = archive(root, mapOf(SteamBootstrap.SEED_PATH to elf().apply { this[127] = 9 }))
        SteamBootstrap.installArchive(steam, zip, pkg)
        assertArrayEquals(original, seed.readBytes())
        seed.writeText("user file")
        expectIo { SteamBootstrap.installArchive(steam, zip, pkg) }
        assertEquals("user file", seed.readText())
    }

    @Test fun extractsSeedFromValvePreambleZipWithBackslashEntries() = scratch { root ->
        // Reproduces Valve's bins_linuxarm64_linuxarm64.zip.* layout: 20-byte preamble before
        // offset 0 (`30 1d 49 ab ...`), absolute CD/LFH offsets shifted by +20, and backslash
        // directory entries (`steamrtarm64\libs/`) that Android 14+ ZipFile rejects.
        val rawZip = File(root, "raw.zip")
        val payload = elf()
        java.util.zip.ZipOutputStream(rawZip.outputStream()).use { zip ->
            zip.putNextEntry(ZipEntry("steamrtarm64\\libs/")); zip.closeEntry()
            zip.putNextEntry(ZipEntry(SteamBootstrap.SEED_PATH)); zip.write(payload); zip.closeEntry()
        }
        val raw = rawZip.readBytes()
        val preamble = ByteArray(20) { (0x30 + it).toByte() }.apply {
            this[0] = 0x30; this[1] = 0x1d; this[2] = 0x49; this[3] = 0xab.toByte()
        }
        // Shift Central Directory offsets by +20 (Valve absolute-offset style) and also test
        // unshifted SFX-style offsets.
        fun writeU32(buf: ByteArray, off: Int, v: Int) {
            buf[off] = (v and 0xff).toByte()
            buf[off + 1] = ((v ushr 8) and 0xff).toByte()
            buf[off + 2] = ((v ushr 16) and 0xff).toByte()
            buf[off + 3] = ((v ushr 24) and 0xff).toByte()
        }
        fun readU32(buf: ByteArray, off: Int): Int =
            (buf[off].toInt() and 0xff) or
                ((buf[off + 1].toInt() and 0xff) shl 8) or
                ((buf[off + 2].toInt() and 0xff) shl 16) or
                ((buf[off + 3].toInt() and 0xff) shl 24)

        // 1) Valve style: preamble + absolute offsets shifted by +20
        val valveBytes = preamble + raw.copyOf()
        val eocdPos = valveBytes.size - 22
        val origCdOff = readU32(valveBytes, eocdPos + 16)
        writeU32(valveBytes, eocdPos + 16, origCdOff + preamble.size)
        var cdPos = preamble.size + origCdOff
        while (cdPos + 46 <= eocdPos && readU32(valveBytes, cdPos) == 0x02014b50) {
            val origLhoff = readU32(valveBytes, cdPos + 42)
            writeU32(valveBytes, cdPos + 42, origLhoff + preamble.size)
            val nlen = (valveBytes[cdPos + 28].toInt() and 0xff) or ((valveBytes[cdPos + 29].toInt() and 0xff) shl 8)
            val xlen = (valveBytes[cdPos + 30].toInt() and 0xff) or ((valveBytes[cdPos + 31].toInt() and 0xff) shl 8)
            val clen = (valveBytes[cdPos + 32].toInt() and 0xff) or ((valveBytes[cdPos + 33].toInt() and 0xff) shl 8)
            cdPos += 46 + nlen + xlen + clen
        }
        val valveZip = File(root, "valve.zip").apply { writeBytes(valveBytes) }
        val valveSha = MessageDigest.getInstance("SHA-256").digest(valveBytes).joinToString("") { "%02x".format(it) }
        val steam1 = File(root, "steam1")
        SteamBootstrap.installArchive(steam1, valveZip, SteamBootstrap.Package(name, valveZip.length(), valveSha))
        assertTrue(SteamBootstrap.ready(steam1))
        assertArrayEquals(payload, File(steam1, SteamBootstrap.SEED_PATH).readBytes())

        // 2) Standard SFX style: preamble + unshifted relative offsets
        val sfxBytes = preamble + raw
        val sfxZip = File(root, "sfx.zip").apply { writeBytes(sfxBytes) }
        val sfxSha = MessageDigest.getInstance("SHA-256").digest(sfxBytes).joinToString("") { "%02x".format(it) }
        val steam2 = File(root, "steam2")
        SteamBootstrap.installArchive(steam2, sfxZip, SteamBootstrap.Package(name, sfxZip.length(), sfxSha))
        assertTrue(SteamBootstrap.ready(steam2))
        assertArrayEquals(payload, File(steam2, SteamBootstrap.SEED_PATH).readBytes())

        // 3) Corrupted CRC-32 inside ZIP is rejected even if outer file SHA-256 matches
        val badCrcBytes = valveBytes.copyOf()
        val firstCd = preamble.size + origCdOff
        var p = firstCd
        while (p + 46 <= eocdPos && readU32(badCrcBytes, p) == 0x02014b50) {
            val nlen = (badCrcBytes[p + 28].toInt() and 0xff) or ((badCrcBytes[p + 29].toInt() and 0xff) shl 8)
            val xlen = (badCrcBytes[p + 30].toInt() and 0xff) or ((badCrcBytes[p + 31].toInt() and 0xff) shl 8)
            val clen = (badCrcBytes[p + 32].toInt() and 0xff) or ((badCrcBytes[p + 33].toInt() and 0xff) shl 8)
            if (String(badCrcBytes, p + 46, nlen, Charsets.UTF_8) == SteamBootstrap.SEED_PATH) {
                writeU32(badCrcBytes, p + 16, readU32(badCrcBytes, p + 16) xor 0x1)
            }
            p += 46 + nlen + xlen + clen
        }
        val badZip = File(root, "badcrc.zip").apply { writeBytes(badCrcBytes) }
        val badSha = MessageDigest.getInstance("SHA-256").digest(badCrcBytes).joinToString("") { "%02x".format(it) }
        val steam3 = File(root, "steam3")
        expectIo { SteamBootstrap.installArchive(steam3, badZip, SteamBootstrap.Package(name, badZip.length(), badSha)) }
        assertFalse(SteamBootstrap.ready(steam3))
    }

    @Test fun publishSeedFallsBackToMoveWhenHardLinkDeniedBySelinux() = scratch { root ->
        val steam = File(root, "steam")
        val runtime = File(steam, "steamrtarm64").apply { mkdirs() }
        val staged = File(runtime, ".lunet-updater-test.tmp").apply {
            writeBytes(elf())
            setExecutable(true, true)
        }
        val seed = File(steam, SteamBootstrap.SEED_PATH)
        SteamBootstrap.publishSeed(staged, seed, steam) { dst, src ->
            throw java.nio.file.AccessDeniedException(dst.toString(), src.toString(), null)
        }
        assertTrue(SteamBootstrap.ready(steam))
        assertFalse(staged.exists())
        assertArrayEquals(elf(), seed.readBytes())

        // Must still never overwrite an existing file when hard-link is denied
        val staged2 = File(runtime, ".lunet-updater-test2.tmp").apply {
            writeBytes(elf().apply { this[127] = 7 })
            setExecutable(true, true)
        }
        seed.writeText("keep-user-file")
        expectIo {
            SteamBootstrap.publishSeed(staged2, seed, steam) { dst, src ->
                throw java.nio.file.AccessDeniedException(dst.toString(), src.toString(), null)
            }
        }
        assertEquals("keep-user-file", seed.readText())
    }

    @Test fun friendlyErrorTranslatesNetworkSpaceAndSanitizesRawPaths() {
        val dns = SteamBootstrap.friendlyError(java.net.UnknownHostException("client-update.steamstatic.com"))
        assertTrue(dns.contains("找不到 Steam 下载服务器"))
        assertFalse(dns.contains("UnknownHostException"))

        val interrupted = SteamSetupUiModel.failed(
            SteamBootstrap.Phase.Download,
            SteamBootstrap.friendlyError(java.net.SocketTimeoutException("Read timed out")),
            retainedBytes = 32L * 1024L * 1024L,
        )
        assertTrue(interrupted.errorDetail!!.contains("超时"))
        assertEquals("已保留 32 MB", interrupted.subtitle)
        assertEquals("继续下载", interrupted.retryLabel)

        val tls = SteamBootstrap.friendlyError(javax.net.ssl.SSLHandshakeException("cert chain"))
        assertTrue(tls.contains("安全连接"))

        val selinux = SteamBootstrap.friendlyError(
            java.nio.file.AccessDeniedException("/data/user/0/com.langame.lunet/files/steam/steamrtarm64/steam"),
        )
        assertTrue(selinux.contains("存储权限"))
        assertFalse(selinux.contains("/data/user/0"))

        val rawPath = SteamBootstrap.friendlyError(IOException("failed at /data/user/0/com.langame.lunet/files/foo"))
        assertFalse(rawPath.contains("/data/user/0"))

        val invalidArchive = SteamBootstrap.friendlyError(IOException("Steam 启动器不是 AArch64 ELF，未安装"))
        assertFalse(invalidArchive.contains("ELF"))
        assertTrue(invalidArchive.contains("重试"))

        val cancelled = SteamBootstrap.friendlyError(SteamBootstrap.Cancelled())
        assertTrue(cancelled.contains("取消"))
    }

    @Test fun speedEtaAndRetainedPartBytesFormattingWork() = scratch { root ->
        assertEquals("", SteamBootstrap.formatSpeed(0L))
        assertEquals("512 KB/s", SteamBootstrap.formatSpeed(512L * 1024L))
        assertEquals("12.5 MB/s", SteamBootstrap.formatSpeed((12.5 * 1024.0 * 1024.0).toLong()))

        assertEquals("", SteamBootstrap.formatEta(10_000L, 0L))
        assertEquals("剩余约 12 秒", SteamBootstrap.formatEta(12L * 1024L * 1024L, 1024L * 1024L))
        assertEquals("剩余约 2 分钟", SteamBootstrap.formatEta(125L * 1024L * 1024L, 1024L * 1024L))
        assertEquals("剩余约 2 分 15 秒", SteamBootstrap.formatEta(135L * 1024L * 1024L, 1024L * 1024L))

        val steam = File(root, "steam").apply { mkdirs() }
        assertEquals(0L, SteamBootstrap.retainedPartBytes(steam))
        val part = File(steam, ".lunet-steam-0123456789abcdef.zip.part").apply {
            writeBytes(ByteArray(4096))
        }
        assertEquals(4096L, SteamBootstrap.retainedPartBytes(steam))
        assertTrue(part.delete())
    }

    @Test fun setupUiModelReflectsProgressRetryCompletionAndFailureStates() {
        val manifest = SteamSetupUiModel.fromProgress(SteamBootstrap.Progress(SteamBootstrap.Phase.Manifest))
        assertFalse(manifest.isFailed)
        assertFalse(manifest.isCompleted)
        assertNull(manifest.progressPercent)
        assertEquals(SteamSetupStepState.Active, manifest.stepStates[0])
        assertEquals(SteamSetupStepState.Pending, manifest.stepStates[1])

        val dl = SteamSetupUiModel.fromProgress(
            SteamBootstrap.Progress(
                phase = SteamBootstrap.Phase.Download,
                bytes = 55L * 1024L * 1024L,
                total = 110L * 1024L * 1024L,
                bytesPerSecond = 11L * 1024L * 1024L,
            ),
        )
        assertEquals(50, dl.progressPercent)
        assertEquals("50%", dl.percentText)
        assertTrue(dl.rightMeta.contains("11.0 MB/s"))
        assertTrue(dl.rightMeta.contains("剩余约 5 秒"))
        assertEquals(SteamSetupStepState.Done, dl.stepStates[0])
        assertEquals(SteamSetupStepState.Active, dl.stepStates[1])

        val retrying = SteamSetupUiModel.fromProgress(
            SteamBootstrap.Progress(
                phase = SteamBootstrap.Phase.Download,
                bytes = 10L * 1024L * 1024L,
                total = 110L * 1024L * 1024L,
                attempt = 2,
                maxAttempts = 3,
                retryWaitSec = 2,
            ),
        )
        assertTrue(retrying.eyebrow.contains("自动重试"))
        assertTrue(retrying.actionLabel.contains("第 2/3 次"))
        assertEquals("", retrying.rightMeta)

        val done = SteamSetupUiModel.completed(110L * 1024L * 1024L)
        assertTrue(done.isCompleted)
        assertEquals(100, done.progressPercent)
        assertEquals(SteamSetupStepState.Done, done.stepStates[2])
        assertEquals(SteamSetupStepState.Active, done.stepStates[3])

        val failResume = SteamSetupUiModel.failed(
            phase = SteamBootstrap.Phase.Download,
            detail = "下载连接超时",
            retainedBytes = 40L * 1024L * 1024L,
            totalBytes = 110L * 1024L * 1024L,
        )
        assertTrue(failResume.isFailed)
        assertEquals("继续下载", failResume.retryLabel)
        assertEquals(SteamSetupStepState.Failed, failResume.stepStates[1])
        assertEquals("已保留 40 MB / 110 MB", failResume.subtitle)

        val failFresh = SteamSetupUiModel.failed(
            phase = SteamBootstrap.Phase.Manifest,
            detail = "无法连接服务器",
            retainedBytes = 0L,
        )
        assertEquals("重新尝试", failFresh.retryLabel)
        assertEquals(SteamSetupStepState.Failed, failFresh.stepStates[0])
    }

    private fun expectIo(block: () -> Unit) {
        try { block(); fail("expected an IOException") } catch (_: IOException) { }
    }
}
