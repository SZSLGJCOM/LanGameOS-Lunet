package com.langame.lunet

import android.content.Context
import android.content.Intent
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.os.Process
import android.os.ResultReceiver
import android.os.SystemClock
import java.io.File
import java.nio.file.FileAlreadyExistsException
import java.nio.file.Files
import java.nio.file.LinkOption.NOFOLLOW_LINKS

/** Talk only to a matching live client in our private runtime service. No game is stopped. */
internal object SteamClientChannel {
    const val ACTION = "com.langame.lunet.action.STEAM_CLIENT"
    private const val WINDOW_MS = 4000L
    enum class Result { Queued, OtherSession, NotReady }

    fun request(context: Context, command: SteamClientAction, dir: String?, done: (Result) -> Unit) {
        val session = LocalRuntimeState.current(context)
        if (session == null || !session.isLive(LocalRuntimeState::pidAlive)) return done(Result.OtherSession)
        val main = Handler(Looper.getMainLooper())
        var pending = true
        fun finish(result: Result) {
            if (!pending) return
            pending = false
            done(result)
        }
        val reply = object : ResultReceiver(main) {
            override fun onReceiveResult(code: Int, data: Bundle?) =
                finish(Result.entries.getOrNull(code) ?: Result.NotReady)
        }
        val request = Intent(context, LinuxSessionService::class.java).setAction(ACTION)
            .putExtra("handle", session.handle).putExtra("pid", session.pid)
            .putExtra("expires", SystemClock.elapsedRealtime() + WINDOW_MS)
            .putExtra("dir", dir).putExtra("command", command.extra).putExtra("reply", reply)
        try {
            if (context.startService(request) == null) return finish(Result.NotReady)
        } catch (_: IllegalStateException) {
            return finish(Result.NotReady)
        }
        main.postDelayed({ finish(Result.NotReady) }, WINDOW_MS)
    }

    @Suppress("DEPRECATION")
    fun receive(service: LinuxSessionService, request: Intent) {
        val reply = request.getParcelableExtra<ResultReceiver>("reply") ?: return
        val action = SteamClientAction.parse(request.getStringExtra("command")) ?: return
        val target = request.getLongExtra("handle", 0L)
        val expires = request.getLongExtra("expires", 0L)
        val pid = request.getIntExtra("pid", 0)
        val selected = request.getStringExtra("dir")
        ComponentManager.submit({
            val dir = selected?.let(::File) ?: GuestRuntimeFiles.defaultSteamDir(service)
            synchronized(service) {
                when {
                    pid != Process.myPid() || target == 0L || target != service.handle ||
                        dir == null || dir != service.steamStartup?.clientDir -> Result.OtherSession
                    SystemClock.elapsedRealtime() >= expires -> Result.NotReady
                    enqueue(File(service.filesDir, "guest/run"), action) -> Result.Queued
                    else -> Result.NotReady
                }
            }
        }) { reply.send(it.getOrDefault(Result.NotReady).ordinal, null) }
    }

    /** Publish a complete command without clobbering one the guest has not picked up yet. */
    fun enqueue(dir: File, action: SteamClientAction): Boolean {
        val uri = when (action) {
            is SteamClientAction.Install -> "steam://install/${action.appId}"
            is SteamClientAction.ControllerConfig -> "steam://${action.extra}"
            SteamClientAction.Downloads -> "steam://open/downloads"
        }
        return publish(dir, uri)
    }

    /** Only the in-process, session-bound Proton install watcher can request a game here. */
    fun launchInstalled(dir: File, game: String): Boolean =
        SteamClientAction.validAppId(game) && publish(dir, "steam://rungameid/$game")

    private fun publish(dir: File, uri: String): Boolean {
        if (!Files.isDirectory(dir.parentFile?.toPath() ?: return false, NOFOLLOW_LINKS) ||
            !Files.isDirectory(dir.toPath(), NOFOLLOW_LINKS) ||
            !Files.isRegularFile(dir.resolve("steam-open.ready").toPath(), NOFOLLOW_LINKS)) return false
        return try {
            val incoming = Files.createTempFile(dir.toPath(), ".steam-", ".tmp")
            try {
                Files.write(incoming, "$uri\n".toByteArray())
                // Same directory, no REPLACE_EXISTING. The service serializes producers and
                // the guest publishes its ready marker only after finishing any initial write.
                Files.move(incoming, dir.resolve("steam-open.uri").toPath())
                true
            } finally {
                Files.deleteIfExists(incoming)
            }
        } catch (_: FileAlreadyExistsException) {
            false
        }
    }
}
