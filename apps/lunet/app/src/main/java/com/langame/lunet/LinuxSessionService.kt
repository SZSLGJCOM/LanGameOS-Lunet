package com.langame.lunet

import android.app.Application
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.Binder
import android.os.Process
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.os.SystemClock
import android.view.Surface
import java.io.File

/**
 * Owns the native guest across Activity and Surface changes. A running session
 * promotes the bound service to a media playback foreground service.
 */
class LinuxSessionService : Service() {
    inner class LocalBinder : Binder() {
        val service: LinuxSessionService get() = this@LinuxSessionService
    }

    private val binder = LocalBinder()

    /** Live session handle, or 0. */
    var handle = 0L
        private set

    /**
     * Handle this service last let go of ([stopSession], or found dead by [setSurface] /
     * [startSession]); 0 once a new session is started. [lastStatus] reads its final line.
     */
    @Volatile private var endedHandle = 0L

    /** Ends each started session's diagnostics exactly once, whichever path lets it go. */
    private val endLedger = SessionEndLedger()
    internal val gameLan = PcGameLan(this)
    private var sessionGame: String? = null
    private var mirrorAfterExit = true
    /** The same client can keep starting while its Activity is re-created. */
    internal var steamStartup: SteamStartup? = null
        private set
    private var guestDns: AutoCloseable? = null
    private var suspendTarget: SuspendedGame? = null
    private var checkpointTitle: TransferTitle? = null

    internal data class CheckpointExit(val handle: Long, val binding: GameCheckpoint.Binding)

    internal fun checkpointExit(): CheckpointExit? {
        val key = sessionGame ?: return null
        if (handle == 0L || suspendTarget == null) return null
        val binding = try {
            GameCheckpoint(noBackupFilesDir).binding(key)
        } catch (_: Exception) {
            null
        } ?: return null
        if (binding.title != checkpointTitle) return null
        return CheckpointExit(handle, binding)
    }

    override fun onCreate() {
        super.onCreate()
        liveInstance = this
    }

    override fun onBind(intent: Intent): IBinder {
        liveInstance = this
        return binder
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (intent?.action == SteamClientChannel.ACTION) {
            if (handle == 0L) stopSelfResult(startId)
            SteamClientChannel.receive(this, intent)
            return START_NOT_STICKY
        }
        if (intent?.action == LocalRuntimeState.ACTION_STOP) {
            stopSession()
            LinuxSessionActivity.finishLive()
        }
        return START_NOT_STICKY
    }

    /**
     * Starts the guest (replacing nothing if one is live) and enters the foreground. [game] also
     * selects that game's per-game configuration (`components.game`). [direct] starts the
     * game executable without opening Big Picture (see [PlaySessionNative.linuxGuestSpec]).
     */
    @Synchronized internal fun startSession(
        type: GuestSessionType,
        steamDir: File?,
        surface: Surface?,
        game: String? = null,
        direct: Boolean = false,
        title: DirectTitle? = null,
        menuOnly: Boolean = false,
        steamAction: SteamClientAction? = null,
        setupTool: SteamProtonTool? = null,
    ): Long {
        if (handle != 0L) {
            try {
                PlaySessionNative.setSurface(handle, surface)
                publishHandle(this, handle, reattaching = true)
                return handle
            } catch (_: IllegalStateException) {
                // Native is_live is false (worker finished). Do not reuse a dead handle.
                val dead = handle
                endedHandle = dead
                handle = 0L
                publishHandle(this, 0L)
                if (endLedger.end(dead)) LunetDiagnostics.sessionEnded(this, dead)
            }
        }
        GuestLocaleEnv.apply(GuestLanguage.locale(this))
        val spec = PlaySessionNative.linuxGuestSpec(
            this, type, steamDir, game = game, direct = direct, title = title,
            menuOnly = menuOnly,
            steamAction = steamAction,
        )
        endedHandle = 0L
        // Invalidate an outstanding request before any new guest can write to its prefix.
        GameCheckpoint(noBackupFilesDir).invalidateExit()
        steamStartup = if (type == GuestSessionType.STEAM && steamDir != null && !direct) {
            SteamStartup(steamDir, game?.takeUnless { it.isBlank() }, setupTool) { id ->
                try {
                    steamDir == File(filesDir, "steam") && ComponentManager.canResumeSteam(this, steamDir, id)
                } catch (_: IllegalStateException) {
                    // An unconfirmed selection must leave the current Steam session running.
                    false
                }
            }
        } else null
        try {
            if (type == GuestSessionType.STEAM || type == GuestSessionType.D3D11) {
                LaunchSaveRecovery.forGame(game, title)?.requireReady(filesDir)
            }
            guestDns = GuestDns.watch(this, steam = steamStartup != null)
            handle = PlaySessionNative.start(spec, emptyArray(), surface)
        } catch (e: IllegalStateException) {
            EpicClientAction.cleanup(this)
            steamStartup = null
            throw GuestLaunchStatus.classifyStartFailure(e)
        } finally {
            if (handle == 0L) stopGuestDns()
        }
        sessionGame = when (type) {
            GuestSessionType.STEAM -> game?.takeIf(GameSettingsScope::isSteamAppId)
            GuestSessionType.D3D11 -> title?.takeIf { it.isGame }?.settingsKey()
            else -> null
        }
        mirrorAfterExit = title?.useSaveMirror != false
        checkpointTitle = sessionGame?.let { TransferTitle.of(it, title) }
        gameLan.session(sessionGame ?: PcGameLan.STEAM_CLIENT.takeIf { type == GuestSessionType.STEAM && steamDir != null })
        suspendTarget = when (type) {
            GuestSessionType.STEAM -> SuspendedGame.steam(game, steamDir, direct)
            GuestSessionType.D3D11 -> title?.takeIf { it.epicTicket == null }?.let(SuspendedGame::title)
            else -> null
        }
        publishHandle(this, handle)
        endLedger.begin(handle)
        enterForeground()
        LunetDiagnostics.sessionStarted(this, handle, type.code)
        return handle
    }

    /** Explicit suspension or checkpoint exit creates a restart hint. Failed launches retain it. */
    internal fun markSuspendedGame(suspended: Boolean) {
        val target = suspendTarget ?: return
        try {
            if (suspended) target.save(noBackupFilesDir) else target.forget(noBackupFilesDir)
        } catch (error: java.io.IOException) {
            android.util.Log.w("LinuxSession", "Could not update suspended game", error)
        }
    }

    /** Attaches the Surface, or detaches it with null; the session keeps running. */
    fun setSurface(surface: Surface?) {
        if (handle == 0L) return
        try {
            PlaySessionNative.setSurface(handle, surface)
            if (surface != null && GuestLaunchStatus.firstPresent(lastStatus())) markSuspendedGame(false)
        } catch (_: IllegalStateException) {
            val dead = handle
            endedHandle = dead
            handle = 0L
            publishHandle(this, 0L)
            if (endLedger.end(dead)) LunetDiagnostics.sessionEnded(this, dead)
        }
    }

    override fun dump(fd: java.io.FileDescriptor, writer: java.io.PrintWriter, args: Array<out String>?) {
        if (args?.singleOrNull() != "lunet-perf") return super.dump(fd, writer, args)
        val session = handle
        if (session != 0L) RuntimePerformance.line(session, status())?.let(writer::println)
    }

    fun status(): String = if (handle != 0L) PlaySessionNative.status(handle) else SessionTakeoverPolicy.NOT_STARTED

    /**
     * Status line of the live session or, once this service let it go, of the session it last had:
     * native keeps a stopped session's final line (`launch_error=...`, `session_end=host_stop`) for
     * its handle, and a session whose guest ended by itself stays readable as it was. Null before
     * any session and after a new start. Unlike [status], readable after [stopSession].
     */
    internal fun lastStatus(): String? {
        val live = handle
        if (live != 0L) return PlaySessionNative.status(live)
        val ended = endedHandle
        return if (ended != 0L) PlaySessionNative.status(ended) else null
    }

    fun stopSession() { stopSession(null) }

    @Synchronized private fun stopSession(checkpoint: CheckpointExit?): Boolean {
        val h = handle
        if (checkpoint != null && (checkpoint.handle != h || checkpoint.binding.key != sessionGame)) return false
        val state = if (h != 0L) LocalRuntimeState.current(this) else null
        val ticket = if (checkpoint != null && state != null && state.handle == h && state.pid == Process.myPid() &&
            state.firstPresent && !state.failed && checkpointExit() == checkpoint) {
            try {
                GameCheckpoint(noBackupFilesDir).requestExit(checkpoint.binding)
            } catch (_: Exception) {
                null
            }
        } else null
        if (state?.firstPresent == true) markSuspendedGame(checkpoint != null)
        if (h != 0L) endedHandle = h
        steamStartup = null
        // Register teardown before another launch sees an idle runtime.
        if (h != 0L) PlaySessionNative.stop(h)
        handle = 0L
        publishHandle(this, 0L)
        if (checkpoint != null && (ticket == null ||
                !LocalRuntimeStateProvider.checkpointAfterExit(this, checkpoint.binding.key, ticket))) {
            Handler(Looper.getMainLooper()).post {
                android.widget.Toast.makeText(applicationContext, uiText(R.string.session_checkpoint_failed),
                    android.widget.Toast.LENGTH_LONG).show()
            }
        }
        // Surface teardown, stop and destruction can all end the same session.
        if (endLedger.end(h)) LunetDiagnostics.sessionEnded(this, h)
        stopForeground(STOP_FOREGROUND_REMOVE)
        stopSelf()
        return true
    }

    /** True while the live session is a KDE Plasma desktop (`session_kind=desktop`). */
    internal fun isDesktopSession(): Boolean =
        handle != 0L && GuestLaunchStatus.sessionKind(status()) == GuestLaunchStatus.DESKTOP_KIND

    /** Handle currently in a logout wait; 0 when idle. Main thread only, with [endDone]. */
    private var endingHandle = 0L
    private val endDone = ArrayList<(graceful: Boolean) -> Unit>()

    /**
     * I7 「退出桌面」: asks the desktop to log out, waits up to [timeoutMs] for it to end, then stops
     * the session either way. [done] runs once on the main thread: true when the desktop ended by
     * itself in time. Any other session type, or a logout native cannot deliver, is stopped at once
     * (`done(false)`). A second call for the same session joins the in-flight wait instead of
     * writing `plasma-quit` again, starting another timer, or firing [done] twice from two waits.
     * Main thread.
     */
    internal fun requestEnd(timeoutMs: Long = DesktopSessionMenu.LOGOUT_TIMEOUT_MS, done: (graceful: Boolean) -> Unit) {
        val h = handle
        val main = Handler(Looper.getMainLooper())
        val canLogout = h != 0L && isDesktopSession() && PlaySessionNative.requestLogout(h)
        when (DesktopEndRequest.action(h, endingHandle, canLogout)) {
            DesktopEndAction.StopNow -> {
                stopSession()
                main.post { done(false) }
            }
            DesktopEndAction.JoinWait -> endDone += done
            DesktopEndAction.StartWait -> {
                endingHandle = h
                endDone += done
                val deadline = SystemClock.uptimeMillis() + timeoutMs
                main.post(object : Runnable {
                    override fun run() {
                        // Someone else (the Activity's quiet end, a new session) already took the session down.
                        if (handle != h) {
                            fireEnd(false)
                            return
                        }
                        val ended = GuestLaunchStatus.sessionEnd(status()) != null
                        if (ended || SystemClock.uptimeMillis() >= deadline) {
                            stopSession()
                            fireEnd(ended)
                        } else {
                            main.postDelayed(this, END_POLL_MS)
                        }
                    }
                })
            }
        }
    }

    private fun fireEnd(graceful: Boolean) {
        endingHandle = 0L
        val cbs = ArrayList(endDone)
        endDone.clear()
        cbs.forEach { it(graceful) }
    }

    override fun onDestroy() {
        if (handle != 0L) {
            PlaySessionNative.stop(handle)
            if (endLedger.end(handle)) LunetDiagnostics.sessionEnded(this, handle)
        }
        handle = 0L
        publishHandle(this, 0L)
        if (liveInstance === this) liveInstance = null
        super.onDestroy()
    }

    private fun stopGuestDns() {
        guestDns?.close()
        guestDns = null
    }

    private fun enterForeground() {
        val manager = getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
        manager.createNotificationChannel(
            NotificationChannel(CHANNEL_ID, uiText(R.string.session_linux), NotificationManager.IMPORTANCE_LOW)
        )
        val notification = Notification.Builder(this, CHANNEL_ID)
            .setSmallIcon(android.R.drawable.ic_media_play)
            .setContentTitle(uiText(R.string.session_running))
            .setOngoing(true)
            .build()
        startForeground(NOTIFICATION_ID, notification, ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK)
    }

    companion object {
        private const val CHANNEL_ID = "lunet-linux-session"
        private const val NOTIFICATION_ID = 0x4c53
        private const val END_POLL_MS = 200L
        @Volatile internal var liveHandle: Long = 0L
        @Volatile private var liveInstance: LinuxSessionService? = null

        internal fun currentHandle(): Long = LocalRuntimeState.publishedHandle(liveHandle)

        /**
         * [DesktopSessionControl] over the live service (I7): available while a desktop session is
         * live; [DesktopSessionControl.requestEnd] is [requestEnd].
         */
        internal fun desktopControl(): DesktopSessionControl = object : DesktopSessionControl {
            override val available: Boolean get() = liveInstance?.isDesktopSession() == true
            override fun requestEnd(timeoutMs: Long, done: (graceful: Boolean) -> Unit) {
                val instance = liveInstance ?: return done(false)
                instance.requestEnd(timeoutMs, done)
            }
        }

        private fun publishHandle(service: LinuxSessionService, value: Long, reattaching: Boolean = false) {
            liveHandle = value
            if (value == 0L) {
                service.stopGuestDns()
                EpicClientAction.cleanup(service)
                service.gameLan.session(null)
                val key = service.sessionGame
                service.sessionGame = null
                service.suspendTarget = null
                service.checkpointTitle = null
                val ended = if (key != null) LocalRuntimeState.current(service) else null
                LocalRuntimeState.clear(service)
                if (service.mirrorAfterExit && key != null && ended?.firstPresent == true && !ended.failed && ended.pid == Process.myPid()) {
                    LocalRuntimeStateProvider.syncAfterExit(service, key)
                }
                return
            }
            val fresh = LocalRuntimeState.Snapshot(Application.getProcessName(), Process.myPid(), value)
            LocalRuntimeState.publish(service,
                if (reattaching) fresh.reattached(LocalRuntimeState.current(service)) else fresh)
        }

        /** Shared Activity/Service owner stop used by the engineering fixture path and home. */
        internal fun stopLive(checkpoint: CheckpointExit? = null) {
            val instance = liveInstance
            if (instance != null) {
                if (!instance.stopSession(checkpoint)) return
            } else if (checkpoint != null) {
                return
            } else if (liveHandle != 0L) {
                val h = liveHandle
                liveHandle = 0L
                PlaySessionNative.stop(h)
            } else {
                val ctx = LocalRuntimeState.boundContext() ?: return
                LocalRuntimeState.requestStop(ctx)
                LocalRuntimeState.awaitStopped(LocalRuntimeState.file(ctx))
                return
            }
            LinuxSessionActivity.finishLive()
        }
    }
}
