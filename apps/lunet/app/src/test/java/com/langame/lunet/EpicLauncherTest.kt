package com.langame.lunet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File

class EpicLauncherTest {
    private val dir = File("/data/files/epic")

    private fun row(id: String, launchable: Boolean = true, error: String? = null, source: TitleSource = TitleSource.Epic) =
        TitleRow(source, dir, id, "Game $id", launchable = launchable, error = error)

    private object Available : EpicLauncherSupport { override val available = true }

    private class FakeBackend(override val installed: Boolean = true) : EpicBackend {
        val calls = mutableListOf<String>()
        override fun enter(page: EpicLauncherPage) { calls += "enter:$page" }
        override fun signOut() { calls += "signOut" }
        override fun sync() { calls += "sync" }
        override fun install(appName: String) { calls += "install:$appName" }
        override fun cancelInstall(appName: String) { calls += "cancel:$appName" }
        override fun launch(card: EpicCard) { calls += "launch:${card.appName}" }
    }

    @Test
    fun failureCodesMatchRustAndRoundTrip() {
        // Same list and order as Rust `EpicErrorKind::ALL`.
        val rust = listOf(
            "epic_launcher_missing", "epic_launcher_exited", "epic_launcher_present_unavailable", "epic_not_signed_in",
            "epic_sign_in_failed", "epic_sign_in_cancelled", "epic_token_store_unavailable", "epic_network",
            "epic_library_sync_failed", "epic_install_failed", "epic_update_required", "epic_offline_unavailable",
            "epic_cloud_save_conflict", "launcher_required", "anti_cheat", "space_insufficient", "install_incomplete",
        )
        assertEquals(rust, EpicLauncherFailure.entries.map { it.code })
        val retryable = setOf("epic_launcher_exited", "epic_launcher_present_unavailable", "epic_sign_in_failed",
            "epic_sign_in_cancelled", "epic_network", "epic_library_sync_failed", "epic_install_failed")
        for (f in EpicLauncherFailure.entries) {
            assertEquals(f, EpicLauncherFailure.fromCode(f.code))
            assertEquals(f.code, f.code in retryable, f.retryable)
        }
        assertNull(EpicLauncherFailure.fromCode("nope"))
        assertNull(EpicLauncherFailure.fromCode(null))
    }

    @Test
    fun wireStatesParse() {
        fun parse(vararg kv: Pair<String, String>) = EpicLauncherState.fromWire(mapOf(*kv)::get)
        assertEquals(EpicLauncherState.LauncherMissing, parse("state" to "launcher_missing"))
        assertEquals(EpicLauncherState.SignedIn(null), parse("state" to "signed_in", "displayName" to " "))
        assertEquals(EpicLauncherState.Installing("G", 100, 1, 4),
            parse("state" to "installing", "appName" to "G", "percent" to "250", "doneBytes" to "1", "totalBytes" to "4"))
        assertNull(parse("state" to "installing"))
        assertEquals(EpicLauncherState.Ready(true), parse("state" to "ready", "offline" to "true"))
        val failed = parse("state" to "failed", "error" to "epic_network", "detail" to "dns") as EpicLauncherState.Failed
        assertEquals(EpicLauncherFailure.Network, failed.failure)
        assertTrue(failed.retryable)
        assertNull(parse("state" to "failed", "error" to "bogus"))
        assertNull(parse("state" to "later"))
        assertFalse(EpicLauncherState.enterable(EpicLauncherState.Unsupported))
        assertFalse(EpicLauncherState.enterable(EpicLauncherState.LauncherMissing))
        assertTrue(EpicLauncherState.enterable(EpicLauncherState.SignedOut))
    }

    @Test
    fun cardsFollowTheListingAndTheLauncher() {
        assertEquals(EpicLaunchMode.Direct, EpicCards.from(row("a"), NoEpicLauncher).mode)
        val needs = row("b", launchable = false, error = "launcher_required")
        assertEquals(EpicCard(needs, EpicLaunchMode.Blocked, "launcher_required"), EpicCards.from(needs, NoEpicLauncher))
        assertEquals(EpicCard(needs, EpicLaunchMode.ViaLauncher, null), EpicCards.from(needs, Available))
        val ac = row("c", launchable = false, error = "anti_cheat")
        assertEquals(EpicLaunchMode.Blocked, EpicCards.from(ac, Available).mode)
        assertEquals(EpicCards.UNKNOWN, EpicCards.from(row("d", launchable = false), Available).error)
        val all = EpicCards.all(listOf(row("x", source = TitleSource.Local), row("e"), needs), Available)
        assertEquals(listOf("e", "b"), all.map { it.appName })
        assertEquals("Game e", all[0].title)
    }

    @Test
    fun guestLauncherGatesRequestsByState() {
        val backend = FakeBackend()
        val l = GuestEpicLauncher(backend) { it.run() }
        assertTrue(l.connected)
        assertEquals(EpicLauncherState.SignedOut, l.state())
        assertTrue(l.available)
        l.syncLibrary(); l.install("G"); l.cancelInstall("G")
        assertEquals(emptyList<String>(), backend.calls)
        l.enter(EpicLauncherPage.SignIn)
        l.update(EpicLauncherState.Ready())
        l.syncLibrary(); l.install("G"); l.install(" ")
        l.update(EpicLauncherState.Installing("G", 5))
        l.cancelInstall("H"); l.cancelInstall("G")
        val via = EpicCard(row("v", launchable = false, error = "launcher_required"), EpicLaunchMode.ViaLauncher, null)
        l.launchViaLauncher(via)
        l.launchViaLauncher(via.copy(mode = EpicLaunchMode.Direct))
        l.signOut()
        assertEquals(listOf("enter:SignIn", "sync", "install:G", "cancel:G", "launch:v", "signOut"), backend.calls)
    }

    @Test
    fun observersSeeChangesOnceUntilClosed() {
        val posted = mutableListOf<Runnable>()
        val l = GuestEpicLauncher(FakeBackend()) { posted += it }
        val seen = mutableListOf<EpicLauncherState>()
        val handle = l.observe { seen += it }
        l.update(EpicLauncherState.SigningIn)
        l.update(EpicLauncherState.SigningIn)
        posted.forEach { it.run() }
        assertEquals(listOf<EpicLauncherState>(EpicLauncherState.SigningIn), seen)
        handle.close()
        l.update(EpicLauncherState.Syncing)
        posted.forEach { it.run() }
        assertEquals(1, seen.size)
    }

    @Test
    fun withoutALauncherNothingIsAvailable() {
        val backend = FakeBackend(installed = false)
        val l = GuestEpicLauncher(backend) { it.run() }
        assertFalse(l.connected)
        assertFalse(l.available)
        assertEquals(EpicLauncherState.LauncherMissing, l.state())
        l.enter(); l.signOut()
        assertEquals(emptyList<String>(), backend.calls)
        assertFalse(GuestEpicLauncher(PendingEpicBackend) { it.run() }.available)
    }
}
