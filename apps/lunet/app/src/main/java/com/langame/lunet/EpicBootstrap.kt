package com.langame.lunet

import java.io.File
import java.io.IOException
import java.io.RandomAccessFile
import java.net.HttpURLConnection
import java.net.URL
import java.nio.file.Files
import java.nio.file.LinkOption.NOFOLLOW_LINKS
import java.security.MessageDigest
import javax.net.ssl.HttpsURLConnection

/** Verified on Windows against Epic Games Inc.'s Authenticode signature. No installer in the APK.
 * The stable public link can change builds. Never run a replacement until its pin is reviewed. */
internal object EpicBootstrap {
    class Failure(message: String) : IllegalStateException(message)
    // Epic's newer Windows bootstrapper depends on Edge WebView2, unavailable in this Wine.
    const val VERSION = "20.3.3"
    private const val HOST = "launcher-public-service-prod06.ol.epicgames.com"
    private const val CDN = "epicgames-download1.akamaized.net"
    private const val SOURCE = "https://$HOST/launcher/api/installer/download/EpicGamesLauncherInstaller.msi"
    const val SIZE = 264237056L
    const val SHA256 = "d55d79710edfeaa107a62f2ea007bec1eeeac8b715a43c2ba3858eec7bc60337"
    private val CHANGED: String get() = uiText(R.string.epic_download_changed)
    private const val MONO = "https://dl.winehq.org/wine/wine-mono/11.3.0/wine-mono-11.3.0"

    // The hashes for both official MSIs are also embedded in Wine 11.21's appwiz.cpl.
    enum class Package(val source: String, val size: Long, val sha256: String) {
        Launcher(SOURCE, SIZE, SHA256),
        MonoArm64("$MONO-arm64.msi", 89109504L, "b0c47d374efaf22cbff76cb10488ac2d1627b067e085aef7acec573884120e0f"),
        MonoX86("$MONO-x86.msi", 83348992L, "df2dfc1665c2511882e7cabd56eafd0c0a3d94e5a7e86f969277f6c189d418d3");

        fun allows(url: URL) = if (this == Launcher) accepts(url) else url.toExternalForm() == source
    }

    fun accepts(url: URL) = url.protocol == "https" && url.userInfo == null && url.ref == null &&
        (url.port == -1 || url.port == 443) && url.host.lowercase() in setOf(HOST, CDN)

    @Synchronized fun download(cache: File, active: () -> Boolean, pkg: Package = Package.Launcher,
                               progress: (Long, Long) -> Unit): File =
        transfer(File(cache, "epic-${pkg.sha256}.part"), pkg.size, pkg.sha256, active, progress) { offset ->
            ComponentDownload.open(URL(pkg.source), pkg::allows) { url ->
                if (!active()) throw DownloadCancelled()
                (url.openConnection() as HttpsURLConnection).apply {
                    connectTimeout = 12_000
                    readTimeout = 20_000
                    useCaches = false
                    setRequestProperty("Accept-Encoding", "identity")
                    if (offset != 0L) setRequestProperty("Range", "bytes=$offset-")
                }
            }
        }

    /** Fixed length + digest keep an interrupted download bound to one version across restarts. */
    internal fun transfer(
        part: File, size: Long, sha256: String, active: () -> Boolean,
        progress: (Long, Long) -> Unit, open: (Long) -> HttpURLConnection,
    ): File {
        val path = part.toPath()
        if (Files.exists(path, NOFOLLOW_LINKS) && !Files.isRegularFile(path, NOFOLLOW_LINKS)) throw Failure(uiText(R.string.epic_cache_unavailable))
        val buffer = ByteArray(128 * 1024)
        fun checkActive() { if (!active()) throw DownloadCancelled() }
        checkActive()
        RandomAccessFile(part, "rw").use { out ->
            if (out.length() > size) out.setLength(0)
            val offset = out.length()
            progress(offset, size)
            if (offset < size) {
                if (part.usableSpace < size - offset + 32L * 1024 * 1024) throw Failure(uiText(R.string.epic_low_space))
                val connection = open(offset)
                try {
                    val start = when (val status = connection.responseCode) {
                        200 -> 0L
                        206 -> {
                            if (connection.getHeaderField("Content-Range") != "bytes $offset-${size - 1}/$size") throw Failure(CHANGED)
                            offset
                        }
                        else -> throw Failure(uiText(R.string.epic_download_failed, status))
                    }
                    if (connection.contentLengthLong != size - start) throw Failure(CHANGED)
                    checkActive()
                    if (start == 0L && offset != 0L) {
                        out.setLength(0)
                        progress(0, size)
                    }
                    out.seek(start)
                    connection.inputStream.use { input ->
                        var position = start
                        while (position < size) {
                            checkActive()
                            val count = input.read(buffer, 0, minOf(size - position, buffer.size.toLong()).toInt())
                            if (count <= 0) throw IOException(uiText(R.string.epic_interrupted))
                            out.write(buffer, 0, count)
                            position += count
                            progress(position, size)
                        }
                        if (input.read() != -1) {
                            out.setLength(0)
                            throw Failure(CHANGED)
                        }
                    }
                } finally {
                    connection.disconnect()
                }
            }
            checkActive()
            out.seek(0)
            val digest = MessageDigest.getInstance("SHA-256")
            while (true) {
                checkActive()
                val n = out.read(buffer)
                if (n < 0) break
                digest.update(buffer, 0, n)
            }
            if (digest.digest().joinToString("") { "%02x".format(it) } != sha256) {
                out.setLength(0)
                throw Failure(CHANGED)
            }
        }
        return part
    }
}
