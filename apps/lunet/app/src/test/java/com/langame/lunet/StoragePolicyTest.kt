package com.langame.lunet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Assume.assumeTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import java.io.File
import java.nio.file.Files

class StoragePolicyTest {
    @get:Rule val temp = TemporaryFolder()

    @Test
    fun onlySafeItemsArePreselectedAndEveryItemStatesItsEffect() {
        assertEquals(setOf(CleanupItem.UnusedComponents, CleanupItem.SharePackages, CleanupItem.SessionTemp, CleanupItem.ArtCache),
            CleanupItem.DEFAULT)
        assertFalse(CleanupItem.DesktopBreakpoint in CleanupItem.DEFAULT)
        CleanupItem.entries.forEach {
            val lines = it.effect.lines()
            assertTrue(lines.contains("会删除：") && lines.contains("会保留：") && lines.contains("能否恢复："))
        }
        listOf("游戏文件", "存档与 Wine 前缀", "登录信息", "应用设置", "正在使用的组件版本").forEach {
            assertTrue(it, StoragePolicy.PROMISE.contains(it))
        }
        assertTrue(StoragePolicy.KEPT.any { it.label == "Linux 运行目录" })
    }

    @Test
    fun cleanupIsRefusedWhileASessionOrInstallRuns() {
        assertEquals(StoragePolicy.SESSION_LIVE, StoragePolicy.blocker(sessionLive = true, installing = true))
        assertEquals(StoragePolicy.INSTALLING, StoragePolicy.blocker(sessionLive = false, installing = true))
        assertNull(StoragePolicy.blocker(sessionLive = false, installing = false))
        assertEquals(30L, StoragePolicy.estimate(setOf(CleanupItem.SharePackages, CleanupItem.UnusedComponents, CleanupItem.ArtCache),
            mapOf(CleanupItem.SharePackages to 10L, CleanupItem.UnusedComponents to null, CleanupItem.ArtCache to 20L)))
    }

    @Test
    fun lowSpaceLevels() {
        val gib = 1024L * 1024 * 1024
        assertEquals(LowSpace.Level.Ok, LowSpace.level(5 * gib))
        assertEquals(LowSpace.Level.Low, LowSpace.level(gib))
        assertEquals(LowSpace.Level.Critical, LowSpace.level(100L * 1024 * 1024))
        assertEquals(LowSpace.Level.Critical, LowSpace.level(3 * gib, needBytes = 3 * gib))
        assertTrue(LowSpace.message(LowSpace.Level.Low, gib).contains("1.0 GB"))
        assertEquals("存储空间快用完了", LowSpace.title(LowSpace.Level.Critical))
    }

    private val now = 1_000_000_000L
    private fun old(file: File) = file.apply { setLastModified(now - StorageCleanup.ACTIVE_WINDOW_MS - 1) }

    @Test
    fun clearsOnlyAllowListedRootsAndSkipsLocksCredentialsAndRecentEntries() {
        val root = temp.newFolder("guest-tmp")
        val other = temp.newFolder("elsewhere").apply { old(File(this, "keep.txt").apply { writeText("x") }) }
        old(File(root, "leftover.bin").apply { writeText("12345") })
        val dir = File(root, "staging").apply { mkdirs() }
        old(File(dir, "part").apply { writeText("abc") }); old(dir)
        old(File(root, ".X0-lock").apply { writeText("1") })
        old(File(root, ".Xauthority").apply { writeText("cookie") })
        val locked = File(root, "job").apply { mkdirs() }
        old(File(locked, "job.lock").apply { writeText("") }); old(locked)
        File(root, "fresh.tmp").writeText("now")
        File(root, "fresh.tmp").setLastModified(now - 1_000)
        val cleanup = StorageCleanup(listOf(root), nowMs = { now })
        assertEquals(8L, cleanup.measure(root))
        val result = cleanup.clearChildren(root)
        assertEquals(8L, result.freedBytes)
        assertEquals(2, result.deleted)
        assertEquals(setOf(".X0-lock", ".Xauthority", "job", "fresh.tmp"), result.skipped.map { it.first }.toSet())
        assertTrue(root.isDirectory)
        assertTrue(File(root, ".Xauthority").isFile)
        val refused = cleanup.clearChildren(other)
        assertEquals(0, refused.deleted)
        assertTrue(File(other, "keep.txt").isFile)
    }

    @Test
    fun keepPredicateLimitsAnItemToItsOwnFiles() {
        val root = temp.newFolder("diagnostic-share")
        old(File(root, "lunet-diagnostics-20251111-195000.zip").apply { writeText("zip") })
        old(File(root, "notes.txt").apply { writeText("mine") })
        val result = StorageCleanup(listOf(root), nowMs = { now })
            .clearChildren(root) { !DiagnosticPackage.FILE_NAME.matches(it.name) }
        assertEquals(1, result.deleted)
        assertTrue(File(root, "notes.txt").isFile)
    }

    @Test
    fun symbolicLinksAreRemovedAsLinksAndTheirTargetsStay() {
        val root = temp.newFolder("cache")
        val target = temp.newFolder("saves").apply { File(this, "save.dat").writeText("precious") }
        val link = runCatching { Files.createSymbolicLink(File(root, "saves-link").toPath(), target.toPath()) }
        assumeTrue("symbolic links unavailable on this host", link.isSuccess)
        val result = StorageCleanup(listOf(root), nowMs = { now }).clearChildren(root)
        assertEquals(0L, result.freedBytes)
        assertFalse(Files.exists(File(root, "saves-link").toPath(), java.nio.file.LinkOption.NOFOLLOW_LINKS))
        assertEquals("precious", File(target, "save.dat").readText())
    }
}
