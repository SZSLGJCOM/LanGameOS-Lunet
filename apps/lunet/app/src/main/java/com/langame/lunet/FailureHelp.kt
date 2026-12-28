package com.langame.lunet

/** Game cards and launch dialogs describe the same native refusal. */
internal data class FailureHelp(val label: String, val advice: String, val action: Action? = null) {
    enum class Action { Rescan, Updates, Diagnostics }

    companion object {
        fun forTitle(code: String?): FailureHelp = when (code) {
            "anti_cheat" -> FailureHelp(HomeUiText.titleAntiCheat, uiText(R.string.diag_stream_instead))
            "launcher_required" -> FailureHelp(HomeUiText.titleLauncherRequired, uiText(R.string.diag_launch_epic))
            "wine_arch_missing" -> FailureHelp(HomeUiText.titleWineArch, uiText(R.string.diag_check_updates), Action.Updates)
            "exe_not_windows" -> FailureHelp(HomeUiText.titleNotWindows, uiText(R.string.diag_windows_only))
            "exe_not_found", "install_dir_missing" ->
                FailureHelp(HomeUiText.titleExeMissing, uiText(R.string.diag_check_files), Action.Rescan)
            "install_incomplete" -> FailureHelp(HomeUiText.titleInstallIncomplete, uiText(R.string.diag_finish_install))
            TitleShadowing.LAUNCH_ERROR -> FailureHelp(HomeUiText.titleShadowed, uiText(R.string.diag_keep_both))
            else -> FailureHelp(HomeUiText.titleUnavailable, uiText(R.string.diag_export_if_repeated), Action.Diagnostics)
        }
    }
}
