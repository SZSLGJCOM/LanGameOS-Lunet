package com.langame.lunet

import java.io.File
import org.junit.Assert.*
import org.junit.Test

class EpicStoreTest {
    private val prefix = File("prefix")
    private val installed = EpicInstall("a", "A", "ns", "c1", "1.0", 512, File("installed"), true)
    private val game = EpicCatalogEntry("a", "Game A", "ns", "c1", null, owned = true, clientLibrary = true)
    private val second = game.copy(appName = "b", title = "Game B")
    private val other = game.copy(appName = "c", owned = false, clientLibrary = false)
    private val empty = TitleScan(emptyList(), emptyList())

    @Test fun deriveInstallActionOnlyFromTheCanonicalActivationForTheSameTitle() {
        val launch = "com.epicgames.launcher://apps/ns%3Ac1%3Aa?action=launch"
        assertEquals("com.epicgames.launcher://apps/ns%3Ac1%3Aa?action=install",
            EpicProduct.fromActivation(launch, "a")?.installUri())
        assertNull(EpicProduct.fromActivation(launch, "b"))
        for (invalid in listOf(null, "$launch&extra=1", "ns%3Ac1%3Aa", launch.replace("ns", "other/file"),
                launch.replace("c1", "a%3Ab"), launch.replace("launch", "install"))) {
            assertNull(EpicProduct.fromActivation(invalid, "a"))
        }
    }

    @Test fun suggestionsAreNotEntitlementsAndTheClientOwnsTheInstalledCopy() {
        val result = EpicStore.merge(empty, prefix, EpicInstallScan(listOf(installed), 1),
            listOf(other), listOf(game, second, other), launcher = true)
        assertEquals(listOf("a", "b"), result.rows.map { it.id })
        val (a, b) = result.rows
        assertEquals("Game A", a.title)
        assertFalse(HomeTitles.canLaunch(a))
        assertEquals("Epic 已安装", HomeWall.titleCard(a, 0).blockedReason)
        assertEquals("未安装 · Epic 已购库", HomeWall.titleCard(b, 0).blockedReason)
        assertFalse(HomeWall.titleCard(a, 0).needsAttention)
        assertFalse(HomeWall.titleCard(b, 0).needsAttention)
        assertEquals(EpicGameAction.Launch, a.epicAction)
        val install = requireNotNull(b.epicAction)
        assertEquals("通过 Epic 安装", install.label)
        assertFalse(install.opensManagement)
        assertEquals(2, result.epic!!.owned)
        assertEquals(1, result.epic.invalid)
        assertEquals("com.epicgames.launcher://apps/ns%3Ac1%3Aa?action=launch", a.epic!!.product!!.launchUri())
    }

    @Test fun independentlyImportedCopyKeepsItsPathAndLaunchPolicy() {
        val direct = TitleRow(TitleSource.Epic, File("library"), "a", "My game", "local", launchable = true)
        val local = empty.copy(rows = listOf(direct), failure = "external missing")
        val merged = EpicStore.merge(local, prefix, EpicInstallScan(listOf(installed)), emptyList(), listOf(game), true)
        val row = merged.rows.single()
        assertEquals(direct, row.copy(epic = null))
        assertTrue(HomeTitles.canLaunch(row))
        assertTrue(row.epic!!.imported)
        assertTrue(HomeWall.titleCard(row.copy(launchable = false, error = "missing_exe"), 0).needsAttention)
        assertNull(row.epicAction)
        val required = requireNotNull(row.copy(launchable = false, error = "launcher_required").epicAction)
        assertEquals(EpicGameAction.Launcher, required)
        assertTrue(required.opensManagement)
        assertEquals(installed.directory, row.epic.install!!.directory)
        assertEquals(local.failure, merged.failure)
    }

    @Test fun pendingInstallCannotLaunchAndConflictingMetadataIsExcluded() {
        val partial = installed.copy(complete = false)
        val result = EpicStore.merge(empty, prefix, EpicInstallScan(listOf(partial)), emptyList(),
            listOf(game.copy(namespace = "different")), true)
        val row = result.rows.single()
        assertNull(row.epic!!.metadata)
        assertEquals("安装未完成", row.epic.label)
        assertTrue(HomeWall.titleCard(row, 0).needsAttention)
        val library = requireNotNull(row.epicAction)
        assertEquals("打开 Epic 游戏库", library.label)
        assertTrue(library.opensManagement)
        assertEquals(1, result.epic!!.pending)
        assertFalse(HomeTitles.canLaunch(row))
    }

    @Test fun emptySnapshotCoverUsesOnlyExactCatalogArtAndKeepsItsOwnMetadata() {
        val url = "https://cdn1.epicgames.com/ns/c1/tall.png"
        val artwork = game.copy(title = "Store", coverUrl = url, owned = false, clientLibrary = false)
        val owned = game.copy(clientLibrary = false)
        val conflict = artwork.copy(namespace = "other", coverUrl = "https://cdn1.epicgames.com/other.png")
        val result = EpicStore.merge(empty, prefix, EpicInstallScan(emptyList()),
            listOf(artwork, conflict), listOf(owned, second), true)
        val (a, b) = result.rows
        assertEquals(EpicProduct("ns", "c1", "a"), a.epicProduct)
        assertEquals(url, a.epicCoverUrl)
        assertEquals(owned.copy(coverUrl = url), a.epic!!.metadata)
        assertEquals(EpicGameAction.Install, a.epicAction)
        assertNull(b.epicCoverUrl)
    }

    @Test fun importedCopyNeverBorrowsAnInstallationIdentityOrAConflictingCover() {
        val product = EpicProduct("ns", "other", "a")
        val own = game.copy(catalogId = "other", owned = false, clientLibrary = false,
            coverUrl = "https://cdn1.epicgames.com/other.png")
        val client = game.copy(coverUrl = "https://cdn1.epicgames.com/c1.png")
        val direct = TitleRow(TitleSource.Epic, File("library"), "a", "Imported", "local", launchable = true)
        fun merge(row: TitleRow) = EpicStore.merge(empty.copy(rows = listOf(row)), prefix,
            EpicInstallScan(listOf(installed)), listOf(own), listOf(client), true).rows.single()
        val imported = merge(direct.copy(manifestProduct = product))
        assertEquals(product, imported.epicProduct)
        assertEquals(own.coverUrl, imported.epicCoverUrl)
        assertNull(imported.epic!!.install)
        assertTrue(HomeTitles.canLaunch(imported))
        assertNull(imported.epicAction)
        val unknown = merge(direct)
        assertNull(unknown.epicProduct)
        assertNull(unknown.epicCoverUrl)
        assertNull(unknown.epic!!.metadata)
    }

    @Test fun incompleteInstallationIdentityDoesNotBorrowAnOwnedProduct() {
        val noId = installed.copy(catalogId = null)
        val owned = game.copy(coverUrl = "https://cdn1.epicgames.com/cover.png")
        val row = EpicStore.merge(empty, prefix, EpicInstallScan(listOf(noId)), emptyList(), listOf(owned), true).rows.single()
        assertNull(row.epicProduct)
        assertNull(row.epicCoverUrl)
        assertEquals(EpicGameAction.Library, row.epicAction)
    }

    @Test fun installAndBrowseUseOnlyFixedVerbsAndValidatedTriplets() {
        for (unsafe in listOf("", "../bad", "x?ac=y", "a%3Ac", "x:y", "a&silent=true", "-arg", "x".repeat(256))) {
            assertNull(EpicProduct.from(unsafe, "c", "a"))
            assertNull(EpicProduct.from("n", unsafe, "a"))
            assertNull(EpicProduct.from("n", "c", unsafe))
        }
        val product = EpicProduct("n", "c", "Example.01")
        val info = EpicClientInfo(false, "C:\\Epic Games\\EpicGamesLauncher.exe", null, product)
        assertEquals(listOf("/opt/lunet/bin/lunet-wine", info.executable,
            "com.epicgames.launcher://apps/n%3Ac%3AExample.01?action=install"), EpicClientAction.Download(info).argv())
        assertEquals("com.epicgames.launcher://store/library", EpicClientAction.Browse(info).argv().last())
        assertThrows(IllegalStateException::class.java) { EpicClientAction.Launch(info).argv() }
        assertThrows(IllegalStateException::class.java) { EpicClientAction.Download(info.copy(download = null)).argv() }
    }

    @Test fun launcherControlAndCloudOnlyPlayAreDistinctFromDirectStarts() {
        val direct = DirectTitle(TitleSource.Epic, prefix, "a")
        val cloud = direct.copy(epicTicket = EpicClientAction.CLOUD_TICKET + "nonce")
        assertTrue(cloud.isGame)
        assertFalse(cloud.useSaveMirror)
        assertTrue(direct.useSaveMirror)
        assertTrue(direct.copy(epicTicket = "launch-nonce").useSaveMirror)
        assertFalse(direct.copy(id = EpicStore.CLIENT, epicTicket = "client-nonce").isGame)
        assertFalse(EpicProduct.validId(EpicStore.CLIENT))
    }

    @Test fun noFilesAndIncompleteVerificationNeverReportSuccess() {
        val result = EpicVerifyResult(1, 0, 0, 0, null)
        assertTrue(EpicVerifySheet.describe(result).startsWith("文件与本地构建清单一致"))
        for (issue in EpicVerifyIssue.entries) {
            assertFalse(EpicVerifySheet.describe(result.copy(issue = issue)).contains("一致"))
        }
        assertFalse(EpicVerifySheet.describe(result.copy(checked = 0)).contains("一致"))
        assertTrue(EpicVerifySheet.describe(result.copy(damaged = 1)).contains("修复"))
        assertTrue(EpicVerifySheet.describe(result.copy(missing = 1)).contains("修复"))
        assertTrue(EpicVerifySheet.describe(result.copy(optional = 1)).contains("可能属于未选装"))
    }
}
