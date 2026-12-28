package com.langame.lunet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class GuestErrorDiagnoserTest {
    @Test
    fun audioBackendNamesAloneDoNotMaskOtherFailures() {
        val cause = GuestErrorDiagnoser.diagnose("ALCwasapi initialized\nD3D11: VK_ERROR_DEVICE_LOST")
        assertEquals("gpu_device_lost", cause?.category)
        val alsa = requireNotNull(GuestErrorDiagnoser.diagnose("lunet-alsa-ioplug: open failed: no audio backend"))
        assertEquals("audio_init", alsa.category)
        assertFalse(alsa.headline.contains("0x8889000f"))
        assertFalse(alsa.fixHint.contains("LUNET_"))
    }

    @Test
    fun diagnosesAudioWasapi0x8889000fError() {
        val cause = GuestErrorDiagnoser.diagnose(
            "AL lib: (EE) ALCwasapiPlayback_resetProxy: Failed to initialize audio client: 0x8889000f",
        )
        assertNotNull(cause)
        assertEquals("audio_init", cause!!.category)
        assertTrue(cause.headline.contains("0x8889000f"))
        assertFalse(cause.isSystemReclaim)
    }

    @Test
    fun extractsExactMissingWindowsDllAndRuntimeFamily() {
        val vc = GuestErrorDiagnoser.diagnose(
            "err:module:import_dll Library VCRUNTIME140_1.dll (which is needed by L\"game.exe\") not found",
        )
        assertNotNull(vc)
        assertEquals("missing_dll", vc!!.category)
        assertTrue(vc.headline.contains("VCRUNTIME140_1.dll"))
        assertTrue(vc.detail.contains("Visual C++"))

        val mf = GuestErrorDiagnoser.diagnose("Failed to load mfplat.dll (c0000135)")
        assertNotNull(mf)
        assertTrue(mf!!.headline.contains("mfplat.dll"))
        assertTrue(mf.detail.contains("Media Foundation"))
    }

    @Test
    fun diagnosesVulkanDxvkAndDeviceLostFailures() {
        val init = GuestErrorDiagnoser.diagnose(
            "err:   DxvkInstance: Failed to create instance\nerr:   D3D11CreateDevice: Failed to create a DXGI factory",
        )
        assertNotNull(init)
        assertEquals("vulkan_init_failed", init!!.category)

        val lost = GuestErrorDiagnoser.diagnose("err:   D3D11: VK_ERROR_DEVICE_LOST during submit")
        assertNotNull(lost)
        assertEquals("gpu_device_lost", lost!!.category)
    }

    @Test
    fun diagnosesRecordedResourceReclaims() {
        val lmkd = GuestErrorDiagnoser.diagnose(
            "ApplicationExitInfo\nreason=3 (REASON_LOW_MEMORY / low_memory)\nstatus=0",
        )
        assertNotNull(lmkd)
        assertEquals("system_lmkd", lmkd!!.category)
        assertTrue(lmkd.isSystemReclaim)

        val phantom = GuestErrorDiagnoser.diagnose(
            "ApplicationExitInfo\nreason=9 (REASON_EXCESSIVE_RESOURCE_USAGE / excessive_resource_usage)\ndescription=excessive cpu / phantom",
        )
        assertNotNull(phantom)
        assertEquals("system_resource_limit", phantom!!.category)
        assertTrue(phantom.isSystemReclaim)
    }

    @Test
    fun diagnosesSeccompSigsysSigkillAndLuajitSegv() {
        val sigsys = GuestErrorDiagnoser.diagnose("game_crashed exit_code=159 signal=31 (SIGSYS)")
        assertNotNull(sigsys)
        assertEquals("seccomp_sigsys", sigsys!!.category)

        val killed = GuestErrorDiagnoser.diagnose("game_crashed exit_code=137 signal=9 (SIGKILL)")
        assertNotNull(killed)
        assertEquals("guest_sigkill", killed!!.category)
        assertFalse(killed.isSystemReclaim)
        assertTrue(killed.detail.contains("无法确定"))
        assertNull(GuestErrorDiagnoser.diagnose("/games/Phantom Liberty"))

        val luajit = GuestErrorDiagnoser.diagnose(
            "lunet-wine: luajit runtime detected -> setting FEX_SMCCHECKS=0\nSegmentation fault",
        )
        assertNotNull(luajit)
        assertEquals("sigsegv", luajit!!.category)
        assertTrue(luajit.detail.contains("LuaJIT"))
    }

    @Test
    fun diagnoses32BitSteamApiAndArchMismatch() {
        val steam32 = GuestErrorDiagnoser.diagnose(
            "lunet-wine: detected 32-bit steam_api.dll (64-bit bridge only; use Steam client if SteamAPI_Init fails)",
        )
        assertNotNull(steam32)
        assertEquals("steamworks_32bit", steam32!!.category)

        val arch = GuestErrorDiagnoser.diagnose("wine: STATUS_INVALID_IMAGE_FORMAT (0xc000007b)")
        assertNotNull(arch)
        assertEquals("arch_mismatch", arch!!.category)
    }

    @Test
    fun diagnosesMediaFoundationVideoCodecAndSteamClient021() {
        val mfVideo = GuestErrorDiagnoser.diagnose(
            "WindowsVideoMedia error 0xc00d36bb while reading archive:/CAB-4298a10e/CAB.resource\nContext: CreateObjectFromByteStream",
        )
        assertNotNull(mfVideo)
        assertEquals("media_foundation_codec", mfVideo!!.category)
        assertTrue(mfVideo.headline.contains("0xc00d36bb"))
        assertTrue(mfVideo.detail.contains("winegstreamer"))

        val steamClient = GuestErrorDiagnoser.diagnose(
            "Steamworks failed to initialize. Error: System.Exception: SteamApi_Init failed with FailedGeneric - error: No SteamClient021\nSteam not initialized. Quitting game.",
        )
        assertNotNull(steamClient)
        assertEquals("steamworks_init", steamClient!!.category)
    }

    @Test
    fun diagnosesFexWow64SteamInstallNoexecWatchdogAndVnLocale() {
        val fexDll = GuestErrorDiagnoser.diagnose("err:module:import_dll Failed to load libarm64ecfex.dll")
        assertNotNull(fexDll)
        assertEquals("wow64_fex_dll_missing", fexDll!!.category)

        val installStall = GuestErrorDiagnoser.diagnose("Steam stuck at Processing install script (installscript.vdf)")
        assertNotNull(installStall)
        assertEquals("steam_install_script_stall", installStall!!.category)

        val noexec = GuestErrorDiagnoser.diagnose("execve(/storage/emulated/0/Games/game.bin) failed: EACCES (noexec)")
        assertNotNull(noexec)
        assertEquals("noexec_storage_eacces", noexec!!.category)

        val watchdog = GuestErrorDiagnoser.diagnose("present watchdog triggered: first_frame_timeout after 30s")
        assertNotNull(watchdog)
        assertEquals("black_screen_watchdog", watchdog!!.category)

        val vnLocale = GuestErrorDiagnoser.diagnose("fontconfig error: cannot open font for Shift_JIS / ja_JP locale")
        assertNotNull(vnLocale)
        assertEquals("vn_cjk_locale_or_font", vnLocale!!.category)

        val contentProbe = GuestErrorDiagnoser.diagnose(
            "lunet-present: frame-probe-alert kind=AllBlack consecutive=3 avg_luma=0 hash=0x1234",
        )
        assertNotNull(contentProbe)
        assertEquals("black_screen_content_probe", contentProbe!!.category)

        val eac = GuestErrorDiagnoser.diagnose(
            "Easy Anti-Cheat Launch Error: Failed to initialize Wine helper buffer (exit 201)",
        )
        assertNotNull(eac)
        assertEquals("anti_cheat_eac_wine_buffer", eac!!.category)
        assertTrue(eac.fixHint.contains("Lunet Host"))
        assertTrue(eac.fixHint.contains(HomeUiText.streamTitle))

        val battleye = GuestErrorDiagnoser.diagnose("BEService launch blocked: BattlEye initialization failed")
        assertNotNull(battleye)
        assertEquals("anti_cheat_battleye", battleye!!.category)
        assertEquals(eac.fixHint, battleye.fixHint)
    }

    @Test
    fun diagnosesUe5Dx12VramGpuCrashAndCriticalSectionDeadlock() {
        val sm6 = GuestErrorDiagnoser.diagnose(
            "DX12 is not supported on your system. Try running without the -dx12 or -d3d12 command line argument.",
        )
        assertNotNull(sm6)
        assertEquals("ue5_dx12_sm6_unsupported", sm6!!.category)

        val vram = GuestErrorDiagnoser.diagnose(
            "LowLevelFatalError: Out of video memory trying to allocate a rendering resource.",
        )
        assertNotNull(vram)
        assertEquals("ue5_vram_exhausted", vram!!.category)

        val crash = GuestErrorDiagnoser.diagnose(
            "The UE-Game Game has crashed and will close\nLowLevelFatalError [File:Unknown] D3D12RHI GPU Crashed or D3D Device Removed (DXGI_ERROR_DEVICE_HUNG)",
        )
        assertNotNull(crash)
        assertEquals("ue5_d3d12_gpu_crash", crash!!.category)

        val deadlock = GuestErrorDiagnoser.diagnose(
            "0298:err:sync:RtlpWaitForCriticalSection section 0000007FC462CC68 \"?\" wait timed out in thread 0298, blocked by 0294, retrying (60 sec)",
        )
        assertNotNull(deadlock)
        assertEquals("wine_critical_section_deadlock", deadlock!!.category)
    }

    @Test
    fun diagnosesPanvkOomVkd3dDeviceLostBinkCodecAndSyncLimit() {
        val panvkOom = GuestErrorDiagnoser.diagnose(
            "panvk: kbase_mem_alloc failed: Out of memory (ENOMEM) during texture upload",
        )
        assertNotNull(panvkOom)
        assertEquals("panvk_kbase_oom", panvkOom!!.category)

        val vkd3dLost = GuestErrorDiagnoser.diagnose(
            "err:   vkd3d_queue_submit: Failed to submit command buffer, vr VK_ERROR_DEVICE_LOST",
        )
        assertNotNull(vkd3dLost)
        assertEquals("vkd3d_device_lost", vkd3dLost!!.category)

        val codec = GuestErrorDiagnoser.diagnose(
            "err:gstreamer:winegstreamer_init missing gstreamer plugin for H.264 cutscene",
        )
        assertNotNull(codec)
        assertEquals("media_codec_missing", codec!!.category)

        val emfile = GuestErrorDiagnoser.diagnose(
            "esync: eventfd failed: Too many open files (EMFILE)",
        )
        assertNotNull(emfile)
        assertEquals("wine_sync_limit", emfile!!.category)
    }

    @Test
    fun diagnosesSteamUpdaterNetworkAndTlsExit254() {
        val http0 = GuestErrorDiagnoser.diagnose(
            "Steam: Download failed: http error 0\nSteam needs to be online to update.",
        )
        assertNotNull(http0)
        assertEquals("steam_updater_network", http0!!.category)
        assertTrue(http0.headline.contains("HTTPS"))

        val exit254 = GuestErrorDiagnoser.diagnose(
            "SpawnFailed: steam guest exited Failed { code: Some(254) }\nlunet-gl-gate: decision=zink",
        )
        assertNotNull(exit254)
        assertEquals("steam_updater_network", exit254!!.category)

        val steamUi = GuestErrorDiagnoser.diagnose(
            "dlmopen /opt/steam/steamrtarm64/steamui.so failed: libgtk-x11-2.0.so.0: cannot open shared object file\nFatal error: Failed to load steamui.so",
        )
        assertNotNull(steamUi)
        assertEquals("steam_ui_libs_missing", steamUi!!.category)
    }

    @Test
    fun returnsNullForBlankOrUnrecognizedLogs() {
        assertNull(GuestErrorDiagnoser.diagnose(null))
        assertNull(GuestErrorDiagnoser.diagnose("   "))
        assertNull(GuestErrorDiagnoser.diagnose("normal info log line"))
    }
}
