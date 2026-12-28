package com.langame.lunet

import org.junit.Assert.*
import org.junit.Test

class GameRuntimeSetupTest {
    private fun item(slot: String, size: Long = 100L) = SetupItem(slot, "$slot-device", "1", size)
    private val driver = item("vulkanDriver").copy(downloaded = 25)
    private val steamRoot = item("rootfsSteam", 600)
    private val localRoot = item("rootfs", 300)
    private val wine = item("wine").copy(abi = "x86_64-linux")
    private val windows = listOf(wine, item("dxvk"), item("x86Emulator"))
    private val installOrder = listOf(item("dxvk"), item("x86Emulator"), wine)
    private val steam = RuntimeProfile("needsComponents", listOf(steamRoot, driver), optional = windows)
    private val local = RuntimeProfile("needsComponents", listOf(localRoot, driver) + windows)
    private val ready = RuntimeProfile("ready")
    private val active = (windows + driver).associate { it.slot to it.id }

    @Test fun firstUseDownloadsOnlyTheRequestedRuntimeAndResumesItsDriver() {
        val setup = GameRuntimeSetup(true, steam, local, emptyMap())
        val expected = mapOf(
            GameRuntime.SteamClient to listOf(driver, steamRoot),
            GameRuntime.SteamDirect to listOf(driver, steamRoot) + installOrder,
            GameRuntime.EpicClient to listOf(driver, steamRoot) + installOrder,
            GameRuntime.Local to listOf(driver, localRoot) + installOrder,
        )
        for ((game, files) in expected) {
            val plan = setup.plan(game) as SetupPlan.Install
            assertTrue(plan.canStart(10_000, verified = true, metered = false))
            assertEquals(files, plan.items)
            assertEquals(files.sumOf { it.size } - 25, SetupSpace.of(plan.items, 10_000).downloadBytes)
            assertEquals(files, SetupStorageReturn(plan, emptySet()).items)
        }
    }

    @Test fun catalogRequestsCoverMissingAndObsoleteSourcesOnly() {
        assertTrue(SetupPlan.NoCatalog.needsCatalog())
        assertTrue(SetupPlan.Blocked(listOf(SetupBlock("rootfsSteam", "noCandidate"))).needsCatalog())
        assertFalse(SetupPlan.Blocked(listOf(SetupBlock("rootfsSteam", "noSource"))).needsCatalog())
        assertFalse(SetupPlan.Ready.needsCatalog())
        assertFalse(SetupPlan.Unsupported.needsCatalog())
        assertFalse(SetupPlan.Install(listOf(driver)).needsCatalog())
    }

    @Test fun epicClientRequiresTheFullSystemAndWineEvenWithTheLocalSystemInstalled() {
        val setup = GameRuntimeSetup(true, steam, ready, active)
        assertEquals(SetupPlan.Ready, setup.plan(GameRuntime.Local))
        assertEquals(listOf(driver, steamRoot), (setup.plan(GameRuntime.EpicClient) as SetupPlan.Install).items)
        val noWine = GameRuntimeSetup(true, ready, local, mapOf("rootfsSteam" to steamRoot.id))
        assertEquals(installOrder, (noWine.plan(GameRuntime.EpicClient) as SetupPlan.Install).items)
        assertEquals(GuestSessionType.D3D11, GameRuntime.EpicClient.type)
    }

    @Test fun lowSpaceDefaultsToOnlyWhatTheCurrentEntryNeeds() {
        val setup = GameRuntimeSetup(true, steam, local, emptyMap())
        val plan = setup.plan(GameRuntime.Local) as SetupPlan.Install
        val enoughForLocal = SetupSpace.of(plan.items, 0).requiredBytes
        assertEquals(listOf(driver, localRoot) + installOrder, SetupStorageReturn(plan, emptySet()).items)
        assertEquals(listOf(steamRoot), plan.optional)
        assertEquals(plan.items + steamRoot, SetupStorageReturn(plan, setOf(steamRoot.id)).items)
        assertTrue(plan.canStart(enoughForLocal, verified = true, metered = false))
        assertFalse(plan.canStart(enoughForLocal - 1, verified = true, metered = false))
        assertFalse(plan.canStart(enoughForLocal, verified = false, metered = false))
        assertFalse(plan.canStart(enoughForLocal, verified = true, metered = true))
    }

    @Test fun aMissingSteamSourceCannotPreventLocalPlay() {
        val blocked = steam.copy(blocked = listOf(SetupBlock("rootfsSteam", "noSource")))
        val setup = GameRuntimeSetup(true, blocked, local, emptyMap())
        val plan = setup.plan(GameRuntime.Local) as SetupPlan.Install
        assertEquals(listOf(driver, localRoot) + installOrder, plan.items)
        assertTrue(plan.optional.isEmpty())
        assertEquals(SetupPlan.Blocked(blocked.blocked), setup.plan(GameRuntime.SteamClient))
        assertEquals(SetupPlan.Blocked(blocked.blocked), setup.plan(GameRuntime.SteamDirect))
    }

    @Test fun installedSteamCanAddTheSharedWindowsLayerWithoutTheLocalSystem() {
        val unavailable = local.copy(install = windows, blocked = listOf(SetupBlock("rootfs", "noCandidate")))
        val setup = GameRuntimeSetup(true, ready, unavailable, mapOf("vulkanDriver" to driver.id))
        assertEquals(SetupPlan.Ready, setup.plan(GameRuntime.SteamClient))
        assertEquals(SetupPlan.Install(installOrder), setup.plan(GameRuntime.SteamDirect))
        assertEquals(SetupPlan.Blocked(unavailable.blocked), setup.plan(GameRuntime.Local))
    }

    @Test fun missingWindowsFilesDoNotBlockTheSteamClientOrStartPartialDownloads() {
        val blocked = listOf(SetupBlock("wine", "noSource"))
        val incomplete = local.copy(install = local.install.filterNot { it.slot == "wine" }, blocked = blocked)
        val setup = GameRuntimeSetup(true, steam, incomplete, emptyMap())
        assertEquals(SetupPlan.Install(listOf(driver, steamRoot)), setup.plan(GameRuntime.SteamClient))
        assertEquals(SetupPlan.Blocked(blocked), setup.plan(GameRuntime.SteamDirect))
        assertEquals(SetupPlan.Blocked(blocked), setup.plan(GameRuntime.Local))
    }

    @Test fun preparedGamesDoNotTriggerSetupForAnotherEntryOrRequireAnOnlineCheck() {
        val setup = GameRuntimeSetup(true, ready, ready, active)
        for (game in GameRuntime.entries) assertEquals(SetupPlan.Ready, setup.plan(game))
        assertEquals(SetupPlan.Ready, GameRuntimeSetup(true, steam, ready, active).plan(GameRuntime.Local))
        val custom = GameRuntimeSetup(true, ready, local, mapOf("wine" to "my-wine", "vulkanDriver" to driver.id))
        assertEquals(SetupPlan.Ready, custom.plan(GameRuntime.SteamDirect))
    }

    @Test fun preferJustOneTranslationSystemAndDoNotRepeatAnInstalledOne() {
        val image = item("fexRootfs")
        val directory = item("fexRootfsDir")
        val profile = local.copy(optional = listOf(image, directory, item("fexDll"), item("vkd3d")))
        val setup = GameRuntimeSetup(true, steam, profile, emptyMap())
        val plan = setup.plan(GameRuntime.Local) as SetupPlan.Install
        assertTrue(directory in plan.items)
        assertFalse(item("fexDll") in plan.items + plan.optional)
        assertFalse(image in plan.items + plan.optional)
        val withImage = GameRuntimeSetup(true, steam, profile, mapOf(image.slot to image.id))
        val kept = withImage.plan(GameRuntime.Local) as SetupPlan.Install
        assertTrue((kept.items + kept.optional).none { it.slot.startsWith("fexRootfs") })
    }

    @Test fun armWineIncludesItsDllEvenWhenExtraPlatformsAreDeclined() {
        val arm = wine.copy(abi = "arm64ec-linux")
        val layer = listOf(arm, item("dxvk"), item("x86Emulator"))
        val localArm = local.copy(install = listOf(localRoot, driver) + layer,
            optional = listOf(item("fexRootfsDir"), item("fexDll")))
        val setup = GameRuntimeSetup(true, steam.copy(optional = layer), localArm, emptyMap())
        for (game in listOf(GameRuntime.Local, GameRuntime.SteamDirect)) {
            val plan = setup.plan(game) as SetupPlan.Install
            assertTrue(item("fexDll") in plan.items)
            assertFalse(item("fexRootfsDir") in plan.items + plan.optional)
            assertEquals(arm, plan.items.last())
        }
    }

    @Test fun nativeWineUsesItsOwnTranslatorAndRepairsAnInterruptedDxvkInstall() {
        val mobile = item("wine").copy(abi = "arm64ec-linux")
        val dxvk = item("dxvk")
        val profile = local.copy(install = listOf(localRoot, driver, mobile, dxvk), emulatorRequired = false,
            optional = listOf(item("fexDll"), item("fexRootfsDir")))
        val setup = GameRuntimeSetup(true, steam, profile, emptyMap())
        assertEquals(listOf(driver, localRoot, dxvk, mobile), (setup.plan(GameRuntime.Local) as SetupPlan.Install).items)
        assertEquals(listOf(driver, steamRoot, dxvk, mobile), (setup.plan(GameRuntime.SteamDirect) as SetupPlan.Install).items)
        val interrupted = GameRuntimeSetup(true, ready, profile.copy(install = listOf(localRoot, dxvk)),
            mapOf("wine" to mobile.id, "vulkanDriver" to driver.id))
        assertEquals(listOf(dxvk), (interrupted.plan(GameRuntime.SteamDirect) as SetupPlan.Install).items)
        val active = mapOf("wine" to mobile.id, "dxvk" to dxvk.id)
        val installed = GameRuntimeSetup(true, ready, ready.copy(emulatorRequired = false), active)
        assertEquals(WineLayerState.Ready(active), installed.windows)
        assertEquals(SetupPlan.Ready, installed.plan(GameRuntime.EpicClient))
    }

    @Test fun interruptedSteamDirectInstallationResumesOnlyTheMissingFiles() {
        val part = item("x86Emulator").copy(downloaded = 30)
        val remaining = local.copy(install = listOf(localRoot, wine, part))
        val setup = GameRuntimeSetup(true, ready, remaining, mapOf("vulkanDriver" to driver.id, "dxvk" to "installed"))
        val plan = setup.plan(GameRuntime.SteamDirect) as SetupPlan.Install
        assertEquals(listOf(part, wine), plan.items)
        assertEquals(170L, SetupSpace.of(plan.items, 1000).downloadBytes)
        assertEquals(listOf(localRoot), plan.optional)
    }

    @Test fun freshInstallCanPrepareADriverButFailedProbesAndUnsupportedDevicesStayBlocked() {
        val supported = RuntimeProfile("needsComponents")
        val absent = GameRuntimeSetup(false, supported, supported, emptyMap())
        assertTrue(absent.needsDriver)
        assertEquals(SetupPlan.NoCatalog, absent.plan(GameRuntime.Local))
        val none = GpuProbeResult(GpuCapabilityProbe.ROUTE_NONE, routeFailed = false, supportCode = 0)
        assertEquals(HomeUiFormat.DesktopKind.NeedComponents, HomeUiFormat.classify(none, false, absent.needsDriver))
        val fresh = GameRuntimeSetup(true, steam, local, emptyMap())
        assertTrue(fresh.needsDriver)
        assertEquals(HomeUiFormat.DesktopKind.Unsupported, HomeUiFormat.classify(none.copy(routeFailed = true), false, fresh.needsDriver))
        val installed = GameRuntimeSetup(true, ready, ready, active)
        assertFalse(installed.needsDriver)
        assertEquals(HomeUiFormat.DesktopKind.Unsupported, HomeUiFormat.classify(none, true, installed.needsDriver))
        val invalid = RuntimeProfile("unsupported")
        val unsupported = GameRuntimeSetup(false, invalid, invalid, emptyMap())
        assertFalse(unsupported.needsDriver)
        for (game in GameRuntime.entries) assertEquals(SetupPlan.Unsupported, unsupported.plan(game))
    }

    @Test fun steamPrimaryActionReflectsWhatTheDeviceCanDo() {
        val missing = HomeUiFormat.DesktopKind.NeedComponents
        val blocked = HomeUiFormat.DesktopKind.Unsupported
        assertEquals(HomeUiFormat.SteamAction.InstallDriver, HomeUiFormat.steamAction(missing, true, false))
        assertEquals(HomeUiFormat.SteamAction.Open, HomeUiFormat.steamAction(missing, false, false))
        assertEquals(HomeUiFormat.SteamAction.Retry, HomeUiFormat.steamAction(blocked, true, true))
        assertEquals(HomeUiFormat.SteamAction.Stream, HomeUiFormat.steamAction(blocked, false, false))
        assertEquals(HomeUiFormat.SteamAction.Open, HomeUiFormat.steamAction(HomeUiFormat.DesktopKind.Ready, false, false))
    }

    @Test fun supportedChipWithoutADownloadSourceGetsARepairMessageAndNoInstall() {
        val missingSource = listOf(SetupBlock("vulkanDriver", "noSource"))
        val setup = GameRuntimeSetup(true, steam.copy(install = listOf(steamRoot), blocked = missingSource),
            local.copy(install = listOf(localRoot) + windows, blocked = missingSource), emptyMap())
        assertTrue(setup.needsDriver)
        for (game in GameRuntime.entries) assertEquals(SetupPlan.Blocked(missingSource), setup.plan(game))
        assertTrue(ComponentSetupText.gameBlocked(missingSource).contains("检查更新"))
        assertTrue(ComponentSetupText.gameBlocked(listOf(SetupBlock("vulkanDriver", "noCandidate"))).contains("图形驱动"))
        assertFalse(ComponentSetupText.gameBlocked(listOf(SetupBlock("dxvk", "noCandidate"))).contains("DXVK"))
    }

    @Test fun normalDownloadCopyDoesNotAskPlayersToChooseTranslationLayers() {
        val plan = GameRuntimeSetup(true, steam, local, emptyMap()).plan(GameRuntime.SteamClient) as SetupPlan.Install
        val text = ComponentSetupText.gameOverview(SetupSpace.of(plan.items + plan.optional, 10_000)) +
            ComponentSetupText.extraSupport(plan.optional) + ComponentSetupText.gameStep(1, 6, driver)
        assertTrue(text.contains("共用"))
        assertTrue(text.contains("图形驱动"))
        assertTrue(text.contains("本地"))
        for (term in listOf("Wine", "FEX", "DXVK", "组件", "rootfs")) assertFalse(text.contains(term))
    }
}
