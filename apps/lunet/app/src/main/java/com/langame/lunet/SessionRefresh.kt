package com.langame.lunet

import android.app.Activity
import android.database.ContentObserver
import android.hardware.display.DisplayManager
import android.os.Build
import android.os.Handler
import android.provider.Settings
import android.util.Log
import android.view.Display
import android.view.Surface
import kotlin.math.abs
import kotlin.math.roundToInt

internal data class SessionMode(val id: Int, val width: Int, val height: Int, val hz: Float)

// Accommodate fractional modes such as 59.94 Hz without treating 59 Hz as a match.
private fun sameRate(a: Float, b: Float) = abs(a - b) <= b * 0.002f

internal data class RefreshVote(
    val displayId: Int,
    val mode: SessionMode?,
    val surfaceFps: Float,
    val maxHz: Float,
    val sourceFps: Float = surfaceFps,
) {
    fun fallbackRate(screen: SessionScreen?): Float {
        val observed = screen?.observedHz ?: return 0f
        return if (displayId != screen.displayId || observed < 30f) 0f else minOf(sourceFps, observed, maxHz)
    }
}

/** Source FPS belongs to the game. Only the scanout mode and the Surface vote change here. */
internal class SessionScreen(
    val displayId: Int,
    val active: SessionMode,
    supported: List<SessionMode>,
    reportedHz: Float,
    peakHz: Float?,
) {
    val observedHz = reportedHz.takeIf { it in 1f..1000f } ?: active.hz.takeIf { it in 1f..1000f }
    val observedMilliHz = observedHz?.let { (it * 1000f).roundToInt() } ?: 0
    private val peak = peakHz?.takeIf { it in 1f..1000f }?.coerceAtMost(240f) ?: 240f
    private val peakMilliHz = (peak * 1000f).roundToInt()
    private val modes = supported.filter {
        // Match the readback precision. A 120 Hz mode may be reported as 120.00001.
        it.id > 0 && it.hz.isFinite() && (it.hz * 1000f).roundToInt() in 30_000..peakMilliHz &&
            it.width > 0 && it.height > 0 &&
            it.width == active.width && it.height == active.height
    }
    val maxHz = minOf(peak, modes.maxOfOrNull { it.hz } ?: observedHz ?: 60f)

    private fun SessionMode.matches(fps: Int): Boolean {
        val scans = (hz / fps).roundToInt()
        return scans > 0 && sameRate(hz, (fps * scans).toFloat())
    }

    // Use all modes at the current resolution. A 144 Hz maximum alone does not tell
    // us whether 40 FPS can run at a stable cadence on a second 120 Hz mode.
    val batteryFps: Int = run {
        val ceiling = when {
            maxHz >= 115f -> 40
            maxHz >= 85f -> 45
            else -> 30
        }
        (ceiling downTo 30).firstOrNull { fps -> modes.any { it.matches(fps) } } ?: ceiling
    }

    fun vote(baseFps: Int, profile: AdpfProfile, generation: FrameGeneration): RefreshVote {
        if (maxHz < 30f || observedHz == null || observedHz < 30f) {
            return RefreshVote(displayId, null, 0f, maxHz)
        }
        val source = baseFps.coerceIn(AdpfThermalPolicy.MIN_FPS, AdpfThermalPolicy.MAX_FPS)
        val slots = generation.outputFps(source, maxHz.roundToInt()) / source
        for (multiple in slots downTo 1) {
            val output = source * multiple
            val preferred = AdpfThermalPolicy.preferredDisplayRefreshHz(output, profile, maxHz)
            val mode = modes.filter { it.matches(output) }.minWithOrNull(compareBy<SessionMode>(
                { abs(it.hz.roundToInt() - preferred) }, { it.id != active.id }, { it.id },
            ))
            if (mode != null) return RefreshVote(displayId, mode, output.toFloat(), maxHz, source.toFloat())
        }
        // E.g. 45 FPS on a 60/120 Hz panel. Let Android choose, clearing any stale mode ID.
        return RefreshVote(displayId, null, minOf(source.toFloat(), maxHz), maxHz)
    }
}

/** A refused mode must not cause an endless display-change/request cycle. */
internal class RefreshRequests {
    private var issued: RefreshVote? = null
    private var pending = false
    private var confirmed = false

    fun submit(vote: RefreshVote): Boolean {
        if (vote == issued) return false
        issued = vote
        pending = vote.mode != null
        confirmed = false
        return true
    }

    // Allow Android a settling interval. Once confirmed, also detect late overrides
    // such as a battery saver limit without repeatedly voting against the OS.
    fun refusedVote(screen: SessionScreen?, settled: Boolean): RefreshVote? {
        if (!confirmed && !(pending && settled)) return null
        pending = false
        val request = issued ?: return null
        val mode = request.mode ?: return null
        confirmed = screen != null && screen.displayId == request.displayId &&
            screen.active.width == mode.width && screen.active.height == mode.height &&
            sameRate(screen.active.hz, mode.hz) && screen.observedHz?.let { sameRate(it, mode.hz) } == true
        return request.takeUnless { confirmed }
    }

    fun clear() {
        issued = null
        pending = false
        confirmed = false
    }
}

/** Main-thread owner of the guest window's refresh preferences and its current Surface. */
internal class SessionRefresh(
    private val activity: Activity,
    private val ui: Handler,
    private val changed: () -> Unit,
) : DisplayManager.DisplayListener {
    private val requests = RefreshRequests()
    private var surface: Surface? = null
    private val manager = activity.getSystemService(DisplayManager::class.java)
    private val peakObserver = object : ContentObserver(ui) {
        override fun onChange(selfChange: Boolean) {
            if (listening) changed()
        }
    }
    var listening = false
        private set

    private val verify = Runnable {
        if (listening) {
            checkRequest(read(), settled = true)
            changed()
        }
    }

    private fun checkRequest(screen: SessionScreen?, settled: Boolean) {
        val refused = requests.refusedVote(screen, settled) ?: return
        Log.i(TAG, "Display mode refused, observed mHz=${screen?.observedMilliHz}")
        prefer(null)
        surface?.let { setRate(it, refused.fallbackRate(screen)) }
    }

    private fun Display.Mode.info() = SessionMode(modeId, physicalWidth, physicalHeight, refreshRate)

    @Suppress("DEPRECATION")
    fun read(): SessionScreen? = runCatching {
        val display = activity.window.decorView.display ?: activity.windowManager.defaultDisplay
        if (!display.isValid) return null
        val peak = runCatching { Settings.System.getFloat(activity.contentResolver, PEAK, 0f) }.getOrNull()
        SessionScreen(display.displayId, display.mode.info(), display.supportedModes.map { it.info() },
            display.refreshRate, peak)
    }.onFailure { Log.w(TAG, "Display unavailable", it) }.getOrNull()

    fun resume() {
        if (listening) return
        listening = true
        runCatching { manager?.registerDisplayListener(this, ui) }
            .onFailure { Log.w(TAG, "Display listener unavailable", it) }
        runCatching {
            activity.contentResolver.registerContentObserver(Settings.System.getUriFor(PEAK), false, peakObserver)
        }.onFailure { Log.w(TAG, "Refresh cap observer unavailable", it) }
    }

    override fun onDisplayChanged(displayId: Int) {
        if (listening && displayId == activity.window.decorView.display?.displayId) changed()
    }

    override fun onDisplayAdded(displayId: Int) = Unit
    override fun onDisplayRemoved(displayId: Int) {
        if (listening) changed()
    }

    fun apply(target: Surface, screen: SessionScreen, vote: RefreshVote) {
        if (!listening) return
        if (surface !== target) {
            detach()
            surface = target
        }
        if (!requests.submit(vote)) {
            checkRequest(screen, settled = false)
            return
        }
        ui.removeCallbacks(verify)
        val applied = prefer(vote.mode)
        setRate(target, if (applied) vote.surfaceFps else vote.fallbackRate(screen))
        Log.i(TAG, "Display vote id=${vote.mode?.id ?: 0} Hz=${vote.mode?.hz ?: 0f} content=${vote.surfaceFps}")
        if (vote.mode != null) {
            if (!applied) prefer(null)
            ui.postDelayed(verify, 1500L)
        }
    }

    private fun prefer(mode: SessionMode?): Boolean = runCatching {
        val attrs = activity.window.attributes
        val id = mode?.id ?: 0
        val hz = mode?.hz ?: 0f
        if (attrs.preferredDisplayModeId != id || attrs.preferredRefreshRate != hz) {
            attrs.preferredDisplayModeId = id
            attrs.preferredRefreshRate = hz
            activity.window.attributes = attrs
        }
        true
    }.onFailure { Log.w(TAG, "Window refresh request failed", it) }.getOrDefault(false)

    private fun setRate(target: Surface, fps: Float) {
        if (!target.isValid || Build.VERSION.SDK_INT < Build.VERSION_CODES.R) return
        runCatching {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                target.setFrameRate(fps, Surface.FRAME_RATE_COMPATIBILITY_FIXED_SOURCE,
                    Surface.CHANGE_FRAME_RATE_ONLY_IF_SEAMLESS)
            } else {
                target.setFrameRate(fps, Surface.FRAME_RATE_COMPATIBILITY_FIXED_SOURCE)
            }
        }.onFailure {
            Log.w(TAG, "Surface frame rate request failed", it)
            if (fps != 0f) setRate(target, 0f)
        }
    }

    fun detach() {
        ui.removeCallbacks(verify)
        requests.clear()
        surface?.let {
            setRate(it, 0f)
            prefer(null)
        }
        surface = null
    }

    fun pause() {
        if (!listening) return
        listening = false
        runCatching { manager?.unregisterDisplayListener(this) }
            .onFailure { Log.w(TAG, "Cannot unregister display listener", it) }
        runCatching { activity.contentResolver.unregisterContentObserver(peakObserver) }
            .onFailure { Log.w(TAG, "Cannot unregister refresh cap observer", it) }
        detach()
    }

    private companion object {
        const val PEAK = "peak_refresh_rate"
        const val TAG = "LunetRefresh"
    }
}
