package com.langame.lunet

import java.io.File
import java.io.IOException
import java.net.HttpURLConnection
import java.net.Proxy
import java.net.URI
import java.net.URL

/**
 * Plain JVM client for weak_network.py. The caller supplies two loopback ports,
 * a fresh workspace, and synthetic bytes. UpdateTransfer owns source failover
 * and digest validation. The test supplies the loopback allowlist.
 */
private class WeakNetworkProbe(val work: File, val primary: Int, val mirror: Int) {
    private val expected = work.resolve("origin.bin").readBytes()
    private val digest = UpdateProtocol.sha(expected)
    private val size = expected.size.toLong()

    private fun allowed(url: URL) = url.protocol == "http" && url.host == "127.0.0.1" &&
        url.port in listOf(primary, mirror) && url.userInfo == null && url.ref == null

    private fun connect(url: URL): HttpURLConnection {
        check(allowed(url))
        return url.openConnection(Proxy.NO_PROXY) as HttpURLConnection
    }

    // A staged first volume must survive both a partial second volume and a
    // server that ignores Range. The Rust 'decide' call is outside this probe.
    private fun volume(file: File, urls: List<String>, restart: Boolean): Long {
        val start = size / 2
        file.writeBytes(expected.copyOfRange(0, start.toInt()))
        fun receive(attempt: Int) {
            val volume = ComponentVolume(start, size - start, file.length(), size)
            val url = URI(urls[DownloadRetry.sourceIndex(attempt, urls.size)]).toURL()
            val response = ComponentDownload.open(url, ::allowed) { target ->
                connect(target).apply {
                    connectTimeout = 3_000
                    readTimeout = 5_000
                    setRequestProperty("Accept-Encoding", "identity")
                    volume.range?.let { setRequestProperty("Range", it) }
                }
            }
            try {
                val partial = attempt == 1 && !restart
                check(response.responseCode == if (partial) 206 else 200)
                response.inputStream.use {
                    volume.receive(file, if (partial) "append" else "restart",
                        response.contentLengthLong, it, { false }) { done, total ->
                        check(done in start..size && total == size)
                    }
                }
            } finally {
                response.disconnect()
            }
        }
        try {
            receive(0)
            error("Truncated component volume was accepted")
        } catch (failure: IOException) {
            check(DownloadRetry.retryable(failure))
        }
        val saved = file.length()
        check(saved in (start + 1) until size)
        check(file.readBytes().contentEquals(expected.copyOfRange(0, saved.toInt())))
        receive(1)
        return saved - start
    }

    fun run(round: Int, name: String) {
        require(name.matches(Regex("[a-z_]+")))
        val file = work.resolve("$round-$name.part")
        check(!file.exists())
        val urls = listOf(primary, mirror).map { "http://127.0.0.1:$it/$round/$name" }
        var saved = 0L
        var outcome = "verified"
        val begin = System.nanoTime()
        if (name.startsWith("volume_")) {
            saved = volume(file, urls, name == "volume_restart")
        } else {
            val spec = UpdateFile(size, digest, urls)
            var cancelled = false
            var last = 0L
            val transfer = UpdateTransfer({ allowed(URI(it).toURL()) }, { cancelled }, ::connect)
            when (name) {
                "cancel_resume" -> {
                    try {
                        transfer.obtain(spec, file, urls, { if (it >= size / 4) cancelled = true })
                        error("Cancellation was ignored")
                    } catch (failure: DownloadCancelled) {
                        check(!DownloadRetry.retryable(failure))
                    }
                    saved = file.length()
                    check(saved in 1 until size)
                    check(file.readBytes().contentEquals(expected.copyOfRange(0, saved.toInt())))
                    // The user starts a new transfer. Only the partial file survives.
                    UpdateTransfer({ allowed(URI(it).toURL()) }, { false }, ::connect)
                        .obtain(spec, file, urls.drop(1), { last = it })
                }
                "bad_range", "bad_digest" -> {
                    val failure = runCatching { transfer.obtain(spec, file, urls, { last = it }) }.exceptionOrNull()
                    check(failure is IllegalStateException && failure !is DownloadCancelled) {
                        "$name did not reject the invalid download: $failure"
                    }
                    outcome = "rejected"
                    saved = file.length()
                    if (name == "bad_range") {
                        check(saved == size / 4 && last == saved)
                        check(file.readBytes().contentEquals(expected.copyOfRange(0, saved.toInt())))
                    } else {
                        check(!file.exists()) { "Unverified complete payload survived" }
                    }
                }
                else -> transfer.obtain(spec, file, urls, { last = it })
            }
            if (outcome == "verified") check(last == size) { "No complete progress event" }
        }
        val elapsed = System.nanoTime() - begin
        if (outcome == "verified") check(file.readBytes().contentEquals(expected))
        println(listOf(round, name, outcome, elapsed, saved, file.length()).joinToString("\t"))
    }
}

fun main(args: Array<String>) {
    val client = WeakNetworkProbe(File(args[0]), args[1].toInt(), args[2].toInt())
    client.run(0, "clean")
    for (round in 1..args[3].toInt()) for (name in args.drop(4)) client.run(round, name)
}
