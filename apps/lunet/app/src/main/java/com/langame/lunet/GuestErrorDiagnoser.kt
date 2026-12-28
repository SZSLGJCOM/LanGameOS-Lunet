package com.langame.lunet

/** A diagnostic hint based on log signatures. The exit reason remains authoritative. */
internal data class DiagnosedCause(
    val category: String,
    val headline: String,
    val detail: String,
    val fixHint: String,
    val isSystemReclaim: Boolean = false,
) {
    fun details(): String = listOf(headline, detail, fixHint).joinToString("\n")
}

internal object GuestErrorDiagnoser {
    private val STREAM_HELP: String get() = uiText(R.string.diag_stream_help, HomeUiText.streamTitle)

    private val MISSING_DLL_RE = Regex(
        """(?:Module not found|Failed to load|cannot find|Import .*? not found|err:module:import_dll Library)\s+["'`]?([A-Za-z0-9_.-]+\.dll)["'`]?""",
        RegexOption.IGNORE_CASE,
    )
    private val MISSING_SO_RE = Regex(
        """error while loading shared libraries:\s*([^:\s]+)""",
        RegexOption.IGNORE_CASE,
    )
    private val EXIT_SIGNAL_RE = Regex(
        """signal=(\d+)\s*\((SIG[A-Z0-9]+)\)""",
    )
    private val EXIT_CODE_RE = Regex(
        """exit_code=(\d+)""",
    )
    private val MISSING_VK_FEATURE_RE = Regex(
        """missing required (?:Vulkan )?(?:feature|extension)[:\s]+["'`]?([A-Za-z0-9_.]+)["'`]?""",
        RegexOption.IGNORE_CASE,
    )

    /**
     * Inspect raw stderr tail / status detail / stack trace and identify the highest-priority
     * actionable root cause, or `null` when no known signature matches.
     */
    fun diagnose(rawText: String?): DiagnosedCause? {
        if (rawText.isNullOrBlank()) return null
        val lower = rawText.lowercase()

        if ("reason_low_memory" in lower || ("low_memory" in lower && "applicationexitinfo" in lower)) {
            return DiagnosedCause(
                category = "system_lmkd",
                headline = uiText(R.string.diag_low_memory),
                detail = uiText(R.string.diag_low_memory_detail),
                fixHint = uiText(R.string.diag_low_memory_hint),
                isSystemReclaim = true,
            )
        }
        if ("excessive_resource_usage" in lower || "phantom process" in lower) {
            return DiagnosedCause(
                category = "system_resource_limit",
                headline = uiText(R.string.diag_resource_limit),
                detail = uiText(R.string.diag_resource_limit_detail),
                fixHint = uiText(R.string.diag_resource_limit_hint),
                isSystemReclaim = true,
            )
        }
        if ("sigsys" in lower || "exit_code=159" in lower || "signal=31" in lower) {
            return DiagnosedCause(
                category = "seccomp_sigsys",
                headline = uiText(R.string.diag_sigsys),
                detail = uiText(R.string.diag_sigsys_detail),
                fixHint = uiText(R.string.diag_sigsys_hint),
            )
        }
        if ("sigkill" in lower || "exit_code=137" in lower || "signal=9" in lower) {
            return DiagnosedCause(
                category = "guest_sigkill",
                headline = uiText(R.string.diag_sigkill),
                detail = uiText(R.string.diag_sigkill_detail),
                fixHint = uiText(R.string.diag_sigkill_hint),
            )
        }

        val wasapiError = "0x8889000f" in lower
        val openAlFailed = "alcwasapi" in lower && lower.lineSequence().any {
            "alcwasapi" in it && ("failed" in it || "(ee)" in it)
        }
        if (wasapiError || openAlFailed || "lunet-alsa-ioplug: open failed" in lower) {
            return DiagnosedCause(
                category = "audio_init",
                headline = if (wasapiError) uiText(R.string.diag_audio_wasapi) else uiText(R.string.diag_audio_init),
                detail = uiText(R.string.diag_audio_init_detail),
                fixHint = uiText(R.string.diag_audio_init_hint),
            )
        }

        // Windows Media Foundation / Unity VideoPlayer / Bink / GStreamer codec missing
        if (lower.contains("0xc00d36bb") ||
            lower.contains("mf_e_unsupported_bytestream_type") ||
            lower.contains("windowsvideomedia error") ||
            lower.contains("createobjectfrombytestream")
        ) {
            return DiagnosedCause(
                category = "media_foundation_codec",
                headline = uiText(R.string.diag_media_missing),
                detail = uiText(R.string.diag_media_missing_detail),
                fixHint = uiText(R.string.diag_media_missing_hint),
            )
        }
        if ((lower.contains("bink2w64") || lower.contains("binkw64") ||
                lower.contains("gst_element_factory_make") ||
                lower.contains("missing gstreamer plugin") ||
                lower.contains("winegstreamer")) &&
            (lower.contains("failed") || lower.contains("error") ||
                lower.contains("missing") || lower.contains("not found") || lower.contains("unable"))
        ) {
            return DiagnosedCause(
                category = "media_codec_missing",
                headline = uiText(R.string.diag_codec_failed),
                detail = uiText(R.string.diag_codec_failed_detail),
                fixHint = uiText(R.string.diag_codec_failed_hint),
            )
        }

        // Missing FEX ARM64EC / WoW64 emulator DLL inside Wine prefix / container
        if ((lower.contains("libarm64ecfex.dll") || lower.contains("libwow64fex.dll")) &&
            (lower.contains("not found") || lower.contains("missing") ||
                lower.contains("failed to load") || lower.contains("cannot find"))
        ) {
            val dllName = if (lower.contains("libwow64fex.dll")) "libwow64fex.dll" else "libarm64ecfex.dll"
            return DiagnosedCause(
                category = "wow64_fex_dll_missing",
                headline = uiText(R.string.diag_fex_missing, dllName),
                detail = uiText(R.string.diag_fex_missing_detail, dllName),
                fixHint = uiText(R.string.diag_fex_missing_hint),
            )
        }

        // Kernel/user-mode anti-cheat runtime incompatible with Android VA/ARM64EC Wine
        if (lower.contains("failed to initialize wine helper buffer") ||
            ((lower.contains("easy anti-cheat") || lower.contains("easyanticheat") || lower.contains("start_protected_game")) &&
                (lower.contains("error") || lower.contains("failed") || lower.contains("launch") ||
                    lower.contains("exit") || lower.contains("blocked") || lower.contains("201")))
        ) {
            return DiagnosedCause(
                category = "anti_cheat_eac_wine_buffer",
                headline = uiText(R.string.diag_eac),
                detail = uiText(R.string.diag_eac_detail),
                fixHint = STREAM_HELP,
            )
        }
        if ((lower.contains("battleye") || lower.contains("beservice")) &&
            (lower.contains("error") || lower.contains("failed") || lower.contains("blocked") || lower.contains("launch"))
        ) {
            return DiagnosedCause(
                category = "anti_cheat_battleye",
                headline = uiText(R.string.diag_battleye),
                detail = uiText(R.string.diag_battleye_detail),
                fixHint = STREAM_HELP,
            )
        }

        // Missing Windows DLL / runtime (c0000135 / STATUS_DLL_NOT_FOUND)
        val dllMatch = MISSING_DLL_RE.find(rawText)
        if (dllMatch != null || lower.contains("c0000135") || lower.contains("status_dll_not_found")) {
            val dll = dllMatch?.groupValues?.getOrNull(1)
            val familyHint = when {
                dll == null -> uiText(R.string.diag_dll_detail)
                dll.startsWith("vcruntime", true) || dll.startsWith("msvcp", true) || dll.startsWith("concrt", true) ->
                    uiText(R.string.diag_dll_msvc, dll)
                dll.startsWith("d3dx", true) || dll.startsWith("xinput", true) || dll.startsWith("xaudio", true) || dll.startsWith("d3dcompiler", true) ->
                    uiText(R.string.diag_dll_directx, dll)
                dll.startsWith("mf", true) || dll.contains("evr", true) || dll.contains("quartz", true) ->
                    uiText(R.string.diag_dll_media, dll)
                dll.equals("steam_api.dll", true) || dll.equals("steam_api64.dll", true) ->
                    uiText(R.string.diag_dll_steam, dll)
                else -> uiText(R.string.diag_dll_file, dll)
            }
            return DiagnosedCause(
                category = "missing_dll",
                headline = if (dll != null) uiText(R.string.diag_missing_dll, dll) else uiText(R.string.diag_missing_dll_unknown),
                detail = familyHint,
                fixHint = uiText(R.string.diag_missing_dll_hint),
            )
        }

        // Missing Linux shared library (.so)
        val soMatch = MISSING_SO_RE.find(rawText)
        if (soMatch != null) {
            val soName = soMatch.groupValues[1]
            return DiagnosedCause(
                category = "missing_linux_so",
                headline = uiText(R.string.diag_missing_so, soName),
                detail = uiText(R.string.diag_missing_so_detail, soName),
                fixHint = uiText(R.string.diag_missing_so_hint),
            )
        }

        // 32-bit / 64-bit PE architecture mismatch (c000007b)
        if (lower.contains("c000007b") || lower.contains("status_invalid_image_format")) {
            return DiagnosedCause(
                category = "arch_mismatch",
                headline = uiText(R.string.diag_bitness_mismatch),
                detail = uiText(R.string.diag_bitness_detail),
                fixHint = uiText(R.string.diag_bitness_hint),
            )
        }

        // Vulkan / DXVK / VKD3D / UE5 GPU driver & D3D12 failures
        if (lower.contains("dx12 is not supported on your system") ||
            lower.contains("directx 12 is not supported") ||
            lower.contains("shader model 6") ||
            lower.contains("sm6 is not supported") ||
            lower.contains("try running without the -dx12")
        ) {
            return DiagnosedCause(
                category = "ue5_dx12_sm6_unsupported",
                headline = uiText(R.string.diag_ue5_unsupported),
                detail = uiText(R.string.diag_ue5_unsupported_detail),
                fixHint = uiText(R.string.diag_ue5_unsupported_hint),
            )
        }
        if (lower.contains("out of video memory trying to allocate") ||
            (lower.contains("lowlevelfatalerror") && lower.contains("out of video memory"))
        ) {
            return DiagnosedCause(
                category = "ue5_vram_exhausted",
                headline = uiText(R.string.diag_ue5_oom),
                detail = uiText(R.string.diag_ue5_oom_detail),
                fixHint = uiText(R.string.diag_ue5_oom_hint),
            )
        }
        if ((lower.contains("lowlevelfatalerror") || lower.contains("the ue-") ||
                lower.contains("d3d12rhi") || lower.contains("fd3d12dynamicrhi") || lower.contains("d3d12util.cpp")) &&
            (lower.contains("gpu crashed") || lower.contains("d3d device removed") ||
                lower.contains("dxgi_error_device_hung") || lower.contains("dxgi_error_device_removed") ||
                lower.contains("d3d device being lost"))
        ) {
            return DiagnosedCause(
                category = "ue5_d3d12_gpu_crash",
                headline = uiText(R.string.diag_ue5_d3d12),
                detail = uiText(R.string.diag_ue5_d3d12_detail),
                fixHint = uiText(R.string.diag_ue5_d3d12_hint),
            )
        }
        if ((lower.contains("panvk") || lower.contains("panfrost") || lower.contains("kbase")) &&
            (lower.contains("out of memory") || lower.contains("enomem") ||
                lower.contains("alloc_bo") || lower.contains("kbase_mem_alloc") ||
                lower.contains("vk_error_out_of_device_memory"))
        ) {
            return DiagnosedCause(
                category = "panvk_kbase_oom",
                headline = uiText(R.string.diag_panvk_oom),
                detail = uiText(R.string.diag_panvk_oom_detail),
                fixHint = uiText(R.string.diag_panvk_oom_hint),
            )
        }
        if (lower.contains("vkd3d") &&
            (lower.contains("vk_error_device_lost") || lower.contains("device lost") ||
                lower.contains("0x887a0005") || lower.contains("dxgi_error_device_removed") ||
                lower.contains("failed to submit") || lower.contains("failed to create pipeline"))
        ) {
            return DiagnosedCause(
                category = "vkd3d_device_lost",
                headline = uiText(R.string.diag_vkd3d_timeout),
                detail = uiText(R.string.diag_vkd3d_timeout_detail),
                fixHint = uiText(R.string.diag_vkd3d_timeout_hint),
            )
        }
        if (lower.contains("vk_error_device_lost") || lower.contains("csf fatal") || lower.contains("device lost")) {
            return DiagnosedCause(
                category = "gpu_device_lost",
                headline = uiText(R.string.diag_device_lost),
                detail = uiText(R.string.diag_device_lost_detail),
                fixHint = uiText(R.string.diag_device_lost_hint),
            )
        }
        if (lower.contains("vk_error_out_of_device_memory") || lower.contains("out of video memory")) {
            return DiagnosedCause(
                category = "gpu_oom",
                headline = uiText(R.string.diag_vulkan_oom),
                detail = uiText(R.string.diag_vulkan_oom_detail),
                fixHint = uiText(R.string.diag_vulkan_oom_hint),
            )
        }
        if (lower.contains("dxvkinstance: failed to create instance") ||
            lower.contains("vk_error_incompatible_driver") ||
            lower.contains("failed to create a dxgi factory") ||
            lower.contains("unable to initialize vulkan")
        ) {
            val feat = MISSING_VK_FEATURE_RE.find(rawText)?.groupValues?.getOrNull(1)
            val featNote = if (feat != null) uiText(R.string.diag_vulkan_feature, feat) else ""
            return DiagnosedCause(
                category = "vulkan_init_failed",
                headline = uiText(R.string.diag_vulkan_init, featNote),
                detail = uiText(R.string.diag_vulkan_init_detail),
                fixHint = uiText(R.string.diag_vulkan_init_hint),
            )
        }

        // Steamworks 32-bit / DRM / Auth failures
        if (lower.contains("detected 32-bit steam_api.dll")) {
            return DiagnosedCause(
                category = "steamworks_32bit",
                headline = uiText(R.string.diag_steam_bridge_32),
                detail = uiText(R.string.diag_steam_bridge_32_detail),
                fixHint = uiText(R.string.diag_steam_bridge_32_hint),
            )
        }
        if (lower.contains("steamapi_init") || lower.contains("steamapi_restartappifnecessary") ||
            lower.contains("steam bridge status=timeout") ||
            lower.contains("no steamclient021") ||
            lower.contains("steam not initialized")
        ) {
            return DiagnosedCause(
                category = "steamworks_init",
                headline = uiText(R.string.diag_steam_api),
                detail = uiText(R.string.diag_steam_api_detail),
                fixHint = uiText(R.string.diag_steam_api_hint),
            )
        }

        // Illegal instruction (SIGILL / 132)
        if (lower.contains("sigill") || lower.contains("exit_code=132") || lower.contains("signal=4")) {
            return DiagnosedCause(
                category = "sigill",
                headline = uiText(R.string.diag_illegal_instruction),
                detail = uiText(R.string.diag_illegal_instruction_detail),
                fixHint = uiText(R.string.diag_illegal_instruction_hint),
            )
        }

        // Segmentation fault / Access Violation (SIGSEGV / 139 / c0000005)
        if (lower.contains("sigsegv") || lower.contains("segmentation fault") ||
            lower.contains("exit_code=139") || lower.contains("signal=11") ||
            lower.contains("c0000005") || lower.contains("unhandled page fault")
        ) {
            val runtimeCue = when {
                lower.contains("luajit") || lower.contains("lua51") || lower.contains("0xe24c4a02") ->
                    uiText(R.string.diag_segfault_lua)
                lower.contains("unityplayer") || lower.contains("gameassembly") ->
                    uiText(R.string.diag_segfault_unity)
                lower.contains("liblunet-vfs") ->
                    uiText(R.string.diag_segfault_vfs)
                else ->
                    uiText(R.string.diag_segfault_detail)
            }
            return DiagnosedCause(
                category = "sigsegv",
                headline = uiText(R.string.diag_segfault),
                detail = runtimeCue,
                fixHint = uiText(R.string.diag_segfault_hint),
            )
        }

        // Abort (SIGABRT / 134)
        if (lower.contains("sigabrt") || lower.contains("exit_code=134") || lower.contains("signal=6") ||
            lower.contains("assertion") && lower.contains("failed")
        ) {
            return DiagnosedCause(
                category = "sigabrt",
                headline = uiText(R.string.diag_aborted),
                detail = uiText(R.string.diag_aborted_detail),
                fixHint = uiText(R.string.diag_aborted_hint),
            )
        }

        // Steam install script / redistributable hang
        if (lower.contains("processing install script") ||
            lower.contains("installscript.vdf") ||
            (lower.contains("vc_redist") &&
                (lower.contains("timeout") || lower.contains("stall") || lower.contains("hung")))
        ) {
            return DiagnosedCause(
                category = "steam_install_script_stall",
                headline = uiText(R.string.diag_steam_install_stalled),
                detail = uiText(R.string.diag_steam_install_detail),
                fixHint = uiText(R.string.diag_steam_install_hint),
            )
        }

        // Steam bootstrap updater offline / TLS CA bundle failure (exit 254 / http error 0)
        if (lower.contains("steam needs to be online to update") ||
            lower.contains("download failed: http error 0") ||
            (lower.contains("steam") && (lower.contains("code: some(254)") || lower.contains("exit_code=254")))
        ) {
            return DiagnosedCause(
                category = "steam_updater_network",
                headline = uiText(R.string.diag_steam_https),
                detail = uiText(R.string.diag_steam_https_detail),
                fixHint = uiText(R.string.diag_steam_https_hint),
            )
        }

        // Steam UI module load failure (missing GTK2 / NSS / NetworkManager libs in rootfs)
        if (lower.contains("failed to load steamui.so") ||
            lower.contains("libgtk-x11-2.0.so.0")
        ) {
            return DiagnosedCause(
                category = "steam_ui_libs_missing",
                headline = uiText(R.string.diag_steam_ui),
                detail = uiText(R.string.diag_steam_ui_detail),
                fixHint = uiText(R.string.diag_steam_ui_hint),
            )
        }

        // Android noexec shared-storage execution refusal
        if ((lower.contains("noexec") &&
                (lower.contains("eacces") || lower.contains("permission denied") || lower.contains("cannot execute"))) ||
            (lower.contains("execve") && lower.contains("eacces") &&
                (lower.contains("/storage") || lower.contains("/sdcard") || lower.contains("/emulated")))
        ) {
            return DiagnosedCause(
                category = "noexec_storage_eacces",
                headline = uiText(R.string.diag_noexec),
                detail = uiText(R.string.diag_noexec_detail),
                fixHint = uiText(R.string.diag_noexec_hint),
            )
        }

        // Black-screen / first-frame watchdog timeout
        if (lower.contains("present watchdog") ||
            lower.contains("first_frame_timeout") ||
            lower.contains("frame_stall") ||
            lower.contains("no_frames_presented")
        ) {
            return DiagnosedCause(
                category = "black_screen_watchdog",
                headline = uiText(R.string.diag_no_frame),
                detail = uiText(R.string.diag_no_frame_detail),
                fixHint = uiText(R.string.diag_no_frame_hint),
            )
        }

        // Compositor frame-content probe caught sustained all-black or all-white output
        if (lower.contains("frame-probe-alert") &&
            (lower.contains("allblack") || lower.contains("allwhite"))
        ) {
            val isWhite = lower.contains("allwhite")
            val kindLabel = if (isWhite) uiText(R.string.diag_all_white) else uiText(R.string.diag_all_black)
            return DiagnosedCause(
                category = "black_screen_content_probe",
                headline = uiText(R.string.diag_solid_frame, kindLabel),
                detail = uiText(R.string.diag_solid_frame_detail, kindLabel),
                fixHint = uiText(R.string.diag_solid_frame_hint),
            )
        }

        // Wine / FEX multithreaded CriticalSection 60s deadlock
        if (lower.contains("rtlpwaitforcriticalsection") && lower.contains("wait timed out")) {
            return DiagnosedCause(
                category = "wine_critical_section_deadlock",
                headline = uiText(R.string.diag_critical_section),
                detail = uiText(R.string.diag_critical_section_detail),
                fixHint = uiText(R.string.diag_critical_section_hint),
            )
        }

        // Wine sync / file-descriptor exhaustion (EMFILE / esync / ntsync)
        if (lower.contains("too many open files") ||
            lower.contains("emfile") ||
            (lower.contains("eventfd") && lower.contains("failed")) ||
            (lower.contains("lunet-ntsync") && (lower.contains("failed") || lower.contains("full") || lower.contains("error")))
        ) {
            return DiagnosedCause(
                category = "wine_sync_limit",
                headline = uiText(R.string.diag_handles_exhausted),
                detail = uiText(R.string.diag_handles_detail),
                fixHint = uiText(R.string.diag_handles_hint),
            )
        }

        // Visual Novel CJK locale / font missing
        if (lower.contains("shift_jis") ||
            lower.contains("cp932") ||
            (lower.contains("ja_jp") && (lower.contains("locale") || lower.contains("missing") || lower.contains("unsupported"))) ||
            (lower.contains("fontconfig") && (lower.contains("no matching") || lower.contains("cannot open font")))
        ) {
            return DiagnosedCause(
                category = "vn_cjk_locale_or_font",
                headline = uiText(R.string.diag_locale_missing),
                detail = uiText(R.string.diag_locale_detail),
                fixHint = uiText(R.string.diag_locale_hint),
            )
        }

        // Generic decoded signal / exit code fallback when status explicitly carries game_crashed
        val sigMatch = EXIT_SIGNAL_RE.find(rawText)
        if (sigMatch != null) {
            val sigNum = sigMatch.groupValues[1]
            val sigName = sigMatch.groupValues[2]
            return DiagnosedCause(
                category = "signal_$sigNum",
                headline = uiText(R.string.diag_signal, sigName, sigNum),
                detail = uiText(R.string.diag_signal_detail, sigName),
                fixHint = uiText(R.string.diag_signal_hint),
            )
        }
        val codeMatch = EXIT_CODE_RE.find(rawText)
        if (codeMatch != null && lower.contains("game_crashed")) {
            val code = codeMatch.groupValues[1]
            return DiagnosedCause(
                category = "exit_code_$code",
                headline = uiText(R.string.diag_exit_code, code),
                detail = uiText(R.string.diag_exit_code_detail, code),
                fixHint = uiText(R.string.diag_exit_code_hint),
            )
        }

        return null
    }
}
