package com.langame.lunet

import java.io.IOException
import java.io.InputStream
import java.net.HttpURLConnection
import java.net.URI
import java.net.URL
import java.nio.charset.CharacterCodingException
import javax.net.ssl.HttpsURLConnection

/** Player-selected, read-only collections. The URL is built locally and never follows redirects. */
internal object CommunityLibrary {
    private const val MAX_BYTES = 128 * 1024
    private const val BUDGET_NS = 20_000_000_000L
    private const val COLLECTION = "lunet-compat-library-1"
    private val reportKeys = setOf("format", "source", "game", "soc", "sdk", "version", "result", "settings")

    fun target(base: String, title: TransferTitle): URL {
        val raw = base.trim()
        val uri = runCatching { URI(raw) }.getOrNull()
        val host = uri?.host.orEmpty()
        require(uri != null && raw.length <= 1024 && uri.rawQuery == null &&
            DefaultCatalogPolicy.validateConfiguredRemoteUrl(raw, setOf(host)).allowed &&
            !host.endsWith('.') && uri.rawPath.split('/').all {
                it != "." && it != ".." && it.matches(Regex("[A-Za-z0-9._~-]*"))
            } && "//" !in uri.rawPath) { uiText(R.string.setup_community_invalid_url) }
        require(when (title.source) {
            "steam" -> title.id != "0" && title.id.toUIntOrNull()?.toString() == title.id
            "epic", "gog", "local" -> title.id.matches(Regex("[a-f0-9]{64}"))
            else -> false
        }) { uiText(R.string.setup_community_no_id) }
        return URL(raw.trimEnd('/') + "/v1/" + title.source + "/" + title.id + ".json")
    }

    fun fetch(
        base: String, title: TransferTitle, cancelled: () -> Boolean,
        open: (URL) -> HttpURLConnection = { it.openConnection() as HttpsURLConnection },
        now: () -> Long = System::nanoTime,
    ): String {
        val url = target(base, title)
        val start = now()
        fun active() {
            check(!cancelled()) { uiText(R.string.setup_community_cancelled) }
            check(now() - start < BUDGET_NS) { uiText(R.string.setup_community_timeout) }
        }
        active()
        try {
            val connection = open(url)
            try {
                connection.instanceFollowRedirects = false
                connection.connectTimeout = 8_000
                connection.readTimeout = 8_000
                connection.useCaches = false
                connection.setRequestProperty("Accept", "application/json")
                connection.setRequestProperty("Accept-Encoding", "identity")
                connection.setRequestProperty("User-Agent", "Lunet-Compatibility/1")
                val code = connection.responseCode
                active()
                check(code != 404) { uiText(R.string.setup_community_missing) }
                check(code == 200) { uiText(R.string.setup_community_http_error, code) }
                check(connection.contentType?.substringBefore(';')?.trim().equals("application/json", true) &&
                    (connection.contentEncoding ?: "identity").equals("identity", true)) { uiText(R.string.setup_community_encoding) }
                val size = connection.contentLengthLong
                check(size == -1L || size in 1L..MAX_BYTES.toLong()) { uiText(R.string.setup_community_response_size) }
                return connection.inputStream.use { read(it, size, ::active) }
            } finally {
                connection.disconnect()
            }
        } catch (e: IOException) {
            throw IllegalStateException(uiText(R.string.setup_community_read_failed), e)
        }
    }

    fun read(input: InputStream, declared: Long = -1L, active: () -> Unit = {}): String {
        val bytes = ByteArray(MAX_BYTES + 1)
        var count = 0
        while (count < bytes.size) {
            active()
            val n = input.read(bytes, count, bytes.size - count)
            active()
            if (n < 0) break
            check(n > 0) { uiText(R.string.setup_community_interrupted) }
            count += n
        }
        require(count in 1..MAX_BYTES) { uiText(R.string.setup_community_file_size) }
        require(declared < 0 || count.toLong() == declared) { uiText(R.string.setup_community_length_mismatch) }
        return try {
            bytes.decodeToString(endIndex = count, throwOnInvalidSequence = true)
        } catch (e: CharacterCodingException) {
            throw IllegalArgumentException(uiText(R.string.setup_community_utf8), e)
        }
    }

    /** Parse once with the bounded reader. Only allow settings already supported by this app. */
    fun records(text: String, title: TransferTitle, ratings: List<String>, online: Boolean): List<Map<String, Any>> {
        val root = MiniJson.parse(text, strict = true) as? Map<*, *> ?: error(uiText(R.string.setup_community_bad_format))
        val items = if (root["format"] == COLLECTION) {
            require(root.keys == setOf("format", "records")) { uiText(R.string.setup_community_unknown_fields) }
            root["records"] as? List<*> ?: error(uiText(R.string.setup_community_invalid_reports))
        } else {
            require(!online) { uiText(R.string.setup_community_unsupported_version) }
            listOf(root)
        }
        require(items.size in 1..32) { uiText(R.string.setup_community_report_count) }
        return items.map { item ->
            require(item is Map<*, *> && item.keys == reportKeys && item["format"] == "lunet-compat-1") {
                uiText(R.string.setup_community_invalid_report)
            }
            require(item["source"] == title.source && item["game"] == title.id) { uiText(R.string.setup_community_wrong_game) }
            val sdk = item["sdk"]
            val result = item["result"]
            require(sdk is Long && sdk in 29L..100L && result is String && result in ratings) { uiText(R.string.setup_community_invalid_result) }
            fun label(key: String): String {
                val value = item[key] as? String ?: error(uiText(R.string.setup_community_missing_device))
                require(value.length in 1..80 && value.codePoints().noneMatch {
                    Character.getType(it) in setOf(Character.CONTROL.toInt(), Character.FORMAT.toInt(), Character.SURROGATE.toInt())
                }) { uiText(R.string.setup_community_invalid_device) }
                return value
            }
            val raw = item["settings"] as? Map<*, *> ?: error(uiText(R.string.setup_community_missing_settings))
            val settings = raw.entries.associate { (k, v) ->
                // MiniJson returns Long for every JSON integer. Never truncate out-of-range values.
                val value = if (v is Long && v in Int.MIN_VALUE..Int.MAX_VALUE) v.toInt() else v
                require(k is String && value != null && PortableSettings.valid(k, value)) { uiText(R.string.setup_community_unsupported_settings) }
                k to value
            }
            mapOf("format" to "lunet-compat-1", "source" to title.source, "game" to title.id, "sdk" to sdk.toInt(),
                "soc" to label("soc"), "version" to label("version"), "result" to result, "settings" to settings)
        }
    }
}
