package com.langame.lunet

/**
 * Pure rules of the desktop installer ([DesktopInstaller]): what [DesktopInstallState] the
 * component store's answers mean, and which failure an interrupted step is. No Android, no JSON.
 */

/** The desktop part of `status` (`profiles.desktop`, `setup.desktop`, the `rootfsDesktop` slot). */
internal data class DesktopPlan(
    /** `profiles.desktop`: `ready` / `needsComponents` / `unsupported`. */
    val readiness: String?,
    /** Component still to download and install (`setup.desktop.install[0].id`), or null. */
    val installId: String? = null,
    /** Bytes still to download (`setup.desktop.downloadBytes`). */
    val downloadBytes: Long = 0,
    /** Bytes already in the resumable part file. */
    val downloadedBytes: Long = 0,
    /** Size of the imported tree (`installBytes`). */
    val installBytes: Long? = null,
    /** A required slot cannot be filled on this device (`setup.desktop.blocked`). */
    val blocked: String? = null,
    /** Version of the active desktop rootfs, when one is installed. */
    val version: String? = null,
    /**
     * `desktopDiscarded` of `status`: the last thing done to the desktop install was 「放弃已下载部分」
     * ([DesktopInstaller.discard]); cleared natively when an install starts again. False when absent.
     */
    val discarded: Boolean = false,
    val bundled: Boolean = false,
)

/**
 * Reply of the `prepare` / `prepareStatus` ops (`state`, `percent`, `code`). [resumeBytes] > 0: the
 * payload is downloaded and only the unpack is left (it resumes from a paused staging tree, if any).
 */
internal data class DesktopPrepare(
    val state: String, val percent: Int? = null, val code: String? = null, val resumeBytes: Long = 0,
)

/** A pre-unpack that ended with `state=failed`. */
internal class DesktopPrepareFailed(val code: String?, detail: String?) : RuntimeException(detail ?: code)

internal object DesktopInstallModel {
    /** Never start a remote transfer, undo a discard, or resume a partial install automatically. */
    fun autoInstall(state: DesktopInstallState): Boolean =
        state is DesktopInstallState.NotInstalled && state.bundled && !state.discarded && state.downloadedBytes == 0L

    /** State while no install runs in this process. */
    fun idle(plan: DesktopPlan, prepare: DesktopPrepare?): DesktopInstallState = when {
        plan.readiness == "unsupported" -> DesktopInstallState.Unsupported
        plan.blocked != null || (plan.installId == null && plan.readiness != "ready") ->
            DesktopInstallState.NeedsSetup(when (plan.blocked) {
                "noSource" -> uiText(R.string.session_desktop_no_source)
                else -> uiText(R.string.session_desktop_no_package)
            })
        plan.installId != null -> DesktopInstallState.NotInstalled(
            bundled = plan.bundled,
            downloadBytes = plan.downloadBytes.takeIf { it > 0 },
            installBytes = plan.installBytes,
            downloadedBytes = plan.downloadedBytes,
            // 「已放弃」 only without a breakpoint; same rule as [discarded].
            discarded = plan.discarded && plan.downloadedBytes == 0L,
        )
        prepare == null -> DesktopInstallState.NotInstalled(installBytes = plan.installBytes)
        prepare.state == "done" -> DesktopInstallState.Ready(plan.version)
        prepare.state == "running" -> DesktopInstallState.Installing(DesktopInstallStep.Prepare, prepare.percent)
        prepare.state == "failed" ->
            DesktopInstallState.Failed(DesktopInstallFailure.fromCode(prepare.code) ?: DesktopInstallFailure.UnpackFailed, resumable = true)
        // Installed but not unpacked yet (idle, paused, cancelled, or cut off by a process kill): 「安装」
        // runs the unpack only; a paused one is a breakpoint (「继续安装」) and resumes after its complete entries.
        else -> DesktopInstallState.NotInstalled(installBytes = plan.installBytes, downloadedBytes = prepare.resumeBytes,
            discarded = plan.discarded && prepare.resumeBytes == 0L, bundled = plan.bundled)
    }

    /**
     * Failure of an install that stopped in [step]. [message] is the exception text; native
     * refusals for space start with the wire code `space_insufficient`.
     */
    fun failure(step: DesktopInstallStep, cancelled: Boolean, message: String?, prepareCode: String? = null,
                bundled: Boolean = false): DesktopInstallState.Failed {
        val failure = when {
            cancelled -> DesktopInstallFailure.Cancelled
            message?.startsWith(DesktopInstallFailure.SpaceInsufficient.code) == true -> DesktopInstallFailure.SpaceInsufficient
            prepareCode != null -> DesktopInstallFailure.fromCode(prepareCode) ?: DesktopInstallFailure.UnpackFailed
            step == DesktopInstallStep.Verify || (bundled && step == DesktopInstallStep.Download) -> DesktopInstallFailure.VerifyFailed
            step == DesktopInstallStep.Prepare -> DesktopInstallFailure.UnpackFailed
            else -> DesktopInstallFailure.Network
        }
        // Download progress survives in the part file and unpack progress in the paused staging tree; a
        // cancelled or out-of-space step can be retried as is. A bundle failing its digest cannot.
        val resumable = (step == DesktopInstallStep.Download && failure != DesktopInstallFailure.VerifyFailed) ||
            failure == DesktopInstallFailure.Cancelled ||
            failure == DesktopInstallFailure.SpaceInsufficient ||
            (step == DesktopInstallStep.Prepare && failure != DesktopInstallFailure.VerifyFailed)
        return DesktopInstallState.Failed(failure, resumable)
    }

    /**
     * Whether [state] is 「已放弃」 rather than 「从没装过」: only an idle, not-installed state with no
     * breakpoint left counts (a new download or a ready desktop never reads as discarded).
     */
    fun discarded(plan: DesktopPlan, state: DesktopInstallState): Boolean =
        plan.discarded && state is DesktopInstallState.NotInstalled && state.downloadedBytes == 0L

    /** Whole download percent, or null while the total is unknown. */
    fun percent(done: Long, total: Long): Int? = if (total > 0) (done.coerceIn(0, total) * 100 / total).toInt() else null
}

/** At most one delivery per [intervalMs]; the caller schedules the delayed one. */
internal class OncePerInterval(private val intervalMs: Long = 1_000) {
    private var last: Long? = null

    /** Milliseconds to wait at [now] before the next delivery may happen (0 = now). */
    fun delayAt(now: Long): Long = last?.let { (it + intervalMs - now).coerceAtLeast(0) } ?: 0

    fun delivered(now: Long) {
        last = now
    }
}
