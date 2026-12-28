package com.langame.lunet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class HomeLibraryTest {
    private val games = listOf(
        SteamGame("10", "Alpha", lastLaunchedMillis = 0),
        SteamGame("20", "Beta", lastLaunchedMillis = 3_000),
        SteamGame("30", "Gamma", lastLaunchedMillis = 9_000),
        SteamGame("40", "Delta", lastLaunchedMillis = 0),
    )

    private fun order(games: List<SteamGame>, limit: Int = HomeWall.RAIL_LIMIT) =
        HomeWall.order(games.map(HomeWall::steamCard), limit)

    @Test
    fun recentGamesLeadTheRailAndRescansKeepTheSelection() {
        val wall = order(games)
        assertEquals(listOf("30", "20"), wall.cards.take(wall.recentCount).map { it.steam?.appId })
        assertEquals("30", order(games, limit = 1).cards.single().steam?.appId)
        assertEquals(0, order(games.map { it.copy(lastLaunchedMillis = 0) }).recentCount)
        val refreshed = order(games + SteamGame("50", "Another", lastLaunchedMillis = 10_000))
        assertEquals("steam:40", refreshed.cards[HomeWall.reselect(refreshed, "steam:40")].key)
        assertEquals("steam:50", refreshed.cards[HomeWall.reselect(refreshed, "steam:missing")].key)
        assertEquals(0, HomeWall.reselect(order(emptyList()), null))
    }

    @Test
    fun theLibraryKeepsEveryGameBeyondTheRailLimit() {
        val many = (1..HomeWall.RAIL_LIMIT + 20).map { HomeWall.steamCard(SteamGame("$it", "Game $it")) }
        val wall = HomeWall.order(many)
        assertEquals(HomeWall.RAIL_LIMIT, wall.cards.size)
        assertEquals(many.size, wall.total)
        val library = LibraryCatalog().items(many + many.first(), LibraryFilter.Steam)
        assertEquals(many.size, library.size)
        assertEquals(many.map { it.key }.toSet(), library.map { it.key }.toSet())
        assertEquals(wall.cards, library.take(HomeWall.RAIL_LIMIT))
    }

    @Test
    fun gridFitsNarrowScreensAndUsesMoreColumnsForShortViewports() {
        val covers = LibraryLayout.Covers
        assertEquals(1, covers.columns(50, 400) { it })
        assertEquals(7, covers.columns(1000, 0) { it })
        assertEquals(7, covers.columns(1000, 480) { it })
        assertEquals(10, covers.columns(1000, 150) { it })
        assertEquals(10, LibraryLayout.Compact.columns(1000, 480) { it })
        assertEquals(2, LibraryLayout.List.columns(1000, 150) { it })
        assertEquals(10, covers.columns(3000, 450) { it * 3 })
    }
}
