package com.langame.lunet

import android.content.Context
import org.json.JSONObject
import java.io.File
import java.io.FileNotFoundException
import java.io.InputStream
import java.net.URI
import java.net.URL

internal class SetupPreview(val bundle: String, val summary: JSONObject, val managed: Boolean = false)

/**
 * A product can deliver a signed setup bundle or a local descriptor pointing to it.
 * The APK and the private store are the only sources of trust keys. Fetching and
 * previewing never mutate the component store.
 */
internal object DefaultSetupSource {
    const val ASSET_PATH = "lunet-setup/default-setup.json"
    const val TRUSTED_PRODUCT_RELATIVE = "lunet-product/default-setup.json"
    const val REMOTE_CATALOG_FILE_NAME = "remote-catalog.json"
    const val REMOTE_CATALOG_RELATIVE = "lunet-product/$REMOTE_CATALOG_FILE_NAME"
    const val REMOTE_ASSET_PATH = "lunet-setup/$REMOTE_CATALOG_FILE_NAME"
    const val KEYS_ASSET_PATH = "lunet-setup/trusted_keys.json"
    const val MAX_REMOTE_CONFIG_BYTES = 64 * 1024

    data class PreviewChecks(
        val signatureVerified: Boolean = false,
        val hosts: List<String> = emptyList(),
        val proxyHost: String? = null,
    )

    fun trustedProductFile(context: Context): File =
        File(context.filesDir, TRUSTED_PRODUCT_RELATIVE)

    fun remoteCatalogConfigFile(context: Context): File =
        File(context.filesDir, REMOTE_CATALOG_RELATIVE)

    /** Discovered local/product catalog JSON files (first sorted candidate wins). */
    private fun discoverTrustedProductJson(context: Context, includeExternal: Boolean): File? {
        val primary = trustedProductFile(context)
        if (primary.isFile) return primary
        val dirs = listOfNotNull(
            File(context.filesDir, "lunet-product"),
            if (includeExternal) context.getExternalFilesDir(null)?.let { File(it, "lunet-product") } else null,
        )
        for (dir in dirs) {
            val found = dir.listFiles()
                ?.filter {
                    it.isFile &&
                        it.length() > 0L &&
                        it.name.endsWith(".json", ignoreCase = true) &&
                        !it.name.equals(REMOTE_CATALOG_FILE_NAME, ignoreCase = true) &&
                        !it.name.equals("trusted_keys.json", ignoreCase = true)
                }
                ?.sortedBy { it.name }
                ?.firstOrNull()
            if (found != null) return found
        }
        return null
    }

    /**
     * Parses a local remote-catalog descriptor JSON (`url`, `trustedHosts`, optional
     * `requireSignature` defaulting to `true`). Uses [MiniJson] so it runs identically in plain
     * JVM unit tests and on Android.
     */
    fun parseRemoteCatalogConfig(json: String): DefaultCatalogPolicy.RemoteCatalogSource? {
        if (json.isBlank() || json.toByteArray().size > MAX_REMOTE_CONFIG_BYTES) return null
        val root = MiniJson.parse(json) as? Map<*, *> ?: return null
        if (root.keys.any { it !in setOf("url", "trustedHosts", "requireSignature") }) return null
        val url = (root["url"] as? String)?.trim()?.takeIf { it.isNotEmpty() } ?: return null
        val rawHosts = root["trustedHosts"] as? List<*> ?: return null
        val trustedHosts = LinkedHashSet<String>()
        for (item in rawHosts) {
            val host = (item as? String)?.trim() ?: return null
            if (host.isEmpty()) return null
            trustedHosts.add(host)
        }
        val requireSignature = when (val raw = root["requireSignature"]) {
            null -> if (root.containsKey("requireSignature")) return null else true
            is Boolean -> raw
            else -> return null
        }
        return DefaultCatalogPolicy.RemoteCatalogSource(
            url = url,
            trustedHosts = trustedHosts,
            requireSignature = requireSignature,
        )
    }

    /** Reads and parses a local remote-catalog descriptor file if present and within size bounds. */
    fun loadRemoteCatalogConfig(file: File): DefaultCatalogPolicy.RemoteCatalogSource? {
        if (!file.isFile) return null
        val len = file.length()
        if (len <= 0L || len > MAX_REMOTE_CONFIG_BYTES.toLong()) return null
        return file.inputStream().use { parseRemoteCatalogConfig(SetupConfigInput.read(it)) }
    }

    private fun asset(context: Context, name: String): InputStream? = try {
        context.assets.open(name)
    } catch (_: FileNotFoundException) {
        null
    }

    // APK assets stay immutable for the process lifetime. Avoid an asset miss on every perf sample.
    private var keyAsset: String? = null
    @Synchronized fun bundledKeys(context: Context): String? {
        if (keyAsset == null) keyAsset = asset(context, KEYS_ASSET_PATH)?.use(SetupConfigInput::read).orEmpty()
        return keyAsset?.takeIf { it.isNotEmpty() }
    }

    /** A damaged higher-priority descriptor must not silently delegate to another endpoint. */
    private fun discoverRemoteCatalogConfig(context: Context, includeExternal: Boolean): DefaultCatalogPolicy.RemoteCatalogSource? {
        asset(context, REMOTE_ASSET_PATH)?.use {
            return checkNotNull(parseRemoteCatalogConfig(SetupConfigInput.read(it))) { ComponentSetupText.defaultSetupRejected }
        }
        val candidates = listOfNotNull(
            remoteCatalogConfigFile(context),
            if (includeExternal) context.getExternalFilesDir(null)?.let { File(it, REMOTE_CATALOG_RELATIVE) } else null,
        )
        val file = candidates.firstOrNull { it.isFile } ?: return null
        return checkNotNull(loadRemoteCatalogConfig(file)) { ComponentSetupText.defaultSetupRejected }
    }

    fun bundledSetup(context: Context): String? = asset(context, ASSET_PATH)?.use(SetupConfigInput::read)

    fun hasReleaseDescriptor(context: Context): Boolean =
        asset(context, ASSET_PATH)?.use { true } == true || asset(context, REMOTE_ASSET_PATH)?.use { true } == true

    /** Only APK/private provisioning can initiate a first-run request without a source picker. */
    fun autoPreviewAvailable(context: Context): Boolean =
        hasReleaseDescriptor(context) ||
            trustedProductFile(context).isFile || remoteCatalogConfigFile(context).isFile

    /** Only a provisioned catalog can extend its reviewed mirrors to a separate CDN host. */
    fun allowsCdnRedirect(context: Context, urls: List<String>, target: URL): Boolean {
        val descriptor = discoverRemoteCatalogConfig(context, includeExternal = false) ?: return false
        if (!descriptor.requireSignature || !ComponentManager.hasProductKeys(context)) return false
        return (urls + descriptor.url + target.toString()).all {
            DefaultCatalogPolicy.validateConfiguredRemoteUrl(it, descriptor.trustedHosts).allowed
        }
    }

    /** Preview on the component worker. The UI must still ask before calling importSetup. */
    fun loadForReview(context: Context, cancelled: () -> Boolean): SetupPreview {
        val bundled = bundledSetup(context)
        val includeExternal = bundled == null && !autoPreviewAvailable(context)
        val product = if (bundled == null) discoverTrustedProductJson(context, includeExternal) else null
        val remote = if (bundled == null && product == null) discoverRemoteCatalogConfig(context, includeExternal) else null
        // A selected offline folder or a newer signed release takes priority over the APK seed.
        if (bundled != null || (remote != null && !includeExternal)) {
            UpdateSources.config(context)?.let { config ->
                val repository = UpdateRepository(context, config, cancelled)
                if (bundled == null || !repository.acceptsBundled(UpdateProtocol.sha(bundled.toByteArray()))) {
                    val release = repository.checkRelease()
                    if (release.components != null) {
                        val (bundle, summary) = repository.review(release)
                        return SetupPreview(bundle, summary, managed = true)
                    }
                    check(bundled == null && UpdateSources.folder(context) == null) { uiText(R.string.setup_default_missing) }
                }
            }
        }
        val (bundle, summary) = prepare(
            bundledAvailable = bundled != null,
            trustedProductAvailable = product != null,
            configuredRemote = remote,
            loadLocalBytes = { bundled ?: checkNotNull(product).inputStream().use(SetupConfigInput::read) },
            fetchRemoteBytes = {
                check(ComponentManager.hasProductKeys(context)) { ComponentSetupText.defaultSetupUnsigned }
                DefaultCatalogDownload.fetch(checkNotNull(remote), cancelled)
            },
        ) { bundle ->
            if (cancelled()) throw DownloadCancelled()
            val summary = ComponentManager.previewSetup(context, bundle)
            val hosts = summary.getJSONArray("hosts")
            summary to PreviewChecks(
                signatureVerified = summary.getString("signature") == "verified",
                hosts = List(hosts.length()) { hosts.getString(it) },
                proxyHost = summary.optString("proxyHost").takeIf { it.isNotBlank() },
            )
        }
        return SetupPreview(bundle, summary, managed = bundled != null && summary.optString("proxyHost").isBlank())
    }

    /**
     * Rust authenticates the exact catalog bytes. Sources are a separate, unsigned field in
     * setup.json, so all payload/mirror hosts must also be in the local descriptor. A remote
     * response cannot introduce a download proxy.
     */
    fun <T> prepare(
        bundledAvailable: Boolean,
        trustedProductAvailable: Boolean,
        configuredRemote: DefaultCatalogPolicy.RemoteCatalogSource?,
        loadLocalBytes: () -> String,
        fetchRemoteBytes: (String) -> String,
        preview: (String) -> Pair<T, PreviewChecks>,
    ): Pair<String, T> {
        val source = DefaultCatalogPolicy.choose(bundledAvailable, trustedProductAvailable, configuredRemote)
        val remote = configuredRemote?.takeIf { source.kind == DefaultCatalogPolicy.Kind.ConfiguredRemote }
        val bytes = when (source.kind) {
            DefaultCatalogPolicy.Kind.Bundled, DefaultCatalogPolicy.Kind.TrustedProduct -> loadLocalBytes()
            DefaultCatalogPolicy.Kind.ConfiguredRemote -> fetchRemoteBytes(checkNotNull(source.remoteUrl))
            DefaultCatalogPolicy.Kind.LocalJsonFallback -> error(when {
                configuredRemote == null -> ComponentSetupText.noDefaultSetup
                !configuredRemote.requireSignature -> ComponentSetupText.defaultSetupUnsigned
                else -> ComponentSetupText.defaultSetupRejected
            })
        }
        check(bytes.isNotBlank()) { ComponentSetupText.noDefaultSetup }
        val (summary, checks) = preview(bytes)
        val hosts = checks.hosts + listOfNotNull(checks.proxyHost)
        check(disallowedPreviewHosts(hosts).isEmpty()) { ComponentSetupText.defaultSetupRejected }
        check(checks.signatureVerified) { ComponentSetupText.defaultSetupUnsigned }
        if (remote != null) {
            check(checks.proxyHost == null && hosts.isNotEmpty() && hosts.all {
                DefaultCatalogPolicy.hostMatchesTrusted(hostOf(it), remote.trustedHosts)
            }) { ComponentSetupText.defaultSetupRejected }
        }
        return bytes to summary
    }

    fun hostOf(value: String): String {
        val trimmed = value.trim()
        if (trimmed.isEmpty()) return trimmed
        return try {
            val uri = if ("://" in trimmed) URI(trimmed) else URI("https://$trimmed")
            uri.host ?: trimmed
        } catch (_: Exception) {
            trimmed
        }
    }

    /** Hosts in a preview summary that must not be used as a default LanGameOS source. */
    fun disallowedPreviewHosts(hosts: Iterable<String>): List<String> =
        hosts.map { it.trim() }.filter { it.isNotEmpty() && !DefaultCatalogPolicy.allowsHost(hostOf(it)) }
}
