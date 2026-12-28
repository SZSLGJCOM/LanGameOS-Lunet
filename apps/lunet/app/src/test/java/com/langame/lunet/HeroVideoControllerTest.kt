package com.langame.lunet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class HeroVideoControllerTest {
    private class FakePlayer : HeroVideoPlayer {
        var url: String? = null
        var events: HeroVideoEvents? = null
        var started = 0
        var releases = 0
        override fun prepare(url: String, events: HeroVideoEvents) { this.url = url; this.events = events }
        override fun start() { started++ }
        override fun release() { releases++ }
    }

    private class FakeClock : HeroClock {
        var now = 0L
        val pending = mutableListOf<Pair<Long, Runnable>>()
        override fun postDelayed(delayMs: Long, task: Runnable) { pending += (now + delayMs) to task }
        override fun cancel(task: Runnable) { pending.removeAll { it.second === task } }
        fun advance(ms: Long) {
            val until = now + ms
            while (true) {
                val next = pending.filter { it.first <= until }.minByOrNull { it.first } ?: break
                pending.remove(next); now = next.first; next.second.run()
            }
            now = until
        }
    }

    private class FakeScreen : HeroVideoScreen {
        var ready = true
        val log = mutableListOf<String>()
        override fun surfaceReady() = ready
        override fun showVideo(fadeMs: Long) { log += "video:$fadeMs" }
        override fun showStill(fadeMs: Long) { log += "still:$fadeMs" }
    }

    private val mp4 = SteamTrailer("620", "81613", "https://cdn.akamai.steamstatic.com/steam/apps/81613/movie_max.mp4?t=1", TrailerFormat.Mp4, null)
    private var answer: SteamTrailer? = mp4
    private val lookups = mutableListOf<String>()
    private var deferred: (() -> Unit)? = null
    private var deferLookup = false
    private val players = mutableListOf<FakePlayer>()
    private val clock = FakeClock()
    private val screen = FakeScreen()
    private var cond = HeroVideoConditions(
        unmetered = true, powerSave = false, lowMemory = false, animatorScale = 1f, sessionRunning = false,
        homeForeground = true, heroVisible = true, trailer = null, alreadyPlayed = false,
    )
    private val c = controller(HeroVideoPlays())

    private fun controller(plays: HeroVideoPlays) = HeroVideoController(
        newPlayer = { FakePlayer().also { players += it } },
        lookup = { id, done -> lookups += id; val a = answer; if (deferLookup) deferred = { done(a) } else done(a) },
        screen = screen, conditions = { cond }, clock = clock, plays = plays,
    )

    private fun playToStart(key: String = "steam:620") {
        c.select(key, "620")
        clock.advance(HeroVideoPolicy.SELECTION_SETTLE_MS)
        players.last().events!!.onPrepared(30_000)
    }

    @Test
    fun settlesLooksUpPreparesThenStartsMutedOnceWithFades() {
        c.select("steam:620", "620")
        assertEquals(HeroVideoState.Settling, c.state)
        clock.advance(HeroVideoPolicy.SELECTION_SETTLE_MS - 1)
        assertTrue(lookups.isEmpty())
        clock.advance(1)
        assertEquals(listOf("620"), lookups)
        assertEquals(HeroVideoState.Preparing, c.state)
        assertEquals(mp4.url, players.single().url)
        players.single().events!!.onPrepared(30_000)
        assertEquals(HeroVideoState.Playing, c.state)
        assertEquals(1, players.single().started)
        assertEquals(listOf("video:${HeroVideoPolicy.IMAGE_TO_VIDEO_MS}"), screen.log)
        clock.advance(30_000 - HeroVideoPolicy.END_FADE_LEAD_MS)
        assertEquals(HeroVideoState.FadingOut, c.state)
        assertEquals("still:${HeroVideoPolicy.VIDEO_TO_IMAGE_MS}", screen.log.last())
        players.single().events!!.onCompleted()
        assertEquals(HeroVideoState.Idle, c.state)
        assertEquals(1, players.single().releases)
        // Only once: the same card again stays on its still, no lookup, no decoder.
        c.select("steam:620", "620")
        clock.advance(10_000)
        assertEquals(HeroVideoBlock.AlreadyPlayed, c.lastBlock)
        assertEquals(1, lookups.size)
        assertEquals(1, players.size)
    }

    @Test
    fun streamOnlyOrForeignUrlNeverReachesTheDecoder() {
        answer = mp4.copy(url = "https://video.akamai.steamstatic.com/store_trailers/620/81613/a/1/hls_264_master.m3u8")
        c.select("steam:620", "620"); clock.advance(1_000)
        assertTrue(players.isEmpty())
        assertEquals(HeroVideoBlock.NoTrailer, c.lastBlock)
        answer = mp4.copy(url = "https://evil.example/steam/apps/81613/movie_max.mp4")
        c.select("steam:621", "620"); clock.advance(1_000)
        assertTrue(players.isEmpty())
        answer = null
        c.select("steam:622", "620"); clock.advance(1_000)
        assertTrue(players.isEmpty())
        assertEquals(HeroVideoState.Idle, c.state)
        assertTrue(screen.log.isEmpty())
    }

    @Test
    fun blockedConditionsSkipTheLookup() {
        for (blocked in listOf(cond.copy(unmetered = false), cond.copy(powerSave = true), cond.copy(lowMemory = true),
            cond.copy(sessionRunning = true), cond.copy(homeForeground = false), cond.copy(heroVisible = false), cond.copy(animatorScale = 0f))) {
            cond = blocked
            c.select("steam:${lookups.size}-${c.lastBlock}", "620"); clock.advance(1_000)
            assertTrue(lookups.isEmpty())
            assertTrue(players.isEmpty())
            assertEquals(HeroVideoPolicy.block(blocked), c.lastBlock)
        }
        assertNull(c.key)
    }

    @Test
    fun notASteamCardStaysStill() {
        c.select("local:l1", null); clock.advance(1_000)
        assertTrue(lookups.isEmpty())
        assertEquals(HeroVideoState.Idle, c.state)
    }

    @Test
    fun selectionChangeDropsStaleWorkAndReleases() {
        c.select("steam:620", "620")
        c.select("steam:730", "730")
        clock.advance(HeroVideoPolicy.SELECTION_SETTLE_MS)
        assertEquals(listOf("730"), lookups)
        // A lookup answering after the card changed is ignored.
        deferLookup = true
        c.select("steam:440", "440"); clock.advance(HeroVideoPolicy.SELECTION_SETTLE_MS)
        val late = deferred!!
        c.select("steam:570", "570")
        late()
        assertEquals(HeroVideoState.Settling, c.state)
        assertEquals(1, players.count { it.releases == 1 }) // the 730 decoder
        deferLookup = false
        c.stop(HeroVideoStop.TabChanged)
        assertFalse(c.plays.wasPlayed("steam:730"))
        // Playing, then another card: decoder released, not counted as played.
        playToStart("steam:10")
        c.select("steam:20", "20")
        assertEquals(1, players.last { it.url != null && it.started == 1 }.releases)
        assertFalse(c.plays.wasPlayed("steam:10"))
        assertEquals("still:0", screen.log.last())
    }

    @Test
    fun everyStopReleasesExactlyOnce() {
        for (reason in HeroVideoStop.entries) {
            playToStart("steam:${reason.name}")
            val p = players.last()
            c.stop(reason)
            c.stop(reason)
            assertEquals(reason.name, 1, p.releases)
            assertEquals(HeroVideoState.Idle, c.state)
            assertEquals(HeroVideoPolicy.countsAsPlayed(reason), c.plays.wasPlayed("steam:${reason.name}"))
            assertEquals(HeroVideoPolicy.skipsRetry(reason), c.plays.failed("steam:${reason.name}"))
        }
        // Stop while preparing also releases; a late onPrepared then does nothing.
        c.select("steam:p", "620"); clock.advance(HeroVideoPolicy.SELECTION_SETTLE_MS)
        val p = players.last()
        c.stop(HeroVideoStop.Pause)
        p.events!!.onPrepared(10_000)
        assertEquals(0, p.started)
        assertEquals(1, p.releases)
    }

    @Test
    fun errorFallsBackToStillAndIsNotRetriedThisRun() {
        playToStart()
        players.single().events!!.onError()
        assertEquals(HeroVideoState.Idle, c.state)
        assertEquals("still:0", screen.log.last())
        assertEquals(1, players.single().releases)
        assertFalse(c.plays.wasPlayed("steam:620"))
        assertTrue(c.plays.failed("steam:620"))
        c.select("steam:620", "620"); clock.advance(10_000)
        assertEquals(HeroVideoBlock.FailedThisRun, c.lastBlock)
        assertEquals(1, players.size)
        assertEquals(1, lookups.size)
    }

    @Test
    fun interruptedTrailerReplaysWhenTheCardComesBack() {
        for (reason in listOf(HeroVideoStop.Launch, HeroVideoStop.Takeover, HeroVideoStop.Pause, HeroVideoStop.TabChanged,
            HeroVideoStop.SelectionChanged, HeroVideoStop.LowMemory, HeroVideoStop.NetworkMetered, HeroVideoStop.NetworkLost)) {
            val key = "steam:${reason.name}"
            playToStart(key)
            val first = players.last()
            c.stop(reason)
            assertNull(reason.name, c.plays.block(key))
            playToStart(key)
            assertTrue(reason.name, players.last() !== first)
            assertEquals(reason.name, 1, players.last().started)
            assertEquals(HeroVideoState.Playing, c.state)
            c.stop(HeroVideoStop.SelectionChanged)
        }
        // Played to the end: never again in this run.
        playToStart("steam:full")
        players.last().events!!.onCompleted()
        c.select("steam:full", "620"); clock.advance(10_000)
        assertEquals(HeroVideoBlock.AlreadyPlayed, c.lastBlock)
    }

    @Test
    fun leavingUnmeteredStopsAtOnceAndShowsTheStill() {
        playToStart()
        c.onNetwork(HeroNetwork.Unmetered)
        assertEquals(HeroVideoState.Playing, c.state)
        c.onNetwork(HeroNetwork.Metered)
        assertEquals(HeroVideoState.Idle, c.state)
        assertEquals(1, players.single().releases)
        assertEquals("still:0", screen.log.last())
        assertEquals(HeroVideoBlock.Metered, c.lastBlock)
        assertNull(c.plays.block("steam:620"))
        // Offline while the file is still opening: released, a late onPrepared does nothing.
        c.select("steam:620", "620"); clock.advance(HeroVideoPolicy.SELECTION_SETTLE_MS)
        val opening = players.last()
        c.onNetwork(HeroNetwork.Offline)
        opening.events!!.onPrepared(20_000)
        assertEquals(0, opening.started)
        assertEquals(1, opening.releases)
        // Idle: nothing to stop.
        c.onNetwork(HeroNetwork.Metered)
        assertEquals(HeroVideoState.Idle, c.state)
    }

    private class FakeNetwork : HeroNetworkSource {
        var listener: ((HeroNetwork) -> Unit)? = null
        var starts = 0
        var stops = 0
        override fun start(onChange: (HeroNetwork) -> Unit) { starts++; listener = onChange }
        override fun stop() { stops++; listener = null }
        fun send(n: HeroNetwork) = listener?.invoke(n)
    }

    @Test
    fun networkWatchForwardsOnlyRealChanges() {
        val source = FakeNetwork()
        val left = mutableListOf<HeroNetwork>()
        var back = 0
        val watch = HeroNetworkWatch(source, onLeft = { left += it }, onBack = { back++ })
        watch.start(); watch.start()
        assertEquals(1, source.starts)
        source.send(HeroNetwork.Unmetered) // baseline
        assertTrue(left.isEmpty()); assertEquals(0, back)
        source.send(HeroNetwork.Unmetered)
        source.send(HeroNetwork.Metered)
        source.send(HeroNetwork.Metered)
        source.send(HeroNetwork.Offline)
        assertEquals(listOf(HeroNetwork.Metered, HeroNetwork.Offline), left)
        source.send(HeroNetwork.Unmetered)
        assertEquals(1, back)
        val late = source.listener!!
        watch.stop(); watch.stop()
        assertEquals(1, source.stops)
        late(HeroNetwork.Metered) // after unregister: ignored
        assertEquals(2, left.size)
        // Re-attached on a metered network: the first state already blocks.
        watch.start()
        source.send(HeroNetwork.Metered)
        assertEquals(HeroNetwork.Metered, left.last())
        assertEquals(3, left.size)
        assertEquals(HeroNetwork.Offline, HeroNetwork.of(connected = false, notMetered = true))
        assertEquals(HeroNetwork.Metered, HeroNetwork.of(connected = true, notMetered = false))
        assertEquals(HeroNetwork.Unmetered, HeroNetwork.of(connected = true, notMetered = true))
    }

    @Test
    fun networkWatchStopsThePlayingTrailer() {
        val source = FakeNetwork()
        var offered = 0
        val watch = HeroNetworkWatch(source, onLeft = c::onNetwork, onBack = { offered++ })
        watch.start()
        source.send(HeroNetwork.Unmetered)
        playToStart()
        source.send(HeroNetwork.Offline)
        assertEquals(HeroVideoState.Idle, c.state)
        assertEquals(1, players.single().releases)
        source.send(HeroNetwork.Unmetered)
        assertEquals(1, offered)
    }

    @Test
    fun waitsForTheSurface() {
        screen.ready = false
        c.select("steam:620", "620"); clock.advance(HeroVideoPolicy.SELECTION_SETTLE_MS)
        assertEquals(HeroVideoState.WaitingSurface, c.state)
        assertTrue(players.isEmpty())
        screen.ready = true
        c.onSurfaceReady()
        assertEquals(HeroVideoState.Preparing, c.state)
    }

    @Test
    fun conditionsRecheckedWhenPrepared() {
        c.select("steam:620", "620"); clock.advance(HeroVideoPolicy.SELECTION_SETTLE_MS)
        cond = cond.copy(sessionRunning = true)
        players.single().events!!.onPrepared(20_000)
        assertEquals(0, players.single().started)
        assertEquals(1, players.single().releases)
        assertEquals(HeroVideoBlock.SessionRunning, c.lastBlock)
        assertTrue(screen.log.isEmpty())
    }

    @Test
    fun unknownDurationFadesOnCompletion() {
        c.select("steam:620", "620"); clock.advance(HeroVideoPolicy.SELECTION_SETTLE_MS)
        players.single().events!!.onPrepared(-1)
        assertTrue(clock.pending.isEmpty())
        players.single().events!!.onCompleted()
        assertEquals("still:${HeroVideoPolicy.VIDEO_TO_IMAGE_MS}", screen.log.last())
    }

    @Test
    fun synchronousPrepareErrorIsHandled() {
        val failing = HeroVideoController(
            newPlayer = { object : HeroVideoPlayer {
                var released = 0
                override fun prepare(url: String, events: HeroVideoEvents) = events.onError()
                override fun start() = error("must not start")
                override fun release() { released++ }
            } },
            lookup = { _, done -> done(mp4) }, screen = screen, conditions = { cond }, clock = clock,
        )
        failing.select("steam:620", "620"); clock.advance(HeroVideoPolicy.SELECTION_SETTLE_MS)
        assertEquals(HeroVideoState.Idle, failing.state)
        assertTrue(failing.plays.failed("steam:620"))
    }

    @Test
    fun completedTrailerStaysBlockedAcrossHomeControllerRecreation() {
        val first = controller(HeroVideoPlays.process)
        first.select("steam:620", "620")
        clock.advance(HeroVideoPolicy.SELECTION_SETTLE_MS)
        players.single().events!!.onPrepared(30_000)
        players.single().events!!.onCompleted()
        first.stop(HeroVideoStop.Pause)

        val recreated = controller(HeroVideoPlays.process)
        recreated.select("steam:620", "620")
        clock.advance(10_000)
        assertEquals(HeroVideoBlock.AlreadyPlayed, recreated.lastBlock)
        assertEquals(listOf("620"), lookups)
        assertEquals(1, players.size)
        assertEquals(1, players.single().releases)
    }

    @Test
    fun failedTrailerStaysBlockedAcrossHomeControllerRecreation() {
        answer = mp4.copy(appId = "730")
        val first = controller(HeroVideoPlays.process)
        first.select("steam:730", "730")
        clock.advance(HeroVideoPolicy.SELECTION_SETTLE_MS)
        players.single().events!!.onError()
        first.stop(HeroVideoStop.Pause)

        val recreated = controller(HeroVideoPlays.process)
        recreated.select("steam:730", "730")
        clock.advance(10_000)
        assertEquals(HeroVideoBlock.FailedThisRun, recreated.lastBlock)
        assertEquals(listOf("730"), lookups)
        assertEquals(1, players.size)
        assertEquals(1, players.single().releases)
    }

    @Test
    fun interruptedTrailerCanReplayAfterHomeControllerRecreation() {
        answer = mp4.copy(appId = "440")
        val first = controller(HeroVideoPlays.process)
        first.select("steam:440", "440")
        clock.advance(HeroVideoPolicy.SELECTION_SETTLE_MS)
        players.single().events!!.onPrepared(30_000)
        first.stop(HeroVideoStop.Pause)
        assertNull(HeroVideoPlays.process.block("steam:440"))

        val recreated = controller(HeroVideoPlays.process)
        recreated.select("steam:440", "440")
        clock.advance(HeroVideoPolicy.SELECTION_SETTLE_MS)
        players.last().events!!.onPrepared(30_000)
        assertEquals(listOf("440", "440"), lookups)
        assertEquals(2, players.size)
        assertEquals(1, players.first().releases)
        assertEquals(1, players.last().started)
        assertEquals(HeroVideoState.Playing, recreated.state)
        recreated.stop(HeroVideoStop.Pause)
    }

    @Test
    fun freshAppRunLedgerAllowsAnEarlierCompletedCard() {
        answer = mp4.copy(appId = "570")
        val first = controller(HeroVideoPlays.process)
        first.select("steam:570", "570")
        clock.advance(HeroVideoPolicy.SELECTION_SETTLE_MS)
        players.single().events!!.onPrepared(30_000)
        players.single().events!!.onCompleted()
        assertEquals(HeroVideoBlock.AlreadyPlayed, HeroVideoPlays.process.block("steam:570"))

        // A different process owns a fresh ledger; no production reset API is introduced.
        val newRun = controller(HeroVideoPlays())
        newRun.select("steam:570", "570")
        clock.advance(HeroVideoPolicy.SELECTION_SETTLE_MS)
        players.last().events!!.onPrepared(30_000)
        assertEquals(listOf("570", "570"), lookups)
        assertEquals(2, players.size)
        assertEquals(1, players.last().started)
        assertEquals(HeroVideoState.Playing, newRun.state)
        newRun.stop(HeroVideoStop.Pause)
    }
}
