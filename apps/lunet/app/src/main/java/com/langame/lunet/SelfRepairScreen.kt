package com.langame.lunet

import android.app.Activity
import android.app.Dialog
import android.content.Context
import org.json.JSONObject
import java.io.File

/**
 * 「尝试修复」: the [SelfRepairPlan] ladder for one failure, lightest step first. Each step opens a
 * confirmation with what it deletes, what it keeps and whether it can be undone; nothing runs
 * without that tap. Refused while a Linux session runs or the desktop installer is working, and
 * every store step goes through [ComponentThreadGate] so it never queues behind an install.
 */
internal class SelfRepairScreen(private val activity: Activity) {
    private val app = activity.applicationContext

    fun show(triage: Triage, context: RepairContext) {
        val steps = SelfRepairPlan.ladder(triage, context)
        val sheet = LunetSheet(activity, TITLE).text(triage.reason)
        SteamRefetchPolicy.message(context.steamNoPicture)?.let(sheet::text)
        if (steps.isEmpty()) {
            sheet.text(uiText(R.string.diag_no_repairs))
        } else {
            sheet.text(uiText(R.string.diag_repair_order))
            steps.forEachIndexed { index, step ->
                sheet.action("${index + 1}. ${step.label}", destructive = step.heavy,
                    description = step.effect.recoverable) { confirm(step, triage, context) }
            }
        }
        present(sheet)
    }

    private fun confirm(step: RepairStep, triage: Triage, context: RepairContext) {
        if (step == RepairStep.InstallWineLayer) return WineLayerScreen(activity).show()
        // Two confirmations with the plan's sizes (SteamRefetchFlow, package scope); back to the steps when it ends.
        if (step == RepairStep.RefetchSteamClient) return SteamRefetchSheet(activity) { show(triage, context) }.show()
        blocker()?.let { return failed(step, it, triage, context) }
        if (step == RepairStep.ResetPrefix) {
            present(sharedPrefixReset(activity, checkNotNull(context.profile),
                onCancel = { show(triage, context) },
                onReset = { run(step, triage, context) }))
            return
        }
        val sheet = LunetSheet(activity, step.label)
        if (step == RepairStep.ResetGameSettings) sheet.text(uiText(R.string.diag_repair_game, context.game))
        sheet.text(step.effect.lines())
            .action(if (step.heavy) uiText(R.string.diag_repair_confirm, step.label) else uiText(R.string.diag_repair_start), destructive = step.heavy) { run(step, triage, context) }
            .action(uiText(R.string.action_cancel)) { show(triage, context) }
        present(sheet)
    }

    private fun run(step: RepairStep, triage: Triage, context: RepairContext) {
        blocker()?.let { return failed(step, it, triage, context) }
        if (step == RepairStep.RestartDesktopDownload) {
            ComponentDesktopInstall(activity).discard()
            return finished(step, uiText(R.string.diag_desktop_reset), triage, context)
        }
        val working = present(LunetSheet(activity, step.label).text(uiText(R.string.diag_repairing))) ?: return
        ComponentThreadGate.run({ execute(step, context) }, busy = {
            working.dismiss()
            failed(step, StoragePolicy.INSTALLING, triage, context)
        }) { result ->
            working.dismiss()
            result.fold({ finished(step, it, triage, context) }) {
                val message = if (it is SessionActiveException) HomeUiText.opSessionActiveBody
                    else playerMessage(it.message) ?: uiText(R.string.diag_repair_failed)
                failed(step, message, triage, context, it)
            }
        }
    }

    /** Component thread. Returns the line shown when the step is done. */
    private fun execute(step: RepairStep, context: RepairContext): String = when (step) {
        RepairStep.RecoverComponents -> when (ComponentManager.recover(app)) {
            "rolledBack" -> uiText(R.string.diag_repair_rolled_back)
            "rolledForward" -> uiText(R.string.diag_repair_completed)
            else -> uiText(R.string.diag_nothing_to_repair)
        }
        RepairStep.RecoverImports -> {
            when (val cleaned = HomeImportSweep.sweep(LocalGameImporter(app).base)) {
                null -> error(uiText(R.string.diag_import_busy))
                0 -> uiText(R.string.diag_imports_intact)
                else -> uiQuantity(R.plurals.diag_imports_recovered, cleaned, cleaned)
            }
        }
        RepairStep.ResetGameSettings -> {
            val (profile, game) = gameOf(context)
            GameSettingsBackup(app).save(profile, game)
            ComponentManager.resetGameConfig(app, profile, game)
            ComponentManager.removeInputProfile(app, game)
            uiText(R.string.diag_game_reset)
        }
        RepairStep.ResetPrefix -> {
            val profile = context.profile ?: error(uiText(R.string.diag_unknown_session))
            if (ComponentManager.resetPrefix(app, profile)) uiText(R.string.diag_prefix_reset, profileLabel(profile))
            else uiText(R.string.diag_no_prefix, profileLabel(profile))
        }
        RepairStep.InstallWineLayer, RepairStep.RestartDesktopDownload, RepairStep.RefetchSteamClient -> error("Handled by a dedicated screen")
    }

    private fun finished(step: RepairStep, message: String, triage: Triage, context: RepairContext) {
        val sheet = LunetSheet(activity, uiText(R.string.diag_repair_done, step.label)).text(message)
        if (step == RepairStep.ResetGameSettings) {
            sheet.action(uiText(R.string.diag_undo), description = uiText(R.string.diag_undo_hint)) { undo(triage, context) }
        }
        sheet.text(uiText(R.string.diag_try_again))
            .action(uiText(R.string.diag_back_to_repairs)) { show(triage, context) }
        present(sheet)
    }

    private fun undo(triage: Triage, context: RepairContext) {
        blocker()?.let { return failed(RepairStep.ResetGameSettings, it, triage, context) }
        ComponentThreadGate.run({
            val (profile, game) = gameOf(context)
            GameSettingsBackup(app).restore(profile, game)
        }, busy = { failed(RepairStep.ResetGameSettings, StoragePolicy.INSTALLING, triage, context) }) { result ->
            val sheet = LunetSheet(activity, uiText(R.string.diag_undo))
            result.fold({ sheet.text(if (it) uiText(R.string.diag_undo_complete) else uiText(R.string.diag_no_undo)) }) {
                sheet.failure(playerMessage(it.message) ?: uiText(R.string.diag_undo_failed), it)
            }
            present(sheet.action(uiText(R.string.diag_back_to_repairs)) { show(triage, context) })
        }
    }

    private fun failed(step: RepairStep, message: String, triage: Triage, context: RepairContext, cause: Throwable? = null) {
        present(LunetSheet(activity, step.label).failure(message, cause).action(uiText(R.string.diag_back_to_repairs)) { show(triage, context) })
    }

    private fun blocker(): String? = StoragePolicy.blocker(
        StorageScreen.sessionLive(), DiagnosticDesktopInstall.busy(ComponentDesktopInstall(activity).state()))

    private fun present(sheet: LunetSheet): Dialog? = if (activity.isFinishing || activity.isDestroyed) null else sheet.show()

    internal companion object {
        val TITLE: String get() = uiText(R.string.diag_repair)

        fun sharedPrefixReset(activity: Activity, profile: String, onCancel: () -> Unit, onReset: () -> Unit): LunetSheet =
            LunetSheet(activity, uiText(R.string.diag_reset_shared_prefix, profileLabel(profile)), compact = true)
                .text(RepairStep.ResetPrefix.effect.lines())
                .action(uiText(R.string.action_cancel), action = onCancel)
                .action(uiText(R.string.games_reset_remove_saves), destructive = true, action = onReset)

        fun profileLabel(profile: String?) = when (profile) {
            "steam" -> "Steam"
            "vkcube" -> uiText(R.string.diag_windows_games)
            else -> profile ?: uiText(R.string.diag_unknown)
        }

        /** Store profile of a session type code (`GuestSessionType.code`); null without a Wine prefix. */
        fun profileOf(kind: String?): String? = when (kind) {
            GuestSessionType.STEAM.code -> "steam"
            GuestSessionType.VKCUBE.code, GuestSessionType.D3D11.code -> "vkcube"
            else -> null
        }

        private fun gameOf(context: RepairContext): Pair<String, String> =
            (context.profile ?: error(uiText(R.string.diag_unknown_session))) to (context.game ?: error(uiText(R.string.diag_unknown_game)))
    }
}

/**
 * Per-game settings before 「恢复这款游戏的默认设置」, for its undo: the game's overrides and its own
 * button layout, one file per game under `noBackupFiles/repair-backup/`, kept until the next reset
 * of the same game. Component thread.
 */
internal class GameSettingsBackup(context: Context) {
    private val app = context.applicationContext
    private val dir = File(app.noBackupFilesDir, "repair-backup")

    fun save(profile: String, game: String) {
        val config = ComponentManager.gameConfig(app, profile, game)
        val input = ComponentManager.inputProfile(app, game)
        val saved = JSONObject()
            .put("custom", config.optBoolean("custom"))
            .put("config", config.optJSONObject("config") ?: JSONObject())
            .put("input", if (input.optString("source") == "game") input.optJSONObject("profile") else JSONObject.NULL)
        if (!dir.isDirectory && !dir.mkdirs()) error(uiText(R.string.diag_backup_failed))
        file(profile, game).writeText(saved.toString())
    }

    /** False when there is nothing saved for this game. */
    fun restore(profile: String, game: String): Boolean {
        val file = file(profile, game).takeIf { it.isFile } ?: return false
        val saved = JSONObject(file.readText())
        if (saved.optBoolean("custom")) ComponentManager.setGameConfig(app, profile, game, saved.getJSONObject("config"))
        else ComponentManager.removeGameConfig(app, profile, game)
        saved.optJSONObject("input")?.let { ComponentManager.setInputProfile(app, game, it) }
        file.delete()
        return true
    }

    private fun file(profile: String, game: String): File {
        require(SAFE.matches(profile) && SAFE.matches(game)) { uiText(R.string.diag_invalid_game) }
        return File(dir, "$profile-$game.json")
    }

    internal companion object {
        private val SAFE = Regex("[A-Za-z0-9_.-]{1,64}")
    }
}
