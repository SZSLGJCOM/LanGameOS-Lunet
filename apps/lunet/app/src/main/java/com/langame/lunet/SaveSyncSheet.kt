package com.langame.lunet

import android.app.Activity
import android.widget.Toast
import java.text.DateFormat
import java.util.Date
import java.util.concurrent.atomic.AtomicBoolean

internal object SaveSyncSheet {
    fun management(sheet: LunetSheet, activity: MainActivity, key: String) {
        val binding = SaveSyncStorage.binding(activity, key) ?: return
        sheet.section(if (binding.webDav != null) uiText(R.string.saves_sync_dav) else uiText(R.string.saves_sync_shared))
        sheet.text(binding.folder + "\n" + SaveSyncStatus.labelFor(binding.status))
        if (binding.webDav != null) SaveDavSheet.localAccess(sheet, activity)
        sheet.action(uiText(R.string.saves_sync_now)) { run(activity, key) }
        sheet.action(uiText(R.string.saves_sync_unlink), description = uiText(R.string.saves_sync_unlink_desc)) {
            work(activity, uiText(R.string.saves_sync_unlinking), { SaveSyncStorage.forget(activity, key) }) { result ->
                result.fold({ notice(activity, uiText(R.string.saves_sync_unlinked)) }, { failure(activity, it) })
            }
        }
    }

    fun enroll(sheet: LunetSheet, activity: MainActivity, key: String, title: TransferTitle,
               prefix: String, folders: List<String>) {
        if (folders.isEmpty() || SaveSyncStorage.enabled(activity, key)) return
        sheet.action(uiText(R.string.saves_sync_enable), description = uiText(R.string.saves_sync_enable_desc)) {
            val select = LunetSheet(activity, uiText(R.string.saves_point_choose))
                .text(uiText(R.string.saves_sync_choose_desc))
            for (folder in folders) select.action(folder) {
                val confirm = LunetSheet(activity, uiText(R.string.saves_sync_confirm))
                    .text(folder)
                    .text(uiText(R.string.saves_sync_behavior))
                    .text(uiText(R.string.saves_sync_privacy))
                if (title.source == "steam" || title.source == "epic") {
                    val store = if (title.source == "steam") "Steam" else "Epic"
                    confirm.text(uiText(R.string.saves_sync_cloud, store))
                }
                confirm
                    .action(uiText(R.string.saves_sync_choose_folder)) {
                        activity.pickSyncFolder { tree ->
                            val binding = SaveSyncStorage.Binding(title, prefix, folder, tree)
                            work(activity, uiText(R.string.saves_sync_saving_access), { SaveSyncStorage.bind(activity, key, binding) }) { result ->
                                result.fold({ run(activity, key) }, { failure(activity, it) })
                            }
                        }
                    }.action(uiText(R.string.saves_sync_connect_dav), description = uiText(R.string.saves_sync_connect_desc)) {
                        SaveDavSheet.show(activity, key, title, prefix, folder) { run(activity, key) }
                    }.action(uiText(R.string.action_cancel)) {}.show()
            }
            select.show()
        }
    }

    fun beforeLaunch(activity: Activity, game: String?, direct: DirectTitle? = null, mirror: Boolean = true,
                     ready: () -> Unit) {
        val target = LaunchSaveRecovery.forGame(game, direct)
        val key = target?.key ?: game ?: return ready()
        fun proceed() {
            if (mirror && SaveSyncStorage.enabled(activity, key)) run(activity, key, launch = ready)
            else ready()
        }
        if (target == null || !target.pending(activity.filesDir)) return proceed()
        val context = activity.applicationContext
        work(activity, uiText(R.string.saves_sync_recovering), {
            target.prepare(context.filesDir, ComponentManager.root(context), { LinuxSessionService.currentHandle() != 0L }) {
                ComponentManager.gameConfig(context, target.profile, key).getJSONObject("config").optBoolean("separatePrefix")
            }
        }) { result ->
            result.fold({ proceed() }, { failure(activity, it) })
        }
    }

    private fun run(activity: Activity, key: String, choice: SaveMirror.Choice? = null, launch: (() -> Unit)? = null) {
        val active = AtomicBoolean(true)
        val progress = LunetSheet(activity, uiText(R.string.saves_sync_checking))
            .text(uiText(R.string.saves_sync_wait))
            .action(uiText(R.string.saves_sync_stop_waiting)) { active.set(false) }
            .show()
        progress.setOnDismissListener { active.set(false) }
        val context = activity.applicationContext
        ComponentManager.submit({ SaveSyncStorage.sync(context, key, choice, active = active::get) }) { result ->
            activity.runOnUiThread {
                if (activity.isFinishing || activity.isDestroyed || !progress.isShowing || !active.get()) return@runOnUiThread
                progress.dismiss()
                val outcome = result.getOrNull()
                if (outcome is SaveMirror.Outcome.Done) {
                    notice(activity, outcome.status.label)
                    launch?.invoke()
                    return@runOnUiThread
                }
                val sheet = LunetSheet(activity, uiText(R.string.saves_sync_conflict))
                if (outcome is SaveMirror.Outcome.Conflict) {
                    sheet.text(outcome.status.label)
                    sheet.text(uiText(R.string.saves_sync_resolve))
                    val state = outcome.state
                    sheet.text(uiText(R.string.saves_sync_local, details(activity, outcome.local)))
                    for (head in state.heads) {
                        sheet.action(uiText(R.string.saves_sync_choose_remote, head.take(8)),
                            description = details(activity, outcome.versions.getValue(head)), destructive = true) {
                            run(activity, key, SaveMirror.Choice(state, head), launch)
                        }
                    }
                    if (outcome.local.count > 0)
                        sheet.action(uiText(R.string.saves_sync_choose_local)) { run(activity, key, SaveMirror.Choice(state, null), launch) }
                } else {
                    sheet.text(result.exceptionOrNull()?.message ?: uiText(R.string.saves_sync_check_permissions))
                }
                sheet.action(uiText(R.string.saves_sync_recheck)) { run(activity, key, launch = launch) }
                if (launch != null) sheet.action(uiText(R.string.saves_sync_skip), description = uiText(R.string.saves_sync_skip_desc)) { launch() }
                sheet.show()
            }
        }
    }

    private fun details(activity: Activity, info: SaveMirror.Details): String {
        val whenSaved = info.timeMs?.takeIf { it > 0 }?.let {
            DateFormat.getDateTimeInstance(DateFormat.DEFAULT, DateFormat.DEFAULT, uiLocale).format(Date(it))
        } ?: uiText(R.string.saves_sync_unknown_time)
        val size = android.text.format.Formatter.formatShortFileSize(activity, info.bytes)
        return uiQuantity(R.plurals.saves_sync_details, info.count, whenSaved, info.count, size)
    }

    private fun work(activity: Activity, title: String, task: () -> Unit, done: (Result<Unit>) -> Unit) {
        val progress = LunetSheet(activity, title).show()
        ComponentManager.submit(task) { result ->
            activity.runOnUiThread {
                if (activity.isFinishing || activity.isDestroyed || !progress.isShowing) return@runOnUiThread
                progress.dismiss()
                done(result)
            }
        }
    }

    private fun notice(activity: Activity, text: String) = Toast.makeText(activity, text, Toast.LENGTH_LONG).show()
    private fun failure(activity: Activity, error: Throwable) {
        LunetSheet(activity, uiText(R.string.saves_sync_failed)).text(error.message ?: uiText(R.string.saves_sync_permissions)).show()
    }
}
