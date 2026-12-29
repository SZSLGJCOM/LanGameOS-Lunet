package com.langame.lunet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.IOException
import java.net.ConnectException
import java.net.SocketException
import java.net.SocketTimeoutException
import java.net.UnknownHostException

class ComponentDownloadTest {
    @Test fun speedIsMeasuredOverFullWindowsAndIgnoresTheTail() {
        val window = DownloadRateWindow { 0L }
        window.check(10, 4_000_000, 500_000_000L)
        window.check(2_000_000, 2_000_000, 8_000_000_000L)
        assertThrows(SlowDownload::class.java) { window.check(2_250_000, 1_750_000, 16_000_000_000L) }
        DownloadRateWindow { 0L }.check(1_048_576, 2_000_000, 8_000_000_000L)
        DownloadRateWindow { 0L }.check(10, 512 * 1024L, 8_000_000_000L)
    }

    @Test fun missingVolumeChangesMirrorsImmediatelyAndDoesNotReturnToMissingSource() {
        for (status in listOf(403, 404, 410)) {
            val mirrors = ComponentMirrors(listOf("first", "second"), automatic = true)
            val missing = assertThrows(IOException::class.java) { mirrors.checkStatus(status) }
            assertNull(mirrors.retry(missing))
            assertEquals(1, mirrors.index)
            assertFalse(mirrors.monitorSpeed)
            assertFalse(requireNotNull(mirrors.retry(SocketTimeoutException())).switchesSource)
            assertEquals(1, mirrors.index)
            assertThrows(IOException::class.java) { mirrors.retry(missing) }
        }
    }

    @Test fun oneWorkingSlowMirrorIsKeptWithinTheOriginalRetryBudget() {
        val urls = listOf("first", "second")
        assertFalse(ComponentMirrors(urls, automatic = false).monitorSpeed)
        assertFalse(ComponentMirrors(listOf("only"), automatic = true).monitorSpeed)
        val mirrors = ComponentMirrors(urls, automatic = true)
        assertTrue(mirrors.monitorSpeed)
        assertNull(mirrors.retry(SlowDownload()))
        assertEquals(1, mirrors.index)
        assertFalse(mirrors.monitorSpeed)
        assertNull(mirrors.retry(SocketTimeoutException()))
        assertEquals(0, mirrors.index)
        assertFalse(mirrors.monitorSpeed)
        assertEquals(3, requireNotNull(mirrors.retry(SocketTimeoutException())).retry)
        assertThrows(SocketTimeoutException::class.java) { mirrors.retry(SocketTimeoutException()) }
        mirrors.nextVolume()
        assertEquals(1, mirrors.index)
        assertThrows(DownloadCancelled::class.java) { mirrors.retry(DownloadCancelled()) }
        assertThrows(IllegalStateException::class.java) { mirrors.retry(IllegalStateException("Bad range")) }
    }

    @Test
    fun retriesAreBoundedAndSpacedOut() {
        assertEquals(3, DownloadRetry.retries(1))
        assertEquals(3, DownloadRetry.retries(2))
        // Every configured source gets at least one try.
        assertEquals(5, DownloadRetry.retries(6))
        assertEquals(listOf(2_000L, 5_000L, 10_000L, 10_000L), (1..4).map { DownloadRetry.delayMs(it) })
    }

    @Test
    fun withoutMirrorsEveryAttemptUsesTheOnlySource() {
        assertEquals(listOf(0, 0, 0, 0), (0..3).map { DownloadRetry.sourceIndex(it, 1) })
        assertEquals(listOf(0, 1, 0, 1), (0..3).map { DownloadRetry.sourceIndex(it, 2) })
    }

    @Test
    fun onlyConnectionTroubleIsRetried() {
        listOf(
            DownloadInterrupted("下载中断"), SocketTimeoutException(), ConnectException(), SocketException("reset"),
            UnknownHostException("cdn"),
        ).forEach { assertTrue(it.toString(), DownloadRetry.retryable(it)) }
        listOf(
            DownloadCancelled(), IOException("No space left on device"), IllegalStateException("下载失败：HTTP 404"),
            IllegalStateException("SHA-256 校验失败，已丢弃下载"),
        ).forEach { assertFalse(it.toString(), DownloadRetry.retryable(it)) }
        assertTrue(DownloadRetry.transientStatus(503))
        assertTrue(DownloadRetry.transientStatus(429))
        assertFalse(DownloadRetry.transientStatus(404))
        assertFalse(DownloadRetry.transientStatus(206))
    }

    @Test
    fun retryAndProgressCopy() {
        assertEquals("连接超时，5 秒后自动重试（第 2/3 次）。已下载的部分会保留。",
            ComponentSetupText.retrying(RetryNotice(2, 3, 5_000, SocketTimeoutException(), switchesSource = false)))
        assertEquals("暂时无法下载（HTTP 503），2 秒后自动重试（第 1/3 次），自动切换线路。已下载的部分会保留。",
            ComponentSetupText.retrying(RetryNotice(1, 3, 2_000, DownloadInterrupted(uiText(R.string.setup_http_error, 503)), switchesSource = true)))
        val mb = 1048576L
        assertEquals("已下载 1.0 MB / 2.0 MB（50%）", ComponentSetupText.progress(mb, 2 * mb, mb, 2 * mb, 1))
        assertEquals("本项已下载 1.0 MB / 2.0 MB（50%）\n总进度 3.0 MB / 4.0 MB（75%）",
            ComponentSetupText.progress(mb, 2 * mb, 3 * mb, 4 * mb, 2))
    }

    @Test
    fun cancelAndExhaustedRetriesExplainThemselves() {
        assertEquals("下载已取消。", ComponentSetupText.reason(DownloadCancelled()))
        assertTrue(ComponentSetupText.installFailed(DownloadCancelled()).endsWith("重试时从断点继续。"))
        assertTrue(ComponentSetupText.reason(DownloadInterrupted("下载中断：已收到 10/20 字节")).startsWith("下载中断：已收到 10/20 字节。已多次自动重试"))
    }

    @Test
    fun anInterruptedRunIsOfferedAgainWithItsOptionalComponents() {
        val dxvk = SetupItem("dxvk", "dxvk", "2.4", 40L * 1048576, downloaded = 1024)
        val wine = SetupItem("wine", "wine", "11", 140L * 1048576)
        val plan = SetupPlan.Install(listOf(SetupItem("rootfsSteam", "steam-rootfs", "1", 3L * 1048576)), listOf(dxvk, wine))
        assertEquals(setOf("dxvk"), plan.startedOptional)
        assertEquals(emptySet<String>(), plan.copy(optional = listOf(wine)).startedOptional)
    }
}
