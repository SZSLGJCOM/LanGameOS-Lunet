package com.langame.lunet

import android.media.AudioAttributes
import android.net.ConnectivityManager
import android.net.Network
import android.net.NetworkCapabilities
import android.media.MediaPlayer
import android.os.Handler
import android.view.Surface
import android.view.TextureView
import java.util.concurrent.ExecutorService
import java.util.concurrent.Executors

/**
 * [HeroVideoPlayer] on `MediaPlayer` + the hero's [TextureView]: a direct https file, muted
 * (volume 0, no audio focus), no looping, no request headers. Callbacks arrive on the main looper.
 */
internal class MediaPlayerHeroVideo(private val target: TextureView) : HeroVideoPlayer {
    private var player: MediaPlayer? = null
    private var surface: Surface? = null
    private var released = false

    override fun prepare(url: String, events: HeroVideoEvents) {
        val texture = target.surfaceTexture
        if (texture == null || released) { events.onError(); return }
        try {
            val s = Surface(texture).also { surface = it }
            val p = MediaPlayer().also { player = it }
            p.setAudioAttributes(AudioAttributes.Builder()
                .setUsage(AudioAttributes.USAGE_MEDIA)
                .setContentType(AudioAttributes.CONTENT_TYPE_MOVIE)
                .build())
            p.setVolume(0f, 0f)
            p.isLooping = false
            p.setSurface(s)
            p.setOnPreparedListener { if (!released) events.onPrepared(it.duration) }
            p.setOnCompletionListener { if (!released) events.onCompleted() }
            p.setOnErrorListener { _, _, _ -> if (!released) events.onError(); true }
            p.setDataSource(url)
            p.prepareAsync()
        } catch (_: Exception) {
            if (!released) events.onError()
        }
    }

    override fun start() {
        if (!released) runCatching { player?.start() }
    }

    override fun release() {
        released = true
        player?.let { p ->
            p.setOnPreparedListener(null)
            p.setOnCompletionListener(null)
            p.setOnErrorListener(null)
            runCatching { p.reset() }
            runCatching { p.release() }
        }
        player = null
        surface?.release()
        surface = null
    }
}

/** [HeroNetworkSource] on `registerDefaultNetworkCallback` (needs ACCESS_NETWORK_STATE, already declared). */
internal class ConnectivityHeroNetwork(private val cm: ConnectivityManager?, private val main: Handler) : HeroNetworkSource {
    private var callback: ConnectivityManager.NetworkCallback? = null

    override fun start(onChange: (HeroNetwork) -> Unit) {
        val manager = cm ?: return
        if (callback != null) return
        val cb = object : ConnectivityManager.NetworkCallback() {
            override fun onCapabilitiesChanged(network: Network, caps: NetworkCapabilities) =
                onChange(HeroNetwork.of(true, caps.hasCapability(NetworkCapabilities.NET_CAPABILITY_NOT_METERED)))
            override fun onLost(network: Network) = onChange(HeroNetwork.Offline)
            override fun onUnavailable() = onChange(HeroNetwork.Offline)
        }
        // The handler variant delivers on the main looper (API 26+; minSdk 29).
        if (runCatching { manager.registerDefaultNetworkCallback(cb, main) }.isSuccess) callback = cb
    }

    override fun stop() {
        val cb = callback ?: return
        callback = null
        runCatching { cm?.unregisterNetworkCallback(cb) }
    }
}

internal class HandlerHeroClock(private val handler: Handler) : HeroClock {
    override fun postDelayed(delayMs: Long, task: Runnable) { handler.postDelayed(task, delayMs) }
    override fun cancel(task: Runnable) = handler.removeCallbacks(task)
}

/** [SteamTrailerSource.lookup] (blocking HTTP + cache) on one shared background thread. */
internal class BackgroundTrailerLookup(private val source: SteamTrailerSource, private val main: Handler) : HeroTrailerLookup {
    override fun lookup(appId: String, done: (SteamTrailer?) -> Unit) {
        executor.execute {
            val found = runCatching { source.lookup(appId) }.getOrNull()
            main.post { done(found) }
        }
    }

    private companion object {
        val executor: ExecutorService = Executors.newSingleThreadExecutor { r -> Thread(r, "lunet-trailer").apply { isDaemon = true } }
    }
}
