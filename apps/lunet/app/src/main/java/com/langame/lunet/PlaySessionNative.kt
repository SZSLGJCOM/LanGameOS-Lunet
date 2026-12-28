package com.langame.lunet

import android.content.Context
import android.view.Surface
import org.json.JSONArray
import org.json.JSONObject
import java.io.File

/**
 * Both PC play modes use [start], [setSurface] and [stop]. MediaCodec owns the Surface for
 * `pcStream`. The Wayland compositor presents `linuxGuest` frames on the native window.
 */
object PlaySessionNative {
    init { System.loadLibrary("lunet_core") }

    /** The platform decoder owns the Surface; native code never touches its pixels. */
    const val SURFACE_PLATFORM_DECODER = 0
    /** Native code presents decoded frames into the Surface's ANativeWindow. */
    const val SURFACE_NATIVE_PRESENTER = 1

    /** Returns a non-zero handle or throws IllegalStateException. */
    @JvmStatic external fun start(spec: String, blobs: Array<ByteArray>, surface: Surface?): Long
    /** Attaches the Surface, or detaches with null; the session keeps running. */
    @JvmStatic external fun setSurface(handle: Long, surface: Surface?): Int
    @JvmStatic external fun suspendOnDetach(handle: Long): Boolean
    @JvmStatic external fun status(handle: Long): String
    /** Up to 240 presented-frame intervals in µs, oldest first, including generated frames. Empty if unavailable. */
    @JvmStatic external fun frameTimesUs(handle: Long): IntArray
    /** Private launch configuration and recent compositor posts from the same live Wine session. */
    @JvmStatic external fun gameTrialWindow(handle: Long): String?
    @JvmStatic external fun stop(handle: Long)
    /** Linux guest only: maps an Android gamepad key; true when it reached the guest pad. */
    @JvmStatic external fun linuxPadKey(handle: Long, keyCode: Int, pressed: Boolean): Boolean
    /** Linux guest only: one `MotionEvent.AXIS_*` value (sticks, triggers, hat). */
    @JvmStatic external fun linuxPadMotion(handle: Long, axis: Int, value: Float)
    /** Linux guest only: paired stick axes (X + Y) written atomically with one EV_SYN. */
    @JvmStatic external fun linuxPadStick(handle: Long, axisX: Int, valueX: Float, axisY: Int, valueY: Float)
    /**
     * Desktop sessions only: asks KDE Plasma to log out (`plasma-quit`); the session then ends by
     * itself with `session_end=host_stop`. False for any other or closed session (stop it instead).
     */
    @JvmStatic external fun requestLogout(handle: Long): Boolean
    /** Zero clears the cap. A thermal cap also suspends optional GPU work. */
    @JvmStatic external fun setFrameBudget(handle: Long, fps: Int, thermalLimited: Boolean): Boolean
    /** Observed Android display cadence for frame generation. Zero detaches the display. */
    @JvmStatic external fun setDisplayRefreshMilliHz(handle: Long, milliHz: Int): Boolean
    /** Linux guest only: updates the live GLES2 upscaler (`0=off, 1=cas, 2=fsr1`) and sharpen percent (`0..100`). */
    @JvmStatic external fun setPresentUpscale(handle: Long, mode: Int, sharpenPercent: Int): Boolean
    /** Linux guest only: updates live host-side GPU optical-flow frame generation (`0=off, 2=2x, 3=adaptive`). */
    @JvmStatic external fun setFrameGen(handle: Long, mode: Int): Boolean
    /** Linux guest only: returns active native compositor & present thread TIDs for ADPF binding. */
    @JvmStatic external fun sessionThreadIds(handle: Long): IntArray

    /**
     * `linuxGuest` launch spec. The rootfs and the injected Turnip/DXVK/VKD3D/FEX come from the
     * component store (`files/components`); native code pins the active set when the session
     * starts, so switching components later does not affect a running session. [type] picks
     * the guest program; the store's selected rootfs must be the matching variant. [game] applies
     * that game's per-game configuration (GameSettingsSheet) when the session is pinned.
     * [direct] (Steam only, needs [game] and the component catalog) starts that installed game's
     * own executable under the pinned Wine (`steamDirect`). Steamworks may still need Steam.
     * [title] (type [GuestSessionType.D3D11], needs the component catalog) starts a local or
     * Epic title's own executable under the pinned Wine without any launcher (`localDirect` /
     * `epicDirect`, see [DirectTitle]).
     */
    internal fun linuxGuestSpec(
        context: Context,
        type: GuestSessionType,
        steamDir: File? = null,
        game: String? = null,
        direct: Boolean = false,
        title: DirectTitle? = null,
        menuOnly: Boolean = false,
        steamAction: SteamClientAction? = null,
        protonInstall: String? = null,
    ): String {
        val files = context.filesDir
        require(!direct || (type == GuestSessionType.STEAM && game != null)) { "steamDirect: Steam game id required" }
        require(steamAction == null || (type == GuestSessionType.STEAM && game == null && !direct && title == null))
        if (protonInstall != null) {
            require(type == GuestSessionType.STEAM && !direct && game != null && steamAction == null && title == null)
            SteamProtonPlan.dependencyName(protonInstall)
        }
        require(!menuOnly || type == GuestSessionType.X11ECHO) { "OpenTTD menu requires x11echo" }
        require(title == null || (type == GuestSessionType.D3D11 && !direct)) { "localDirect/epicDirect: d3d11 session type required" }
        val desktop = if (type == GuestSessionType.DESKTOP) ComponentManager.desktopKit(context) else null
        val catalog = desktop?.let { ComponentManager.desktopLaunchCatalog(context, it) } ?: ComponentManager.catalog(context)
        if (catalog == null) {
            check(type.acceptsSteamImage(direct) && GuestRuntimeFiles.hasBundle(context, type)) {
                uiText(R.string.session_runtime_missing)
            }
        }
        val guest = if (title?.epicTicket != null) {
            require(game == null && title.source == TitleSource.Epic) { uiText(R.string.session_epic_invalid) }
            JSONObject().put("d3d11", JSONObject().put("program", JSONArray(EpicClientAction.program(context, title))))
        } else title?.guestJson() ?: when (type) {
            GuestSessionType.VKCUBE -> JSONObject().put("vkcube", JSONObject().put("program", JSONArray(GuestRuntimeFiles.vkcubeProgram)))
            GuestSessionType.D3D11 -> JSONObject().put("d3d11", JSONObject().put("program",
                JSONArray(GuestRuntimeFiles.d3d11Program)))
            GuestSessionType.STEAM -> {
                val hostSteamDir = (steamDir ?: error("steam: no Steam directory configured")).absolutePath
                val steam = JSONObject().put("hostSteamDir", hostSteamDir)
                if (game != null) steam.put("game", game)
                if (steamAction != null) steam.put("action", steamAction.json())
                if (protonInstall != null) steam.put("protonInstall", protonInstall)
                JSONObject().put(if (direct) "steamDirect" else "steam", steam)
            }
            GuestSessionType.X11ECHO -> JSONObject().put("x11echo", JSONObject().put(
                "echoHostPath", File(files, "lunet-x11-text-echo").absolutePath))
            GuestSessionType.XIMECHO -> JSONObject().put("ximecho", JSONObject().put(
                "bridgeHostPath", File(files, "lunet-xim-bridge").absolutePath))
            GuestSessionType.DESKTOP -> JSONObject().put("desktop", JSONObject())
        }
        val spec = JSONObject()
            .put("kind", "linuxGuest")
            .put("nativeLibDir", context.applicationInfo.nativeLibraryDir)
            .put("runtimeDir", File(files, "guest/run").path)
            .put("tmpDir", File(context.cacheDir, "guest-tmp").path)
            .put("guest", guest)
        if (catalog == null) {
            spec.put("rootfsBundle", GuestRuntimeFiles.bundle(context, type).path)
            spec.put("rootfsSha256", GuestRuntimeFiles.bundleSha256(type))
            spec.put("rootfsDir", File(files, type.rootfsDir).path)
        } else {
            spec.put("components", JSONObject()
                .put("root", (desktop?.directory ?: ComponentManager.root(context)).absolutePath)
                .put("catalog", catalog)
                .put("abi", ComponentManager.abi(context))
                .apply {
                    if (title?.epicTicket != null) put("epicClient", if (title.isGame) "game" else "launcher")
                }
                .apply {
                    // Account and install actions use the same shared prefix as the records
                    // just read. Imported games may deliberately have a separate prefix.
                    val configured = title?.takeUnless { !it.isGame && EpicStore.managed(context, it) }
                    (configured?.settingsKey() ?: game)?.let { put("game", it) }
                }
                .apply {
                    if (direct) {
                        val installed = context.packageManager.getPackageInfo(context.packageName, 0)
                        put("directRuntime", "${android.os.Build.FINGERPRINT}|${installed.lastUpdateTime}")
                    }
                }
                // The desktop launch gate refuses an import of the desktop tree that does not fit.
                .apply { if (type == GuestSessionType.DESKTOP) put("freeBytes", files.usableSpace) }
                .apply { DevComponentConfig.devTier(context)?.let { put("devTier", it) } })
        }
        EngineeringGuestEnv.applyToSpec(spec, menuOnly = menuOnly)
        return spec.toString()
    }
}
