package com.langame.lunet

import java.io.ByteArrayInputStream
import java.net.HttpURLConnection
import java.net.URL
import javax.net.ssl.SSLHandshakeException
import org.junit.Assert.*
import org.junit.Test

class CommunityLibraryTest {
    private val game = TransferTitle("steam", "570")
    private val ratings = listOf("可玩", "能启动但无法正常游玩", "启动失败")
    private val base = "https://curator.example/collections/"
    private val first = """{"format":"lunet-compat-1","game":"570","source":"steam","soc":"MT6983","version":"test","sdk":33,"result":"可玩","settings":{"fpsLimit":40,"panvkNoafbc":true}}"""
    private fun collection(entries: String) = """{"format":"lunet-compat-library-1","records":[$entries]}"""

    private class Reply(
        url: URL,
        val status: Int = 200,
        val bytes: ByteArray = byteArrayOf(1),
        val size: Long = bytes.size.toLong(),
        val kind: String = "application/json; charset=utf-8",
        val encoding: String? = null,
    ) : HttpURLConnection(url) {
        var closed = false
        override fun getResponseCode() = status
        override fun getContentType() = kind
        override fun getContentEncoding() = encoding
        override fun getContentLengthLong() = size
        override fun getInputStream() = ByteArrayInputStream(bytes)
        override fun connect() {}
        override fun disconnect() { closed = true }
        override fun usingProxy() = false
    }

    @Test fun queryIsBoundToExplicitBaseAndMatchingTitle() {
        val replies = mutableListOf<Reply>()
        val raw = collection(first + "," + first.replace("可玩", "启动失败"))
        val text = CommunityLibrary.fetch(base, game, { false }, open = {
            Reply(it, bytes = raw.toByteArray()).also(replies::add)
        })
        val request = replies.single()
        assertEquals(base + "v1/steam/570.json", request.url.toExternalForm())
        assertFalse(request.instanceFollowRedirects)
        assertFalse(request.useCaches)
        assertTrue(request.connectTimeout > 0 && request.readTimeout > 0)
        assertTrue(request.closed)
        assertEquals("GET", request.requestMethod)
        val records = CommunityLibrary.records(text, game, ratings, online = true)
        assertEquals(listOf("可玩", "启动失败"), records.map { it["result"] })
        assertEquals(33, records[0]["sdk"])
        assertEquals(40, (records[0]["settings"] as Map<*, *>)["fpsLimit"])
        val hash = "a".repeat(64)
        assertEquals("https://list.example:8443/v1/gog/" + hash + ".json",
            CommunityLibrary.target("https://list.example:8443", TransferTitle("gog", hash)).toExternalForm())
    }

    @Test fun malformedBaseOrSourceNeverMakesARequest() {
        for (site in listOf("http://a.example", "https://foo@a.example", "https://a.example/?secret",
            "https://a.example#x", "https://a.example/..", "https://a.example/%2e%2e", "https://a.example//b",
            "https://a.example:0", "https://127.0.0.1", "https://localhost", "https://192.168.1.1",
            "https://x.local", "https://t.example\\other.example")) {
            assertThrows(IllegalArgumentException::class.java) {
                CommunityLibrary.fetch(site, game, { false }, open = { error("untrusted network call") })
            }
        }
        for (title in listOf(game.copy(source = "../steam"), game.copy(id = "001"), game.copy(id = "4294967296"),
            game.copy(id = "0"), game.copy(id = "570/a"), game.copy(source = "local"))) {
            assertThrows(IllegalArgumentException::class.java) { CommunityLibrary.target(base, title) }
        }
    }

    @Test fun neverFollowsRedirectsOrReadsPartialOversizedOrMalformedResponses() {
        val url = URL(base)
        for (reply in listOf(Reply(url, 302), Reply(url, 404), Reply(url, 206), Reply(url, 403),
            Reply(url, kind = "text/html"), Reply(url, encoding = "gzip"), Reply(url, size = 200),
            Reply(url, size = 131073), Reply(url, size = -1, bytes = ByteArray(131073)),
            Reply(url, bytes = ByteArray(0)), Reply(url, bytes = byteArrayOf(0xc3.toByte())))) {
            var opened = 0
            assertThrows(RuntimeException::class.java) {
                CommunityLibrary.fetch(base, game, { false }, open = { opened++; reply })
            }
            assertTrue(reply.closed)
            assertEquals(1, opened)
        }
        val error = assertThrows(IllegalStateException::class.java) {
            CommunityLibrary.fetch(base, game, { false }, open = { throw SSLHandshakeException("private-text") })
        }
        assertFalse(error.message.orEmpty().contains("private-text"))
    }

    @Test fun cancellationAndTimeBudgetCloseConnections() {
        assertThrows(IllegalStateException::class.java) {
            CommunityLibrary.fetch(base, game, { true }, open = { throw AssertionError("cancelled") })
        }
        var elapsed = 0L
        val reply = Reply(URL(base))
        assertThrows(IllegalStateException::class.java) {
            CommunityLibrary.fetch(base, game, { false }, open = { reply }, now = { elapsed.also { elapsed += 8_000_000_000 } })
        }
        assertTrue(reply.closed)
    }

    @Test fun rejectEntireCollectionIfAnyReportIsInvalid() {
        assertEquals(1, CommunityLibrary.records(first, game, ratings, online = false).size)
        val hostile = listOf(first, collection(""), collection(List(33) { first }.joinToString(",")),
            collection(first) + "{}", collection(first).dropLast(1) + ""","extra":0}""") +
            listOf(first.replace("570", "571"), first.replace("steam", "epic"), first.replace("可玩", "unknown"),
                first.replace("MT6983", "a\\u202eb"), first.replace("33", "33.0"),
                first.replace("40", "4294967336"), first.replace("40", "true"),
                first.replace("fpsLimit", "components"), first.replace("fpsLimit", "env"),
                first.replace("true", "null")).map { collection(first + "," + it) }
        for (raw in hostile) {
            assertThrows(RuntimeException::class.java) { CommunityLibrary.records(raw, game, ratings, online = true) }
        }
    }

    @Test fun strictCommunityDocumentsRejectAmbiguousKeysAndNonJsonNumbers() {
        for (bad in listOf(first.replace("\"game\":", "\"game\":null,\"g\\u0061me\":"),
            first.replace("\"fpsLimit\":", "\"fpsLimit\":30,\"fpsLimit\":"),
            first.replace("33", "+33"), first.replace("40", "040"), first.replace("MT6983", "\\u+123"))) {
            assertThrows(IllegalStateException::class.java) {
                CommunityLibrary.records(collection(bad), game, ratings, online = true)
            }
        }
        assertEquals(-25.0, MiniJson.parse("-2.5e+1", strict = true))
        for (bad in listOf(".5", "5.", "-01", "1e", "1e309")) assertNull(MiniJson.parse(bad, strict = true))
        assertEquals(mapOf("a" to 2L), MiniJson.parse("""{"a":1,"a":+2}"""))
    }
}
