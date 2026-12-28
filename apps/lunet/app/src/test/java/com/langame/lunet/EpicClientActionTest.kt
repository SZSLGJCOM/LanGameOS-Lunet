package com.langame.lunet

import java.io.File
import java.nio.ByteBuffer
import java.nio.ByteOrder
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

class EpicClientActionTest {
    @get:Rule val folder = TemporaryFolder()

    @Test fun onlyKnownLauncherLocationsInTheSelectedPrefixAreUsed() {
        val shared = folder.newFolder("vkcube").canonicalFile
        val separate = folder.newFolder("vkcube.games", "epic-game").canonicalFile
        val win = "Program Files (x86)/Epic Games/Launcher/Portal/Binaries/Win64/EpicGamesLauncher.exe"
        val client = File(shared, "drive_c/$win")
        checkNotNull(client.parentFile).mkdirs()
        client.writeText("invalid")
        assertNull(EpicClientFiles.launcher(shared))
        client.writeBytes(ByteArray(128).apply {
            set(0, 'M'.code.toByte()); set(1, 'Z'.code.toByte()); set(60, 64)
            set(64, 'P'.code.toByte()); set(65, 'E'.code.toByte())
        })
        assertNull(EpicClientFiles.launcher(separate))
        val installed = EpicClientFiles.launcher(shared)
        assertEquals("C:\\" + win.replace('/', '\\'), installed)
        val info = EpicClientInfo(false, installed, null)
        assertEquals(listOf("/opt/lunet/bin/lunet-wine", installed), EpicClientAction.Library(info).argv())
        assertThrows(IllegalStateException::class.java) { EpicClientAction.Launch(info).argv() }
    }

    @Test fun launcherAndGameHaveDifferentLifecycleButShareASettingsKey() {
        val title = DirectTitle(TitleSource.Epic, folder.root, "Sample")
        val client = title.copy(epicTicket = "client-once")
        val install = title.copy(epicTicket = EpicClientAction.INSTALL_TICKET + "once")
        val launch = title.copy(epicTicket = "launch-once")
        assertTrue(title.isGame)
        assertTrue(launch.isGame)
        assertFalse(client.isGame)
        assertFalse(install.isGame)
        assertEquals(HomeUiText.takeoverEpicInstaller, SessionTakeoverPolicy.d3d11LaunchingLabel(install))
        assertEquals(HomeUiText.takeoverEpicClient, SessionTakeoverPolicy.d3d11LaunchingLabel(client))
        assertEquals(HomeUiText.takeoverDirect, SessionTakeoverPolicy.d3d11LaunchingLabel(launch))
        assertEquals(HomeUiText.takeoverDisplay, SessionTakeoverPolicy.d3d11LaunchingLabel(null))
        val delayed = SessionTakeoverPolicy.launchingLabel(HomeUiText.takeoverEpicInstaller, 60_000)
        assertTrue(delayed.contains("取消") && delayed.contains("重试"))
        assertThrows(IllegalStateException::class.java) { install.guestJson() }
        assertEquals(title.settingsKey(), client.settingsKey())
        assertEquals(title.settingsKey(), launch.settingsKey())
        assertThrows(IllegalStateException::class.java) { client.guestJson() }
        val url = "com.epicgames.launcher://apps/ns%3Aitem%3ASample?action=launch"
        assertEquals(listOf("/opt/lunet/bin/lunet-wine", "start", "/wait", url),
            EpicClientAction.Launch(EpicClientInfo(false, "C:\\EpicGamesLauncher.exe", url)).argv())
    }

    private fun packageBytes(): ByteArray {
        val data = ByteBuffer.allocate(1024)
        data.putLong(0, 0xd0cf11e0a1b11ae1UL.toLong())
        data.put(512 + 66, 5)
        data.putLong(512 + 80, 0x84100c0000000000UL.toLong())
        data.putLong(512 + 88, 0xc000000000000046UL.toLong())
        data.order(ByteOrder.LITTLE_ENDIAN).putShort(30, 9)
        return data.array()
    }

    @Test fun installerIsPrivateBoundedToOneGuestAndNeverReplacesExistingPackages() {
        val root = folder.root
        val packageData = packageBytes()
        assertThrows(IllegalStateException::class.java) {
            EpicClientFiles.stage(root, packageData.inputStream(), official = EpicBootstrap.Package.Launcher) { true }
        }
        assertThrows(IllegalStateException::class.java) {
            EpicClientFiles.stage(root, packageData.inputStream(), official = EpicBootstrap.Package.MonoArm64) { true }
        }
        val first = EpicClientFiles.stage(root, packageData.inputStream()) { true }
        val next = EpicClientFiles.stage(root, packageData.inputStream()) { true }
        assertNotEquals(first, next)
        assertArrayEquals(packageData, first.readBytes())
        assertEquals(File(root.canonicalFile, "guest/run"), first.parentFile)
        assertThrows(IllegalArgumentException::class.java) { EpicClientFiles.staged(root, "../Game.exe") }
        val userFile = File(first.parentFile, "EpicInstaller.msi").apply { writeText("not ours") }
        assertTrue(first.setLastModified(1L))
        assertTrue(userFile.setLastModified(1L))
        EpicClientFiles.discardStale(root)
        assertFalse(first.exists())
        assertArrayEquals(packageData, next.readBytes())
        assertEquals("not ours", userFile.readText())
    }

    @Test fun cancellationInvalidHeaderWrongPackageAndOutOfBoundsDirectoryLeaveNoInstaller() {
        val root = folder.root
        val input = packageBytes().inputStream()
        assertThrows(IllegalStateException::class.java) { EpicClientFiles.stage(root, input) { input.available() > 0 } }
        for (bytes in listOf(ByteArray(128), packageBytes().apply { set(512 + 80, 0) }, packageBytes().apply { set(48, 20) })) {
            assertThrows(IllegalArgumentException::class.java) { EpicClientFiles.stage(root, bytes.inputStream()) { true } }
        }
        assertTrue(File(root, "guest/run").listFiles()!!.isEmpty())
    }
}
