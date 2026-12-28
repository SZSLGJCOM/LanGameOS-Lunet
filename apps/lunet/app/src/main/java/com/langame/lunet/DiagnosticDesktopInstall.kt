package com.langame.lunet

/**
 * The desktop installer's state as the diagnostics page, device report and package show it. Reads
 * [DesktopInstallState] (from [DesktopInstall.state], the installer's public interface) and never
 * drives the installer. After 「放弃已下载部分」 ([DesktopInstall.discard]) the state is
 * [DesktopInstallState.NotInstalled] with `discarded` set (code `discarded`) until an install starts again.
 */
internal data class DesktopInstallSummary(
    /** Stable code for the report: `installing_download`, `paused_resumable`, `failed_network`, … */
    val code: String,
    /** One line for the page. */
    val status: String,
    val triage: Triage? = null,
)

internal object DiagnosticDesktopInstall {
    fun summarize(state: DesktopInstallState): DesktopInstallSummary = when (state) {
        is DesktopInstallState.Installing -> DesktopInstallSummary(
            "installing_${state.step.name.lowercase()}",
            uiText(R.string.diag_installing, stepLabel(state.step), state.percent?.let { " $it%" } ?: ""),
        )
        is DesktopInstallState.NotInstalled -> if (state.downloadedBytes > 0) {
            DesktopInstallSummary("paused_resumable",
                uiText(R.string.diag_desktop_paused, DiagnosticReportText.size(state.downloadedBytes)),
                DiagnosticTriage.desktopInstall(DesktopInstallFailure.Cancelled, resumable = true))
        } else if (state.discarded) {
            DesktopInstallSummary("discarded", uiText(R.string.diag_desktop_discarded))
        } else {
            DesktopInstallSummary("not_installed", uiText(R.string.diag_not_installed))
        }
        is DesktopInstallState.Failed -> {
            val triage = DiagnosticTriage.desktopInstall(state.failure, state.resumable)
            if (state.failure == DesktopInstallFailure.Cancelled) {
                DesktopInstallSummary("cancelled_resumable", uiText(R.string.diag_resume_cancelled), triage)
            } else {
                DesktopInstallSummary("failed_${state.failure.code}",
                    uiText(if (state.resumable) R.string.diag_install_failed_resumable else R.string.diag_install_failed,
                        triage.reason), triage)
            }
        }
        is DesktopInstallState.Ready -> DesktopInstallSummary("ready", state.version?.let { uiText(R.string.diag_installed_version, it) }
            ?: uiText(R.string.diag_installed))
        is DesktopInstallState.NeedsSetup -> DesktopInstallSummary("needs_setup", state.reason)
        DesktopInstallState.Unsupported -> DesktopInstallSummary("unsupported", uiText(R.string.diag_desktop_unsupported))
    }

    /** Whether storage clean-up must wait: the installer is writing into the component store. */
    fun busy(state: DesktopInstallState): Boolean = state is DesktopInstallState.Installing

    /** Breakpoints the user may choose to drop on the storage page ([DesktopInstall.discard]). */
    fun hasBreakpoint(state: DesktopInstallState): Boolean = when (state) {
        is DesktopInstallState.NotInstalled -> state.downloadedBytes > 0
        is DesktopInstallState.Failed -> state.resumable
        else -> false
    }

    private fun stepLabel(step: DesktopInstallStep) = when (step) {
        DesktopInstallStep.Download -> uiText(R.string.diag_download)
        DesktopInstallStep.Verify -> uiText(R.string.diag_verify)
        DesktopInstallStep.Prepare -> uiText(R.string.diag_unpack)
        DesktopInstallStep.Done -> uiText(R.string.action_done)
    }
}
