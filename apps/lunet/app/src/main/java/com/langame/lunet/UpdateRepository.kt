package com.langame.lunet

import android.content.Context
import java.io.File
import java.util.concurrent.Callable
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import org.json.JSONArray
import org.json.JSONObject

/** An imported catalog always takes precedence, including when it differs from the APK. */
internal fun UpdateFile.matchesSetup(installed: File, bundled: () -> String?): Boolean {
    val bytes = if (installed.isFile) {
        if (installed.length() != size) return false
        installed.readBytes()
    } else bundled()?.toByteArray() ?: return false
    return bytes.size.toLong() == size && UpdateProtocol.sha(bytes) == sha256
}

internal class UpdateRepository(
    private val app: Context,
    private val config: UpdateConfig,
    private val cancelled: () -> Boolean,
) {
    private val preferences = UpdateSources.prefs(app)
    private val channel = UpdateSources.channel(app, config)
    private val abi = ComponentManager.abi(app)
    private val key = "$abi.$channel." + config.publicKey
    private val offline = UpdateSources.folder(app)
    private val automatic = UpdateSources.mode(app) == UpdateSources.AUTO
    private val useBundled = automatic && channel == "stable"
    private val network by lazy { if (automatic) UpdateSources.network(app) else null }
    private val transfer = UpdateTransfer({ UpdateSources.allowed(app, config, it) }, cancelled,
        autoSwitch = automatic)
    private val cache = File(app.cacheDir, "updates")
    private val endpoints = config.feeds.getValue(channel)
    private val addresses by lazy { UpdateSources.order(app, endpoints, network) }

    private fun decode(text: String) = UpdateProtocol.release(text, config, channel, abi) { publicKey, manifest, signature ->
        val request = JSONObject().put("op", "verifyUpdate").put("root", ComponentManager.root(app).absolutePath)
            .put("catalog", manifest).put("signature", signature)
            .put("trustedKeys", JSONArray().put(publicKey).toString())
        JSONObject(ComponentNative.call(request.toString())).getBoolean("verified")
    }

    private data class Response(val release: UpdateRelease, val envelope: String, val index: Int, val elapsed: Long)

    private fun query(): List<Response> {
        if (offline != null) {
            val name = UpdateProtocol.fileName(endpoints.first())
            val text = UpdateSources.child(app, offline, name).use {
                UpdateTransfer.readDocument(it).decodeToString(throwOnInvalidSequence = true)
            }
            return listOf(Response(decode(text), text, -1, 0L))
        }
        val requests = addresses.map { url ->
            Callable {
                val start = System.nanoTime()
                val text = transfer.document(url)
                Response(decode(text), text, endpoints.indexOf(url), System.nanoTime() - start)
            }
        }
        // Strictly bounded checks include both feeds, so a fast, outdated mirror never wins.
        val pool = Executors.newFixedThreadPool(minOf(4, requests.size))
        try {
            return pool.invokeAll(requests, 18, TimeUnit.SECONDS).mapNotNull {
                if (it.isCancelled) null else try {
                    it.get()
                } catch (_: java.util.concurrent.ExecutionException) {
                    // Only independently verified successes can be candidates.
                    null
                }
            }
        } finally {
            pool.shutdownNow()
        }
    }

    data class Report(val release: UpdateRelease, val newSetup: Boolean, val partial: Boolean) {
        // A fresh install prepares its first catalog when a game needs it.
        fun notice(installedCode: Long, hasCatalog: Boolean): String? {
            val app = release.newerThan(installedCode)
            return when {
                app != null -> uiText(R.string.update_version_available, app.version)
                newSetup && hasCatalog -> uiText(R.string.update_components_available)
                else -> null
            }
        }
    }

    private fun cachedRelease() = preferences.getString("$key.envelope", null)?.let(::decode)

    /** Recheck the signed record against the installed files without contacting either service. */
    fun cachedReport(): Report? = cachedRelease()?.let {
        requireCurrent(it)
        Report(it, hasNewSetup(it), partial = true)
    }

    fun checkUpdates(installedCode: Long? = null): Report {
        val results = query()
        if (results.isEmpty() && installedCode != null && offline == null && !cancelled()) {
            // Retry only a downloaded app. A cached catalog must never claim the device is up to date.
            val saved = cachedRelease()
            if (saved != null && transfer.hasDownloadedApp(cache, saved, installedCode)) {
                requireCurrent(saved)
                return Report(saved, newSetup = false, partial = true)
            }
        }
        val release = select(results)
        return Report(release, hasNewSetup(release), offline == null && results.size < addresses.size)
    }

    fun checkRelease(): UpdateRelease = select(query())

    private fun select(results: List<Response>): UpdateRelease {
        synchronized(history) {
            if (cancelled()) throw DownloadCancelled()
            val best = UpdateProtocol.select(results.map { it.release },
                preferences.getLong(key, 0L), preferences.getString("$key.digest", null),
                preferences.getLong("$key.code", 0L), preferences.getString("$key.apk", null))
            val editor = preferences.edit().putLong(key, best.revision).putString("$key.digest", best.fingerprint)
            editor.putString("$key.setup", best.components?.sha256)
            editor.putString("$key.envelope", results.first { it.release == best }.envelope)
            best.app?.let { editor.putLong("$key.code", it.code).putString("$key.apk", it.file.sha256) }
            check(editor.commit()) { uiText(R.string.update_record_failed) }
            results.filter { it.index >= 0 && it.release == best }.minByOrNull { it.elapsed }?.let {
                UpdateSources.routes.remember(network, endpoints[it.index], downloaded = false)
            }
            return best
        }
    }

    fun requireCurrent(release: UpdateRelease) {
        check(channel == UpdateSources.channel(app, config) && release.channel == channel &&
            release.fingerprint == preferences.getString("$key.digest", null)) { uiText(R.string.update_version_changed) }
    }

    fun acceptsBundled(digest: String): Boolean = useBundled &&
        (!preferences.contains(key) || preferences.getString("$key.setup", null) == digest)

    /** Only the APK's signed channel can provision a game without a source picker. */
    fun prepareGameCatalog(status: JSONObject): Boolean {
        val existing = status.optBoolean("catalogConfigured")
        if (offline != null || status.optBoolean("offline")) return false
        val installed = File(ComponentManager.root(app), "setup.json")
        if (existing && (status.optString("signature") != "verified" || !installed.isFile)) return false
        // The APK signs the initial catalog and both download locations. A known
        // newer catalog, an existing installation or a custom source always wins.
        if (!existing && !installed.exists() && useBundled) {
            val seed = DefaultSetupSource.bundledSetup(app)
            if (seed != null) {
                val digest = UpdateProtocol.sha(seed.toByteArray())
                if (acceptsBundled(digest)) {
                    verifyCatalog(seed)
                    if (cancelled()) throw DownloadCancelled()
                    synchronized(history) {
                        if (acceptsBundled(digest) && UpdateSources.mode(app) == UpdateSources.AUTO && channel == UpdateSources.channel(app, config)) {
                            ComponentManager.importUpdate(app, seed)
                            return true
                        }
                    }
                }
            }
        }
        val release = checkRelease()
        if (release.components == null || (existing && !hasNewSetup(release))) return false
        val (bundle, _) = review(release)
        if (existing) {
            val old = installed.inputStream().use(SetupConfigInput::read)
            if (!sameReleaseSources(old, bundle)) return false
        }
        if (cancelled()) throw DownloadCancelled()
        requireCurrent(release)
        ComponentManager.importUpdate(app, bundle)
        return true
    }

    private fun hasNewSetup(release: UpdateRelease): Boolean {
        val spec = release.components ?: return false
        val active = File(ComponentManager.root(app), "setup.json")
        return !spec.matchesSetup(active) {
            if (useBundled && !ComponentManager.configured(app)) DefaultSetupSource.bundledSetup(app) else null
        }
    }

    private fun obtain(spec: UpdateFile, progress: (Long) -> Unit): File {
        val file = spec.cachedIn(cache)
        val source = offline?.let { tree -> { UpdateSources.child(app, tree, spec.name) } }
        val route = transfer.obtain(spec, file, UpdateSources.order(app, spec.urls, network), progress, source)
        if (route != null && spec.name.endsWith(".apk")) UpdateSources.routes.remember(network, route, downloaded = true)
        return file
    }

    fun apk(release: UpdateRelease, progress: (Long) -> Unit): File {
        requireCurrent(release)
        val apk = requireNotNull(release.app)
        val file = obtain(apk.file, progress)
        requireCurrent(release)
        ApkUpdate.validate(app, file, apk)
        return file
    }

    fun review(release: UpdateRelease): Pair<String, JSONObject> {
        requireCurrent(release)
        val file = obtain(requireNotNull(release.components)) {}
        val bundle = file.inputStream().use(SetupConfigInput::read)
        val summary = verifyCatalog(bundle)
        requireCurrent(release)
        return bundle to summary
    }

    private fun verifyCatalog(bundle: String): JSONObject {
        check(ComponentManager.hasProductKeys(app)) { uiText(R.string.update_no_key) }
        val summary = ComponentManager.previewSetup(app, bundle)
        check(summary.getString("signature") == "verified" && summary.optString("proxyHost").isBlank() &&
            !summary.optBoolean("offline")) { uiText(R.string.update_invalid_source) }
        val hosts = summary.getJSONArray("hosts")
        check(hosts.length() > 0 && (0 until hosts.length()).all {
            val value = hosts.getString(it)
            config.allows(if ("://" in value) value else "https://$value/")
        }) { uiText(R.string.update_untrusted_component) }
        val sources = JSONObject(JSONObject(bundle).getString("sources"))
        val bases = sources.getJSONObject("sources")
        val mirrors = sources.optJSONObject("mirrors")
        for (source in bases.keys()) {
            val urls = mutableListOf(bases.getString(source))
            mirrors?.optJSONArray(source)?.let { items -> for (i in 0 until items.length()) urls += items.getString(i) }
            check(UpdateProtocol.validMirrors(urls, config.trustedHosts)) { uiText(R.string.update_invalid_source) }
        }
        return summary
    }

    companion object {
        private val history = Any()
    }
}
