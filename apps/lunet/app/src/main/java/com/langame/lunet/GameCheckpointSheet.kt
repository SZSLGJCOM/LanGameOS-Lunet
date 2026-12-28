package com.langame.lunet

import android.app.Activity
import android.content.Context
import android.os.Handler
import android.os.Looper
import android.widget.Toast
import java.text.DateFormat
import java.util.Date

/** Entry points in the home process. The runtime never opens save files. */
internal object GameCheckpointSheet {
    private fun <T> access(context: Context, binding: GameCheckpoint.Binding, action: GameCheckpoint.Access.() -> T): T =
        GameCheckpoint(context.noBackupFilesDir).access(context.filesDir, binding,
            live = { LinuxSessionService.currentHandle() != 0L },
            separatePrefix = {
                ComponentManager.gameConfig(context, binding.profile, binding.key)
                    .getJSONObject("config").optBoolean("separatePrefix")
            },
            components = ComponentManager.root(context), cache = context.cacheDir, operation = action)

    /** Called once through the private provider. Never reschedule an old request on a later boot. */
    fun afterExit(context: Context, key: String, ticket: String) {
        val app = context.applicationContext
        val deadline = android.os.SystemClock.elapsedRealtime() + LocalRuntimeState.STOP_TIMEOUT_MS
        ComponentManager.submit({
            val binding = checkNotNull(GameCheckpoint(app.noBackupFilesDir).binding(key)) { uiText(R.string.saves_point_unlinked) }
            while (true) {
                check(android.os.SystemClock.elapsedRealtime() < deadline) { uiText(R.string.saves_point_exit_timeout) }
                try {
                    val point = access(app, binding) { create(ticket) }
                    return@submit uiQuantity(R.plurals.saves_point_created_toast, point.entries.size, point.entries.size)
                } catch (_: RuntimeDataLease.Busy) {
                    Thread.sleep(100)
                }
            }
        }) { result ->
            val message = result.fold({ it.toString() }, { uiText(R.string.saves_point_not_created, it.message ?: uiText(R.string.saves_point_retry)) })
            Handler(Looper.getMainLooper()).post { Toast.makeText(app, message, Toast.LENGTH_LONG).show() }
        }
    }

    private fun <T> work(activity: Activity, operation: () -> T, done: (T) -> Unit) {
        val progress = LunetSheet(activity, uiText(R.string.saves_point_title)).text(uiText(R.string.saves_point_working)).show()
        ComponentManager.submit(operation) { result ->
            activity.runOnUiThread {
                if (activity.isFinishing || activity.isDestroyed) return@runOnUiThread
                progress.dismiss()
                result.fold(done) { notice(activity, it.message ?: uiText(R.string.saves_point_io_error)) }
            }
        }
    }

    private fun notice(activity: Activity, message: String) {
        LunetSheet(activity, uiText(R.string.saves_point_title)).text(message).show()
    }

    fun enroll(sheet: LunetSheet, activity: Activity, key: String, title: TransferTitle,
               prefix: String, folders: List<String>) {
        val store = GameCheckpoint(activity.noBackupFilesDir)
        if (folders.isEmpty()) return
        try {
            if (store.binding(key) != null) return
        } catch (_: Exception) {
            sheet.text(uiText(R.string.saves_point_read_failed))
            return
        }
        sheet.action(uiText(R.string.saves_point_setup), description = uiText(R.string.saves_point_setup_desc)) {
            val choose = LunetSheet(activity, uiText(R.string.saves_point_choose))
                .text(uiText(R.string.saves_point_choose_desc))
            for (folder in folders) choose.action(folder) {
                val binding = GameCheckpoint.Binding(key, title, prefix, folder)
                LunetSheet(activity, uiText(R.string.saves_point_confirm_folder)).text(folder)
                    .text(uiText(R.string.saves_point_confirm_folder_desc))
                    .action(uiText(R.string.saves_point_link_folder)) {
                        work(activity, { access(activity, binding) { bind() } }) {
                            notice(activity, uiText(R.string.saves_point_linked))
                        }
                    }.action(uiText(R.string.action_cancel)) {}.show()
            }
            choose.show()
        }
    }

    fun management(sheet: LunetSheet, activity: Activity, key: String, title: TransferTitle, resume: Boolean = false) {
        val store = GameCheckpoint(activity.noBackupFilesDir)
        val binding = try {
            store.binding(key)?.takeIf { it.title == title }
        } catch (_: Exception) {
            sheet.text(uiText(R.string.saves_point_read_failed))
            return
        }
        if (binding == null) {
            if (!resume) sheet.text(uiText(R.string.saves_point_how_to))
            return
        }
        sheet.section(uiText(R.string.saves_point_title))
        sheet.text(binding.folder)
        if (resume || store.exists(binding)) sheet.action(uiText(R.string.saves_point_review), description = uiText(R.string.saves_point_review_desc)) {
            preview(activity, binding)
        }
        if (resume) return
        sheet.action(uiText(R.string.saves_point_create), description = uiText(R.string.saves_point_create_desc)) {
            LunetSheet(activity, uiText(R.string.saves_point_save_copy)).text(binding.folder)
                .text(uiText(R.string.saves_point_replace))
                .action(uiText(R.string.saves_point_confirm_create), destructive = store.exists(binding)) {
                    work(activity, { access(activity, binding) { create() } }) {
                        notice(activity, uiQuantity(R.plurals.saves_point_created, it.entries.size, it.entries.size))
                    }
                }.action(uiText(R.string.action_cancel)) {}.show()
        }
        sheet.action(uiText(R.string.saves_point_unlink), description = uiText(R.string.saves_point_unlink_desc)) {
            work(activity, { RuntimeDataLease.acquire(activity.filesDir).use { store.unbind(binding) } }) {
                notice(activity, uiText(R.string.saves_point_folder_unlinked))
            }
        }
    }

    private fun preview(activity: Activity, binding: GameCheckpoint.Binding) {
        work(activity, { access(activity, binding) { preview() } }) { preview ->
            val point = preview.point
            val date = DateFormat.getDateTimeInstance(DateFormat.DEFAULT, DateFormat.DEFAULT, uiLocale).format(Date(point.createdAtMs))
            val total = point.entries.size
            val conflicts = preview.existing.size
            val sheet = LunetSheet(activity, uiText(R.string.saves_point_review_title))
                .text("$date\n" + binding.folder)
                .text(uiText(R.string.saves_point_preview, total, conflicts, total - conflicts))
            if (conflicts > 0) sheet.text(preview.existing.take(5).joinToString("\n") {
                it.path.removePrefix(binding.folder + "/")
            } + if (conflicts > 5) "\n…" else "")
            if (SaveSyncStorage.enabled(activity, binding.key)) {
                sheet.text(uiText(R.string.saves_point_sync_warning))
            }
            sheet.action(uiText(R.string.saves_point_restore), destructive = true) {
                work(activity, { access(activity, binding) { restore(preview) } }) { result ->
                    notice(activity, uiQuantity(R.plurals.saves_point_restored, result.written, result.written) +
                        if (result.backedUp > 0) uiText(R.string.saves_point_restore_backup) else "")
                }
            }.action(uiText(R.string.action_cancel)) {}.show()
        }
    }
}
