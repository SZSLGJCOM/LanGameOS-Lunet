package com.langame.lunet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test

class EngineeringGuestEnvTest {
    @Before
    fun reset() {
        EngineeringGuestEnv.resetForTests()
    }

    @Test
    fun menuLaunchIgnoresPendingOverridesAndLeavesNextLaunchClean() {
        EngineeringGuestEnv.stageMemory(listOf(
            "LUNET_OFFICIAL_OPENTTD_DIR" to "/tmp/other",
            "LUNET_OFFICIAL_OPENTTD" to "1",
            "LUNET_GUEST_RUNTIME" to "native",
            "LUNET_X11_SHM_ANIM" to "1",
        ))
        val staged = EngineeringGuestEnv.parsePayload(requireNotNull(EngineeringGuestEnv.takeEncoded(menuOnly = true)))
        assertTrue(staged.rejected.isEmpty())
        assertEquals(mapOf(
            "LUNET_OPENTTD_MENU" to "1", "LUNET_OFFICIAL_OPENTTD" to "0",
            "LUNET_GUEST_RUNTIME" to "proot", "LUNET_X11_SHM_ANIM" to "0",
        ), staged.accepted.toMap())
        assertEquals(null, EngineeringGuestEnv.takeEncoded())
    }

    @Test
    fun whitelistAcceptsLunetPrefixAndRejectsOthers() {
        val result = EngineeringGuestEnv.classify(
            listOf(
                "LUNET_WSI_DMABUF_DEBUG" to "1",
                "LUNET_HOST_EXPORT_RETRY" to "1",
                "MESA_DEBUG" to "1",
                "PATH" to "/bin",
                "VK_ICD_FILENAMES" to "/tmp/icd.json",
                "lunet_lower" to "1",
                "LUNET_" to "1",
                "LUNET_OK" to "has\nnewline",
                "token" to "secret",
            )
        )
        assertEquals(
            listOf(
                "LUNET_WSI_DMABUF_DEBUG" to "1",
                "LUNET_HOST_EXPORT_RETRY" to "1",
            ),
            result.accepted,
        )
        val rejected = result.rejected.toSet()
        assertTrue(rejected.contains("MESA_DEBUG" to "prefix"))
        assertTrue(rejected.contains("PATH" to "prefix"))
        assertTrue(rejected.contains("VK_ICD_FILENAMES" to "prefix"))
        assertTrue(rejected.contains("lunet_lower" to "prefix"))
        assertTrue(rejected.contains("LUNET_" to "key"))
        assertTrue(rejected.contains("LUNET_OK" to "value"))
        assertTrue(rejected.contains("token" to "prefix"))
        val line = result.describe()
        assertTrue(line, line.contains("accepted=2"))
        assertTrue(line, line.contains("LUNET_WSI_DMABUF_DEBUG"))
        assertTrue(line, line.contains("MESA_DEBUG(prefix)"))
        assertFalse(line, line.contains("secret"))
    }

    @Test
    fun collectIgnoresControlKeysAndParsesGuestEnvPayload() {
        val result = EngineeringGuestEnv.collect(
            entries = listOf(
                "token" to "secret",
                "case" to "guest-env",
                "LUNET_WSI_DMABUF_DEBUG" to "1",
                "MESA_DEBUG" to "1",
            ),
            payload = "LUNET_HOST_EXPORT_RETRY=1\nPATH=/bin\n",
        )
        assertEquals(
            listOf(
                "LUNET_HOST_EXPORT_RETRY" to "1",
                "LUNET_WSI_DMABUF_DEBUG" to "1",
            ),
            result.accepted,
        )
        assertTrue(result.rejected.any { it.first == "PATH" && it.second == "prefix" })
        assertTrue(result.rejected.any { it.first == "MESA_DEBUG" && it.second == "prefix" })
        assertFalse(result.rejected.any { it.first == "token" })
        assertFalse(result.describe().contains("secret"))
    }

    @Test
    fun memoryBagIsOneShot() {
        EngineeringGuestEnv.stageMemory(listOf("LUNET_WSI_DMABUF_DEBUG" to "1"))
        assertEquals(listOf("LUNET_WSI_DMABUF_DEBUG" to "1"), EngineeringGuestEnv.takeMemory())
        assertTrue(EngineeringGuestEnv.takeMemory().isEmpty())
    }

    @Test
    fun encodeRoundtripKeepsWhitelistedPairsOnly() {
        val staged = EngineeringGuestEnv.classify(
            listOf("LUNET_WSI_DMABUF_DEBUG" to "1", "MESA_DEBUG" to "sigh")
        )
        val again = EngineeringGuestEnv.parsePayload(staged.encode())
        assertEquals(staged.accepted, again.accepted)
        assertTrue(again.rejected.isEmpty())
    }

    @Test
    fun steamUserArgsAcceptsOnlyWhitelistedWebhelperFlags() {
        val ok = EngineeringGuestEnv.classify(
            listOf(
                "LUNET_STEAM_USER_ARGS" to
                    "--in-process-gpu --enable-logging=stderr,--v=1 --enable-gpu-service-logging --vmodule=*/gpu/*=2,viz*=1",
            )
        )
        assertEquals(1, ok.accepted.size)
        assertTrue(ok.rejected.isEmpty())
        assertEquals(
            listOf(
                "--in-process-gpu",
                "--enable-logging=stderr",
                "--v=1",
                "--enable-gpu-service-logging",
                "--vmodule=*/gpu/*=2,viz*=1",
            ),
            EngineeringGuestEnv.splitSteamUserArgs(ok.accepted[0].second),
        )
        val cases = listOf(
            "--in-process-gpu --no-sandbox" to "arg:--no-sandbox",
            "--remote-debugging-port=9222" to "arg:--remote-debugging-port",
            "--v=10" to "arg:--v",
            "--vmodule=a=1," to "arg:--vmodule",
            "-gamepadui" to "arg:-gamepadui",
            "--enable-logging=/tmp/x" to "arg:--enable-logging",
        )
        for ((value, why) in cases) {
            val res = EngineeringGuestEnv.classify(listOf("LUNET_STEAM_USER_ARGS" to value))
            assertTrue(value, res.accepted.isEmpty())
            assertEquals(value, listOf("LUNET_STEAM_USER_ARGS" to why), res.rejected)
            assertFalse(res.describe().contains("9222"))
        }
    }

    @Test
    fun debugEnvKeysAcceptOnlyListedValues() {
        for (v in listOf("1", "client", "server")) {
            assertEquals(
                listOf("LUNET_DEBUG_WAYLAND_DEBUG" to v),
                EngineeringGuestEnv.classify(listOf("LUNET_DEBUG_WAYLAND_DEBUG" to v)).accepted,
            )
        }
        for (v in listOf("debug", "info", "warning", "fatal")) {
            assertEquals(
                listOf("LUNET_DEBUG_EGL_LOG_LEVEL" to v),
                EngineeringGuestEnv.classify(listOf("LUNET_DEBUG_EGL_LOG_LEVEL" to v)).accepted,
            )
        }
        val bad = EngineeringGuestEnv.classify(
            listOf(
                "LUNET_DEBUG_WAYLAND_DEBUG" to "all",
                "LUNET_DEBUG_EGL_LOG_LEVEL" to "verbose",
                "WAYLAND_DEBUG" to "1",
                "EGL_LOG_LEVEL" to "debug",
            )
        )
        assertTrue(bad.accepted.isEmpty())
        assertEquals(
            listOf(
                "LUNET_DEBUG_WAYLAND_DEBUG" to "value",
                "LUNET_DEBUG_EGL_LOG_LEVEL" to "value",
                "WAYLAND_DEBUG" to "prefix",
                "EGL_LOG_LEVEL" to "prefix",
            ),
            bad.rejected,
        )
    }

    @Test
    fun launchExtrasStageOnlyDebugKeysAndMergeIntoBag() {
        assertTrue(EngineeringGuestEnv.collectLaunchExtras { null }.accepted.isEmpty())
        EngineeringGuestEnv.stageMemory(listOf("LUNET_WSI_DMABUF_DEBUG" to "1"))
        val extras = mapOf(
            "LUNET_STEAM_USER_ARGS" to "--in-process-gpu",
            "LUNET_DEBUG_WAYLAND_DEBUG" to "client",
            "LUNET_STEAM_CEF_GPU" to "1",
        )
        val res = EngineeringGuestEnv.collectLaunchExtras { extras[it] }
        EngineeringGuestEnv.mergeMemory(res.accepted)
        assertEquals(
            listOf(
                "LUNET_WSI_DMABUF_DEBUG" to "1",
                "LUNET_STEAM_USER_ARGS" to "--in-process-gpu",
                "LUNET_DEBUG_WAYLAND_DEBUG" to "client",
            ),
            EngineeringGuestEnv.takeMemory(),
        )
    }

    @Test
    fun normalLaunchPreservesTheChosenRuntimeAndKeepsUnrelatedOptions() {
        EngineeringGuestEnv.stageMemory(listOf("LUNET_GUEST_RUNTIME" to "native", "LUNET_WSI_DMABUF_DEBUG" to "1"))
        assertEquals("LUNET_GUEST_RUNTIME=native\nLUNET_WSI_DMABUF_DEBUG=1\n", EngineeringGuestEnv.takeEncoded())
        assertEquals(null, EngineeringGuestEnv.takeEncoded())
        EngineeringGuestEnv.stageMemory(listOf("LUNET_GUEST_RUNTIME" to "proot"))
        assertEquals("LUNET_GUEST_RUNTIME=proot\n", EngineeringGuestEnv.takeEncoded())
    }

    @Test
    fun takeEncodedConsumesBagOnce() {
        EngineeringGuestEnv.stageMemory(listOf("LUNET_WSI_DMABUF_DEBUG" to "1"))
        assertEquals("LUNET_WSI_DMABUF_DEBUG=1\n", EngineeringGuestEnv.takeEncoded())
        assertEquals(null, EngineeringGuestEnv.takeEncoded())
    }
}
