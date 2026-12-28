package com.langame.lunet

/**
 * Wine, DXVK and FEX come from the Rust D3D11 setup plan. Exclude its rootfs so
 * installing the layer for Steam does not download a second system image.
 * Steam controls its own per-game compatibility selection.
 */
internal sealed interface WineLayerState {
    /** Every layer slot has an active (installed, fitting) component. */
    data class Ready(val active: Map<String, String>) : WineLayerState
    /** Missing parts can be installed from the configured sources. */
    data class Installable(val items: List<SetupItem>, val active: Map<String, String>) : WineLayerState {
        val downloadBytes: Long get() = items.sumOf { it.remaining }
    }
    /** A missing part has no candidate for this device, or no configured source. */
    data class Blocked(val blocks: List<SetupBlock>) : WineLayerState
    data object NoCatalog : WineLayerState
    /** This device runs no local Linux guest. */
    data object Unsupported : WineLayerState
}

internal object WineLayer {
    /** Layer slots, in install order (Rust slot names). */
    val SLOTS = listOf("wine", "dxvk", "x86Emulator")
    /** Rust setup / readiness profile whose plan the layer comes from. */
    const val PROFILE = "d3d11"

    fun decide(
        readiness: String,
        catalogConfigured: Boolean,
        active: Map<String, String?>,
        install: List<SetupItem>,
        blocked: List<SetupBlock>,
        emulatorRequired: Boolean = true,
    ): WineLayerState {
        val required = if (emulatorRequired) SLOTS else SLOTS - "x86Emulator"
        if (readiness == "unsupported") return WineLayerState.Unsupported
        val present = required.mapNotNull { slot -> active[slot]?.takeIf(String::isNotEmpty)?.let { slot to it } }.toMap()
        if (present.size == required.size) return WineLayerState.Ready(present)
        if (!catalogConfigured) return WineLayerState.NoCatalog
        val blocks = blocked.filter { it.slot in required && it.slot !in present }
        val items = install.filter { it.slot in required && it.slot !in present }.sortedBy { required.indexOf(it.slot) }
        val covered = present.keys + items.map { it.slot }
        // Never install part of the layer when the rest cannot come.
        if (blocks.isNotEmpty() || !covered.containsAll(required)) {
            return WineLayerState.Blocked(blocks.ifEmpty { (required - covered).map { SetupBlock(it, "noCandidate") } })
        }
        return WineLayerState.Installable(items, present)
    }
}

internal object WineLayerText {
    val TITLE get() = uiText(R.string.setup_wine_title)

    val ABOUT get() = uiText(R.string.setup_wine_about)

    val STEAM get() = uiText(R.string.setup_wine_steam)

    fun slot(slot: String) = when (slot) {
        "wine" -> "Wine"
        "dxvk" -> "DXVK"
        "x86Emulator" -> uiText(R.string.setup_slot_fex)
        else -> slot
    }

    fun status(state: WineLayerState): String = when (state) {
        is WineLayerState.Ready -> uiText(R.string.setup_wine_ready,
            state.active.entries.joinToString(uiText(R.string.update_list_separator)) { (key, id) -> "${slot(key)} $id" })
        is WineLayerState.Installable -> uiText(R.string.setup_wine_missing,
            state.items.joinToString(uiText(R.string.update_list_separator)) { slot(it.slot) }, StoragePolicy.size(state.downloadBytes))
        is WineLayerState.Blocked -> uiText(R.string.setup_wine_blocked,
            state.blocks.joinToString(uiText(R.string.setup_wine_separator)) { uiText(R.string.setup_label_value, slot(it.slot), blocked(it.reason)) })
        WineLayerState.NoCatalog -> uiText(R.string.setup_wine_no_catalog)
        WineLayerState.Unsupported -> uiText(R.string.setup_wine_unsupported)
    }

    private fun blocked(reason: String) = when (reason) {
        "noSource" -> uiText(R.string.setup_wine_no_source)
        "noCandidate" -> uiText(R.string.setup_wine_no_candidate)
        else -> uiText(R.string.setup_wine_failed_reason, reason)
    }
}
