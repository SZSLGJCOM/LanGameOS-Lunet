package com.langame.lunet

import android.app.Activity
import android.content.Context
import org.json.JSONObject
import java.io.File

/** Developer options and diagnostics use the same confirmation, execution and undo flow. */
internal class SettingsResetScreen(private val activity: Activity) {
    private val app = activity.applicationContext
    private val backup = SettingsBackup(File(app.noBackupFilesDir, "settings-backup/prefs.txt"))

    fun show() {
        runMaintenance({ backup.prepare(storeBackup()) }, ::overview)
    }

    private fun storeBackup(): SettingsBackupState {
        val state = op("settingsBackup")
        return SettingsBackupState(state.getBoolean("backup"), state.optString("id").ifEmpty { null },
            state.optBoolean("interrupted"))
    }

    private fun overview(state: SettingsBackupState) {
        if (state.interrupted) return render(ResetStep.Interrupted)
        val effect = SettingsRegistry.effect()
        val sheet = LunetSheet(activity, HomeUiText.devResetSettings)
            .section(uiText(R.string.action_reset)).text(effect.removes)
            .section(uiText(R.string.storage_reset_keep)).text(effect.keeps)
            .section(uiText(R.string.storage_reset_undo)).text(effect.recoverable)
            .action(HomeUiText.devResetSettings, destructive = true) {
                render(SettingsResetFlow.start(StorageScreen.sessionLive()))
            }
        if (state.backup) {
            sheet.action(uiText(R.string.storage_reset_undo_last), description = HomeUiText.resetUndoDescription) { restore() }
        }
        sheet.action(HomeUiText.resetCancel) {}.show()
    }

    private fun render(step: ResetStep) {
        if (activity.isFinishing || activity.isDestroyed) return
        val view = SettingsResetFlow.view(step)
        val sheet = LunetSheet(activity, view.title).text(view.body)
        for (choice in view.choices) {
            sheet.action(SettingsResetFlow.label(choice), description = SettingsResetFlow.description(choice),
                destructive = choice == ResetChoice.Confirm) { choose(choice) }
        }
        if (step is ResetStep.Done || step is ResetStep.Restored) {
            sheet.action(uiText(R.string.storage_reset_reload)) { activity.recreate() }
        }
        sheet.show()
    }

    private fun choose(choice: ResetChoice) {
        when (choice) {
            ResetChoice.Confirm -> runMaintenance(::reset, ::render)
            ResetChoice.Undo, ResetChoice.Recover -> restore(interrupted = choice == ResetChoice.Recover)
            ResetChoice.Cancel, ResetChoice.Done, ResetChoice.Back -> Unit
        }
    }

    private fun <T> runMaintenance(block: () -> T, complete: (T) -> Unit) {
        if (activity.isFinishing || activity.isDestroyed) return
        if (StorageScreen.sessionLive()) return render(ResetStep.SessionActive)
        if (DiagnosticDesktopInstall.busy(ComponentDesktopInstall(activity).state())) return render(ResetStep.Busy)
        val working = LunetSheet(activity, HomeUiText.devResetSettings).text(uiText(R.string.storage_reset_processing))
        working.show()
        ComponentThreadGate.run(block, busy = { working.dialog.dismiss(); render(ResetStep.Busy) }) { result ->
            working.dialog.dismiss()
            if (activity.isFinishing || activity.isDestroyed) return@run
            result.fold(complete, { e ->
                render(if (e is SessionActiveException) ResetStep.SessionActive else ResetStep.Failed(SettingsResetFlow.errorOf(e)))
            })
        }
    }

    private fun reset(): ResetStep = backup.reset(
        snapshot = { SettingsReset.snapshot(app) },
        resetStore = { id -> op("resetSettings", id) },
        resetApp = { check(SettingsReset.resetApp(app)) { HomeUiText.resetSideWriteFailed } },
    )

    private fun restore(interrupted: Boolean = false) = runMaintenance({
        val state = storeBackup()
        check(state.interrupted == interrupted) { uiText(R.string.storage_reset_undo_changed) }
        backup.restore(
            store = state,
            restoreStore = { op("restoreSettings").getBoolean("restored") },
            write = { SettingsReset.restoreApp(app, it) },
        )
    }, ::render)

    private fun op(name: String, id: String? = null): JSONObject = JSONObject(try {
        val request = JSONObject().put("op", name).put("root", ComponentManager.root(activity).absolutePath).put("id", id)
        ComponentNative.call(request.toString())
    } catch (e: IllegalStateException) {
        throw BridgeError.typed(e)
    })
}

private object SettingsReset {
    fun snapshot(context: Context): String {
        val snapshot = SettingsRegistry.resetPrefs.associateWith { context.getSharedPreferences(it, Context.MODE_PRIVATE).all.toMap() }
        return SettingsBackupCodec.encode(snapshot)
    }

    /** Clears the reset prefs; false when a commit failed. */
    fun resetApp(context: Context): Boolean {
        var ok = true
        for (name in SettingsRegistry.resetPrefs) {
            if (name == EnhancedDiagnostics.PREFS) EnhancedDiagnostics.disarm(context)
            else ok = context.getSharedPreferences(name, Context.MODE_PRIVATE).edit().clear().commit() && ok
        }
        return ok
    }

    fun restoreApp(context: Context, saved: Map<String, Map<String, Any>>) {
        for (name in SettingsRegistry.resetPrefs) {
            val editor = context.getSharedPreferences(name, Context.MODE_PRIVATE).edit().clear()
            saved[name].orEmpty().forEach { (key, value) ->
                @Suppress("UNCHECKED_CAST")
                when (value) {
                    is Boolean -> editor.putBoolean(key, value)
                    is Int -> editor.putInt(key, value)
                    is Long -> editor.putLong(key, value)
                    is Float -> editor.putFloat(key, value)
                    is String -> editor.putString(key, value)
                    is Set<*> -> editor.putStringSet(key, value as Set<String>)
                }
            }
            check(editor.commit()) { HomeUiText.resetSideWriteFailed }
        }
        // Re-creates (or removes) the native marker of a restored enhanced-diagnostics state.
        EnhancedDiagnostics.observe(context)
    }
}
