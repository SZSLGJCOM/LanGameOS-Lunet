package com.langame.lunet

import com.sun.net.httpserver.HttpExchange
import com.sun.net.httpserver.HttpServer
import java.io.File
import java.net.HttpURLConnection
import java.net.InetSocketAddress
import java.net.Proxy
import java.net.URL
import java.nio.file.Files
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicInteger
import javax.crypto.AEADBadTagException
import javax.crypto.KeyGenerator
import javax.net.ssl.SSLHandshakeException
import org.junit.After
import org.junit.Assert.*
import org.junit.Test

/** The connector routes synthetic HTTPS requests to this process only. No provider credentials,
 * real NAS, external DNS, device or permissive TLS trust manager are involved. */
class SaveWebDavTest {
    private val tmp = Files.createTempDirectory("lunet-dav-test-").toFile().canonicalFile
    private val title = TransferTitle("local", "a".repeat(64))
    private val folder = "drive_c/users/player/Saved Games/Example"
    private val login = SaveDavLogin("https://vault.example:8443/private/saves", "player", "sample:pass")
    private val server = HttpServer.create(InetSocketAddress("127.0.0.1", 0), 0).apply {
        createContext("/private/saves/") { request -> request.use { serve(it) } }
        start()
    }
    private data class Entry(val tag: String, val bytes: ByteArray)
    private val resources = ConcurrentHashMap<String, Entry>()
    private val serial = AtomicInteger()
    private val calls = AtomicInteger()
    @Volatile private var ignoreConditions = false
    @Volatile private var corruptArchive = false
    @Volatile private var redirect = false
    @Volatile private var changeBeforePut = false
    private val index get() = resources.keys.single { it.endsWith("index.txt") }

    private fun serve(exchange: HttpExchange) {
        calls.incrementAndGet()
        fun reply(code: Int) { exchange.sendResponseHeaders(code, -1) }
        val headers = exchange.requestHeaders
        val key = exchange.requestURI.path.substringAfterLast('/')
        val body = exchange.requestBody.use { it.readBytes() }
        if (headers.getFirst("Authorization") != "Basic cGxheWVyOnNhbXBsZTpwYXNz") return reply(401)
        if (redirect) {
            exchange.responseHeaders.set("Location", "/private/saves/redir")
            return reply(302)
        }
        if (changeBeforePut && key.endsWith("index.txt") && exchange.requestMethod == "PUT") {
            resources[key] = resources.getValue(key).copy(tag = "\"concurrent\"")
        }
        val stored = resources[key]
        if (!ignoreConditions) {
            if (headers.getFirst("If-None-Match") == "*" && stored != null) return reply(412)
            val match = headers.getFirst("If-Match")
            if (match != null && match != stored?.tag) return reply(412)
        }
        when (exchange.requestMethod) {
            "PUT" -> {
                if (headers.getFirst("Content-Length") != body.size.toString()) return reply(411)
                resources[key] = Entry("\"${serial.incrementAndGet()}\"", body)
                reply(if (stored == null) 201 else 204)
            }
            "GET" -> {
                if (stored == null) return reply(404)
                val bytes = if (corruptArchive && key.endsWith(".zip")) byteArrayOf(0) else stored.bytes
                exchange.responseHeaders.set("ETag", stored.tag)
                exchange.sendResponseHeaders(200, bytes.size.toLong())
                exchange.responseBody.use { it.write(bytes) }
            }
            "DELETE" -> {
                if (!key.startsWith("lunet-check-") || headers.getFirst("If-Match") == null) return reply(403)
                resources.remove(key)
                reply(204)
            }
            else -> reply(405)
        }
    }

    @After fun tearDown() {
        server.stop(0)
        tmp.deleteRecursively()
    }

    private fun dav(active: () -> Boolean = { true }) = SaveWebDav(login, title, folder, tmp, active) { url ->
        assertTrue(url.toExternalForm().startsWith(login.directory))
        val local = URL("http", "127.0.0.1", server.address.port, url.path)
        local.openConnection(Proxy.NO_PROXY) as HttpURLConnection
    }

    private inner class Player(id: String) {
        private val prefix = File(tmp, id).apply { mkdir() }
        val save = File(File(prefix, folder).apply { mkdirs() }, "game.sav")
        val backups = File(tmp, "backups-$id")
        var base: SaveMirror.Base? = null
        fun sync(uploadOnly: Boolean = false): SaveMirror.Outcome =
            SaveMirror(title, folder, prefix, backups, tmp, dav()).sync(base, uploadOnly = uploadOnly).also {
                if (it is SaveMirror.Outcome.Done) base = it.base
            }
    }

    @Test fun validatesDirectoryAndSyncsRealArchivesBetweenTwoDevices() {
        dav().checkWritable()
        assertTrue(resources.isEmpty())
        val one = Player("one")
        val two = Player("two")
        one.save.writeText("first save")
        assertTrue(one.sync(true) is SaveMirror.Outcome.Done)
        assertTrue(two.sync() is SaveMirror.Outcome.Done)
        assertEquals("first save", two.save.readText())
        two.save.writeText("checkpoint")
        assertTrue(two.sync(true) is SaveMirror.Outcome.Done)
        assertTrue(one.sync(true) is SaveMirror.Outcome.Conflict)
        assertEquals("first save", one.save.readText())
        assertTrue(one.sync() is SaveMirror.Outcome.Done)
        assertEquals("checkpoint", one.save.readText())
        assertEquals("first save", File(one.backups.listFiles()!!.single(), "prefix/$folder/game.sav").readText())
        assertEquals(one.base, two.base)
        assertEquals(2, dav().names().size)
        assertEquals(2, resources.keys.count { it.endsWith(".zip") })
        assertFalse(tmp.listFiles()!!.any { it.name.startsWith("save-upload-") })
    }

    @Test fun damagedUploadsAndLastMomentConcurrentPublishCannotReplaceCommittedHistory() {
        val player = Player("one")
        player.save.writeText("saved")
        player.sync()
        val initial = resources.getValue(index).bytes
        player.save.writeText("attempt")
        corruptArchive = true
        assertThrows(IllegalArgumentException::class.java) { player.sync() }
        assertArrayEquals(initial, resources.getValue(index).bytes)
        corruptArchive = false
        changeBeforePut = true
        assertThrows(IllegalStateException::class.java) { player.sync() }
        assertArrayEquals(initial, resources.getValue(index).bytes)
        assertEquals(1, dav().names().size)
        val other = Player("two")
        other.sync()
        assertEquals("saved", other.save.readText())
    }

    @Test fun refusesUnsafeServersRedirectsAndAbandonedWork() {
        assertThrows(IllegalStateException::class.java) { dav { false }.checkWritable() }
        assertEquals(0, calls.get())
        redirect = true
        assertThrows(IllegalStateException::class.java) { dav().names() }
        assertEquals(1, calls.get())
        redirect = false
        ignoreConditions = true
        assertThrows(IllegalStateException::class.java) { dav().checkWritable() }
        assertFalse(resources.keys.any { it.endsWith("index.txt") || it.endsWith(".zip") })
    }

    @Test fun serverCannotSupplyUrlsUnsafeTagsOrUnboundedIndexes() {
        val player = Player("one")
        player.save.writeText("safe")
        player.sync()
        val key = index
        val before = resources.getValue(key)
        resources[key] = before.copy(tag = "W/${before.tag}")
        assertThrows(IllegalStateException::class.java) { dav().names() }
        val text = before.bytes.decodeToString().substringBeforeLast(' ') + " https://other.example/payload\n"
        resources[key] = before.copy(bytes = text.toByteArray())
        val requests = calls.get()
        assertThrows(IllegalArgumentException::class.java) { player.sync() }
        assertEquals(requests + 1, calls.get())
        resources[key] = before.copy(bytes = ByteArray(65537))
        assertThrows(IllegalArgumentException::class.java) { dav().names() }
    }

    @Test fun requiresHttpsAndKeepsCredentialsOutOfErrors() {
        for (address in listOf("http://nas.example/", "https://player:pass@nas.example/", "https://nas.example:70000/",
            "https://nas.example/%2E%2e/remote", "https://nas.example/path?key=value", "https://nas.example/a%2fb",
            "https://nas.example/a#token", "https://nas.example/invalid path")) {
            val problem = assertThrows(IllegalArgumentException::class.java) { SaveDavLogin(address, "x", "y") }
            assertFalse(problem.message.orEmpty().contains("nas.example"))
        }
        assertThrows(IllegalArgumentException::class.java) { SaveDavLogin(login.directory, "user:name", "x") }
        val problem = assertThrows(IllegalStateException::class.java) {
            SaveWebDav.transfer {
                SaveWebDav(login, title, folder, tmp, { true }) { throw SSLHandshakeException(login.directory) }.names()
            }
        }
        assertFalse(problem.message.orEmpty().contains("vault.example"))
    }

    @Test fun encryptedBindingIsRandomizedAndBoundToTheOriginalFolder() {
        val key = KeyGenerator.getInstance("AES").apply { init(256) }.generateKey()
        val encrypted = SaveDavVault.encrypt(login, folder, key)
        assertNotEquals(encrypted, SaveDavVault.encrypt(login, folder, key))
        assertFalse(encrypted.contains(login.password))
        val restored = SaveDavVault.decrypt(encrypted, folder, key)
        assertEquals(login.directory, restored.directory)
        assertEquals(login.authorization(), restored.authorization())
        assertThrows(AEADBadTagException::class.java) { SaveDavVault.decrypt(encrypted, "$folder/other", key) }
    }
}
