package com.langame.lunet

import java.io.ByteArrayOutputStream
import java.io.File
import java.io.FilterInputStream
import java.io.IOException
import java.io.InputStream
import java.io.OutputStream
import java.net.HttpURLConnection
import java.net.URI
import java.net.URISyntaxException
import java.net.URL
import java.util.Base64
import java.util.UUID
import javax.net.ssl.HttpsURLConnection
import javax.net.ssl.SSLException

/** No credentials in a URL, redirect, generated toString or exception message. */
internal class SaveDavLogin(address: String, val username: String, val password: String) {
    val directory: String

    init {
        val raw = address.trim().trimEnd('/')
        val uri = try { URI(raw) } catch (_: URISyntaxException) { null }
        require(raw.length in 1..2048 && uri != null && uri.scheme.equals("https", true) &&
            !uri.host.isNullOrBlank() && uri.rawUserInfo == null && uri.rawQuery == null &&
            uri.rawFragment == null && (uri.port == -1 || uri.port in 1..65535) &&
            uri.path.split('/').none { it == "." || it == ".." } &&
            !Regex("(?i)%(2f|5c|25)").containsMatchIn(raw) &&
            uri.path.none { it.isISOControl() || it == '\\' }) {
            uiText(R.string.saves_dav_invalid_url)
        }
        require(username.isNotBlank() && username.length <= 256 && ':' !in username &&
            password.length in 1..1024 && (username + password).none { it.isISOControl() }) {
            uiText(R.string.saves_dav_check_login)
        }
        directory = uri.toASCIIString() + "/"
    }

    fun authorization(): String {
        val bytes = "$username:$password".toByteArray()
        return try { "Basic " + Base64.getEncoder().encodeToString(bytes) } finally { bytes.fill(0) }
    }
}

/**
 * Android HttpURLConnection has no PROPFIND/MOVE. Store a separate, bounded directory index
 * per game/folder. Only the conditional PUT of the index publishes a verified archive. A stale
 * reader can leave an unlisted blob, but cannot silently replace another writer's history.
 * Each SaveMirror operation owns one instance and its observed strong ETag.
 */
internal class SaveWebDav(
    private val login: SaveDavLogin,
    title: TransferTitle,
    folder: String,
    private val cache: File,
    private val active: () -> Boolean,
    private val connect: (URL) -> HttpURLConnection = { it.openConnection() as HttpsURLConnection },
) : SaveDirectory {
    private val prefix = SaveMirror.versionPrefix(title, folder)
    private val index = "dav-${prefix}index.txt"
    private class History(val rows: Map<String, String>, val etag: String?)
    private var seen: History? = null

    // Test only a unique, short-lived marker. Never test conditional writes on user content.
    fun checkWritable() {
        val marker = "lunet-check-${UUID.randomUUID()}.txt"
        val payload = UUID.randomUUID().toString().toByteArray()
        expect(put(marker, null, payload), 201)
        val tag = readText(marker) { body, tag ->
            check(body == payload.decodeToString()) { uiText(R.string.saves_dav_read_test_failed) }
            tag
        } ?: error(uiText(R.string.saves_dav_read_new_failed))
        val stale = "\"${UUID.randomUUID()}\""
        check(put(marker, null, payload) == 412 && put(marker, stale, payload) == 412) {
            uiText(R.string.saves_dav_unsupported)
        }
        val connection = request(marker, "DELETE")
        try {
            connection.setRequestProperty("If-Match", tag)
            expect(connection.responseCode, 200, 204)
        } finally { connection.disconnect() }
        names()
    }

    override fun names(): List<String> {
        val current = readText(index) { text, tag ->
            val lines = text.removeSuffix("\n").split('\n')
            require(lines.first() == HEADER && lines.size in 2..(SaveMirror.MAX_VERSIONS + 1)) { BAD_INDEX }
            val rows = linkedMapOf<String, String>()
            for (line in lines.drop(1)) {
                val name = line.substringBefore(' ')
                val blob = line.substringAfter(' ', "")
                // The server only selects an opaque ID. It never supplies a URL or relative path.
                require(name.startsWith(prefix) && name.length <= 220 && BLOB.matches(blob) &&
                    rows.put(name, blob) == null) { BAD_INDEX }
            }
            History(rows, tag)
        } ?: History(emptyMap(), null)
        seen = current
        return current.rows.keys.toList()
    }

    override fun open(name: String) = download(checkNotNull(seen?.rows?.get(name)) { BAD_INDEX })

    override fun publish(name: String, write: (OutputStream) -> Unit, verify: (InputStream) -> Unit) {
        val prior = checkNotNull(seen)
        check(name !in prior.rows && name.startsWith(prefix) && prior.rows.size < SaveMirror.MAX_VERSIONS) { BAD_INDEX }
        val blob = UUID.randomUUID().toString()
        // Stage privately for Content-Length. Do not buffer multi-GiB ZIPs in the Android heap.
        val archive = File.createTempFile("save-upload-", ".zip", cache)
        try {
            archive.outputStream().buffered().use(write)
            val code = upload("lunet-dav-$blob.zip", null, archive.length(), "application/zip") { output ->
                archive.inputStream().use { input ->
                    val buffer = ByteArray(64 * 1024)
                    while (true) {
                        ensureActive()
                        val n = input.read(buffer)
                        if (n < 0) break
                        output.write(buffer, 0, n)
                    }
                }
            }
            expect(code, 201)
        } finally { archive.delete() }
        // The verifier checks both ZIP contents and the current heads before returning.
        download(blob).use(verify)
        check(seen?.etag == prior.etag) { CONFLICT }
        val body = buildString {
            appendLine(HEADER)
            for ((version, id) in prior.rows) appendLine("$version $id")
            appendLine("$name $blob")
        }
        ensureActive()
        val code = put(index, prior.etag, body.toByteArray())
        if (prior.etag == null) expect(code, 201) else expect(code, 200, 204)
        // SaveMirror reads the committed history again before recording its local base.
    }

    private fun request(file: String, method: String): HttpURLConnection {
        ensureActive()
        return connect(URL(login.directory + file)).apply {
            instanceFollowRedirects = false
            useCaches = false
            connectTimeout = 8_000
            readTimeout = 20_000
            requestMethod = method
            setRequestProperty("Authorization", login.authorization())
            setRequestProperty("Cache-Control", "no-store")
            setRequestProperty("Accept-Encoding", "identity")
        }
    }

    private fun ensureActive() = check(active()) { uiText(R.string.saves_sync_stopped) }

    private fun expect(code: Int, vararg allowed: Int) {
        if (code in allowed) return
        error(when (code) {
            401, 403 -> uiText(R.string.saves_dav_denied)
            404, 409 -> uiText(R.string.saves_dav_missing)
            412 -> CONFLICT
            in 300..399 -> uiText(R.string.saves_dav_redirect)
            else -> uiText(R.string.saves_dav_http_error, code)
        })
    }

    private fun <T> readText(file: String, process: (String, String) -> T): T? {
        val connection = request(file, "GET")
        try {
            val status = connection.responseCode
            if (status == 404) return null
            expect(status, 200)
            val tag = connection.getHeaderField("ETag").orEmpty()
            check(STRONG_ETAG.matches(tag)) { uiText(R.string.saves_dav_weak_etag) }
            val bytes = ByteArrayOutputStream()
            connection.inputStream.use { input ->
                val buffer = ByteArray(4096)
                while (true) {
                    ensureActive()
                    val count = input.read(buffer)
                    if (count == -1) break
                    require(bytes.size() + count <= MAX_INDEX) { BAD_INDEX }
                    bytes.write(buffer, 0, count)
                }
            }
            return process(bytes.toString("UTF-8"), tag)
        } finally { connection.disconnect() }
    }

    private fun download(blob: String): InputStream {
        val connection = request("lunet-dav-$blob.zip", "GET")
        try {
            expect(connection.responseCode, 200)
            return object : FilterInputStream(connection.inputStream) {
                override fun read(): Int { ensureActive(); return super.read() }
                override fun read(b: ByteArray, off: Int, len: Int): Int {
                    ensureActive()
                    return super.read(b, off, len)
                }

                override fun close() {
                    try { super.close() } finally { connection.disconnect() }
                }
            }
        } catch (failure: Exception) {
            connection.disconnect()
            throw failure
        }
    }

    private fun put(file: String, match: String?, bytes: ByteArray) =
        upload(file, match, bytes.size.toLong(), "text/plain; charset=utf-8") { it.write(bytes) }

    private fun upload(file: String, match: String?, length: Long, type: String, send: (OutputStream) -> Unit): Int {
        val connection = request(file, "PUT")
        try {
            if (match == null) connection.setRequestProperty("If-None-Match", "*")
            else connection.setRequestProperty("If-Match", match)
            connection.setRequestProperty("Content-Type", type)
            connection.doOutput = true
            connection.setFixedLengthStreamingMode(length)
            connection.outputStream.use(send)
            return connection.responseCode
        } finally { connection.disconnect() }
    }

    companion object {
        private val BAD_INDEX get() = uiText(R.string.saves_dav_invalid_index)
        private const val HEADER = "lunet-webdav-1"
        private const val MAX_INDEX = 64 * 1024
        private val CONFLICT get() = uiText(R.string.saves_dav_conflict)
        private val BLOB = Regex("[a-f0-9]{8}(-[a-f0-9]{4}){3}-[a-f0-9]{12}")
        private val STRONG_ETAG = Regex("\"[!#-~]{1,256}\"")

        /** HttpURLConnection exception messages can contain the complete user-supplied URL. */
        fun <T> transfer(task: () -> T): T = try {
            task()
        } catch (_: SSLException) {
            error(uiText(R.string.saves_dav_tls_failed))
        } catch (_: IOException) {
            error(uiText(R.string.saves_dav_interrupted))
        }
    }
}
