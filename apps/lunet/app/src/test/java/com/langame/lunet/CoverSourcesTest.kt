package com.langame.lunet

import java.io.File
import java.net.URI
import org.junit.Assert.*
import org.junit.Test

class CoverSourcesTest {
    private val product = EpicProduct("studio", "a".repeat(32), "desktop")
    private val tall = "https://cdn1.epicgames.com/offer/Studio%20One.jpg"
    private val wide = "https://cdn2.epicgames.com/studio/hero.jpg"
    private val identity = """"namespace":"studio","id":"${product.catalogId}""""
    private val images = """[{"type":"OfferImageWide","url":"$wide"},{"type":"OfferImageTall","url":"$tall"}]"""
    private val offer = """{"namespace":"studio","offerType":"BASE_GAME","items":[{$identity}],"keyImages":$images}"""
    private fun catalog(item: String, offers: String) =
        """{"data":{"Catalog":{"catalogItem":$item,"searchStore":{"elements":[$offers]}}}}"""

    @Test fun ratingOnlyItemUsesTheMatchingSingleGameOffer() {
        val item = """{$identity,"keyImages":[{"type":"ESRB","url":"$wide"}],"releaseInfo":[]}"""
        val unrelated = offer.replace(product.catalogId, "b".repeat(32)).replace(tall, wide)
        assertEquals(tall, EpicArtwork.select(product, catalog(item, "$unrelated,$offer")))
        for (bad in listOf(unrelated, offer.replace("BASE_GAME", "DLC"), offer.replace("studio", "other"),
            offer.replace("[{$identity}]", "[{$identity},{$identity}]"))) {
            assertNull(EpicArtwork.select(product, catalog(item, bad)))
        }
    }

    @Test fun directArtRejectsDifferentProductOrAppAndDoesNotTrustArbitraryUrls() {
        val item = """{$identity,"releaseInfo":[{"appId":"desktop"}],"keyImages":$images}"""
        assertEquals(tall, EpicArtwork.select(product, catalog(item, "")))
        assertNull(EpicArtwork.select(product, catalog(item.replace("desktop", "other"), offer)))
        assertNull(EpicArtwork.select(product, catalog(item.replace(product.catalogId, "b".repeat(32)), offer)))
        assertEquals(wide, EpicArtwork.select(product, catalog(item.replace(tall, "https://example.org/cover"), "")))
        assertNull(EpicArtwork.select(product, "not JSON"))
    }

    @Test fun regionalDeliveryMustMatchTheExactOriginalPath() {
        val mirror = "https://cdn1-epicgames-1251447533.file.myqcloud.com/offer/Studio%20One.jpg"
        assertEquals(mirror, EpicArtwork.regionalImage(tall, mirror))
        assertEquals(mirror, EpicArtwork.regionalImage(tall, mirror.replace("com/", "com:443/")))
        assertNull(EpicArtwork.regionalImage(tall, mirror.replace("com/", "com:444/")))
        for (other in listOf(null, "$mirror?key=x", mirror.replace("https:", "http:"),
            mirror.replace("Studio", "Other"), mirror.replace("com/", "com.other/"))) {
            assertNull(EpicArtwork.regionalImage(tall, other))
        }
        assertNull(EpicArtwork.regionalImage(mirror, mirror))
        assertNull(EpicArtwork.regionalImage(wide, mirror))
    }

    @Test fun uninstalledRowsHaveSeparateCacheEntriesWithoutInstallPathsOrCovers() {
        fun row(id: String) = TitleRow(TitleSource.Epic, File("prefix"), id, "Same title",
            epic = EpicListing(null, EpicCatalogEntry(id, "Same title", "studio", "a".repeat(32), null), false))
        assertNotEquals(LocalCoverArt.memoryKey(row("one"), null), LocalCoverArt.memoryKey(row("two"), null))
        assertNotEquals(LocalCoverArt.memoryKey(row("one"), null), LocalCoverArt.memoryKey(row("one"), "box.png"))
    }

    @Test fun artworkNamesAreForDisplayOnly() {
        val catalog = ArcadePosterCatalog(File("src/main/res/raw/arcade_posters.json").readText())
        val game = ArcadeGame("game", "/games/ddtod.zip", "ddtod", "Capcom CPS-2", 4, 2)
        val row = catalog.describe(game)
        assertEquals("Dungeons & Dragons: Tower of Doom", HomeWall.arcadeCard(row, 0).title)
        assertEquals(game.title, row.title)
        assertEquals(game.wallKey, row.wallKey)
        assertTrue(ArcadePosterCatalog.sources(requireNotNull(row.poster)).map(::URI).all {
            it.path.contains("Dungeons _ Dragons_ Tower of Doom")
        })
        assertEquals("Garou - Mark of the Wolves", catalog.describe(
            game.copy(title = "garou", board = "SNK Neo Geo MVS")).displayTitle)
        assertEquals("My Game", catalog.describe(game.copy(title = "My Game")).displayTitle)
    }

    @Test fun arcadeUsesOnlyExactRegisteredBoardAndTitlePairs() {
        val posters = ArcadePosterCatalog(File("src/main/res/raw/arcade_posters.json").readText())
        val name = requireNotNull(posters.entry("SNK Neo Geo MVS", "kof97"))
        assertTrue(name.startsWith("NeoGeo/The King of Fighters '97"))
        assertTrue(requireNotNull(posters.entry("Capcom CPS-1", "Street Fighter II")).contains("World Warrior"))
        assertNull(posters.entry("LanGame Arcade M68K v1", "kof97"))
        assertNull(posters.entry("Capcom CPS-2", "kof97"))
        assertNull(posters.entry("SNK Neo Geo MVS", "kof97.zip"))
        assertTrue(ArcadePosterCatalog.sources("Other/kof97").none())
        assertTrue(ArcadePosterCatalog.sources("MAME/../../kof97").none())
        val urls = ArcadePosterCatalog.sources(name).map(::URI).toList()
        assertEquals(listOf("cdn.jsdelivr.net", "raw.githubusercontent.com", "api.github.com"), urls.map { it.host })
        val revision = urls[1].path.split('/')[3]
        assertTrue(revision.matches(Regex("[0-9a-f]{40}")))
        assertEquals("ref=$revision", urls.last().query)
        assertTrue(urls.last().path.startsWith("/repos/libretro-thumbnails/SNK_-_Neo_Geo/contents/"))
        assertTrue(urls.all { it.scheme == "https" && it.path.endsWith("/Named_Boxarts/${name.substringAfter('/')}.png") })
    }
}
