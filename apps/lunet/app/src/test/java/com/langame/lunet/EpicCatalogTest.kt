package com.langame.lunet

import java.io.File
import java.util.Base64
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

class EpicCatalogTest {
    @get:Rule val folder = TemporaryFolder()
    private val prefix get() = folder.root.canonicalFile
    private val classic = "drive_c/ProgramData/Epic/EpicGamesLauncher/Data/Catalog/catcache.bin"
    private val modern = "drive_c/users/lunet/AppData/Local/com.epicgames.eglv2/cache/prod/catalog-cache.json"
    private val tall = "https://cdn1.epicgames.com/ns/item/cover-tall.png"
    private val wide = "https://cdn2.unrealengine.com/assets/art.jpg"

    private fun cache(name: String, content: String) = File(prefix, name).apply {
        parentFile!!.mkdirs()
        writeText(content)
    }

    private fun details(app: String = "alpha", title: String = "星光", os: String = "Windows") = """
        {"id":"item01", "title":"$title", "namespace":"ns",
         "releaseInfo":[{"appId":"$app","platform":["$os"]}],
         "keyImages":[{"type":"DieselGameBox","url":"$wide"},{"type":"DieselGameBoxTall","url":"$tall"}]}
    """.trimIndent()

    private fun classicCache(vararg items: String) {
        val data = items.joinToString(",", prefix = "[", postfix = "]")
        cache(classic, Base64.getMimeEncoder().encodeToString(data.encodeToByteArray()))
    }

    private fun export(app: String, metadata: String = details(app)) = """
        {"app_name":"$app", "app_title":"Fallback", "metadata":$metadata,
         "asset_infos":{"Windows":{"app_name":"$app","catalog_item_id":"item01","namespace":"ns"}},
         "dlcs":[{"metadata":{"title":"DLC"}}], "base_urls":["DO_NOT_KEEP"]}
    """.trimIndent()

    private fun imported(vararg rows: String) =
        EpicCatalog.importLibrary(rows.joinToString(",", prefix = "[", postfix = "]").byteInputStream())

    private fun library(account: Char, rows: String): File {
        val dir = modern.substringBeforeLast('/') + "/account/" + account.toString().repeat(32)
        return cache("$dir/library-cache.json", """{"items":[$rows],"expiresAt":5,"schemaVersion":3}""")
    }

    private fun application(name: String, title: String) = """
        {"appId":{"namespaceId":"ns","itemId":"item01","appName":"$name"},
         "recordType":"APPLICATION","title":"$title","owned":true}
    """.trimIndent()

    @Test fun onlyLauncherOwnedApplicationsAreLinkedToMatchingCatalogMetadata() {
        val app = application("a", "My title")
        val missing = application("b", "Second").replace("item01", "differentItem")
        val suggested = application("c", "Suggested").replace("true", "false")
        val unowned = application("d", "Other").replace(""","owned":true""", "")
        val dlc = application("e", "Add-on").replace("APPLICATION", "DLC")
        val file = library('a', listOf(app, missing, suggested, unowned, dlc).joinToString())
        classicCache(details("a"), details("b"), details("c"))
        val catalog = EpicCatalog.scan(prefix)
        val games = EpicCatalog.library(prefix, catalog)
        assertEquals(listOf("a", "b"), games.map { it.appName })
        assertTrue(games.all { it.owned && it.clientLibrary })
        assertEquals("My title", games.first().title)
        assertEquals(tall, games.first().coverUrl)
        assertNull(games.last().coverUrl)
        assertThrows(IllegalArgumentException::class.java) { EpicCatalog.save(prefix, games) }
        file.writeText(file.readText().replace("Version\":3", "Version\":4"))
        assertThrows(IllegalArgumentException::class.java) { EpicCatalog.library(prefix, catalog) }
    }

    @Test fun accountChoiceNeverCombinesLibrariesOrFallsThroughToADifferentPlayer() {
        val first = library('a', application("one", "First"))
        library('b', application("two", "Second"))
        val accounts = EpicCatalog.accounts(prefix)
        assertEquals(2, accounts.size)
        assertTrue(accounts.none { it.label.contains("a".repeat(32)) || it.key.contains("b".repeat(32)) })
        assertTrue(EpicCatalog.library(prefix, emptyList()).isEmpty())
        val key = accounts.first { it.label.endsWith("aaaa") }.key
        assertEquals("one", EpicCatalog.library(prefix, emptyList(), key).single().appName)
        assertTrue(first.delete())
        assertTrue(EpicCatalog.library(prefix, emptyList(), key).isEmpty())
        assertEquals("two", EpicCatalog.library(prefix, emptyList()).single().appName)
    }

    @Test fun matchingAccountSuffixesRemainSelectableAndInvalidDirectoryNamesAreIgnored() {
        val file = library('a', application("one", "First"))
        val content = file.readText().replace("\"one\"", "\"two\"")
        val accountsDir = checkNotNull(file.parentFile?.parentFile)
        for (id in listOf("d".repeat(28) + "aaaa", "not-an-account")) {
            val other = File(accountsDir, id)
            assertTrue(other.mkdir())
            File(other, "library-cache.json").writeText(content)
        }
        val accounts = EpicCatalog.accounts(prefix)
        assertEquals(2, accounts.map { it.label }.distinct().size)
        assertEquals(setOf("one", "two"), accounts.map {
            EpicCatalog.library(prefix, emptyList(), it.key).single().appName
        }.toSet())
    }

    @Test fun legacyMetadataIsNotAnEntitlementAndOnlyWindowsBaseGamesAreListed() {
        val dlc = details("dlc").replaceFirst("{", """{"mainGameItem":{"id":"item01"},""")
        classicCache(details(), details("mobile", os = "Android"), dlc, details("../bad"))
        val entry = EpicCatalog.scan(prefix).single()
        assertEquals(EpicCatalogEntry("alpha", "星光", "ns", "item01", tall), entry)
        assertFalse(entry.owned)
        assertThrows(IllegalArgumentException::class.java) { EpicCatalog.save(prefix, listOf(entry)) }
    }

    @Test fun modernCacheHasPriorityAndPartialCacheDoesNotHideValidClassicData() {
        classicCache(details(), details("legacy", "经典"))
        val newTitle = """New, [test] \"A:B\""""
        val file = cache(modern, """{"version":1,"items":{"ns/item":{"item":${details(title = newTitle)}}},"after":null}""")
        val entries = EpicCatalog.scan(prefix).associateBy { it.appName }
        assertEquals(setOf("alpha", "legacy"), entries.keys)
        assertEquals("New, [test] \"A:B\"", entries["alpha"]!!.title)
        assertFalse(entries["alpha"]!!.owned)
        file.writeText(file.readText().dropLast(1))
        assertEquals("星光", EpicCatalog.scan(prefix).first { it.appName == "alpha" }.title)
    }

    @Test fun matchingClassicArtFillsAnEmptyModernRecordWithoutMixingEditions() {
        val modernItem = details(title = "当前版本").replace("keyImages", "unused")
        cache(modern, """{"items":{"ns/item01":{"item":$modernItem}}}""")
        val other = details().replace("item01", "other").replace(tall, wide)
        classicCache(other, details())
        library('a', application("alpha", "已购版本"))
        val catalog = EpicCatalog.scan(prefix)
        assertEquals(2, catalog.size)
        assertEquals("当前版本", catalog.single { it.catalogId == "item01" }.title)
        assertTrue(catalog.none { it.owned })
        assertEquals(wide, catalog.single { it.catalogId == "other" }.coverUrl)
        val game = EpicCatalog.library(prefix, catalog).single()
        assertEquals(tall, game.coverUrl)
        assertEquals("已购版本", game.title)
        assertTrue(game.owned && game.clientLibrary)
    }

    @Test fun duplicateExportMayFillArtOnlyForTheSameProduct() {
        val blank = export("alpha", details(title = "第一条").replace("keyImages", "unused"))
        val game = imported(blank, export("alpha")).single()
        assertEquals("第一条", game.title)
        assertEquals(tall, game.coverUrl)
        assertThrows(IllegalArgumentException::class.java) {
            imported(blank, export("alpha").replace("item01", "other"))
        }
    }

    @Test fun snapshotOnlyKeepsWindowsMetadataAndNoOriginalJson() {
        val dlc = export("dlc").replaceFirst("\"id\":\"item01\"", """"id":"item01","mainGameItem":{"id":"base"}""")
        val duplicate = export("a")
        val mobile = export("mobile").replace("Windows", "Android")
        val badMapping = export("conflict").replace("catalog_item_id\":\"item01", "catalog_item_id\":\"other")
        val entries = imported(duplicate, mobile, dlc, duplicate, badMapping, export("b"))
        assertEquals(listOf("a", "b"), entries.map { it.appName })
        assertTrue(entries.all { it.owned && it.coverUrl == tall })
        EpicCatalog.save(prefix, entries)
        assertEquals(entries, EpicCatalog.load(prefix))
        assertFalse(folder.root.listFiles()!!.single().readText().contains("DO_NOT_KEEP"))
        val replacement = imported(export("c"))
        EpicCatalog.save(prefix, replacement)
        assertEquals(replacement, EpicCatalog.load(prefix))
        val unrelated = cache("unrelated.txt", "keep")
        EpicCatalog.clear(prefix)
        assertTrue(EpicCatalog.load(prefix).isEmpty())
        assertEquals("keep", unrelated.readText())
    }

    @Test fun truncatedDuplicateKeyAndOversizeRecordsAreRejectedWithoutReplacingPriorList() {
        val prior = imported(export("existing"))
        EpicCatalog.save(prefix, prior)
        val record = export("x")
        val huge = "x".repeat(1024 * 1024)
        for (data in listOf("{}", "[]", "[$record", "[$record] null", "[$record,]",
            """[$record,{"extra":"$huge"}]""",
            """[{"app_name":"x","app_name":"x","metadata":${details("x")}}]""")) {
            assertThrows(IllegalArgumentException::class.java) { EpicCatalog.importLibrary(data.byteInputStream()) }
        }
        val badEntry = prior.single().copy(coverUrl = "https://example.com/x")
        assertThrows(IllegalArgumentException::class.java) { EpicCatalog.save(prefix, listOf(badEntry)) }
        assertEquals(prior, EpicCatalog.load(prefix))
        assertEquals(1, folder.root.listFiles()!!.size)
    }

    @Test fun utf16ExportUsesMatchingReleaseWithoutAssetInfosAndIgnoresUnsafeCover() {
        val metadata = details("safe").replace(tall, "https://evil.test/fake")
        val row = """[{"app_name":"safe","metadata":$metadata}]"""
        val bytes = row.toByteArray(Charsets.UTF_16)
        assertEquals(wide, EpicCatalog.importLibrary(bytes.inputStream()).single().coverUrl)
        assertThrows(IllegalArgumentException::class.java) {
            EpicCatalog.importLibrary(row.replace("Windows", "Mac").byteInputStream())
        }
    }

    @Test fun artworkIsRestrictedToTrustedHttpsHostsWithoutPrivateQueryOrFragments() {
        assertTrue(EpicCatalog.validCover(tall))
        assertTrue(EpicCatalog.validCover(wide))
        for (url in listOf("http://cdn1.epicgames.com/x", "https://cdn1.epicgames.com.evil.test/x",
            "https://cdn1.epicgames.com@evil.test/x", "https://evil.test@cdn1.epicgames.com/x",
            "https://cdn1.epicgames.com:443/x", "$tall?param=x", "$wide#x", "$wide/%2e%2e/x",
            "$tall%00.png", "file:///data/cover.png", "bad url")) {
            assertFalse(url, EpicCatalog.validCover(url))
        }
    }
}
