package com.langame.lunet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.ByteArrayInputStream
import java.net.HttpURLConnection
import java.net.URL
import java.net.UnknownHostException
import java.nio.charset.MalformedInputException
import javax.net.ssl.SSLHandshakeException

class DefaultCatalogDownloadTest {
    private val source = DefaultCatalogPolicy.RemoteCatalogSource(
        "https://catalog.lunet.example/setup.json", setOf("catalog.lunet.example", "cdn.lunet.example"),
    )

    private class Reply(
        url: URL,
        val code: Int = 200,
        val body: ByteArray = "{}".toByteArray(),
        val location: String? = null,
        val declaredSize: Long = -1,
    ) : HttpURLConnection(url) {
        var closed = false
        override fun disconnect() { closed = true }
        override fun connect() = Unit
        override fun usingProxy() = false
        override fun getResponseCode() = code
        override fun getHeaderField(name: String?): String? = if (name == "Location") location else null
        override fun getInputStream() = ByteArrayInputStream(body)
        override fun getContentLengthLong() = declaredSize
    }

    @Test fun validatesRedirectAtEveryHopAndPreservesExactSetupDocument() {
        val visited = mutableListOf<Reply>()
        val content = "  {\"schema\":1}\n"
        val raw = DefaultCatalogDownload.fetch(source, { false }, open = { target ->
            (when (visited.size) {
                0 -> Reply(target, 302, location = "https://cdn.lunet.example/latest")
                1 -> Reply(target, 307, location = "/v2/setup.json")
                else -> Reply(target, body = content.toByteArray())
            }).also { visited.add(it) }
        })
        assertEquals(content, raw)
        assertEquals("https://cdn.lunet.example/v2/setup.json", visited.last().url.toString())
        assertTrue(visited.all { it.closed && !it.instanceFollowRedirects && !it.useCaches })
        assertTrue(visited.all { it.connectTimeout > 0 && it.readTimeout > 0 })
    }

    @Test fun neverRequestsUntrustedRedirectOrRetriesCertificateErrors() {
        for (redirect in listOf("http://cdn.lunet.example/b", "https://dev@cdn.lunet.example/b",
            "//other.example/b", "https://127.0.0.1/b")) {
            val visited = mutableListOf<Reply>()
            assertThrows(IllegalStateException::class.java) {
                DefaultCatalogDownload.fetch(source, { false }, open = {
                    Reply(it, 302, location = redirect).also(visited::add)
                }, pause = { error("must not retry") })
            }
            assertTrue(visited.single().closed)
        }
        var attempts = 0
        val failure = assertThrows(IllegalStateException::class.java) {
            DefaultCatalogDownload.fetch(source, { false }, open = {
                attempts++
                throw SSLHandshakeException("private error text")
            }, pause = { error("must not retry") })
        }
        assertFalse(failure.message.orEmpty().contains("private"))
        assertEquals(1, attempts)
    }

    @Test fun boundedRetryOnlyForTransientFailuresAndCancellationStopsRetry() {
        val delays = mutableListOf<Long>()
        var attempts = 0
        val text = DefaultCatalogDownload.fetch(source, { false }, open = {
            Reply(it, if (attempts++ == 0) 503 else 200)
        }, pause = { delays.add(it) })
        assertEquals("{}", text)
        assertEquals(listOf(DownloadRetry.delayMs(1)), delays)
        attempts = 0
        assertThrows(IllegalStateException::class.java) {
            DefaultCatalogDownload.fetch(source, { false }, open = { attempts++; throw UnknownHostException() }, pause = {})
        }
        assertEquals(2, attempts)
        var cancelled = false
        assertThrows(DownloadCancelled::class.java) {
            DefaultCatalogDownload.fetch(source, { cancelled }, open = { Reply(it, 408) }, pause = { cancelled = true })
        }
    }

    @Test fun noPartialOrMalformedOrOversizedCatalog() {
        assertThrows(IllegalStateException::class.java) {
            DefaultCatalogDownload.fetch(source, { false }, open = { Reply(it, declaredSize = 10) }, pause = {})
        }
        assertThrows(IllegalStateException::class.java) {
            DefaultCatalogDownload.fetch(source, { false }, open = { Reply(it, 206) })
        }
        assertThrows(IllegalArgumentException::class.java) {
            DefaultCatalogDownload.fetch(source, { false }, open = {
                Reply(it, body = ByteArray(SetupConfigInput.MAX_BYTES + 1))
            })
        }
        assertThrows(IllegalStateException::class.java) {
            DefaultCatalogDownload.fetch(source, { false }, open = { Reply(it, body = byteArrayOf(0xc3.toByte())) })
        }.also { assertTrue(it.cause is MalformedInputException) }
    }

    @Test fun cannotInjectUnsignedSourcesMirrorsProxyOrKeys() {
        val valid = DefaultSetupSource.PreviewChecks(true, listOf("cdn.lunet.example"))
        for (checks in listOf(
            valid.copy(hosts = valid.hosts + "other.example"),
            valid.copy(proxyHost = "cdn.lunet.example"),
            valid.copy(hosts = emptyList()),
            valid.copy(signatureVerified = false),
        )) {
            val failure = assertThrows(IllegalStateException::class.java) {
                DefaultSetupSource.prepare(false, false, source, { error("no local file") }, { "{}" }) { Unit to checks }
            }
            assertEquals(if (checks.signatureVerified) ComponentSetupText.defaultSetupRejected
                else ComponentSetupText.defaultSetupUnsigned, failure.message)
        }
        val noPreview = assertThrows(IllegalStateException::class.java) {
            DefaultSetupSource.prepare(true, false, null, { "{}" }, { error("unexpected network request") }) {
                Unit to DefaultSetupSource.PreviewChecks()
            }
        }
        assertEquals(ComponentSetupText.defaultSetupUnsigned, noPreview.message)
        assertNull(DefaultSetupSource.parseRemoteCatalogConfig(
            """{"url":"${source.url}","trustedHosts":["catalog.lunet.example"],"trustedKeys":["injected"]}"""))
    }

    @Test fun allowReviewedLocalRedirectsOnlyToTheSameSchemeHostAndPort() {
        val reviewed = listOf("https://a.example/p", "https://b.example:444/p")
        assertTrue(ComponentDownload.reviewedOrigin(URL("https://b.example:444/cdn"), reviewed))
        assertTrue(ComponentDownload.reviewedOrigin(URL("https://a.example:443/cdn"), reviewed))
        assertFalse(ComponentDownload.reviewedOrigin(URL("https://b.example/cdn"), reviewed))
        assertFalse(ComponentDownload.reviewedOrigin(URL("http://a.example/cdn"), reviewed))
    }
}
