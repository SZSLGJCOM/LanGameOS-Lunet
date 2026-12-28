package com.langame.lunet

/** Everything the hero needs to know before it may play a trailer (read by the view, decided here). */
internal data class HeroVideoConditions(
    /** `NET_CAPABILITY_NOT_METERED` on the active network. */
    val unmetered: Boolean,
    /** `PowerManager.isPowerSaveMode`. */
    val powerSave: Boolean,
    /** `ActivityManager.isLowRamDevice` or a recent [MemoryTrim.RunningLow] signal. */
    val lowMemory: Boolean,
    /** `Settings.Global.ANIMATOR_DURATION_SCALE`; 0 means the player turned animations off. */
    val animatorScale: Float,
    /** `LinuxSessionService.currentHandle() != 0`, or the takeover layer is up. */
    val sessionRunning: Boolean,
    /** Home activity resumed and the home tab selected. */
    val homeForeground: Boolean,
    /** The hero is on screen (not covered by a sheet or scrolled away). */
    val heroVisible: Boolean,
    val trailer: SteamTrailer?,
    /** This card's trailer played to the end in this run, or failed in this run ([HeroVideoPlays.block]). */
    val alreadyPlayed: Boolean,
)

/** First reason the hero shows its still image instead of a trailer. */
internal enum class HeroVideoBlock {
    Metered, PowerSave, LowMemory, AnimationsOff, SessionRunning, NotForeground, HeroHidden, NoTrailer, AlreadyPlayed,
    /** The trailer failed to play in this run; not retried until the app starts again. */
    FailedThisRun,
}

/** Why a playing (or loading) trailer stops. Every stop is `MediaPlayer.stop()` + `release()`. */
internal enum class HeroVideoStop {
    Launch, Takeover, Pause, TabChanged, SelectionChanged, LowMemory, NetworkMetered,
    /** The default network went away while loading or playing. */
    NetworkLost,
    Ended, Error,
}

/** Trailer playback limits based on the current [HeroVideoConditions]. */
internal object HeroVideoPolicy {
    /** Fade back to the still this long before the trailer ends (`VIDEO_END_FADE_LEAD`). */
    const val END_FADE_LEAD_MS = 1_600L
    /** Still → video crossfade (`IMAGE_TO_VIDEO`). */
    const val IMAGE_TO_VIDEO_MS = 820L
    /** Video → still fade (`VIDEO_TO_IMAGE`). */
    const val VIDEO_TO_IMAGE_MS = 1_200L
    /** Selection must rest this long before a trailer is looked up / prepared. */
    const val SELECTION_SETTLE_MS = 420L

    fun block(c: HeroVideoConditions): HeroVideoBlock? = networkBlock(c) ?: when {
        c.trailer == null -> HeroVideoBlock.NoTrailer
        c.alreadyPlayed -> HeroVideoBlock.AlreadyPlayed
        else -> null
    }

    fun canPlay(c: HeroVideoConditions): Boolean = block(c) == null

    /**
     * The trailer metadata request (one small JSON) is made only when playback itself could
     * follow: never on a metered network, in power save, low memory, during a session, etc.
     */
    fun lookupAllowed(c: HeroVideoConditions): Boolean = networkBlock(c) == null && !c.alreadyPlayed

    /** When the fade back to the still starts; null for an unknown duration (then fade on completion). */
    fun fadeOutAtMs(durationMs: Int): Long? =
        if (durationMs <= 0) null else (durationMs - END_FADE_LEAD_MS).coerceAtLeast(0L)

    /**
     * Only a trailer that played to the end counts as played ("只播一次" per card per app run).
     * Every interruption (launch, takeover, pause, tab or card change, network, memory) may replay
     * when the player comes back to the card.
     */
    fun countsAsPlayed(stop: HeroVideoStop): Boolean = stop == HeroVideoStop.Ended

    /** A decoder / file error: not retried in this run (no retry loop on a broken file or CDN). */
    fun skipsRetry(stop: HeroVideoStop): Boolean = stop == HeroVideoStop.Error

    private fun networkBlock(c: HeroVideoConditions): HeroVideoBlock? = when {
        !c.unmetered -> HeroVideoBlock.Metered
        c.powerSave -> HeroVideoBlock.PowerSave
        c.lowMemory -> HeroVideoBlock.LowMemory
        c.animatorScale <= 0f -> HeroVideoBlock.AnimationsOff
        c.sessionRunning -> HeroVideoBlock.SessionRunning
        !c.homeForeground -> HeroVideoBlock.NotForeground
        !c.heroVisible -> HeroVideoBlock.HeroHidden
        else -> null
    }
}

/** Cards whose trailer played to the end, or failed, in this app run (keys of [WallCard]). Main thread only. */
internal class HeroVideoPlays {
    companion object {
        /** Card keys only: survives home/Activity recreation, never retains a view or decoder. */
        val process = HeroVideoPlays()
    }

    private val played = HashSet<String>()
    private val failed = HashSet<String>()

    fun wasPlayed(key: String): Boolean = key in played

    fun failed(key: String): Boolean = key in failed

    /** Why [key] stays on its still in this run, or null when it may play. */
    fun block(key: String): HeroVideoBlock? = when (key) {
        in played -> HeroVideoBlock.AlreadyPlayed
        in failed -> HeroVideoBlock.FailedThisRun
        else -> null
    }

    fun onStop(key: String, stop: HeroVideoStop) {
        if (HeroVideoPolicy.countsAsPlayed(stop)) played += key
        if (HeroVideoPolicy.skipsRetry(stop)) failed += key
    }
}
