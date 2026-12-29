package com.langame.lunet

import android.content.Context
import android.os.Bundle
import org.json.JSONObject
import java.io.File
import java.util.UUID

/** The exported guest Activity receives only a single-use reference bound to this game and library. */
internal object SteamProtonSetup {
    const val EXTRA = "com.langame.lunet.extra.PROTON_SETUP"
    private data class Ticket(val id: String, val game: String, val dir: String, val tool: SteamProtonTool)
    private var pending: Ticket? = null

    @Synchronized
    fun authorize(game: String, dir: String, tool: SteamProtonTool): String {
        require(SteamClientAction.validAppId(game))
        val id = UUID.randomUUID().toString()
        pending = Ticket(id, game, dir, tool)
        return id
    }

    @Synchronized
    fun consume(id: String?, args: Bundle?): Bundle? {
        val ticket = pending ?: return null
        if (ticket.id != id || ticket.game != args?.getString("game") || ticket.dir != args.getString("dir")) return null
        pending = null
        return Bundle().apply { putString("tool", ticket.tool.id) }
    }

    fun redeem(context: Context, token: String, game: String, dir: File): SteamProtonTool? {
        val args = Bundle().apply { putString("game", game); putString("dir", dir.absolutePath) }
        val id = context.contentResolver.call(LocalRuntimeStateProvider.uri(context), EXTRA, token, args)
            ?.getString("tool")
        return SteamProtonTool.entries.firstOrNull { it.id == id }
    }

    /** Called only after the setup session has released Steam's configuration. */
    fun complete(context: Context, setup: SteamStartup.Setup) {
        if (setup.inherited) {
            check(ComponentManager.canResumeSteam(context, setup.dir, setup.game)) { uiText(R.string.steam_choice_changed) }
            return
        }
        fun request(action: String) = ComponentManager.steamProton(
            context, setup.dir, setup.game, setup.tool.operation(action))
        val plan = request("route")
        check(plan.optString("mapping") == "setup") { uiText(R.string.steam_choice_changed) }
        check(missing(plan).isEmpty()) { uiText(R.string.steam_prepare_failed) }
        check(request("auto").getBoolean("selected")) { uiText(R.string.steam_choice_changed) }
    }

    fun missing(reply: JSONObject): List<String> {
        val ids = reply.getJSONArray("missing")
        return List(ids.length()) { ids.getString(it).also(SteamProtonPlan::dependencyName) }
    }
}
