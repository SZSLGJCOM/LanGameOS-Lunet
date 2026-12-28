package com.langame.lunet

/** Classify guest, installer and system events. Android reclaim is distinct from a crash. */
internal enum class TriageKind(private val labelRes: Int) {
    SystemReclaimed(R.string.diag_reclaimed),
    Crash(R.string.diag_crash),
    Hang(R.string.diag_hang),
    Space(R.string.diag_space),
    Network(R.string.diag_network),
    Integrity(R.string.diag_integrity),
    Components(R.string.diag_components),
    GameFiles(R.string.diag_game_files),
    Unsupported(R.string.diag_unsupported),
    Display(R.string.diag_display),
    Paused(R.string.diag_paused),
    Unknown(R.string.diag_unknown_cause);

    val label: String get() = uiText(labelRes)
}

/** Existing, safe next steps only. [ShareLogs] is always offered as well. */
internal enum class TriageAction(private val labelRes: Int) {
    Retry(R.string.action_retry),
    OpenComponents(R.string.diag_open_components),
    OpenStorage(R.string.diag_open_storage),
    TrySteamClient(R.string.diag_launch_steam),
    ShareLogs(R.string.diag_share_logs);

    val label: String get() = uiText(labelRes)
}

internal data class Triage(
    val kind: TriageKind,
    /** One sentence, written for the player. */
    val reason: String,
    val action: TriageAction,
    /** Wire code this triage came from (`launch_error`, `reason=`, exit reason, …). */
    val code: String,
)

internal object DiagnosticTriage {
    /** Classified launch / session failure from `launch_error=<code>` ([GuestLaunchStatus.Failure]). */
    fun launchError(code: String, suggestSteamClient: Boolean = false): Triage {
        val base = LAUNCH[code] ?: Triage(TriageKind.Unknown, uiText(R.string.diag_launch_unknown), TriageAction.ShareLogs, code)
        return if (suggestSteamClient) base.copy(action = TriageAction.TrySteamClient) else base
    }

    fun failure(failure: GuestLaunchStatus.Failure): Triage = launchError(failure.code, failure.suggestSteamClient)

    /**
     * End reason a session wrote into `stderr_tail` (`reason=` line). Null for a normal end
     * (stopped by the user or the app), which is not a failure.
     */
    fun sessionEnd(reason: String): Triage? = when (reason) {
        "session_end", "host-stop", "host_stop", "user_logout" -> null
        "presentation_lost" -> Triage(TriageKind.Display, uiText(R.string.diag_presentation_lost), TriageAction.Retry, reason)
        "no_first_frame" -> Triage(TriageKind.Display, uiText(R.string.diag_first_frame_timeout), TriageAction.Retry, reason)
        "steam_present_unavailable" -> launchError(GuestLaunchStatus.STEAM_PRESENT_UNAVAILABLE)
        "present_stall" -> Triage(TriageKind.Display, uiText(R.string.diag_stalled), TriageAction.Retry, reason)
        "guest_exited" -> Triage(TriageKind.Crash, uiText(R.string.diag_guest_exited), TriageAction.Retry, reason)
        "guest_wait" -> Triage(TriageKind.Crash, uiText(R.string.diag_guest_wait), TriageAction.Retry, reason)
        "crash" -> launchError("desktop_exited")
        "timeout" -> Triage(TriageKind.Hang, uiText(R.string.diag_timeout), TriageAction.ShareLogs, reason)
        else -> Triage(TriageKind.Unknown, uiText(R.string.diag_no_reason), TriageAction.ShareLogs, reason)
    }

    /** Failure of the desktop installer ([DesktopInstaller]); [resumable] keeps the breakpoints. */
    fun desktopInstall(failure: DesktopInstallFailure, resumable: Boolean): Triage = when (failure) {
        DesktopInstallFailure.Network -> Triage(TriageKind.Network,
            if (resumable) uiText(R.string.diag_download_saved) else uiText(R.string.diag_download_interrupted),
            TriageAction.Retry, failure.code)
        DesktopInstallFailure.SpaceInsufficient -> Triage(TriageKind.Space, uiText(R.string.diag_desktop_space), TriageAction.OpenStorage, failure.code)
        DesktopInstallFailure.VerifyFailed -> Triage(TriageKind.Integrity, uiText(R.string.diag_desktop_verify), TriageAction.Retry, failure.code)
        DesktopInstallFailure.UnpackFailed -> Triage(TriageKind.Integrity, uiText(R.string.diag_desktop_unpack), TriageAction.Retry, failure.code)
        DesktopInstallFailure.Cancelled -> Triage(TriageKind.Paused, uiText(R.string.diag_desktop_resume), TriageAction.Retry, failure.code)
    }

    /**
     * Android process exit ([android.app.ApplicationExitInfo] reason and status). Null for exits
     * that are not a problem (the app ended itself, the user stopped it, an update replaced it).
     */
    fun processExit(reason: Int, status: Int): Triage? = when (reason) {
        EXIT_LOW_MEMORY -> Triage(TriageKind.SystemReclaimed,
            uiText(R.string.diag_reclaimed_memory), TriageAction.Retry, "low_memory")
        EXIT_EXCESSIVE_RESOURCE_USAGE -> Triage(TriageKind.SystemReclaimed,
            uiText(R.string.diag_reclaimed_resources), TriageAction.Retry, "excessive_resource_usage")
        EXIT_FREEZER -> Triage(TriageKind.SystemReclaimed, uiText(R.string.diag_reclaimed_frozen), TriageAction.Retry, "freezer")
        EXIT_SIGNALED -> if (status == SIGKILL) {
            Triage(TriageKind.SystemReclaimed, uiText(R.string.diag_reclaimed_background), TriageAction.Retry, "signaled_kill")
        } else {
            Triage(TriageKind.Crash, uiText(R.string.diag_signaled), TriageAction.ShareLogs, "signaled_$status")
        }
        EXIT_CRASH -> Triage(TriageKind.Crash, uiText(R.string.diag_app_crash), TriageAction.ShareLogs, "crash")
        EXIT_CRASH_NATIVE -> Triage(TriageKind.Crash, uiText(R.string.diag_internal_crash), TriageAction.ShareLogs, "crash_native")
        EXIT_ANR -> Triage(TriageKind.Hang, uiText(R.string.diag_anr), TriageAction.ShareLogs, "anr")
        EXIT_INITIALIZATION_FAILURE -> Triage(TriageKind.Crash, uiText(R.string.diag_initialization), TriageAction.ShareLogs, "initialization_failure")
        else -> null
    }

    /** Local report category (native outbox); null for a report the user asked for. */
    fun reportCategory(category: String): Triage? = when (category) {
        "application_error" -> Triage(TriageKind.Crash, uiText(R.string.diag_app_error_reason), TriageAction.ShareLogs, category)
        "rust_panic" -> Triage(TriageKind.Crash, uiText(R.string.diag_component_error_reason), TriageAction.ShareLogs, category)
        "native_crash" -> Triage(TriageKind.Crash, uiText(R.string.diag_native_crash_reason), TriageAction.ShareLogs, category)
        "hang" -> Triage(TriageKind.Hang, uiText(R.string.diag_hang_reason), TriageAction.ShareLogs, category)
        "low_memory" -> Triage(TriageKind.SystemReclaimed,
            uiText(R.string.diag_reclaimed_memory), TriageAction.Retry, category)
        "webview_failure" -> Triage(TriageKind.Unknown, uiText(R.string.diag_webview_reason), TriageAction.Retry, category)
        else -> null
    }

    /** `ApplicationExitInfo` constants (API 30), copied so the rules run on the JVM. */
    const val EXIT_SIGNALED = 2
    const val EXIT_LOW_MEMORY = 3
    const val EXIT_CRASH = 4
    const val EXIT_CRASH_NATIVE = 5
    const val EXIT_ANR = 6
    const val EXIT_INITIALIZATION_FAILURE = 7
    const val EXIT_EXCESSIVE_RESOURCE_USAGE = 9
    const val EXIT_FREEZER = 14
    private const val SIGKILL = 9

    private fun t(kind: TriageKind, reason: String, action: TriageAction, code: String) = code to Triage(kind, reason, action, code)

    /** Every code of Rust `LaunchError::code` (28); a new code falls back to [TriageKind.Unknown]. */
    internal val LAUNCH: Map<String, Triage> get() = mapOf(
        t(TriageKind.GameFiles, uiText(R.string.diag_app_not_installed), TriageAction.ShareLogs, "app_not_installed"),
        t(TriageKind.GameFiles, uiText(R.string.diag_install_incomplete), TriageAction.Retry, "install_incomplete"),
        t(TriageKind.Integrity, uiText(R.string.diag_manifest_invalid), TriageAction.ShareLogs, "manifest_invalid"),
        t(TriageKind.GameFiles, uiText(R.string.diag_install_dir_missing), TriageAction.ShareLogs, "install_dir_missing"),
        t(TriageKind.GameFiles, uiText(R.string.diag_exe_not_found), TriageAction.ShareLogs, "exe_not_found"),
        t(TriageKind.Unsupported, uiText(R.string.diag_anti_cheat), TriageAction.ShareLogs, "anti_cheat"),
        t(TriageKind.Unsupported, uiText(R.string.diag_launcher_required), TriageAction.ShareLogs, "launcher_required"),
        t(TriageKind.GameFiles, uiText(R.string.diag_exe_not_windows), TriageAction.ShareLogs, "exe_not_windows"),
        t(TriageKind.Unsupported, uiText(R.string.diag_exe_arch), TriageAction.ShareLogs, "exe_arch_unsupported"),
        t(TriageKind.Components, uiText(R.string.diag_wine_missing), TriageAction.OpenComponents, "wine_missing"),
        t(TriageKind.Components, uiText(R.string.diag_wine_arch, HomeUiText.titleWineArch), TriageAction.OpenComponents, "wine_arch_missing"),
        t(TriageKind.Unsupported, uiText(R.string.diag_steam_client_required), TriageAction.TrySteamClient, "steam_client_required"),
        // Exited before its first picture with steam_api present (not a refusal before start): copy table.
        t(TriageKind.Unsupported, HomeUiText.takeoverSteamworksBridgeBody, TriageAction.TrySteamClient,
            GuestLaunchStatus.STEAMWORKS_BRIDGE_MISSING),
        t(TriageKind.Display, uiText(R.string.diag_exited_early), TriageAction.Retry, "exited_before_first_present"),
        t(TriageKind.Display, uiText(R.string.diag_no_picture_received), TriageAction.Retry, "no_first_present"),
        t(TriageKind.Integrity, uiText(R.string.diag_components_invalid), TriageAction.OpenComponents, "components_invalid"),
        t(TriageKind.Crash, uiText(R.string.diag_spawn_failed), TriageAction.Retry, "spawn_failed"),
        t(TriageKind.Display, uiText(R.string.diag_presentation_lost), TriageAction.Retry, "presentation_lost"),
        t(TriageKind.Components, uiText(R.string.diag_steam_missing), TriageAction.OpenComponents, "steam_missing"),
        t(TriageKind.Components, uiText(R.string.diag_x86_launch_failed), TriageAction.OpenComponents, "x86_launch_failed"),
        t(TriageKind.Components, uiText(R.string.diag_desktop_not_installed), TriageAction.OpenComponents, "desktop_not_installed"),
        t(TriageKind.Crash, uiText(R.string.diag_desktop_exited), TriageAction.Retry, "desktop_exited"),
        t(TriageKind.Space, uiText(R.string.diag_space_insufficient), TriageAction.OpenStorage, "space_insufficient"),
        t(TriageKind.Display, uiText(R.string.diag_steam_present_unavailable), TriageAction.Retry,
            GuestLaunchStatus.STEAM_PRESENT_UNAVAILABLE),
        t(TriageKind.GameFiles, uiText(R.string.diag_title_shadowed), TriageAction.ShareLogs, "title_shadowed"),
        // These codes have a failure page of their own (SessionTakeoverPolicy); one sentence per code,
        // shared with that page via HomeUiText. library_dir_not_allowed names no path rules.
        t(TriageKind.Crash, HomeUiText.takeoverSteamCrashedBody, TriageAction.Retry, GuestLaunchStatus.STEAM_CLIENT_CRASHED),
        t(TriageKind.GameFiles, HomeUiText.takeoverLibraryDirBody, TriageAction.ShareLogs,
            GuestLaunchStatus.LIBRARY_DIR_NOT_ALLOWED),
        t(TriageKind.GameFiles, HomeUiText.takeoverGameVolumeBody, TriageAction.Retry,
            GuestLaunchStatus.GAME_VOLUME_UNAVAILABLE),
    )
}
