package com.langame.lunet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import java.io.File

class GameShortcutsTest {
    @get:Rule val tmp = TemporaryFolder()

    private fun row(source: TitleSource, dir: File, id: String) = TitleRow(source, dir, id, "标题 $id")

    @Test
    fun onlyWellFormedShortcutIntentsHaveATarget() {
        val dir = tmp.newFolder("games").absolutePath
        val a = GameShortcuts.ACTION
        assertEquals(GameShortcuts.Target(TitleSource.Local, "Hades", dir, "哈迪斯"),
            GameShortcuts.target(a, "local", "Hades", dir, "哈迪斯"))
        assertEquals("Hades", GameShortcuts.target(a, "local", "Hades", dir, null)!!.title)
        assertNull(GameShortcuts.target("android.intent.action.MAIN", "local", "Hades", dir, null))
        assertNull(GameShortcuts.target(a, "steam", "Hades", dir, null))
        assertNull(GameShortcuts.target(a, "local", "../etc", dir, null))
        assertNull(GameShortcuts.target(a, "local", "", dir, null))
        assertNull(GameShortcuts.target(a, "local", "Hades", "relative/games", null))
        assertNull(GameShortcuts.target(a, "local", "Hades", null, null))
        assertEquals("title:epic:Fortnite", GameShortcuts.shortcutId(TitleSource.Epic, "Fortnite"))
    }

    @Test
    fun theShortcutFindsOnlyItsOwnGame() {
        val phone = tmp.newFolder("phone")
        val card = tmp.newFolder("card")
        val onCard = row(TitleSource.Local, card, "Hades")
        val onPhone = row(TitleSource.Local, phone, "Hades")
        val other = row(TitleSource.Local, card, "Celeste")
        val epic = row(TitleSource.Epic, card, "Hades")
        val target = GameShortcuts.Target(TitleSource.Local, "Hades", card.absolutePath, "Hades")
        // Same folder first.
        assertSame(onCard, GameShortcuts.find(target, listOf(onPhone, other, onCard)))
        // Folder changed, same game id: still that game.
        assertSame(onPhone, GameShortcuts.find(target, listOf(other, epic, onPhone)))
        // Gone: never another game, never the same id of another source.
        assertNull(GameShortcuts.find(target, listOf(other, epic)))
        assertNull(GameShortcuts.find(target, emptyList()))
    }

    @Test
    fun labelsAndIconsAreTrimmedForTheLauncher() {
        assertEquals("哈迪斯", GameShortcuts.label(" 哈迪斯 ", 10))
        assertEquals("一二三四五六七八九…", GameShortcuts.label("一二三四五六七八九十十一", 10))
        assertEquals("游戏", GameShortcuts.label("  ", 10))
        assertEquals("😀😀…", GameShortcuts.label("😀😀😀😀", 3))
        assertEquals(Triple(0, 50, 200), GameShortcuts.squareCrop(200, 300))
        assertEquals(Triple(50, 0, 200), GameShortcuts.squareCrop(300, 200))
        assertEquals(Triple(0, 0, 64), GameShortcuts.squareCrop(64, 64))
    }

    @Test
    fun theRelayRefusesDuringASessionAndForwardsOnlyCheckedGames() {
        val dir = tmp.newFolder("g").absolutePath
        val target = GameShortcuts.target(GameShortcuts.ACTION, "epic", "Fortnite", dir, "堡垒之夜")
        assertEquals(GameShortcuts.Route.Invalid, GameShortcuts.route(null, sessionLive = false))
        assertEquals(GameShortcuts.Route.Invalid, GameShortcuts.route(null, sessionLive = true))
        assertEquals(GameShortcuts.Route.SessionLive, GameShortcuts.route(target, sessionLive = true))
        assertEquals(GameShortcuts.Route.Forward, GameShortcuts.route(target, sessionLive = false))
        // The home only accepts the relay's action; a raw shortcut intent is not started there.
        assertEquals(target, GameShortcuts.forwarded(GameShortcuts.ACTION_FORWARD, "epic", "Fortnite", dir, "堡垒之夜"))
        assertNull(GameShortcuts.forwarded(GameShortcuts.ACTION, "epic", "Fortnite", dir, "堡垒之夜"))
        assertNull(GameShortcuts.target(GameShortcuts.ACTION_FORWARD, "epic", "Fortnite", dir, "堡垒之夜"))
        assertNull(GameShortcuts.forwarded(GameShortcuts.ACTION_FORWARD, "epic", "a/b", dir, null))
    }

    @Test
    fun theSessionTaskIsFoundByItsActivity() {
        val session = "com.langame.lunet.LinuxSessionActivity"
        assertEquals(1, GameShortcuts.sessionTaskIndex(listOf("x.Main" to "x.Main", session to "com.langame.lunet.MainActivity"), session))
        assertEquals(0, GameShortcuts.sessionTaskIndex(listOf(null to session), session))
        assertEquals(-1, GameShortcuts.sessionTaskIndex(listOf("com.langame.lunet.MainActivity" to null), session))
        assertEquals(-1, GameShortcuts.sessionTaskIndex(emptyList(), session))
    }

    @Test
    fun theDeveloperSwitchWordingSaysWhatStillWorks() {
        assertEquals("title-shortcut-enabled", GameShortcuts.PREFS)
        assertTrue(GameShortcuts.LAB_SWITCH.contains("实验"))
        assertTrue(GameShortcuts.labDescription(false).contains("之前添加的桌面图标仍可使用"))
        assertTrue(GameShortcuts.labDescription(true).contains("添加到桌面"))
        assertTrue(GameShortcuts.SESSION_LIVE.contains("先结束当前游戏"))
    }
}
