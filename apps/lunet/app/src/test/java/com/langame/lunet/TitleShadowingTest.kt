package com.langame.lunet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test
import java.io.File

class TitleShadowingTest {
    private val internal = File("/data/user/0/com.langame.lunet/files/games")
    private val external = File("/storage/emulated/0/Android/data/com.langame.lunet/files/games")

    @Test
    fun repeatedIdsAreReportedWithTheListedCopyFirst() {
        val shadows = TitleShadowing.detect(
            TitleSource.Local,
            listOf(internal to listOf("Both", "OnlyInternal"), external to listOf("OnlyExternal", "Both")),
        )
        assertEquals(listOf(TitleShadow(TitleSource.Local, "Both", internal, listOf(external))), shadows)
        assertEquals(emptyList<TitleShadow>(), TitleShadowing.detect(TitleSource.Local, listOf(external to listOf("A", "A"))))
    }

    @Test
    fun onlyTheHiddenCopyIsShadowed() {
        val epicInternal = File(internal.parentFile, "epic")
        val epicExternal = File(external.parentFile, "epic")
        val shadows = TitleShadowing.detect(TitleSource.Epic, listOf(epicInternal to listOf("Hades"), epicExternal to listOf("Hades")))
        val hidden = DirectTitle(TitleSource.Epic, epicExternal, "Hades")
        assertEquals(shadows.single(), TitleShadowing.hiding(hidden, shadows))
        // The player explicitly picked the listed internal copy.
        assertNull(TitleShadowing.hiding(DirectTitle(TitleSource.Epic, epicInternal, "Hades"), shadows))
        // Same id under another source, or an unshadowed id, is not hidden.
        assertNull(TitleShadowing.hiding(DirectTitle(TitleSource.Local, epicExternal, "Hades"), shadows))
        assertNull(TitleShadowing.hiding(DirectTitle(TitleSource.Epic, epicExternal, "Turaco"), shadows))
    }

    @Test
    fun startFailureCodeParses() {
        val failure = GuestLaunchStatus.parseStartFailure("launch_error=title_shadowed Hades 在内部游戏库里也有一份")!!
        assertEquals(TitleShadowing.LAUNCH_ERROR, failure.code)
        assertEquals(false, failure.suggestSteamClient)
        assertEquals("Hades 在内部游戏库里也有一份", failure.detail)
    }
}
