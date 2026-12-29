package com.langame.lunet

import java.net.URI
import java.security.MessageDigest

/** Only the APK supplies the update key. A mirror can provide bytes but never new trust roots. */
internal data class UpdateConfig(
    val publicKey: String,
    val feeds: Map<String, List<String>>,
    val trustedHosts: Set<String>,
) {
    fun allows(url: String): Boolean = UpdateProtocol.https(url, trustedHosts)
    fun channel(preference: String?): String = preference?.takeIf { it in feeds } ?: "stable"
}

/** A user-imported catalog, private mirror or proxy must survive a change of release tag. */
internal fun sameReleaseSources(previous: String, next: String): Boolean {
    fun roots(bundle: String): Map<String, List<String>>? {
        val raw = (MiniJson.parse(bundle, strict = true) as? Map<*, *>)?.get("sources") as? String ?: return null
        val config = MiniJson.parse(raw, strict = true) as? Map<*, *> ?: return null
        if (config.keys != setOf("sources", "mirrors")) return null
        val sources = config["sources"] as? Map<*, *> ?: return null
        val mirrors = config["mirrors"] as? Map<*, *> ?: return null
        if (sources.isEmpty() || mirrors.keys != sources.keys) return null
        return sources.entries.associate { (key, base) ->
            val urls = listOf(base) + (mirrors[key] as? List<*> ?: return null)
            if (urls.size < 2) return null
            (key as? String ?: return null) to urls.map { value ->
                val url = value as? String ?: return null
                if (!UpdateProtocol.https(url) || !url.substringAfterLast('/').matches(Regex("v[0-9]+[.][0-9]+[.][0-9]+"))) return null
                url.substringBeforeLast('/')
            }
        }
    }
    return roots(previous)?.let { it == roots(next) } == true
}

internal data class UpdateFile(val size: Long, val sha256: String, val urls: List<String>) {
    val name: String get() = UpdateProtocol.fileName(urls.first())
}

internal data class AppRelease(val version: String, val code: Long, val file: UpdateFile)
internal data class UpdateRelease(
    val channel: String,
    val revision: Long,
    val fingerprint: String,
    val notes: String,
    val app: AppRelease?,
    val components: UpdateFile?,
) {
    fun newerThan(code: Long) = app?.takeIf { it.code > code }
    fun accepts(previous: Long, digest: String?): Boolean =
        revision > previous || revision == previous && fingerprint == digest
}

internal object UpdateProtocol {
    const val MAX_DOCUMENT = 65536
    const val MAX_SETUP = 1048576L
    private val hex = Regex("[a-f0-9]{64}")
    private val file = Regex("[a-zA-Z0-9_-][a-zA-Z0-9._-]{0,159}")
    private val domain = Regex("[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?(?:\\.[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?)+")

    fun sha(bytes: ByteArray): String = MessageDigest.getInstance("SHA-256").digest(bytes).toHexString()

    fun https(url: String, hosts: Set<String>? = null): Boolean {
        if (url.length !in 1..4096 || '\\' in url) return false
        val uri = try { URI(url) } catch (_: java.net.URISyntaxException) { return false }
        val host = uri.host?.lowercase() ?: return false
        return uri.scheme == "https" && uri.port in listOf(-1, 443) &&
            uri.rawUserInfo == null && uri.rawFragment == null && !uri.rawAuthority.endsWith(':') &&
            (hosts == null || host in hosts) && validHost(host)
    }

    private fun validHost(host: String) = host.length <= 253 && domain.matches(host) &&
        host.substringAfterLast('.').any { it in 'a'..'z' } &&
        DefaultCatalogPolicy.validateConfiguredRemoteUrl("https://$host/", setOf(host)).allowed

    fun fileName(url: String): String = URI(url).rawPath.substringAfterLast('/').also { require(file.matches(it)) }

    private fun Any?.obj() = this as? Map<*, *> ?: error(uiText(R.string.update_invalid_manifest))
    private fun Any?.str() = this as? String ?: error(uiText(R.string.update_missing_field))
    private fun Any?.number(limit: Long) = (this as? Long)?.takeIf { it in 1..limit } ?: error(uiText(R.string.update_invalid_number))
    private fun Any?.strings(range: IntRange): List<String> {
        val list = this as? List<*> ?: error(uiText(R.string.update_invalid_urls))
        require(list.size in range && list.distinct().size == list.size)
        return list.map { it.str() }
    }

    private fun parse(text: String): Map<*, *> {
        require(text.toByteArray().size in 1..MAX_DOCUMENT)
        return MiniJson.parse(text, strict = true).obj()
    }

    /** Feeds and downloads share a route, but each host still needs explicit trust. */
    fun provider(url: String): String = when (val host = URI(url).host.lowercase()) {
        "raw.githubusercontent.com" -> "github.com"
        "api.gitcode.com" -> "gitcode.com"
        else -> host
    }

    fun validMirrors(urls: List<String>, hosts: Set<String>): Boolean =
        urls.all { https(it, hosts) } && urls.map(::provider).distinct().size >= 2

    private fun urls(value: Any?, hosts: Set<String>): List<String> {
        val list = value.strings(2..8)
        require(validMirrors(list, hosts) && list.all { URI(it).rawQuery == null })
        require(list.map(::fileName).distinct().size == 1)
        return list
    }

    fun config(text: String): UpdateConfig {
        val root = parse(text)
        require(root.keys == setOf("schema", "publicKey", "feeds", "trustedHosts") && root["schema"] == 1L)
        val key = root["publicKey"].str()
        require(hex.matches(key))
        val hosts = root["trustedHosts"].strings(2..32).toSet()
        require(hosts.all(::validHost))
        val feeds = root["feeds"].obj()
        require("stable" in feeds && feeds.keys.all { it == "stable" || it == "beta" })
        val sources = feeds.entries.associate { it.key.str() to urls(it.value, hosts) }
        val all = sources.values.flatten()
        require(all.all { it.endsWith(".json") } && all.distinct().size == all.size)
        return UpdateConfig(key, sources, hosts)
    }

    fun release(
        text: String, config: UpdateConfig, channel: String, abi: String,
        verify: (String, String, String) -> Boolean,
    ): UpdateRelease {
        val envelope = parse(text)
        require(envelope.keys == setOf("manifest", "signature"))
        val manifest = envelope["manifest"].str()
        val signature = envelope["signature"].str()
        require(signature.matches(Regex("[a-f0-9]{128}")) && verify(config.publicKey, manifest, signature))
        val root = parse(manifest)
        require(root.keys.all { it in setOf("schema", "channel", "target", "revision", "notes", "app", "components") })
        require(root["schema"] == 1L && channel in config.feeds && root["channel"] == channel &&
            root["target"] == "android-$abi")
        val notes = root["notes"].str()
        require(notes.toByteArray().size <= 4096)
        val fields = setOf("size", "sha256", "urls")
        fun artifact(entry: Map<*, *>, limit: Long): UpdateFile {
            val digest = entry["sha256"].str()
            require(hex.matches(digest))
            val mirrors = urls(entry["urls"], config.trustedHosts)
            require(mirrors.map(::provider) == config.feeds.getValue(channel).map(::provider))
            return UpdateFile(entry["size"].number(limit), digest, mirrors)
        }
        val app = if ("app" in root) {
            val entry = root["app"].obj()
            require(entry.keys == fields + setOf("version", "versionCode"))
            val version = entry["version"].str()
            require(version.isNotBlank() && version.toByteArray().size <= 128 && version.none(Char::isISOControl))
            val apk = artifact(entry, Int.MAX_VALUE.toLong())
            require(apk.name.endsWith(".apk"))
            AppRelease(version, entry["versionCode"].number(2_100_000_000L), apk)
        } else null
        val setup = if ("components" in root) {
            val entry = root["components"].obj()
            require(entry.keys == fields)
            artifact(entry, MAX_SETUP).also { require(it.name == "setup.json") }
        } else null
        require(app != null || setup != null)
        return UpdateRelease(channel, root["revision"].number(Long.MAX_VALUE), sha(manifest.toByteArray()), notes, app, setup)
    }

    /** A fast but lagging mirror cannot suppress an observed revision. Equal revisions must agree. */
    fun select(candidates: List<UpdateRelease>, previous: Long, digest: String?,
               previousApp: Long = 0, previousApk: String? = null): UpdateRelease {
        val best = candidates.maxByOrNull { it.revision } ?: error(uiText(R.string.update_no_verified_catalog))
        check(best.accepts(previous, digest)) { uiText(R.string.update_outdated_catalog) }
        check(candidates.none { it.revision == best.revision && it.fingerprint != best.fingerprint }) {
            uiText(R.string.update_catalog_conflict)
        }
        best.app?.let { next ->
            fun compatible(code: Long, sha: String?) = next.code > code || next.code == code && next.file.sha256 == sha
            check(compatible(previousApp, previousApk) &&
                candidates.mapNotNull { it.app }.all { compatible(it.code, it.file.sha256) }) {
                uiText(R.string.update_version_conflict)
            }
        }
        return best
    }
}
