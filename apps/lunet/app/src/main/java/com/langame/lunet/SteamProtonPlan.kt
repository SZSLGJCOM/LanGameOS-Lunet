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
    fun approvedTools(tools: List<String>, setup: Boolean): List<String>? {
        check(missing.containsAll(tools)) { uiText(R.string.steam_installation_changed) }
        check(!setup || needsValveSetup) { uiText(R.string.steam_runtime_changed) }
        // Valve resolves its runtime through the Steam client without an install URI.
        return if (setup) null else tools
    }

    companion object {
        val TOOL = SteamProtonTool.Overlay.id
        const val PROTON = "4628740"
        const val RUNTIME = "4185400"

        fun selected(mode: SteamProtonMode, recommendation: String?): SteamProtonTool? = when (mode) {
            SteamProtonMode.Auto -> SteamProtonTool.entries.firstOrNull { it.id == recommendation }
            SteamProtonMode.Enabled -> SteamProtonTool.Overlay
            SteamProtonMode.Mobile -> SteamProtonTool.Mobile
            SteamProtonMode.Original -> null
        }

        fun recommended(mode: SteamProtonMode, tool: String?): Boolean = selected(mode, tool) != null

        fun dependencyName(id: String): String = when (id) {
            PROTON -> "Proton 11.0 (ARM64)"
            RUNTIME -> "Steam Linux Runtime 4.0 (Arm64)"
            else -> error(uiText(R.string.steam_unknown_runtime))
        }
    }
}

/** Installs can bring in another tool automatically. Check the actual files before each step. */
internal class SteamProtonQueue(private val approved: List<String>) {
    init {
        require(approved.isNotEmpty() && approved.distinct() == approved)
        approved.forEach(SteamProtonPlan::dependencyName)
    }
    private val sent = mutableSetOf(approved.first())
    private var finished = false

    fun advance(missing: List<String>, install: (String) -> Boolean, launch: () -> Boolean): Boolean {
        if (finished) return true
        check(approved.containsAll(missing)) { uiText(R.string.steam_component_changed) }
        if (missing.isEmpty()) {
            finished = launch()
        } else if (missing.none { it in sent }) {
            val next = missing.first()
            if (install(next)) sent.add(next)
        }
        return finished
    }
}
