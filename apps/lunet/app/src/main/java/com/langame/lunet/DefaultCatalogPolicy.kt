package com.langame.lunet

import java.net.URI

/** Accept only configured HTTPS catalog hosts. The bundled catalog works offline. */
internal object DefaultCatalogPolicy {
    val disallowedHostMarkers: List<String> = listOf(
        "xiaoji.com",
        "masnet.cn",
        "vgabc.com",
        "gamehub-cdn",
    )

    enum class Kind { Bundled, TrustedProduct, ConfiguredRemote, LocalJsonFallback }

    data class Source(
        val kind: Kind,
        val remoteUrl: String? = null,
    )

    /**
     * Explicit configuration for an independent remote catalog source loaded from a trusted local
     * descriptor (e.g. `lunet-product/remote-catalog.json`).
     */
    data class RemoteCatalogSource(
        val url: String,
        val trustedHosts: Set<String> = emptySet(),
        val requireSignature: Boolean = true,
    )

    enum class RemoteUrlRejectReason {
        EmptyUrl,
        InvalidUri,
        NotHttps,
        UserInfoForbidden,
        EmptyHost,
        LoopbackOrLocalHost,
        DisallowedHost,
        UntrustedHost,
    }

    data class RemoteUrlValidation(
        val allowed: Boolean,
        val normalizedUrl: String? = null,
        val host: String? = null,
        val rejectReason: RemoteUrlRejectReason? = null,
    )

    fun choose(
        bundledAvailable: Boolean,
        trustedProductAvailable: Boolean,
        configuredRemote: RemoteCatalogSource? = null,
    ): Source {
        if (bundledAvailable) return Source(Kind.Bundled)
        if (trustedProductAvailable) return Source(Kind.TrustedProduct)
        if (configuredRemote?.requireSignature == true) {
            val url = validateConfiguredRemoteUrl(configuredRemote.url, configuredRemote.trustedHosts)
            if (url.allowed) return Source(Kind.ConfiguredRemote, remoteUrl = url.normalizedUrl)
        }
        return Source(Kind.LocalJsonFallback)
    }

    fun allowsHost(host: String): Boolean {
        val h = host.lowercase()
        return disallowedHostMarkers.none { it in h }
    }

    /**
     * Validates an explicitly configured independent remote catalog URL against [trustedHosts]:
     * - requires `https://` with no whitespace and no embedded user credentials;
     * - rejects empty hosts, loopback / local-only aliases, and [disallowedHostMarkers];
     * - requires the host to match an exact domain or `.domain` subdomain entry in [trustedHosts].
     */
    fun validateConfiguredRemoteUrl(
        url: String?,
        trustedHosts: Set<String>,
    ): RemoteUrlValidation {
        val raw = url?.trim().orEmpty()
        if (raw.isEmpty()) {
            return reject(RemoteUrlRejectReason.EmptyUrl)
        }
        if (raw.any { it.isWhitespace() }) {
            return reject(RemoteUrlRejectReason.InvalidUri)
        }
        val uri = try {
            URI(raw)
        } catch (_: Exception) {
            return reject(RemoteUrlRejectReason.InvalidUri)
        }
        if (!uri.scheme.equals("https", ignoreCase = true)) {
            return reject(RemoteUrlRejectReason.NotHttps)
        }
        if (uri.rawUserInfo != null) {
            return reject(RemoteUrlRejectReason.UserInfoForbidden)
        }
        if (uri.rawFragment != null || uri.port == 0 || uri.port > 65535 || uri.rawAuthority?.endsWith(':') == true) {
            return reject(RemoteUrlRejectReason.InvalidUri)
        }
        val host = uri.host?.trim()?.trimEnd('.')?.lowercase().orEmpty()
        if (host.isEmpty()) {
            return reject(RemoteUrlRejectReason.EmptyHost)
        }
        if (isLoopbackOrLocalHost(host)) {
            return reject(RemoteUrlRejectReason.LoopbackOrLocalHost)
        }
        if (!allowsHost(host)) {
            return reject(RemoteUrlRejectReason.DisallowedHost)
        }
        if (!hostMatchesTrusted(host, trustedHosts)) {
            return reject(RemoteUrlRejectReason.UntrustedHost)
        }
        return RemoteUrlValidation(
            allowed = true,
            normalizedUrl = uri.toString(),
            host = host,
        )
    }

    private fun reject(reason: RemoteUrlRejectReason): RemoteUrlValidation =
        RemoteUrlValidation(allowed = false, rejectReason = reason)

    private fun isLoopbackOrLocalHost(host: String): Boolean {
        val h = host.removePrefix("[").removeSuffix("]").lowercase()
        if (h == "localhost" || h.endsWith(".localhost") || h.endsWith(".local")) return true
        if (h == "0.0.0.0" || h == "10.0.2.2" || h.startsWith("127.")) return true
        if (':' in h && (h == "::" || h == "::1" || h == "0:0:0:0:0:0:0:1" || h.startsWith("::ffff:127."))) return true
        return false
    }

    private fun isValidDomainName(domain: String): Boolean {
        if (domain.length !in 1..253 || '.' !in domain || ".." in domain) return false
        val labels = domain.split('.')
        // Reject numeric IP spellings and short numeric aliases as trust rules.
        if (labels.last().none { it in 'a'..'z' }) return false
        return labels.all { label ->
            label.length in 1..63 &&
                !label.startsWith('-') &&
                !label.endsWith('-') &&
                label.all { c -> c in 'a'..'z' || c in '0'..'9' || c == '-' }
        }
    }

    fun hostMatchesTrusted(name: String, trustedHosts: Set<String>): Boolean {
        val host = name.lowercase().trimEnd('.')
        if (!isValidDomainName(host) || isLoopbackOrLocalHost(host) || !allowsHost(host)) return false
        for (entry in trustedHosts) {
            val rule = entry.trim().trimEnd('.').lowercase()
            if (rule.isEmpty() || rule.any { it.isWhitespace() }) continue
            if (rule.startsWith('.')) {
                val suffix = rule.removePrefix(".")
                if (!isValidDomainName(suffix) || isLoopbackOrLocalHost(suffix) || !allowsHost(suffix)) {
                    continue
                }
                if (host.endsWith(rule) && host.length > rule.length) return true
            } else {
                if (!isValidDomainName(rule) || isLoopbackOrLocalHost(rule) || !allowsHost(rule)) {
                    continue
                }
                if (host == rule) return true
            }
        }
        return false
    }
}
