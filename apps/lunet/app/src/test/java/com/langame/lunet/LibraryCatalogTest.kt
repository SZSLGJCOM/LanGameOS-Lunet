package com.langame.lunet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class LibraryCatalogTest {
    private val newest = HomeWall.steamCard(SteamGame("1", "Hollow Knight", lastLaunchedMillis = 10, installed = true))
    private val other = HomeWall.steamCard(SteamGame("2", "Celeste", installed = true))
    private val local = WallCard("local:2", WallSource.Local, "奥日", 0, true, null)
    private val blocked = WallCard("epic:2", WallSource.Epic, "Hades", 0, false, "需要验证")
    private val titles = listOf(other, blocked, newest, local)

    @Test fun arcadeUsesItsOwnKeysAndReplacesDiscoveryEvenDuringPcScan() {
        val game = ArcadeGame("2", "coast.lgarc", "Neon Coast", "LGARC", 4, 2)
        val card = HomeWall.arcadeCard(game, startedAt = 0)
        assertTrue(card.launchable && card.arcade == game && card.store == null && card.artworkId == null)
        assertEquals(WallOrder(listOf(card), recentCount = 0, total = 1), HomeWall.home(listOf(card), loading = true))
        val played = HomeWall.arcadeCard(game, startedAt = 12)
        val combined = titles + played
        val order = HomeWall.home(combined, loading = false)
        assertEquals(listOf(played, newest), order.cards.take(order.recentCount))
        assertEquals(combined.size, order.total)
        val marked = LibraryCatalog(onlyFavorites = true).toggle(card)
        assertEquals(setOf("arcade:2"), marked.favorites)
        assertEquals(listOf(played), marked.items(combined, LibraryFilter.All))
        assertEquals(listOf(played), LibraryCatalog(query = "coast").items(combined, LibraryFilter.Arcade))
        assertTrue(LibraryCatalog(query = "coast").items(combined, LibraryFilter.Local).isEmpty())
    }

    @Test fun shouldersStayInLibraryAndWrapAtEitherEnd() {
        assertEquals(LibraryFilter.Steam, LibraryFilter.All.step(1))
        assertEquals(LibraryFilter.Local, LibraryFilter.All.step(-1))
        assertEquals(LibraryFilter.All, LibraryFilter.Local.step(1))
    }

    @Test fun searchHandlesWhitespaceCaseAndSourceIncludingBlockedGames() {
        assertEquals(listOf(newest), LibraryCatalog(query = "  KNIGHT  hoL ").items(titles, LibraryFilter.All))
        assertEquals(listOf(local), LibraryCatalog(query = "奥").items(titles, LibraryFilter.Local))
        assertTrue(LibraryCatalog(query = "奥").items(titles, LibraryFilter.Steam).isEmpty())
        assertEquals(listOf(blocked), LibraryCatalog().items(titles, LibraryFilter.Epic))
    }

    @Test fun favoritesUseSourceAndIdAndCannotAddDiscoveryOrMissingTitles() {
        val store = HomeWall.home(emptyList(), loading = false).cards.first()
        val catalog = LibraryCatalog(onlyFavorites = true).toggle(other).toggle(store)
        assertEquals(setOf("steam:2"), catalog.favorites)
        val renamed = other.copy(title = "蔚蓝")
        assertEquals(listOf(renamed), catalog.items(listOf(store, renamed, local, blocked), LibraryFilter.All))
        assertTrue(catalog.items(listOf(store, local), LibraryFilter.All).isEmpty())
        assertTrue(catalog.toggle(renamed).favorites.isEmpty())
    }

    @Test fun defaultDoesNotTruncateToTheHomeRailAndOtherOrdersRemainStable() {
        val collection = (0..70).map { other.copy(key = "steam:$it") }
        assertEquals(71, LibraryCatalog().items(collection, LibraryFilter.All).size)
        assertEquals(newest, LibraryCatalog().items(titles, LibraryFilter.All).first())
        assertEquals(listOf(other, newest), LibraryCatalog(sort = LibrarySort.Title).items(titles, LibraryFilter.Steam))
        val marked = LibraryCatalog(sort = LibrarySort.Favorites).toggle(blocked)
        assertEquals(listOf(blocked, newest), marked.items(titles, LibraryFilter.All).take(2))
    }
}
