package com.langame.lunet

/**
 * Repairs are offered in order of impact. [SelfRepairScreen] asks for confirmation
 * and blocks changes while a session or component installation is active.
 */
internal enum class RepairStep(
    private val labelRes: Int,
    private val removedRes: Int,
    private val keptRes: Int,
    private val undoRes: Int,
    val heavy: Boolean = false,
) {
    RecoverComponents(R.string.diag_repair_components,
        R.string.diag_repair_components_remove,
        R.string.diag_repair_components_keep,
        R.string.diag_repair_components_undo),
    RecoverImports(R.string.diag_repair_imports,
        R.string.diag_repair_imports_remove,
        R.string.diag_repair_imports_keep,
        R.string.diag_repair_imports_undo),
    InstallWineLayer(R.string.diag_install_wine,
        R.string.diag_install_wine_remove,
        R.string.diag_install_wine_keep,
        R.string.diag_install_wine_undo),
    ResetGameSettings(R.string.diag_reset_game,
        R.string.diag_reset_game_remove,
        R.string.diag_reset_game_keep,
        R.string.diag_reset_game_undo),
    RestartDesktopDownload(R.string.diag_restart_desktop,
        R.string.diag_restart_desktop_remove,
        R.string.diag_restart_desktop_keep,
        R.string.diag_restart_desktop_undo),
    RefetchSteamClient(R.string.diag_refetch_steam,
        R.string.diag_refetch_steam_remove,
        R.string.diag_refetch_steam_keep,
        R.string.diag_refetch_steam_undo, heavy = true),
    ResetPrefix(R.string.diag_reset_prefix,
        R.string.diag_reset_prefix_remove,
        R.string.diag_reset_prefix_keep,
        R.string.diag_reset_prefix_undo, heavy = true);

    val label: String get() = uiText(labelRes)
    val effect: ActionEffect get() = ActionEffect(uiText(removedRes), uiText(keptRes), uiText(undoRes))
}

/** What the failure screen knows besides the triage. */
internal data class RepairContext(
    /** Per-game settings key (Steam AppID or title id), when the failure belongs to one game. */
    val game: String? = null,
    /** Store profile of the session (`steam` / `vkcube`), when known. */
    val profile: String? = null,
    /** Consecutive Steam sessions without a picture ([SteamRefetchPolicy.consecutive]). */
    val steamNoPicture: Int = 0,
    /** Steam client maintenance is available from the home activity. */
    val canRefetchSteam: Boolean = false,
)

internal object SelfRepairPlan {
    /** Repair steps for [triage], lightest first; empty when nothing here can help. */
    fun ladder(triage: Triage, context: RepairContext): List<RepairStep> {
        val steps = mutableListOf<RepairStep>()
        val game = context.game != null && context.profile != null
        val steamStuck = context.steamNoPicture >= SteamRefetchPolicy.THRESHOLD && context.canRefetchSteam
        when (triage.code) {
            in WINE_LAYER_CODES -> {
                steps += RepairStep.RecoverComponents
                steps += RepairStep.InstallWineLayer
                if (game) steps += RepairStep.ResetGameSettings
            }
            "wine_arch_missing", "components_invalid", "x86_launch_failed", "steam_missing" -> {
                steps += RepairStep.RecoverComponents
                if (game) steps += RepairStep.ResetGameSettings
            }
            in IMPORT_CODES -> steps += RepairStep.RecoverImports
            DesktopInstallFailure.VerifyFailed.code, DesktopInstallFailure.UnpackFailed.code ->
                steps += RepairStep.RestartDesktopDownload
            else -> when (triage.kind) {
                TriageKind.Display -> {
                    if (game) steps += RepairStep.ResetGameSettings
                    if (steamStuck) steps += RepairStep.RefetchSteamClient
                }
                TriageKind.Crash -> if (triage.code in SESSION_CRASH_CODES) {
                    steps += RepairStep.RecoverComponents
                    if (game) steps += RepairStep.ResetGameSettings
                    if (context.profile != null) steps += RepairStep.ResetPrefix
                }
                else -> Unit
            }
        }
        return steps
    }

    /** Wine itself is missing: the Windows compatibility layer install helps. */
    private val WINE_LAYER_CODES = setOf("wine_missing")
    /** A game folder that is missing or half-written may be an interrupted import. */
    private val IMPORT_CODES = setOf("install_dir_missing", "exe_not_found", "install_incomplete")
    /** Crashes inside a Linux session (not of the Android app itself). */
    private val SESSION_CRASH_CODES = setOf("guest_exited", "guest_wait", "spawn_failed")
}

/** Suggest a client repair after repeated Steam sessions with no picture. */
internal object SteamRefetchPolicy {
    const val THRESHOLD = 2

    /** Consecutive newest-first sessions in [logs] that were Steam and showed no picture. */
    fun consecutive(logs: List<SessionLog>): Int = logs.sortedByDescending { it.endedAtMs }
        .takeWhile(::steamWithoutPicture).size

    fun steamWithoutPicture(log: SessionLog): Boolean = when (log.reason) {
        GuestLaunchStatus.STEAM_PRESENT_UNAVAILABLE -> true
        in NO_PICTURE -> log.kind == STEAM
        else -> false
    }

    fun message(count: Int): String? = if (count < THRESHOLD) null else
        uiText(R.string.diag_steam_no_picture, count)

    private const val STEAM = "steam"
    private val NO_PICTURE = setOf("no_first_frame", "present_stall", "presentation_lost")
}
