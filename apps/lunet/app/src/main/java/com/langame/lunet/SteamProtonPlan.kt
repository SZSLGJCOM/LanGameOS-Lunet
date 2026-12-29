package com.langame.lunet

/** The same choice applies to the game card, recent games and settings. */
internal enum class SteamProtonMode { Auto, Enabled, Mobile, Original }

internal enum class SteamProtonTool(val id: String, val label: String, val mode: SteamProtonMode, val preference: String) {
    Overlay("proton-lunet-arm64", "Lunet Proton 11 (ARM64)", SteamProtonMode.Enabled, "proton"),
    Mobile("proton-lunet-mobile-arm64", "Lunet Proton Mobile 11 (ARM64)", SteamProtonMode.Mobile, "mobile");

    fun operation(op: String): String = if (this == Mobile) "mobile-$op" else op
}

internal data class SteamProtonPlan(
    val configured: Boolean,
    val installed: Boolean,
    val mapping: String,
    val missing: List<String>,
    val needsValveSetup: Boolean,
) {
    val fromSteam get() = mapping == "changed" || mapping == "other"
    val ready get() = configured && installed && missing.isEmpty()
    fun operation(manual: Boolean) = when {
        manual -> "enable"
        needsValveSetup -> "setup"
        else -> "auto"
    }

    /** Recheck the result of the native write against what the user approved. */
    fun checkSelection(tools: List<String>, setup: Boolean, manual: Boolean = false) {
        check(missing.containsAll(tools)) { uiText(R.string.steam_installation_changed) }
        check(!setup || needsValveSetup) { uiText(R.string.steam_runtime_changed) }
        check(manual || tools.isEmpty() || setup) { uiText(R.string.steam_installation_changed) }
    }

    companion object {
        const val PROTON = "4628740"
        const val RUNTIME = "4185400"

        fun selected(mode: SteamProtonMode, recommendation: String?): SteamProtonTool? = when (mode) {
            SteamProtonMode.Auto -> SteamProtonTool.entries.firstOrNull { it.id == recommendation }
            SteamProtonMode.Enabled -> SteamProtonTool.Overlay
            SteamProtonMode.Mobile -> SteamProtonTool.Mobile
            SteamProtonMode.Original -> null
        }

        fun dependencyName(id: String): String = when (id) {
            PROTON -> "Proton 11.0 (ARM64)"
            RUNTIME -> "Steam Linux Runtime 4.0 (Arm64)"
            else -> error(uiText(R.string.steam_unknown_runtime))
        }
    }
}
