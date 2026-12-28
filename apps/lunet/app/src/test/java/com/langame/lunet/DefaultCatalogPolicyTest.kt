package com.langame.lunet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File

class DefaultCatalogPolicyTest {
    @Test
    fun missingDefaultNeverSelectsAnUnconfiguredRemote() {
        val fallback = DefaultCatalogPolicy.choose(false, false)
        assertEquals(DefaultCatalogPolicy.Kind.LocalJsonFallback, fallback.kind)
        assertNull(fallback.remoteUrl)
        assertEquals(DefaultCatalogPolicy.Kind.Bundled, DefaultCatalogPolicy.choose(true, true).kind)
        assertEquals(DefaultCatalogPolicy.Kind.TrustedProduct, DefaultCatalogPolicy.choose(false, true).kind)
    }

    @Test
    fun gamehubAndUnverifiedHostsAreRejected() {
        for (host in listOf(
            "gamehub.xiaoji.com",
            "hub.xiaoji.com",
            "gamehub-cdn.masnet.cn",
            "clientgsw.vgabc.com",
        )) {
            assertFalse(host, DefaultCatalogPolicy.allowsHost(host))
        }
        assertTrue(DefaultCatalogPolicy.allowsHost("catalog.langame.example"))
    }

    @Test
    fun setupSourcesDoNotHardcodeDisallowedHostUrls() {
        val roots = listOf("main", "test").map { File("src/$it/java/com/langame/lunet") }
        val names = listOf(
            "ComponentSetupFlow.kt",
            "ComponentSetupText.kt",
            "ComponentSetupImportFragment.kt",
            "ComponentManager.kt",
            "ComponentsSheet.kt",
            "DefaultCatalogPolicy.kt",
        )
        val files = roots.flatMap { dir -> names.map { File(dir, it) }.filter { it.isFile } }
        assertTrue("setup sources must be readable from the app module", files.any())
        val hits = mutableListOf<String>()
        for (file in files) {
            val text = file.readText()
            for (marker in DefaultCatalogPolicy.disallowedHostMarkers) {
                val urlLike = Regex("""https?://[^\s"'`]*""" + Regex.escape(marker), RegexOption.IGNORE_CASE)
                if (urlLike.containsMatchIn(text)) hits.add("${file.name}: $marker")
            }
        }
        assertEquals(emptyList<String>(), hits)
    }

    @Test
    fun configuredRemoteAcceptsHttpsTrustedExactAndSubdomainHostsOnly() {
        val exact = DefaultCatalogPolicy.validateConfiguredRemoteUrl(
            "https://catalog.langame.example/drivers/catalog.json",
            setOf("catalog.langame.example"),
        )
        assertTrue(exact.allowed)
        assertEquals("catalog.langame.example", exact.host)
        assertEquals("https://catalog.langame.example/drivers/catalog.json", exact.normalizedUrl)

        val subdomain = DefaultCatalogPolicy.validateConfiguredRemoteUrl(
            "https://drivers.cdn.langame.example/v1/catalog.json",
            setOf(".langame.example"),
        )
        assertTrue(subdomain.allowed)
        assertEquals("drivers.cdn.langame.example", subdomain.host)

        // Subdomain rule must not match an unrelated lookalike domain or bare TLD.
        val lookalike = DefaultCatalogPolicy.validateConfiguredRemoteUrl(
            "https://evil-langame.example/catalog.json",
            setOf(".langame.example"),
        )
        assertFalse(lookalike.allowed)
        assertEquals(DefaultCatalogPolicy.RemoteUrlRejectReason.UntrustedHost, lookalike.rejectReason)

        val broadTld = DefaultCatalogPolicy.validateConfiguredRemoteUrl(
            "https://anything.com/catalog.json",
            setOf(".com"),
        )
        assertFalse(broadTld.allowed)
        assertEquals(DefaultCatalogPolicy.RemoteUrlRejectReason.UntrustedHost, broadTld.rejectReason)
    }

    @Test
    fun configuredRemoteRejectsHttpLoopbackGamehubAndUntrustedHosts() {
        val http = DefaultCatalogPolicy.validateConfiguredRemoteUrl(
            "http://catalog.langame.example/catalog.json",
            setOf("catalog.langame.example"),
        )
        assertFalse(http.allowed)
        assertEquals(DefaultCatalogPolicy.RemoteUrlRejectReason.NotHttps, http.rejectReason)

        val untrusted = DefaultCatalogPolicy.validateConfiguredRemoteUrl(
            "https://untrusted.example/catalog.json",
            setOf("catalog.langame.example"),
        )
        assertFalse(untrusted.allowed)
        assertEquals(DefaultCatalogPolicy.RemoteUrlRejectReason.UntrustedHost, untrusted.rejectReason)

        val emptyTrusted = DefaultCatalogPolicy.validateConfiguredRemoteUrl(
            "https://catalog.langame.example/catalog.json",
            emptySet(),
        )
        assertFalse(emptyTrusted.allowed)
        assertEquals(DefaultCatalogPolicy.RemoteUrlRejectReason.UntrustedHost, emptyTrusted.rejectReason)

        // Disallowed hosts are rejected even if explicitly listed in trustedHosts.
        val gamehub = DefaultCatalogPolicy.validateConfiguredRemoteUrl(
            "https://gamehub.xiaoji.com/catalog.json",
            setOf("gamehub.xiaoji.com", ".xiaoji.com"),
        )
        assertFalse(gamehub.allowed)
        assertEquals(DefaultCatalogPolicy.RemoteUrlRejectReason.DisallowedHost, gamehub.rejectReason)

        for (loopbackUrl in listOf(
            "https://localhost/catalog.json",
            "https://127.0.0.1/catalog.json",
            "https://10.0.2.2/catalog.json",
            "https://[::1]/catalog.json",
        )) {
            val res = DefaultCatalogPolicy.validateConfiguredRemoteUrl(
                loopbackUrl,
                setOf("localhost", "127.0.0.1", "10.0.2.2", "::1"),
            )
            assertFalse(loopbackUrl, res.allowed)
            assertEquals(loopbackUrl, DefaultCatalogPolicy.RemoteUrlRejectReason.LoopbackOrLocalHost, res.rejectReason)
        }

        val withCreds = DefaultCatalogPolicy.validateConfiguredRemoteUrl(
            "https://user:pass@catalog.langame.example/catalog.json",
            setOf("catalog.langame.example"),
        )
        assertFalse(withCreds.allowed)
        assertEquals(DefaultCatalogPolicy.RemoteUrlRejectReason.UserInfoForbidden, withCreds.rejectReason)
    }

    @Test
    fun chooseSelectsValidConfiguredRemoteAndRejectsInvalidOrUnsignedConfig() {
        val valid = DefaultCatalogPolicy.RemoteCatalogSource(
            url = "https://drivers.langame.example/setup.json",
            trustedHosts = setOf(".langame.example"),
            requireSignature = true,
        )
        assertEquals(
            DefaultCatalogPolicy.Kind.Bundled,
            DefaultCatalogPolicy.choose(true, false, valid).kind,
        )
        assertEquals(
            DefaultCatalogPolicy.Kind.TrustedProduct,
            DefaultCatalogPolicy.choose(false, true, valid).kind,
        )
        val chosen = DefaultCatalogPolicy.choose(false, false, valid)
        assertEquals(DefaultCatalogPolicy.Kind.ConfiguredRemote, chosen.kind)
        assertEquals("https://drivers.langame.example/setup.json", chosen.remoteUrl)

        val unsignedPolicy = valid.copy(requireSignature = false)
        assertEquals(
            DefaultCatalogPolicy.Kind.LocalJsonFallback,
            DefaultCatalogPolicy.choose(false, false, unsignedPolicy).kind,
        )
        val httpPolicy = valid.copy(url = "http://drivers.langame.example/setup.json")
        assertEquals(
            DefaultCatalogPolicy.Kind.LocalJsonFallback,
            DefaultCatalogPolicy.choose(false, false, httpPolicy).kind,
        )
    }
}
