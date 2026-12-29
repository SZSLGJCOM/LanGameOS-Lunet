package com.langame.lunet

import java.net.ConnectException
import java.net.SocketTimeoutException
import java.net.UnknownHostException
import java.util.Locale
import javax.net.ssl.SSLException
import org.json.JSONArray

/** User-facing copy of the first-run component setup ([ComponentSetupFlow]). */
internal object ComponentSetupText {
    val title get() = HomeUiText.needComponentsTitle
    val checking get() = uiText(R.string.setup_checking)
    val connecting get() = uiText(R.string.setup_connecting)
    val verifying get() = uiText(R.string.setup_verifying)
    val background get() = uiText(R.string.setup_background)
    val cancel get() = uiText(R.string.setup_cancel_download)
    val cancelDesc get() = uiText(R.string.setup_cancel_download_desc)
    val failedTitle get() = uiText(R.string.setup_install_failed)
    val unavailableTitle get() = uiText(R.string.setup_unavailable)
    val retry get() = uiText(R.string.action_retry)
    val retryDesc get() = uiText(R.string.setup_retry_desc)
    val details get() = uiText(R.string.setup_details)
    val detailsDesc get() = uiText(R.string.setup_details_desc)
    val acquireDefault get() = uiText(R.string.setup_get_default)
    val acquireDefaultDesc get() = uiText(R.string.setup_get_default_desc)
    val pickSetup get() = uiText(R.string.setup_pick_config)
    val pickSetupDesc get() = uiText(R.string.setup_pick_config_desc)
    val noDefaultSetup get() = uiText(R.string.setup_missing_default)
    val defaultSetupRejected get() = uiText(R.string.setup_rejected_default)
    val defaultSetupUnsigned get() = uiText(R.string.setup_unsigned_default)
    val openStream get() = HomeUiText.linuxUseStream
    val openStreamDesc get() = uiText(R.string.setup_stream_desc)
    val readyTitle get() = uiText(R.string.setup_ready)
    val launchSteam get() = uiText(R.string.setup_launch_steam)
    val unsupported get() = uiText(R.string.setup_unsupported)
    val stillIncomplete get() = uiText(R.string.setup_incomplete)
    val inconsistent get() = uiText(R.string.setup_missing_components)
    val noSpaceTitle get() = uiText(R.string.setup_no_space_title)
    val requiredSection get() = uiText(R.string.setup_required)
    val optionalSection get() = uiText(R.string.setup_optional)
    val spaceSection get() = HomeUiText.settingsStorage
    val start get() = uiText(R.string.setup_start)
    val startDesc get() = uiText(R.string.setup_start_desc)
    val startAnyway get() = uiText(R.string.setup_start_anyway)
    val startAnywayDesc get() = uiText(R.string.setup_start_anyway_desc)
    val cleanup get() = uiText(R.string.setup_cleanup)
    val cleanupDesc get() = uiText(R.string.setup_cleanup_desc)
    val manageStorage get() = HomeUiText.setupManageStorage
    val manageStorageDesc get() = HomeUiText.setupManageStorageDesc
    val checkingSpace get() = HomeUiText.setupCheckingSpace
    val continueReady get() = HomeUiText.setupContinueReady
    val recheck get() = uiText(R.string.setup_recheck)
    val recheckDesc get() = uiText(R.string.setup_recheck_desc)
    val noSpace get() = uiText(R.string.setup_no_space)
    val resumeTitle get() = uiText(R.string.setup_resume_title)
    val resume get() = uiText(R.string.setup_resume)
    val resumeDesc get() = uiText(R.string.setup_resume_desc)
    val cancelled get() = uiText(R.string.setup_cancelled)

    fun readyBody(steam: Boolean): String =
        if (steam) uiText(R.string.setup_steam_ready) else uiText(R.string.setup_game_ready)

    fun gameOverview(space: SetupSpace): String =
        uiText(R.string.setup_game_overview, size(space.downloadBytes))

    fun extraSupport(items: List<SetupItem>): String = when {
        items.any { it.slot == "rootfsSteam" } -> uiText(R.string.setup_include_steam)
        items.any { it.slot == "rootfs" } -> uiText(R.string.setup_include_local)
        else -> uiText(R.string.setup_include_extra)
    }

    fun gameStep(index: Int, total: Int, item: SetupItem) = uiText(
        if (item.slot == "vulkanDriver") R.string.setup_driver_step else R.string.setup_game_step,
        index, total,
    )

    fun gameBlocked(blocks: List<SetupBlock>): String = when {
        blocks.any { it.reason == "noSource" } -> uiText(R.string.setup_game_no_source)
        blocks.any { it.slot == "vulkanDriver" } -> uiText(R.string.setup_game_no_driver)
        else -> uiText(R.string.setup_game_incomplete)
    }

    fun size(bytes: Long): String = when {
        bytes < 1L shl 20 -> String.format(Locale.ROOT, "%.1f KB", bytes / 1024.0)
        bytes < 1L shl 30 -> String.format(Locale.ROOT, "%.1f MB", bytes / 1048576.0)
        else -> String.format(Locale.ROOT, "%.2f GB", bytes / 1073741824.0)
    }

    fun summary(count: Int, downloadBytes: Long): String =
        uiQuantity(R.plurals.setup_summary, count, count, size(downloadBytes))

    fun itemLabel(item: SetupItem): String = "${slotLabel(item.slot)} ${item.version}"

    /** Custom catalogs can offer two builds with the same version for a device. */
    fun versions(candidates: JSONArray): Map<String, String> {
        val versions = (0 until candidates.length()).associate { index ->
            val item = candidates.getJSONObject(index)
            item.getString("id") to item.getString("version")
        }
        val counts = versions.values.groupingBy { it }.eachCount()
        return versions.mapValues { (id, version) ->
            if (counts[version] == 1) version else "$version · $id"
        }
    }

    private fun partial(item: SetupItem): String =
        if (item.downloaded > 0) uiText(R.string.setup_partial, size(item.downloaded)) else ""

    fun itemLine(item: SetupItem): String = "${itemLabel(item)} · ${size(item.size)}${partial(item)}"

    fun optionalDesc(item: SetupItem, chosen: Boolean): String =
        if (chosen) uiText(R.string.setup_optional_remove, size(item.size), partial(item))
        else uiText(R.string.setup_optional_add, size(item.size), partial(item))

    fun overview(items: List<SetupItem>, space: SetupSpace): String {
        val done = items.sumOf { it.downloaded }
        val reused = if (done > 0) uiText(R.string.setup_reused, size(done)) else ""
        return uiQuantity(R.plurals.setup_overview, items.size, items.size, size(space.downloadBytes), reused)
    }

    fun space(space: SetupSpace): String =
        uiText(R.string.setup_space, size(space.requiredBytes), size(space.freeBytes))

    fun installShortfall(space: SetupSpace): String =
        uiText(R.string.home_setup_install_shortfall, size(space.installShortfall))

    fun unpackShortfall(space: SetupSpace): String =
        uiText(R.string.setup_unpack_shortfall, size(space.shortfall))

    fun notEnoughSpace(space: SetupSpace): String =
        uiText(R.string.setup_shortfall, size(space.installShortfall))

    fun cleaned(freed: Long): String = uiText(R.string.setup_freed, size(freed))

    fun step(index: Int, total: Int, item: SetupItem): String =
        uiText(R.string.setup_step, index, total, slotLabel(item.slot), item.version, size(item.size))

    fun percent(bytes: Long, total: Long): Int =
        if (total <= 0) 100 else (bytes * 100 / total).toInt().coerceIn(0, 100)

    fun downloading(bytes: Long, total: Long): String =
        uiText(R.string.setup_downloaded, size(bytes), size(total), percent(bytes, total))

    /**
     * Current item ([bytes] of [total]) and, with more than one item, the whole setup ([done] of
     * [all], counting bytes downloaded before this run).
     */
    fun progress(bytes: Long, total: Long, done: Long, all: Long, count: Int): String =
        if (count <= 1) downloading(bytes, total)
        else uiText(R.string.setup_progress, downloading(bytes, total), size(done), size(all), percent(done, all))

    /** Wait before an automatic retry: what happened, when the next try is, and that nothing is lost. */
    fun retrying(notice: RetryNotice): String {
        val seconds = (notice.delayMs + 999) / 1000
        val source = if (notice.switchesSource) uiText(R.string.setup_fallback) else ""
        return uiText(R.string.setup_retry_wait, retryCause(notice.cause), seconds, notice.retry, notice.retries, source)
    }

    private fun retryCause(error: Throwable): String = when (error) {
        is DownloadInterrupted -> error.message ?: uiText(R.string.setup_interrupted)
        is UnknownHostException -> uiText(R.string.setup_unreachable)
        is SocketTimeoutException -> uiText(R.string.setup_timeout)
        else -> uiText(R.string.setup_disconnected)
    }

    fun slotLabel(slot: String): String = when (slot) {
        "rootfs" -> uiText(R.string.setup_slot_rootfs)
        "rootfsSteam" -> uiText(R.string.setup_slot_steam)
        "vulkanDriver" -> uiText(R.string.setup_slot_driver)
        "dxvk" -> uiText(R.string.setup_slot_dxvk)
        "vkd3d" -> uiText(R.string.setup_slot_vkd3d)
        "x86Emulator" -> uiText(R.string.setup_slot_fex)
        "fexRootfs" -> uiText(R.string.setup_slot_fex_image)
        "fexRootfsDir" -> uiText(R.string.setup_slot_fex_folder)
        "rootfsDesktop" -> uiText(R.string.setup_slot_desktop)
        "smokeHello" -> uiText(R.string.setup_slot_smoke)
        "steamProton" -> uiText(R.string.setup_slot_proton)
        "fexDll" -> uiText(R.string.setup_slot_fex_dll)
        "wine" -> uiText(R.string.setup_slot_wine)
        else -> slot
    }

    fun blocked(blocks: List<SetupBlock>): String =
        if (blocks.isEmpty()) inconsistent
        else blocks.joinToString("\n") {
            when (it.reason) {
                "noCandidate" -> uiText(R.string.setup_no_candidate, slotLabel(it.slot))
                "noSource" -> uiText(R.string.setup_no_source, slotLabel(it.slot))
                else -> uiText(R.string.setup_slot_unavailable, slotLabel(it.slot))
            }
        }

    val noCatalog get() = uiText(R.string.setup_no_catalog)

    fun checkFailed(error: Throwable): String = uiText(R.string.setup_check_failed, reason(error))

    fun installFailed(error: Throwable): String =
        uiText(R.string.setup_install_error, reason(error))

    fun reason(error: Throwable): String = when {
        error is SessionActiveException -> HomeUiText.opSessionActiveBody
        error is NotEnoughSpace -> notEnoughSpace(error.space)
        error is DownloadCancelled -> cancelled
        // ComponentError::DigestMismatch currently crosses JNI as a message without an error code.
        error.message == "SHA-256 校验失败，已丢弃下载" -> uiText(R.string.setup_digest_mismatch)
        // Only reaches here after the automatic retries ran out.
        error is DownloadInterrupted -> uiText(R.string.setup_retries_exhausted, error.message)
        error is UnknownHostException || error is ConnectException || error is SocketTimeoutException || error is SSLException ->
            uiText(R.string.setup_network_error)
        // Disk full while writing the part, the private copy or the unpacked tree.
        error.message.orEmpty().let { "No space left" in it || "ENOSPC" in it || "os error 28" in it } -> noSpace
        else -> playerMessage(error.message) ?: uiText(R.string.setup_general_error)
    }
}
