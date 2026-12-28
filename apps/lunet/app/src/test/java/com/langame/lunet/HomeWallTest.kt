package com.langame.lunet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File

class HomeWallTest {
    @Test fun selectedTileLeavesSpaceForNeighboringGamesOnSmallScreens() {
        assertTrue(HomeWall.selectedWidth(640) <= 160)
        assertTrue(HomeWall.selectedWidth(500) >= HomeWall.CARD_HEIGHT_DP * 4 / 3)
        assertEquals(HomeWall.CARD_SELECTED_WIDTH_DP, HomeWall.selectedWidth(1280))
    }

    private val dir = File("lib")
    private fun row(source: TitleSource, id: String, title: String, ok: Boolean = true, error: String? = null) =
        TitleRow(source, dir, id, title, launchable = ok, error = error)

    @Test
    fun discoveryOnlyFillsHomeAfterAllScansAndNeverCountsAsInstalled() {
        assertTrue(HomeWall.home(emptyList(), loading = true).cards.isEmpty())
        val rail = HomeWall.home(emptyList(), loading = false)
        assertTrue(rail.cards.size > 1)
        assertEquals(0, rail.total)
        assertEquals(0, rail.recentCount)
        assertEquals(rail.cards.size, rail.cards.map { it.key }.distinct().size)
        for (card in rail.cards) {
            val game = requireNotNull(card.store)
            assertTrue(game.appId.toUInt() > 0u)
            assertEquals("https://store.steampowered.com/app/${game.appId}/", game.url)
            assertEquals(game.appId, card.artworkId)
            assertFalse(card.launchable)
            assertEquals(0L, card.lastPlayedMs)
            assertNull(card.steam)
            assertNull(card.row)
        }
        assertTrue(HomeWall.order(emptyList()).cards.isEmpty())
    }

    @Test
    fun personalCardsAlwaysReplaceDiscoveryEvenIfTheSameGameAppearedInBoth() {
        val pick = HomeWall.home(emptyList(), loading = false).cards.first()
        val installed = HomeWall.steamCard(SteamGame(requireNotNull(pick.store).appId, pick.title))
        assertNotEquals(pick.key, installed.key)
        val local = HomeWall.titleCard(row(TitleSource.Local, "game", "Local"), 12L)
        val blocked = HomeWall.steamCard(SteamGame("14", "Incomplete", installed = false))
        for (card in listOf(installed, local, blocked)) {
            for (loading in listOf(false, true)) {
                assertEquals(listOf(card), HomeWall.home(listOf(card), loading).cards)
            }
        }
    }

    @Test
    fun recentAcrossSourcesFirstThenStartableByTitle() {
        val cards = listOf(
            HomeWall.steamCard(SteamGame("10", "Zeta", lastLaunchedMillis = 100)),
            HomeWall.steamCard(SteamGame("20", "Alpha")),
            HomeWall.titleCard(row(TitleSource.Epic, "e1", "Beta"), startedAt = 300),
            HomeWall.titleCard(row(TitleSource.Local, "l1", "Gamma", ok = false, error = "anti_cheat"), startedAt = 0),
            HomeWall.titleCard(row(TitleSource.Local, "l2", "Delta"), startedAt = 200),
            HomeWall.steamCard(SteamGame("30", "Beta Steam")),
        )
        val order = HomeWall.order(cards)
        assertEquals(listOf("epic:e1", "local:l2", "steam:10", "steam:20", "steam:30", "local:l1"), order.cards.map { it.key })
        assertEquals(3, order.recentCount)
        assertEquals(6, order.total)
        assertEquals(3, HomeWall.dividerAfter(order))
    }

    @Test
    fun keysMatchRecentStoreAndBlockedRowsCarryReason() {
        val blocked = HomeWall.titleCard(row(TitleSource.Local, "l1", "Gamma", ok = true, error = "anti_cheat"), 0)
        assertEquals("local:l1", blocked.key)
        assertEquals(WallSource.Local, blocked.source)
        assertFalse(blocked.launchable)
        assertEquals(HomeUiText.titleAntiCheat, blocked.blockedReason)
        val epic = HomeWall.titleCard(row(TitleSource.Epic, "e", "E"), 5)
        assertEquals(WallSource.Epic, epic.source)
        assertNull(epic.blockedReason)
        val notInstalled = HomeWall.steamCard(SteamGame("1", "S", installed = false))
        assertFalse(notInstalled.launchable)
        assertEquals(HomeUiText.titleInstallIncomplete, notInstalled.blockedReason)
    }

    @Test
    fun railLimitDuplicatesAndDivider() {
        val many = (1..60).map { HomeWall.steamCard(SteamGame("$it", "G%02d".format(it), lastLaunchedMillis = if (it <= 3) it.toLong() else 0)) }
        val order = HomeWall.order(many + many.first())
        assertEquals(HomeWall.RAIL_LIMIT, order.cards.size)
        assertEquals(60, order.total)
        assertEquals(listOf("steam:3", "steam:2", "steam:1"), order.cards.take(3).map { it.key })
        assertEquals("全部游戏（60）", HomeWall.allGamesLabel(order.total))
        val onlyRecent = HomeWall.order(many.take(3))
        assertNull(HomeWall.dividerAfter(onlyRecent))
        assertNull(HomeWall.dividerAfter(HomeWall.order(many.drop(3).take(2))))
    }

    @Test
    fun reselectKeepsKeyElseFirst() {
        val order = HomeWall.order(listOf(HomeWall.steamCard(SteamGame("1", "A")), HomeWall.steamCard(SteamGame("2", "B"))))
        assertEquals(1, HomeWall.reselect(order, "steam:2"))
        assertEquals(0, HomeWall.reselect(order, "steam:9"))
        assertEquals(0, HomeWall.reselect(order, null))
    }

    @Test
    fun cardsIdentifyTheirSource() {
        assertEquals("Steam", HomeWall.badge(WallSource.Steam))
        assertEquals("Epic", HomeWall.badge(WallSource.Epic))
        assertEquals("本机", HomeWall.badge(WallSource.Local))
        assertEquals("GOG", HomeWall.badge(WallSource.Gog))
        assertEquals(SystemTab.Arcade.label, HomeWall.badge(WallSource.Arcade))
    }

    @Test
    fun emptyWallTightensOnShortScreens() {
        assertEquals(EmptyWallLayout.COMPACT, HomeWall.emptyLayout(393))
        assertEquals(EmptyWallLayout.COMPACT, HomeWall.emptyLayout(360))
        assertEquals(EmptyWallLayout.COMPACT, HomeWall.emptyLayout(HomeWall.EMPTY_COMPACT_BELOW_DP - 1))
        assertEquals(EmptyWallLayout.REGULAR, HomeWall.emptyLayout(HomeWall.EMPTY_COMPACT_BELOW_DP))
        assertEquals(EmptyWallLayout.REGULAR, HomeWall.emptyLayout(600))
        // Unknown height (0): the regular spacing.
        assertEquals(EmptyWallLayout.REGULAR, HomeWall.emptyLayout(0))
        assertTrue(EmptyWallLayout.COMPACT.shortcutHeightDp < EmptyWallLayout.REGULAR.shortcutHeightDp)
    }

    @Test
    fun emptyWallSaysNoGamesOnceUnlessScanning() {
        assertNull(HomeWall.emptyEyebrow(scanning = false))
        assertEquals(HomeUiText.titleScanning, HomeWall.emptyEyebrow(scanning = true))
        assertNotEquals(HomeUiText.wallEmptyTitle, HomeWall.emptyEyebrow(scanning = true))
    }
}
