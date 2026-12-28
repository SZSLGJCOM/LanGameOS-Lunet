package com.langame.lunet

import java.text.Collator

/** Where a home wall card comes from; drives the badge and the launch path. */
internal enum class WallSource { Steam, Epic, Gog, Local, Arcade }

/** A public Steam page. This is never an installed title, launch target or play record. */
internal data class StoreGame(val appId: String, val title: String) {
    val url get() = "https://store.steampowered.com/app/$appId/"
}

/** [lastPlayedMs] only comes from a real play record. Discovery cards are confined to the home rail. */
internal data class WallCard(
    val key: String,
    val source: WallSource,
    val title: String,
    val lastPlayedMs: Long,
    val launchable: Boolean,
    val blockedReason: String?,
    val steam: SteamGame? = null,
    val row: TitleRow? = null,
    val store: StoreGame? = null,
    val arcade: ArcadeGame? = null,
) {
    val managedEpic get() = row?.epic?.takeUnless { it.imported }
    // A managed install opens through Epic even when it has no direct executable.
    val needsAttention get() = managedEpic?.let { it.install?.complete == false }
        ?: (store == null && !launchable)
    val artworkId get() = steam?.appId ?: store?.appId
    val badge get() = if (store != null) HomeUiText.discoverSteam else HomeWall.badge(source)
}

/** The rail: [cards] in order, the first [recentCount] are 「最近游玩」 (a divider follows), [total] for 「全部游戏（N）」. */
internal data class WallOrder(val cards: List<WallCard>, val recentCount: Int, val total: Int)

/** Selection, ordering and visibility of home cards. */
internal object HomeWall {
    /** Additional titles remain available in the library. */
    const val RAIL_LIMIT = 50

    /** Rail geometry in dp. Keep neighboring games within reach on narrower displays. */
    const val RAIL_DP = 112
    const val CARD_HEIGHT_DP = 104
    const val CARD_WIDTH_DP = 69
    const val CARD_SELECTED_WIDTH_DP = 222
    const val CARD_GAP_DP = 10
    const val CARD_RADIUS_DP = 10
    const val HERO_MIN_DP = 80
    const val HERO_RAIL_GAP_DP = 13

    fun selectedWidth(screenWidthDp: Int) = (screenWidthDp * 24 / 100).coerceIn(148, CARD_SELECTED_WIDTH_DP)

    // A small editorial selection, independent of account ownership, popularity and compatibility.
    private val discovery get() = listOf(
        StoreGame("367520", "Hollow Knight"),
        StoreGame("1057090", "Ori and the Will of the Wisps"),
        StoreGame("588650", "Dead Cells"),
        StoreGame("1868140", uiText(R.string.library_dave)),
        StoreGame("1145360", "Hades"),
        StoreGame("413150", "Stardew Valley"),
        StoreGame("504230", "Celeste"),
        StoreGame("683320", "GRIS"),
        StoreGame("2379780", "Balatro"),
    ).map { game ->
        WallCard("store:${game.appId}", WallSource.Steam, game.title,
            lastPlayedMs = 0L, launchable = false, blockedReason = null, store = game)
    }

    /** Wait for all sources before showing discovery. The library and its count remain unchanged. */
    fun home(cards: List<WallCard>, loading: Boolean): WallOrder =
        if (cards.isEmpty() && !loading) WallOrder(discovery, recentCount = 0, total = 0) else order(cards)

    fun steamCard(game: SteamGame): WallCard = WallCard(
        key = "steam:${game.appId}",
        source = WallSource.Steam,
        title = game.title,
        lastPlayedMs = game.lastLaunchedMillis.coerceAtLeast(0L),
        launchable = game.installed,
        blockedReason = if (game.installed) null else HomeUiText.titleInstallIncomplete,
        steam = game,
    )

    fun arcadeCard(game: ArcadeGame, startedAt: Long) = WallCard(
        key = game.wallKey,
        source = WallSource.Arcade,
        title = game.displayTitle,
        lastPlayedMs = startedAt.coerceAtLeast(0L),
        launchable = true,
        blockedReason = null,
        arcade = game,
    )

    /** Same key as [TitleRecentStore] (`<source>:<id>`), so a start time maps back to its card. */
    fun titleCard(row: TitleRow, startedAt: Long): WallCard {
        val ok = HomeTitles.canLaunch(row)
        return WallCard(
            key = "${row.source.id}:${row.id}",
            source = when (row.source) {
                TitleSource.Epic -> WallSource.Epic
                TitleSource.Gog -> WallSource.Gog
                TitleSource.Local -> WallSource.Local
            },
            title = row.title,
            lastPlayedMs = startedAt.coerceAtLeast(0L),
            launchable = ok,
            blockedReason = row.epic?.takeUnless { it.imported }?.label
                ?: if (ok) null else HomeTitles.blockedLabel(row.error),
            row = row,
        )
    }

    /**
     * Recent first (all sources together, newest real start first), then the rest: startable
     * before blocked, each by title. A repeated key keeps its first card. At most [limit] cards.
     */
    fun order(cards: List<WallCard>, limit: Int = RAIL_LIMIT): WallOrder {
        val seen = HashSet<String>()
        val unique = cards.filter { seen.add(it.key) }
        val collator = Collator.getInstance(uiLocale)
        val byTitle = Comparator<WallCard> { a, b -> collator.compare(a.title, b.title) }.thenBy { it.key }
        val recent = unique.filter { it.lastPlayedMs > 0L }
            .sortedWith(compareByDescending<WallCard> { it.lastPlayedMs }.then(byTitle))
        val rest = unique.filter { it.lastPlayedMs <= 0L }
            .sortedWith(compareBy<WallCard> { !it.launchable }.then(byTitle))
        val shown = (recent + rest).take(limit.coerceAtLeast(0))
        return WallOrder(shown, minOf(recent.size, shown.size), unique.size)
    }

    /** Keeps the same card selected across a rescan; else the first card. */
    fun reselect(order: WallOrder, previousKey: String?): Int {
        val kept = previousKey?.let { key -> order.cards.indexOfFirst { it.key == key } } ?: -1
        return if (kept >= 0) kept else 0
    }

    /** Divider sits after the recent cards, only when both groups are on the rail. */
    fun dividerAfter(order: WallOrder): Int? =
        order.recentCount.takeIf { it > 0 && it < order.cards.size }

    fun badge(source: WallSource): String = when (source) {
        WallSource.Steam -> HomeUiText.wallBadgeSteam
        WallSource.Epic -> HomeUiText.wallBadgeEpic
        WallSource.Gog -> "GOG"
        WallSource.Local -> HomeUiText.wallBadgeLocal
        WallSource.Arcade -> SystemTab.Arcade.label
    }

    /** 「全部游戏（N）」 tile. */
    fun allGamesLabel(total: Int): String = uiText(R.string.label_detail, HomeUiText.wallAllGames, total.coerceAtLeast(0))

    /** Empty wall below this screen height (dp) uses [EmptyWallLayout.COMPACT]. */
    const val EMPTY_COMPACT_BELOW_DP = 420

    /** Empty wall spacing for a screen [screenHeightDp] tall (Configuration.screenHeightDp). */
    fun emptyLayout(screenHeightDp: Int): EmptyWallLayout =
        if (screenHeightDp in 1 until EMPTY_COMPACT_BELOW_DP) EmptyWallLayout.COMPACT else EmptyWallLayout.REGULAR

    fun emptyEyebrow(scanning: Boolean): String? = if (scanning) HomeUiText.titleScanning else null

}

/**
 * Empty wall: the info band and the 「更多」 shortcuts, centred as one block. On short screens
 * (393dp) the gaps and the shortcut cards shrink so the block fits without scrolling.
 */
internal data class EmptyWallLayout(val shortcutHeightDp: Int, val shelfGapDp: Int, val pageBottomDp: Int) {
    companion object {
        val REGULAR = EmptyWallLayout(shortcutHeightDp = 76, shelfGapDp = 14, pageBottomDp = 12)
        val COMPACT = EmptyWallLayout(shortcutHeightDp = 64, shelfGapDp = 8, pageBottomDp = 0)
    }
}
