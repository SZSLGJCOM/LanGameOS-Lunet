package com.langame.lunet

import android.app.Activity
import android.app.ActivityManager
import android.content.ComponentCallbacks2
import android.content.res.Configuration
import android.graphics.SurfaceTexture
import android.net.ConnectivityManager
import android.net.NetworkCapabilities
import android.os.Handler
import android.os.PowerManager
import android.os.SystemClock
import android.provider.Settings
import android.view.TextureView
import android.view.View
import android.widget.FrameLayout

internal class HomeArtwork(
    private val activity: Activity,
    main: Handler,
    private val stage: HomeStage,
    private val wallTiles: List<WallTile>,
    private val selection: () -> WallTile?,
    private val busy: () -> Boolean,
) : ComponentCallbacks2 {
    val covers = SteamCoverStore(activity)
    val localCovers = LocalCoverStore(activity)
    private var detailArt: AutoCloseable? = null
    /** Decoded local covers by game folder, so a rebuilt wall shows them at once (no fade), like Steam's cached art. */
    private val localCoverCache = object : android.util.LruCache<String, android.graphics.Bitmap>(LOCAL_COVER_CACHE_BYTES) {
        override fun sizeOf(key: String, value: android.graphics.Bitmap) = value.byteCount
    }
    private var revealedWallArt = false
    private val heroVideoView = stage.trailer
    private var lastLowMemoryAt = 0L
    private val clock = HandlerHeroClock(main)
    private val heroVideo = HeroVideoController(
        newPlayer = { MediaPlayerHeroVideo(heroVideoView) },
        lookup = BackgroundTrailerLookup(SteamTrailerSource(TrailerCache(java.io.File(activity.cacheDir, "steam-trailers"))), main),
        screen = object : HeroVideoScreen {
            override fun surfaceReady() = heroVideoView.isAvailable
            override fun showVideo(fadeMs: Long) = stage.video(true, fadeMs)
            override fun showStill(fadeMs: Long) = stage.video(false, fadeMs)
        },
        conditions = ::heroConditions,
        clock = clock,
        plays = HeroVideoPlays.process,
    )
    val prefetch = HeroArtPrefetch(clock, ::heroArtAllowed, covers::prefetchHero)
    private val heroNetwork = HeroNetworkWatch(
        ConnectivityHeroNetwork(activity.getSystemService(ConnectivityManager::class.java), main),
        onLeft = { heroVideo.onNetwork(it) },
        onBack = { resumeVideo() },
    )

    init {
        heroVideoView.surfaceTextureListener = object : TextureView.SurfaceTextureListener {
            override fun onSurfaceTextureAvailable(st: SurfaceTexture, w: Int, h: Int) = heroVideo.onSurfaceReady()
            override fun onSurfaceTextureSizeChanged(st: SurfaceTexture, w: Int, h: Int) = Unit
            override fun onSurfaceTextureDestroyed(st: SurfaceTexture): Boolean { heroVideo.stop(HeroVideoStop.Pause); return true }
            override fun onSurfaceTextureUpdated(st: SurfaceTexture) = Unit
        }
    }

    fun attach() {
        activity.registerComponentCallbacks(this)
        heroNetwork.start()
        stage.post { updatePrefetch() }
    }

    fun detach() {
        covers.cancelLoads()
        stop(HeroVideoStop.Pause)
        heroNetwork.stop()
        activity.unregisterComponentCallbacks(this)
    }

    fun clearPage() {
        heroVideo.stop(HeroVideoStop.SelectionChanged)
        covers.cancelLoads()
        localCovers.cancelEpicLoads()
        detailArt?.close()
        detailArt = null
    }

    fun stop(reason: HeroVideoStop) {
        if (reason == HeroVideoStop.Launch) prefetch.launch() else prefetch.cancel()
        heroVideo.stop(reason)
    }

    fun showHero(card: WallCard, tile: WallTile?) {
        val art = card.artworkId?.let { covers.memoryBitmap(it, SteamCoverStore.Kind.Hero) }
            ?: card.arcade?.let { tile?.preview?.artwork ?: ArcadePreviews.peek(it).landscape }
            ?: tile?.cover
            ?: card.row?.let { localCoverCache.get(localCovers.memoryKey(it)) }
        stage.game(card, art)
        heroVideo.select(card.key, card.steam?.appId)
        updatePrefetch()
    }

    private fun heroArtAllowed() =
        stage.isAttachedToWindow && stage.hasWindowFocus() && stage.windowVisibility == View.VISIBLE &&
            stage.isShown && selection() != null && !busy() && !sessionLive() && !recentlyLowOnMemory()

    private fun recentlyLowOnMemory() =
        lastLowMemoryAt != 0L && SystemClock.elapsedRealtime() - lastLowMemoryAt < LOW_MEMORY_HOLD_MS

    fun updatePrefetch() {
        val tile = selection() ?: return
        prefetch.select(tile.card.steam?.appId)
    }

    fun resumePrefetch() {
        prefetch.resume()
        updatePrefetch()
    }

    fun resumeVideo() {
        val card = selection()?.card ?: return
        heroVideo.select(card.key, card.steam?.appId)
    }

    private fun heroConditions(): HeroVideoConditions {
        val cm = activity.getSystemService(ConnectivityManager::class.java)
        val unmetered = runCatching {
            cm?.getNetworkCapabilities(cm.activeNetwork)?.hasCapability(NetworkCapabilities.NET_CAPABILITY_NOT_METERED) == true
        }.getOrDefault(false)
        val am = activity.getSystemService(ActivityManager::class.java)
        val memory = ActivityManager.MemoryInfo().also { info -> runCatching { am?.getMemoryInfo(info) } }
        val scale = runCatching {
            Settings.Global.getFloat(activity.contentResolver, Settings.Global.ANIMATOR_DURATION_SCALE, 1f)
        }.getOrDefault(1f)
        return HeroVideoConditions(
            unmetered = unmetered,
            powerSave = activity.getSystemService(PowerManager::class.java)?.isPowerSaveMode == true,
            lowMemory = am?.isLowRamDevice == true || memory.lowMemory || recentlyLowOnMemory(),
            animatorScale = scale,
            sessionRunning = sessionLive(),
            homeForeground = stage.hasWindowFocus() && stage.windowVisibility == View.VISIBLE,
            heroVisible = selection() != null && heroVideoView.isShown,
            trailer = null,
            alreadyPlayed = false,
        )
    }

    /** A single hero request drives both the rail and the panorama. Ignore stale selections. */
    fun loadWallArt(tile: WallTile, selected: Boolean) {
        val card = tile.card
        val appId = card.artworkId
        fun isCurrent() = selection() === tile
        if (card.arcade != null) {
            tile.preview?.onLoaded = { if (isCurrent()) stage.game(card, it) }
            return
        }
        if (appId == null) {
            if (tile.cover != null) return
            card.row?.let { row ->
                localArt(row) { bitmap, fade ->
                    if (tile !in wallTiles) return@localArt
                    tile.showPortrait(bitmap, fade)
                    if (isCurrent()) stage.game(card, bitmap)
                }
            }
            return
        }
        if (tile.cover == null) {
            covers.load(appId, SteamCoverStore.Kind.Portrait) { bitmap ->
                if (bitmap == null || tile !in wallTiles) return@load
                tile.showPortrait(bitmap, fade = tile.isAttachedToWindow)
                if (tile.isAttachedToWindow && isCurrent()) stage.game(card, bitmap)
            }
        }
        if (!selected) return
        covers.load(appId, SteamCoverStore.Kind.Hero) { bitmap ->
            if (bitmap != null && isCurrent()) {
                tile.showLandscape(bitmap, reveal = !revealedWallArt)
                revealedWallArt = true
                stage.game(card, bitmap)
            }
        }
    }

    private fun localArt(row: TitleRow, show: (android.graphics.Bitmap, Boolean) -> Unit) {
        val key = localCovers.memoryKey(row)
        localCoverCache.get(key)?.let { show(it, false); return }
        localCovers.load(row) { bitmap, cacheable ->
            if (bitmap == null || !stage.isAttachedToWindow) return@load
            if (cacheable) localCoverCache.put(key, bitmap)
            show(bitmap, true)
        }
    }

    fun loadDetails(card: WallCard, details: GameDetailsView, content: FrameLayout) {
        fun showArt(bitmap: android.graphics.Bitmap?) {
            if (details.parent !== content) return
            stage.game(card, bitmap, usePortrait = false)
            details.showCover(bitmap?.takeIf { it.width <= it.height })
        }
        card.arcade?.let { arcadeGame ->
            detailArt = ArcadePreviews.load(activity, arcadeGame) { art ->
                if (details.parent !== content) return@load
                stage.game(card, art.landscape, usePortrait = false)
                details.showCover(art.portrait?.takeIf { it.width <= it.height })
            }
            return
        }
        val game = card.steam
        if (game != null) {
            val hero = covers.memoryBitmap(game.appId, SteamCoverStore.Kind.Hero)
            showArt(hero ?: covers.memoryBitmap(game.appId, SteamCoverStore.Kind.Portrait))
            if (hero == null) covers.load(game.appId, SteamCoverStore.Kind.Hero) { bitmap ->
                if (bitmap != null) showArt(bitmap)
                else if (details.parent === content) covers.load(game.appId, SteamCoverStore.Kind.Portrait, ::showArt)
            }
        } else card.row?.let { row ->
            showArt(localCoverCache.get(localCovers.memoryKey(row)))
            localArt(row) { bitmap, _ -> showArt(bitmap) }
        }
    }

    fun loadLibraryArt(tile: HomeTile) {
        tile.card.artworkId?.let { appId ->
            covers.load(appId, SteamCoverStore.Kind.Portrait) { bitmap ->
                if (bitmap != null && tile.isAttachedToWindow) tile.cover(bitmap)
            }
        }
        tile.card.row?.let { row ->
            localArt(row) { bitmap, _ -> if (tile.isAttachedToWindow) tile.cover(bitmap) }
        }
    }

    override fun onTrimMemory(level: Int) {
        val trim = MemoryTrim.from(level)
        if (trim != MemoryTrim.Ignore) releaseMemory(trim)
    }

    override fun onConfigurationChanged(newConfig: Configuration) = Unit

    @Deprecated("Deprecated in Java")
    override fun onLowMemory() = releaseMemory(MemoryTrim.RunningLow)

    private fun releaseMemory(trim: MemoryTrim) {
        val low = trim == MemoryTrim.RunningLow
        if (low) lastLowMemoryAt = SystemClock.elapsedRealtime()
        stop(if (low) HeroVideoStop.LowMemory else HeroVideoStop.Pause)
        localCoverCache.evictAll()
        ArcadePreviews.trimMemory()
        covers.trimMemory()
        stage.trimMemory()
    }

    fun close() {
        detailArt?.close()
        detailArt = null
        covers.shutdown()
        localCovers.shutdown()
    }

    private companion object {
        const val LOW_MEMORY_HOLD_MS = 120_000L
        /** Memory for decoded local covers (≈ a dozen 600×900 cards). */
        const val LOCAL_COVER_CACHE_BYTES = 24 * 1024 * 1024
    }
}
