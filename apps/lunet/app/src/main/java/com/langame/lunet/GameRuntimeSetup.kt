package com.langame.lunet

import org.json.JSONArray
import org.json.JSONObject

/** A game uses one shared runtime. No game ID or compatibility list participates in setup. */
internal enum class GameRuntime(val type: GuestSessionType) {
    SteamClient(GuestSessionType.STEAM),
    SteamDirect(GuestSessionType.STEAM),
    EpicClient(GuestSessionType.D3D11),
    Local(GuestSessionType.D3D11),
}

/** One native readiness profile. Keep even the fillable slots of a blocked profile. */
internal data class RuntimeProfile(
    val readiness: String,
    val install: List<SetupItem> = emptyList(),
    val blocked: List<SetupBlock> = emptyList(),
    val optional: List<SetupItem> = emptyList(),
    val emulatorRequired: Boolean = true,
) {
    fun plan(configured: Boolean): SetupPlan = SetupPlan.decide(readiness, configured, install, blocked, optional)

    companion object {
        fun read(status: JSONObject, profile: String): RuntimeProfile {
            val setup = status.optJSONObject("setup")?.optJSONObject(profile)
            fun items(key: String) = objects(setup?.optJSONArray(key)).map { it.setupItem(it.getString("slot")) }
            return RuntimeProfile(
                status.optJSONObject("profiles")?.optString(profile).orEmpty(),
                items("install"),
                objects(setup?.optJSONArray("blocked")).map { SetupBlock(it.getString("slot"), it.getString("reason")) },
                items("optional"),
                setup?.optBoolean("emulatorRequired", true) ?: true,
            )
        }
    }
}

/**
 * Rust selects the packages for this GPU. Combine its plans without changing any pins.
 * Steam direct and the Epic client need the complete system plus Wine. Neither installs Steam.
 */
internal class GameRuntimeSetup(
    private val configured: Boolean,
    private val steam: RuntimeProfile,
    private val local: RuntimeProfile,
    private val active: Map<String, String>,
) {
    val windows: WineLayerState by lazy {
        WineLayer.decide(local.readiness, configured, active, local.install, local.blocked, local.emulatorRequired)
    }

    /** A fresh supported device can lack a driver until installation. A failed installed driver stays blocked. */
    val needsDriver: Boolean get() = steam.readiness == "needsComponents" && "vulkanDriver" !in active &&
        (!configured || steam.install.any { it.slot == "vulkanDriver" } || steam.blocked.any { it.slot == "vulkanDriver" })

    fun plan(game: GameRuntime): SetupPlan {
        val localGame = game == GameRuntime.Local
        val base = (if (localGame) local else steam).plan(configured)
        if (base != SetupPlan.Ready && base !is SetupPlan.Install) return base

        // An existing Wine installation may use Box64 or have DXVK disabled per game.
        // Do not replace it or force another translator onto a working Steam setup.
        val needsLayer = "wine" !in active || (!local.emulatorRequired && "dxvk" !in active)
        val needWindows = (game == GameRuntime.SteamDirect || game == GameRuntime.EpicClient) && needsLayer
        if (base == SetupPlan.Ready && !needWindows) return SetupPlan.Ready
        val required = (base as? SetupPlan.Install)?.items.orEmpty().toMutableList()
        if (needWindows) {
            when (val layer = windows) {
                is WineLayerState.Installable -> required += layer.items
                is WineLayerState.Blocked -> return SetupPlan.Blocked(layer.blocks)
                WineLayerState.NoCatalog -> return SetupPlan.NoCatalog
                WineLayerState.Unsupported -> return SetupPlan.Unsupported
                is WineLayerState.Ready -> Unit
            }
        }

        // The other entry can be included in the same download, but never blocks this one.
        val other = (if (localGame) steam else local).plan(configured)
        val extra = (other as? SetupPlan.Install)?.items.orEmpty().toMutableList()
        if (game == GameRuntime.SteamClient) {
            extra += (windows as? WineLayerState.Installable)?.items.orEmpty()
        }
        val available = (local.optional + steam.optional).associateBy { it.slot }
        val wine = (required + extra).firstOrNull { it.slot == "wine" }
        if (wine != null) {
            val translation = when (wine.abi) {
                "x86_64-linux" -> if ("fexRootfsDir" in active || "fexRootfs" in active) null
                    else available["fexRootfsDir"] ?: available["fexRootfs"]
                "arm64ec-linux", "arm64x-linux", "aarch64-linux" ->
                    available["fexDll"]?.takeIf { local.emulatorRequired }
                else -> null
            }
            // Keep translation files with their Wine install even if the other platform is deselected.
            if (translation != null) (if (wine in required) required else extra).add(translation)
        }
        if (wine != null || "wine" in active) available["vkd3d"]?.let(extra::add)

        // Fetch the small driver before the system image. Commit Wine last so cancelling
        // during setup cannot leave Steam direct looking ready.
        fun ordered(items: List<SetupItem>) = items.distinctBy { it.id }.sortedBy {
            when (it.slot) {
                "vulkanDriver" -> -1
                "wine" -> 1
                else -> 0
            }
        }
        val requiredIds = required.mapTo(HashSet()) { it.id }
        return SetupPlan.Install(ordered(required), ordered(extra.filterNot { it.id in requiredIds }))
    }

    companion object {
        fun read(status: JSONObject) = GameRuntimeSetup(
            status.optBoolean("catalogConfigured"),
            RuntimeProfile.read(status, "steam"),
            RuntimeProfile.read(status, WineLayer.PROFILE),
            objects(status.optJSONArray("slots")).mapNotNull { slot ->
                if (slot.isNull("active")) null else slot.optString("active").takeIf(String::isNotEmpty)?.let { id ->
                    slot.getString("slot") to id
                }
            }.toMap(),
        )
    }
}

internal fun SetupPlan.needsCatalog(): Boolean = this == SetupPlan.NoCatalog ||
    (this is SetupPlan.Blocked && blocks.any { it.reason == "noCandidate" })

internal fun SetupPlan.Install.canStart(free: Long, verified: Boolean, metered: Boolean): Boolean =
    verified && !metered && items.isNotEmpty() && SetupSpace.of(items, free).shortfall == 0L

private fun JSONObject.setupItem(slot: String) = SetupItem(
    slot, getString("id"), getString("version"), getLong("size"),
    optLong("downloaded"), optString("abi"), optLong("unpackedSize").takeIf { it > 0 },
)

/** A game can select an exact compatibility tool even when a different tool is active. */
internal fun steamToolPlan(status: JSONObject, tool: SteamProtonTool): SetupPlan {
    if (!status.optBoolean("catalogConfigured")) return SetupPlan.NoCatalog
    val slot = objects(status.optJSONArray("slots")).firstOrNull { it.optString("slot") == "steamProton" }
    val candidate = objects(slot?.optJSONArray("candidates")).firstOrNull { it.getString("id") == tool.id }
        ?: return SetupPlan.Blocked(listOf(SetupBlock("steamProton", "noCandidate")))
    if (candidate.optBoolean("installed")) return SetupPlan.Ready
    if (candidate.optBoolean("held") || status.optString("signature") != "verified" || !candidate.optBoolean("sourceConfigured")) {
        return SetupPlan.Blocked(listOf(SetupBlock("steamProton", "noSource")))
    }
    return SetupPlan.Install(listOf(candidate.setupItem("steamProton")))
}

private fun objects(array: JSONArray?): List<JSONObject> =
    if (array == null) emptyList() else List(array.length()) { array.getJSONObject(it) }
