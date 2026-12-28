package com.langame.lunet

import android.app.Activity
import android.app.Dialog
import android.content.Intent
import android.os.Handler
import android.os.Looper
import android.util.Log
import org.json.JSONObject

/** Quick settings and display pacing read the same title, even if another launch reuses the activity. */
internal class SessionGameSettings(
    private val activity: Activity,
    val launch: Intent,
    private val onLiveUpscale: (Int, Int) -> Unit,
    private val onLiveFrameGen: (FrameGeneration) -> Unit,
) {
    private val main = Handler(Looper.getMainLooper())
    val steam = LinuxSessionActivity.resolveGuestType(launch) == GuestSessionType.STEAM
    private val profile = if (steam) "steam" else "vkcube"
    private val directTitle = LinuxSessionActivity.directTitleFrom(launch)
    val game = directTitle?.settingsKey() ?: launch.getStringExtra(LinuxSessionActivity.EXTRA_GAME)
    private val windowsLaunch = directTitle != null || launch.getBooleanExtra(LinuxSessionActivity.EXTRA_DIRECT, false)
    private val installDir = launch.getStringExtra(LinuxSessionActivity.EXTRA_TITLE_INSTALL_DIR)
    private val steamDir = launch.getStringExtra(LinuxSessionActivity.EXTRA_STEAM_DIR)
    private var closed = false
    private var revision = 0L
    private var dialog: Dialog? = null

    // Called on the component thread. Never consult the activity's current intent here.
    fun readConfig(): JSONObject? = game?.let {
        ComponentManager.gameConfig(activity, profile, it, windowsLaunch, installDir, steamDir).getJSONObject("config")
    }

    fun close() {
        closed = true
        dismiss()
    }

    // A stopped activity can resume with this same launch. Invalidate queued dialog results
    // without cancelling an in-flight save or permanently disabling quick settings.
    fun dismiss() {
        revision++
        dialog?.dismiss()
        dialog = null
    }

    fun show() {
        if (closed) return
        dismiss()
        if (game == null) {
            render(null, null)
            return
        }
        val request = revision
        ComponentManager.submit({ ComponentManager.status(activity) to readConfig() }) { result ->
            main.post {
                if (request != revision || activity.isFinishing || activity.isDestroyed) return@post
                result.fold(
                    onSuccess = { (status, config) -> render(status, config) },
                    onFailure = { showFailure(HomeUiText.quickSwitchMenu, uiText(R.string.games_graphics_read_failed), it) },
                )
            }
        }
    }

    private fun render(status: JSONObject?, config: JSONObject?) {
        val sheet = LunetSheet(activity, HomeUiText.quickSwitchMenu, compact = true)
        sheet.section(if (game == null) uiText(R.string.games_live_only) else uiText(R.string.games_live_saved))
        sheet.gameEffects(config,
            onLiveUpscale = { mode, strength -> if (!closed) onLiveUpscale(mode, strength) },
            onLiveFrameGen = { mode -> if (!closed) onLiveFrameGen(mode) },
        ) { change ->
            if (game != null) save(uiText(R.string.games_save_graphics), change)
        }
        if (config == null) {
            sheet.text(uiText(R.string.games_live_setup_hint))
        } else {
            sheet.section(uiText(R.string.games_next_launch))
            sheet.componentChoice(uiText(R.string.games_vulkan_driver), "vulkanDriver", checkNotNull(status), config) { change ->
                save(uiText(R.string.games_switch_driver), change)
            }
            sheet.gameDisplaySettings(config) { change -> save(uiText(R.string.games_save_display), change) }
        }
        dialog = sheet.show()
    }

    private fun save(title: String, change: (JSONObject) -> Unit) {
        val id = game ?: return
        applyChange(title) {
            val latest = checkNotNull(readConfig())
            change(latest)
            ComponentManager.setGameConfig(activity, profile, id, latest)
        }
    }

    private fun applyChange(title: String, block: () -> Unit) {
        if (closed) return
        val request = revision
        ComponentManager.submit(block) { result ->
            main.post {
                if (request != revision || activity.isFinishing || activity.isDestroyed) return@post
                result.fold(
                    onSuccess = { show() },
                    onFailure = { showFailure(title, uiText(R.string.games_save_retry), it) },
                )
            }
        }
    }

    private fun showFailure(title: String, message: String, error: Throwable) {
        Log.w("SessionGameSettings", "Game settings operation failed", error)
        dialog = LunetSheet(activity, title).failure(message, error).show()
    }
}
