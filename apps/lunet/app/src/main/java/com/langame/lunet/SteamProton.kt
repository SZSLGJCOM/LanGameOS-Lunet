package com.langame.lunet

import android.app.Activity
import android.content.Context
import android.os.Handler
import android.os.Looper
import android.widget.Toast
import org.json.JSONObject
import java.io.File

/** All decisions happen in the home process, before dispatching a guest session. */
internal object SteamProton {
    const val PREFS = "steam-proton"
    private val main = Handler(Looper.getMainLooper())
    private var games: JSONObject? = null

    private fun recommendation(context: Context, game: String): String? {
        val table = games ?: context.resources.openRawResource(R.raw.steam_compatibility)
            .bufferedReader().use { input ->
                val data = JSONObject(input.readText())
                check(data.getInt("schema") == 1)
                data.getJSONObject("games").also { games = it }
            }
        return table.optString(game).takeIf { it.isNotEmpty() }
    }

    private fun prefs(context: Context) = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
    private fun mode(context: Context, id: String) = when (prefs(context).getString(id, null)) {
        "proton" -> SteamProtonMode.Enabled
        "mobile" -> SteamProtonMode.Mobile
        "original" -> SteamProtonMode.Original
        else -> SteamProtonMode.Auto
    }

    fun useClient(context: Context, id: String): Boolean = SteamClientAction.validAppId(id) &&
        SteamProtonPlan.recommended(mode(context, id), recommendation(context, id))

    private fun directory(context: Context, path: String?) =
        path?.let(::File) ?: GuestRuntimeFiles.defaultSteamDir(context) ?: File(context.filesDir, "steam")

    private fun read(context: Context, dir: File, game: String?, tool: SteamProtonTool, automatic: Boolean = false): SteamProtonPlan {
        val reply = ComponentManager.steamProton(context, dir, game, tool.operation(if (automatic) "route" else "status"))
        return SteamProtonPlan(reply.getBoolean("configured"), reply.getBoolean("installed"),
            reply.optString("mapping"), SteamProtonDownloads.missing(reply), reply.getBoolean("setup"))
    }

    private fun assets(context: Context, tool: SteamProtonTool): Boolean =
        context.assets.list("guest")?.contains("${tool.id}.tar.zst") == true

    private fun stageLocalTool(context: Context, tool: SteamProtonTool) {
        check(GuestRuntimeFiles.stageProtonTool(context, tool)) { uiText(R.string.steam_tool_missing) }
    }

    private fun install(activity: Activity, dir: File, tool: SteamProtonTool) {
        val status = ComponentManager.status(activity)
        val slots = status.getJSONArray("slots")
        val slot = (0 until slots.length()).map { slots.getJSONObject(it) }
            .firstOrNull { it.optString("slot") == "steamProton" }
        val candidates = slot?.optJSONArray("candidates")
        val candidate = candidates?.let { list -> (0 until list.length()).map { list.getJSONObject(it) }
            .firstOrNull { it.getString("id") == tool.id } }
        if (candidate?.optBoolean("installed") != true) {
            if (candidate?.optBoolean("sourceConfigured") == true && status.optString("signature") == "verified") {
                ComponentManager.downloadAndInstall(activity, candidate.getString("id"), progress = { _, _ -> })
            } else if (assets(activity, tool)) {
                stageLocalTool(activity, tool)
            } else {
                error(uiText(R.string.steam_tool_unavailable, tool.label))
            }
        }
        check(ComponentManager.steamProton(activity, dir, null, tool.operation("install")).getBoolean("installed"))
    }

    private fun <T> work(
        activity: Activity, progress: String? = null, task: () -> T, done: (T) -> Unit,
    ) {
        val dialog = progress?.let { LunetSheet(activity, it).text(uiText(R.string.steam_wait)).show().apply { setCancelable(false) } }
        ComponentManager.submit(task) { result ->
            main.post {
                if (activity.isDestroyed || activity.isFinishing) return@post
                dialog?.dismiss()
                result.fold(onSuccess = done, onFailure = {
                    LunetSheet(activity, uiText(R.string.steam_tool_failed))
                        .text(it.message ?: uiText(R.string.steam_tool_retry))
                        .action(HomeUiText.components) { ComponentsSheet.showDetails(activity) }.show()
                })
            }
        }
    }

    fun component(activity: Activity, sheet: LunetSheet) {
        SteamProtonTool.entries.forEach { component(activity, sheet, it) }
    }

    private fun component(activity: Activity, sheet: LunetSheet, tool: SteamProtonTool) {
        val description = when (tool) {
            SteamProtonTool.Overlay -> uiText(R.string.steam_proton_overlay)
            SteamProtonTool.Mobile -> uiText(R.string.steam_proton_mobile)
        }
        sheet.action(tool.label, description = description) {
            val dir = directory(activity, null)
            work(activity, task = { read(activity, dir, null, tool) }) { plan ->
                val info = LunetSheet(activity, tool.label)
                    .text(if (plan.installed) uiText(R.string.steam_verified) else uiText(R.string.steam_tool_scope))
                if (plan.missing.isNotEmpty()) info.text(uiText(R.string.steam_install_dependencies,
                    plan.missing.joinToString(uiText(R.string.steam_and), transform = SteamProtonPlan::dependencyName)))
                if (!plan.installed) info.action(uiText(R.string.steam_install_tool)) {
                    work(activity, uiText(R.string.steam_installing_tool), { install(activity, dir, tool) }) {
                        Toast.makeText(activity, uiText(R.string.steam_tool_installed, tool.label), Toast.LENGTH_SHORT).show()
                    }
                }
                info.text(uiText(R.string.steam_change_tool)).show()
            }
        }
    }

    fun settings(
        activity: Activity, sheet: LunetSheet, id: String, path: String?,
        compatibility: BundledSteamCompatibility.Review?, reload: () -> Unit,
    ) {
        val recommended = SteamProtonPlan.selected(SteamProtonMode.Auto, recommendation(activity, id))
        val mode = mode(activity, id)
        val automatic = recommended?.let { uiText(R.string.steam_auto_tool, it.label) } ?: uiText(R.string.steam_auto_original)
        val current = when (mode) {
            SteamProtonMode.Enabled -> uiText(R.string.steam_use_tool, SteamProtonTool.Overlay.label)
            SteamProtonMode.Mobile -> uiText(R.string.steam_use_tool, SteamProtonTool.Mobile.label)
            SteamProtonMode.Original -> uiText(R.string.steam_original)
            SteamProtonMode.Auto -> automatic
        }
        val description = compatibility?.let { "$current\n${it.summary}" } ?: current
        sheet.action(uiText(R.string.steam_launch_method), description = description) {
            val dir = directory(activity, path)
            fun save(value: String?) {
                prefs(activity).edit().putString(id, value).apply()
                reload()
            }
            val picker = LunetSheet(activity, uiText(R.string.steam_launch_method))
                .text(uiText(R.string.steam_launch_scope))
            if (compatibility != null) {
                picker.section(uiText(R.string.steam_bundled_records)).text(compatibility.details)
                    .section(uiText(R.string.steam_game_launch_settings))
            }
            picker.action(automatic, selected = mode == SteamProtonMode.Auto,
                    description = uiText(R.string.steam_keep_tools)) {
                    if (recommended != null && (mode == recommended.mode || mode == SteamProtonMode.Auto)) save(null)
                    else work(activity, task = { ComponentManager.steamProton(activity, dir, id, "restore") }) { save(null) }
                }
            for (tool in SteamProtonTool.entries) {
                val detail = when (tool) {
                    SteamProtonTool.Overlay -> uiText(R.string.steam_overlay_details)
                    SteamProtonTool.Mobile -> uiText(R.string.steam_mobile_details)
                }
                picker.action(tool.label, selected = mode == tool.mode, description = detail) {
                    prepare(activity, id, dir, tool, manual = true, openSteam = null) { save(tool.preference) }
                }
            }
            picker.action(uiText(R.string.steam_restore_original), selected = mode == SteamProtonMode.Original,
                description = uiText(R.string.steam_restore_original_hint)) {
                work(activity, task = { ComponentManager.steamProton(activity, dir, id, "restore") }) { save("original") }
            }.show()
        }
    }

    fun launch(activity: Activity, game: SteamGame, openSteam: () -> Unit, start: (List<String>) -> Unit) {
        val tool = SteamProtonPlan.selected(mode(activity, game.appId), recommendation(activity, game.appId))
            ?: return start(emptyList())
        prepare(activity, game.appId, directory(activity, game.steamDir), tool, false, openSteam, start)
    }

    private fun prepare(
        activity: Activity, id: String, dir: File, tool: SteamProtonTool, manual: Boolean,
        openSteam: (() -> Unit)?, start: (List<String>) -> Unit,
    ) {
        work(activity, task = { read(activity, dir, id, tool, automatic = !manual) }) { plan ->
            if (!plan.configured) {
                val info = LunetSheet(activity, uiText(R.string.steam_sign_in)).text(uiText(R.string.steam_sign_in_hint))
                if (openSteam != null) info.action(HomeUiText.openSteamInstall) { openSteam() }
                info.show()
                return@work
            }
            if (!manual && plan.fromSteam) {
                Toast.makeText(activity, uiText(R.string.steam_kept_settings), Toast.LENGTH_SHORT).show()
                start(emptyList())
                return@work
            }
            val valveSetup = plan.needsValveSetup
            fun applyChoice() {
                work(activity, if (plan.installed) null else uiText(R.string.steam_installing_version, tool.label), {
                    if (!plan.installed) install(activity, dir, tool)
                    else if (tool == SteamProtonTool.Overlay && assets(activity, tool)) stageLocalTool(activity, tool)
                    val selected = ComponentManager.steamProton(activity, dir, id, tool.operation(plan.operation(manual)))
                    check(selected.getBoolean("selected")) { uiText(R.string.steam_choice_changed) }
                    plan.approvedTools(SteamProtonDownloads.missing(selected), selected.getBoolean("setup"))
                }) { tools ->
                    if (tools == null) {
                        // Steam resolves the ARM64 runtime as a dependency of Valve's Proton.
                        // Switch back after Steam exits and both dependencies are ready.
                        requireNotNull(openSteam).invoke()
                    } else start(tools)
                }
            }
            if (plan.ready && (!manual || !plan.fromSteam)) {
                applyChoice()
                return@work
            }
            val info = LunetSheet(activity, if (manual) uiText(R.string.steam_enable_tool, tool.label) else uiText(R.string.steam_prepare_runtime))
            if (!plan.installed) info.text(uiText(R.string.steam_install_version, tool.label))
            if (manual && plan.fromSteam) info.text(uiText(R.string.steam_switch_tool))
            if (plan.missing.isNotEmpty()) {
                val tools = plan.missing.joinToString(uiText(R.string.steam_and), transform = SteamProtonPlan::dependencyName)
                info.text(if (valveSetup) uiText(R.string.steam_install_valve, tools, tool.label)
                    else if (manual) uiText(R.string.steam_install_manual, tools)
                    else uiText(R.string.steam_install_automatic, tools))
            }
            info.action(if (manual) uiText(R.string.steam_enable) else if (valveSetup) uiText(R.string.steam_install_in_steam) else uiText(R.string.steam_install_and_launch)) { applyChoice() }
                .action(uiText(R.string.action_cancel)) {}.show()
        }
    }
}
