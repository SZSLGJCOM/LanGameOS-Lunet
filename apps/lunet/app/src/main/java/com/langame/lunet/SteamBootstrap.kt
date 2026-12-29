package com.langame.lunet

import java.io.ByteArrayOutputStream
import java.io.EOFException
import java.io.File
import java.io.FileOutputStream
import java.io.IOException
import java.io.InputStream
import java.io.RandomAccessFile
import java.net.ConnectException
import java.net.HttpURLConnection
import java.net.NoRouteToHostException
import java.net.SocketException
import java.net.SocketTimeoutException
import java.net.URL
import java.net.UnknownHostException
import java.nio.file.AccessDeniedException
import java.nio.file.Files
import java.security.MessageDigest
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.ConcurrentHashMap
import java.util.zip.CRC32
import java.util.zip.Inflater
import java.util.zip.InflaterInputStream
import javax.net.ssl.SSLException

/** Fetch only Valve's native ARM64 updater. Steam itself installs the rest on first launch. */
internal object SteamBootstrap {
    const val MANIFEST_URL = "https://${SteamCdn.PRIMARY}/steam_client_publicbeta_linuxarm64"
    // Despite its name, steam_steamrt_linuxarm64 contains an x86-64 steamrt64/steam.
    private const val PACKAGE_KEY = "bins_linuxarm64_linuxarm64"
    const val SEED_PATH = "steamrtarm64/steam"
    private const val MAX_MANIFEST = 256 * 1024L
    private const val MAX_ARCHIVE = 512 * 1024 * 1024L
    private const val MAX_SEED = 64 * 1024 * 1024L
    private const val SPACE_HEADROOM_BYTES = 64L * 1024L * 1024L
    const val MAX_DOWNLOAD_ATTEMPTS = 3

    private val publishLock = Any()

    data class Package(val file: String, val size: Long, val sha256: String) {
        fun address(host: String) = "https://$host/$file"
    }

    enum class Phase { Manifest, Download, Verify, Install }
    data class Progress(
        val phase: Phase,
        val bytes: Long = 0,
        val total: Long = 0,
        val bytesPerSecond: Long = 0,
        val attempt: Int = 1,
        val maxAttempts: Int = MAX_DOWNLOAD_ATTEMPTS,
        val retryWaitSec: Int = 0,
    )

    class Cancelled : IOException() {
        override val message: String get() = uiText(R.string.steam_canceled)
    }

    private class SetupProblem(val explanation: String) : IOException(explanation)

    private class HttpStatusException(val status: Int, message: String) : IOException(message)
    private class ChecksumMismatchException(message: String) : IOException(message)
    private class InterruptedDownload(message: String) : IOException(message)

    class Cancellation {
        private val flag = AtomicBoolean()
        private val connections = ConcurrentHashMap.newKeySet<HttpURLConnection>()
        val cancelled: Boolean get() = flag.get()
        fun cancel() { flag.set(true); disconnect() }
        internal fun disconnect() = connections.forEach { it.disconnect() }
        fun check() { if (cancelled) throw Cancelled() }
        internal fun attach(value: HttpURLConnection) {
            connections.add(value)
            if (cancelled || Thread.currentThread().isInterrupted) {
                connections.remove(value)
                value.disconnect()
                throw Cancelled()
            }
        }
        internal fun detach(value: HttpURLConnection) { connections.remove(value) }
    }

    fun ready(steamDir: File): Boolean = runCatching {
        val seed = File(steamDir, SEED_PATH)
        seed.isFile && seed.canExecute() && isArm64Elf(seed)
    }.getOrDefault(false)

    /** Partial download bytes currently retained on disk for instant resume. */
    fun retainedPartBytes(steamDir: File): Long = runCatching {
        steamDir.listFiles { f -> f.isFile && f.name.startsWith(".lunet-steam-") && f.name.endsWith(".zip.part") }
            ?.maxOfOrNull { it.length() } ?: 0L
    }.getOrDefault(0L)

    /** Clean up stale partial files from superseded manifests (keeps [keepName] if specified). */
    private fun pruneStaleParts(steamDir: File, keepName: String? = null) {
        steamDir.listFiles { f ->
            f.isFile && f.name.startsWith(".lunet-steam-") && f.name.endsWith(".zip.part") && f.name != keepName
        }?.forEach { it.delete() }
    }

    /** Caller serializes this with component installation and refuses a running guest session. */
    fun ensure(steamDir: File, cancellation: Cancellation, progress: (Progress) -> Unit) {
        val seed = File(steamDir, SEED_PATH)
        if (seed.exists()) {
            requireReady(steamDir)
            return
        }
        cancellation.check()
        val manifest = fetchManifestWithRetry(cancellation, progress)
        installPackage(steamDir, parseManifest(manifest), cancellation, progress)
    }

    internal fun installPackage(steamDir: File, pkg: Package, cancellation: Cancellation, progress: (Progress) -> Unit) {
        if (!steamDir.isDirectory && !steamDir.mkdirs()) throw IOException(uiText(R.string.steam_create_directory_failed))

        val partName = ".lunet-steam-${pkg.sha256.take(16)}.zip.part"
        pruneStaleParts(steamDir, keepName = partName)
        val archive = File(steamDir, partName)
        val already = archive.length().takeIf { archive.isFile && it in 1..pkg.size } ?: 0L
        val needed = pkg.size - already + SPACE_HEADROOM_BYTES
        val free = steamDir.usableSpace
        if (steamDir.totalSpace > 0L && free < needed) {
            throw SetupProblem(uiText(R.string.steam_space_required, StoragePolicy.size(needed), StoragePolicy.size(free)))
        }

        // Closing setup keeps this package's bytes. A corrupt resumed archive gets one fresh download.
        var canRestart = already > 0L
        while (true) {
            downloadArchiveWithRetry(archive, pkg, cancellation, progress)
            try {
                installArchive(steamDir, archive, pkg, cancellation, progress)
                break
            } catch (mismatch: ChecksumMismatchException) {
                archive.delete()
                if (!canRestart) throw mismatch
                canRestart = false
            }
        }
        archive.delete()
    }

    private fun fetchManifestWithRetry(cancellation: Cancellation, progress: (Progress) -> Unit): String {
        var lastError: Throwable? = null
        for (attempt in 1..MAX_DOWNLOAD_ATTEMPTS) {
            cancellation.check()
            progress(Progress(Phase.Manifest, attempt = attempt, maxAttempts = MAX_DOWNLOAD_ATTEMPTS))
            try {
                return request(MANIFEST_URL, cancellation) { response ->
                    if (response.status != 200) throw HttpStatusException(response.status, uiText(R.string.steam_manifest_http, response.status))
                    val out = ByteArrayOutputStream()
                    copyBounded(response.stream, out::write, MAX_MANIFEST, cancellation)
                    out.toString("UTF-8")
                }
            } catch (c: Cancelled) {
                throw c
            } catch (t: Throwable) {
                lastError = t
                if (!isRetryable(t) || attempt >= MAX_DOWNLOAD_ATTEMPTS) throw t
                val waitSec = attempt
                sleepCancellable(waitSec, cancellation) { rem ->
                    progress(Progress(Phase.Manifest, attempt = attempt + 1, maxAttempts = MAX_DOWNLOAD_ATTEMPTS, retryWaitSec = rem))
                }
            }
        }
        throw lastError ?: IOException(uiText(R.string.steam_manifest_unavailable))
    }

    private fun downloadArchiveWithRetry(
        archive: File,
        pkg: Package,
        cancellation: Cancellation,
        progress: (Progress) -> Unit,
    ) {
        val candidates = SteamCdn.hosts.toMutableList()
        var slow: String? = null
        if (archive.length() > pkg.size) FileOutputStream(archive).close()
        for (attempt in 1..MAX_DOWNLOAD_ATTEMPTS) {
            cancellation.check()
            val offset = archive.length()
            progress(Progress(Phase.Download, offset, pkg.size, attempt = attempt))
            cancellation.check()
            if (offset == pkg.size) return

            val sample = if (candidates.size > 1 && pkg.size - offset > SteamCdn.SAMPLE_BYTES * 2L) {
                selectCdn(pkg, candidates, offset, cancellation)
            } else null
            cancellation.check()
            val host = sample?.host ?: candidates.first()
            if (sample != null) {
                FileOutputStream(archive, true).use { it.write(sample.bytes) }
                progress(Progress(Phase.Download, archive.length(), pkg.size, attempt = attempt))
            }
            val start = archive.length()
            try {
                val range = if (start > 0L) "bytes=$start-" else null
                request(pkg.address(host), cancellation, range) { response ->
                    when (response.status) {
                        206 -> if (!SteamCdn.matchesRange(response.contentRange, start, pkg.size - 1, pkg.size)) {
                            throw InterruptedDownload(uiText(R.string.steam_invalid_range))
                        }
                        200 -> if (start > 0L && candidates.size > 1) {
                            throw InterruptedDownload(uiText(R.string.steam_invalid_range))
                        }
                        else -> throw HttpStatusException(response.status, uiText(R.string.steam_download_http, response.status))
                    }
                    val from = if (response.status == 206) start else 0L
                    // Leave one attempt for the working route if the alternate fails.
                    val monitor = candidates.size > 1 && attempt + 2 <= MAX_DOWNLOAD_ATTEMPTS
                    streamToArchive(archive, from, pkg, response.stream, attempt, monitor, cancellation, progress)
                }
                return
            } catch (error: IOException) {
                cancellation.check()
                if (error is Cancelled || error is SetupProblem || attempt == MAX_DOWNLOAD_ATTEMPTS) throw error
                candidates.remove(host)
                if (error is SlowDownload) slow = host
                else if (slow != null) {
                    candidates.clear()
                    candidates.add(slow)
                }
            }
        }
    }

    private fun selectCdn(
        pkg: Package, candidates: List<String>, offset: Long, cancellation: Cancellation,
    ): SteamCdn.Sample? {
        val last = offset + SteamCdn.SAMPLE_BYTES - 1
        try {
            return SteamCdn.fastest(candidates) { host ->
                request(pkg.address(host), cancellation, "bytes=$offset-$last") { response ->
                    if (response.status != 206 || !SteamCdn.matchesRange(response.contentRange, offset, last, pkg.size)) {
                        throw InterruptedDownload(uiText(R.string.steam_invalid_range))
                    }
                    val out = ByteArrayOutputStream(SteamCdn.SAMPLE_BYTES)
                    copyBounded(response.stream, out::write, SteamCdn.SAMPLE_BYTES.toLong(), cancellation)
                    out.toByteArray()
                }
            }
        } finally {
            cancellation.disconnect()
        }
    }

    private fun streamToArchive(
        archive: File,
        startOffset: Long,
        pkg: Package,
        input: InputStream,
        attempt: Int,
        monitorSpeed: Boolean,
        cancellation: Cancellation,
        progress: (Progress) -> Unit,
    ) {
        val remainingLimit = pkg.size - startOffset
        var lastSampleNs = System.nanoTime()
        var lastSampleBytes = 0L
        var emaBps = 0L
        val window = if (monitorSpeed) DownloadRateWindow() else null
        FileOutputStream(archive, startOffset > 0L).use { output ->
            val copied = copyBounded(input, output::write, remainingLimit, cancellation) { written ->
                val now = System.nanoTime()
                val elapsedNs = now - lastSampleNs
                if (elapsedNs >= 250_000_000L || written == remainingLimit) {
                    val deltaBytes = written - lastSampleBytes
                    if (elapsedNs > 0L && deltaBytes > 0L) {
                        val instant = (deltaBytes * 1_000_000_000L) / elapsedNs
                        emaBps = if (emaBps == 0L) instant else (emaBps * 3L + instant) / 4L
                    }
                    lastSampleNs = now
                    lastSampleBytes = written
                    window?.check(written, remainingLimit - written, now)
                    progress(
                        Progress(
                            phase = Phase.Download,
                            bytes = startOffset + written,
                            total = pkg.size,
                            bytesPerSecond = emaBps,
                            attempt = attempt,
                        ),
                    )
                }
            }
            output.fd.sync()
            if (startOffset + copied != pkg.size) {
                throw InterruptedDownload(uiText(R.string.steam_incomplete, StoragePolicy.size(startOffset + copied), StoragePolicy.size(pkg.size)))
            }
        }
    }

    private fun isRetryable(t: Throwable): Boolean = when (t) {
        is Cancelled -> false
        is SocketTimeoutException, is SocketException, is EOFException,
        is UnknownHostException, is ConnectException, is NoRouteToHostException -> true
        is HttpStatusException -> t.status == 429 || t.status in 500..599
        is InterruptedDownload -> true
        else -> false
    }

    private fun sleepCancellable(seconds: Int, cancellation: Cancellation, onTick: (Int) -> Unit) {
        for (rem in seconds downTo 1) {
            cancellation.check()
            onTick(rem)
            repeat(5) {
                cancellation.check()
                try {
                    Thread.sleep(200)
                } catch (_: InterruptedException) {
                    cancellation.check()
                }
            }
        }
        cancellation.check()
    }

    /** Surface only messages written for the player, never archive or system exception text. */
    fun friendlyError(error: Throwable): String = when (error) {
        is Cancelled -> error.message
        is SetupProblem -> error.explanation
        is UnknownHostException -> uiText(R.string.steam_dns)
        is SocketTimeoutException -> uiText(R.string.steam_timeout)
        is ConnectException, is NoRouteToHostException -> uiText(R.string.steam_offline)
        is SSLException -> uiText(R.string.steam_tls)
        is AccessDeniedException, is SecurityException -> uiText(R.string.steam_storage_denied)
        is EOFException, is SocketException, is InterruptedDownload -> uiText(R.string.steam_interrupted)
        is ChecksumMismatchException -> uiText(R.string.steam_checksum_failed)
        is HttpStatusException -> uiText(R.string.steam_unavailable)
        else -> uiText(R.string.steam_setup_retry)
    }

    /** Compact transfer speed label, e.g. `18.4 MB/s` or `640 KB/s`, or empty when unknown. */
    fun formatSpeed(bytesPerSecond: Long): String = when {
        bytesPerSecond <= 0L -> ""
        bytesPerSecond >= 1024L * 1024L -> "%.1f MB/s".format(uiLocale, bytesPerSecond / (1024.0 * 1024.0))
        bytesPerSecond >= 1024L -> "%d KB/s".format(uiLocale, bytesPerSecond / 1024L)
        else -> "$bytesPerSecond B/s"
    }

    /** Compact remaining time label, e.g. `约 6 秒` or `约 2 分钟`, or empty when unknown. */
    fun formatEta(remainingBytes: Long, bytesPerSecond: Long): String {
        if (remainingBytes <= 0L || bytesPerSecond <= 0L) return ""
        val sec = (remainingBytes + bytesPerSecond - 1) / bytesPerSecond
        return when {
            sec < 60L -> uiText(R.string.steam_eta_seconds, sec.coerceAtLeast(1L))
            sec < 3600L -> {
                val m = sec / 60L
                val s = sec % 60L
                if (s >= 10L) uiText(R.string.steam_eta_minutes_seconds, m, s) else uiText(R.string.steam_eta_minutes, m)
            }
            else -> ""
        }
    }

    /** Exact manifest fields, never a guessed download path or a package-name ABI inference. */
    fun parseManifest(text: String): Package {
        if (text.toByteArray(Charsets.UTF_8).size > MAX_MANIFEST) throw IOException(uiText(R.string.steam_manifest_too_large))
        val root = ManifestReader(text).read()
        val arm64 = root["linuxarm64"] as? Map<*, *> ?: throw IOException(uiText(R.string.steam_manifest_no_platform))
        val block = arm64[PACKAGE_KEY] as? Map<*, *> ?: throw IOException(uiText(R.string.steam_manifest_no_package))
        val file = block["file"] as? String ?: throw IOException(uiText(R.string.steam_missing_name))
        val size = (block["size"] as? String)?.toLongOrNull() ?: throw IOException(uiText(R.string.steam_invalid_size))
        val sha = block["sha2"] as? String ?: throw IOException(uiText(R.string.steam_missing_hash))
        if (!Regex("bins_linuxarm64_linuxarm64\\.zip\\.[0-9a-f]{40}").matches(file)) {
            throw IOException(uiText(R.string.steam_invalid_name))
        }
        if (size !in 1..MAX_ARCHIVE || !Regex("[0-9a-f]{64}").matches(sha)) {
            throw IOException(uiText(R.string.steam_invalid_metadata))
        }
        // Valve's kvsign2 / kvsignatures are parsed but not verified here. Transport is HTTPS;
        // the archive is bound to this manifest by its SHA-256 and declared byte count.
        return Package(file, size, sha)
    }

    /** No existing seed, library, account or save file is replaced, including on retry. */
    fun installArchive(
        steamDir: File, archive: File, pkg: Package, cancellation: Cancellation = Cancellation(),
        progress: (Progress) -> Unit = {},
    ) {
        cancellation.check()
        val seed = File(steamDir, SEED_PATH)
        if (seed.exists()) { requireReady(steamDir); return }
        if (archive.length() != pkg.size) throw IOException(uiText(R.string.steam_size_mismatch))
        progress(Progress(Phase.Verify))
        val digest = MessageDigest.getInstance("SHA-256")
        archive.inputStream().use { input ->
            copyBounded(input, { bytes, offset, count -> digest.update(bytes, offset, count) }, pkg.size, cancellation)
        }
        if (digest.digest().joinToString("") { "%02x".format(it) } != pkg.sha256) {
            throw ChecksumMismatchException(uiText(R.string.steam_verify_failed))
        }
        progress(Progress(Phase.Install))
        val runtime = seed.parentFile!!
        if (Files.isSymbolicLink(runtime.toPath())) throw IOException(uiText(R.string.steam_directory_link))
        if (!runtime.isDirectory && !runtime.mkdirs()) throw IOException(uiText(R.string.steam_launcher_directory_failed))
        val staged = File.createTempFile(".lunet-updater-", ".tmp", runtime)
        try {
            extractSeedEntry(archive, staged, cancellation)
            if (!isArm64Elf(staged)) throw IOException(uiText(R.string.steam_invalid_launcher))
            if (!staged.setExecutable(true, true) || !staged.canExecute()) {
                throw SetupProblem(uiText(R.string.steam_wrong_location))
            }
            cancellation.check()
            // Atomic publication without replacement. Prefer hard-link when allowed, and fall back
            // to non-replacing rename (`Files.move` without REPLACE_EXISTING) when Android SELinux
            // denies `link(2)` on `app_data_file` (`EACCES` / `AccessDeniedException`).
            publishSeed(staged, seed, steamDir)
        } finally {
            staged.delete()
        }
    }

    internal fun publishSeed(
        staged: File,
        seed: File,
        steamDir: File,
        linkOp: (java.nio.file.Path, java.nio.file.Path) -> Unit = { dst, src -> Files.createLink(dst, src) },
    ) {
        synchronized(publishLock) {
            if (seed.exists()) {
                requireReady(steamDir)
                return
            }
            try {
                linkOp(seed.toPath(), staged.toPath())
            } catch (_: java.nio.file.FileAlreadyExistsException) {
                requireReady(steamDir)
            } catch (_: java.nio.file.AccessDeniedException) {
                moveSeedWithoutReplace(staged, seed, steamDir)
            } catch (_: UnsupportedOperationException) {
                moveSeedWithoutReplace(staged, seed, steamDir)
            } catch (_: java.nio.file.FileSystemException) {
                moveSeedWithoutReplace(staged, seed, steamDir)
            }
        }
    }

    private fun moveSeedWithoutReplace(staged: File, seed: File, steamDir: File) {
        if (seed.exists()) {
            requireReady(steamDir)
            return
        }
        try {
            Files.move(staged.toPath(), seed.toPath())
        } catch (_: java.nio.file.FileAlreadyExistsException) {
            requireReady(steamDir)
        }
    }

    private data class SeedZipEntry(
        val method: Int,
        val crc32: Long,
        val compressedSize: Long,
        val uncompressedSize: Long,
        val localHeaderOffset: Long,
    )

    /**
     * Reads [SEED_PATH] directly via the ZIP Central Directory + Local File Header.
     * Valve's `bins_linuxarm64_linuxarm64.zip.*` prepends a 20-byte preamble before the first LFH
     * (`PK\x03\x04` starts at offset 20) and contains backslash sibling entries (`steamrtarm64\libs/`),
     * which Android 14+ `ZipFile` rejects with `Entry at offset zero has invalid LFH signature`.
     */
    private fun extractSeedEntry(archive: File, staged: File, cancellation: Cancellation) {
        RandomAccessFile(archive, "r").use { raf ->
            val fileLen = raf.length()
            if (fileLen < 22L) throw IOException(uiText(R.string.steam_invalid_zip))
            val tailLen = minOf(fileLen, 22L + 65_535L).toInt()
            val tailStart = fileLen - tailLen
            val tail = ByteArray(tailLen)
            raf.seek(tailStart)
            raf.readFully(tail)
            var eocdOff = -1
            for (i in tailLen - 22 downTo 0) {
                if (u32(tail, i) == 0x06054b50L && u16(tail, i + 20) == tailLen - 22 - i) {
                    eocdOff = i
                    break
                }
            }
            if (eocdOff < 0) throw IOException(uiText(R.string.steam_zip_end_missing))
            val eocdPos = tailStart + eocdOff
            val diskNum = u16(tail, eocdOff + 4)
            val cdDisk = u16(tail, eocdOff + 6)
            val entriesOnDisk = u16(tail, eocdOff + 8)
            val totalEntries = u16(tail, eocdOff + 10)
            val cdSize = u32(tail, eocdOff + 12)
            val cdOffset = u32(tail, eocdOff + 16)
            if (diskNum != 0 || cdDisk != 0 || entriesOnDisk != totalEntries ||
                totalEntries == 0xffff || cdSize == 0xffffffffL || cdOffset == 0xffffffffL
            ) {
                throw IOException(uiText(R.string.steam_zip_unsupported))
            }
            if (totalEntries > 10_000) throw IOException(uiText(R.string.steam_zip_too_many_entries))
            if (cdSize > 16L * 1024L * 1024L || cdSize > eocdPos || cdOffset > eocdPos - cdSize) {
                throw IOException(uiText(R.string.steam_zip_directory_offset))
            }
            val cdPos = eocdPos - cdSize
            val baseOffset = cdPos - cdOffset
            val cd = ByteArray(cdSize.toInt())
            raf.seek(cdPos)
            raf.readFully(cd)

            var pos = 0
            var target: SeedZipEntry? = null
            for (i in 0 until totalEntries) {
                cancellation.check()
                if (pos + 46 > cd.size || u32(cd, pos) != 0x02014b50L) {
                    throw IOException(uiText(R.string.steam_zip_corrupt_directory))
                }
                val flags = u16(cd, pos + 8)
                val method = u16(cd, pos + 10)
                val crc = u32(cd, pos + 16)
                val compSize = u32(cd, pos + 20)
                val uncompSize = u32(cd, pos + 24)
                val nameLen = u16(cd, pos + 28)
                val extraLen = u16(cd, pos + 30)
                val commentLen = u16(cd, pos + 32)
                val lhoff = u32(cd, pos + 42)
                val nextPos = pos + 46 + nameLen + extraLen + commentLen
                if (nextPos > cd.size) throw IOException(uiText(R.string.steam_zip_directory_bounds))
                val entryName = String(cd, pos + 46, nameLen, Charsets.UTF_8)
                pos = nextPos
                if (entryName == SEED_PATH) {
                    if (target != null) throw IOException(uiText(R.string.steam_duplicate_launcher))
                    if ((flags and 1) != 0) throw IOException(uiText(R.string.steam_encrypted_launcher))
                    if (method != 0 && method != 8) throw IOException(uiText(R.string.steam_compression_unsupported, method))
                    if (compSize == 0xffffffffL || uncompSize == 0xffffffffL || lhoff == 0xffffffffL) {
                        throw IOException(uiText(R.string.steam_zip64_unsupported))
                    }
                    if (uncompSize !in 64..MAX_SEED) throw IOException(uiText(R.string.steam_launcher_size))
                    if (method == 0 && compSize != uncompSize) throw IOException(uiText(R.string.steam_launcher_mismatch))
                    if (compSize !in 1..MAX_ARCHIVE) throw IOException(uiText(R.string.steam_compressed_size))
                    target = SeedZipEntry(method, crc, compSize, uncompSize, baseOffset + lhoff)
                }
            }
            val entry = target ?: throw IOException(uiText(R.string.steam_launcher_missing))
            if (entry.localHeaderOffset < 0 || entry.localHeaderOffset + 30L > cdPos) {
                throw IOException(uiText(R.string.steam_header_offset))
            }
            val lfh = ByteArray(30)
            raf.seek(entry.localHeaderOffset)
            raf.readFully(lfh)
            if (u32(lfh, 0) != 0x04034b50L) throw IOException(uiText(R.string.steam_header_signature))
            val localNameLen = u16(lfh, 26)
            val localExtraLen = u16(lfh, 28)
            val dataOffset = entry.localHeaderOffset + 30L + localNameLen + localExtraLen
            if (dataOffset + entry.compressedSize > cdPos) {
                throw IOException(uiText(R.string.steam_launcher_bounds))
            }
            raf.seek(dataOffset)
            val crc = CRC32()
            val bounded = BoundedRafInputStream(raf, entry.compressedSize, appendDummyZero = entry.method == 8)
            if (entry.method == 8) {
                val inflater = Inflater(true)
                try {
                    InflaterInputStream(bounded, inflater).use { input ->
                        FileOutputStream(staged).use { output ->
                            val bytes = copyBounded(input, { buf, off, len ->
                                crc.update(buf, off, len)
                                output.write(buf, off, len)
                            }, entry.uncompressedSize, cancellation)
                            if (bytes != entry.uncompressedSize || !inflater.finished()) {
                                throw IOException(uiText(R.string.steam_extraction_incomplete))
                            }
                            output.fd.sync()
                        }
                    }
                } finally {
                    inflater.end()
                }
            } else {
                FileOutputStream(staged).use { output ->
                    val bytes = copyBounded(bounded, { buf, off, len ->
                        crc.update(buf, off, len)
                        output.write(buf, off, len)
                    }, entry.uncompressedSize, cancellation)
                    if (bytes != entry.uncompressedSize) throw IOException(uiText(R.string.steam_extraction_incomplete))
                    output.fd.sync()
                }
            }
            if (crc.value != entry.crc32) throw IOException(uiText(R.string.steam_crc_failed))
        }
    }

    private class BoundedRafInputStream(
        private val raf: RandomAccessFile,
        private var remaining: Long,
        private var appendDummyZero: Boolean,
    ) : InputStream() {
        override fun read(): Int {
            val single = ByteArray(1)
            val n = read(single, 0, 1)
            return if (n < 0) -1 else single[0].toInt() and 0xff
        }
        override fun read(b: ByteArray, off: Int, len: Int): Int {
            if (len <= 0) return 0
            if (remaining <= 0L) {
                if (appendDummyZero) {
                    appendDummyZero = false
                    b[off] = 0
                    return 1
                }
                return -1
            }
            val want = minOf(len.toLong(), remaining).toInt()
            val got = raf.read(b, off, want)
            if (got < 0) throw IOException(uiText(R.string.steam_unexpected_end))
            remaining -= got
            return got
        }
    }

    private fun u16(buf: ByteArray, off: Int): Int =
        (buf[off].toInt() and 0xff) or ((buf[off + 1].toInt() and 0xff) shl 8)

    private fun u32(buf: ByteArray, off: Int): Long =
        (buf[off].toLong() and 0xffL) or
            ((buf[off + 1].toLong() and 0xffL) shl 8) or
            ((buf[off + 2].toLong() and 0xffL) shl 16) or
            ((buf[off + 3].toLong() and 0xffL) shl 24)

    private fun requireReady(steamDir: File) {
        if (!ready(steamDir)) throw SetupProblem(uiText(R.string.steam_launcher_unusable))
    }

    private fun isArm64Elf(file: File): Boolean = file.inputStream().use { input ->
        val header = ByteArray(64)
        var read = 0
        while (read < header.size) {
            val n = input.read(header, read, header.size - read)
            if (n < 0) return@use false
            read += n
        }
        header[0] == 0x7f.toByte() && header[1] == 'E'.code.toByte() && header[2] == 'L'.code.toByte() &&
            header[3] == 'F'.code.toByte() && header[4] == 2.toByte() && header[5] == 1.toByte() &&
            header[6] == 1.toByte() && header[16].toInt() in 2..3 && header[17] == 0.toByte() &&
            (header[18].toInt() and 0xff) == 183 && header[19] == 0.toByte()
    }

    private fun copyBounded(
        input: InputStream, write: (ByteArray, Int, Int) -> Unit, limit: Long, cancellation: Cancellation,
        progress: (Long) -> Unit = {},
    ): Long {
        val buffer = ByteArray(64 * 1024)
        var total = 0L
        while (true) {
            cancellation.check()
            val n = input.read(buffer)
            if (n < 0) break
            total += n
            if (total > limit) throw IOException(uiText(R.string.steam_size_limit))
            write(buffer, 0, n)
            progress(total)
        }
        cancellation.check()
        return total
    }

    private class HttpResponse(val status: Int, val contentRange: String?, val stream: InputStream)

    private fun <T> request(
        address: String,
        cancellation: Cancellation,
        rangeHeader: String? = null,
        read: (HttpResponse) -> T,
    ): T {
        var url = URL(address)
        repeat(4) {
            cancellation.check()
            if (!SteamCdn.allows(url, manifest = address == MANIFEST_URL)) {
                throw IOException(uiText(R.string.steam_invalid_source))
            }
            val connection = url.openConnection() as HttpURLConnection
            cancellation.attach(connection)
            try {
                connection.instanceFollowRedirects = false
                connection.connectTimeout = 10_000
                connection.readTimeout = 12_000
                connection.setRequestProperty("Accept-Encoding", "identity")
                if (rangeHeader != null) connection.setRequestProperty("Range", rangeHeader)
                val status = connection.responseCode
                if (status in listOf(301, 302, 303, 307, 308)) {
                    url = URL(url, connection.getHeaderField("Location") ?: throw IOException(uiText(R.string.steam_invalid_redirect)))
                } else {
                    val stream = if (status in 200..299) connection.inputStream else (connection.errorStream ?: InputStream.nullInputStream())
                    return stream.use { s -> read(HttpResponse(status, connection.getHeaderField("Content-Range"), s)) }
                }
            } finally {
                cancellation.detach(connection)
                connection.disconnect()
            }
        }
        throw IOException(uiText(R.string.steam_too_many_redirects))
    }

    /** Strict, bounded KeyValues subset used by Valve's public update manifest. */
    private class ManifestReader(private val text: String) {
        private var at = 0
        fun read(): Map<String, Any> = table(0, false)
        private fun table(depth: Int, nested: Boolean): Map<String, Any> {
            if (depth > 8) fail()
            val values = linkedMapOf<String, Any>()
            while (true) {
                whitespace()
                if (at == text.length) { if (nested) fail(); return values }
                if (text[at] == '}') { if (!nested) fail(); at++; return values }
                val key = quoted()
                whitespace()
                val value = if (at < text.length && text[at] == '{') { at++; table(depth + 1, true) } else quoted()
                if (values.put(key, value) != null) fail()
            }
        }
        private fun whitespace() {
            while (at < text.length) {
                if (text[at].isWhitespace()) at++
                else if (text.startsWith("//", at)) { while (at < text.length && text[at] != '\n') at++ }
                else return
            }
        }
        private fun quoted(): String {
            if (at >= text.length || text[at++] != '"') fail()
            val result = StringBuilder()
            while (at < text.length) {
                when (val c = text[at++]) {
                    '"' -> return result.toString()
                    '\\' -> { if (at == text.length) fail(); result.append(text[at++]) }
                    else -> result.append(c)
                }
            }
            fail()
        }
        private fun fail(): Nothing = throw IOException(uiText(R.string.steam_invalid_manifest))
    }
}
