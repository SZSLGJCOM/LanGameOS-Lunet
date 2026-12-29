package com.langame.lunet

import android.app.Activity
import android.content.Context
import android.os.Handler
import android.os.Looper
import android.widget.Toast
import org.json.JSONObject
import java.io.File

/** Prepare the client before dispatch. Steam resolves automatic choices inside the session. */
internal object SteamProton {
    const val PREFS = "steam-proton"
    private val main = Handler(Looper.getMainLooper())
    private fun prefs(context: Context) = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
    private fun mode(context: Context, id: String) = when (prefs(context).getString(id, null)) {
        "proton" -> SteamProtonMode.Enabled
        "mobile" -> SteamProtonMode.Mobile
        "original" -> SteamProtonMode.Original
        else -> SteamProtonMode.Auto
    }

    private fun directory(context: Context, path: String?) =
        path?.let(::File) ?: GuestRuntimeFiles.defaultSteamDir(context) ?: File(context.filesDir, "steam")

    private fun read(context: Context, dir: File, game: String?, tool: SteamProtonTool, automatic: Boolean = false): SteamProtonPlan {
        val reply = ComponentManager.steamProton(context, dir, game, tool.operation(if (automatic) "route" else "status"))
        return SteamProtonPlan(reply.getBoolean("configured"), reply.getBoolean("installed"),
            reply.optString("mapping"), SteamProtonSetup.missing(reply), reply.getBoolean("setup"))
    }

    private fun assets(context: Context, tool: SteamProtonTool): Boolean =
        context.assets.list("guest")?.contains("${tool.id}.tar.zst") == true

    private fun stageLocalTool(context: Context, tool: SteamProtonTool) {
        check(GuestRuntimeFiles.stageProtonTool(context, tool)) { uiText(R.string.steam_tool_missing) }
    }

    private fun provision(activity: Activity, dir: File, tool: SteamProtonTool, done: () -> Unit) {
        val unpack = {
            work(activity, uiText(R.string.steam_installing_tool), {
                if (dir == File(activity.filesDir, "steam")) check(dir.isDirectory || dir.mkdir())
                if (assets(activity, tool)) stageLocalTool(activity, tool)
                check(ComponentManager.steamProton(activity, dir, null, tool.operation("install")).getBoolean("installed"))
            }) { done() }
        }
        if (assets(activity, tool)) unpack()
        else ComponentSetupFlow.prepareTool(activity, tool, unpack)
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

    private fun available(context: Context, status: JSONObject, dir: File) = SteamProtonTool.entries.filter { tool ->
        val plan = steamToolPlan(status, tool)
        plan == SetupPlan.Ready || plan is SetupPlan.Install || assets(context, tool) ||
            File(dir, "compatibilitytools.d/${tool.id}/lunet-proton").isFile
    }

    fun component(activity: Activity, sheet: LunetSheet, status: JSONObject) {
        available(activity, status, directory(activity, null)).forEach { component(activity, sheet, it) }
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
                    provision(activity, dir, tool) {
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
        val mode = mode(activity, id)
        val automatic = uiText(R.string.steam_auto_original)
        val current = when (mode) {
            SteamProtonMode.Enabled -> uiText(R.string.steam_use_tool, SteamProtonTool.Overlay.label)
            SteamProtonMode.Mobile -> uiText(R.string.steam_use_tool, SteamProtonTool.Mobile.label)
            SteamProtonMode.Original -> uiText(R.string.steam_original)
            SteamProtonMode.Auto -> automatic
        }
        val description = compatibility?.let { "$current\n${it.summary}" } ?: current
        sheet.action(uiText(R.string.steam_launch_method), description = description) {
            val dir = directory(activity, path)
            work(activity, task = { available(activity, ComponentManager.status(activity), dir) }) { tools ->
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
                    work(activity, task = { ComponentManager.steamProton(activity, dir, id, "restore") }) { save(null) }
                }
                for (tool in tools) {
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
    }

    fun launch(
        activity: Activity, game: SteamGame?, clientDir: String?, openSteam: () -> Unit,
        start: (SteamProtonTool?) -> Unit,
    ) {
        if (game == null) return prepareClient(activity, clientDir) { start(null) }
        val choice = mode(activity, game.appId)
        val dir = directory(activity, game.steamDir ?: clientDir)
        fun route(pendingSetup: Boolean) {
            val tool = SteamProtonTool.forLaunch(choice, pendingSetup)
            when {
                tool != null -> prepare(activity, game.appId, dir, tool, false, openSteam, start)
                choice == SteamProtonMode.Original -> start(null)
                else -> prepareClient(activity, dir.path) { start(null) }
            }
        }
        if (choice != SteamProtonMode.Auto || dir != File(activity.filesDir, "steam") ||
            ComponentSetupFlow.installing() || sessionLive()) return route(false)

        // An interrupted download can leave this game on a temporary Valve tool.
        // Only a matching entry in Lunet's journal permits finishing that switch.
        work(activity, task = {
            dir.isDirectory && ComponentManager.hasPendingSteamSetup(activity, dir, game.appId)
        }) { pending ->
            if (mode(activity, game.appId) != choice || ComponentSetupFlow.installing() || sessionLive()) return@work
            route(pending)
        }
    }

    fun prepareClient(activity: Activity, path: String? = null, start: () -> Unit) {
        val dir = directory(activity, path)
        val tool = SteamProtonTool.Mobile
        if (dir != File(activity.filesDir, "steam") || File(dir, "compatibilitytools.d/${tool.id}").exists() ||
            ComponentSetupFlow.installing() || sessionLive()) {
            start()
            return
        }
        work(activity, task = {
            val plan = steamToolPlan(ComponentManager.status(activity), tool)
            plan == SetupPlan.Ready || plan is SetupPlan.Install || assets(activity, tool)
        }) { available ->
            if (available && !ComponentSetupFlow.installing() && !sessionLive()) provision(activity, dir, tool, start)
            else start()
        }
    }

    private fun prepare(
        activity: Activity, id: String, dir: File, tool: SteamProtonTool, manual: Boolean,
        openSteam: (() -> Unit)?, start: (SteamProtonTool?) -> Unit,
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
                start(null)
                return@work
            }
            fun selectTool() {
                work(activity, task = {
                    if (plan.installed && tool == SteamProtonTool.Overlay && assets(activity, tool)) stageLocalTool(activity, tool)
                    val selected = ComponentManager.steamProton(activity, dir, id, tool.operation(plan.operation(manual)))
                    check(selected.getBoolean("selected")) { uiText(R.string.steam_choice_changed) }
                    val setup = selected.getBoolean("setup")
                    plan.checkSelection(SteamProtonSetup.missing(selected), setup, manual)
                    tool.takeIf { setup }
                }, done = start)
            }
            fun applyChoice() {
                if (plan.installed) selectTool() else provision(activity, dir, tool, ::selectTool)
            }
            val automatic = !manual && tool == SteamProtonTool.Mobile && plan.missing.isEmpty()
            if (automatic || (plan.ready && (!manual || !plan.fromSteam))) {
                applyChoice()
                return@work
            }
            val info = LunetSheet(activity, if (manual) uiText(R.string.steam_enable_tool, tool.label) else uiText(R.string.steam_prepare_runtime))
            if (!plan.installed) info.text(uiText(R.string.steam_install_version, tool.label))
            if (manual && plan.fromSteam) info.text(uiText(R.string.steam_switch_tool))
            if (plan.missing.isNotEmpty()) {
                val tools = plan.missing.joinToString(uiText(R.string.steam_and), transform = SteamProtonPlan::dependencyName)
                info.text(if (manual) uiText(R.string.steam_install_manual, tools)
                    else uiText(R.string.steam_install_valve, tools, tool.label))
            }
            info.action(if (manual) uiText(R.string.steam_enable) else uiText(R.string.steam_install_and_launch)) { applyChoice() }
                .action(uiText(R.string.action_cancel)) {}.show()
        }
    }
}
