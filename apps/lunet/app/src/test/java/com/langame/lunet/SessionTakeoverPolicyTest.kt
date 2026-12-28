package com.langame.lunet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class SessionTakeoverPolicyTest {
    @Test
    fun repeatedDirectExitOffersSteamWithoutHandingOverOrRetryingTheBlockedPlan() {
        val status = notPresented + "launch_error=repeated_steam_direct_exit launch_suggest=steam_client fallback SpawnFailed: stopped"
        val failure = GuestLaunchStatus.failure(status)
        val error = requireNotNull(SessionTakeoverPolicy.sessionError(status))
        assertTrue(error.body.contains("清除直启失败记录"))
        assertNull(error.recovery)
        assertFalse(steam().observe(status).handOver)
        assertTrue(SessionTakeoverPolicy.suggestSteamClient(true, failure))
        assertFalse(SessionTakeoverPolicy.suggestSteamClient(false, failure))
    }

    @Test
    fun vendorAndFolderKeysAreStableAndCannotCollideWithSteamIds() {
        val direct = DirectTitle(TitleSource.Gog, java.io.File("library"), "620")
        val key = direct.settingsKey()
        assertEquals(key, direct.copy().settingsKey())
        assertFalse(GameSettingsScope.isSteamAppId(key))
        assertTrue(key.matches(Regex("[A-Za-z0-9._-]{1,64}")))
        assertFalse(key == direct.copy(source = TitleSource.Epic).settingsKey())
        assertFalse(key == direct.copy(libraryDir = java.io.File("card/library")).settingsKey())
    }

    private val prefix = "id=7 route=Local state=Running fallback=None "
    private val notPresented = prefix + "first_present=0 "

    private fun steam() = SessionTakeoverPolicy(HomeUiText.takeoverGame)

    @Test
    fun preparationStepsComeFromTheStatusLine() {
        val policy = steam()
        assertEquals(TakeoverStep.Preparing, policy.observe(null).step)
        assertEquals(TakeoverStep.Preparing, policy.observe(SessionTakeoverPolicy.NOT_STARTED).step)
        val pin = policy.observe(notPresented + "pinning components")
        assertEquals(TakeoverStep.Components, pin.step)
        assertEquals(HomeUiText.takeoverPinning, pin.label)
        val unpack = policy.observe(notPresented + "unpacking turnip 25.1 3/9 40%")
        assertEquals(HomeUiText.takeoverUnpacking, unpack.label)
        assertEquals(40, unpack.percent)
        assertEquals(HomeUiText.takeoverWinePrefix, policy.observe(notPresented + "preparing Wine prefix").label)
        assertEquals(HomeUiText.takeoverRootfs, policy.observe(notPresented + "importing rootfs extract 12%").label)
        val compositor = policy.observe(notPresented + "starting compositor")
        assertEquals(TakeoverStep.Launching, compositor.step)
        assertEquals(HomeUiText.takeoverGame, compositor.label)
        assertNull(compositor.percent)
        assertFalse(compositor.handOver)
    }

    @Test
    fun firstPresentHandsOverAtOnce() {
        val policy = steam()
        assertFalse(policy.observe(notPresented + "starting compositor").handOver)
        val first = policy.observe(prefix + "first_present=1 first_present_ms=4120 starting compositor")
        assertEquals(TakeoverStep.Ready, first.step)
        assertTrue(first.handOver)
        assertTrue(policy.handedOver)
        // Sticky: a later status (text events, a stall) never brings the layer back by itself.
        assertTrue(policy.observe(prefix + "guest text keymap installed").handOver)
    }

    @Test
    fun firstFrameReadyReadsOnlyFirstPresent() {
        assertTrue(SessionTakeoverPolicy.firstFrameReady(prefix + "first_present=1 running frames=0"))
        assertFalse(SessionTakeoverPolicy.firstFrameReady(notPresented + "running frames=40 dmabuf=3 guest_commits=30"))
        // Older native without the token: fail closed, frame counters are not a fallback.
        assertFalse(SessionTakeoverPolicy.firstFrameReady(prefix + "running frames=40 dmabuf=3 guest_commits=30"))
        assertFalse(SessionTakeoverPolicy.firstFrameReady("starting compositor"))
        assertFalse(steam().observe(prefix + "running frames=900 guest_commits=880").handOver)
    }

    @Test
    fun displaySessionsUseTheSameGate() {
        val policy = SessionTakeoverPolicy(HomeUiText.takeoverDisplay)
        assertEquals(HomeUiText.takeoverDisplay, policy.observe(notPresented + "starting compositor").label)
        assertTrue(policy.observe(prefix + "first_present=1 running frames=1 dmabuf=1").handOver)
    }

    @Test
    fun reattachedSessionHandsOverAtOnce() {
        val policy = steam()
        policy.resumeExisting()
        assertTrue(policy.observe(prefix + "running frames=900 guest_commits=880").handOver)
    }

    @Test
    fun steamClientSuggestedOnlyForDirectLaunchesThatAskForIt() {
        val suggesting = GuestLaunchStatus.failure(
            "id=7 route=Unavailable state=Preparing fallback=Some(SpawnFailed) first_present=0 " +
                "launch_hint=steam_api launch_error=steam_client_required launch_suggest=steam_client fallback SpawnFailed: x",
        )
        val plain = GuestLaunchStatus.failure(
            "id=7 route=Unavailable state=Preparing fallback=Some(SpawnFailed) first_present=0 " +
                "launch_error=app_not_installed fallback SpawnFailed: x",
        )
        assertTrue(SessionTakeoverPolicy.suggestSteamClient(direct = true, failure = suggesting))
        assertFalse(SessionTakeoverPolicy.suggestSteamClient(direct = false, failure = suggesting))
        assertFalse(SessionTakeoverPolicy.suggestSteamClient(direct = true, failure = plain))
        assertFalse(SessionTakeoverPolicy.suggestSteamClient(direct = true, failure = null))
        val error = IllegalStateException("launch_error=anti_cheat launch_suggest=steam_client 反作弊")
        val refused = GuestLaunchStatus.classifyStartFailure(error) as GuestLaunchStatus.Refused
        assertEquals("反作弊", refused.message)
        assertTrue(refused.cause === error)
        assertTrue(SessionTakeoverPolicy.suggestSteamClient(direct = true, failure = refused.failure))
        assertFalse(SessionTakeoverPolicy.suggestSteamClient(direct = false, failure = refused.failure))
        val next = IllegalStateException("session stopping")
        assertTrue(GuestLaunchStatus.classifyStartFailure(next) === next)
    }

    @Test
    fun takeoverCopyStaysTentative() {
        // The suggestion names the real button and promises nothing; the slow hint does not claim a game frame.
        assertTrue(HomeUiText.takeoverTrySteamClient.contains("Steam"))
        assertTrue(HomeUiText.takeoverTrySteamClient.contains("可能"))
        assertFalse(HomeUiText.takeoverTrySteamClient.contains(HomeUiText.openInSteam))
        assertFalse(HomeUiText.takeoverTrySteamClient.contains("一定"))
        assertFalse(HomeUiText.takeoverSlow.contains("首帧"))
    }

    @Test
    fun takeoverArtLooksUpSteamCoversOnlyAndNeverLeavesTheRightSideBare() {
        assertEquals("570", TakeoverArt.steamAppId("570"))
        assertEquals("570", TakeoverArt.steamAppId(" 570 "))
        assertNull(TakeoverArt.steamAppId(null))
        assertNull(TakeoverArt.steamAppId(""))
        assertNull(TakeoverArt.steamAppId("Hades"))
        assertNull(TakeoverArt.steamAppId("../570"))
        assertNull(TakeoverArt.steamAppId("1234567890123"))
        // Wide hero → right-side picture; tall cover → card over a darkened copy.
        assertEquals(TakeoverArtMode.Backdrop, TakeoverArt.mode(1920, 620, "示例游戏一"))
        assertEquals(TakeoverArtMode.Poster, TakeoverArt.mode(600, 900, "示例游戏一"))
        // No art: the home tiles' initial block, except for the generic desktop session.
        assertEquals(TakeoverArtMode.Monogram, TakeoverArt.mode(0, 0, "hades"))
        assertEquals("H", TakeoverArt.monogram("hades"))
        assertEquals(TakeoverArtMode.Plain, TakeoverArt.mode(0, 0, HomeUiText.desktopTitle))
        assertEquals(TakeoverArtMode.Plain, TakeoverArt.mode(0, 0, null))
        assertEquals(TakeoverArtMode.Plain, TakeoverArt.mode(0, 0, "…"))
        assertTrue(TakeoverArt.backdropAlpha(TakeoverArtMode.Backdrop) > TakeoverArt.backdropAlpha(TakeoverArtMode.Plain))
        assertTrue(TakeoverArt.backdropAlpha(TakeoverArtMode.Poster) < TakeoverArt.backdropAlpha(TakeoverArtMode.Plain))
    }

    @Test
    fun steamLabelFollowsLaunchMode() {
        assertEquals(HomeUiText.takeoverSteamBigPicture, SessionTakeoverPolicy.steamLaunchingLabel(null, false))
        assertEquals(HomeUiText.takeoverSteamBigPicture, SessionTakeoverPolicy.steamLaunchingLabel("", true))
        assertEquals("正在进入 Steam 大屏", SessionTakeoverPolicy.steamLaunchingLabel(null, false))
        assertEquals(HomeUiText.takeoverGame, SessionTakeoverPolicy.steamLaunchingLabel("620", false))
        assertEquals(HomeUiText.takeoverDirect, SessionTakeoverPolicy.steamLaunchingLabel("620", true))
    }

    private class FakeClock(var now: Long = 1_000L) : () -> Long {
        override fun invoke() = now
    }

    @Test
    fun reattachBeforeAnyPictureKeepsTheSteps() {
        val clock = FakeClock()
        val policy = SessionTakeoverPolicy(HomeUiText.takeoverGame, clock)
        policy.resumeExisting()
        val state = policy.observe(notPresented + "starting compositor")
        assertFalse(state.handOver)
        assertEquals(TakeoverStep.Launching, state.step)
        assertEquals(HomeUiText.takeoverGame, state.label)
        clock.now += 60_000
        assertFalse(policy.observe(notPresented + "starting compositor").handOver)
        assertTrue(policy.observe(prefix + "first_present=1 first_present_ms=9000 running frames=1").handOver)
    }

    @Test
    fun reattachWithoutPerSurfaceTokensHandsOverAsBefore() {
        val policy = SessionTakeoverPolicy(HomeUiText.takeoverGame, FakeClock())
        policy.resumeExisting()
        assertTrue(policy.observe(prefix + "first_present=1 first_present_ms=4000 running frames=900").handOver)
        // Older native without first_present: unchanged.
        policy.resumeExisting()
        assertTrue(policy.observe(prefix + "running frames=900 guest_commits=880").handOver)
    }

    @Test
    fun reattachWithPerSurfaceTokensCoversUntilTheNewSurfaceShowsAFrame() {
        val clock = FakeClock()
        val policy = SessionTakeoverPolicy(HomeUiText.takeoverGame, clock)
        assertTrue(policy.observe(prefix + "first_present=1 surface_generation=1 surface_present=1").handOver)
        policy.resumeExisting()
        val cover = policy.observe(prefix + "first_present=1 surface_generation=2 surface_present=1 running")
        assertFalse(cover.handOver)
        assertEquals(HomeUiText.takeoverReconnecting, cover.label)
        assertFalse(policy.handedOver)
        clock.now += 500
        assertTrue(policy.observe(prefix + "first_present=1 surface_generation=2 surface_present=2 running").handOver)
        assertTrue(policy.handedOver)
    }

    @Test
    fun reattachCoverNeverTrapsTheSession() {
        assertEquals(ReattachGate.Cover, SessionTakeoverPolicy.reattachGate("first_present=1 surface_generation=3 surface_present=2", 0))
        assertEquals(ReattachGate.Ready, SessionTakeoverPolicy.reattachGate(
            "first_present=1 surface_generation=3 surface_present=2", SessionTakeoverPolicy.REATTACH_COVER_MAX_MS))
        assertEquals(ReattachGate.Cover, SessionTakeoverPolicy.reattachGate(null, 100))
        assertEquals(ReattachGate.Ready, SessionTakeoverPolicy.reattachGate(null, SessionTakeoverPolicy.REATTACH_COVER_MAX_MS))
        assertEquals(ReattachGate.Steps, SessionTakeoverPolicy.reattachGate(notPresented + "starting compositor", 0))
        // The key must match whole: first_present_ms=0 is not first_present=0.
        assertEquals(ReattachGate.Ready, SessionTakeoverPolicy.reattachGate("first_present=1 first_present_ms=0", 0))
    }

    @Test
    fun reattachWaitsForANonBlackFrameOnTheNewSurface() {
        val shown = "first_present=1 surface_generation=2 surface_present=2"
        // Shown on the new Surface but black so far: keep covering, never past the cap.
        assertEquals(ReattachGate.Cover, SessionTakeoverPolicy.reattachGate("$shown content_present=0 running", 0))
        assertEquals(ReattachGate.Ready, SessionTakeoverPolicy.reattachGate(
            "$shown content_present=0 running", SessionTakeoverPolicy.REATTACH_COVER_MAX_MS))
        assertEquals(ReattachGate.Ready, SessionTakeoverPolicy.reattachGate("$shown content_present=1 running", 0))
        // Content on an older Surface does not count for the new one.
        assertEquals(ReattachGate.Cover, SessionTakeoverPolicy.reattachGate(
            "first_present=1 surface_generation=3 surface_present=2 content_present=1", 0))
        // Older native without content_present: `m >= n` alone, as before.
        assertEquals(ReattachGate.Ready, SessionTakeoverPolicy.reattachGate(shown, 0))
        // Full native line: launch tokens, then surface tokens, then free-form status.
        assertEquals(ReattachGate.Ready, SessionTakeoverPolicy.reattachGate(
            "id=7 route=Local state=Running fallback=None first_present=1 first_present_ms=850 " +
                "surface_generation=4 surface_present=4 content_present=1 running frames=9", 0))
    }

    @Test
    fun contentTokenOnlyGatesAReattachNotTheFirstHandover() {
        val black = "id=7 route=Local state=Running fallback=None first_present=1 first_present_ms=850 " +
            "surface_generation=1 surface_present=1 content_present=0 running"
        // First launch (game or desktop session): first_present=1 hands over, content_present is not read.
        assertTrue(SessionTakeoverPolicy(HomeUiText.takeoverDirect, FakeClock()).observe(black).handOver)
        assertTrue(DesktopTakeover.policy().observe(black).handOver)
        // Re-attach: black on the new Surface covers, then the 3 s cap uncovers.
        val clock = FakeClock()
        val policy = SessionTakeoverPolicy(HomeUiText.takeoverDirect, clock)
        policy.resumeExisting()
        assertEquals(HomeUiText.takeoverReconnecting, policy.observe(black).label)
        assertFalse(policy.handedOver)
        clock.now += SessionTakeoverPolicy.REATTACH_COVER_MAX_MS - 1
        assertFalse(policy.observe(black).handOver)
        clock.now += 1
        assertTrue(policy.observe(black).handOver)
        // Today's native (no surface tokens): a re-attach uncovers at once, as before.
        val today = SessionTakeoverPolicy(HomeUiText.takeoverDirect, FakeClock())
        today.resumeExisting()
        assertTrue(today.observe("id=7 route=Local state=Running fallback=None first_present=1 first_present_ms=850 running").handOver)
    }

    @Test
    fun steamPresentUnavailableRecoversAHandedOverLayerWithRetryAndBack() {
        val error = "id=3 route=Local state=Running fallback=None first_present=1 first_present_ms=8000 " +
            "surface_generation=2 surface_present=4 content_present=0 session_kind=steam launch_error=" +
            GuestLaunchStatus.STEAM_PRESENT_UNAVAILABLE + " no usable Steam present"
        val expected = SessionTakeoverPolicy.sessionError(error)!!
        assertEquals(HomeUiText.takeoverSteamNoFullscreen, expected.title)
        assertEquals(HomeUiText.takeoverSteamNoFullscreen + "\n" + HomeUiText.takeoverSteamNoFullscreenBody, expected.message)
        assertEquals(SessionRecovery.Retry, expected.recovery)
        // Never the 「在 Steam 中启动」 offer: this is the Steam session itself.
        assertFalse(SessionTakeoverPolicy.suggestSteamClient(true, GuestLaunchStatus.failure(error)))

        // Handed over: a tiny Steam window set first_present=1, then the watchdog ended the session.
        val handed = SessionTakeoverPolicy(HomeUiText.takeoverSteamBigPicture, FakeClock())
        assertTrue(handed.observe("id=3 route=Local state=Running fallback=None first_present=1 first_present_ms=8000 running").handOver)
        assertTrue(handed.handedOver)
        val covered = handed.observe(error)
        assertFalse(covered.handOver)
        assertFalse(handed.handedOver)
        assertEquals(expected.message, covered.label)

        // Not handed over yet (still launching): the same error, still covered.
        val launching = SessionTakeoverPolicy(HomeUiText.takeoverSteamBigPicture, FakeClock())
        assertFalse(launching.observe(notPresented + "starting compositor").handOver)
        val shown = launching.observe(notPresented.replace("first_present=0 ", "first_present=0 launch_error=" +
            GuestLaunchStatus.STEAM_PRESENT_UNAVAILABLE + " ") + "no usable Steam present")
        assertFalse(shown.handOver)
        assertEquals(expected.message, shown.label)

        // Re-attached session: the error also wins over the reconnect cover.
        val resumed = SessionTakeoverPolicy(HomeUiText.takeoverSteamBigPicture, FakeClock())
        resumed.resumeExisting()
        assertEquals(expected.message, resumed.observe(error).label)

        // Other failures are not in-session errors (they keep the start-failure path).
        assertNull(SessionTakeoverPolicy.sessionError("first_present=0 launch_error=no_first_present starting"))
        assertNull(SessionTakeoverPolicy.sessionError(null))
    }

    @Test
    fun titleShadowedExplainsTheHiddenExternalCopy() {
        val expected = TakeoverError(HomeUiText.takeoverTitleShadowed, HomeUiText.takeoverTitleShadowedBody)
        // Refused start (how native reports it today): the parsed start failure maps to it.
        val refused = GuestLaunchStatus.parseStartFailure("launch_error=" + TitleShadowing.LAUNCH_ERROR + " Hades 在内部游戏库里也有一份")
        assertEquals(expected, TakeoverError.specific(refused))
        assertFalse(SessionTakeoverPolicy.suggestSteamClient(true, refused))
        // Same code on a status line: the layer covers with the same explanation.
        val status = "id=4 route=Local state=Running fallback=None first_present=0 launch_error=" + TitleShadowing.LAUNCH_ERROR + " refused"
        assertEquals(expected, SessionTakeoverPolicy.sessionError(status))
        val policy = SessionTakeoverPolicy(HomeUiText.takeoverDirect, FakeClock())
        val state = policy.observe(status)
        assertFalse(state.handOver)
        assertEquals(expected.message, state.label)
        // Not the generic title text; other refusals keep the generic start-failure path.
        assertTrue(expected.message.contains("内部"))
        assertNull(TakeoverError.specific(GuestLaunchStatus.parseStartFailure("launch_error=anti_cheat x")))
        assertNull(TakeoverError.specific(null))
    }

    @Test
    fun steamWaitsForAUsablePresentWhenNativeSaysSo() {
        val small = notPresented.replace("first_present=0", "first_present=1 first_present_ms=8000") + "usable_present=0 running"
        val full = small.replace("usable_present=0", "usable_present=1")
        val today = notPresented.replace("first_present=0", "first_present=1 first_present_ms=8000") + "running"
        // Read through GuestLaunchStatus.usablePresent (the policy's own parser is gone).
        assertEquals(false, GuestLaunchStatus.usablePresent(small))
        assertEquals(true, GuestLaunchStatus.usablePresent(full))
        assertNull(GuestLaunchStatus.usablePresent(today))

        // Steam: small windows only keep the launching step; the full-screen picture hands over.
        val steam = SessionTakeoverPolicy(HomeUiText.takeoverSteamBigPicture, FakeClock(), waitsForUsablePresent = true)
        val waiting = steam.observe(small)
        assertFalse(waiting.handOver)
        assertEquals(TakeoverStep.Launching, waiting.step)
        assertEquals(HomeUiText.takeoverSteamBigPicture, waiting.label)
        assertTrue(steam.observe(full).handOver)
        // Once handed over it stays handed over (no flicker back); only a session error re-covers.
        assertTrue(steam.observe(small).handOver)

        // Today's native (no token): hands over on first_present=1 as before.
        assertTrue(SessionTakeoverPolicy(HomeUiText.takeoverSteamBigPicture, FakeClock(), waitsForUsablePresent = true).observe(today).handOver)
        // Other session types ignore the token.
        assertTrue(SessionTakeoverPolicy(HomeUiText.takeoverDisplay, FakeClock()).observe(small).handOver)
    }

    @Test
    fun theFinalStatusIsReadAfterTheHandleIsGoneButNotAfterOurOwnEnd() {
        // The service let the handle go (watchdog end / crash); lastStatus() still has the final line.
        val final = prefix + "first_present=1 launch_error=" + GuestLaunchStatus.STEAM_CLIENT_CRASHED + " exit_signal=11 x"
        var reads = 0
        val lastStatus = { reads++; final }
        val read = SessionTakeoverPolicy.pollStatus(endRequested = false, lastStatus = lastStatus)
        assertEquals(final, read)
        assertEquals(HomeUiText.takeoverSteamCrashed, SessionTakeoverPolicy.sessionError(read)!!.title)
        // k50 the same way.
        val k50 = prefix + "first_present=1 launch_error=" + GuestLaunchStatus.STEAM_PRESENT_UNAVAILABLE + " x"
        assertEquals(HomeUiText.takeoverSteamNoFullscreen, SessionTakeoverPolicy.sessionError(SessionTakeoverPolicy.pollStatus(false) { k50 })!!.title)
        // After this Activity asked for the end: nothing is read, nothing is shown.
        assertNull(SessionTakeoverPolicy.pollStatus(endRequested = true, lastStatus = lastStatus))
        assertEquals(1, reads)
        // Before any session / after a new start lastStatus() is null: the preparing step, as before.
        assertNull(SessionTakeoverPolicy.pollStatus(false) { null })
        assertEquals(TakeoverStep.Preparing, SessionTakeoverPolicy(HomeUiText.takeoverDirect, FakeClock()).observe(null).step)
    }

    @Test
    fun endIsRequestedOnlyOnce() {
        val guard = SessionEndGuard()
        assertFalse(guard.requested)
        var ends = 0
        // Quiet desktop exit seen on two polls, then the menu and the finishing Activity: one end.
        repeat(2) { if (guard.request()) ends++ }
        if (guard.request()) ends++
        if (guard.request()) ends++
        assertEquals(1, ends)
        assertTrue(guard.requested)
    }

    @Test
    fun steamClientCrashIsPlainWordsWithRetryAndBack() {
        val status = prefix + "first_present=1 launch_error=" + GuestLaunchStatus.STEAM_CLIENT_CRASHED + " exit_signal=11 x"
        val error = SessionTakeoverPolicy.sessionError(status)!!
        assertEquals(HomeUiText.takeoverSteamCrashed, error.title)
        assertEquals(HomeUiText.takeoverSteamCrashedBody, error.body)
        assertEquals(SessionRecovery.Retry, error.recovery)
        for (banned in listOf("SIGSEGV", "SIG", "信号", "11", "段错误")) assertFalse(banned, error.message.contains(banned))
        // The signal stays readable for the log.
        assertEquals(11, GuestLaunchStatus.exitSignal(status))
        assertEquals(error, TakeoverError.launch(GuestLaunchStatus.failure(status), RepairContext()))
    }

    @Test
    fun aClassifiedFailureDescribesTheCauseWithoutRepeatingNativeDetails() {
        val failure = GuestLaunchStatus.parseStartFailure("launch_error=anti_cheat /data/private/game.exe")!!
        val shown = TakeoverError.launch(failure, RepairContext())
        assertEquals(HomeUiText.takeoverErrorTitle, shown.title)
        assertEquals(DiagnosticTriage.failure(failure).reason, shown.body)
        assertFalse(shown.message.contains(failure.detail))
        assertNull(shown.recovery)
        val unknown = TakeoverError.launch(null, RepairContext())
        assertEquals(SessionRecovery.Components, unknown.recovery)
        assertTrue(unknown.body.contains("运行环境"))
    }

    @Test
    fun aMinuteInASecondLineSaysAFirstStartCanTakeMinutes() {
        val clock = FakeClock()
        val policy = SessionTakeoverPolicy(HomeUiText.takeoverSteamBigPicture, clock)
        val launching = notPresented + "starting compositor"
        policy.observe(launching)
        clock.now += SessionTakeoverPolicy.VERY_SLOW_LAUNCH_MS - 1
        assertEquals(HomeUiText.takeoverSteamBigPicture + "\n" + HomeUiText.takeoverSlow, policy.observe(launching).label)
        clock.now += 1
        val long = policy.observe(launching)
        assertEquals(HomeUiText.takeoverSteamBigPicture + "\n" + HomeUiText.takeoverVerySlow, long.label)
        assertEquals(TakeoverStep.Launching, long.step)
        assertFalse(long.handOver)
        // Stages are ordered; 20 s first, then 60 s.
        assertTrue(SessionTakeoverPolicy.SLOW_LAUNCH_MS < SessionTakeoverPolicy.VERY_SLOW_LAUNCH_MS)
        assertEquals(HomeUiText.takeoverDirect, SessionTakeoverPolicy.launchingLabel(HomeUiText.takeoverDirect, 0))
        // The line names the existing button and says what it does to this start.
        assertTrue(HomeUiText.takeoverVerySlow.contains(HomeUiText.takeoverCancel))
        assertTrue(HomeUiText.takeoverVerySlow.contains("停止"))
        // The first present still hands over at once.
        assertTrue(policy.observe(notPresented.replace("first_present=0", "first_present=1") + "running").handOver)
    }

    @Test
    fun everyLaunchCodeHasAPlayerTitleAndBody() {
        for (code in GuestLaunchStatus.CODES) {
            val failure = GuestLaunchStatus.Failure(code, false, "private/path/$code")
            val shown = TakeoverError.launch(failure, RepairContext())
            assertTrue(code, shown.title.isNotBlank() && shown.body.isNotBlank())
            assertEquals(code, shown.title + "\n" + shown.body, shown.message)
            assertFalse(code, shown.message.contains(failure.detail))
            val known = TakeoverError.specific(failure)
            if (known == null) assertEquals(code, HomeUiText.takeoverErrorTitle, shown.title)
            else assertEquals(code, known, shown)
        }
    }

    @Test
    fun slowLaunchSaysSoAfterTheThreshold() {
        val clock = FakeClock()
        val policy = SessionTakeoverPolicy(HomeUiText.takeoverDirect, clock)
        assertEquals(HomeUiText.takeoverDirect, policy.observe(notPresented + "starting compositor").label)
        clock.now += SessionTakeoverPolicy.SLOW_LAUNCH_MS - 1
        assertEquals(HomeUiText.takeoverDirect, policy.observe(notPresented + "starting compositor").label)
        clock.now += 1
        val slow = policy.observe(notPresented + "starting compositor")
        assertEquals(HomeUiText.takeoverDirect + "\n" + HomeUiText.takeoverSlow, slow.label)
        assertFalse(slow.handOver)
        // Component steps keep their own label and percentage.
        assertEquals(HomeUiText.takeoverUnpacking, policy.observe(notPresented + "unpacking turnip 25.1 3/9 40%").label)
        assertTrue(HomeUiText.takeoverSlow.contains(HomeUiText.takeoverCancel))
    }

    @Test
    fun onlySteamAndItsInputChecksCanUseAnImportedSteamImage() {
        val imageGuests = GuestSessionType.entries.filter { it.acceptsSteamImage(direct = false) }
        assertEquals(setOf(GuestSessionType.STEAM, GuestSessionType.X11ECHO, GuestSessionType.XIMECHO), imageGuests.toSet())
        assertFalse(GuestSessionType.STEAM.acceptsSteamImage(direct = true))
        assertEquals(SessionRecovery.ImportImage, TakeoverError.missingImage.recovery)
        assertEquals(SessionRecovery.Components, TakeoverError.missingComponents.recovery)
    }

    @Test
    fun repairNeverReplacesRetryOrBackForAnExistingRuntime() {
        val game = RepairContext(game = "440", profile = "steam")
        for (context in listOf(RepairContext(), game)) {
            fun recovery(code: String) = TakeoverError.launch(
                GuestLaunchStatus.Failure(code, false, ""), context,
            ).recovery
            for (code in listOf(GuestLaunchStatus.STEAM_PRESENT_UNAVAILABLE, GuestLaunchStatus.STEAM_CLIENT_CRASHED,
                GuestLaunchStatus.GAME_VOLUME_UNAVAILABLE)) {
                assertEquals(code, SessionRecovery.Retry, recovery(code))
            }
            assertNull(recovery(TitleShadowing.LAUNCH_ERROR))
            assertNull(recovery(GuestLaunchStatus.LIBRARY_DIR_NOT_ALLOWED))
            val repair = SessionRecovery.Repair(DiagnosticTriage.launchError("wine_missing"), context)
            assertEquals(repair, recovery("wine_missing"))
            assertEquals(SessionRecovery.Components, recovery("desktop_not_installed"))
        }
        assertEquals(SelfRepairScreen.TITLE, HomeUiText.takeoverTryRepair)
        val noFrame = GuestLaunchStatus.Failure("no_first_present", false, "")
        assertEquals(SessionRecovery.Retry, TakeoverError.launch(noFrame, RepairContext()).recovery)
        assertTrue(TakeoverError.launch(noFrame, game).recovery is SessionRecovery.Repair)
    }

    @Test
    fun libraryDirNotAllowedIsCalmBackOnlyAndNamesNoPathRules() {
        // Internal guard; the copy points at re-import / share logs and never at paths.
        val error = TakeoverError.specific(
            GuestLaunchStatus.parseStartFailure("launch_error=" + GuestLaunchStatus.LIBRARY_DIR_NOT_ALLOWED + " /data/x"))!!
        assertEquals(HomeUiText.takeoverLibraryDir, error.title)
        assertEquals(HomeUiText.takeoverLibraryDirBody, error.body)
        assertNull(error.recovery)
        assertFalse(error.steamClient)
        val text = error.title + error.body
        for (w in listOf("/", "Android", "storage", "filesDir", "白名单", "不允许", "非法", "错误", "危险")) assertFalse(w, text.contains(w))
        assertTrue(text.contains("重新导入"))
        assertTrue(text.contains("分享日志"))
        assertEquals(error, TakeoverError.launch(
            GuestLaunchStatus.parseStartFailure("launch_error=" + GuestLaunchStatus.LIBRARY_DIR_NOT_ALLOWED), RepairContext(),
        ))
    }

    @Test
    fun gameVolumeUnavailableExplainsTheCardAndOffersRetry() {
        // The game lives on an SD card that is not mounted now; after plugging it back the same launch works.
        // Usually a refused start; the same text if the session status reports it.
        val error = TakeoverError.specific(
            GuestLaunchStatus.parseStartFailure("launch_error=" + GuestLaunchStatus.GAME_VOLUME_UNAVAILABLE + " /storage/1234-ABCD"))!!
        val status = prefix + "first_present=0 launch_error=" + GuestLaunchStatus.GAME_VOLUME_UNAVAILABLE + " detail"
        assertEquals(error, SessionTakeoverPolicy.sessionError(status))
        assertEquals(HomeUiText.takeoverGameVolume, error.title)
        assertEquals(HomeUiText.takeoverGameVolumeBody, error.body)
        assertEquals(SessionRecovery.Retry, error.recovery)
        assertFalse(error.steamClient)
        assertTrue(error.body.contains("SD 卡"))
    }

    @Test
    fun steamworksBridgeMissingOffersTheSteamClientAndBack() {
        // The direct-launched game exited before its first picture and ships steam_api.
        val status = prefix + "first_present=0 launch_hint=steam_api launch_error=" +
            GuestLaunchStatus.STEAMWORKS_BRIDGE_MISSING + " launch_suggest=steam_client detail"
        val error = SessionTakeoverPolicy.sessionError(status)!!
        assertEquals(HomeUiText.takeoverSteamworksBridge, error.title)
        assertEquals(HomeUiText.takeoverSteamworksBridgeBody, error.body)
        assertNull(error.recovery)
        assertTrue(error.steamClient)
        // 「在 Steam 中启动」 on a direct launch only, and 「返回」 (no retry, no components / repair).
        assertTrue(SessionTakeoverPolicy.suggestSteamClient(true, GuestLaunchStatus.failure(status)))
        assertFalse(SessionTakeoverPolicy.suggestSteamClient(false, GuestLaunchStatus.failure(status)))
        // The same copy when it arrives as a refused start.
        val start = GuestLaunchStatus.parseStartFailure(
            "launch_error=" + GuestLaunchStatus.STEAMWORKS_BRIDGE_MISSING + " launch_suggest=steam_client detail")
        assertEquals(error, TakeoverError.specific(start))
        assertEquals(error, TakeoverError.launch(start, RepairContext()))
        // It ran and exited without a picture: never worded as a refusal or 「无法启动」.
        for (w in listOf("拒绝", "无法启动", "不支持", "启动前")) assertFalse(w, error.message.contains(w))
        assertTrue(error.body.contains("没出现画面就退出"))
        assertTrue(error.title.contains("Steam") && error.title.contains("可能"))
        assertFalse(error.message.contains(HomeUiText.openInSteam))
    }
}
