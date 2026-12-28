package com.langame.lunet

import android.app.Activity
import android.content.Intent
import android.media.AudioAttributes
import android.media.AudioFormat
import android.media.AudioTrack
import android.os.Bundle
import android.util.Log
import android.view.Gravity
import android.view.KeyEvent
import android.view.SurfaceHolder
import android.view.SurfaceView
import android.view.ViewGroup
import android.widget.Button
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView
import java.io.BufferedReader
import java.io.File
import java.io.InputStreamReader

/**
 * Debug-only Wine, DXVK and PanVK diagnostics with an on-screen presentation probe.
 *
 * First launch unpacks the Wine/glibc/DXVK payload into filesDir/g: the ELF images live in the
 * APK's nativeLibraryDir (executable `lib*.so`) and are symlinked into the Wine tree, the PE/data
 * files come from `assets/winefs/winefs.tar`. Each button runs one probe through
 * `ld-linux --library-path`, streaming the process output to logcat (tag `LunetWine`) and the
 * on-screen log.
 *
 * The cube probe is headless (DXVK -> PanVK writes a single CPU-readback `cube.bmp`). The presentation probe adds
 * an on-screen present: while the cube runs, the Rust [WinePresentNative] thread blits that frame
 * onto the SurfaceView through the lunet-pc-runtime compositor, draws the performance overlay fed
 * by the cube's measured FPS, plays an AAudio tone, and forwards controller buttons into the
 * gamepad input ring. Nothing here runs in release builds.
 *
 * Guest / Rootfs buttons (debug only): Rootfs copies a picked bundle into filesDir through
 * [GuestRootfsInstaller] (tap again to cancel); Guest forces the official local guest session onto
 * this SurfaceView regardless of the GPU route, so the session pipeline can be exercised on a
 * non-Adreno test phone (`-e probe guest` does the same). Tap Guest again to stop or cancel.
 * Steam does the same with the Steam session (box64 + the user's own Steam install on the steamos
 * rootfs); the Steam directory is `-e steamDir <path>` or app external files `steam/`
 * (`-e probe steam` autoruns it).
 */
class WineProbeActivity : Activity(), SurfaceHolder.Callback {
    private lateinit var out: TextView
    private var worker: Thread? = null

    @Volatile private var surfaceHolder: SurfaceHolder? = null
    @Volatile private var presentHandle = 0L
    private var pad = 0
    private var audioThread: Thread? = null
    @Volatile private var audioRunning = false
    @Volatile private var guest: LocalGuestPlaybackSource? = null
    private var installer: GuestRootfsInstaller? = null
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val root = LinearLayout(this).apply { orientation = LinearLayout.VERTICAL }
        val bar = LinearLayout(this).apply { orientation = LinearLayout.HORIZONTAL }
        bar.addView(button("Deploy") { runProbe(null) })
        bar.addView(button("d3d11smoke") { runProbe(Probe.SMOKE) })
        bar.addView(button("cube") { runProbe(Probe.CUBE) })
        bar.addView(button("Rootfs") { toggleRootfsInstall() })
        bar.addView(button("Guest") { toggleGuest(GuestSessionType.VKCUBE) })
        bar.addView(button("Steam") { toggleGuest(GuestSessionType.STEAM) })
        root.addView(bar)
        val surface = SurfaceView(this).apply {
            holder.addCallback(this@WineProbeActivity)
            layoutParams = LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, 0, 2f)
            isFocusable = true
            isFocusableInTouchMode = true
        }
        root.addView(surface)
        out = TextView(this).apply { textSize = 10f; setPadding(12, 12, 12, 12) }
        val scroll = ScrollView(this).apply {
            addView(out)
            layoutParams = LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, 0, 1f)
        }
        root.addView(scroll)
        setContentView(root)
        surface.requestFocus()
        log("nativeLibraryDir = ${applicationInfo.nativeLibraryDir}")
        log("filesDir = $filesDir")
        log("Tap Deploy once, then d3d11smoke or cube. Output also goes to: adb logcat -s LunetWine")
        // Headless/self-drive hook: the device blocks adb input injection, so we trigger probes via
        // `am start -n com.langame.lunet/.WineProbeActivity -e probe deploy|smoke|cube|all`.
        intent?.getStringExtra("probe")?.let { arg ->
            log("auto-run requested: probe=$arg")
            when (arg) {
                "deploy" -> runSequence(emptyList())
                "smoke" -> runSequence(listOf(Probe.SMOKE))
                "cube" -> runSequence(listOf(Probe.CUBE))
                "all" -> runSequence(listOf(Probe.SMOKE, Probe.CUBE))
                "guest" -> surface.postDelayed({ toggleGuest(GuestSessionType.VKCUBE) }, 500)
                "steam" -> surface.postDelayed({ toggleGuest(GuestSessionType.STEAM) }, 500)
                else -> log("unknown probe arg: $arg")
            }
        }
    }

    /** Deploy once, then run the given probes in order on a single worker thread. */
    private fun runSequence(probes: List<Probe>) {
        if (worker?.isAlive == true) { log("busy, wait for the current run to finish"); return }
        worker = Thread {
            try {
                val deploy = WineDeploy(this)
                log("deploying payload (first run unpacks ~560 MB, please wait)")
                deploy.ensureDeployed { line -> log(line) }
                log("deploy OK: ${deploy.elfCount} ELF symlinks, tree at ${deploy.root}")
                for (probe in probes) {
                    log("---- ${probe.label} start ----")
                    if (probe == Probe.CUBE) startPresent(deploy)
                    val code = exec(deploy, probe)
                    log("---- ${probe.label} exit=$code ----")
                }
            } catch (t: Throwable) {
                log("ERROR: ${t.message}")
                Log.e(TAG, "probe failed", t)
            } finally {
                log("AUTORUN DONE")
            }
        }.also { it.start() }
    }

    private enum class Probe(val script: String, val label: String) {
        SMOKE("run-smoke.sh", "d3d11smoke"),
        CUBE("run-cube.sh", "cube"),
    }

    private fun button(text: String, onClick: () -> Unit): Button =
        Button(this).apply {
            this.text = text
            gravity = Gravity.CENTER
            setOnClickListener { onClick() }
        }

    private fun runProbe(probe: Probe?) {
        if (worker?.isAlive == true) { log("busy, wait for the current run to finish"); return }
        worker = Thread {
            try {
                val deploy = WineDeploy(this)
                log("deploying payload (first run unpacks ~560 MB, please wait)")
                deploy.ensureDeployed { line -> log(line) }
                log("deploy OK: ${deploy.elfCount} ELF symlinks, tree at ${deploy.root}")
                if (probe != null) {
                    log("---- ${probe.label} start ----")
                    if (probe == Probe.CUBE) startPresent(deploy)
                    val code = exec(deploy, probe)
                    log("---- ${probe.label} exit=$code ----")
                }
            } catch (t: Throwable) {
                log("ERROR: ${t.message}")
                Log.e(TAG, "probe failed", t)
            }
        }.also { it.start() }
    }

    /** Start the Rust on-screen present for the cube frame + overlay, and its AAudio pull loop. */
    private fun startPresent(deploy: WineDeploy) {
        stopPresent()
        val holder = awaitSurface() ?: run { log("present skipped: no surface"); return }
        val bmp = File(deploy.root, "test/cube/cube.bmp").absolutePath
        presentHandle = try {
            WinePresentNative.start(holder.surface, bmp)
        } catch (error: Throwable) {
            log("present start failed: ${error.message}"); 0L
        }
        if (presentHandle != 0L) {
            log("present started: cube -> SurfaceView, overlay + AAudio + pad ring live")
            startAudio(presentHandle)
        }
    }

    /** Wait briefly for the SurfaceView to be ready (needed for -e probe autorun on cold start). */
    private fun awaitSurface(): SurfaceHolder? {
        val deadline = System.currentTimeMillis() + 5000
        while (surfaceHolder == null && System.currentTimeMillis() < deadline) {
            try { Thread.sleep(50) } catch (_: InterruptedException) { return null }
        }
        return surfaceHolder
    }

    private fun startAudio(handle: Long) {
        val track = AudioTrack.Builder()
            .setAudioAttributes(
                AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_GAME)
                    .setContentType(AudioAttributes.CONTENT_TYPE_MUSIC).build()
            )
            .setAudioFormat(
                AudioFormat.Builder().setSampleRate(WinePresentNative.AUDIO_RATE)
                    .setEncoding(AudioFormat.ENCODING_PCM_FLOAT)
                    .setChannelMask(AudioFormat.CHANNEL_OUT_STEREO).build()
            )
            .setBufferSizeInBytes(
                maxOf(
                    AudioTrack.getMinBufferSize(
                        WinePresentNative.AUDIO_RATE,
                        AudioFormat.CHANNEL_OUT_STEREO,
                        AudioFormat.ENCODING_PCM_FLOAT,
                    ),
                    WinePresentNative.AUDIO_RATE * WinePresentNative.AUDIO_CHANNELS * 4 / 10,
                )
            )
            .setPerformanceMode(AudioTrack.PERFORMANCE_MODE_LOW_LATENCY)
            .build()
        audioRunning = true
        audioThread = Thread({
            track.play()
            try {
                while (audioRunning) {
                    val samples = WinePresentNative.pollAudio(handle)
                    if (samples == null) Thread.sleep(4)
                    else track.write(samples, 0, samples.size, AudioTrack.WRITE_BLOCKING)
                }
            } catch (_: InterruptedException) {
            } finally { track.stop(); track.release() }
        }, "lunet-wine-audio").also { it.start() }
    }

    private fun stopPresent() {
        audioRunning = false
        audioThread?.interrupt(); audioThread?.join(500); audioThread = null
        val handle = presentHandle
        if (handle != 0L) { presentHandle = 0L; WinePresentNative.stop(handle) }
    }

    override fun surfaceCreated(holder: SurfaceHolder) { surfaceHolder = holder }
    override fun surfaceChanged(holder: SurfaceHolder, format: Int, width: Int, height: Int) = Unit
    override fun surfaceDestroyed(holder: SurfaceHolder) { surfaceHolder = null; stopPresent() }

    override fun onDestroy() { installer?.cancel(); stopGuest(); stopPresent(); super.onDestroy() }

    /** Debug-only: start the local guest session on this phone without consulting the GPU route. */
    private fun toggleGuest(type: GuestSessionType) {
        if (guest != null) { stopGuest(); return }
        val holder = surfaceHolder ?: run { log("guest: surface not ready"); return }
        if (!GuestRuntimeFiles.hasBundle(this, type)) {
            log("guest: no pinned ${type.bundleName} in filesDir, tap Rootfs first"); return
        }
        val steamDir = if (type == GuestSessionType.STEAM) {
            (intent?.getStringExtra("steamDir")?.let { File(it) } ?: GuestRuntimeFiles.defaultSteamDir(this))
                ?: run { log("steam: no Steam directory"); return }
        } else null
        steamDir?.let { log("steam: Steam directory $it") }
        log("guest: forcing local ${type.code} session (route bypassed, debug only)")
        guest = LocalGuestPlaybackSource(applicationContext, holder.surface, type, steamDir) { reason ->
            log("guest: session ended -> $reason")
            runOnUiThread { stopGuest() }
        }.also { it.start() }
        val session = guest
        Thread({
            var last = ""
            while (guest === session) {
                val now = session?.status ?: break
                if (now != last) { log("guest: $now"); last = now }
                Thread.sleep(250)
            }
        }, "lunet-guest-status").start()
    }

    private fun stopGuest() {
        val session = guest ?: return
        guest = null
        session.close()
        log("guest: stopped")
    }

    private fun toggleRootfsInstall() {
        installer?.let { it.cancel(); log("rootfs: cancelling copy"); return }
        startActivityForResult(Intent(Intent.ACTION_OPEN_DOCUMENT).apply {
            addCategory(Intent.CATEGORY_OPENABLE); type = "*/*"
        }, PICK_ROOTFS)
    }

    @Deprecated("Activity result API is not used by this debug probe")
    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        super.onActivityResult(requestCode, resultCode, data)
        val uri = data?.data
        if (requestCode != PICK_ROOTFS || resultCode != RESULT_OK || uri == null) return
        val total = contentResolver.openAssetFileDescriptor(uri, "r")?.use { it.length } ?: -1L
        val copy = GuestRootfsInstaller(this).also { installer = it }
        Thread({
            var lastPercent = -1L
            try {
                val stream = contentResolver.openInputStream(uri) ?: error("cannot open $uri")
                val done = copy.install(stream, total) { copied, size ->
                    val percent = if (size > 0) copied * 100 / size else copied shr 20
                    if (percent != lastPercent) { lastPercent = percent; log("rootfs: copy ${if (size > 0) "$percent%" else "$percent MiB"}") }
                }
                log(if (done) "rootfs: bundle installed, tap Guest to import and run" else "rootfs: copy cancelled")
            } catch (t: Throwable) {
                log("rootfs: copy failed: ${t.message}")
            } finally {
                runOnUiThread { if (installer === copy) installer = null }
            }
        }, "lunet-rootfs-copy").start()
    }

    override fun dispatchKeyEvent(event: KeyEvent): Boolean {
        val bit = KEY_BITS[event.keyCode] ?: return super.dispatchKeyEvent(event)
        pad = when (event.action) {
            KeyEvent.ACTION_DOWN -> pad or bit
            KeyEvent.ACTION_UP -> pad and bit.inv()
            else -> pad
        }
        val handle = presentHandle
        if (handle != 0L) WinePresentNative.setPad(handle, pad)
        return true
    }

    private fun exec(deploy: WineDeploy, probe: Probe): Int {
        val pb = ProcessBuilder("/system/bin/sh", File(deploy.root, probe.script).absolutePath)
        pb.redirectErrorStream(true)
        pb.directory(deploy.root)
        val p = pb.start()
        BufferedReader(InputStreamReader(p.inputStream)).use { r ->
            while (true) {
                val line = r.readLine() ?: break
                if (probe == Probe.CUBE) parseFps(line)
                if (INTERESTING.any { line.contains(it) }) log(line)
                else Log.v(TAG, line)
            }
        }
        return p.waitFor()
    }

    /** Extract the cube's FPS from "FPS t=.. fps=.." / "FRAMES .. avg_fps .." lines for the overlay. */
    private fun parseFps(line: String) {
        val handle = presentHandle
        if (handle == 0L) return
        val fps = FPS_RE.find(line)?.groupValues?.getOrNull(1)?.toFloatOrNull()
            ?: AVG_FPS_RE.find(line)?.groupValues?.getOrNull(1)?.toFloatOrNull()
        if (fps != null && fps > 0f) WinePresentNative.pushCubeFps(handle, fps)
    }

    private fun log(line: String) {
        Log.i(TAG, line)
        runOnUiThread {
            out.append(line); out.append("\n")
            (out.parent as? ScrollView)?.post { (out.parent as ScrollView).fullScroll(ScrollView.FOCUS_DOWN) }
        }
    }

    private companion object {
        const val TAG = "LunetWine"
        const val PICK_ROOTFS = 41
        val FPS_RE = Regex("""fps=([0-9]+(?:\.[0-9]+)?)""")
        val AVG_FPS_RE = Regex("""avg_fps[ =]+([0-9]+(?:\.[0-9]+)?)""")
        val INTERESTING = listOf(
            "adapter", "FPS t=", "FRAMES", "readback", "PASS", "FAIL", "rc=",
            "D3D11CreateDevice", "Found device", "Driver   :", "err:", "res=-7",
            "map_image_into_view", "panvk",
        )
        val KEY_BITS = mapOf(
            KeyEvent.KEYCODE_DPAD_UP to WinePresentNative.UP,
            KeyEvent.KEYCODE_DPAD_DOWN to WinePresentNative.DOWN,
            KeyEvent.KEYCODE_DPAD_LEFT to WinePresentNative.LEFT,
            KeyEvent.KEYCODE_DPAD_RIGHT to WinePresentNative.RIGHT,
            KeyEvent.KEYCODE_BUTTON_A to WinePresentNative.A,
            KeyEvent.KEYCODE_BUTTON_B to WinePresentNative.B,
            KeyEvent.KEYCODE_BUTTON_X to WinePresentNative.X,
            KeyEvent.KEYCODE_BUTTON_Y to WinePresentNative.Y,
            KeyEvent.KEYCODE_BUTTON_L1 to WinePresentNative.L,
            KeyEvent.KEYCODE_BUTTON_R1 to WinePresentNative.R,
            KeyEvent.KEYCODE_BUTTON_START to WinePresentNative.START,
            KeyEvent.KEYCODE_BUTTON_SELECT to WinePresentNative.SELECT,
            KeyEvent.KEYCODE_ENTER to WinePresentNative.START,
            KeyEvent.KEYCODE_Z to WinePresentNative.A,
            KeyEvent.KEYCODE_X to WinePresentNative.B,
        )
    }
}