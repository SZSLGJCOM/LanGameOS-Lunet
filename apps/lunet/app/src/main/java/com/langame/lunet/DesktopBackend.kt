package com.langame.lunet

import android.content.Context
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import org.json.JSONArray
import org.json.JSONObject

/** [DesktopInstall] of the Linux tab, backed by the process-wide [DesktopInstaller]. */
internal class ComponentDesktopInstall(context: Context) : DesktopInstall {
    private val app = context.applicationContext
    override fun state(): DesktopInstallState = DesktopInstaller.state(app)
    override fun start() = DesktopInstaller.start(app)
    override fun cancel() = DesktopInstaller.cancel()
    /** Stops the running step and keeps every breakpoint; the Linux tab shows 「未安装」 with 「继续安装」. */
    override fun pause() = DesktopInstaller.pause()
    /** Drops every breakpoint; the next 「安装」 starts from zero (an installed payload stays). */
    override fun discard() = DesktopInstaller.discard(app)
    override fun observe(listener: (DesktopInstallState) -> Unit): AutoCloseable = DesktopInstaller.observe(app, listener)
}

/**
 * Download and verify the `rootfsDesktop` component through
 * [ComponentManager.downloadAndInstall] (resumable part file, mirrors, retries), then the native
 * pre-unpack (`prepare` op) so the first 「进入桌面」 does not import the 1.2 GB tree. Free-space
 * refusals come from native (`space_insufficient`, [ComponentManager] sends the free bytes).
 *
 * Leaving the page pauses (no foreground service): when the last observer closes and stays
 * closed for [PAUSE_GRACE_MS], [pause] runs. [pause] and [cancel] keep every breakpoint: the
 * download part file, and the pre-unpack's journaled staging tree, which the next `prepare`
 * resumes after its complete entries (`lunet_rootfs::resume`). Only [discard] drops them. A
 * pause ends quietly in the idle state (「未安装」 with 「继续安装」), a cancel in 「已取消」.
 * The verify step (hash and move into the store) is not interruptible: a pause during it stops
 * before the pre-unpack. Work runs on the component thread, so it queues behind a
 * [ComponentSetupFlow] install and never runs beside one.
 */
internal object DesktopInstaller {
    private const val PAUSE_GRACE_MS = 3_000L
    private const val PREPARE_POLL_MS = 500L
    private const val PROGRESS_POST_MS = 250L

    private val main = Handler(Looper.getMainLooper())
    @Volatile private var current: DesktopInstallState = DesktopInstallState.NotInstalled()
    @Volatile private var running = false
    @Volatile private var cancelRequested = false
    @Volatile private var pauseRequested = false
    @Volatile private var discardRequested = false
    @Volatile private var step = DesktopInstallStep.Download
    @Volatile private var lastPost = 0L

    // Main thread only.
    private var refreshed = false
    private val watchers = LinkedHashSet<Watcher>()

    private class Watcher(val listener: (DesktopInstallState) -> Unit) {
        val gate = OncePerInterval()
        var pending = false
        var closed = false
    }

    fun state(context: Context): DesktopInstallState {
        if (!refreshed) refresh(context)
        return current
    }

    fun observe(context: Context, listener: (DesktopInstallState) -> Unit): AutoCloseable {
        val watcher = Watcher(listener)
        main.post {
            watchers += watcher
            if (!refreshed) refresh(context)
        }
        return AutoCloseable { main.post { close(watcher) } }
    }

    fun start(context: Context) {
        if (running) return
        val bundled = (current as? DesktopInstallState.NotInstalled)?.bundled == true
        running = true
        cancelRequested = false
        pauseRequested = false
        discardRequested = false
        step = DesktopInstallStep.Download
        publish(DesktopInstallState.Installing(DesktopInstallStep.Download, bundled = bundled))
        ComponentManager.submit({ install(context, bundled) }) { result ->
            if (discardRequested) {
                discardRequested = false
                runCatching { ComponentManager.desktopDiscard(context) }
            }
            // Component thread: a paused install reports the resumable idle state.
            val end = result.getOrElse { failure ->
                if (pauseRequested) runCatching { idle(context) }.getOrDefault(DesktopInstallState.NotInstalled())
                else failureState(failure)
            }
            running = false
            publish(end)
        }
    }

    /** Stops the running step; breakpoints stay and the state becomes 「已取消」 (resumable). */
    fun cancel() = stop(pause = false)

    /** Stops the running step; breakpoints stay and the state goes back to the idle one (「继续安装」). */
    fun pause() = stop(pause = true)

    /**
     * Drops every breakpoint (download part files, the paused unpack) and goes back to 「未安装」
     * from zero. A running install is paused first; the discard follows once it stopped.
     */
    fun discard(context: Context) {
        if (running) {
            discardRequested = true
            pause()
            return
        }
        ComponentManager.submit({
            ComponentManager.desktopDiscard(context)
            idle(context)
        }) { result -> result.getOrNull()?.let { if (!running) publish(it) } }
    }

    private fun stop(pause: Boolean) {
        if (!running) return
        pauseRequested = pause
        cancelRequested = true
        // Download: the transfer loop sees the flag; pre-unpack: [install]'s poll loop cancels.
        if (step == DesktopInstallStep.Download) ComponentManager.cancel()
    }

    private fun close(watcher: Watcher) {
        watcher.closed = true
        watchers -= watcher
        if (watchers.isEmpty() && running) {
            main.postDelayed({ if (watchers.isEmpty()) pause() }, PAUSE_GRACE_MS)
        }
    }

    fun refresh(context: Context) {
        refreshed = true
        if (running) return
        val app = context.applicationContext
        ComponentManager.submit({ idle(app) }) { result ->
            if (!running) publish(result.getOrElse {
                // A missing native runtime cannot be repaired by picking a catalog.
                android.util.Log.w("DesktopInstaller", "Desktop status unavailable (${it.javaClass.simpleName})")
                if (it is UnsatisfiedLinkError) DesktopInstallState.Unsupported
                else DesktopInstallState.NeedsSetup(uiText(R.string.session_desktop_unreadable))
            })
        }
    }

    /** Component thread. */
    private fun idle(context: Context): DesktopInstallState {
        val kit = ComponentManager.desktopKit(context)
        val plan = plan(ComponentManager.desktopStatus(context, kit), kit != null)
        val prepare = if (plan.readiness == "ready" && plan.installId == null)
            prepare(ComponentManager.desktopPrepareStatus(context, kit)) else null
        return DesktopInstallModel.idle(plan, prepare)
    }

    /** Component thread: download + verify (when needed), then the pre-unpack. */
    private fun install(context: Context, bundled: Boolean): DesktopInstallState {
        val kit = ComponentManager.desktopKit(context)
        // Setup can change while queued. An automatic APK install must never switch to the network.
        if ((bundled && kit == null) || pauseRequested) return idle(context)
        var plan = plan(ComponentManager.desktopStatus(context, kit), kit != null)
        val initial = DesktopInstallModel.idle(plan, null)
        if (initial !is DesktopInstallState.NotInstalled) return initial
        if (cancelRequested) throw DownloadCancelled()
        plan.installId?.let { id ->
            ComponentManager.downloadAndInstall(context, id, desktop = kit, progress = { bytes, total ->
                publish(DesktopInstallState.Installing(DesktopInstallStep.Download, DesktopInstallModel.percent(bytes, total),
                    bytes, total, bundled = kit != null))
            }, installing = {
                step = DesktopInstallStep.Verify
                publish(DesktopInstallState.Installing(DesktopInstallStep.Verify))
            })
            plan = plan(ComponentManager.desktopStatus(context, kit), kit != null)
        }
        if (cancelRequested) throw DownloadCancelled()
        step = DesktopInstallStep.Prepare
        var reply = prepare(ComponentManager.desktopPrepare(context, kit))
        var cancelSent = false
        while (reply.state == "running") {
            if (cancelRequested && !cancelSent) {
                ComponentManager.desktopPrepareCancel(context, kit)
                cancelSent = true
            }
            publish(DesktopInstallState.Installing(DesktopInstallStep.Prepare, reply.percent))
            Thread.sleep(PREPARE_POLL_MS)
            reply = prepare(ComponentManager.desktopPrepareStatus(context, kit))
        }
        return when (reply.state) {
            "done" -> DesktopInstallModel.idle(plan, reply)
            "cancelled" -> throw DownloadCancelled()
            else -> throw DesktopPrepareFailed(reply.code, uiText(R.string.session_extract_failed, reply.state))
        }
    }

    private fun failureState(failure: Throwable): DesktopInstallState.Failed {
        val result = DesktopInstallModel.failure(
            step,
            cancelled = failure is DownloadCancelled,
            message = failure.message,
            prepareCode = (failure as? DesktopPrepareFailed)?.code,
            bundled = (current as? DesktopInstallState.Installing)?.bundled == true,
        )
        if (failure !is DownloadCancelled) {
            android.util.Log.w("DesktopInstaller", "Desktop $step failed: ${result.failure.code} (${failure.javaClass.simpleName})")
        }
        return result
    }

    /** Any thread. Progress of one step posts at most every [PROGRESS_POST_MS]; other changes post at once. */
    private fun publish(state: DesktopInstallState) {
        val previous = current
        current = state
        val now = SystemClock.uptimeMillis()
        val progressOnly = state is DesktopInstallState.Installing && previous is DesktopInstallState.Installing && state.step == previous.step
        if (progressOnly && now - lastPost < PROGRESS_POST_MS) return
        lastPost = now
        main.post { watchers.toList().forEach(::deliver) }
    }

    /** Main thread: at most one call per second per listener, always with the latest state. */
    private fun deliver(watcher: Watcher) {
        if (watcher.closed) return
        val now = SystemClock.uptimeMillis()
        val delay = watcher.gate.delayAt(now)
        if (delay == 0L) {
            watcher.gate.delivered(now)
            watcher.listener(current)
        } else if (!watcher.pending) {
            watcher.pending = true
            main.postDelayed({
                watcher.pending = false
                deliver(watcher)
            }, delay)
        }
    }

    private fun prepare(reply: JSONObject) = DesktopPrepare(
        reply.optString("state", "idle"),
        if (reply.isNull("percent")) null else reply.optInt("percent"),
        reply.optString("code").takeIf { it.isNotEmpty() },
        reply.optLong("resumeBytes", 0),
    )

    private fun plan(status: JSONObject, bundled: Boolean): DesktopPlan {
        val setup = status.optJSONObject("setup")?.optJSONObject(PROFILE)
        val entry = setup?.optJSONArray("install")?.optJSONObject(0)
        return DesktopPlan(
            bundled = bundled,
            readiness = status.optJSONObject("profiles")?.optString(PROFILE)?.takeIf { it.isNotEmpty() },
            installId = entry?.optString("id")?.takeIf { it.isNotEmpty() },
            downloadBytes = setup?.optLong("downloadBytes") ?: 0,
            downloadedBytes = entry?.optLong("downloaded") ?: 0,
            installBytes = entry?.optLong("installBytes")?.takeIf { it > 0 },
            blocked = setup?.optJSONArray("blocked")?.optJSONObject(0)?.optString("reason"),
            version = activeVersion(status.optJSONArray("slots")),
            discarded = status.optBoolean("desktopDiscarded", false),
        )
    }

    private fun activeVersion(slots: JSONArray?): String? {
        if (slots == null) return null
        for (i in 0 until slots.length()) {
            val slot = slots.optJSONObject(i) ?: continue
            if (slot.optString("slot") != SLOT) continue
            val active = slot.optString("active").takeIf { it.isNotEmpty() && !slot.isNull("active") } ?: return null
            val candidates = slot.optJSONArray("candidates") ?: return null
            for (j in 0 until candidates.length()) {
                val candidate = candidates.optJSONObject(j) ?: continue
                if (candidate.optString("id") == active) return candidate.optString("version").takeIf { it.isNotEmpty() }
            }
        }
        return null
    }

    /** Rust readiness profile and slot of the desktop (`SetupProfile::Desktop`, `Slot::RootfsDesktop`). */
    private const val PROFILE = "desktop"
    private const val SLOT = "rootfsDesktop"
}
