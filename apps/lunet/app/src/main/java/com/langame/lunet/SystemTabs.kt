package com.langame.lunet

/** Header tabs, in L1/R1 order. Selecting a tab never starts a session. */
internal enum class SystemTab {
    Home, Steam, Epic, Arcade, Linux, Stream;

    /** Store tabs are local views of the same library as Home. No guest or login required. */
    val storeLibrary: LibraryFilter?
        get() = when (this) {
            Steam -> LibraryFilter.Steam
            Epic -> LibraryFilter.Epic
            else -> null
        }

    val label: String
        get() = when (this) {
            Home -> HomeUiText.tabHome
            Steam -> HomeUiText.tabSteam
            Epic -> HomeUiText.tabEpic
            Arcade -> uiText(R.string.library_arcade)
            Linux -> HomeUiText.tabLinux
            Stream -> HomeUiText.tabStream
        }

    /** R1 ([step] = 1) / L1 ([step] = -1), wrapping around. */
    fun step(step: Int): SystemTab {
        val all = entries
        return all[Math.floorMod(ordinal + step, all.size)]
    }
}

internal enum class DesktopInstallStep { Download, Verify, Prepare, Done }

/** Failure codes of the installer (`DesktopInstallError`); [fromCode] maps the wire code. */
internal enum class DesktopInstallFailure(val code: String) {
    Network("network"),
    SpaceInsufficient("space_insufficient"),
    VerifyFailed("verify_failed"),
    Cancelled("cancelled"),
    UnpackFailed("unpack_failed");

    companion object {
        fun fromCode(code: String?): DesktopInstallFailure? = entries.firstOrNull { it.code == code }
    }
}

internal sealed interface DesktopInstallState {
    /**
     * Not installed. Sizes only when the installer knows them; [downloadedBytes] > 0 means a
     * download was cut off and resumes from there (the button says 「继续安装」). [discarded]: the
     * last thing done was 「放弃已下载部分」, not "never installed" (status `desktopDiscarded`; false
     * on older native code, which keeps today's behavior).
     */
    data class NotInstalled(
        val downloadBytes: Long? = null,
        val installBytes: Long? = null,
        val downloadedBytes: Long = 0,
        val discarded: Boolean = false,
        val bundled: Boolean = false,
    ) : DesktopInstallState
    data class Installing(
        val step: DesktopInstallStep,
        val percent: Int? = null,
        val doneBytes: Long? = null,
        val totalBytes: Long? = null,
        val bundled: Boolean = false,
    ) : DesktopInstallState
    data class Failed(val failure: DesktopInstallFailure, val resumable: Boolean) : DesktopInstallState
    data class Ready(val version: String? = null) : DesktopInstallState
    /** Local guest is supported, but this catalog cannot supply a desktop. */
    data class NeedsSetup(val reason: String) : DesktopInstallState
    /** This device cannot run the desktop (GPU tier / readiness says so). */
    object Unsupported : DesktopInstallState
}

/** Pausing keeps the download and unpack progress. Only discard removes them. */
internal interface DesktopInstall {
    fun state(): DesktopInstallState
    fun start()
    fun cancel()
    /** Stops the running step quietly and keeps every breakpoint (the verify step finishes first). */
    fun pause()
    /** Drops every breakpoint (download part file, paused unpack); a running install is paused first. */
    fun discard()
    /** Called with every state change on the main thread, at most once a second; close to stop. */
    fun observe(listener: (DesktopInstallState) -> Unit): AutoCloseable
}

/** Leaving the tab during verification finishes the check and pauses before unpacking. */
internal fun DesktopInstall.pauseOnLeave() {
    if (state() is DesktopInstallState.Installing) pause()
}

internal object DesktopMemory {
    /** Below this total memory the reminder shows (8 GB phones report about 7.3–7.7 GB). */
    const val REMIND_BELOW_BYTES = 7_000_000_000L

    fun reminder(totalBytes: Long): String? {
        if (totalBytes <= 0 || totalBytes >= REMIND_BELOW_BYTES) return null
        val gb = (totalBytes + 999_999_999L) / 1_000_000_000L
        return HomeUiText.linuxMemoryPrefix + " " + gb + " " + HomeUiText.linuxMemorySuffix
    }
}

internal enum class EntryAction {
    ConfigureDesktop,
    InstallDesktop, CancelInstall, RetryInstall, EnterDesktop, OpenStream,
}

internal enum class EntryTone { Normal, Good, Warn }

internal data class EntryButton(val action: EntryAction, val label: String)

internal data class TabEntry(
    val kicker: String?,
    val title: String,
    val status: String,
    val tone: EntryTone,
    val body: List<String>,
    val primary: EntryButton,
    val note: String? = null,
    /** Current install phase. A null [percent] indicates indeterminate progress. */
    val installStep: DesktopInstallStep? = null,
    val percent: Int? = null,
    /** Memory reminder line (Linux only); a hint, the buttons stay as they are. */
    val reminder: String? = null,
)

internal object SystemTabEntries {
    fun linux(state: DesktopInstallState, totalMemoryBytes: Long = 0): TabEntry {
        val reminder = DesktopMemory.reminder(totalMemoryBytes)
        fun entry(status: String, tone: EntryTone, body: List<String>, primary: EntryButton, note: String? = null,
                  step: DesktopInstallStep? = null, percent: Int? = null, remind: Boolean = true) =
            TabEntry(HomeUiText.linuxKicker, HomeUiText.linuxTitle, status, tone, body, primary, note, step, percent,
                if (remind) reminder else null)
        return when (val s = state) {
            is DesktopInstallState.NotInstalled -> {
                val resume = s.downloadedBytes > 0
                // 「放弃已下载部分」 last: nothing to resume, so 「重新安装」 and say it downloads from the start.
                val discarded = s.discarded && !resume
                // With a size estimate, put the restart warning on the same line.
                val restartLine = when {
                    s.bundled -> sizeLine(s, uiText(R.string.library_bundled_desktop))
                    discarded -> sizeLine(s, HomeUiText.linuxDownloadFromStart)
                    else -> null
                }
                entry(if (discarded) HomeUiText.linuxDiscarded else HomeUiText.linuxNotInstalled, EntryTone.Warn,
                    listOfNotNull(HomeUiText.linuxAbout, restartLine ?: sizeLine(s)),
                    EntryButton(EntryAction.InstallDesktop, when {
                        resume -> HomeUiText.linuxResumeInstall
                        discarded -> HomeUiText.linuxReinstall
                        else -> HomeUiText.linuxInstall
                    }),
                    when {
                        s.bundled && resume -> uiText(R.string.library_resume_install)
                        resume -> HomeUiText.linuxDownloadedPrefix + " " + gigabytes(s.downloadedBytes) + HomeUiText.linuxDownloadedSuffix
                        s.bundled && discarded -> uiText(R.string.library_offline_install)
                        discarded -> HomeUiText.linuxDiscardedNote.takeIf { restartLine == null }
                        else -> null
                    })
            }
            is DesktopInstallState.Installing -> entry(HomeUiText.linuxInstalling, EntryTone.Normal,
                listOf(progressLine(s)), EntryButton(EntryAction.CancelInstall, HomeUiText.linuxCancelInstall),
                HomeUiText.linuxInstallLeavePauses, s.step, s.percent?.coerceIn(0, 100))
            is DesktopInstallState.Failed -> if (s.failure == DesktopInstallFailure.Cancelled) entry(HomeUiText.linuxCancelled,
                EntryTone.Normal, listOf(failureLine(s.failure)), EntryButton(EntryAction.RetryInstall, HomeUiText.linuxResumeInstall))
            else entry(HomeUiText.linuxFailed, EntryTone.Warn,
                listOf(failureLine(s.failure)), EntryButton(EntryAction.RetryInstall, HomeUiText.linuxRetry),
                if (s.resumable) HomeUiText.linuxRetryResumes else null)
            is DesktopInstallState.Ready -> entry(HomeUiText.linuxReady, EntryTone.Good,
                listOf(HomeUiText.linuxReadyBody), EntryButton(EntryAction.EnterDesktop, HomeUiText.linuxEnter),
                HomeUiText.linuxExitHint)
            is DesktopInstallState.NeedsSetup -> entry(uiText(R.string.library_desktop_setup), EntryTone.Normal,
                listOf(s.reason), EntryButton(EntryAction.ConfigureDesktop, uiText(R.string.library_choose_setup)))
            DesktopInstallState.Unsupported -> entry(HomeUiText.linuxUnsupported, EntryTone.Warn,
                listOf(HomeUiText.linuxUnsupportedBody), EntryButton(EntryAction.OpenStream, HomeUiText.linuxUseStream),
                remind = false)
        }
    }

    private fun sizeLine(s: DesktopInstallState.NotInstalled, prefix: String = HomeUiText.linuxDownloadSize): String? {
        val download = s.downloadBytes?.takeIf { it > 0 } ?: return null
        val install = s.installBytes?.takeIf { it > 0 }
        return prefix + " " + gigabytes(download) +
            (install?.let { HomeUiText.linuxInstallSizePrefix + " " + gigabytes(it) } ?: "")
    }

    fun stepLabel(step: DesktopInstallStep): String = when (step) {
        DesktopInstallStep.Download -> HomeUiText.linuxStepDownload
        DesktopInstallStep.Verify -> HomeUiText.linuxStepVerify
        DesktopInstallStep.Prepare -> HomeUiText.linuxStepUnpack
        DesktopInstallStep.Done -> HomeUiText.linuxStepFinish
    }

    fun failureLine(failure: DesktopInstallFailure): String = when (failure) {
        DesktopInstallFailure.Network -> HomeUiText.linuxFailNetwork
        DesktopInstallFailure.SpaceInsufficient -> HomeUiText.linuxFailSpace
        DesktopInstallFailure.VerifyFailed -> HomeUiText.linuxFailVerify
        DesktopInstallFailure.Cancelled -> HomeUiText.linuxFailCancelled
        DesktopInstallFailure.UnpackFailed -> HomeUiText.linuxFailUnpack
    }

    /** 「下载  42%  1.2 / 2.9 GB」: only the parts the installer reported. */
    fun progressLine(s: DesktopInstallState.Installing): String = buildString {
        append(if (s.bundled && s.step == DesktopInstallStep.Download) uiText(R.string.library_read_desktop) else stepLabel(s.step))
        s.percent?.let { append("  ").append(it.coerceIn(0, 100)).append('%') }
        if (s.doneBytes != null && s.totalBytes != null && s.totalBytes > 0) {
            append("  ").append(oneDecimal(s.doneBytes)).append(" / ").append(gigabytes(s.totalBytes))
        }
    }

    fun gigabytes(bytes: Long): String = oneDecimal(bytes) + " GB"

    private fun oneDecimal(bytes: Long): String {
        val tenths = (bytes.coerceAtLeast(0L) * 10 + GB / 2) / GB
        return "${tenths / 10}.${tenths % 10}"
    }

    private const val GB = 1_000_000_000L
}
