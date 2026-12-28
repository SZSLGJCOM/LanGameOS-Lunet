package com.langame.lunet

/** One decoder for one trailer. Replaceable ([MediaPlayerHeroVideo] on device, fakes in tests). */
internal interface HeroVideoPlayer {
    /** Starts async preparation of a direct file; results come through [events] on the main thread. */
    fun prepare(url: String, events: HeroVideoEvents)
    fun start()
    /** Stops and frees the decoder and its surface. Safe to call more than once. */
    fun release()
}

internal interface HeroVideoEvents {
    fun onPrepared(durationMs: Int)
    fun onCompleted()
    fun onError()
}

/** The hero's video layer: a surface over the still image. */
internal interface HeroVideoScreen {
    fun surfaceReady(): Boolean
    /** Fade the video layer in over the still. */
    fun showVideo(fadeMs: Long)
    /** Fade the video layer out (0: at once), leaving the still. */
    fun showStill(fadeMs: Long)
}

/** Trailer lookup off the main thread; [done] runs on the main thread. */
internal fun interface HeroTrailerLookup {
    fun lookup(appId: String, done: (SteamTrailer?) -> Unit)
}

/** Main-thread delayed tasks. */
internal interface HeroClock {
    fun postDelayed(delayMs: Long, task: Runnable)
    fun cancel(task: Runnable)
}

/** The default network as the hero sees it. */
internal enum class HeroNetwork {
    Unmetered, Metered, Offline;

    companion object {
        /** From `ConnectivityManager` default-network callbacks: lost → Offline, else by `NET_CAPABILITY_NOT_METERED`. */
        fun of(connected: Boolean, notMetered: Boolean): HeroNetwork = when {
            !connected -> Offline
            notMetered -> Unmetered
            else -> Metered
        }
    }
}

/** Default-network changes, replaceable ([ConnectivityHeroNetwork] on device, fakes in tests). */
internal interface HeroNetworkSource {
    /** Begin delivering changes on the main thread (the current state first, as Android does). */
    fun start(onChange: (HeroNetwork) -> Unit)
    fun stop()
}

/**
 * Network rule of the hero: leaving an unmetered network (metered or offline) stops the trailer at
 * once ([onLeft]); coming back to unmetered offers the card again ([onBack]; an interrupted
 * trailer may replay). Repeats of the same state are dropped; the first state is only a baseline
 * (plus [onLeft] when it is not unmetered). Registered while the view is attached.
 */
internal class HeroNetworkWatch(
    private val source: HeroNetworkSource,
    private val onLeft: (HeroNetwork) -> Unit,
    private val onBack: () -> Unit,
) {
    var current: HeroNetwork? = null
        private set
    var started = false
        private set

    fun start() {
        if (started) return
        started = true
        current = null
        source.start(::changed)
    }

    fun stop() {
        if (!started) return
        started = false
        current = null
        source.stop()
    }

    private fun changed(next: HeroNetwork) {
        if (!started) return
        val was = current
        if (was == next) return
        current = next
        when {
            next != HeroNetwork.Unmetered -> onLeft(next)
            was != null -> onBack()
        }
    }
}

internal enum class HeroVideoState { Idle, Settling, LookingUp, WaitingSurface, Preparing, Playing, FadingOut }

/**
 * Hero trailer state machine (plan §2.2), main thread only:
 * select → wait [HeroVideoPolicy.SELECTION_SETTLE_MS] → lookup (only when [HeroVideoPolicy.lookupAllowed])
 * → direct mp4/webm only → prepare → recheck [HeroVideoPolicy.canPlay] → start muted, fade in → fade out
 * [HeroVideoPolicy.END_FADE_LEAD_MS] before the end → release. Every stop releases the decoder;
 * a stale callback (older selection) is ignored. A card plays to the end once per app run; an
 * interrupted one may replay; an error is not retried in this run ([HeroVideoPlays]).
 */
internal class HeroVideoController(
    private val newPlayer: () -> HeroVideoPlayer,
    private val lookup: HeroTrailerLookup,
    private val screen: HeroVideoScreen,
    /** Current system state; its `trailer` / `alreadyPlayed` are filled in here. */
    private val conditions: () -> HeroVideoConditions,
    private val clock: HeroClock,
    val plays: HeroVideoPlays = HeroVideoPlays(),
) {
    var state = HeroVideoState.Idle
        private set
    /** Why the last selection stayed on its still (for logs / tests). */
    var lastBlock: HeroVideoBlock? = null
        private set
    var key: String? = null
        private set
    private var appId: String? = null
    private var trailer: SteamTrailer? = null
    private var player: HeroVideoPlayer? = null
    private var generation = 0
    private val tasks = mutableListOf<Runnable>()

    /** The hero shows [cardKey]; [steamAppId] null (not a Steam card): still only. Same card again: no-op. */
    fun select(cardKey: String?, steamAppId: String?) {
        if (cardKey == key && state != HeroVideoState.Idle) return
        stop(HeroVideoStop.SelectionChanged)
        lastBlock = null
        if (cardKey == null || steamAppId == null) return
        plays.block(cardKey)?.let { lastBlock = it; return }
        key = cardKey
        appId = steamAppId
        state = HeroVideoState.Settling
        val gen = generation
        schedule(HeroVideoPolicy.SELECTION_SETTLE_MS) { settled(gen) }
    }

    fun onSurfaceReady() {
        if (state == HeroVideoState.WaitingSurface) prepare()
    }

    /** The network left unmetered: a loading or playing trailer stops, decoder released, still shown. */
    fun onNetwork(network: HeroNetwork) {
        if (network == HeroNetwork.Unmetered || state == HeroVideoState.Idle) return
        stop(if (network == HeroNetwork.Offline) HeroVideoStop.NetworkLost else HeroVideoStop.NetworkMetered)
        lastBlock = HeroVideoBlock.Metered
    }

    /** Stops whatever runs (or waits) and releases the decoder. No-op when idle. */
    fun stop(reason: HeroVideoStop) {
        val was = state
        val card = key
        tasks.forEach(clock::cancel)
        tasks.clear()
        generation++
        val p = player
        player = null
        state = HeroVideoState.Idle
        key = null
        appId = null
        trailer = null
        p?.release()
        if (was == HeroVideoState.Playing || was == HeroVideoState.FadingOut) {
            screen.showStill(if (reason == HeroVideoStop.Ended && was == HeroVideoState.Playing) HeroVideoPolicy.VIDEO_TO_IMAGE_MS else 0L)
        }
        if (card != null && (was != HeroVideoState.Idle)) plays.onStop(card, reason)
    }

    private fun settled(gen: Int) {
        if (gen != generation || state != HeroVideoState.Settling) return
        val c = current(null)
        if (!HeroVideoPolicy.lookupAllowed(c)) return idle(HeroVideoPolicy.block(c))
        state = HeroVideoState.LookingUp
        val id = appId ?: return idle(HeroVideoBlock.NoTrailer)
        lookup.lookup(id) { found -> looked(gen, found) }
    }

    private fun looked(gen: Int, found: SteamTrailer?) {
        if (gen != generation || state != HeroVideoState.LookingUp) return
        val playable = found?.takeIf { directFile(it) }
        val block = HeroVideoPolicy.block(current(playable))
        if (block != null) return idle(block)
        trailer = playable
        if (screen.surfaceReady()) prepare() else state = HeroVideoState.WaitingSurface
    }

    private fun prepare() {
        val t = trailer ?: return idle(HeroVideoBlock.NoTrailer)
        val gen = generation
        val p = newPlayer()
        player = p
        state = HeroVideoState.Preparing
        p.prepare(t.url, object : HeroVideoEvents {
            override fun onPrepared(durationMs: Int) = prepared(gen, durationMs)
            override fun onCompleted() { if (gen == generation) stop(HeroVideoStop.Ended) }
            override fun onError() { if (gen == generation) stop(HeroVideoStop.Error) }
        })
    }

    private fun prepared(gen: Int, durationMs: Int) {
        if (gen != generation || state != HeroVideoState.Preparing) return
        // Conditions may have changed while the file was opening (network, session, sheet, …).
        HeroVideoPolicy.block(current(trailer))?.let { lastBlock = it; return stop(stopFor(it)) }
        player?.start()
        screen.showVideo(HeroVideoPolicy.IMAGE_TO_VIDEO_MS)
        state = HeroVideoState.Playing
        HeroVideoPolicy.fadeOutAtMs(durationMs)?.let { at ->
            schedule(at) {
                if (gen == generation && state == HeroVideoState.Playing) {
                    state = HeroVideoState.FadingOut
                    screen.showStill(HeroVideoPolicy.VIDEO_TO_IMAGE_MS)
                }
            }
        }
    }

    private fun idle(block: HeroVideoBlock?) {
        lastBlock = block
        stop(HeroVideoStop.SelectionChanged)
    }

    private fun current(t: SteamTrailer?): HeroVideoConditions =
        conditions().copy(trailer = t, alreadyPlayed = key?.let(plays::block) != null)

    private fun schedule(delayMs: Long, body: () -> Unit) {
        lateinit var task: Runnable
        task = Runnable { tasks.remove(task); body() }
        tasks += task
        clock.postDelayed(delayMs, task)
    }

    companion object {
        /** Defence in depth: only a direct mp4 / webm of this app's movie reaches the decoder (never HLS / DASH). */
        fun directFile(t: SteamTrailer): Boolean =
            SteamTrailers.mediaUrl(t.url, t.appId, t.movieId, t.format) == t.url

        fun stopFor(block: HeroVideoBlock): HeroVideoStop = when (block) {
            HeroVideoBlock.Metered -> HeroVideoStop.NetworkMetered
            HeroVideoBlock.LowMemory -> HeroVideoStop.LowMemory
            HeroVideoBlock.SessionRunning -> HeroVideoStop.Takeover
            else -> HeroVideoStop.Pause
        }
    }
}
