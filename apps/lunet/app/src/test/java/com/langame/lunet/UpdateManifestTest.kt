package com.langame.lunet

import org.junit.Assert.*
import org.junit.Test
import java.security.KeyFactory
import java.security.Signature
import java.security.spec.X509EncodedKeySpec

class UpdateManifestTest {
    @Test fun completedPackagesOutrankFastFeedsUntilTheNetworkChanges() {
        val global = "https://github.com/org/project/releases/download/tag/driver"
        val local = "https://gitcode.com/org/project/releases/download/tag/driver"
        val urls = listOf(global, local)
        val routes = DownloadRoutes()
        assertEquals(urls.reversed(), routes.order(urls, 1L, "CN"))
        assertEquals(urls, routes.order(urls, 1L, "US"))
        assertEquals(urls, routes.order(urls.reversed(), 1L, "US"))
        routes.remember(1L, global, downloaded = false)
        assertEquals(urls, routes.order(urls.reversed(), 1L, "CN"))
        routes.remember(1L, local, downloaded = true)
        routes.remember(1L, global, downloaded = false)
        assertEquals(urls.reversed(), routes.order(urls, 1L, "US"))
        assertEquals(listOf(global), routes.order(listOf(global), 1L, "CN"))
        assertEquals(urls, routes.order(urls, 2L, "US"))
        assertEquals(urls, routes.order(urls, null, "US"))
        routes.remember(2L, global, downloaded = false)
        assertEquals(urls, routes.order(urls, 2L, "CN"))
    }

    @Test fun feedAliasesShareDownloadRoutesButNeverGrantTrustOrCountAsAnotherMirror() {
        val global = "https://github.com/org/project/releases/download/v0.0.2"
        val local = "https://gitcode.com/org/project/releases/download/v0.0.2"
        val globalFeed = "https://raw.githubusercontent.com/org/project/master/updates/app.json"
        val localFeed = "https://api.gitcode.com/api/v5/repos/org/project/raw/updates/app.json"
        val hosts = setOf("github.com", "gitcode.com", "raw.githubusercontent.com", "api.gitcode.com")
        assertTrue(UpdateProtocol.validMirrors(listOf(global, local), hosts))
        assertFalse(UpdateProtocol.validMirrors(listOf(global, globalFeed), hosts))
        assertFalse(UpdateProtocol.validMirrors(listOf(localFeed, local), hosts))
        assertFalse(UpdateProtocol.validMirrors(listOf(global, localFeed), hosts - "api.gitcode.com"))
        val feeds = listOf(globalFeed, localFeed)
        val routes = DownloadRoutes()
        assertEquals(feeds.reversed(), routes.order(feeds, 1L, "CN"))
        routes.remember(1L, globalFeed, downloaded = false)
        assertEquals(feeds, routes.order(feeds, 1L, "CN"))
        assertEquals(listOf(global, local), routes.order(listOf(local, global), 1L, "CN"))
        routes.remember(1L, local, downloaded = true)
        assertEquals(feeds.reversed(), routes.order(feeds, 1L, "US"))
    }

    @Test fun changingOnlyAReleaseTagPreservesBothOrigins() {
        fun setup(tag: String, extra: String = ""): String {
            val config = """{"sources":{"lunet":"https://a.example.org/repo/$tag"},"mirrors":{"lunet":["https://b.example.org/repo/$tag"]}$extra}"""
            return "{\"sources\":\"" + config.replace("\"", "\\\"") + "\"}"
        }
        val next = setup("v0.0.2")
        assertTrue(sameReleaseSources(setup("v0.0.1"), next))
        assertFalse(sameReleaseSources(setup("v0.0.1").replace("b.example", "c.example"), next))
        assertFalse(sameReleaseSources(setup("v0.0.1").replace("/repo/", "/fork/"), next))
        assertFalse(sameReleaseSources(setup("v0.0.1", ""","proxy":"http://localhost:8080""""), next))
        assertFalse(sameReleaseSources(setup("custom"), next))
        assertFalse(sameReleaseSources("{}", next))
    }

    // Wire fixture from update_release.py. The signing key was generated only for this fixture.
    private val config = UpdateProtocol.config(
        """{"feeds":{"stable":["https://a.example.org/android-arm64-v8a-stable.json","https://b.example.org/android-arm64-v8a-stable.json"]},"publicKey":"5677e4dea33af99167d1ede0c3cf3a378657119c087cfaeb2bacfd50f368e0dd","schema":1,"trustedHosts":["a.example.org","b.example.org"]}""",
    )
    private val manifest = """{"channel":"stable","components":{"sha256":"9976c4c3d35293f44ecb9693a84ef673e30f5bdc9224f036d9f3bfcdc511877a","size":698,"urls":["https://a.example.org/v1/setup.json","https://b.example.org/v1/setup.json"]},"notes":"test","revision":1,"schema":1,"target":"android-arm64-v8a"}"""
    private val signature = "0af8bd3c80aea33cab13cca7525eaadc0508766bd67b8f8101660092e1acf48a905645ce856325835218376db6960fdfbb27dfd94a93bdc7e7cdae984e381a08"

    private fun envelope(text: String) =
        """{"signature":"$signature","manifest":"""" + text.replace("\"", "\\\"") + "\"}"

    private fun parse(value: String = manifest, abi: String = "arm64-v8a") =
        UpdateProtocol.release(envelope(value), config, "stable", abi) { key, text, sig ->
            val pub = KeyFactory.getInstance("Ed25519").generatePublic(
                X509EncodedKeySpec(("302a300506032b6570032100" + key).hexToByteArray()),
            )
            Signature.getInstance("Ed25519").apply {
                initVerify(pub)
                update("lunet-update-v1\u0000$text".toByteArray())
            }.verify(sig.hexToByteArray())
        }

    @Test fun returnsToStableIfANewBuildStopsOfferingBeta() {
        assertEquals("stable", config.channel(null))
        assertEquals("stable", config.channel("beta"))
        val beta = config.copy(feeds = config.feeds + ("beta" to config.feeds.getValue("stable").map {
            it.replace("stable.json", "beta.json")
        }))
        assertEquals("beta", beta.channel("beta"))
    }

    @Test fun acceptsPythonReleaseAndChecksExactSignedBytesAndTarget() {
        assertEquals("setup.json", parse().components!!.name)
        assertNull(parse().app)
        assertThrows(IllegalArgumentException::class.java) { parse(manifest.replace("test", "edit")) }
        assertThrows(IllegalArgumentException::class.java) { parse(abi = "x86_64") }
        assertThrows(IllegalArgumentException::class.java) {
            UpdateProtocol.release(envelope(manifest), config, "beta", "arm64-v8a") { _, _, _ -> true }
        }
    }

    @Test fun appChecksNumericVersionAndLimitsEvenAfterSignatureVerification() {
        val app = manifest.replace("\"components\":{", "\"app\":{\"version\":\"2\",\"versionCode\":100,")
            .replace("setup.json", "app.apk")
        fun read(s: String) = UpdateProtocol.release(envelope(s), config, "stable", "arm64-v8a") { _, _, _ -> true }
        assertEquals(100L, read(app).newerThan(99)!!.code)
        assertNull(read(app).newerThan(100))
        assertNull(read(app).newerThan(101))
        assertThrows(IllegalStateException::class.java) {
            UpdateProtocol.select(listOf(read(app)), 0, null, 101, "older")
        }
        assertThrows(IllegalStateException::class.java) {
            UpdateProtocol.select(listOf(read(app)), 0, null, 100, "conflicting")
        }
        for (invalid in listOf(app.replace("100", "100.5"), app.replace("b.example", "other.example"),
            app.replace("698", "2147483648"), app.replace("698", "0"), app.replace("https:", "http:"),
            app.replace("\"size\":", "\"size\":123,\"size\":"))) {
            assertThrows(RuntimeException::class.java) { read(invalid) }
        }
    }

    @Test fun arbitratesLaggingConflictingAndReplayedRevisions() {
        val older = parse()
        val newer = older.copy(revision = 2, fingerprint = "updated")
        assertEquals(newer, UpdateProtocol.select(listOf(older, newer), 0, null))
        assertEquals(newer, UpdateProtocol.select(listOf(newer), 2, "updated"))
        assertThrows(IllegalStateException::class.java) { UpdateProtocol.select(listOf(older), 2, "updated") }
        assertThrows(IllegalStateException::class.java) { UpdateProtocol.select(listOf(newer), 2, "conflict") }
        assertThrows(IllegalStateException::class.java) {
            UpdateProtocol.select(listOf(newer, newer.copy(fingerprint = "other")), 0, null)
        }
    }

    @Test fun rejectsUnknownOriginsCredentialsAndWrongPorts() {
        assertTrue(config.allows("https://a.example.org/file?ticket=temporary"))
        for (url in listOf("https://bad.a.example.org/", "https://a.example.org:9999/", "http://a.example.org/",
            "https://name@a.example.org/", "https://a.example.org/#part", "https://a.example.org.evil.test/")) {
            assertFalse(config.allows(url))
        }
    }
}
