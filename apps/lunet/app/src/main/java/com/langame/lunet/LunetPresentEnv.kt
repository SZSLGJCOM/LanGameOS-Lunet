package com.langame.lunet

import android.content.Intent
import android.system.ErrnoException
import android.system.Os
import android.util.Log

/**
 * Apply launch options to the native renderer in this process. Set defaulted flags
 * on every launch so that a probe cannot change the next session's rendering path.
 */
internal object LunetPresentEnv {
    const val EXTRA_PRESENT_SCALE = "LUNET_PRESENT_SCALE"
    const val EXTRA_COPY_REDUCE = "LUNET_COPY_REDUCE"
    const val EXTRA_AHB_DOUBLE_BUFFER = "LUNET_AHB_DOUBLE_BUFFER"
    const val EXTRA_AHB_IMPORT = "LUNET_AHB_IMPORT"
    const val EXTRA_AHB_POOL = "LUNET_AHB_POOL"
    const val EXTRA_AHB_POOL_FORCE_FAIL = "LUNET_AHB_POOL_FORCE_FAIL"
    /** Opt-in GLES GPU blit probe (`1`/`true`). Rust default is off when unset. */
    const val EXTRA_AHB_GPU_BLIT = "LUNET_AHB_GPU_BLIT"
    /** Opt-in guest linux-dmabuf -> host Vulkan import+GPU blit (`1`/`true`). Default off. */
    const val EXTRA_VK_DMABUF_GPU_IMPORT = "LUNET_VK_DMABUF_GPU_IMPORT"
    const val EXTRA_VK_DMABUF_GPU_IMPORT_FORCE_FAIL = "LUNET_VK_DMABUF_GPU_IMPORT_FORCE_FAIL"
    const val EXTRA_AHB_DIRECT_PRESENT = "LUNET_AHB_DIRECT_PRESENT"
    /** Process-visible session kind copied from GUEST_TYPE (vkcube/steam/ximecho/...). */
    const val EXTRA_SESSION_KIND = "LUNET_SESSION_KIND"
    /** Opt-in gamepad path diagnostics (`1`/`true`). Codes only; no text or account fields. */
    const val EXTRA_PAD_DIAG = "LUNET_PAD_DIAG"
    /** Opt-in Wine Media Foundation / GStreamer / winedmo trace (`1`/`true`). Default off. */
    const val EXTRA_WINE_MEDIA_TRACE = "LUNET_WINE_MEDIA_TRACE"
    /** Engineering A/B: aarch64 NEON single-pass BGRA/RGBA swizzle + force-alpha. Default off. */
    const val EXTRA_CPU_NEON_SWIZZLE = "LUNET_CPU_NEON_SWIZZLE"
    /** Exercise SHM frame packing and CPU presentation with generated XRGB8888 frames. */
    const val EXTRA_CPU_SHM_FIXTURE = "LUNET_CPU_SHM_FIXTURE"
    /** Engineering fixture source size; written to designed 2322x1038 when extras are absent. */
    const val EXTRA_CPU_SHM_FIXTURE_WIDTH = "LUNET_CPU_SHM_FIXTURE_WIDTH"
    const val EXTRA_CPU_SHM_FIXTURE_HEIGHT = "LUNET_CPU_SHM_FIXTURE_HEIGHT"
    /** Hold the first successful fixture frame and suspend SHM frame packing until cleared. */
    const val EXTRA_CPU_SHM_FIXTURE_HOLD = "LUNET_CPU_SHM_FIXTURE_HOLD"
    /** Skip visible-window CPU pre-clear when blit fully covers with opaque alpha. Product default on; explicit 0 forces the historical clear. */
    const val EXTRA_CPU_SKIP_VISIBLE_CLEAR = "LUNET_CPU_SKIP_VISIBLE_CLEAR"
    /** Hand successful SHM CPU present storage to the lastframe cache. Product default on; explicit 0 copies. */
    const val EXTRA_CPU_LASTFRAME_OWNED = "LUNET_CPU_LASTFRAME_OWNED"
    /**
     * Engineering-only X11 echo animation: the real x11echo client continuously
     * damages a window so Xwayland commits wl_shm (not the compositor fixture).
     * Default off so ordinary x11echo IME sessions stay a static 200x80 window.
     */
    const val EXTRA_X11_SHM_ANIM = "LUNET_X11_SHM_ANIM"
    const val EXTRA_X11_ANIM_WIDTH = "LUNET_X11_ANIM_WIDTH"
    const val EXTRA_X11_ANIM_HEIGHT = "LUNET_X11_ANIM_HEIGHT"
    const val EXTRA_X11_ANIM_INTERVAL_MS = "LUNET_X11_ANIM_INTERVAL_MS"
    const val EXTRA_OFFICIAL_OPENTTD = "LUNET_OFFICIAL_OPENTTD"
    /**
     * Guest GL for X11 sessions: `auto` (in-guest present gate picks Zink or llvmpipe), or a
     * forced `zink` / `llvmpipe` for A/B. Rust allowlists the value; absent rewrites to `auto`.
     */
    const val EXTRA_GUEST_GL = "LUNET_GUEST_GL"
    /** Official OpenTTD `-v` driver: `sdl` (default, software) or `sdl-opengl`. */
    const val EXTRA_OPENTTD_VIDEO = "LUNET_OPENTTD_VIDEO"
    /**
     * Guest render size as a fraction of the window (0.25..1.0; Rust keeps 1.0 otherwise).
     * Software-rendered guests (Steam CEF) are pixel-bound; the frame is upscaled on present.
     * Absent rewrites to 1.0 so a previous session's value cannot leak.
     */
    const val EXTRA_GUEST_RENDER_SCALE = "LUNET_GUEST_RENDER_SCALE"
    /**
     * Explicit engineering size for `wl_output` / xdg configure (paired).
     * Ordinary games resolve their desktop from the native window at launch.
     */
    const val EXTRA_GUEST_OUTPUT_WIDTH = "LUNET_GUEST_OUTPUT_WIDTH"
    const val EXTRA_GUEST_OUTPUT_HEIGHT = "LUNET_GUEST_OUTPUT_HEIGHT"
    /** Opt-in Steam CEF GPU path (`1`/`true`). File `/var/lib/lunet/steam_cef_gpu` also enables it. */
    const val EXTRA_STEAM_CEF_GPU = "LUNET_STEAM_CEF_GPU"
    /** Steam CEF GL backend override (`angle-vulkan` / `angle-gl` / `angle-gles` / `egl` / `egl-pass`). */
    const val EXTRA_STEAM_CEF_GL = "LUNET_STEAM_CEF_GL"
    /** Steam CEF GPU rasterization override (`1` adds `--ignore-gpu-blocklist --enable-gpu-rasterization`). */
    const val EXTRA_STEAM_CEF_GPU_RASTER = "LUNET_STEAM_CEF_GPU_RASTER"
    /** Opt-in liblunet-egl-hexp.so proxy for direct Mesa EGL CEF path (`1`). */
    const val EXTRA_STEAM_CEF_EGL_HEXP = "LUNET_STEAM_CEF_EGL_HEXP"
    /** Host display refresh rate (Hz) advertised on initial wl_output.mode before Xwayland binds. */
    const val EXTRA_DISPLAY_REFRESH_HZ = "LUNET_DISPLAY_REFRESH_HZ"
    /** Single-pass GLES2 CAS sharpening strength (`off`/`low`/`medium`/`high` or `0.0..1.0`). */
    const val EXTRA_PRESENT_SHARPEN = "LUNET_PRESENT_SHARPEN"
    /** Single-pass GLES2 spatial upscaler (`off` / `cas` / `fsr1`). */
    const val EXTRA_PRESENT_UPSCALE = "LUNET_PRESENT_UPSCALE"
    /** Host-side GPU optical-flow frame generation (`off` / `2x` / `3x`). */
    const val EXTRA_FRAME_GEN = "LUNET_FRAME_GEN"
    /** Opt-in app-private playtest input script watcher (`1`, default off). */
    const val EXTRA_PLAYTEST_INPUT = "LUNET_PLAYTEST_INPUT"
    /** Optional Vulkan heap + VK_EXT_memory_budget clamp in MiB (used by liblunet-vk-hexp-format.so). */
    const val EXTRA_VK_MAX_VRAM_MB = "LUNET_VK_MAX_VRAM_MB"
    /** Opt-in Mali PanVK large-heap dma-heap offload threshold in MiB (used by liblunet-vk-hexp-format.so). */
    const val EXTRA_VK_DMAHEAP_MIN_MB = "LUNET_VK_DMAHEAP_MIN_MB"
    /** Optional Mali PanVK dma-heap offload total budget cap in MiB (`0` = unlimited). */
    const val EXTRA_VK_DMAHEAP_MAX_MB = "LUNET_VK_DMAHEAP_MAX_MB"
    /** Opt-in Mali PanVK D3D12 BC lowmem flag filter (`0`/`1`/`2`, used by liblunet-vk-hexp-format.so). */
    const val EXTRA_VK_BC_LOWMEM_ALIAS = "LUNET_VK_BC_LOWMEM_ALIAS"

    private const val TAG = "lunet-present-env"

    /** Forward present-flag extras onto [dest] (EngineeringLaunch → LinuxSession). */
    fun copyExtras(src: Intent?, dest: Intent) {
        src ?: return
        src.getStringExtra(EXTRA_PRESENT_SCALE)?.takeIf { it.isNotBlank() }?.let {
            dest.putExtra(EXTRA_PRESENT_SCALE, it)
        }
        copyFlagExtra(src, dest, EXTRA_COPY_REDUCE)
        copyFlagExtra(src, dest, EXTRA_AHB_DOUBLE_BUFFER)
        copyFlagExtra(src, dest, EXTRA_AHB_IMPORT)
        copyFlagExtra(src, dest, EXTRA_AHB_POOL)
        copyFlagExtra(src, dest, EXTRA_AHB_POOL_FORCE_FAIL)
        copyFlagExtra(src, dest, EXTRA_AHB_GPU_BLIT)
        copyFlagExtra(src, dest, EXTRA_VK_DMABUF_GPU_IMPORT)
        copyFlagExtra(src, dest, EXTRA_VK_DMABUF_GPU_IMPORT_FORCE_FAIL)
        copyFlagExtra(src, dest, EXTRA_AHB_DIRECT_PRESENT)
        copyFlagExtra(src, dest, EXTRA_PAD_DIAG)
        copyFlagExtra(src, dest, EXTRA_WINE_MEDIA_TRACE)
        copyFlagExtra(src, dest, EXTRA_CPU_NEON_SWIZZLE)
        copyFlagExtra(src, dest, EXTRA_CPU_SHM_FIXTURE)
        copyStringExtra(src, dest, EXTRA_CPU_SHM_FIXTURE_WIDTH)
        copyStringExtra(src, dest, EXTRA_CPU_SHM_FIXTURE_HEIGHT)
        copyFlagExtra(src, dest, EXTRA_CPU_SHM_FIXTURE_HOLD)
        copyFlagExtra(src, dest, EXTRA_CPU_SKIP_VISIBLE_CLEAR)
        copyFlagExtra(src, dest, EXTRA_CPU_LASTFRAME_OWNED)
        copyFlagExtra(src, dest, EXTRA_X11_SHM_ANIM)
        copyStringExtra(src, dest, EXTRA_X11_ANIM_WIDTH)
        copyStringExtra(src, dest, EXTRA_X11_ANIM_HEIGHT)
        copyStringExtra(src, dest, EXTRA_X11_ANIM_INTERVAL_MS)
        copyFlagExtra(src, dest, EXTRA_OFFICIAL_OPENTTD)
        copyStringExtra(src, dest, EXTRA_GUEST_GL)
        copyStringExtra(src, dest, EXTRA_OPENTTD_VIDEO)
        copyStringExtra(src, dest, EXTRA_GUEST_RENDER_SCALE)
        copyStringExtra(src, dest, EXTRA_GUEST_OUTPUT_WIDTH)
        copyStringExtra(src, dest, EXTRA_GUEST_OUTPUT_HEIGHT)
        copyFlagExtra(src, dest, EXTRA_STEAM_CEF_GPU)
        copyStringExtra(src, dest, EXTRA_STEAM_CEF_GL)
        copyFlagExtra(src, dest, EXTRA_STEAM_CEF_GPU_RASTER)
        copyFlagExtra(src, dest, EXTRA_STEAM_CEF_EGL_HEXP)
        copyStringExtra(src, dest, EXTRA_PRESENT_SHARPEN)
        copyStringExtra(src, dest, EXTRA_PRESENT_UPSCALE)
        copyStringExtra(src, dest, EXTRA_FRAME_GEN)
        copyFlagExtra(src, dest, EXTRA_PLAYTEST_INPUT)
        copyStringExtra(src, dest, EXTRA_VK_MAX_VRAM_MB)
        copyStringExtra(src, dest, EXTRA_VK_DMAHEAP_MIN_MB)
        copyStringExtra(src, dest, EXTRA_VK_DMAHEAP_MAX_MB)
        copyStringExtra(src, dest, EXTRA_VK_BC_LOWMEM_ALIAS)
    }

    fun applyFromIntent(intent: Intent, type: GuestSessionType) {
        val kind = if (type == GuestSessionType.XIMECHO) LinuxSessionActivity.guestKind(intent) else null
        setenv(EXTRA_SESSION_KIND, kind ?: type.code)
        val scale = intent.getStringExtra(EXTRA_PRESENT_SCALE)?.trim()?.takeIf { it.isNotEmpty() } ?: "1.0"
        setenv(EXTRA_PRESENT_SCALE, scale)
        applyDefaultedFlag(intent, EXTRA_COPY_REDUCE, defaultOn = true)
        applyDefaultedFlag(intent, EXTRA_AHB_DOUBLE_BUFFER, defaultOn = false)
        applyDefaultedFlag(intent, EXTRA_AHB_IMPORT, defaultOn = false)
        applyDefaultedFlag(intent, EXTRA_AHB_POOL, defaultOn = false)
        applyDefaultedFlag(intent, EXTRA_AHB_POOL_FORCE_FAIL, defaultOn = false)
        // Color-bar / GPU-clear host fixture: Rust also requires LUNET_SESSION_KIND in
        // {ximecho, ahb-direct-test, ahb-gpu-host-test}. vkcube/steam ignore this flag.
        applyDefaultedFlag(intent, EXTRA_AHB_DIRECT_PRESENT, defaultOn = false)
        // GPU blit / dma-buf import: engineering default off. Rewrite on every session so
        // a previous extra=1 cannot leak into vkcube/steam/ordinary guest (process reuse).
        applyDefaultedFlag(intent, EXTRA_AHB_GPU_BLIT, defaultOn = false)
        applyDefaultedFlag(intent, EXTRA_VK_DMABUF_GPU_IMPORT, defaultOn = false)
        applyDefaultedFlag(intent, EXTRA_VK_DMABUF_GPU_IMPORT_FORCE_FAIL, defaultOn = false)
        applyDefaultedFlag(intent, EXTRA_PAD_DIAG, defaultOn = false)
        applyDefaultedFlag(intent, EXTRA_WINE_MEDIA_TRACE, defaultOn = false)
        // NEON swizzle defaults on (matches Rust overlay_blit.rs; explicit 0 forces scalar).
        // CPU SHM fixture stays engineering-only (default off). Skip-visible-clear is a
        // validated redundant-clear elimination and defaults on; explicit 0 is the baseline.
        applyDefaultedFlag(intent, EXTRA_CPU_NEON_SWIZZLE, defaultOn = true)
        applyDefaultedFlag(intent, EXTRA_CPU_SHM_FIXTURE, defaultOn = false)
        applySizedEnv(intent, EXTRA_CPU_SHM_FIXTURE_WIDTH, "2322")
        applySizedEnv(intent, EXTRA_CPU_SHM_FIXTURE_HEIGHT, "1038")
        applyDefaultedFlag(intent, EXTRA_CPU_SHM_FIXTURE_HOLD, defaultOn = false)
        applyDefaultedFlag(intent, EXTRA_CPU_SKIP_VISIBLE_CLEAR, defaultOn = true)
        applyDefaultedFlag(intent, EXTRA_CPU_LASTFRAME_OWNED, defaultOn = true)
        // Real X11 SHM animation stays engineering-only; rewrite absent extras to 0
        // so a previous extra=1 cannot leak into ordinary x11echo/IME sessions.
        applyDefaultedFlag(intent, EXTRA_X11_SHM_ANIM, defaultOn = false)
        applySizedEnv(intent, EXTRA_X11_ANIM_WIDTH, "1280")
        applySizedEnv(intent, EXTRA_X11_ANIM_HEIGHT, "800")
        applySizedEnv(intent, EXTRA_X11_ANIM_INTERVAL_MS, "8")
        applyDefaultedFlag(intent, EXTRA_OFFICIAL_OPENTTD, defaultOn = false)
        applySizedEnv(intent, EXTRA_GUEST_GL, "auto")
        applySizedEnv(intent, EXTRA_OPENTTD_VIDEO, "sdl")
        applySizedEnv(intent, EXTRA_FRAME_GEN, "off")
        applyDefaultedFlag(intent, EXTRA_PLAYTEST_INPUT, defaultOn = false)
        val maxVram = intent.getStringExtra(EXTRA_VK_MAX_VRAM_MB)?.trim()?.takeIf { it.isNotEmpty() }
        if (maxVram != null) setenv(EXTRA_VK_MAX_VRAM_MB, maxVram) else clearenv(EXTRA_VK_MAX_VRAM_MB)
        val dmaHeapMin = intent.getStringExtra(EXTRA_VK_DMAHEAP_MIN_MB)?.trim()?.takeIf { it.isNotEmpty() }
        if (dmaHeapMin != null) setenv(EXTRA_VK_DMAHEAP_MIN_MB, dmaHeapMin) else clearenv(EXTRA_VK_DMAHEAP_MIN_MB)
        val dmaHeapMax = intent.getStringExtra(EXTRA_VK_DMAHEAP_MAX_MB)?.trim()?.takeIf { it.isNotEmpty() }
        if (dmaHeapMax != null) setenv(EXTRA_VK_DMAHEAP_MAX_MB, dmaHeapMax) else clearenv(EXTRA_VK_DMAHEAP_MAX_MB)
        val bcLowmemAlias = intent.getStringExtra(EXTRA_VK_BC_LOWMEM_ALIAS)?.trim()?.takeIf { it.isNotEmpty() }
        if (bcLowmemAlias != null) setenv(EXTRA_VK_BC_LOWMEM_ALIAS, bcLowmemAlias) else clearenv(EXTRA_VK_BC_LOWMEM_ALIAS)
        val steam = type == GuestSessionType.STEAM
        for (key in listOf(EXTRA_GUEST_OUTPUT_WIDTH, EXTRA_GUEST_OUTPUT_HEIGHT)) {
            val override = intent.getStringExtra(key)?.trim()?.takeIf { it.isNotEmpty() }
            if (steam && override != null) setenv(key, override) else clearenv(key)
        }
        if (steam) {
            // Native startup can still disable GPU rendering after a CEF failure.
            applyDefaultedFlag(intent, EXTRA_STEAM_CEF_GPU, defaultOn = true)
            val cefGl = intent.getStringExtra(EXTRA_STEAM_CEF_GL)?.trim()?.takeIf { it.isNotEmpty() }
            if (cefGl != null) setenv(EXTRA_STEAM_CEF_GL, cefGl) else clearenv(EXTRA_STEAM_CEF_GL)
            applyDefaultedFlag(intent, EXTRA_STEAM_CEF_GPU_RASTER, defaultOn = true)
            applyDefaultedFlag(intent, EXTRA_STEAM_CEF_EGL_HEXP, defaultOn = false)
            val gpu = flagValue(intent, EXTRA_STEAM_CEF_GPU) ?: true
            // Avoid a second scale of the Steam UI. The session gives wl_output
            // and Xwayland the exact same extent, including any render scale.
            val defaultScale = "1.0"
            applySizedEnv(intent, EXTRA_GUEST_RENDER_SCALE, defaultScale)
            val effectiveScale = (intent.getStringExtra(EXTRA_GUEST_RENDER_SCALE)?.trim()
                ?.toDoubleOrNull()) ?: defaultScale.toDouble()
            // Gentle single-pass GLES2 CAS sharpening when upscaling (< 1.0) keeps 960x600 UI crisp.
            applySizedEnv(intent, EXTRA_PRESENT_SHARPEN, if (effectiveScale < 0.999) "low" else "off")
            applySizedEnv(intent, EXTRA_PRESENT_UPSCALE, if (effectiveScale < 0.999) "cas" else "off")
            if (gpu) {
                // Guest CEF/zink/kopper can export linux-dmabuf; import + host AHB pool
                // is how that path reaches GPU present / host-export instead of present_cpu.
                applyDefaultedFlag(intent, EXTRA_VK_DMABUF_GPU_IMPORT, defaultOn = true)
                applyDefaultedFlag(intent, EXTRA_AHB_IMPORT, defaultOn = true)
                applyDefaultedFlag(intent, EXTRA_AHB_POOL, defaultOn = true)
            }
        } else {
            applySizedEnv(intent, EXTRA_GUEST_RENDER_SCALE, "1.0")
            val effectiveScale = intent.getStringExtra(EXTRA_GUEST_RENDER_SCALE)?.trim()
                ?.toDoubleOrNull() ?: 1.0
            applySizedEnv(intent, EXTRA_PRESENT_SHARPEN, if (effectiveScale < 0.999) "low" else "off")
            applySizedEnv(intent, EXTRA_PRESENT_UPSCALE, if (effectiveScale < 0.999) "cas" else "off")
            applyDefaultedFlag(intent, EXTRA_STEAM_CEF_GPU, defaultOn = false)
            clearenv(EXTRA_STEAM_CEF_GL)
            applyDefaultedFlag(intent, EXTRA_STEAM_CEF_GPU_RASTER, defaultOn = false)
            applyDefaultedFlag(intent, EXTRA_STEAM_CEF_EGL_HEXP, defaultOn = false)
        }
    }

    private fun copyStringExtra(src: Intent, dest: Intent, key: String) {
        src.getStringExtra(key)?.takeIf { it.isNotBlank() }?.let { dest.putExtra(key, it) }
    }

    fun setEngineeringEnv(key: String, value: String) {
        setenv(key, value)
    }

    private fun applySizedEnv(intent: Intent, key: String, defaultValue: String) {
        val raw = intent.getStringExtra(key)?.trim()?.takeIf { it.isNotEmpty() } ?: defaultValue
        setenv(key, raw)
    }

    private fun copyFlagExtra(src: Intent, dest: Intent, key: String) {
        if (!src.hasExtra(key)) return
        val s = src.getStringExtra(key)
        if (s != null) {
            dest.putExtra(key, s)
            return
        }
        // --ez KEY true/false stores a boolean extra (getStringExtra is null).
        dest.putExtra(key, src.getBooleanExtra(key, false))
    }

    /** null = extra absent; true/false = explicit on/off. */
    fun flagValue(intent: Intent, key: String): Boolean? {
        if (!intent.hasExtra(key)) return null
        val s = intent.getStringExtra(key)
        if (s != null) {
            val t = s.trim()
            return when {
                t.equals("1", ignoreCase = true) ||
                    t.equals("true", ignoreCase = true) ||
                    t.equals("yes", ignoreCase = true) ||
                    t.equals("on", ignoreCase = true) -> true
                t.equals("0", ignoreCase = true) ||
                    t.equals("false", ignoreCase = true) ||
                    t.equals("no", ignoreCase = true) ||
                    t.equals("off", ignoreCase = true) -> false
                else -> true // non-empty unknown → treat as on (matches Rust getenv truthy paths loosely)
            }
        }
        return intent.getBooleanExtra(key, false)
    }

    /**
     * Extra present -> 1/0. Extra absent -> designed default, clearing any leftover env
     * from a previous session in this process.
     */
    private fun applyDefaultedFlag(intent: Intent, key: String, defaultOn: Boolean) {
        val on = flagValue(intent, key) ?: defaultOn
        setenv(key, if (on) "1" else "0")
    }

    private fun setenv(key: String, value: String) {
        try {
            Os.setenv(key, value, true)
            Log.i(TAG, "setenv $key=$value")
        } catch (e: ErrnoException) {
            Log.w(TAG, "setenv $key failed: ${e.message}")
        }
    }

    private fun clearenv(key: String) {
        try {
            Os.unsetenv(key)
            Log.i(TAG, "unsetenv $key")
        } catch (e: ErrnoException) {
            Log.w(TAG, "unsetenv $key failed: ${e.message}")
        }
    }
}
