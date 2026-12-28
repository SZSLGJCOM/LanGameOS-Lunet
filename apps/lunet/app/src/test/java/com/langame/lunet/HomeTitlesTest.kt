package com.langame.lunet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File

class HomeTitlesTest {
    private val games = File("/data/files/games")

    private fun row(id: String, launchable: Boolean = true, error: String? = null, source: TitleSource = TitleSource.Local) =
        TitleRow(source, games, id, "Game $id", launchable = launchable, error = error)

    @Test
    fun onlyLaunchableRowsWithoutErrorStart() {
        assertTrue(HomeTitles.canLaunch(row("a")))
        assertEquals(HomeUiText.titleReady, HomeTitles.status(row("a")))
        for ((code, label) in listOf(
            "anti_cheat" to HomeUiText.titleAntiCheat,
            "launcher_required" to HomeUiText.titleLauncherRequired,
            "wine_arch_missing" to HomeUiText.titleWineArch,
        )) {
            val blocked = row("b", launchable = false, error = code, source = TitleSource.Epic)
            assertFalse(code, HomeTitles.canLaunch(blocked))
            assertEquals(code, label, HomeTitles.status(blocked))
        }
        // A code wins even if a listing ever said launchable; an unknown code is never startable.
        assertFalse(HomeTitles.canLaunch(row("c", launchable = true, error = "anti_cheat")))
        assertFalse(HomeTitles.canLaunch(row("d", launchable = false)))
        assertEquals(HomeUiText.titleUnavailable, HomeTitles.status(row("e", launchable = false, error = "something_new")))
        assertEquals(1, listOf(row("a"), row("b", false, "anti_cheat"), row("d", false)).count(HomeTitles::canLaunch))
    }

    @Test
    fun directTitleBindsTheListedDirectoryAndId() {
        val title = row("Hades", source = TitleSource.Epic).directTitle()
        assertEquals(TitleSource.Epic, title.source)
        assertEquals(games, title.libraryDir)
        assertEquals("Hades", title.id)
    }

    @Test
    fun recentKeepsOnlyRecordedStartsNewestFirst() {
        val rows = listOf(row("a"), row("b"), row("c"))
        val at = mapOf("a" to 10L, "c" to 30L)
        val order = HomeWall.order(rows.map { HomeWall.titleCard(it, at[it.id] ?: 0L) })
        assertEquals(listOf("c", "a"), order.cards.take(order.recentCount).map { it.row?.id })
    }

    @Test
    fun mergeKeepsTheFirstDirectoryForARepeatedId() {
        val external = File("/sdcard/Android/data/x/files/games")
        val merged = HomeTitles.merge(listOf(listOf(row("a")), listOf(row("a").copy(libraryDir = external), row("b"))))
        assertEquals(listOf("a", "b"), merged.map { it.id })
        assertEquals(games, merged.first().libraryDir)
    }

    @Test
    fun shownDirIsTheExternalCandidate() {
        val internal = File("/data/files/games")
        val external = File("/sdcard/Android/data/x/files/games")
        assertEquals(external, HomeTitles.shownDir(listOf(internal, external)))
        assertEquals(internal, HomeTitles.shownDir(listOf(internal)))
    }

    @Test
    fun titleLaunchFailuresNeverSuggestTheSteamClient() {
        // Local / Epic intents never carry EXTRA_DIRECT, so even a suggesting refusal shows no Steam offer.
        val refused = GuestLaunchStatus.parseStartFailure("launch_error=anti_cheat launch_suggest=steam_client 反作弊")
        assertFalse(SessionTakeoverPolicy.suggestSteamClient(direct = false, failure = refused))
        val plain = GuestLaunchStatus.parseStartFailure("launch_error=launcher_required 需要 Epic 启动器")
        assertFalse(SessionTakeoverPolicy.suggestSteamClient(direct = false, failure = plain))
    }

    @Test
    fun unreadableEpicManifestsExplainTheMissingGames() {
        assertEquals("有 2 个清单无法读取，对应的游戏不会显示。", HomeUiFormat.epicInvalid(2))
    }

    @Test
    fun titlesNeedTheD3d11ProfileNotVkcube() {
        assertEquals("d3d11", HomeReadiness.profileName(GuestSessionType.D3D11))
        assertEquals("vkcube", HomeReadiness.profileName(GuestSessionType.VKCUBE))
        assertEquals("steam", HomeReadiness.profileName(GuestSessionType.STEAM))
        val vkcubeOnly = HomeReadiness.readyTypes(mapOf("vkcube" to "ready", "d3d11" to "missing")::get)
        assertEquals(setOf(GuestSessionType.VKCUBE), vkcubeOnly)
        assertFalse(HomeReadiness.canStartTitles(vkcubeOnly))
        val d3d11 = HomeReadiness.readyTypes(mapOf("d3d11" to "ready")::get)
        assertEquals(setOf(GuestSessionType.D3D11), d3d11)
        assertTrue(HomeReadiness.canStartTitles(d3d11))
        assertFalse(HomeReadiness.canStartTitles(HomeReadiness.readyTypes { null }))
    }

    @Test
    fun launchKindsUseTheGuestThatOwnsTheRequiredComponents() {
        for (type in GuestSessionType.entries) assertEquals(type, GuestSessionType.fromKind(type.code))
        for (probe in listOf("ahb-direct-test", "ahb-gpu-host-test")) {
            val type = GuestSessionType.fromKind(probe)
            assertEquals(GuestSessionType.XIMECHO, type)
            assertEquals("steam", HomeReadiness.profileName(type))
        }
        assertEquals(GuestSessionType.VKCUBE, GuestSessionType.fromKind(null))
        assertEquals(GuestSessionType.VKCUBE, GuestSessionType.fromKind("steam-unknown"))
    }

    @Test
    fun steamReadinessIsUnaffected() {
        assertEquals(setOf(GuestSessionType.STEAM), HomeReadiness.readyTypes(mapOf("steam" to "ready")::get))
        assertFalse(GuestSessionType.STEAM in HomeReadiness.readyTypes(mapOf("d3d11" to "ready", "vkcube" to "ready")::get))
        // Engineering fixtures share the steam profile but are never product session types.
        assertFalse(GuestSessionType.X11ECHO in HomeReadiness.readyTypes(mapOf("steam" to "ready")::get))
    }

    @Test
    fun startableRowsLeadTheInstalledShelf() {
        val rows = listOf(
            row("a", launchable = false, error = "anti_cheat"),
            row("b"),
            row("c", launchable = false, error = "wine_arch_missing"),
            row("d"),
        )
        val cards = rows.map { HomeWall.titleCard(it, 0L) }
        val games = LibraryCatalog().items(cards, LibraryFilter.Local)
        assertEquals(listOf("b", "d", "a", "c"), games.map { it.row?.id })
        assertEquals(rows.size, games.size)
        assertTrue(LibraryCatalog().items(emptyList(), LibraryFilter.Local).isEmpty())
    }

    @Test
    fun monogramUsesTheFirstLetterOrDigit() {
        assertEquals("H", HomeTitles.monogram("hollow Knight"))
        assertEquals("空", HomeTitles.monogram("  《空洞骑士》"))
        assertEquals("7", HomeTitles.monogram("7 Days"))
        assertEquals(null, HomeTitles.monogram("!!! ---"))
        assertEquals(null, HomeTitles.monogram(""))
    }

    @Test
    fun externalCopiesHiddenByTheInternalLibraryAreReported() {
        val internal = File("/data/user/0/com.langame.lunet/files/games")
        val external = File("/storage/emulated/0/Android/data/com.langame.lunet/files/games")
        fun at(dir: File, id: String) = TitleRow(TitleSource.Local, dir, id, "Game $id", launchable = true)
        val scan = HomeTitles.assemble(TitleSource.Local, listOf(
            internal to listOf(at(internal, "Both"), at(internal, "In")),
            external to listOf(at(external, "Out"), at(external, "Both")),
        ))
        // The listing keeps the internal copy; the external one is reported, not listed twice.
        assertEquals(listOf("Both", "In", "Out"), scan.rows.map { it.id })
        assertEquals(internal, scan.rows.first { it.id == "Both" }.libraryDir)
        assertEquals(listOf(TitleShadow(TitleSource.Local, "Both", internal, listOf(external))), scan.shadowed)
        assertEquals(HomeUiText.titleShadowedNote + "Game Both", HomeTitles.shadowNote(scan))

        // hiding: only the external copy of that id is hidden.
        assertEquals(scan.shadowed.single(), HomeTitles.hiddenBy(DirectTitle(TitleSource.Local, external, "Both"), scan))
        assertEquals(null, HomeTitles.hiddenBy(DirectTitle(TitleSource.Local, internal, "Both"), scan))
        assertEquals(null, HomeTitles.hiddenBy(at(external, "Out").directTitle(), scan))
        assertEquals(null, HomeTitles.hiddenBy(at(internal, "Both").directTitle(), null))

        // No duplicates: no note.
        assertEquals(null, HomeTitles.shadowNote(HomeTitles.assemble(TitleSource.Local, listOf(internal to listOf(at(internal, "In"))))))
        assertEquals(null, HomeTitles.shadowNote(null))
        // More than three: three names, then an ellipsis.
        val many = HomeTitles.assemble(TitleSource.Local, listOf(
            internal to listOf("A", "B", "C", "D").map { at(internal, it) },
            external to listOf("A", "B", "C", "D").map { at(external, it) },
        ))
        assertEquals(HomeUiText.titleShadowedNote + "Game A、Game B、Game C…", HomeTitles.shadowNote(many))
    }

    @Test
    fun shadowedHasItsOwnLabel() {
        assertEquals(HomeUiText.titleShadowed, HomeTitles.blockedLabel(TitleShadowing.LAUNCH_ERROR))
        assertTrue(HomeUiText.titleShadowed != HomeUiText.titleUnavailable)
        assertFalse(HomeTitles.canLaunch(row("s", launchable = true, error = TitleShadowing.LAUNCH_ERROR)))
        assertEquals(HomeUiText.titleShadowed, HomeTitles.status(row("s", launchable = false, error = TitleShadowing.LAUNCH_ERROR)))
    }
}
